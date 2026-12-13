//! Hybrid Tempo (BPM) Estimator in pure Rust.
//!
//! Replaces `librosa.onset.onset_strength` + `librosa.feature.tempo` / `beat_track`
//! with a multi-band Mel-scale log-novelty onset envelope, autocorrelation tempogram
//! with log-normal human tactus prior, parabolic sub-bin lag refinement, half-time /
//! double-time peak resolution, and Note Inter-Onset Interval (IOI) cross-validation.
//! Mirrors `backend/app/services/dsp_utils.py::estimate_bpm_tempo`.

use practune_types::NoteItem;

use crate::spectral::stft_magnitudes;
use crate::{median, rms_f32, round_dec};

fn hz_to_mel(hz: f64) -> f64 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f64) -> f64 {
    700.0 * (10.0_f64.powf(mel / 2595.0) - 1.0)
}

/// Builds triangular Mel filterbank weights `[n_mels][n_bins]` up to `fmax`.
fn build_mel_filterbank(sr: u32, n_fft: usize, n_mels: usize, fmax: f64) -> Vec<Vec<f64>> {
    let n_bins = n_fft / 2 + 1;
    let mel_min = hz_to_mel(0.0);
    let mel_max = hz_to_mel(fmax.min(sr as f64 / 2.0));

    let mel_points: Vec<f64> = (0..(n_mels + 2))
        .map(|i| mel_min + (mel_max - mel_min) * i as f64 / (n_mels + 1) as f64)
        .collect();
    let hz_points: Vec<f64> = mel_points.into_iter().map(mel_to_hz).collect();
    let bin_freqs: Vec<f64> = (0..n_bins)
        .map(|k| k as f64 * (sr as f64) / n_fft as f64)
        .collect();

    let mut filters = vec![vec![0.0_f64; n_bins]; n_mels];
    for m in 0..n_mels {
        let f_left = hz_points[m];
        let f_center = hz_points[m + 1];
        let f_right = hz_points[m + 2];
        for (k, &f) in bin_freqs.iter().enumerate() {
            if f >= f_left && f <= f_center && f_center > f_left {
                filters[m][k] = (f - f_left) / (f_center - f_left);
            } else if f > f_center && f <= f_right && f_right > f_center {
                filters[m][k] = (f_right - f) / (f_right - f_center);
            }
        }
    }
    filters
}

/// Computes Mel-scale log-novelty onset strength envelope (matching `librosa.onset.onset_strength`).
fn compute_mel_onset_envelope(y: &[f32], sr: u32, hop_length: usize) -> Vec<f64> {
    let n_fft = 2048usize;
    let n_mels = 64usize;
    let mag = stft_magnitudes(y, n_fft, hop_length);
    if mag.is_empty() || mag[0].len() < 4 {
        return Vec::new();
    }
    let num_bins = mag.len();
    let num_frames = mag[0].len();
    let filters = build_mel_filterbank(sr, n_fft, n_mels, 8000.0);

    // Log-compressed Mel spectrogram S_db[m][t]
    let mut mel_spec = vec![vec![0.0_f64; num_frames]; n_mels];
    for m in 0..n_mels {
        let w = &filters[m];
        for t in 0..num_frames {
            let mut power = 0.0_f64;
            for b in 0..num_bins {
                if w[b] > 0.0 {
                    let v = mag[b][t];
                    power += w[b] * v * v;
                }
            }
            mel_spec[m][t] = 10.0 * (power.max(1e-10)).log10();
        }
    }

    // Half-wave rectified first difference aggregated via median across Mel bands
    let mut onset_env = vec![0.0_f64; num_frames];
    let mut band_diffs = vec![0.0_f64; n_mels];
    for t in 1..num_frames {
        for m in 0..n_mels {
            let d = mel_spec[m][t] - mel_spec[m][t - 1];
            band_diffs[m] = if d > 0.0 { d } else { 0.0 };
        }
        onset_env[t] = median(&band_diffs);
    }

    // Subtract local mean (high-pass detrending)
    let env_mean = onset_env.iter().sum::<f64>() / onset_env.len() as f64;
    for v in &mut onset_env {
        *v = (*v - env_mean * 0.5).max(0.0);
    }
    onset_env
}

/// Computes unbiased autocorrelation up to `max_lag`.
fn autocorrelate(x: &[f64], max_lag: usize) -> Vec<f64> {
    let n = x.len();
    let limit = max_lag.min(n);
    let mut acorr = vec![0.0_f64; limit];
    for lag in 0..limit {
        let mut sum = 0.0_f64;
        for i in 0..(n - lag) {
            sum += x[i] * x[i + lag];
        }
        acorr[lag] = sum;
    }
    acorr
}

/// Estimates piece tempo in BPM [40.0, 240.0].
pub fn estimate_bpm_tempo(y: &[f32], sr: u32, notes: Option<&[NoteItem]>) -> f64 {
    if y.len() < (sr as f64 * 0.35) as usize {
        return 120.0;
    }
    if rms_f32(y) < 1e-4 {
        return 120.0;
    }

    let hop_length = 256usize;
    let onset_env = compute_mel_onset_envelope(y, sr, hop_length);
    let max_env = onset_env.iter().copied().fold(0.0_f64, f64::max);
    if onset_env.len() < 16 || max_env < 1e-4 {
        return 120.0;
    }

    let max_lag = ((60.0 / 38.0) * (sr as f64 / hop_length as f64)) as usize;
    let acorr = autocorrelate(&onset_env, max_lag);
    if acorr.len() <= 10 {
        return 120.0;
    }

    let min_lag = ((60.0 / 220.0) * (sr as f64 / hop_length as f64)).max(2.0) as usize;
    let hi_lag = (((60.0 / 42.0) * (sr as f64 / hop_length as f64)) as usize).min(acorr.len() - 1);

    // Stage 2: Log-normal human tactus prior centered around 120 BPM (Ellis prior)
    let mut best_lag = min_lag;
    let mut best_weighted = -1.0_f64;
    for lag in min_lag..hi_lag {
        let bpm_cand = (60.0 * sr as f64) / (lag as f64 * hop_length as f64);
        let log_dist = (bpm_cand / 120.0).log2();
        let prior = (-0.5 * (log_dist / 1.0).powi(2)).exp();
        let score = acorr[lag] * prior;
        if score > best_weighted {
            best_weighted = score;
            best_lag = lag;
        }
    }

    let mut audio_bpm = (60.0 * sr as f64) / (best_lag as f64 * hop_length as f64);

    // Stage 2C: Parabolic sub-bin interpolation on autocorrelation peak
    let target_lag = ((60.0 * sr as f64) / (audio_bpm * hop_length as f64)).round() as usize;
    if target_lag > 1 && target_lag < acorr.len() - 1 {
        let w = 3usize;
        let lo = target_lag.saturating_sub(w).max(1);
        let hi = (target_lag + w + 1).min(acorr.len() - 1);
        if hi > lo + 1 {
            let mut local_k = lo;
            for k in lo..hi {
                if acorr[k] > acorr[local_k] {
                    local_k = k;
                }
            }
            let (y0, y1, y2) = (acorr[local_k - 1], acorr[local_k], acorr[local_k + 1]);
            let denom = 2.0 * (2.0 * y1 - y0 - y2);
            if denom.abs() > 1e-6 {
                let delta = ((y2 - y0) / denom).clamp(-0.5, 0.5);
                let refined_lag = local_k as f64 + delta;
                if refined_lag > 0.0 {
                    audio_bpm = (60.0 * sr as f64) / (refined_lag * hop_length as f64);
                }
            }
        }
    }

    // Stage 2D: Half-time / Double-time resolver (< 85 BPM)
    if audio_bpm < 85.0 {
        let double_bpm = audio_bpm * 2.0;
        if (85.0..=175.0).contains(&double_bpm) {
            let half_lag = ((60.0 * sr as f64) / (double_bpm * hop_length as f64)).round() as usize;
            let full_lag = ((60.0 * sr as f64) / (audio_bpm * hop_length as f64)).round() as usize;
            if half_lag > 2 && half_lag + 3 < acorr.len() && full_lag < acorr.len() {
                let lo = half_lag - 3;
                let hi = half_lag + 4;
                let mut local_k = lo;
                for k in lo..hi {
                    if acorr[k] > acorr[local_k] {
                        local_k = k;
                    }
                }
                if local_k > 0
                    && local_k + 1 < acorr.len()
                    && acorr[local_k] > acorr[local_k - 1]
                    && acorr[local_k] > acorr[local_k + 1]
                    && acorr[local_k] >= 0.45 * acorr[full_lag]
                {
                    let (y0, y1, y2) = (acorr[local_k - 1], acorr[local_k], acorr[local_k + 1]);
                    let denom = 2.0 * (2.0 * y1 - y0 - y2);
                    let delta = if denom.abs() > 1e-6 {
                        ((y2 - y0) / denom).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    };
                    audio_bpm = (60.0 * sr as f64) / ((local_k as f64 + delta) * hop_length as f64);
                }
            }
        }
    }

    // Stage 3: Note Inter-Onset Interval (IOI) Cross-Validation
    if let Some(note_list) = notes {
        if note_list.len() >= 4 {
            let mut starts: Vec<f64> = note_list.iter().map(|n| n.start).collect();
            starts.sort_by(|a, b| a.total_cmp(b));
            let iois: Vec<f64> = starts
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|&d| (0.10..=3.2).contains(&d))
                .collect();

            if iois.len() >= 3 {
                let mut candidates: Vec<f64> = Vec::new();
                for mult in [0.5_f64, 1.0, 2.0] {
                    let c = audio_bpm * mult;
                    if (45.0..=225.0).contains(&c) {
                        for delta in [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5] {
                            let cand = round_dec(c + delta, 1);
                            if (45.0..=225.0).contains(&cand)
                                && !candidates.iter().any(|&x| (x - cand).abs() < 1e-6)
                            {
                                candidates.push(cand);
                            }
                        }
                    }
                }

                const SUBDIV_MULTS: [f64; 10] =
                    [0.25, 0.333, 0.5, 0.667, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];

                let mut best_bpm = audio_bpm;
                let mut min_loss = f64::INFINITY;

                for cand in candidates {
                    let beat_sec = 60.0 / cand;
                    let ioi_err = iois
                        .iter()
                        .map(|&ioi| {
                            SUBDIV_MULTS
                                .iter()
                                .map(|&m| (ioi - m * beat_sec).abs() / beat_sec)
                                .fold(f64::INFINITY, f64::min)
                        })
                        .sum::<f64>()
                        / iois.len() as f64;

                    let octave_diff = (cand / audio_bpm).log2().abs();
                    let tactus_weight = 0.05 * (cand / 120.0).log2().abs();
                    let total_loss = ioi_err + 0.35 * octave_diff + tactus_weight;
                    if total_loss < min_loss {
                        min_loss = total_loss;
                        best_bpm = cand;
                    }
                }
                audio_bpm = best_bpm;
            }
        }
    }

    let final_bpm = if (audio_bpm - audio_bpm.round()).abs() < 0.15 {
        audio_bpm.round()
    } else {
        round_dec(audio_bpm, 1)
    };

    final_bpm.clamp(40.0, 240.0)
}

//! Spectral DSP algorithms: STFT/iSTFT with Hann windowing, onset detection,
//! Krumhansl-Schmuckler chroma key estimation, stationary spectral gating noise reduction,
//! peak normalization, and waveform overview generation.

use realfft::RealFftPlanner;
use rustfft::num_complex::Complex;
use std::f64::consts::PI;

use crate::{NOTE_NAMES, hz_to_midi, round_dec};

/// Generates a periodic Hann window matching `scipy.signal.get_window('hann', n, fftbins=True)`.
pub fn hann_window(n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / n as f64).cos()))
        .collect()
}

/// Computes STFT magnitude matrix `[num_bins][num_frames]` using a Hann window and `realfft`,
/// replicating `scipy.signal.stft` with center padding.
pub fn stft_magnitudes(y: &[f32], n_fft: usize, hop_size: usize) -> Vec<Vec<f64>> {
    if y.is_empty() || n_fft == 0 || hop_size == 0 {
        return Vec::new();
    }

    let pad = n_fft / 2;
    let mut padded = vec![0.0_f64; y.len() + 2 * pad];
    for (i, &s) in y.iter().enumerate() {
        padded[pad + i] = s as f64;
    }

    let window = hann_window(n_fft);
    let win_sum: f64 = window.iter().sum::<f64>().max(1e-12);
    let num_bins = n_fft / 2 + 1;
    let num_frames = if padded.len() >= n_fft {
        (padded.len() - n_fft) / hop_size + 1
    } else {
        1
    };

    let mut planner = RealFftPlanner::<f64>::new();
    let r2c = planner.plan_fft_forward(n_fft);

    let mut mags = vec![vec![0.0_f64; num_frames]; num_bins];

    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        let frame_cols: Vec<Vec<f64>> = (0..num_frames)
            .into_par_iter()
            .map_init(
                || (vec![0.0_f64; n_fft], r2c.make_output_vec()),
                |(input, spectrum), frame_idx| {
                    let start = frame_idx * hop_size;
                    for i in 0..n_fft {
                        let sample = if start + i < padded.len() {
                            padded[start + i]
                        } else {
                            0.0
                        };
                        input[i] = sample * window[i];
                    }
                    let mut col = vec![0.0_f64; num_bins];
                    if r2c.process(input, spectrum).is_ok() {
                        for b in 0..num_bins {
                            col[b] = spectrum[b].norm() / win_sum;
                        }
                    }
                    col
                },
            )
            .collect();

        for (frame_idx, col) in frame_cols.into_iter().enumerate() {
            for b in 0..num_bins {
                mags[b][frame_idx] = col[b];
            }
        }
    }

    #[cfg(not(feature = "parallel"))]
    {
        let mut input = vec![0.0_f64; n_fft];
        let mut spectrum = r2c.make_output_vec();

        for frame_idx in 0..num_frames {
            let start = frame_idx * hop_size;
            for i in 0..n_fft {
                let sample = if start + i < padded.len() {
                    padded[start + i]
                } else {
                    0.0
                };
                input[i] = sample * window[i];
            }
            if r2c.process(&mut input, &mut spectrum).is_ok() {
                for b in 0..num_bins {
                    mags[b][frame_idx] = spectrum[b].norm() / win_sum;
                }
            }
        }
    }

    mags
}

/// Detects note attack onset times (seconds) using half-wave rectified Spectral Flux
/// and peak picking with minimum inter-peak distance (`120ms`).
/// Mirrors `backend/app/services/dsp_utils.py::detect_onsets`.
pub fn detect_onsets(y: &[f32], sr: u32, hop_size: usize) -> Vec<f64> {
    let n_fft = 1024usize;
    if y.len() < n_fft {
        return vec![0.0];
    }

    let mag = stft_magnitudes(y, n_fft, hop_size);
    if mag.is_empty() || mag[0].len() < 2 {
        return Vec::new();
    }

    let num_bins = mag.len();
    let num_frames = mag[0].len();

    // Spectral flux (half-wave rectified frame-to-frame difference)
    let mut flux_curve = vec![0.0_f64; num_frames - 1];
    for t in 0..(num_frames - 1) {
        let mut s = 0.0_f64;
        for b in 0..num_bins {
            let diff = mag[b][t + 1] - mag[b][t];
            if diff > 0.0 {
                s += diff;
            }
        }
        flux_curve[t] = s;
    }

    let n = flux_curve.len() as f64;
    let mean_flux = flux_curve.iter().sum::<f64>() / n;
    let var_flux = flux_curve
        .iter()
        .map(|&v| (v - mean_flux) * (v - mean_flux))
        .sum::<f64>()
        / n;
    let std_flux = var_flux.sqrt();
    let threshold = mean_flux + 1.2 * std_flux;

    let min_distance = 1usize.max((0.12 * sr as f64 / hop_size as f64) as usize);
    let peaks = find_peaks(&flux_curve, threshold, min_distance);

    peaks
        .into_iter()
        .map(|p| (p * hop_size) as f64 / sr as f64)
        .collect()
}

/// Replicates `scipy.signal.find_peaks(x, height=threshold, distance=min_distance)`:
/// finds strict local maxima >= threshold, then greedily keeps highest peaks separated by >= min_distance.
pub fn find_peaks(x: &[f64], height: f64, distance: usize) -> Vec<usize> {
    if x.len() < 3 {
        return Vec::new();
    }
    let mut candidates: Vec<(usize, f64)> = Vec::new();
    for i in 1..(x.len() - 1) {
        if x[i] >= height && x[i] > x[i - 1] && x[i] >= x[i + 1] {
            candidates.push((i, x[i]));
        }
    }

    if distance <= 1 || candidates.len() <= 1 {
        return candidates.into_iter().map(|(i, _)| i).collect();
    }

    // Sort by descending peak height (greedy priority matching scipy)
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut kept: Vec<usize> = Vec::new();
    for (idx, _) in candidates {
        if kept.iter().all(|&k| k.abs_diff(idx) >= distance) {
            kept.push(idx);
        }
    }
    kept.sort_unstable();
    kept
}

/// Estimates musical key and scale ("C Major", "Major") using 12-pitch chroma filterbank
/// and Krumhansl-Schmuckler correlation profiles.
/// Mirrors `backend/app/services/dsp_utils.py::estimate_key_chroma`.
pub fn estimate_key_chroma(y: &[f32], sr: u32) -> (String, String) {
    const MAJOR_PROFILE: [f64; 12] = [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ];
    const MINOR_PROFILE: [f64; 12] = [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ];

    let n_fft = 2048usize;
    if y.len() < n_fft {
        return ("C Major (estimate)".to_string(), "Major".to_string());
    }

    let mag = stft_magnitudes(y, n_fft, 1024);
    let num_bins = n_fft / 2 + 1;

    let mut chroma = [0.0_f64; 12];
    for bin_idx in 0..num_bins {
        let f = (bin_idx as f64) * (sr as f64 / 2.0) / (num_bins - 1) as f64;
        if (80.0..=2500.0).contains(&f) {
            let midi_pitch = hz_to_midi(f);
            let semitone_idx = (midi_pitch.round() as i32).rem_euclid(12) as usize;
            let bin_sum: f64 = mag[bin_idx].iter().sum();
            chroma[semitone_idx] += bin_sum;
        }
    }

    let total: f64 = chroma.iter().sum();
    if total > 0.0 {
        for c in &mut chroma {
            *c /= total;
        }
    }

    let mut best_score = -2.0_f64;
    let mut best_key = "C";
    let mut best_mode = "Major";

    for i in 0..12 {
        let mut rot_maj = [0.0_f64; 12];
        let mut rot_min = [0.0_f64; 12];
        for j in 0..12 {
            // np.roll(profile, i): element at (j + i) % 12 gets profile[j]
            rot_maj[(j + i) % 12] = MAJOR_PROFILE[j];
            rot_min[(j + i) % 12] = MINOR_PROFILE[j];
        }

        let c_maj = pearson_corr(&chroma, &rot_maj);
        let c_min = pearson_corr(&chroma, &rot_min);

        if !c_maj.is_nan() && c_maj > best_score {
            best_score = c_maj;
            best_key = NOTE_NAMES[i];
            best_mode = "Major";
        }
        if !c_min.is_nan() && c_min > best_score {
            best_score = c_min;
            best_key = NOTE_NAMES[i];
            best_mode = "Minor";
        }
    }

    (format!("{best_key} {best_mode}"), best_mode.to_string())
}

fn pearson_corr(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let mean_a = a.iter().sum::<f64>() / 12.0;
    let mean_b = b.iter().sum::<f64>() / 12.0;
    let mut num = 0.0_f64;
    let mut da2 = 0.0_f64;
    let mut db2 = 0.0_f64;
    for i in 0..12 {
        let da = a[i] - mean_a;
        let db = b[i] - mean_b;
        num += da * db;
        da2 += da * da;
        db2 += db * db;
    }
    let denom = (da2 * db2).sqrt();
    if denom <= 1e-12 {
        f64::NAN
    } else {
        num / denom
    }
}

/// Pure-Rust stationary spectral gating noise reduction (replaces Python `noisereduce`).
///
/// Estimates per-bin noise mean + std across all STFT frames (using the lowest-energy 20%
/// frames as stationary noise floor), builds a smooth spectral gain mask attenuated by
/// `prop_decrease`, and reconstructs the time-domain waveform via overlap-add iSTFT.
pub fn spectral_gate_noise_reduction(y: &[f32], prop_decrease: f64) -> Vec<f32> {
    let n_fft = 1024usize;
    let hop = 256usize;
    if y.len() < n_fft {
        return y.to_vec();
    }

    let prop = prop_decrease.clamp(0.1, 1.0);
    let pad = n_fft / 2;
    let mut padded = vec![0.0_f64; y.len() + 2 * pad];
    for (i, &s) in y.iter().enumerate() {
        padded[pad + i] = s as f64;
    }

    let window = hann_window(n_fft);
    let num_bins = n_fft / 2 + 1;
    let num_frames = (padded.len() - n_fft) / hop + 1;

    let mut planner = RealFftPlanner::<f64>::new();
    let r2c = planner.plan_fft_forward(n_fft);
    let c2r = planner.plan_fft_inverse(n_fft);

    let mut frames_spec: Vec<Vec<Complex<f64>>> = Vec::with_capacity(num_frames);
    let mut frame_energies: Vec<(usize, f64)> = Vec::with_capacity(num_frames);
    let mut input = vec![0.0_f64; n_fft];

    for f_idx in 0..num_frames {
        let start = f_idx * hop;
        let mut e = 0.0_f64;
        for i in 0..n_fft {
            let v = padded[start + i];
            e += v * v;
            input[i] = v * window[i];
        }
        let mut spec = r2c.make_output_vec();
        let _ = r2c.process(&mut input, &mut spec);
        frames_spec.push(spec);
        frame_energies.push((f_idx, e));
    }

    // Use quietest 20% of frames (at least 4) as stationary noise profile
    frame_energies.sort_by(|a, b| a.1.total_cmp(&b.1));
    let noise_count = 4usize.max(num_frames / 5).min(num_frames);
    let noise_indices: Vec<usize> = frame_energies
        .iter()
        .take(noise_count)
        .map(|&(idx, _)| idx)
        .collect();

    let mut thresh = vec![0.0_f64; num_bins];
    for b in 0..num_bins {
        let vals: Vec<f64> = noise_indices
            .iter()
            .map(|&fi| frames_spec[fi][b].norm())
            .collect();
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        let var = vals.iter().map(|&v| (v - mean) * (v - mean)).sum::<f64>() / vals.len() as f64;
        thresh[b] = mean + 1.5 * var.sqrt();
    }

    // Apply soft spectral gate and overlap-add iSTFT
    let mut out_buf = vec![0.0_f64; padded.len()];
    let mut norm_buf = vec![0.0_f64; padded.len()];
    let mut time_frame = vec![0.0_f64; n_fft];

    for f_idx in 0..num_frames {
        let spec = &mut frames_spec[f_idx];
        for b in 0..num_bins {
            let mag = spec[b].norm();
            let gain = if mag < thresh[b] && thresh[b] > 1e-12 {
                // Smooth attenuation down to (1 - prop)
                let ratio = (mag / thresh[b]).clamp(0.0, 1.0);
                (1.0 - prop) + prop * (ratio * ratio)
            } else {
                1.0
            };
            spec[b] *= gain;
        }

        // Enforce real-valued DC and Nyquist components for realfft inverse
        spec[0].im = 0.0;
        spec[num_bins - 1].im = 0.0;

        if c2r.process(spec, &mut time_frame).is_ok() {
            let start = f_idx * hop;
            let scale = 1.0 / n_fft as f64;
            for i in 0..n_fft {
                out_buf[start + i] += time_frame[i] * scale * window[i];
                norm_buf[start + i] += window[i] * window[i];
            }
        }
    }

    let mut result = vec![0.0_f32; y.len()];
    for i in 0..y.len() {
        let denom = norm_buf[pad + i];
        result[i] = if denom > 1e-8 {
            (out_buf[pad + i] / denom) as f32
        } else {
            y[i]
        };
    }
    result
}

/// Peak normalization to `-1.0 dB` (`0.89125`), matching `backend/app/services/dsp_service.py`.
pub fn normalize_peak(samples: &mut [f32]) {
    let max_peak = samples
        .iter()
        .map(|s| s.abs())
        .fold(0.0_f32, f32::max);
    if max_peak > 1e-6 {
        let factor = 0.89125_f32 / max_peak;
        for s in samples.iter_mut() {
            *s *= factor;
        }
    }
}

/// Generates normalized waveform peak overview (default 200 points) matching
/// `backend/app/services/audio_service.py::generate_waveform_peaks`.
pub fn generate_waveform_peaks(y: &[f32], num_points: usize) -> Vec<f64> {
    if y.is_empty() || num_points == 0 {
        return Vec::new();
    }
    let chunk_size = 1usize.max(y.len() / num_points);
    let mut peaks = Vec::with_capacity(num_points + 2);
    let mut i = 0;
    while i < y.len() {
        let end = (i + chunk_size).min(y.len());
        let max_chunk = y[i..end]
            .iter()
            .map(|s| s.abs() as f64)
            .fold(0.0_f64, f64::max);
        peaks.push(max_chunk);
        i += chunk_size;
    }

    let max_val = peaks
        .iter()
        .copied()
        .fold(0.0_f64, f64::max);
    let denom = if max_val > 0.0 { max_val } else { 1.0 };

    peaks
        .into_iter()
        .take(num_points)
        .map(|p| round_dec(p / denom, 3))
        .collect()
}

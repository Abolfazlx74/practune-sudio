//! Monophonic YIN transcription pipeline: adaptive energy gating, YIN frame tracking,
//! 1/2-frame sub-harmonic plunge de-glitching, rolling median smoothing, onset-aware note
//! segmentation, slide transition extraction, vibrato analysis, and suitability checks.
//!
//! Mirrors `backend/app/services/pitch_transcription.py::run_yin_transcription` & `analyze_vibrato`.

use practune_types::{NoteItem, PitchFrame, TransitionRegion, VibratoInfo};

use crate::spectral::detect_onsets;
use crate::yin::compute_yin_pitch;
use crate::{hz_to_midi, median, midi_to_hz, midi_to_note_info, percentile, rms_f32, round_dec};

/// Output tuple of a transcription engine prior to BPM/Key assembly.
pub struct EngineTranscriptionOutput {
    pub notes: Vec<NoteItem>,
    pub pitch_frames: Vec<PitchFrame>,
    pub transitions: Vec<TransitionRegion>,
    pub vibratos: Vec<VibratoInfo>,
    pub is_monophonic: bool,
    pub suitability_warning: Option<String>,
}

/// Analyzes vibrato rate (Hz) and peak-to-peak extent (cents) for a note's pitch frames.
/// Mirrors `pitch_transcription.py::analyze_vibrato`.
pub fn analyze_vibrato(seg_frames: &[PitchFrame], note_id: &str, note_midi: i32) -> VibratoInfo {
    if seg_frames.len() < 8 {
        return VibratoInfo {
            note_id: note_id.to_string(),
            rate_hz: 0.0,
            extent_cents: 0.0,
            has_vibrato: false,
        };
    }

    let cents_dev: Vec<f64> = seg_frames
        .iter()
        .map(|f| (f.midi - note_midi as f64) * 100.0)
        .collect();
    let mean_c = cents_dev.iter().sum::<f64>() / cents_dev.len() as f64;
    let cents_detrended: Vec<f64> = cents_dev.iter().map(|&c| c - mean_c).collect();

    let peak_to_peak = percentile(&cents_detrended, 90.0) - percentile(&cents_detrended, 10.0);
    let duration = seg_frames.last().unwrap().time - seg_frames[0].time;

    if duration <= 0.08 {
        return VibratoInfo {
            note_id: note_id.to_string(),
            rate_hz: 0.0,
            extent_cents: 0.0,
            has_vibrato: false,
        };
    }

    // Count sign changes matching `np.where(np.diff(np.sign(cents_detrended)))[0]`
    let sign = |v: f64| -> i8 {
        if v > 0.0 {
            1
        } else if v < 0.0 {
            -1
        } else {
            0
        }
    };
    let mut zero_crossings = 0usize;
    for w in cents_detrended.windows(2) {
        if sign(w[0]) != sign(w[1]) {
            zero_crossings += 1;
        }
    }

    let est_freq = (zero_crossings as f64 / 2.0) / duration;
    let has_vibrato = (3.8..=8.5).contains(&est_freq) && peak_to_peak >= 25.0;

    VibratoInfo {
        note_id: note_id.to_string(),
        rate_hz: if has_vibrato {
            round_dec(est_freq, 1)
        } else {
            0.0
        },
        extent_cents: if has_vibrato {
            round_dec(peak_to_peak, 1)
        } else {
            0.0
        },
        has_vibrato,
    }
}

/// Runs the complete DSP YIN transcription pipeline on mono audio samples `y` at sample rate `sr`.
pub fn run_yin_transcription(y: &[f32], sr: u32) -> EngineTranscriptionOutput {
    let hop_length = 512usize;
    let frame_length = 2048usize;

    if y.len() < frame_length {
        return EngineTranscriptionOutput {
            notes: Vec::new(),
            pitch_frames: Vec::new(),
            transitions: Vec::new(),
            vibratos: Vec::new(),
            is_monophonic: true,
            suitability_warning: None,
        };
    }

    let num_frames = (y.len() - frame_length) / hop_length;
    if num_frames == 0 {
        return EngineTranscriptionOutput {
            notes: Vec::new(),
            pitch_frames: Vec::new(),
            transitions: Vec::new(),
            vibratos: Vec::new(),
            is_monophonic: true,
            suitability_warning: None,
        };
    }

    // Adaptive energy gate threshold
    let rms_values: Vec<f64> = (0..num_frames)
        .map(|i| {
            let start = i * hop_length;
            rms_f32(&y[start..start + frame_length])
        })
        .collect();

    let peak_rms = rms_values.iter().copied().fold(0.0_f64, f64::max);
    let mut sorted_rms = rms_values.clone();
    sorted_rms.sort_by(|a, b| a.total_cmp(b));
    let noise_floor = sorted_rms[(sorted_rms.len() as f64 * 0.10) as usize];
    let energy_threshold = 0.003_f64.max((peak_rms * 0.04).min(noise_floor * 2.0 + 0.002));

    // Per-frame YIN pitch tracking (parallelized on native builds, sequential on WASM)
    let raw_frames: Vec<Option<PitchFrame>> = {
        #[cfg(feature = "parallel")]
        {
            use rayon::prelude::*;
            (0..num_frames)
                .into_par_iter()
                .map(|i| {
                    if rms_values[i] < energy_threshold {
                        return None;
                    }
                    let start = i * hop_length;
                    let chunk = &y[start..start + frame_length];
                    let t = (start + frame_length / 2) as f64 / sr as f64;
                    let (freq, conf) = compute_yin_pitch(chunk, sr, 65.4, 2093.0, 0.15);
                    if freq > 50.0 && conf > 0.40 {
                        let midi_val = hz_to_midi(freq);
                        Some(PitchFrame {
                            time: round_dec(t, 3),
                            frequency: round_dec(freq, 2),
                            midi: round_dec(midi_val, 2),
                            confidence: round_dec(conf, 2),
                        })
                    } else {
                        None
                    }
                })
                .collect()
        }
        #[cfg(not(feature = "parallel"))]
        {
            (0..num_frames)
                .map(|i| {
                    if rms_values[i] < energy_threshold {
                        return None;
                    }
                    let start = i * hop_length;
                    let chunk = &y[start..start + frame_length];
                    let t = (start + frame_length / 2) as f64 / sr as f64;
                    let (freq, conf) = compute_yin_pitch(chunk, sr, 65.4, 2093.0, 0.15);
                    if freq > 50.0 && conf > 0.40 {
                        let midi_val = hz_to_midi(freq);
                        Some(PitchFrame {
                            time: round_dec(t, 3),
                            frequency: round_dec(freq, 2),
                            midi: round_dec(midi_val, 2),
                            confidence: round_dec(conf, 2),
                        })
                    } else {
                        None
                    }
                })
                .collect()
        }
    };

    let mut pitch_frames: Vec<PitchFrame> = raw_frames.into_iter().flatten().collect();
    if pitch_frames.is_empty() {
        return EngineTranscriptionOutput {
            notes: Vec::new(),
            pitch_frames: Vec::new(),
            transitions: Vec::new(),
            vibratos: Vec::new(),
            is_monophonic: true,
            suitability_warning: None,
        };
    }

    // De-glitch: remove transient 1-frame or 2-frame sub-harmonic plunges (> 6 semitones)
    let n_p = pitch_frames.len();
    let mut cleaned_frames: Vec<PitchFrame> = Vec::with_capacity(n_p);
    let mut i = 0usize;
    while i < n_p {
        let curr = &pitch_frames[i];
        let prev_f = cleaned_frames.last();
        let next_f = pitch_frames.get(i + 1);
        let next2_f = pitch_frames.get(i + 2);

        if let (Some(pf), Some(nf), Some(n2f)) = (prev_f, next_f, next2_f) {
            if (curr.time - pf.time).abs() < 0.06
                && (pf.midi - curr.midi > 6.0)
                && (n2f.midi - curr.midi > 6.0)
                && (pf.midi - nf.midi > 6.0)
                && (n2f.midi - nf.midi > 6.0)
                && (pf.midi - n2f.midi).abs() <= 10.0
            {
                i += 2;
                continue;
            }
        }

        if let (Some(pf), Some(nf)) = (prev_f, next_f) {
            if (curr.time - pf.time).abs() < 0.06
                && (nf.time - curr.time).abs() < 0.06
                && (pf.midi - curr.midi > 6.0)
                && (nf.midi - curr.midi > 6.0)
                && (pf.midi - nf.midi).abs() <= 10.0
            {
                i += 1;
                continue;
            }
        }

        cleaned_frames.push(curr.clone());
        i += 1;
    }

    pitch_frames = cleaned_frames;
    if pitch_frames.is_empty() {
        return EngineTranscriptionOutput {
            notes: Vec::new(),
            pitch_frames: Vec::new(),
            transitions: Vec::new(),
            vibratos: Vec::new(),
            is_monophonic: true,
            suitability_warning: None,
        };
    }

    let onset_times: Vec<f64> = detect_onsets(y, sr, hop_length)
        .into_iter()
        .map(|t| round_dec(t, 2))
        .collect();

    // Rolling median filter (window 3)
    let smoothed_midis: Vec<f64> = (0..pitch_frames.len())
        .map(|k| {
            let lo = k.saturating_sub(1);
            let hi = (k + 2).min(pitch_frames.len());
            let win: Vec<f64> = pitch_frames[lo..hi].iter().map(|f| f.midi).collect();
            median(&win)
        })
        .collect();

    // Segment pitch frames into discrete musical notes
    let mut notes: Vec<NoteItem> = Vec::new();
    let mut vibratos: Vec<VibratoInfo> = Vec::new();
    let mut current_segment: Vec<PitchFrame> = Vec::new();

    let commit_segment = |seg: &[PitchFrame],
                          notes: &mut Vec<NoteItem>,
                          vibratos: &mut Vec<VibratoInfo>| {
        if seg.is_empty() {
            return;
        }
        let seg_duration = seg.last().unwrap().time - seg[0].time;
        if seg_duration < 0.05 {
            return;
        }
        let midis: Vec<f64> = seg.iter().map(|f| f.midi).collect();
        let med_midi = median(&midis);
        let rounded_midi = med_midi.round() as i32;
        let (note_name, octave, cents_dev) = midi_to_note_info(med_midi);
        let freq = midi_to_hz(rounded_midi as f64);
        let conf = seg.iter().map(|f| f.confidence).sum::<f64>() / seg.len() as f64;
        let note_uid = format!("n_{:06}_{}", (seg[0].time * 1000.0) as i64, rounded_midi);

        notes.push(NoteItem {
            id: note_uid.clone(),
            midi: rounded_midi,
            note_name,
            octave,
            start: round_dec(seg[0].time, 3),
            end: round_dec(seg.last().unwrap().time, 3),
            duration: round_dec(seg_duration.max(0.04), 3),
            confidence: round_dec(conf, 2),
            frequency: round_dec(freq, 1),
            cents_deviation: cents_dev,
        });

        let vib = analyze_vibrato(seg, &note_uid, rounded_midi);
        if vib.has_vibrato {
            vibratos.push(vib);
        }
    };

    for (idx, frame) in pitch_frames.iter().enumerate() {
        if current_segment.is_empty() {
            current_segment.push(frame.clone());
            continue;
        }
        let prev_frame = current_segment.last().unwrap();
        let time_gap = frame.time - prev_frame.time;
        let smooth_jump = (smoothed_midis[idx] - smoothed_midis[idx - 1]).abs();
        let is_onset = onset_times.iter().any(|&ot| (frame.time - ot).abs() < 0.04);

        let should_split =
            (time_gap > 0.080) || (smooth_jump >= 0.75) || (is_onset && smooth_jump >= 0.45);
        if should_split {
            commit_segment(&current_segment, &mut notes, &mut vibratos);
            current_segment.clear();
            current_segment.push(frame.clone());
        } else {
            current_segment.push(frame.clone());
        }
    }
    if !current_segment.is_empty() {
        commit_segment(&current_segment, &mut notes, &mut vibratos);
    }

    // Detect pitch transitions (slides / portamento between consecutive notes)
    let mut transitions: Vec<TransitionRegion> = Vec::new();
    for w in notes.windows(2) {
        let (n1, n2) = (&w[0], &w[1]);
        let gap_start = n1.end;
        let gap_end = n2.start;
        let inter_frames: Vec<&PitchFrame> = pitch_frames
            .iter()
            .filter(|f| f.time >= gap_start - 0.04 && f.time <= gap_end + 0.04)
            .collect();
        if !inter_frames.is_empty() && (n2.midi - n1.midi).abs() >= 1 {
            transitions.push(TransitionRegion {
                start: round_dec(inter_frames[0].time, 3),
                end: round_dec(inter_frames.last().unwrap().time, 3),
                from_note: Some(n1.note_name.clone()),
                to_note: Some(n2.note_name.clone()),
                from_midi: Some(n1.midi as f64),
                to_midi: Some(n2.midi as f64),
                transition_type: "slide".to_string(),
            });
        }
    }

    // Audio suitability & polyphony analysis
    let mut is_monophonic = true;
    let mut suitability_warning = None;
    if pitch_frames.len() >= 15 {
        let jumps: Vec<f64> = pitch_frames
            .windows(2)
            .map(|w| (w[1].midi - w[0].midi).abs())
            .collect();
        let erratic_jumps = jumps.iter().filter(|&&j| j >= 7.0).count();
        let erratic_ratio = erratic_jumps as f64 / jumps.len() as f64;
        let avg_conf =
            pitch_frames.iter().map(|f| f.confidence).sum::<f64>() / pitch_frames.len() as f64;
        if erratic_ratio > 0.35 && avg_conf < 0.65 {
            is_monophonic = false;
            suitability_warning = Some(
                "Audio appears to contain polyphonic accompaniment, dense chords, or background instrumentation. For highest pitch-tracking and scoring accuracy, solo vocal or single-instrument audio is recommended.".to_string(),
            );
        }
    }

    EngineTranscriptionOutput {
        notes,
        pitch_frames,
        transitions,
        vibratos,
        is_monophonic,
        suitability_warning,
    }
}

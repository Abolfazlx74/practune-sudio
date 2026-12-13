//! Non-destructive NewTone-style pitch correction and melody smoothing.
//! Mirrors `backend/app/services/pitch_correction.py::simplify_and_correct_pitch`.

use practune_types::{CorrectionRequest, NoteItem, PitchFrame, TranscriptionResult};

use crate::{midi_to_hz, round_dec};

/// Pulls note centers toward exact semitones (`pitch_center_strength`) and smooths
/// vibrato/jitter along the continuous pitch contour (`pitch_variation_reduction`).
pub fn simplify_and_correct_pitch(
    transcription: &TranscriptionResult,
    options: &CorrectionRequest,
) -> TranscriptionResult {
    let center_strength = options.pitch_center_strength.clamp(0.0, 1.0);
    let variation_reduction = options.pitch_variation_reduction.clamp(0.0, 1.0);

    let mut corrected = transcription.clone();

    // 1. Correct discrete notes
    corrected.notes = corrected
        .notes
        .iter()
        .map(|note| {
            let mut n: NoteItem = note.clone();
            n.cents_deviation = round_dec(note.cents_deviation * (1.0 - center_strength), 1);
            n
        })
        .collect();

    // 2. Correct continuous pitch contour
    if !corrected.pitch_contour.is_empty() {
        let midi_values: Vec<f64> = corrected.pitch_contour.iter().map(|f| f.midi).collect();

        // A) Pitch Center Snap
        let centered_midis: Vec<f64> = midi_values
            .iter()
            .map(|&m| m + center_strength * (m.round() - m))
            .collect();

        // B) Pitch Variation Reduction via moving average convolution (mode="same")
        let final_midis: Vec<f64> = if variation_reduction > 0.0 {
            let mut window_size = (3.0 + variation_reduction * 10.0) as usize;
            if window_size % 2 == 0 {
                window_size += 1;
            }
            let smoothed = convolve_same_boxcar(&centered_midis, window_size);
            centered_midis
                .iter()
                .zip(smoothed.iter())
                .map(|(&c, &s)| c * (1.0 - variation_reduction) + s * variation_reduction)
                .collect()
        } else {
            centered_midis
        };

        corrected.pitch_contour = corrected
            .pitch_contour
            .iter()
            .zip(final_midis.iter())
            .map(|(frame, &final_m)| {
                let new_freq = midi_to_hz(final_m);
                PitchFrame {
                    time: frame.time,
                    frequency: round_dec(new_freq, 2),
                    midi: round_dec(final_m, 2),
                    confidence: frame.confidence,
                }
            })
            .collect();
    }

    corrected
}

/// Replicates `numpy.convolve(signal, np.ones(w)/w, mode="same")` with zero-padding at edges.
fn convolve_same_boxcar(signal: &[f64], window_size: usize) -> Vec<f64> {
    let n = signal.len();
    let half = window_size / 2;
    let w_f = window_size as f64;
    let mut out = vec![0.0_f64; n];
    for i in 0..n {
        let mut sum = 0.0_f64;
        for k in 0..window_size {
            let idx_isize = i as isize + k as isize - half as isize;
            if idx_isize >= 0 && (idx_isize as usize) < n {
                sum += signal[idx_isize as usize];
            }
        }
        out[i] = sum / w_f;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_cents_deviation_to_zero_at_full_strength() {
        let tr = TranscriptionResult {
            audio_id: "test".into(),
            notes: vec![NoteItem {
                id: "n1".into(),
                midi: 60,
                note_name: "C5".into(),
                octave: 5,
                start: 0.0,
                end: 1.0,
                duration: 1.0,
                confidence: 0.9,
                frequency: 261.6,
                cents_deviation: 24.5,
            }],
            pitch_contour: vec![
                PitchFrame {
                    time: 0.1,
                    frequency: 265.0,
                    midi: 60.22,
                    confidence: 0.9,
                },
                PitchFrame {
                    time: 0.2,
                    frequency: 260.0,
                    midi: 59.89,
                    confidence: 0.9,
                },
            ],
            transitions: vec![],
            vibratos: vec![],
            bpm: 120.0,
            key_estimate: "C Major".into(),
            scale_estimate: "Major".into(),
            duration: 1.0,
            confidence_overall: 0.9,
            transcription_engine: "DSP YIN".into(),
            pipeline_version: Some("2.7.0".into()),
            is_monophonic: Some(true),
            audio_suitability_warning: None,
        };
        let out = simplify_and_correct_pitch(
            &tr,
            &CorrectionRequest {
                pitch_center_strength: 1.0,
                pitch_variation_reduction: 0.0,
            },
        );
        assert_eq!(out.notes[0].cents_deviation, 0.0);
        assert_eq!(out.pitch_contour[0].midi, 60.0);
        assert_eq!(out.pitch_contour[1].midi, 60.0);
    }
}

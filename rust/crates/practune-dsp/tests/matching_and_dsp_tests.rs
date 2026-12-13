//! Comprehensive Unit, DSP, Matching, and Edge-Case Test Suite for `practune-dsp`.
//!
//! Mirrors and extends all scenarios from `backend/tests/test_audio_matching.py`.

use practune_dsp::correction::simplify_and_correct_pitch;
use practune_dsp::evaluation::evaluate_performance;
use practune_dsp::spectral::{detect_onsets, estimate_key_chroma, generate_waveform_peaks};
use practune_dsp::tempo::estimate_bpm_tempo;
use practune_dsp::transcription_yin::run_yin_transcription;
use practune_dsp::wav_codec::encode_wav_pcm16;
use practune_dsp::yin::{compute_yin_pitch, yin_detect_realtime};
use practune_dsp::{hz_to_midi, midi_to_hz, midi_to_note_info};
use practune_types::{
    CorrectionRequest, EvaluationRequest, NoteItem, PitchFrame, TranscriptionResult,
};

fn make_eval_req(
    reference_notes: Vec<NoteItem>,
    performance_pitches: Vec<PitchFrame>,
    tolerance_cents: f64,
    studio_type: &str,
    practice_mode: &str,
) -> EvaluationRequest {
    EvaluationRequest {
        reference_notes,
        performance_pitches,
        tolerance_cents,
        studio_type: studio_type.to_string(),
        practice_mode: practice_mode.to_string(),
        transitions: Some(Vec::new()),
        evaluation_mode: "live".to_string(),
    }
}

/// Generates a clean monophonic synthetic 6-note C-major vocal/melody arpeggio (22050 Hz)
/// with slight natural gaps between notes for deterministic testing.
fn synthesize_melody_signal(sr: u32) -> Vec<f32> {
    // True C-major arpeggio (intervals >= 3 semitones so +2st transposition never collides)
    let midi_seq = [60, 64, 67, 72, 67, 64];
    let note_dur = 0.45_f64;
    let gap_dur = 0.08_f64;
    let total_dur = 0.15 + midi_seq.len() as f64 * (note_dur + gap_dur) + 0.15;
    let n_samples = (total_dur * sr as f64) as usize;
    let mut y = vec![0.0_f32; n_samples];

    for (idx, &midi) in midi_seq.iter().enumerate() {
        let freq = midi_to_hz(midi as f64);
        let start_s = 0.15 + idx as f64 * (note_dur + gap_dur);
        let s0 = (start_s * sr as f64) as usize;
        let len = (note_dur * sr as f64) as usize;
        let fade = (0.015 * sr as f64) as usize;
        for i in 0..len {
            if s0 + i >= n_samples {
                break;
            }
            let t = i as f64 / sr as f64;
            let env = if i < fade {
                i as f64 / fade as f64
            } else if i + fade > len {
                (len - i) as f64 / fade as f64
            } else {
                1.0
            };
            let val = 0.65 * (2.0 * std::f64::consts::PI * freq * t).sin()
                + 0.22 * (2.0 * std::f64::consts::PI * 2.0 * freq * t).sin()
                + 0.08 * (2.0 * std::f64::consts::PI * 3.0 * freq * t).sin();
            y[s0 + i] = (val * env * 0.85) as f32;
        }
    }
    y
}

fn demo_reference() -> (Vec<NoteItem>, Vec<PitchFrame>) {
    let sr = 22050u32;
    let y = synthesize_melody_signal(sr);
    let out = run_yin_transcription(&y, sr);
    assert!(
        out.notes.len() >= 5,
        "Expected >= 5 transcribed notes from synthetic arpeggio, got {}",
        out.notes.len()
    );
    (out.notes, out.pitch_frames)
}

#[test]
fn test_midi_hz_roundtrip_and_note_info() {
    assert!((midi_to_hz(69.0) - 440.0).abs() < 1e-6);
    assert!((hz_to_midi(440.0) - 69.0).abs() < 1e-6);
    assert!((midi_to_hz(60.0) - 261.625565).abs() < 1e-3);

    // Practune follows FL Studio / Yamaha octave numbering: MIDI 69 = A5, MIDI 60 = C5
    let (name, octave, cents) = midi_to_note_info(69.0);
    assert_eq!(name, "A5");
    assert_eq!(octave, 5);
    assert!(cents.abs() < 1e-3);

    let (name_c5, oct_c5, cents_c5) = midi_to_note_info(60.25);
    assert_eq!(name_c5, "C5");
    assert_eq!(oct_c5, 5);
    assert!((cents_c5 - 25.0).abs() < 0.2);
}

#[test]
fn test_yin_single_frame_and_realtime_accuracy() {
    let sr = 22050u32;
    let freq_target = 440.0_f64;
    let frame: Vec<f32> = (0..2048)
        .map(|i| (2.0 * std::f64::consts::PI * freq_target * i as f64 / sr as f64).sin() as f32)
        .collect();
    let (f0, conf) = compute_yin_pitch(&frame, sr, 60.0, 1200.0, 0.15);
    assert!((f0 - freq_target).abs() < 1.5, "got {} Hz", f0);
    assert!(conf > 0.9, "got conf {}", conf);

    let sr_rt = 44100.0_f32;
    let frame_rt: Vec<f32> = (0..2048)
        .map(|i| (2.0 * std::f32::consts::PI * 329.63 * i as f32 / sr_rt).sin())
        .collect();
    let (f0_rt, conf_rt) = yin_detect_realtime(&frame_rt, sr_rt);
    assert!((f0_rt - 329.63).abs() < 2.0, "got {} Hz", f0_rt);
    assert!(conf_rt > 0.9, "got conf {}", conf_rt);
}

#[test]
fn test_scenario_1_identical_audio_self_match() {
    let (notes, contour) = demo_reference();
    let req = make_eval_req(notes, contour, 50.0, "vocal", "full");
    let resp = evaluate_performance(&req);
    assert!(resp.overall_score >= 98.0, "got {}", resp.overall_score);
    assert!(resp.pitch_accuracy >= 95.0, "got {}", resp.pitch_accuracy);
    assert!(resp.timing_accuracy >= 98.0, "got {}", resp.timing_accuracy);
    assert_eq!(resp.note_coverage, 100.0);
    assert_eq!(resp.missed_notes_count, 0);
}

#[test]
fn test_scenario_2_small_time_offset_positive_and_negative() {
    let (notes, contour) = demo_reference();

    let delayed: Vec<PitchFrame> = contour
        .iter()
        .map(|f| PitchFrame {
            time: ((f.time + 0.10) * 1000.0).round() / 1000.0,
            ..f.clone()
        })
        .collect();
    let resp_pos = evaluate_performance(&make_eval_req(
        notes.clone(),
        delayed,
        50.0,
        "vocal",
        "full",
    ));
    assert!(
        (resp_pos.alignment_offset_ms - 100.0).abs() <= 25.0,
        "offset={}",
        resp_pos.alignment_offset_ms
    );
    assert!(resp_pos.overall_score >= 95.0, "score={}", resp_pos.overall_score);
    assert_eq!(resp_pos.note_coverage, 100.0);

    let early: Vec<PitchFrame> = contour
        .iter()
        .map(|f| PitchFrame {
            time: (((f.time - 0.08).max(0.0)) * 1000.0).round() / 1000.0,
            ..f.clone()
        })
        .collect();
    let resp_neg = evaluate_performance(&make_eval_req(notes, early, 50.0, "vocal", "full"));
    assert!(
        (resp_neg.alignment_offset_ms - (-80.0)).abs() <= 25.0,
        "offset={}",
        resp_neg.alignment_offset_ms
    );
    assert!(resp_neg.overall_score >= 95.0, "score={}", resp_neg.overall_score);
}

#[test]
fn test_scenario_3_tempo_variation_5_percent_slower() {
    let (notes, contour) = demo_reference();
    let slower: Vec<PitchFrame> = contour
        .iter()
        .map(|f| PitchFrame {
            time: ((f.time * 1.05) * 1000.0).round() / 1000.0,
            ..f.clone()
        })
        .collect();
    let resp = evaluate_performance(&make_eval_req(notes, slower, 50.0, "vocal", "full"));
    assert!(resp.overall_score >= 90.0, "score={}", resp.overall_score);
    assert!(resp.note_coverage >= 90.0, "cov={}", resp.note_coverage);
}

#[test]
fn test_scenario_4_incorrect_notes_plus_2_semitones() {
    let (notes, contour) = demo_reference();
    let wrong: Vec<PitchFrame> = contour
        .iter()
        .map(|f| PitchFrame {
            time: f.time,
            frequency: f.frequency * 2.0_f64.powf(2.0 / 12.0),
            midi: f.midi + 2.0,
            confidence: f.confidence,
        })
        .collect();
    let resp = evaluate_performance(&make_eval_req(notes, wrong, 50.0, "vocal", "full"));
    assert!(resp.pitch_accuracy <= 20.0, "pitch={}", resp.pitch_accuracy);
    assert!(resp.note_coverage <= 20.0, "cov={}", resp.note_coverage);
    assert!(resp.overall_score <= 45.0, "score={}", resp.overall_score);
}

#[test]
fn test_scenario_5_missing_half_notes() {
    let (notes, contour) = demo_reference();
    let half_time = notes[notes.len() / 2].start;
    let missing: Vec<PitchFrame> = contour.into_iter().filter(|f| f.time < half_time).collect();
    let n_total = notes.len();
    let resp = evaluate_performance(&make_eval_req(notes, missing, 50.0, "vocal", "full"));
    assert!(resp.missed_notes_count >= (n_total / 2).saturating_sub(1));
    assert!((40.0..=60.0).contains(&resp.note_coverage), "cov={}", resp.note_coverage);
    assert!(resp.overall_score <= 65.0, "score={}", resp.overall_score);
}

#[test]
fn test_scenario_6_severe_timing_shift_1_5s() {
    let (notes, contour) = demo_reference();
    let late: Vec<PitchFrame> = contour
        .iter()
        .map(|f| PitchFrame {
            time: ((f.time + 1.5) * 1000.0).round() / 1000.0,
            ..f.clone()
        })
        .collect();
    let resp = evaluate_performance(&make_eval_req(notes, late, 50.0, "vocal", "full"));
    assert!(resp.overall_score <= 50.0, "score={}", resp.overall_score);
}

#[test]
fn test_scenario_7_silence_and_low_confidence_noise() {
    let (notes, _) = demo_reference();
    let n_total = notes.len();

    let resp_empty = evaluate_performance(&make_eval_req(
        notes.clone(),
        vec![],
        50.0,
        "vocal",
        "full",
    ));
    assert_eq!(resp_empty.overall_score, 0.0);
    assert_eq!(resp_empty.note_coverage, 0.0);
    assert_eq!(resp_empty.missed_notes_count, n_total);

    let noise: Vec<PitchFrame> = (0..20)
        .map(|i| PitchFrame {
            time: 0.1 * i as f64,
            frequency: 220.0,
            midi: 57.0,
            confidence: 0.2,
        })
        .collect();
    let resp_noise = evaluate_performance(&make_eval_req(notes, noise, 50.0, "vocal", "full"));
    assert_eq!(resp_noise.overall_score, 0.0);
}

#[test]
fn test_scenario_10_deterministic_reproducibility() {
    let (notes, contour) = demo_reference();
    let req = make_eval_req(notes, contour, 50.0, "vocal", "full");
    let first = evaluate_performance(&req).overall_score;
    for _ in 0..10 {
        assert_eq!(evaluate_performance(&req).overall_score, first);
    }
}

#[test]
fn test_scenario_11_and_12_instrument_mode_and_transition_immunity() {
    let (notes, contour) = demo_reference();

    let resp = evaluate_performance(&make_eval_req(
        notes.clone(),
        contour.clone(),
        70.0,
        "instrument",
        "full",
    ));
    assert_eq!(resp.overall_score, 100.0);
    assert_eq!(resp.pitch_accuracy, 100.0);
    assert_eq!(resp.timing_accuracy, 100.0);
    assert_eq!(resp.note_coverage, 100.0);

    let mut noisy = contour;
    for n in &notes {
        noisy.push(PitchFrame {
            time: (n.start - 0.03).max(0.0),
            frequency: 220.0,
            midi: 57.0,
            confidence: 0.75,
        });
        noisy.push(PitchFrame {
            time: n.end + 0.03,
            frequency: 330.0,
            midi: 64.0,
            confidence: 0.70,
        });
    }
    noisy.sort_by(|a, b| a.time.total_cmp(&b.time));

    let resp_immune = evaluate_performance(&make_eval_req(
        notes,
        noisy,
        70.0,
        "instrument",
        "full",
    ));
    assert!(resp_immune.overall_score >= 98.0, "score={}", resp_immune.overall_score);
    assert_eq!(resp_immune.note_coverage, 100.0);
}

#[test]
fn test_scenario_13_note_to_note_mode() {
    let (notes, contour) = demo_reference();
    let target = notes[0].clone();
    let frames: Vec<PitchFrame> = contour
        .into_iter()
        .filter(|f| f.time >= target.start - 0.05 && f.time <= target.end + 0.05)
        .collect();
    let resp = evaluate_performance(&make_eval_req(
        vec![target],
        frames,
        70.0,
        "instrument",
        "note",
    ));
    assert!(resp.overall_score >= 95.0, "score={}", resp.overall_score);
    assert_eq!(resp.note_coverage, 100.0);
    assert_eq!(resp.note_scores.len(), 1);
    assert!(resp.note_scores[0].is_hit);
}

#[test]
fn test_scenario_14_instrument_mode_missed_notes() {
    let (notes, _) = demo_reference();
    let first = &notes[0];
    let frames: Vec<PitchFrame> = (0..12)
        .map(|i| PitchFrame {
            time: first.start + i as f64 * 0.02,
            frequency: first.frequency,
            midi: first.midi as f64,
            confidence: 0.9,
        })
        .collect();
    let resp = evaluate_performance(&make_eval_req(
        notes,
        frames,
        70.0,
        "instrument",
        "full",
    ));
    assert!(resp.overall_score > 0.0);
    assert!(resp.missed_notes_count > 0);
    assert!(!resp.feedback.is_empty());
}

#[test]
fn test_scenario_16_polyphonic_chord_evaluation() {
    let note_c4 = NoteItem {
        id: "n1".into(),
        midi: 60,
        note_name: "C4".into(),
        octave: 4,
        start: 1.0,
        end: 2.0,
        duration: 1.0,
        confidence: 1.0,
        frequency: 261.63,
        cents_deviation: 0.0,
    };
    let note_g4 = NoteItem {
        id: "n2".into(),
        midi: 67,
        note_name: "G4".into(),
        octave: 4,
        start: 1.0,
        end: 2.0,
        duration: 1.0,
        confidence: 1.0,
        frequency: 392.0,
        cents_deviation: 0.0,
    };
    let chord = vec![note_c4, note_g4];

    let perf_c4: Vec<PitchFrame> = (0..18)
        .map(|i| PitchFrame {
            time: 1.0 + i as f64 * 0.05,
            frequency: 261.63,
            midi: 60.0,
            confidence: 0.95,
        })
        .collect();
    let resp_partial = evaluate_performance(&make_eval_req(
        chord.clone(),
        perf_c4,
        70.0,
        "instrument",
        "full",
    ));
    assert!(resp_partial.missed_notes_count >= 1);
    assert!(resp_partial.note_scores.iter().any(|s| s.target_note == "C4" && s.is_hit));

    let mut perf_both = Vec::new();
    for i in 0..18 {
        let t = 1.0 + i as f64 * 0.05;
        perf_both.push(PitchFrame {
            time: t,
            frequency: 261.63,
            midi: 60.0,
            confidence: 0.9,
        });
        perf_both.push(PitchFrame {
            time: t,
            frequency: 392.0,
            midi: 67.0,
            confidence: 0.9,
        });
    }
    let resp_full = evaluate_performance(&make_eval_req(
        chord,
        perf_both,
        70.0,
        "instrument",
        "full",
    ));
    assert!(resp_full.overall_score >= 90.0, "score={}", resp_full.overall_score);
    assert!(resp_full.note_scores.iter().all(|s| s.is_hit));
}

#[test]
fn test_newtone_pitch_correction_reduces_cents_deviation() {
    let base = TranscriptionResult {
        audio_id: "test".into(),
        notes: vec![NoteItem {
            id: "n1".into(),
            midi: 60,
            note_name: "C4".into(),
            octave: 4,
            start: 0.5,
            end: 1.5,
            duration: 1.0,
            confidence: 0.95,
            frequency: 265.0,
            cents_deviation: 22.0,
        }],
        pitch_contour: (0..25)
            .map(|i| PitchFrame {
                time: 0.5 + i as f64 * 0.04,
                frequency: 265.0,
                midi: 60.25 + if i % 2 == 0 { 0.05 } else { -0.05 },
                confidence: 0.9,
            })
            .collect(),
        transitions: vec![],
        vibratos: vec![],
        bpm: 120.0,
        key_estimate: "C Major".into(),
        scale_estimate: "Major".into(),
        duration: 2.0,
        confidence_overall: 0.95,
        is_monophonic: Some(true),
        audio_suitability_warning: None,
        transcription_engine: "DSP YIN & Onset Tracker".into(),
        pipeline_version: Some("test".into()),
    };
    let corrected = simplify_and_correct_pitch(
        &base,
        &CorrectionRequest {
            pitch_center_strength: 0.8,
            pitch_variation_reduction: 0.6,
        },
    );
    assert_eq!(corrected.notes.len(), 1);
    assert!(corrected.notes[0].cents_deviation.abs() < base.notes[0].cents_deviation.abs());
    assert_eq!(corrected.pitch_contour.len(), base.pitch_contour.len());
    // Middle frame (away from boxcar zero-padding boundary) snaps closer to integer MIDI 60.0
    let mid = base.pitch_contour.len() / 2;
    assert!(
        (corrected.pitch_contour[mid].midi - 60.0).abs()
            < (base.pitch_contour[mid].midi - 60.0).abs()
    );
}

#[test]
fn test_edge_cases_empty_silence_short_audio_and_wav_encoding() {
    let sr = 22050u32;

    let empty_yin = run_yin_transcription(&[], sr);
    assert!(empty_yin.notes.is_empty());
    assert!(empty_yin.pitch_frames.is_empty());
    assert_eq!(estimate_bpm_tempo(&[], sr, None), 120.0);
    assert_eq!(detect_onsets(&[], sr, 512), vec![0.0]);
    assert!(generate_waveform_peaks(&[], 100).is_empty());

    let silence = vec![0.0_f32; sr as usize];
    let sil_yin = run_yin_transcription(&silence, sr);
    assert!(sil_yin.notes.is_empty());
    assert_eq!(estimate_bpm_tempo(&silence, sr, None), 120.0);
    let (key, scale) = estimate_key_chroma(&silence, sr);
    assert_eq!(key, "C Major");
    assert_eq!(scale, "Major");

    let tiny = vec![0.1_f32; 100];
    let tiny_yin = run_yin_transcription(&tiny, sr);
    assert!(tiny_yin.notes.is_empty() && tiny_yin.pitch_frames.is_empty());

    let sig = synthesize_melody_signal(sr);
    let wav_bytes = encode_wav_pcm16(&sig, sr);
    assert_eq!(&wav_bytes[0..4], b"RIFF");
    assert_eq!(&wav_bytes[8..12], b"WAVE");
    assert_eq!(wav_bytes.len(), 44 + sig.len() * 2);
}

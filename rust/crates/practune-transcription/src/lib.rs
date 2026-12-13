//! Polyphonic (Spotify Basic Pitch via `basic-pitch-rs`) & Monophonic (DSP YIN)
//! transcription orchestrator, plus imported-recording evaluation.
//!
//! Integrates `https://github.com/AThevon/basic-pitch-rs.git` with Practune's exact
//! domain post-processing (range/glitch pruning, harmonic ghost pruning, fragment
//! merging, polyphony detection, transition regions, vibrato analysis, and hybrid BPM).

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::OnceLock;
use std::thread::available_parallelism;

use basic_pitch::{BasicPitch, NoteParams, TrimMode};
use practune_audio_io::{decode_audio_file, remove_dc_bias_copy};
use practune_dsp::evaluation::evaluate_performance;
use practune_dsp::spectral::estimate_key_chroma;
use practune_dsp::tempo::estimate_bpm_tempo;
use practune_dsp::transcription_yin::{
    EngineTranscriptionOutput, analyze_vibrato, run_yin_transcription,
};
use practune_dsp::{NOTE_NAMES, midi_to_hz, midi_to_note_info, round_dec};
use practune_storage::{StorageError, StorageManager};
use practune_types::{
    DEFAULT_SAMPLE_RATE, EvaluationRequest, EvaluationResponse, NoteItem, PIPELINE_VERSION,
    PitchFrame, TranscriptionResult, TransitionRegion, VibratoInfo,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TranscriptionError {
    #[error("Audio file not found: {0}")]
    NotFound(String),
    #[error("Storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("Audio I/O error: {0}")]
    AudioIo(#[from] practune_audio_io::AudioIoError),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Transcription failed: {0}")]
    Internal(String),
}

static BASIC_PITCH_MODEL: OnceLock<Result<BasicPitch, String>> = OnceLock::new();

/// Thread-safe lazy preloader & in-memory cache for the `basic-pitch-rs` model
/// (bundled official `nmp.onnx` running on pure-Rust `tract`, multi-threaded across CPU cores).
pub fn get_basic_pitch_model() -> Result<&'static BasicPitch, String> {
    BASIC_PITCH_MODEL
        .get_or_init(|| {
            let cores = available_parallelism().unwrap_or(NonZeroUsize::MIN);
            BasicPitch::new()
                .map(|bp| bp.with_trim_mode(TrimMode::V0_4_0).with_threads(cores))
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Runs Spotify Basic Pitch via `basic-pitch-rs` on mono 22,050 Hz samples (`raw_y`)
/// and applies Practune's exact post-processing (harmonic ghost pruning, fragment merging,
/// 25ms contour generation, polyphony check, transitions, vibratos).
///
/// Falls back gracefully to DSP YIN if neural inference fails or yields no notes.
pub fn run_basic_pitch_transcription(
    raw_y: &[f32],
    dc_clean_y: &[f32],
    sr: u32,
) -> EngineTranscriptionOutput {
    let model = match get_basic_pitch_model() {
        Ok(m) => m,
        Err(err) => {
            tracing::warn!("Basic Pitch init failed ({err}); falling back to YIN");
            let mut out = run_yin_transcription(dc_clean_y, sr);
            out.suitability_warning = Some(format!("Fallback to YIN engine: {err}"));
            return out;
        }
    };

    let params = NoteParams {
        onset_threshold: 0.55,
        frame_threshold: 0.32,
        minimum_note_length_ms: 60.0,
        ..NoteParams::default()
    };

    let transcription = match model.transcribe_with(raw_y, &params) {
        Ok(t) => t,
        Err(err) => {
            tracing::warn!("Basic Pitch inference failed ({err}); falling back to YIN");
            let mut out = run_yin_transcription(dc_clean_y, sr);
            out.suitability_warning = Some(format!("Fallback to YIN engine: {err}"));
            return out;
        }
    };

    if transcription.notes.is_empty() {
        return run_yin_transcription(dc_clean_y, sr);
    }

    let mut sorted_events = transcription.notes.clone();
    sorted_events.sort_by(|a, b| {
        a.start_s
            .total_cmp(&b.start_s)
            .then_with(|| a.pitch.cmp(&b.pitch))
    });

    let mut raw_notes: Vec<NoteItem> = Vec::with_capacity(sorted_events.len());
    for (idx, ev) in sorted_events.iter().enumerate() {
        let start = round_dec(ev.start_s, 3);
        let end = round_dec(ev.end_s, 3);
        let midi_val = ev.pitch as i32;
        let amp = ev.amplitude as f64;
        let dur = round_dec(end - start, 3);

        if dur < 0.05 {
            continue;
        }
        // Prune unphysical pitch ranges (transient clicks / sub-rumble)
        if (midi_val > 96 || midi_val < 21) && (amp < 0.80 || dur < 0.25) {
            continue;
        }
        // Prune low-confidence transient micro-glitches
        if dur < 0.08 && amp < 0.45 {
            continue;
        }

        let (note_name, octave, cents_dev) = midi_to_note_info(midi_val as f64);
        let freq = round_dec(midi_to_hz(midi_val as f64), 2);
        let confidence = round_dec(amp.clamp(0.40, 1.0), 2);
        let note_id = format!("note_{}_{:.2}", idx + 1, round_dec(start, 2));

        raw_notes.push(NoteItem {
            id: note_id,
            midi: midi_val,
            note_name,
            octave,
            start,
            end,
            duration: dur,
            confidence,
            frequency: freq,
            cents_deviation: cents_dev,
        });
    }

    // 1. Harmonic Ghost Pruning (filter physical octave / 12th overtones with lower confidence)
    let mut pruned_notes: Vec<NoteItem> = Vec::with_capacity(raw_notes.len());
    for (i, n) in raw_notes.iter().enumerate() {
        let mut is_ghost = false;
        for (j, other) in raw_notes.iter().enumerate() {
            if i == j {
                continue;
            }
            let overlap = n.end.min(other.end) - n.start.max(other.start);
            let min_dur = n.duration.min(other.duration);
            if overlap >= min_dur * 0.70 {
                let diff = n.midi - other.midi;
                if (diff == 12 || diff == 24) && n.confidence <= other.confidence * 1.05 {
                    is_ghost = true;
                    break;
                } else if (diff == 19 || diff == 31) && n.confidence <= other.confidence * 0.85 {
                    is_ghost = true;
                    break;
                }
            }
        }
        if !is_ghost {
            pruned_notes.push(n.clone());
        }
    }

    // 2. Merge adjacent micro-fragments of identical pitch (< 80ms gap)
    let mut notes: Vec<NoteItem> = Vec::with_capacity(pruned_notes.len());
    for n in pruned_notes {
        if let Some(last) = notes.last_mut() {
            let gap = n.start - last.end;
            if last.midi == n.midi && gap < 0.08 {
                last.end = n.end;
                last.duration = round_dec(last.end - last.start, 3);
                last.confidence = last.confidence.max(n.confidence);
                continue;
            }
        }
        notes.push(n);
    }

    // 3. Build 25ms-resolution pitch contour frames across each note's duration
    let mut pitch_frames: Vec<PitchFrame> = Vec::new();
    for n in &notes {
        let n_steps = 1usize.max((n.duration / 0.025).round() as usize);
        for k in 0..n_steps {
            let frame_time = round_dec(n.start + k as f64 * 0.025, 3);
            pitch_frames.push(PitchFrame {
                time: frame_time,
                frequency: n.frequency,
                midi: n.midi as f64,
                confidence: n.confidence,
            });
        }
    }
    pitch_frames.sort_by(|a, b| a.time.total_cmp(&b.time));

    // Detect polyphony (overlapping notes > 60ms)
    let mut is_monophonic = true;
    'poly: for i in 0..notes.len() {
        let upper = (i + 10).min(notes.len());
        for j in (i + 1)..upper {
            let overlap = notes[i].end.min(notes[j].end) - notes[i].start.max(notes[j].start);
            if overlap > 0.06 {
                is_monophonic = false;
                break 'poly;
            }
        }
    }

    let suitability_warning = if !is_monophonic {
        Some("Polyphonic instrumental content detected (simultaneous notes or chords).".to_string())
    } else {
        None
    };

    // Extract transitions between consecutive notes (gap <= 80ms)
    let mut transitions: Vec<TransitionRegion> = Vec::new();
    for w in notes.windows(2) {
        let (n1, n2) = (&w[0], &w[1]);
        let gap = n2.start - n1.end;
        if (0.0..=0.08).contains(&gap) && (n2.midi - n1.midi).abs() >= 1 {
            transitions.push(TransitionRegion {
                start: n1.end,
                end: n2.start,
                from_note: Some(n1.note_name.clone()),
                to_note: Some(n2.note_name.clone()),
                from_midi: Some(n1.midi as f64),
                to_midi: Some(n2.midi as f64),
                transition_type: "slide".to_string(),
            });
        }
    }

    // Vibrato analysis
    let mut vibratos: Vec<VibratoInfo> = Vec::new();
    for n in &notes {
        let n_frames: Vec<PitchFrame> = pitch_frames
            .iter()
            .filter(|f| f.time >= n.start && f.time <= n.end)
            .cloned()
            .collect();
        let v_info = analyze_vibrato(&n_frames, &n.id, n.midi);
        if v_info.has_vibrato {
            vibratos.push(v_info);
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

/// Runs full transcription (Basic Pitch or YIN) on an audio file path without touching storage.
pub fn transcribe_file_direct(
    audio_path: &Path,
    audio_id: &str,
    source_type: &str,
    engine: Option<&str>,
) -> Result<TranscriptionResult, TranscriptionError> {
    if !audio_path.is_file() {
        return Err(TranscriptionError::NotFound(audio_path.display().to_string()));
    }

    let raw_decoded = decode_audio_file(audio_path, Some(DEFAULT_SAMPLE_RATE), false)?;
    let dc_samples = remove_dc_bias_copy(&raw_decoded.samples);
    let y = &dc_samples;
    let sr = raw_decoded.sample_rate;
    let duration = raw_decoded.duration_sec;

    let chosen_engine = match engine {
        Some(e) if !e.is_empty() => e.to_lowercase(),
        _ => {
            if source_type == "instrument" {
                "basic_pitch".to_string()
            } else {
                "yin".to_string()
            }
        }
    };

    let is_basic_pitch = matches!(chosen_engine.as_str(), "basic_pitch" | "basicpitch" | "spotify");

    let ((key_est, scale_est), (eng_out, engine_name)) = rayon::join(
        || estimate_key_chroma(y, sr),
        || {
            if is_basic_pitch {
                (
                    run_basic_pitch_transcription(&raw_decoded.samples, y, sr),
                    "Spotify Basic Pitch & YIN Hybrid".to_string(),
                )
            } else {
                (
                    run_yin_transcription(y, sr),
                    "DSP YIN & Onset Tracker".to_string(),
                )
            }
        },
    );

    let bpm = estimate_bpm_tempo(y, sr, Some(&eng_out.notes));
    let conf_overall = if eng_out.notes.is_empty() {
        0.0
    } else {
        round_dec(
            eng_out.notes.iter().map(|n| n.confidence).sum::<f64>() / eng_out.notes.len() as f64,
            2,
        )
    };

    Ok(TranscriptionResult {
        audio_id: audio_id.to_string(),
        notes: eng_out.notes,
        pitch_contour: eng_out.pitch_frames,
        transitions: eng_out.transitions,
        vibratos: eng_out.vibratos,
        bpm,
        key_estimate: key_est,
        scale_estimate: scale_est,
        duration: round_dec(duration, 2),
        confidence_overall: conf_overall,
        transcription_engine: engine_name,
        pipeline_version: Some(PIPELINE_VERSION.to_string()),
        is_monophonic: Some(eng_out.is_monophonic),
        audio_suitability_warning: eng_out.suitability_warning,
    })
}

/// Transcribes a stored audio asset and caches the result in `storage/transcriptions/<id>.json`.
pub fn transcribe_audio(
    storage: &StorageManager,
    audio_id: &str,
    source_type: &str,
    engine: Option<&str>,
) -> Result<TranscriptionResult, TranscriptionError> {
    let audio_path = storage
        .get_audio_filepath(audio_id)
        .ok_or_else(|| TranscriptionError::NotFound(format!("Audio file for id '{audio_id}' not found.")))?;
    let result = transcribe_file_direct(&audio_path, audio_id, source_type, engine)?;
    storage.save_transcription(&result)?;
    Ok(result)
}

/// Fetches a cached transcription if up-to-date, otherwise computes and caches it.
pub fn get_or_compute_transcription(
    storage: &StorageManager,
    audio_id: &str,
    source_type: &str,
    engine: Option<&str>,
) -> Result<TranscriptionResult, TranscriptionError> {
    if let Some(cached) = storage.load_cached_transcription(audio_id)? {
        return Ok(cached);
    }
    transcribe_audio(storage, audio_id, source_type, engine)
}

/// Evaluates an uploaded recording against a stored reference transcription.
/// Mirrors `backend/app/services/practice_service.py::evaluate_imported_performance`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_imported_performance(
    storage: &StorageManager,
    audio_id: &str,
    file_bytes: &[u8],
    filename: &str,
    tolerance_cents: f64,
    transpose_semitones: i32,
    studio_type: &str,
    section_start: Option<f64>,
    section_end: Option<f64>,
) -> Result<EvaluationResponse, TranscriptionError> {
    let ref_tr = storage
        .load_cached_transcription(audio_id)?
        .ok_or_else(|| {
            TranscriptionError::InvalidInput(format!(
                "No reference transcription found for audio '{audio_id}'."
            ))
        })?;
    if ref_tr.notes.is_empty() {
        return Err(TranscriptionError::InvalidInput(format!(
            "No reference transcription found for audio '{audio_id}'."
        )));
    }

    let suffix = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_else(|| ".wav".to_string());

    let mut tmp = tempfile::Builder::new()
        .suffix(&suffix)
        .tempfile()
        .map_err(|e| TranscriptionError::Internal(e.to_string()))?;
    std::io::Write::write_all(&mut tmp, file_bytes)
        .map_err(|e| TranscriptionError::Internal(e.to_string()))?;

    let raw_decoded = decode_audio_file(tmp.path(), Some(DEFAULT_SAMPLE_RATE), false)?;
    let dc_samples = remove_dc_bias_copy(&raw_decoded.samples);

    let use_basic_pitch =
        ref_tr.transcription_engine.contains("Basic Pitch") || studio_type == "instrument";

    let perf_out = if use_basic_pitch {
        run_basic_pitch_transcription(
            &raw_decoded.samples,
            &dc_samples,
            raw_decoded.sample_rate,
        )
    } else {
        run_yin_transcription(&dc_samples, raw_decoded.sample_rate)
    };

    let mut target_notes = ref_tr.notes.clone();
    if let (Some(s_start), Some(s_end)) = (section_start, section_end) {
        target_notes.retain(|n| n.end >= s_start - 0.05 && n.start <= s_end + 0.05);
    }

    if transpose_semitones != 0 {
        for n in &mut target_notes {
            let shifted_m = n.midi + transpose_semitones;
            let octv = shifted_m.div_euclid(12);
            let idx = shifted_m.rem_euclid(12) as usize;
            n.midi = shifted_m;
            n.octave = octv;
            n.note_name = format!("{}{}", NOTE_NAMES[idx], octv);
        }
    }

    let req = EvaluationRequest {
        reference_notes: target_notes,
        performance_pitches: perf_out.pitch_frames.clone(),
        tolerance_cents,
        transitions: Some(ref_tr.transitions),
        evaluation_mode: "imported".to_string(),
        studio_type: studio_type.to_string(),
        practice_mode: "full".to_string(),
    };

    let mut resp = evaluate_performance(&req);
    resp.performance_contour = Some(perf_out.pitch_frames);
    resp.studio_type = studio_type.to_string();
    Ok(resp)
}

//! Musical performance evaluator & scoring engine.
//!
//! Preserves exact behavioral and numerical parity with `backend/app/services/practice_service.py`:
//! - Instrument Mode (pure discrete main notes, transition-immune, polyphonic voice isolation)
//! - Vocal Mode (balanced intonation + natural vibrato tolerance + global octave transposition)
//! - Dedicated Note-by-Note Evaluator (`practice_mode == "note"` with 1 reference note)
//! - Constrained ±500ms latency alignment grid search (5ms steps, parallelized on native builds)
//! - Non-bleeding note windowing & merged-interval extra-note detection during rests

use practune_types::{
    EvaluationRequest, EvaluationResponse, NoteItem, NoteScore, PitchFrame,
};

use crate::{median, midi_to_hz, midi_to_note_info, round_dec};

/// Purifies reference notes for Instrument Mode:
/// - Filters out transient portamento/sliding artifacts (< 100ms) between notes.
/// - Merges consecutive split notes of the exact same pitch separated by micro-breaks (< 120ms).
pub fn extract_instrument_main_notes(notes: &[NoteItem]) -> Vec<NoteItem> {
    if notes.is_empty() {
        return Vec::new();
    }

    let mut filtered: Vec<NoteItem> = Vec::with_capacity(notes.len());
    for (i, n) in notes.iter().enumerate() {
        let dur = n.end - n.start;
        if dur < 0.10 && notes.len() > 1 {
            let prev_n = if i > 0 { Some(&notes[i - 1]) } else { None };
            let next_n = notes.get(i + 1);
            if let (Some(p), Some(nx)) = (prev_n, next_n) {
                if (p.midi - nx.midi).abs() >= 1 {
                    continue;
                }
            }
            if dur < 0.07 {
                continue;
            }
        }
        filtered.push(n.clone());
    }

    if filtered.is_empty() {
        filtered = notes.to_vec();
    }

    let mut merged: Vec<NoteItem> = Vec::with_capacity(filtered.len());
    for n in filtered {
        if let Some(last) = merged.last_mut() {
            let gap = n.start - last.end;
            if last.midi == n.midi && gap < 0.12 {
                last.end = n.end;
                last.duration = round_dec(last.end - last.start, 3);
                last.confidence = last.confidence.max(n.confidence);
                continue;
            }
        }
        merged.push(n);
    }

    merged
}

/// Filters ultra-short inter-syllable pitch glides (< 85ms) in Vocal mode.
pub fn extract_vocal_main_notes(notes: &[NoteItem]) -> Vec<NoteItem> {
    if notes.len() <= 1 {
        return notes.to_vec();
    }
    let filtered: Vec<NoteItem> = notes
        .iter()
        .filter(|n| (n.end - n.start) >= 0.085)
        .cloned()
        .collect();
    if filtered.is_empty() {
        notes.to_vec()
    } else {
        filtered
    }
}

/// Transforms a performance pitch contour into simplified, discrete musical note events
/// (used by Note-by-Note evaluator).
pub fn extract_notes_from_pitch_frames(frames: &[PitchFrame]) -> Vec<NoteItem> {
    if frames.is_empty() {
        return Vec::new();
    }
    let mut sorted_frames = frames.to_vec();
    sorted_frames.sort_by(|a, b| a.time.total_cmp(&b.time));

    let valid: Vec<PitchFrame> = sorted_frames
        .into_iter()
        .filter(|f| f.confidence >= 0.35 && (50.0..=2000.0).contains(&f.frequency))
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }

    let midis: Vec<f64> = valid.iter().map(|f| f.midi).collect();
    let smoothed_midis: Vec<f64> = (0..midis.len())
        .map(|k| {
            let lo = k.saturating_sub(1);
            let hi = (k + 2).min(midis.len());
            median(&midis[lo..hi])
        })
        .collect();

    let mut notes: Vec<NoteItem> = Vec::new();
    let mut curr_seg: Vec<PitchFrame> = Vec::new();

    let commit = |seg: &[PitchFrame], out: &mut Vec<NoteItem>| {
        if seg.is_empty() {
            return;
        }
        let seg_dur = seg.last().unwrap().time - seg[0].time;
        if seg_dur < 0.05 {
            return;
        }
        let seg_midis: Vec<f64> = seg.iter().map(|f| f.midi).collect();
        let med_m = median(&seg_midis);
        let rounded_m = med_m.round() as i32;
        let (n_name, octv, c_dev) = midi_to_note_info(med_m);
        let freq = midi_to_hz(rounded_m as f64);
        let conf = seg.iter().map(|f| f.confidence).sum::<f64>() / seg.len() as f64;
        let note_id = format!("perf_{:06}_{}", (seg[0].time * 1000.0) as i64, rounded_m);

        out.push(NoteItem {
            id: note_id,
            midi: rounded_m,
            note_name: n_name,
            octave: octv,
            start: round_dec(seg[0].time, 3),
            end: round_dec(seg.last().unwrap().time, 3),
            duration: round_dec(seg_dur.max(0.04), 3),
            confidence: round_dec(conf, 2),
            frequency: round_dec(freq, 1),
            cents_deviation: c_dev,
        });
    };

    for (idx, f) in valid.iter().enumerate() {
        if curr_seg.is_empty() {
            curr_seg.push(f.clone());
            continue;
        }
        let prev = curr_seg.last().unwrap();
        let dt = f.time - prev.time;
        let dm = (smoothed_midis[idx] - smoothed_midis[idx - 1]).abs();
        if dt > 0.090 || dm >= 0.80 {
            commit(&curr_seg, &mut notes);
            curr_seg.clear();
            curr_seg.push(f.clone());
        } else {
            curr_seg.push(f.clone());
        }
    }
    if !curr_seg.is_empty() {
        commit(&curr_seg, &mut notes);
    }

    extract_instrument_main_notes(&notes)
}

/// Evaluates a live or imported performance against reference notes.
pub fn evaluate_performance(req: &EvaluationRequest) -> EvaluationResponse {
    let studio_type = if req.studio_type.is_empty() {
        "vocal"
    } else {
        req.studio_type.as_str()
    };
    let eval_mode = if req.evaluation_mode.is_empty() {
        "live"
    } else {
        req.evaluation_mode.as_str()
    };
    let practice_mode = if req.practice_mode.is_empty() {
        "full"
    } else {
        req.practice_mode.as_str()
    };

    let ref_notes = if studio_type == "instrument" {
        extract_instrument_main_notes(&req.reference_notes)
    } else {
        extract_vocal_main_notes(&req.reference_notes)
    };

    let default_tol = if studio_type == "instrument" { 70.0 } else { 65.0 };
    let tol_cents = 40.0_f64.max(if req.tolerance_cents > 0.0 {
        req.tolerance_cents
    } else {
        default_tol
    });

    if ref_notes.is_empty() {
        return EvaluationResponse {
            pitch_accuracy: 0.0,
            timing_accuracy: 0.0,
            sequence_accuracy: 0.0,
            note_coverage: 0.0,
            overall_score: 0.0,
            feedback: vec!["No reference notes provided for evaluation.".to_string()],
            note_scores: Vec::new(),
            performance_contour: None,
            detected_reference_notes_count: 0,
            detected_live_notes_count: 0,
            missed_notes_count: 0,
            extra_notes_count: 0,
            alignment_offset_ms: 0.0,
            avg_cents_error: 0.0,
            evaluation_mode: eval_mode.to_string(),
            studio_type: studio_type.to_string(),
        };
    }

    // 1. Filter unvoiced / low-confidence / noise frames
    let valid_frames: Vec<&PitchFrame> = req
        .performance_pitches
        .iter()
        .filter(|p| p.confidence >= 0.40 && (55.0..=1600.0).contains(&p.frequency))
        .collect();

    if valid_frames.is_empty() {
        let feedback_msg = if studio_type == "instrument" {
            "No instrument pitch detected during the session. Please check your microphone input and play along clearly."
        } else {
            "No vocal pitch detected during the session. Please check your microphone input and sing along clearly."
        };
        return EvaluationResponse {
            pitch_accuracy: 0.0,
            timing_accuracy: 0.0,
            sequence_accuracy: 0.0,
            note_coverage: 0.0,
            overall_score: 0.0,
            feedback: vec![feedback_msg.to_string()],
            note_scores: Vec::new(),
            performance_contour: None,
            detected_reference_notes_count: ref_notes.len(),
            detected_live_notes_count: 0,
            missed_notes_count: ref_notes.len(),
            extra_notes_count: 0,
            alignment_offset_ms: 0.0,
            avg_cents_error: 0.0,
            evaluation_mode: eval_mode.to_string(),
            studio_type: studio_type.to_string(),
        };
    }

    // Dedicated Note-by-Note Evaluator
    if practice_mode == "note" && ref_notes.len() == 1 {
        let target_ref = &ref_notes[0];
        let valid_owned: Vec<PitchFrame> = valid_frames.iter().map(|&f| f.clone()).collect();
        let perf_notes = extract_notes_from_pitch_frames(&valid_owned);

        if perf_notes.is_empty() {
            let feedback_msg = if studio_type == "instrument" {
                format!(
                    "Target note {} was not detected. Check microphone volume and play the note clearly.",
                    target_ref.note_name
                )
            } else {
                format!(
                    "Target note {} was not detected. Check microphone volume and sing the note clearly.",
                    target_ref.note_name
                )
            };
            return EvaluationResponse {
                pitch_accuracy: 0.0,
                timing_accuracy: 0.0,
                sequence_accuracy: 0.0,
                note_coverage: 0.0,
                overall_score: 0.0,
                feedback: vec![feedback_msg],
                note_scores: vec![NoteScore {
                    note_id: target_ref.id.clone(),
                    target_note: target_ref.note_name.clone(),
                    target_midi: target_ref.midi,
                    start: target_ref.start,
                    end: target_ref.end,
                    user_avg_cents_error: 100.0,
                    user_detected_midi: None,
                    is_hit: false,
                    score: 0.0,
                }],
                performance_contour: None,
                detected_reference_notes_count: 1,
                detected_live_notes_count: 0,
                missed_notes_count: 1,
                extra_notes_count: 0,
                alignment_offset_ms: 0.0,
                avg_cents_error: 0.0,
                evaluation_mode: eval_mode.to_string(),
                studio_type: studio_type.to_string(),
            };
        }

        let mut best_note = &perf_notes[0];
        let mut best_dist = f64::INFINITY;
        for pn in &perf_notes {
            let time_overlap = (pn.end.min(target_ref.end) - pn.start.max(target_ref.start)).max(0.0);
            let cents_d = (pn.midi - target_ref.midi).abs() as f64;
            let dist = ((pn.start - target_ref.start).abs() * 2.0) + cents_d - (time_overlap * 3.0);
            if dist < best_dist {
                best_dist = dist;
                best_note = pn;
            }
        }

        let ref_pitch = target_ref.midi as f64 + (target_ref.cents_deviation / 100.0);
        let mut user_pitch = best_note.midi as f64 + (best_note.cents_deviation / 100.0);

        let mut octave_shift = 0i32;
        let diff_raw = user_pitch - ref_pitch;
        if (diff_raw - 12.0).abs() <= 1.5 {
            user_pitch -= 12.0;
            octave_shift = 12;
        } else if (diff_raw + 12.0).abs() <= 1.5 {
            user_pitch += 12.0;
            octave_shift = -12;
        }

        let cents_err = (user_pitch - ref_pitch) * 100.0;
        let semi_dist = (user_pitch - ref_pitch).abs();
        let is_same_semitone = (user_pitch.round() as i32 == target_ref.midi) || (semi_dist <= 0.85);

        let (is_hit, pitch_score) = if is_same_semitone {
            let ps = if cents_err.abs() <= 35.0 {
                100.0
            } else if cents_err.abs() <= 80.0 {
                75.0_f64.max(100.0 - (cents_err.abs() - 35.0) * 0.55)
            } else {
                55.0_f64.max(75.0 - (cents_err.abs() - 80.0) * 0.40)
            };
            (true, ps)
        } else {
            (false, 0.0_f64.max(45.0 - (semi_dist - 0.85) * 20.0))
        };

        let onset_diff_ms = (best_note.start - target_ref.start).abs() * 1000.0;
        let timing_score = 40.0_f64.max(100.0 - (onset_diff_ms - 80.0).max(0.0) / 2.0);
        let note_coverage = if is_hit { 100.0 } else { 0.0 };
        let sequence_accuracy = if is_hit { 100.0 } else { 0.0 };

        let overall_score = round_dec(
            0.40 * pitch_score
                + 0.30 * timing_score
                + 0.20 * note_coverage
                + 0.10 * sequence_accuracy,
            1,
        )
        .clamp(0.0, 100.0);

        let note_total = round_dec(0.70 * pitch_score + 0.30 * timing_score, 1);

        let mut feedback_items = Vec::new();
        if is_hit {
            feedback_items.push(format!(
                "Excellent hit! Extracted {} ({:.0}¢ dev, {:.2}s sustain).",
                best_note.note_name,
                cents_err.abs(),
                best_note.duration
            ));
            if onset_diff_ms <= 80.0 {
                feedback_items.push("Spot-on onset attack timing!".to_string());
            } else {
                feedback_items.push(format!(
                    "Attack timing entered ~{onset_diff_ms:.0}ms from target."
                ));
            }
        } else {
            feedback_items.push(format!(
                "Detected note {} ({:.1}Hz) instead of target {}.",
                best_note.note_name, best_note.frequency, target_ref.note_name
            ));
            feedback_items.push(format!(
                "Pitch was {semi_dist:.1} semitones off. Focus on hitting {}.",
                target_ref.note_name
            ));
        }
        if octave_shift != 0 {
            feedback_items.push(format!(
                "Octave shift: played 1 octave {}.",
                if octave_shift > 0 { "higher" } else { "lower" }
            ));
        }

        return EvaluationResponse {
            pitch_accuracy: round_dec(pitch_score, 1),
            timing_accuracy: round_dec(timing_score, 1),
            sequence_accuracy,
            note_coverage,
            overall_score,
            feedback: feedback_items,
            note_scores: vec![NoteScore {
                note_id: target_ref.id.clone(),
                target_note: target_ref.note_name.clone(),
                target_midi: target_ref.midi,
                start: target_ref.start,
                end: target_ref.end,
                user_avg_cents_error: round_dec(cents_err, 1),
                user_detected_midi: Some(round_dec(user_pitch, 2)),
                is_hit,
                score: note_total,
            }],
            performance_contour: None,
            detected_reference_notes_count: 1,
            detected_live_notes_count: 1,
            missed_notes_count: if is_hit { 0 } else { 1 },
            extra_notes_count: perf_notes.len().saturating_sub(1),
            alignment_offset_ms: round_dec((best_note.start - target_ref.start) * 1000.0, 1),
            avg_cents_error: round_dec(cents_err.abs(), 1),
            evaluation_mode: eval_mode.to_string(),
            studio_type: studio_type.to_string(),
        };
    }

    let perf_times: Vec<f64> = valid_frames.iter().map(|f| f.time).collect();
    let perf_midis: Vec<f64> = valid_frames.iter().map(|f| f.midi).collect();

    // 2. Latency / Time Alignment via Multi-Voice Pitch Cross-Search (±500ms, 5ms steps)
    let eval_offset = |step: i32| -> (f64, f64) {
        let off = step as f64 * 0.005;
        let mut total_cost = 0.0_f64;
        for (&pt, &pm) in perf_times.iter().zip(perf_midis.iter()) {
            let t_ref = pt - off;
            let mut min_c = 3.5_f64;
            for n in &ref_notes {
                if t_ref >= n.start && t_ref <= n.end {
                    let raw_d = (pm - n.midi as f64).abs();
                    let oct_d = raw_d
                        .min((raw_d - 12.0).abs())
                        .min((raw_d + 12.0).abs());
                    if oct_d < min_c {
                        min_c = oct_d;
                    }
                }
            }
            total_cost += min_c;
        }
        let cost = (total_cost / perf_times.len() as f64) + off.abs() * 0.015;
        (off, cost)
    };

    let best_offset = {
        #[cfg(feature = "parallel")]
        {
            use rayon::prelude::*;
            (-100..=100)
                .into_par_iter()
                .map(eval_offset)
                .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)))
                .map(|(off, _)| off)
                .unwrap_or(0.0)
        }
        #[cfg(not(feature = "parallel"))]
        {
            (-100..=100)
                .map(eval_offset)
                .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)))
                .map(|(off, _)| off)
                .unwrap_or(0.0)
        }
    };

    let aligned_times: Vec<f64> = perf_times.iter().map(|&t| t - best_offset).collect();

    // 3. Global Octave Transposition check (Vocal Mode only)
    let mut global_octave_shift = 0.0_f64;
    if studio_type != "instrument" {
        let mut overlapping_diffs: Vec<f64> = Vec::new();
        for n in &ref_notes {
            for (&t, &m) in aligned_times.iter().zip(perf_midis.iter()) {
                if t >= n.start && t <= n.end {
                    overlapping_diffs.push(m - n.midi as f64);
                }
            }
        }
        if !overlapping_diffs.is_empty() {
            let len_f = overlapping_diffs.len() as f64;
            let frac_plus_12 =
                overlapping_diffs.iter().filter(|&&d| (d - 12.0).abs() <= 1.2).count() as f64
                    / len_f;
            let frac_minus_12 =
                overlapping_diffs.iter().filter(|&&d| (d + 12.0).abs() <= 1.2).count() as f64
                    / len_f;
            if frac_plus_12 >= 0.65 {
                global_octave_shift = 12.0;
            } else if frac_minus_12 >= 0.65 {
                global_octave_shift = -12.0;
            }
        }
    }

    // 4. Note-by-Note Evaluation with Strict Non-Bleeding Windowing
    let num_notes = ref_notes.len();
    let transitions = req.transitions.as_deref().unwrap_or(&[]);

    let mut note_scores: Vec<NoteScore> = Vec::with_capacity(num_notes);
    let mut pitch_scores_list: Vec<f64> = Vec::with_capacity(num_notes);
    let mut timing_scores_list: Vec<f64> = Vec::with_capacity(num_notes);
    let mut all_cents_errors: Vec<f64> = Vec::new();
    let mut feedback_items: Vec<String> = Vec::new();

    let mut notes_hit_count = 0usize;
    let mut missed_notes_count = 0usize;
    let mut detected_live_segments = 0usize;

    for (i, note) in ref_notes.iter().enumerate() {
        let prev_end = if i > 0 { ref_notes[i - 1].end } else { 0.0 };
        let next_start = if i + 1 < num_notes {
            ref_notes[i + 1].start
        } else {
            f64::INFINITY
        };

        let win_start = if prev_end < note.start {
            (note.start - 0.05).max((prev_end + note.start) / 2.0)
        } else {
            note.start - 0.02
        };

        let win_end = if next_start > note.end {
            (note.end + 0.05).min((note.end + next_start) / 2.0)
        } else {
            note.end + 0.02
        };

        let mut matched_midis: Vec<f64> = Vec::new();
        let mut matched_times: Vec<f64> = Vec::new();
        for (&t, &m) in aligned_times.iter().zip(perf_midis.iter()) {
            if t >= win_start && t <= win_end {
                matched_midis.push(m);
                matched_times.push(t);
            }
        }

        if matched_midis.is_empty() {
            missed_notes_count += 1;
            pitch_scores_list.push(0.0);
            timing_scores_list.push(0.0);
            note_scores.push(NoteScore {
                note_id: note.id.clone(),
                target_note: note.note_name.clone(),
                target_midi: note.midi,
                start: note.start,
                end: note.end,
                user_avg_cents_error: 100.0,
                user_detected_midi: None,
                is_hit: false,
                score: 0.0,
            });
            feedback_items.push(format!(
                "Note {} at {:.1}s was missed or not sung.",
                note.note_name, note.start
            ));
            continue;
        }

        // Local/global octave adjustment
        let oct_tol = if studio_type == "instrument" { 0.65 } else { 1.50 };
        let adjusted_midis: Vec<f64> = matched_midis
            .iter()
            .map(|&m| {
                let mut adj = m - global_octave_shift;
                let diff = adj - note.midi as f64;
                if (diff - 12.0).abs() <= oct_tol {
                    adj -= 12.0;
                } else if (diff + 12.0).abs() <= oct_tol {
                    adj += 12.0;
                } else if studio_type == "instrument" && (diff - 24.0).abs() <= oct_tol {
                    adj -= 24.0;
                } else if studio_type == "instrument" && (diff + 24.0).abs() <= oct_tol {
                    adj += 24.0;
                }
                adj
            })
            .collect();

        // Core pitch isolation (polyphonic voice isolation in Instrument Mode)
        let core_mask: Vec<bool> = if studio_type == "instrument" {
            let diffs: Vec<f64> = adjusted_midis
                .iter()
                .map(|&a| (a - note.midi as f64).abs())
                .collect();
            if diffs.iter().any(|&d| d <= 0.60) {
                diffs.iter().map(|&d| d <= 0.60).collect()
            } else if diffs.iter().any(|&d| d <= 1.10) {
                diffs.iter().map(|&d| d <= 1.10).collect()
            } else if diffs.iter().any(|&d| d <= 2.50) {
                diffs.iter().map(|&d| d <= 2.50).collect()
            } else {
                vec![false; diffs.len()]
            }
        } else {
            adjusted_midis
                .iter()
                .map(|&a| (a - note.midi as f64).abs() < 8.0)
                .collect()
        };

        let core_midis: Vec<f64> = adjusted_midis
            .iter()
            .zip(core_mask.iter())
            .filter_map(|(&m, &ok)| ok.then_some(m))
            .collect();
        let core_times: Vec<f64> = matched_times
            .iter()
            .zip(core_mask.iter())
            .filter_map(|(&t, &ok)| ok.then_some(t))
            .collect();

        if core_midis.is_empty() {
            missed_notes_count += 1;
            pitch_scores_list.push(0.0);
            timing_scores_list.push(0.0);
            note_scores.push(NoteScore {
                note_id: note.id.clone(),
                target_note: note.note_name.clone(),
                target_midi: note.midi,
                start: note.start,
                end: note.end,
                user_avg_cents_error: 200.0,
                user_detected_midi: Some(median(&adjusted_midis)),
                is_hit: false,
                score: 0.0,
            });
            let verb = if studio_type == "instrument" {
                "played"
            } else {
                "sung"
            };
            feedback_items.push(format!(
                "Note {} at {:.1}s was missed or not {verb}.",
                note.note_name, note.start
            ));
            continue;
        }

        detected_live_segments += 1;
        let ref_pitch_target = note.midi as f64 + (note.cents_deviation / 100.0);
        let dur = note.end - note.start;
        let eff_tolerance = tol_cents.max(if studio_type == "instrument" { 70.0 } else { 65.0 });

        let (attack_margin, release_margin) = if studio_type == "instrument" {
            ((0.08_f64).min(dur * 0.25), (0.06_f64).min(dur * 0.20))
        } else {
            ((0.06_f64).min(dur * 0.22), (0.05_f64).min(dur * 0.20))
        };

        let mut stable_core_midis: Vec<f64> = Vec::new();
        for (&mid_val, &t_val) in core_midis.iter().zip(core_times.iter()) {
            let in_transition = transitions
                .iter()
                .any(|tr| t_val >= tr.start && t_val <= tr.end);
            let is_boundary =
                (t_val < note.start + attack_margin) || (t_val > note.end - release_margin);
            if !in_transition && !is_boundary {
                stable_core_midis.push(mid_val);
            }
        }
        if stable_core_midis.is_empty() {
            stable_core_midis = core_midis.clone();
        }

        let med_user_midi = median(&stable_core_midis);
        let onset_frame_time = core_times[0];
        let onset_diff_ms = (onset_frame_time - note.start).abs() * 1000.0;

        let (cents_err, pitch_score, timing_score, is_hit) = if studio_type == "instrument" {
            let cents_err = (med_user_midi - note.midi as f64) * 100.0;
            let semi_dist = (med_user_midi - note.midi as f64).abs();
            let is_same_semitone = (med_user_midi.round() as i32 == note.midi) || (semi_dist <= 0.85);

            let (is_hit, pitch_score) = if is_same_semitone {
                let ps = if cents_err.abs() <= 40.0 {
                    100.0
                } else if cents_err.abs() <= 85.0 {
                    75.0_f64.max(100.0 - (cents_err.abs() - 40.0) * 0.60)
                } else {
                    60.0_f64.max(75.0 - (cents_err.abs() - 85.0) * 0.50)
                };
                (true, ps)
            } else {
                (false, 0.0_f64.max(50.0 - (semi_dist - 0.85) * 25.0))
            };

            let timing_score = if onset_diff_ms <= 115.0 {
                100.0
            } else if onset_diff_ms <= 220.0 {
                70.0_f64.max(100.0 - (onset_diff_ms - 115.0) * 0.28)
            } else {
                35.0_f64.max(70.0 - (onset_diff_ms - 220.0) * 0.20)
            };

            (cents_err, pitch_score, timing_score, is_hit)
        } else {
            let cents_err = (med_user_midi - ref_pitch_target) * 100.0;
            let in_tune_count = stable_core_midis
                .iter()
                .filter(|&&m| (m - ref_pitch_target).abs() * 100.0 <= eff_tolerance)
                .count();
            let in_tune_ratio = in_tune_count as f64 / stable_core_midis.len() as f64;

            let center_score = 0.0_f64.max(100.0 - (cents_err.abs() - 25.0).max(0.0) * 1.1);
            let frame_score = in_tune_ratio * 100.0;
            let pitch_score = (0.65 * center_score + 0.35 * frame_score).min(100.0);

            let timing_score = if onset_diff_ms <= 115.0 {
                100.0
            } else {
                40.0_f64.max(100.0 - (onset_diff_ms - 115.0).max(0.0) / 2.2)
            };

            let is_hit = cents_err.abs() <= eff_tolerance && pitch_score >= 55.0;
            (cents_err, pitch_score, timing_score, is_hit)
        };

        all_cents_errors.push(cents_err);
        pitch_scores_list.push(pitch_score);
        timing_scores_list.push(timing_score);
        if is_hit {
            notes_hit_count += 1;
        }

        let note_total = round_dec(0.70 * pitch_score + 0.30 * timing_score, 1);

        note_scores.push(NoteScore {
            note_id: note.id.clone(),
            target_note: note.note_name.clone(),
            target_midi: note.midi,
            start: note.start,
            end: note.end,
            user_avg_cents_error: round_dec(cents_err, 1),
            user_detected_midi: Some(round_dec(med_user_midi, 2)),
            is_hit,
            score: note_total,
        });

        if !is_hit {
            if cents_err < -eff_tolerance {
                feedback_items.push(format!(
                    "Note {} ({:.1}s) was ~{:.0}¢ flat (too low).",
                    note.note_name,
                    note.start,
                    cents_err.abs()
                ));
            } else if cents_err > eff_tolerance {
                feedback_items.push(format!(
                    "Note {} ({:.1}s) was ~{:.0}¢ sharp (too high).",
                    note.note_name, note.start, cents_err
                ));
            }
        } else if onset_diff_ms > 150.0 {
            if (onset_frame_time - note.start) > 0.0 {
                feedback_items.push(format!(
                    "Note {} entered ~{onset_diff_ms:.0}ms late.",
                    note.note_name
                ));
            } else {
                feedback_items.push(format!(
                    "Note {} attacked ~{onset_diff_ms:.0}ms early.",
                    note.note_name
                ));
            }
        }
    }

    // 5. Extra / Spurious notes during merged polyphonic rest intervals
    let mut extra_notes_count = 0usize;
    let min_rest_gap = if studio_type == "instrument" { 0.50 } else { 0.35 };
    let mut sorted_intervals: Vec<(f64, f64)> = ref_notes.iter().map(|n| (n.start, n.end)).collect();
    sorted_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged_intervals: Vec<(f64, f64)> = Vec::new();
    for (s, e) in sorted_intervals {
        if let Some(last) = merged_intervals.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged_intervals.push((s, e));
    }

    let min_spurious_frames = if studio_type == "instrument" { 8 } else { 5 };
    for w in merged_intervals.windows(2) {
        let g_start = w[0].1 + 0.1;
        let g_end = w[1].0 - 0.1;
        if g_end - g_start >= min_rest_gap {
            let spurious_count = aligned_times
                .iter()
                .filter(|&&t| t >= g_start && t <= g_end)
                .count();
            if spurious_count >= min_spurious_frames {
                extra_notes_count += 1;
                let msg = if studio_type == "instrument" {
                    format!(
                        "Detected unsolicited playing during rest between {g_start:.1}s and {g_end:.1}s."
                    )
                } else {
                    format!(
                        "Detected unsolicited singing during rest between {g_start:.1}s and {g_end:.1}s."
                    )
                };
                feedback_items.push(msg);
            }
        }
    }

    // 6. Overall Metrics Compilation
    let pitch_accuracy = if pitch_scores_list.is_empty() {
        0.0
    } else {
        round_dec(
            pitch_scores_list.iter().sum::<f64>() / pitch_scores_list.len() as f64,
            1,
        )
    };
    let timing_accuracy = if timing_scores_list.is_empty() {
        0.0
    } else {
        round_dec(
            timing_scores_list.iter().sum::<f64>() / timing_scores_list.len() as f64,
            1,
        )
    };
    let note_coverage = round_dec((notes_hit_count as f64 / num_notes as f64) * 100.0, 1);
    let sequence_accuracy = round_dec(
        (notes_hit_count as f64 / detected_live_segments.max(1) as f64) * 100.0,
        1,
    )
    .min(100.0);

    let raw_overall = 0.40 * pitch_accuracy
        + 0.30 * timing_accuracy
        + 0.20 * note_coverage
        + 0.10 * sequence_accuracy;
    let overall_score = round_dec(raw_overall.clamp(0.0, 100.0), 1);

    let avg_cents = if all_cents_errors.is_empty() {
        0.0
    } else {
        round_dec(
            all_cents_errors.iter().map(|c| c.abs()).sum::<f64>() / all_cents_errors.len() as f64,
            1,
        )
    };

    let banner = if overall_score >= 90.0 {
        "Superb performance! Pitch centers, note attacks, and rhythm were exceptionally accurate."
    } else if overall_score >= 75.0 {
        "Great practice run! Most notes were in tune; keep steadying pitch transitions and attacks."
    } else if overall_score >= 50.0 {
        "Decent attempt. Focus on holding pitch centers steadily and hitting the correct intervals."
    } else {
        "Keep practicing! Slowing down playback speed (75% or 50%) will help master the melody."
    };
    feedback_items.insert(0, banner.to_string());

    if global_octave_shift != 0.0 {
        feedback_items.insert(
            1,
            format!(
                "Octave auto-transposition active: detected singing 1 octave {}.",
                if global_octave_shift > 0.0 {
                    "higher"
                } else {
                    "lower"
                }
            ),
        );
    }
    feedback_items.truncate(8);

    EvaluationResponse {
        pitch_accuracy,
        timing_accuracy,
        sequence_accuracy,
        note_coverage,
        overall_score,
        feedback: feedback_items,
        note_scores,
        performance_contour: if eval_mode == "imported" {
            Some(req.performance_pitches.clone())
        } else {
            None
        },
        detected_reference_notes_count: num_notes,
        detected_live_notes_count: detected_live_segments,
        missed_notes_count,
        extra_notes_count,
        alignment_offset_ms: round_dec(best_offset * 1000.0, 1),
        avg_cents_error: avg_cents,
        evaluation_mode: eval_mode.to_string(),
        studio_type: studio_type.to_string(),
    }
}

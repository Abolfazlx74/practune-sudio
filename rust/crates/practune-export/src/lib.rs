//! Standard MIDI (.mid) and MusicXML (.musicxml) exporters.
//! Mirrors `backend/app/services/music_export.py`.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, Track, TrackEvent, TrackEventKind};
use practune_types::TranscriptionResult;
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("XML write error: {0}")]
    Xml(String),
}

/// Exports `TranscriptionResult` to a Standard MIDI File (480 ticks/beat).
/// Preserves exact event ordering (`note_off` before `note_on` at identical timestamps).
pub fn export_to_midi(
    transcription: &TranscriptionResult,
    exports_dir: &Path,
) -> Result<PathBuf, ExportError> {
    fs::create_dir_all(exports_dir)?;
    let out_path = exports_dir.join(format!("{}.mid", transcription.audio_id));

    let bpm = if transcription.bpm > 0.0 {
        transcription.bpm
    } else {
        120.0
    };
    let tempo_us = ((60_000_000.0 / bpm).round() as u32).clamp(1, 0xFF_FFFF);

    let mut track: Track<'static> = Vec::new();
    track.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(tempo_us))),
    });
    track.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::TrackName(b"Practune Melody")),
    });

    // (is_note_on, time_sec, midi_val, velocity)
    let mut events: Vec<(bool, f64, u8, u8)> = Vec::with_capacity(transcription.notes.len() * 2);
    for note in &transcription.notes {
        let midi_val = note.midi.clamp(0, 127) as u8;
        let vel = ((note.confidence * 100.0 + 27.0) as i32).clamp(1, 127) as u8;
        events.push((true, note.start, midi_val, vel));
        events.push((false, note.end, midi_val, 0));
    }

    // Sort by timestamp, placing note_off (false) before note_on (true) on ties
    events.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let ticks_per_second = 480.0 * (bpm / 60.0);
    let mut last_tick: u32 = 0;

    for (is_on, time_sec, midi_val, vel) in events {
        let current_tick = (time_sec.max(0.0) * ticks_per_second) as u32;
        let delta_ticks = current_tick.saturating_sub(last_tick).min(0x0FFF_FFFF);
        let msg = if is_on {
            MidiMessage::NoteOn {
                key: u7::new(midi_val),
                vel: u7::new(vel),
            }
        } else {
            MidiMessage::NoteOff {
                key: u7::new(midi_val),
                vel: u7::new(0),
            }
        };
        track.push(TrackEvent {
            delta: u28::new(delta_ticks),
            kind: TrackEventKind::Midi {
                channel: u4::new(0),
                message: msg,
            },
        });
        last_tick = current_tick;
    }

    track.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });

    let smf = Smf {
        header: Header {
            format: Format::SingleTrack,
            timing: Timing::Metrical(u15::new(480)),
        },
        tracks: vec![track],
    };

    let mut bytes = Vec::new();
    smf.write_std(&mut bytes)?;
    fs::write(&out_path, bytes)?;
    Ok(out_path)
}

fn write_text_elem(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    tag: &str,
    text: &str,
) -> Result<(), ExportError> {
    writer
        .write_event(Event::Start(BytesStart::new(tag)))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    writer
        .write_event(Event::Text(BytesText::new(text)))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    Ok(())
}

/// Exports `TranscriptionResult` to MusicXML 3.1 (`score-partwise`, 4/4, G clef, divisions=4).
pub fn export_to_musicxml(
    transcription: &TranscriptionResult,
    exports_dir: &Path,
) -> Result<PathBuf, ExportError> {
    fs::create_dir_all(exports_dir)?;
    let out_path = exports_dir.join(format!("{}.musicxml", transcription.audio_id));

    let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    let mut score = BytesStart::new("score-partwise");
    score.push_attribute(("version", "3.1"));
    writer
        .write_event(Event::Start(score))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    // <work><work-title>
    writer
        .write_event(Event::Start(BytesStart::new("work")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    let short_id: String = transcription.audio_id.chars().take(8).collect();
    write_text_elem(
        &mut writer,
        "work-title",
        &format!("Practune Transcription - {short_id}"),
    )?;
    writer
        .write_event(Event::End(BytesEnd::new("work")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    // <part-list>
    writer
        .write_event(Event::Start(BytesStart::new("part-list")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    let mut sp = BytesStart::new("score-part");
    sp.push_attribute(("id", "P1"));
    writer
        .write_event(Event::Start(sp))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    write_text_elem(&mut writer, "part-name", "Vocal / Solo")?;
    writer
        .write_event(Event::End(BytesEnd::new("score-part")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new("part-list")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    // <part id="P1">
    let mut part = BytesStart::new("part");
    part.push_attribute(("id", "P1"));
    writer
        .write_event(Event::Start(part))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    let bpm = if transcription.bpm > 0.0 {
        transcription.bpm
    } else {
        120.0
    };
    let sec_per_beat = 60.0 / bpm;
    let sec_per_measure = sec_per_beat * 4.0;

    let mut measure_num = 1usize;
    let mut current_measure_end = sec_per_measure;

    let open_measure = |w: &mut Writer<Cursor<Vec<u8>>>, num: usize| -> Result<(), ExportError> {
        let mut m = BytesStart::new("measure");
        let num_s = num.to_string();
        m.push_attribute(("number", num_s.as_str()));
        w.write_event(Event::Start(m))
            .map_err(|e| ExportError::Xml(e.to_string()))
    };

    open_measure(&mut writer, measure_num)?;

    // Measure 1 attributes
    writer
        .write_event(Event::Start(BytesStart::new("attributes")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    write_text_elem(&mut writer, "divisions", "4")?;

    writer
        .write_event(Event::Start(BytesStart::new("time")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    write_text_elem(&mut writer, "beats", "4")?;
    write_text_elem(&mut writer, "beat-type", "4")?;
    writer
        .write_event(Event::End(BytesEnd::new("time")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    writer
        .write_event(Event::Start(BytesStart::new("clef")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    write_text_elem(&mut writer, "sign", "G")?;
    write_text_elem(&mut writer, "line", "2")?;
    writer
        .write_event(Event::End(BytesEnd::new("clef")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    writer
        .write_event(Event::End(BytesEnd::new("attributes")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    for note in &transcription.notes {
        while note.start >= current_measure_end {
            writer
                .write_event(Event::End(BytesEnd::new("measure")))
                .map_err(|e| ExportError::Xml(e.to_string()))?;
            measure_num += 1;
            current_measure_end += sec_per_measure;
            open_measure(&mut writer, measure_num)?;
        }

        writer
            .write_event(Event::Start(BytesStart::new("note")))
            .map_err(|e| ExportError::Xml(e.to_string()))?;
        writer
            .write_event(Event::Start(BytesStart::new("pitch")))
            .map_err(|e| ExportError::Xml(e.to_string()))?;

        let step = note
            .note_name
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "C".to_string());
        write_text_elem(&mut writer, "step", &step)?;

        if note.note_name.contains('#') {
            write_text_elem(&mut writer, "alter", "1")?;
        }

        write_text_elem(&mut writer, "octave", &note.octave.to_string())?;
        writer
            .write_event(Event::End(BytesEnd::new("pitch")))
            .map_err(|e| ExportError::Xml(e.to_string()))?;

        let dur_divs = 1i32.max(((note.duration / sec_per_beat) * 4.0).round() as i32);
        write_text_elem(&mut writer, "duration", &dur_divs.to_string())?;

        let type_str = if dur_divs >= 16 {
            "whole"
        } else if dur_divs >= 8 {
            "half"
        } else if dur_divs >= 4 {
            "quarter"
        } else if dur_divs >= 2 {
            "eighth"
        } else {
            "16th"
        };
        write_text_elem(&mut writer, "type", type_str)?;

        writer
            .write_event(Event::End(BytesEnd::new("note")))
            .map_err(|e| ExportError::Xml(e.to_string()))?;
    }

    writer
        .write_event(Event::End(BytesEnd::new("measure")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new("part")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new("score-partwise")))
        .map_err(|e| ExportError::Xml(e.to_string()))?;

    let xml_bytes = writer.into_inner().into_inner();
    fs::write(&out_path, xml_bytes)?;
    Ok(out_path)
}

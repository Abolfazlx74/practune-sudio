//! Full HTTP API & Integration Tests for `practune-server` (Axum).
//!
//! Uses an isolated `TempDir` storage root so `backend/storage/` is never modified.
//! Tests every single route, happy path, MIDI/MusicXML export, Basic Pitch & YIN
//! transcription, imported recording evaluation, and 400/404 error edge cases.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use practune_dsp::midi_to_hz;
use practune_dsp::wav_codec::encode_wav_pcm16;
use practune_server::{AppState, build_router};
use practune_storage::StorageManager;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

fn build_test_app() -> (axum::Router, TempDir) {
    let dir = TempDir::new().expect("tempdir");
    let storage = StorageManager::new(dir.path()).expect("storage");
    let state = AppState {
        storage: Arc::new(storage),
    };
    (build_router(state), dir)
}

fn make_test_wav_bytes() -> Vec<u8> {
    let sr = 22050u32;
    let midi_seq = [60, 64, 67, 72];
    let note_dur = 0.50_f64;
    let gap_dur = 0.08_f64;
    let total = 0.1 + midi_seq.len() as f64 * (note_dur + gap_dur) + 0.15;
    let n = (total * sr as f64) as usize;
    let mut y = vec![0.0_f32; n];
    for (idx, &midi) in midi_seq.iter().enumerate() {
        let freq = midi_to_hz(midi as f64);
        let s0 = ((0.1 + idx as f64 * (note_dur + gap_dur)) * sr as f64) as usize;
        let len = (note_dur * sr as f64) as usize;
        for i in 0..len {
            if s0 + i >= n {
                break;
            }
            let t = i as f64 / sr as f64;
            let env = if i < 200 {
                i as f64 / 200.0
            } else if i + 200 > len {
                (len - i) as f64 / 200.0
            } else {
                1.0
            };
            y[s0 + i] = ((0.7 * (2.0 * std::f64::consts::PI * freq * t).sin()
                + 0.2 * (2.0 * std::f64::consts::PI * 2.0 * freq * t).sin())
                * env) as f32;
        }
    }
    encode_wav_pcm16(&y, sr)
}

fn multipart_body(boundary: &str, field_name: &str, filename: &str, content_type: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("valid JSON response")
}

#[tokio::test]
async fn test_health_and_root_endpoints() {
    let (app, _dir) = build_test_app();

    let r1 = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    let j1 = read_json(r1).await;
    assert_eq!(j1["status"], "online");

    let r2 = app
        .oneshot(Request::builder().uri("/api/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);
    let j2 = read_json(r2).await;
    assert_eq!(j2["status"], "ok");
}

#[tokio::test]
async fn test_error_edge_cases_upload_and_missing_resources() {
    let (app, _dir) = build_test_app();
    let boundary = "PRACTUNETESTBOUNDARY";

    // Unsupported format (.txt) -> 400
    let bad_ext_body = multipart_body(boundary, "file", "notes.txt", "text/plain", b"hello");
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/audio/upload")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(bad_ext_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let err = read_json(r).await;
    assert!(err["detail"].as_str().unwrap().contains("Unsupported"));

    // Corrupted WAV bytes -> 400
    let corrupt_body = multipart_body(boundary, "file", "broken.wav", "audio/wav", b"not a valid wav");
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/audio/upload")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(corrupt_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // Missing audio ID -> 404
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/audio/nonexistent-id-12345")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let err = read_json(r).await;
    assert!(err["detail"].is_string());
}

#[tokio::test]
async fn test_full_studio_api_lifecycle() {
    let (app, _dir) = build_test_app();
    let wav = make_test_wav_bytes();
    let boundary = "PRACTUNEFLOWBOUNDARY";

    // 1. Upload WAV
    let upload_body = multipart_body(boundary, "file", "c_major_arpeggio.wav", "audio/wav", &wav);
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/audio/upload")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(upload_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let uploaded = read_json(r).await;
    let audio_id = uploaded["id"].as_str().unwrap().to_string();
    assert!(uploaded["duration"].as_f64().unwrap() > 2.0);
    assert!(!uploaded["waveform_overview"].as_array().unwrap().is_empty());

    // 2. List & Get & File stream
    let r = app
        .clone()
        .oneshot(Request::builder().uri("/api/audio/list").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let list = read_json(r).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/audio/{audio_id}/file"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let file_bytes = r.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&file_bytes[0..4], b"RIFF");

    // 3. Preprocess (Noise Reduction + Normalization)
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/audio/{audio_id}/preprocess"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "noise_reduction_enabled": true,
                        "noise_reduction_intensity": 0.4,
                        "normalize_enabled": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let proc_info = read_json(r).await;
    assert!(proc_info["id"].as_str().unwrap().starts_with("proc_"));

    // 4. Trim (valid + invalid bounds)
    let r_bad_trim = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/audio/{audio_id}/trim"))
                .header("content-type", "application/json")
                .body(Body::from(json!({"start_time": 1.5, "end_time": 0.5}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad_trim.status(), StatusCode::BAD_REQUEST);

    let r_trim = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/audio/{audio_id}/trim"))
                .header("content-type", "application/json")
                .body(Body::from(json!({"start_time": 0.1, "end_time": 1.5}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_trim.status(), StatusCode::OK);
    let trimmed = read_json(r_trim).await;
    assert!(trimmed["id"].as_str().unwrap().starts_with("trim_"));
    assert!((trimmed["duration"].as_f64().unwrap() - 1.4).abs() < 0.05);

    // 5. Transcribe with YIN
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/audio/{audio_id}/transcribe?source_type=vocal&engine=yin"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let trans_yin = read_json(r).await;
    assert_eq!(trans_yin["transcription_engine"], "DSP YIN & Onset Tracker");
    assert!(trans_yin["notes"].as_array().unwrap().len() >= 4);

    // 6. Transcribe with Basic Pitch Neural Engine (basic-pitch-rs)
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/audio/{audio_id}/transcribe?source_type=instrument&engine=basic_pitch"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let trans_bp = read_json(r).await;
    assert_eq!(trans_bp["transcription_engine"], "Spotify Basic Pitch & YIN Hybrid");
    assert!(trans_bp["notes"].as_array().unwrap().len() >= 4);

    // 7. GET cached transcription
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/audio/{audio_id}/transcription?source_type=instrument&engine=basic_pitch"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    // 8. Pitch Correction (NewTone)
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/audio/{audio_id}/correct"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"pitch_center_strength": 0.8, "pitch_variation_reduction": 0.6}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let corrected = read_json(r).await;
    assert_eq!(
        corrected["notes"].as_array().unwrap().len(),
        trans_bp["notes"].as_array().unwrap().len()
    );

    // 9. Export MIDI (both GET and POST) & MusicXML (both GET and POST)
    for method in [Method::GET, Method::POST] {
        let r_mid = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method.clone())
                    .uri(format!("/api/audio/{audio_id}/export/midi"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_mid.status(), StatusCode::OK);
        let mid_bytes = r_mid.into_body().collect().await.unwrap().to_bytes();
        assert!(mid_bytes.len() > 20);
        assert_eq!(&mid_bytes[0..4], b"MThd");

        let r_xml = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(format!("/api/audio/{audio_id}/export/musicxml"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_xml.status(), StatusCode::OK);
        let xml_bytes = r_xml.into_body().collect().await.unwrap().to_bytes();
        let xml_str = std::str::from_utf8(&xml_bytes).unwrap();
        assert!(xml_str.contains("<score-partwise"));
    }

    // 10. Practice Evaluation (JSON contour)
    let eval_req = json!({
        "reference_notes": trans_bp["notes"],
        "performance_pitches": trans_bp["pitch_contour"],
        "tolerance_cents": 70.0,
        "studio_type": "instrument",
        "practice_mode": "full"
    });
    let r_eval = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/practice/evaluate")
                .header("content-type", "application/json")
                .body(Body::from(eval_req.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_eval.status(), StatusCode::OK);
    let eval_json = read_json(r_eval).await;
    assert!(eval_json["overall_score"].as_f64().unwrap() >= 95.0);

    // 11. Practice Evaluate-Recording (Multipart WAV self-match)
    let mut rec_body = Vec::new();
    rec_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"audio_id\"\r\n\r\n{audio_id}\r\n"
        )
        .as_bytes(),
    );
    rec_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"studio_type\"\r\n\r\ninstrument\r\n"
        )
        .as_bytes(),
    );
    rec_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"take.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    rec_body.extend_from_slice(&wav);
    rec_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let r_rec = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/practice/evaluate-recording")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(rec_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rec.status(), StatusCode::OK);
    let rec_eval = read_json(r_rec).await;
    assert_eq!(rec_eval["evaluation_mode"], "imported");
    assert!(rec_eval["overall_score"].as_f64().unwrap() >= 95.0);

    // 12. GET single audio metadata matches uploaded ID
    let r_get = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/audio/{audio_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_get.status(), StatusCode::OK);
    let meta = read_json(r_get).await;
    assert_eq!(meta["id"], audio_id);
}

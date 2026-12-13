//! Axum HTTP router and API handlers with 100% parity to `backend/app/main.py`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use practune_dsp::correction::simplify_and_correct_pitch;
use practune_dsp::evaluation::evaluate_performance;
use practune_export::{export_to_midi, export_to_musicxml};
use practune_storage::{StorageError, StorageManager};
use practune_transcription::{
    TranscriptionError, evaluate_imported_performance, get_or_compute_transcription,
    transcribe_audio,
};
use practune_types::{
    AudioInfo, CorrectionRequest, EvaluationRequest, EvaluationResponse, PreprocessRequest,
    TranscriptionResult, TrimRequest,
};
use serde::Deserialize;
use serde_json::json;
use tower_http::cors::{Any, CorsLayer};

#[derive(Clone)]
pub struct AppState {
    pub storage: Arc<StorageManager>,
}

/// FastAPI-compatible JSON error payload: `{"detail": "..."}`.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub detail: String,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            detail: msg.into(),
        }
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            detail: msg.into(),
        }
    }
    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            detail: msg.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "detail": self.detail }))).into_response()
    }
}

impl From<StorageError> for ApiError {
    fn from(err: StorageError) -> Self {
        match err {
            StorageError::UnsupportedFormat(e) => {
                ApiError::bad_request(format!("Unsupported audio format '{e}'. Supported: .wav, .mp3, .flac, .ogg"))
            }
            StorageError::InvalidInput(msg) => ApiError::bad_request(msg),
            StorageError::AudioIo(err) => ApiError::bad_request(format!("Invalid or corrupted audio file: {err}")),
            StorageError::NotFound(msg) => ApiError::not_found(msg),
            other => ApiError::internal(other.to_string()),
        }
    }
}

impl From<TranscriptionError> for ApiError {
    fn from(err: TranscriptionError) -> Self {
        match err {
            TranscriptionError::NotFound(msg) => ApiError::not_found(msg),
            TranscriptionError::InvalidInput(msg) => ApiError::bad_request(msg),
            TranscriptionError::Storage(s) => ApiError::from(s),
            other => ApiError::internal(other.to_string()),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct TranscribeQuery {
    #[serde(default = "default_source_type")]
    pub source_type: String,
    pub engine: Option<String>,
}

fn default_source_type() -> String {
    "instrument".to_string()
}

pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/", get(root))
        .route("/health", get(health_check))
        .route("/api/health", get(health_check))
        .route("/api/audio/list", get(get_recent_audios))
        .route("/api/audio/upload", post(upload_audio))
        .route("/api/audio/{audio_id}", get(get_audio))
        .route("/api/audio/{audio_id}/file", get(get_audio_stream))
        .route("/api/audio/{audio_id}/preprocess", post(preprocess_audio))
        .route("/api/audio/{audio_id}/trim", post(trim_audio_endpoint))
        .route("/api/audio/{audio_id}/transcribe", post(run_transcription))
        .route("/api/audio/{audio_id}/transcription", get(fetch_transcription))
        .route("/api/audio/{audio_id}/correct", post(correct_pitch))
        .route(
            "/api/audio/{audio_id}/export/midi",
            get(export_midi).post(export_midi),
        )
        .route(
            "/api/audio/{audio_id}/export/musicxml",
            get(export_musicxml).post(export_musicxml),
        )
        .route("/api/practice/evaluate", post(evaluate_user_practice))
        .route(
            "/api/practice/evaluate-recording",
            post(evaluate_recorded_file),
        )
        // Allow up to 100 MB audio uploads (Axum defaults to 2 MB)
        .layer(DefaultBodyLimit::max(100 * 1024 * 1024))
        .layer(cors)
        .with_state(state)
}

async fn root() -> Json<serde_json::Value> {
    Json(json!({
        "service": "Practune AI Music Analysis & Learning Studio API (Rust)",
        "status": "online",
        "runtime": "rust-axum",
        "frontend_ui_url": "http://127.0.0.1:5173",
        "endpoints": {
            "health": "/api/health",
            "audio_list": "/api/audio/list",
            "upload": "/api/audio/upload",
            "transcribe": "/api/audio/{audio_id}/transcribe",
            "evaluate": "/api/practice/evaluate"
        }
    }))
}

async fn health_check() -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "Practune API",
        "engine": "rust"
    }))
}

async fn get_recent_audios(
    State(state): State<AppState>,
) -> Result<Json<Vec<AudioInfo>>, ApiError> {
    let storage = state.storage.clone();
    let list = tokio::task::spawn_blocking(move || storage.list_all_audios())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(list))
}

async fn upload_audio(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<AudioInfo>, ApiError> {
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut filename = "upload.wav".to_string();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid multipart payload: {e}")))?
    {
        if field.name() == Some("file") || file_bytes.is_none() {
            if let Some(fname) = field.file_name() {
                filename = fname.to_string();
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(format!("Failed reading upload bytes: {e}")))?;
            file_bytes = Some(bytes.to_vec());
            break;
        }
    }

    let contents = file_bytes.ok_or_else(|| ApiError::bad_request("Missing 'file' upload field"))?;
    let storage = state.storage.clone();
    let info = tokio::task::spawn_blocking(move || storage.save_uploaded_file(&contents, &filename))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;

    Ok(Json(info))
}

async fn get_audio(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
) -> Result<Json<AudioInfo>, ApiError> {
    let storage = state.storage.clone();
    let info = tokio::task::spawn_blocking(move || storage.get_audio_info(&audio_id))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??
        .ok_or_else(|| ApiError::not_found("Audio file not found"))?;
    Ok(Json(info))
}

async fn get_audio_stream(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
) -> Result<Response, ApiError> {
    let filepath = state
        .storage
        .get_audio_filepath(&audio_id)
        .ok_or_else(|| ApiError::not_found("Audio file not found on disk"))?;

    let ext = filepath
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_lowercase()))
        .unwrap_or_default();

    let media_type = match ext.as_str() {
        ".wav" => "audio/wav",
        ".mp3" => "audio/mpeg",
        ".flac" => "audio/flac",
        ".ogg" => "audio/ogg",
        _ => "application/octet-stream",
    };

    let filename = filepath
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("audio.wav")
        .to_string();

    let bytes = tokio::fs::read(&filepath)
        .await
        .map_err(|e| ApiError::internal(format!("Failed reading audio file: {e}")))?;

    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
    if let Ok(disp) = HeaderValue::from_str(&format!("inline; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));

    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
}

async fn preprocess_audio(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
    Json(request): Json<PreprocessRequest>,
) -> Result<Json<AudioInfo>, ApiError> {
    if !(0.0..=1.0).contains(&request.noise_reduction_intensity) {
        return Err(ApiError::bad_request(
            "noise_reduction_intensity must be between 0.0 and 1.0",
        ));
    }
    let storage = state.storage.clone();
    let info = tokio::task::spawn_blocking(move || storage.apply_preprocessing(&audio_id, &request))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(info))
}

async fn trim_audio_endpoint(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
    Json(request): Json<TrimRequest>,
) -> Result<Json<AudioInfo>, ApiError> {
    if request.start_time < 0.0 || request.end_time <= request.start_time {
        return Err(ApiError::bad_request(
            "Invalid trim range: end_time must be strictly greater than start_time (>= 0)",
        ));
    }
    let storage = state.storage.clone();
    let info = tokio::task::spawn_blocking(move || {
        storage.trim_audio(&audio_id, request.start_time, request.end_time)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(info))
}

async fn run_transcription(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
    Query(query): Query<TranscribeQuery>,
) -> Result<Json<TranscriptionResult>, ApiError> {
    let storage = state.storage.clone();
    let result = tokio::task::spawn_blocking(move || {
        transcribe_audio(
            &storage,
            &audio_id,
            &query.source_type,
            query.engine.as_deref(),
        )
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(result))
}

async fn fetch_transcription(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
    Query(query): Query<TranscribeQuery>,
) -> Result<Json<TranscriptionResult>, ApiError> {
    let storage = state.storage.clone();
    let result = tokio::task::spawn_blocking(move || {
        get_or_compute_transcription(
            &storage,
            &audio_id,
            &query.source_type,
            query.engine.as_deref(),
        )
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(result))
}

async fn correct_pitch(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
    Json(request): Json<CorrectionRequest>,
) -> Result<Json<TranscriptionResult>, ApiError> {
    if !(0.0..=1.0).contains(&request.pitch_center_strength)
        || !(0.0..=1.0).contains(&request.pitch_variation_reduction)
    {
        return Err(ApiError::bad_request(
            "pitch_center_strength and pitch_variation_reduction must be between 0.0 and 1.0",
        ));
    }
    let storage = state.storage.clone();
    let corrected = tokio::task::spawn_blocking(move || -> Result<TranscriptionResult, ApiError> {
        let tr = get_or_compute_transcription(&storage, &audio_id, "instrument", None)?;
        Ok(simplify_and_correct_pitch(&tr, &request))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    Ok(Json(corrected))
}

async fn export_midi(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
) -> Result<Response, ApiError> {
    let storage = state.storage.clone();
    let (bytes, filename) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, String), ApiError> {
        let tr = storage
            .load_cached_transcription(&audio_id)?
            .ok_or_else(|| ApiError::not_found("Transcription not found"))?;
        let path = export_to_midi(&tr, &storage.exports_dir)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let bytes = std::fs::read(&path).map_err(|e| ApiError::internal(e.to_string()))?;
        Ok((bytes, format!("{}.mid", tr.audio_id)))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/midi"));
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }

    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
}

async fn export_musicxml(
    State(state): State<AppState>,
    Path(audio_id): Path<String>,
) -> Result<Response, ApiError> {
    let storage = state.storage.clone();
    let (bytes, filename) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, String), ApiError> {
        let tr = storage
            .load_cached_transcription(&audio_id)?
            .ok_or_else(|| ApiError::not_found("Transcription not found"))?;
        let path = export_to_musicxml(&tr, &storage.exports_dir)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let bytes = std::fs::read(&path).map_err(|e| ApiError::internal(e.to_string()))?;
        Ok((bytes, format!("{}.musicxml", tr.audio_id)))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.recordare.musicxml+xml"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }

    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
}

async fn evaluate_user_practice(
    Json(request): Json<EvaluationRequest>,
) -> Result<Json<EvaluationResponse>, ApiError> {
    let resp = tokio::task::spawn_blocking(move || evaluate_performance(&request))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(resp))
}

async fn evaluate_recorded_file(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<EvaluationResponse>, ApiError> {
    let mut audio_id: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut filename = "recording.wav".to_string();
    let mut tolerance_cents = 50.0_f64;
    let mut transpose_semitones = 0_i32;
    let mut studio_type = "vocal".to_string();
    let mut section_start: Option<f64> = None;
    let mut section_end: Option<f64> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid multipart payload: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "audio_id" => {
                audio_id = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad_request(e.to_string()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = fname.to_string();
                }
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(e.to_string()))?;
                file_bytes = Some(bytes.to_vec());
            }
            "tolerance_cents" => {
                if let Ok(t) = field.text().await {
                    if let Ok(v) = t.parse::<f64>() {
                        tolerance_cents = v;
                    }
                }
            }
            "transpose_semitones" => {
                if let Ok(t) = field.text().await {
                    if let Ok(v) = t.parse::<i32>() {
                        transpose_semitones = v;
                    }
                }
            }
            "studio_type" => {
                if let Ok(t) = field.text().await {
                    if !t.is_empty() {
                        studio_type = t;
                    }
                }
            }
            "section_start" => {
                if let Ok(t) = field.text().await {
                    section_start = t.parse::<f64>().ok();
                }
            }
            "section_end" => {
                if let Ok(t) = field.text().await {
                    section_end = t.parse::<f64>().ok();
                }
            }
            _ => {}
        }
    }

    let audio_id = audio_id.ok_or_else(|| ApiError::bad_request("Missing 'audio_id' field"))?;
    let bytes = file_bytes.ok_or_else(|| ApiError::bad_request("Missing 'file' field"))?;
    let storage = state.storage.clone();

    let resp = tokio::task::spawn_blocking(move || {
        evaluate_imported_performance(
            &storage,
            &audio_id,
            &bytes,
            &filename,
            tolerance_cents,
            transpose_semitones,
            &studio_type,
            section_start,
            section_end,
        )
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    Ok(Json(resp))
}

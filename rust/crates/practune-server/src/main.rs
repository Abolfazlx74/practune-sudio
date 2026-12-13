//! Entrypoint for the Practune Studio Rust HTTP Server (Axum + Tokio).

use std::path::PathBuf;
use std::sync::Arc;

use practune_server::{AppState, build_router};
use practune_storage::StorageManager;
use practune_transcription::get_basic_pitch_model;
use tracing_subscriber::EnvFilter;

fn resolve_storage_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("PRACTUNE_STORAGE_DIR") {
        return PathBuf::from(env_dir);
    }
    // Preserve seamless access to storage if launched from repo root or rust/
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let candidate_root = cwd.join("storage");
    if candidate_root.exists() {
        return candidate_root;
    }
    let candidate_parent = cwd.join("..").join("storage");
    if candidate_parent.exists() {
        return candidate_parent;
    }
    candidate_root
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let storage_dir = resolve_storage_dir();
    tracing::info!("Practune Rust Backend using storage directory: {}", storage_dir.display());
    let storage = Arc::new(StorageManager::new(&storage_dir)?);

    // Preload pure-Rust Basic Pitch model in background thread (matching FastAPI startup)
    std::thread::Builder::new()
        .name("BasicPitchPreloader".to_string())
        .spawn(|| {
            let t0 = std::time::Instant::now();
            match get_basic_pitch_model() {
                Ok(_) => tracing::info!(
                    "Basic Pitch (basic-pitch-rs / tract) preloaded in {:.1} ms",
                    t0.elapsed().as_secs_f64() * 1000.0
                ),
                Err(e) => tracing::warn!("Basic Pitch preload failed: {e}"),
            }
        })?;

    let app = build_router(AppState { storage });

    let host = std::env::var("PRACTUNE_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = std::env::var("PRACTUNE_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8000);
    let addr = format!("{host}:{port}");

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Practune Studio Rust API listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

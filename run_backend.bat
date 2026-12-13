@echo off
cd /d "%~dp0"
echo Starting Practune Studio Rust Backend (Axum on http://127.0.0.1:8000)...
if exist "rust\target\release\practune-server.exe" (
    "rust\target\release\practune-server.exe"
) else (
    cargo run --manifest-path rust\Cargo.toml --release --bin practune-server
)
pause

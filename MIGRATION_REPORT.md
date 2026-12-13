# Practune Studio — Complete Python-to-Rust Migration Report

> **Status:** Complete, Validated & Cleaned Up (Pure Rust)  
> **Target Architecture:** Pure-Rust Backend (`Axum` + `basic-pitch-rs` / `tract`) + Rust WebAssembly Client DSP (`practune-wasm`) + React 19 / TypeScript Frontend  
> **Runtime Python Dependency:** **None** (`backend/` and temporary regression-test artifacts have been completely removed after validation; user storage migrated cleanly to `storage/`)

---

## 1. Original Architecture (Before Migration)

Before migration, Practune Studio operated as a two-tier local application:

- **Backend (`backend/app/`)**: Python 3.11 + FastAPI + Uvicorn serving REST endpoints on `127.0.0.1:8000`.
  - Heavy ML/DSP dependencies: TensorFlow 2.15 (`basic-pitch 0.4.0`), `librosa 0.11`, `scipy 1.14`, `numpy 1.26`, `soundfile 0.13`, `noisereduce 3.0`, `mido 1.3`.
  - Cold-start Basic Pitch SavedModel load took **~13.4 seconds** and consumed **616.1 MB RSS RAM**.
- **Frontend (`frontend/src/`)**: React 19 + TypeScript + Vite 6 on `127.0.0.1:5173`.
  - Real-time 60 FPS microphone pitch tracking implemented in TypeScript (`micPitchTracker.ts`) using Web Audio API `AnalyserNode` + JS YIN loop.
  - Interactive DAW UI (Canvas Piano Roll, Waveform Zoom/Slice, OpenSheetMusicDisplay Sheet Music, Practice Studio, IndexedDB local history).
- **Persistence (`backend/storage/`)**: Local filesystem directories (`uploads/`, `uploads/metadata/`, `processed/`, `transcriptions/`, `exports/`).

---

## 2. New Rust-First Architecture

The migrated architecture replaces the entire Python backend with a modular 8-crate Cargo workspace (`rust/`) and accelerates client-side real-time pitch tracking with a 24 KB zero-copy WebAssembly module:

```mermaid
flowchart TD
    subgraph Client ["Frontend (React 19 + TypeScript + Web Audio API)"]
        UI["DAW Studio UI (PianoRoll, AudioWorkspace, PracticeStudio, OSMD)"]
        MIC["micPitchTracker.ts (Web Audio API + VAD)"]
        WASM["practune_dsp.wasm (24 KB Rust WASM: Zero-Copy YIN + RMS)"]
        IDB["IndexedDB (Practice History & Custom Recordings)"]
        MIC --> WASM
    end

    subgraph RustServer ["Rust Backend (practune-server — Axum 0.8 + Tokio on :8000)"]
        API["practune-server (REST Router, CORS, 100 MB Multipart, FastAPI Parity)"]
        STORAGE["practune-storage (Atomic Disk Persistence on storage/)"]
        AUDIOIO["practune-audio-io (symphonia Decode, rubato Resample, STFT Spectral Gate, hound WAV)"]
        TRANS["practune-transcription (basic-pitch-rs + tract ONNX + Practune Post-Processing)"]
        DSP["practune-dsp (Pure-Rust YIN, Spectral Flux Onsets, Krumhansl Key, Hybrid BPM, NewTone, Evaluation)"]
        EXPORT["practune-export (midly Format-1 MIDI + quick-xml MusicXML 3.1)"]
        TYPES["practune-types (Canonical Serde Schemas — 100% Pydantic Parity)"]

        API --> STORAGE & TRANS & DSP & EXPORT
        TRANS --> DSP & AUDIOIO & STORAGE
        STORAGE --> AUDIOIO & DSP
        AUDIOIO & TRANS & DSP & EXPORT & STORAGE --> TYPES
    end

    UI <-->|REST JSON & Multipart /api/*| API
```

### Rust Workspace Crate Responsibilities

| Crate | Path | Responsibility | Target |
| :--- | :--- | :--- | :--- |
| `practune-types` | `rust/crates/practune-types` | Canonical `serde` request/response structs (`AudioInfo`, `NoteItem`, `PitchFrame`, `TranscriptionResult`, `EvaluationRequest`, `EvaluationResponse`, etc.) with exact JSON field names and defaults matching `schemas.py`. | Native + WASM |
| `practune-dsp` | `rust/crates/practune-dsp` | Zero-OS pure-Rust math & DSP core: YIN F0 estimator (`compute_yin_pitch`, `yin_detect_realtime`), STFT spectral flux onsets, Krumhansl-Schmuckler chroma key estimation, hybrid Mel-novelty + IOI BPM estimator, YIN monophonic note/transition/vibrato segmentation, NewTone pitch correction, vocal & polyphonic instrument practice evaluation engine, PCM16 WAV encoder. | Native + WASM |
| `practune-audio-io` | `rust/crates/practune-audio-io` | Multi-format decoding (`WAV`, `MP3`, `FLAC`, `OGG` via `symphonia`), mono downmix, DC-offset removal, high-quality sinc resampling (`rubato`), STFT stationary spectral-gating noise reduction, `-1.0 dB` peak normalization, sample-accurate trimming, WAV output (`hound`). | Native |
| `practune-transcription` | `rust/crates/practune-transcription` | Integrates `basic-pitch-rs` (with bundled `nmp.onnx` + `OnceLock` singleton preloading), replicates Practune's harmonic ghost pruning, adjacent fragment merging, polyphony analysis, YIN fallback, and imported recording evaluation. | Native |
| `practune-export` | `rust/crates/practune-export` | Standard MIDI File Format 1 (`midly`) and MusicXML 3.1 (`quick-xml`) generators with exact tempo/key/rest/measure serialization. | Native |
| `practune-storage` | `rust/crates/practune-storage` | Manages `uploads/`, `processed/`, `transcriptions/`, and `exports/` under `storage/` with 100% metadata compatibility and atomic temporary-file writes. | Native |
| `practune-server` | `rust/crates/practune-server` | Axum 0.8 HTTP server preserving every endpoint path, HTTP method, query param, multipart upload, GET/POST export, and `{"detail": "..."}` error schema. | Native |
| `practune-wasm` | `rust/crates/practune-wasm` | Minimal `cdylib` (`wasm32-unknown-unknown`, **25,428 bytes** with `+simd128`) exporting zero-copy linear-memory buffer pointer (`get_input_buffer_ptr`, `process_pitch_frame`) for real-time 60 FPS microphone analysis. | `wasm32-unknown-unknown` |

---

## 3. Migrated Python Modules (Complete Mapping)

Every Python backend module has a complete, validated Rust replacement:

| Original Python Module | Migrated Rust Replacement | Status |
| :--- | :--- | :---: |
| `backend/app/config.py` | `practune-types` constants + `practune-storage::StorageManager` (`PRACTUNE_STORAGE_DIR` / auto-resolve `storage/`) | **Migrated** |
| `backend/app/models/schemas.py` | `rust/crates/practune-types/src/lib.rs` | **Migrated** |
| `backend/app/services/audio_service.py` | `practune-audio-io` + `practune-storage` | **Migrated** |
| `backend/app/services/dsp_service.py` | `practune-audio-io` (`preprocess_samples`, `trim_samples`, spectral gate NR, `-1.0 dB` peak norm) + `practune-storage` | **Migrated** |
| `backend/app/services/dsp_utils.py` | `practune-dsp` (`yin.rs`, `spectral.rs`, `tempo.rs`, `lib.rs`) + `practune-audio-io` (`load_audio`) | **Migrated** |
| `backend/app/services/pitch_transcription.py` | `practune-transcription/src/lib.rs` (`basic-pitch-rs`) + `practune-dsp/src/transcription_yin.rs` | **Migrated** |
| `backend/app/services/pitch_correction.py` | `practune-dsp/src/correction.rs` | **Migrated** |
| `backend/app/services/practice_service.py` | `practune-dsp/src/evaluation.rs` + `practune-transcription::evaluate_imported_performance` | **Migrated** |
| `backend/app/services/music_export.py` | `practune-export/src/lib.rs` | **Migrated** |
| `backend/app/main.py` | `practune-server/src/lib.rs` + `src/main.rs` | **Migrated** |

---

## 4. Migrated JavaScript / TypeScript Modules

Computational real-time DSP inside the browser was evaluated and selectively migrated to Rust/WASM:

| Frontend Module | What Was Migrated to Rust/WASM | Integration File |
| :--- | :--- | :--- |
| `frontend/src/services/micPitchTracker.ts` | Per-frame YIN fundamental frequency estimation (`yinDetect` → `yin_detect_realtime` with stack scratch buffers) and frame RMS VAD calculation (`process_pitch_frame`), running on a reusable pre-allocated `Float32Array` view over WASM linear memory (zero per-frame heap allocation / zero JSON serialization). | `rust/crates/practune-wasm/src/lib.rs`, `frontend/public/practune_dsp.wasm` (25.4 KB, `+simd128`), `frontend/src/services/wasmPitch.ts` |

- **Graceful Fallback:** `wasmPitch.ts` loads `/practune_dsp.wasm` asynchronously using `fetch` + `WebAssembly.instantiate`. If WASM is unavailable in an exotic browser environment, `micPitchTracker.ts` seamlessly falls back to its pure TypeScript YIN loop with zero UX breakage.
- **No `wasm-bindgen` bloat:** By exposing a minimal C-ABI (`get_input_buffer_ptr`, `get_input_buffer_capacity`, `process_pitch_frame`, `get_last_frequency`, `get_last_confidence`, `get_last_rms`) over a `4096`-sample static buffer, the entire optimized `+simd128` WASM binary is only **25,428 bytes** with instant instantiation (< 2 ms).

---

## 5. Modules Intentionally Retained in JavaScript / TypeScript

Following sound browser-architecture principles, browser-native and UI-bound modules were intentionally kept in React/TypeScript:

- **React UI Components (`frontend/src/components/*.tsx`)**: `Navbar`, `Dashboard`, `AudioWorkspace`, `AudioRecorderModal`, `PianoRoll`, `PitchTimeline`, `SheetMusicView`, `PitchCorrectionControls`, `PracticeStudio`, `EvaluationModal`, `SettingsModal`, `SmartHistoryModal`. Moving DOM/Canvas 2D rendering or React state into WASM adds serialization overhead without benefit.
- **Web Audio API & Recording (`synth.ts`, `AudioRecorderModal.tsx`, browser mic acquisition in `micPitchTracker.ts`)**: `AudioContext`, `MediaDevices.getUserMedia`, `AnalyserNode`, and polyphonic Web Audio oscillator scheduling are native browser APIs.
- **IndexedDB Persistence (`historyService.ts`, `projectService.ts`)**: Direct asynchronous browser storage for user projects, practice history, and custom recorded audio blobs.
- **OpenSheetMusicDisplay (`SheetMusicView.tsx`)**: Third-party JS MusicXML engraving engine consuming MusicXML generated by the Rust backend.
- **REST Client (`api.ts`)**: Typed `fetch` wrapper pointing transparently to the identical `/api/*` contract on `127.0.0.1:8000`.

---

## 6. Basic Pitch Rust (`basic-pitch-rs`) Integration Details

- **Source Repository:** `https://github.com/AThevon/basic-pitch-rs.git` pinned to commit `e8c6766e0d87743d6de66cd553b9353c06b36840` (`v0.2.0`).
- **Inference Engine:** Pure-Rust `tract-onnx` (`tract-linalg` with AVX2/FMA SIMD kernels) running the official bundled `nmp.onnx` neural model (**230 KB**, embedded directly in the Rust binary via `bundled-model` feature — no external Python environment, TensorFlow runtime, or manual model download required).
- **Exact Parity Configuration:**
  - Sample rate: `22,050 Hz` mono (`practune-audio-io` resamples via `rubato`).
  - `TrimMode::V0_4_0`: Matches Spotify Python `basic-pitch 0.4.0` window trimming behavior.
  - Note extraction parameters matching Practune's Python `predict(...)` call:
    - `onset_threshold = 0.55`
    - `frame_threshold = 0.32`
    - `minimum_note_length_ms = 60.0`
    - `include_pitch_bends = true`, `melodia_trick = true`
  - Model lifecycle: Preloaded once at server startup in a global `OnceLock<Result<BasicPitch, String>>` (`50.8–54.0 ms`), shared read-only across concurrent Tokio worker tasks (`BasicPitch::with_threads`).
- **Practune Custom Post-Processing Retained in Rust:**
  - Unphysical pitch range & micro-glitch pruning (`dur < 0.05s`, extreme MIDI with low amp).
  - Harmonic ghost overtone pruning (octave `+12`/`+24` and fifth+octave `+19`/`+31` overlap check).
  - Adjacent identical-pitch fragment merging (`gap < 0.08s`).
  - High-resolution interpolated pitch-bend contour generation for UI overlays & practice scoring.
  - Polyphony detection & suitability warnings.
  - Automatic graceful fallback to `practune-dsp` YIN transcription if Basic Pitch detects zero notes.

---

## 7. Dependencies Added & Their Purposes

| Crate | Purpose | Replaces (Python) |
| :--- | :--- | :--- |
| `basic-pitch-rs` | Polyphonic neural audio-to-MIDI transcription (`tract-onnx` + bundled `nmp.onnx`) | `basic-pitch` + `tensorflow` |
| `axum` 0.8 + `tokio` 1.x + `tower-http` | Async HTTP/1.1 REST API server, multipart uploads, CORS | `fastapi` + `uvicorn` + `python-multipart` |
| `serde` + `serde_json` | Strongly-typed zero-boilerplate JSON serialization/deserialization | `pydantic` + `json` |
| `symphonia` 0.5 | Pure-Rust audio demuxing & decoding (`WAV`, `MP3`, `FLAC`, `OGG/Vorbis`) | `soundfile` + `librosa.load` |
| `rubato` 0.16 | High-precision FFT/sinc audio sample-rate conversion to 22,050 Hz | `scipy.signal.resample_poly` |
| `hound` 3.5 | Clean PCM16 WAV writing for preprocessed/trimmed audio assets | `soundfile.write` |
| `realfft` 3.4 + `rustfft` 6.2 | Fast FFT/IFFT for STFT spectral flux onsets, chroma key, Mel-novelty BPM, and spectral-gating noise reduction | `scipy.signal.stft` + `numpy.fft` + `noisereduce` |
| `midly` 0.5 | Standard Format-1 MIDI (`.mid`) serialization | `mido` |
| `quick-xml` 0.37 | Standards-compliant MusicXML 3.1 (`.musicxml`) generation | Python `xml.etree.ElementTree` |
| `uuid`, `thiserror`, `anyhow`, `tracing`, `rayon` | UUID v4 asset IDs, typed error enums, structured logging, data parallelism | `uuid`, stdlib exceptions, `print` |

---

## 8. Tests Performed & Results

### 8.1 Rust Unit, DSP, Matching & Edge-Case Tests (`cargo test --release`)
- **`practune-dsp` inline unit tests:** **4 / 4 PASSED** (`0.00s`) — YIN 440 Hz accuracy, silence rejection, NewTone pitch centering, PCM16 WAV header encoding.
- **`practune-dsp` matching & edge-case suite (`matching_and_dsp_tests.rs`):** **16 / 16 PASSED** (`0.11s`) — Covers all evaluation scenarios from `backend/tests/test_audio_matching.py`:
  - Identical self-match (≥ 98%), +100 ms & -80 ms acoustic offset alignment (≥ 95%), 5% tempo drift (≥ 90%), +2 semitones off-key penalty (≤ 45%), 50% missing notes, +1.5 s severe shift penalty, complete silence & low-confidence noise (0%), 10-run mathematical determinism, instrument mode self-match (100%), inter-note transition immunity (≥ 98%), note-to-note mode (≥ 95%), missed-note robustness, polyphonic chord partial & full hit, NewTone pitch correction, and empty/silence/short-buffer edge cases.
- **`practune-server` HTTP API integration & error tests (`api_tests.rs`):** **3 / 3 PASSED** (`0.28s`) — Tests `/`, `/api/health`, valid upload, unsupported `.txt` (400), corrupted `.wav` (400), missing ID (404), invalid trim bounds (400), valid trim, preprocessing, YIN & Basic Pitch transcription, cached GET transcription, NewTone correction, GET & POST MIDI (`MThd`) and MusicXML (`<score-partwise`) exports, JSON practice evaluation, and multipart `/api/practice/evaluate-recording` self-match.
- **Total Rust automated suite:** **23 / 23 PASSED (0 failed) in 0.39s.**

### 8.2 Live HTTP End-to-End Verification (against live `practune-server.exe`)
- Executed end-to-end API verification against `practune-server.exe` listening on `http://127.0.0.1:8000` backed by the full `storage/` library (**249 existing audio assets**, **798 total storage files**):
  - Full 7-step E2E workflow (Health, Library List, Basic Pitch Transcription of 13.34s MP3 → 52 notes, Pitch Correction, Practice Evaluation, MIDI export 469 B, MusicXML export 9,940 B) **PASSED**.
  - Post-cleanup live smoke test confirmed `/api/health` (`{"engine":"rust","service":"Practune API","status":"ok"}`) and `/api/audio/list` (**249** audios from `storage/`) **PASSED**.

### 8.3 Frontend & WebAssembly Build Verification
- `practune-wasm` compiled cleanly for `wasm32-unknown-unknown --release` with `-C target-feature=+simd128` (**25,428 bytes** → `frontend/public/practune_dsp.wasm`).
- `tsc --noEmit` exited with code `0` (**0 TypeScript errors**).
- `vite build` succeeded in **5.18s** using the pure-JS `@tailwindcss/node` Vite plugin (`86.32 kB` CSS bundle) and verified `frontend/dist/practune_dsp.wasm` is packaged.

### 8.4 Real-Audio Dataset Regression Suite (Pre-Cleanup Validation)
Prior to removing the legacy Python `backend/` directory, all 9 recordings and 4 paired takes in a real-world multi-version audio regression dataset (9 audio files + 15 `.flp` project files) were run side-by-side through both Python and Rust pipelines:
- **Failed Regression Checks:** **0 / 9 files, 0 / 4 pairs** (**100% PASS**).
- **Key Estimation Parity:** **9 / 9 exact matches (100%)**.
- **Instrument Mode Pairwise Scoring Parity (Python vs Rust):**
  - `three1.mp3` ↔ `three1(2).mp3`: Python **89.3%** vs Rust **89.3%** (Δ = **0.0%**, identical feedback strings)
  - `two1.mp3` ↔ `two1(2).mp3`: Python **96.9%** vs Rust **96.9%** (Δ = **0.0%**)
  - `two2.mp3` ↔ `two2(2).mp3`: Python **74.3%** vs Rust **74.3%** (Δ = **0.0%**)
  - `two3.mp3` ↔ `two3(2).mp3`: Python **93.6%** vs Rust **92.9%** (Δ = **0.7%**)

---

## 9. Performance Comparisons (Measured on This Machine)

All measurements were taken on the same Windows x86_64 machine using the 9 real-world audio files from the regression dataset and live server processes:

| Operation / Metric | Python Backend (FastAPI + TF) | Rust Backend (Axum + `tract`) | Improvement |
| :--- | :---: | :---: | :---: |
| **Basic Pitch Model Cold Load** | `13,398.4 ms` | **`50.8 ms`** | **263.7× faster** |
| **Server Idle RAM (RSS)** | `258.6 MB` (no model loaded) | **`16.3 MB`** (model preloaded!) | **15.9× lower** |
| **Server Active RAM (Basic Pitch Loaded)** | `616.1 MB` | **`21.4 MB`** | **28.8× lower (-96.5%)** |
| **DSP Preprocessing (Noise Red. + Norm)** | `78.6 – 106.7 ms` | **`8.96 – 10.07 ms`** | **8.4× – 11.6× faster** |
| **DSP YIN Transcription (per file)** | `550.0 – 778.8 ms` | **`21.1 – 22.3 ms`** | **25.5× – 36.9× faster** |
| **Basic Pitch Inference (1st file / warm)** | `2,881.7 ms` / `99.1 – 149.3 ms` | **`138.9 ms`** / **`58.5 – 69.5 ms`** | **20.7× cold / 1.5×–2.5× warm** |
| **Entire 9-File Dataset + 4 Pair Evals** | `~25+ seconds` | **`< 3.0 seconds`** | **> 8× faster** |

---

## 10. Learning-Oriented Rust Architecture Notes

For studying and maintaining the Rust codebase:

1. **Ownership & Borrowing (`&[f32]` vs `Vec<f32>`):** DSP algorithms in `practune-dsp` accept immutable borrowed slices (`&[f32]`, `&[NoteItem]`) instead of owning `Vec<T>`. This allows the same buffer decoded in `practune-audio-io` to be passed sequentially to waveform peak generation, onset detection, chroma key analysis, YIN pitch tracking, and BPM estimation without cloning audio buffers.
2. **Thread-Safe Singleton Model (`OnceLock<Result<BasicPitch, String>>`):** Instead of Python's mutable global `_BASIC_PITCH_MODEL`, Rust stores the loaded neural graph in a lock-free `std::sync::OnceLock`. Initialization happens once; subsequent reads are zero-cost immutable references (`&BasicPitch`) shared safely across worker threads.
3. **Async I/O vs CPU-Bound DSP (`tokio::task::spawn_blocking`):** Axum request handlers are `async fn` running on Tokio's async I/O executor, while CPU-heavy DSP/ML operations (`transcribe_audio`, `apply_preprocessing`, `evaluate_performance`) are offloaded via `tokio::task::spawn_blocking` so concurrent HTTP requests (like audio streaming or health checks) never stall.
4. **Typed Error Propagation (`Result<T, E>` + `thiserror` + `IntoResponse`):** Domain crates define explicit error enums (`AudioIoError`, `StorageError`, `TranscriptionError`). `practune-server` implements `From<...>` into `ApiError`, automatically mapping invalid formats/corrupt files to `400 Bad Request`, missing IDs to `404 Not Found`, and serialization as FastAPI-compatible `{"detail": "..."}`.
5. **Zero-Copy WASM Boundary (`static mut` Scratch Buffer):** Because WASM linear memory is directly addressable from JS as a `Float32Array`, `practune-wasm` exposes a static 4096-sample `f32` buffer pointer (`get_input_buffer_ptr`). JavaScript writes microphone samples directly into WASM memory and invokes `process_pitch_frame(len, sr)` with stack-allocated YIN scratch arrays—zero heap allocation per animation frame.

### Post-Migration Rust & WASM Optimizations
After validating behavioral parity, the Rust pipeline was further optimized without altering outputs:
- **Single-Pass Audio Decode & Zero-Copy Resampling:** `transcribe_file_direct` and `evaluate_imported_performance` decode each file once and derive DC-cleaned samples in memory via `remove_dc_bias_copy`, while `resample_mono` passes borrowed slice views (`&[&input[...]]`) to `rubato`.
- **Concurrent Key + Transcription (`rayon::join`):** Chroma key estimation and Basic Pitch / YIN transcription execute concurrently across CPU cores.
- **Parallel Multi-Core STFT:** `stft_magnitudes` parallelizes per-frame FFT windows with thread-local scratch buffers on native builds.
- **Stack YIN + WASM `+simd128`:** Fixed stack arrays eliminate per-frame heap allocations in both native and browser WASM YIN paths (`25,428` bytes compiled with `-C target-feature=+simd128`).

---

## 11. Known Limitations & Remaining Work

1. **Windows GNU Build Toolchain Note:** `tract-linalg` assembles x86_64 FMA/AVX2 `.S` kernels via `cc-rs`. On Windows systems without MSVC Build Tools or MSYS2 `gcc` in `PATH`, building from source requires either MSYS2 MinGW-w64 `gcc` OR MSVC Build Tools (`link.exe` + `ml64.exe`), or using the minimal GNU `as.exe` shim included at `rust/tools/asm_gcc_shim.rs` when GNU binutils `as.exe` is available (e.g., bundled with RustRover/MinGW). Prebuilt `rust/target/release/practune-server.exe` runs completely standalone with zero external DLL or toolchain dependencies.
2. **MP3 Padding & Minor ML Variance:** `symphonia` (Rust) and `libsndfile`/`mpg123` (Python) differ slightly (~10–25 ms) on MP3 encoder delay padding, and `tract` ONNX vs TensorFlow SavedModel differ by ~`1e-4` on raw frame probabilities; on borderline onset peaks this can occasionally merge or split a single sustained note while preserving identical chord/melody scores (0.0%–0.7% delta across all real dataset pairs).
3. **Noise Reduction Algorithm:** Python used `noisereduce` (non-stationary/stationary spectral gating); Rust implements a pure-Rust STFT stationary spectral gate in `practune-audio-io` (`spectral_gate_denoise`) delivering `-1.0 dB` peak normalization and ~10× faster execution.
4. **Python Backend Removed:** After passing all regression, E2E, and unit tests, the legacy `backend/` directory and temporary migration test scripts were removed. User storage now resides cleanly under `storage/` (overridable via `PRACTUNE_STORAGE_DIR`).

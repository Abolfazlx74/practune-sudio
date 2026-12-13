# 🎵 Practune — AI Music Analysis & Interactive Learning Studio

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.91+-CE422B?style=for-the-badge&logo=rust&logoColor=white" alt="Rust"/>
  <img src="https://img.shields.io/badge/Axum-0.8-1F2937?style=for-the-badge&logo=rust&logoColor=white" alt="Axum"/>
  <img src="https://img.shields.io/badge/WebAssembly-WASM-654FF0?style=for-the-badge&logo=webassembly&logoColor=white" alt="WebAssembly"/>
  <img src="https://img.shields.io/badge/React-19.0-61DAFB?style=for-the-badge&logo=react&logoColor=black" alt="React 19"/>
  <img src="https://img.shields.io/badge/TypeScript-5.7-3178C6?style=for-the-badge&logo=typescript&logoColor=white" alt="TypeScript"/>
  <img src="https://img.shields.io/badge/Vite-6.0-646CFF?style=for-the-badge&logo=vite&logoColor=white" alt="Vite"/>
  <img src="https://img.shields.io/badge/Web%20Audio-API-FF6B6B?style=for-the-badge&logo=w3c&logoColor=white" alt="Web Audio API"/>
  <img src="https://img.shields.io/badge/License-MIT-blue?style=for-the-badge" alt="License"/>
</p>

> **Pure-Rust Architecture:** Practune Studio's backend and real-time client pitch DSP are powered by **Rust (`Axum` + `basic-pitch-rs` / `tract` + `practune-wasm`)** with **zero Python runtime requirement**, **~51 ms model cold load**, **~21 MB active RAM**, and **25×–37× faster YIN DSP**. See [`MIGRATION_REPORT.md`](MIGRATION_REPORT.md) for the full architecture breakdown and benchmark results.

---

## 🌟 Executive Summary

**Practune** is an AI-powered music analysis, audio processing, and interactive vocal learning workstation. It transforms raw audio recordings into structured, understandable musical intelligence.

Whether you are a singer practicing pitch precision, a musician transcribing melodies, or an audio engineer inspecting musical contours, Practune bridges digital signal processing with an intuitive, dark-themed DAW user interface running 100% locally on your machine with **zero external cloud subscriptions or paid APIs**.

---

## 🏗️ System Architecture & Data Flow

```mermaid
flowchart TD
    subgraph Client ["Frontend (React 19 + TypeScript + WebAssembly)"]
        UI["Studio Interface (DAW Theme)"]
        WAVE["Interactive Waveform (1x-8x Zoom & Slice Tool)"]
        PR["Interactive Piano Roll (Synth Audition & Editing)"]
        SM["Sheet Music Notation (OpenSheetMusicDisplay)"]
        PT["Pitch Contour Timeline (F0 vs Simplified)"]
        PS["Practice Studio (Rust WASM YIN Pitch Tracker @ 60 FPS)"]
        MUTE["Track Mute / A Cappella Toggle"]
    end

    subgraph API ["Backend API (Rust — Axum 0.8 + Tokio)"]
        Router["Axum REST Application Router (/api)"]
        Val["Symphonia Decoder & Rubato Resampler"]
        DSP_Noise["STFT Spectral Gating Noise Reducer"]
        DSP_Trim["Sub-sample Audio Slicing Engine"]
        F0_YIN["Basic Pitch Neural (tract) & YIN Pitch Tracker"]
        Onset["Spectral Flux Onset Segmentation"]
        KeyBPM["Krumhansl-Schmuckler Key & Hybrid BPM"]
        NewTone["FL Studio NewTone Pitch Centering"]
        Eval["Multi-Factor Practice Evaluation Engine"]
        Exp_Midi["MIDI 1.0 Generator (midly)"]
        Exp_XML["MusicXML 3.1 Exporter (quick-xml)"]
    end

    subgraph Storage ["Local Storage (storage/)"]
        Uploads["storage/uploads/ (Originals)"]
        Processed["storage/processed/ (Cleaned & Slices)"]
        Transcriptions["storage/transcriptions/ (JSON Metadata)"]
        Exports["storage/exports/ (.mid & .musicxml)"]
    end

    UI --> Router
    WAVE --> DSP_Trim
    DSP_Trim --> Processed
    Router --> Val --> Uploads
    Router --> DSP_Noise --> Processed
    Router --> F0_YIN & Onset --> KeyBPM --> Transcriptions
    Transcriptions --> PR & SM & PT
    PS --> MUTE
    PS --> Eval
    Router --> Exp_Midi & Exp_XML --> Exports
```

---

## 🚀 Key Modules & Capabilities

### 🎚️ Module A: Audio Import & Management
- **Universal Audio Support**: Import `WAV`, `MP3`, `FLAC`, and `OGG` files, or capture audio directly in the browser via the built-in **Microphone Audio Recorder**.
- **Drag-and-Drop & Instant Inspection**: Displays real-time audio statistics including duration, sample rate, channels, file size, and waveform peaks.
- **Non-Destructive Slicing & Trimming**:
  - Two-click cut range selection (`✂ Set Cut Start` $\rightarrow$ `✂ Set Cut End`).
  - Floating visual canvas badges showing exact slice timestamps (`Start: X.XXs`, `End: X.XXs`, `Slice Duration`).
  - `✓ Apply Cut` performs sample-accurate audio slicing in Rust (`practune-audio-io`), preserving the original audio untouched.
- **Waveform Zoom Engine**:
  - Zoom range from **100% (1x) to 800% (8x)** in fine increments.
  - Interactive mouse wheel zoom (`Ctrl + Wheel` / `Cmd + Wheel`).
  - Adaptive dynamic time-grid (subdivides down to 0.25s precision).
  - Synchronized playhead auto-scrolling during playback.
- **A/B Version Switcher**: Instantly compare original recordings with preprocessed or trimmed variations.

---

### 🎛️ Module B: Audio Preprocessing & DSP
- **Stationary Background Noise Reduction**: Spectral gating attenuation algorithms tuned for HVAC hum, ground loops, and microphone hiss without eating into rich musical harmonics.
- **Adjustable Intensity**: Slider control ranging from gentle attenuation (10%) to aggressive cleaning (100%).
- **Peak & Loudness Normalization**: Sets peak amplitude to **-1.0 dBFS**, maximizing signal-to-noise ratio and stabilizing pitch tracking thresholds.
- **Pre-Transcription Pipeline**: Select whether transcription runs on raw input or pre-cleaned audio.

---

### 🎼 Module C: Automatic Music Transcription
- **Spotify Basic Pitch Neural Polyphonic Engine (`basic-pitch-rs` + `tract`)**: Bundled `nmp.onnx` neural transcription supporting chords, polyphonic instruments, harmonic ghost pruning, and fragment merging.
- **Parallel Multi-Core YIN Pitch Tracker (`practune-dsp`)**: High-accuracy monophonic fundamental frequency tracking with spectral flux onset segmentation and single-pass audio decoding.
- **Complete Note Extraction**: Each detected note encapsulates:
  - Musical Note Name & Octave (e.g., `C#4`, `A3`).
  - MIDI Pitch Value (e.g., `61`).
  - Start Time, End Time & Duration (in seconds).
  - Microtonal Pitch Deviation (in cents, e.g., `+14.2 cents`).
  - Detection Confidence Score (0.0 to 1.0).
- **Musical Key & Scale Detection**: Harmonic chroma correlation using Krumhansl-Schmuckler profiles computed concurrently with transcription (`rayon::join`).
- **Tempo / BPM Estimation**: Multi-band Mel-novelty + inter-onset interval (IOI) hybrid tempo analyzer.

---

### 🎚️ Module D: FL Studio NewTone Pitch Simplification
- **Pitch Center Quantization**: Intelligently attracts detected microtonal drift toward exact equal-tempered semitones without destroying melodic intention.
- **Pitch Variation Reduction**: Smooths vibrato, natural tremolo, and pitch jitter within sustained notes.
- **Non-Destructive Dual Data Model**: Keeps raw performance data intact while computing smoothed representation overlays in real time.

---

### 🎹 Module E: Interactive Multi-View Visualizations
- **Piano Roll Workstation**:
  - Horizontal timeline with pitch vertically mapped to a full 88-key piano keyboard.
  - Interactive note rectangles with duration resizing and note repositioning.
  - Built-in polyphonic Web Audio synthesizer for immediate note auditioning on click.
- **Continuous Pitch Timeline**:
  - Plots continuous $f_0$ contour trajectories overlaid on discrete note boundaries.
  - Real-time comparison between raw vocal pitch curves and NewTone-smoothed contours.
- **Standard Sheet Music Notation**:
  - Interactive score rendering powered by **OpenSheetMusicDisplay (OSMD)**.
  - Synchronized playhead cursor highlights the active note during playback.
  - Full support for exporting to **MusicXML 3.1** and **Standard MIDI (.mid)**.

---

### 🎤 Module F: Real-Time Vocal & Instrument Practice Studio
- **Zero-Copy Rust WASM Pitch Tracker (`+simd128`)**:
  - Real-time fundamental frequency tracking directly in the browser at **60 FPS** via `practune_dsp.wasm` (~25 KB, zero per-frame heap allocation) with seamless TypeScript fallback.
  - RMS-based Voice Activity Detection (VAD) rejects ambient room noise and transient clicks.
- **Section & Phrase Mode + Scrollable / Fullscreen Piano Roll**:
  - Interactive scrollable, resizable, and fullscreen Piano Roll with note selection, **Hear Section** / **Hear Pitch** auditioning, independent **Loop** counters, configurable pre-practice **Delay** countdown, **First-Note-Strike** auto-trigger, **Blind Memory Mode**, and **Smart Metronome**.
- **Dual-Layer Pitch Comparison & Polyphonic Evaluation**:
  - Color-coded live feedback alongside target melody blocks, plus offline **Import Performance** evaluation against reference notes (including simultaneous chords in Instrument Mode).
- **Accompaniment Control & A Cappella Mode**:
  - Dedicated **Track Mute / Unmute** toggle (`Volume2` / `VolumeX`), **50% / 75% / 100%** playback speed, and $\pm 12$ semitone transposition.
- **Comprehensive Evaluation & Local Smart History**:
  - Overall score, Pitch Accuracy, Timing Accuracy, Note Coverage, musical coach feedback, note-by-note breakdown table, and IndexedDB project/practice history.

---

## 🛠️ Technology Stack

| Layer | Technologies |
|---|---|
| **Frontend Framework** | React 19, TypeScript, Vite 6 |
| **Styling & UI** | Custom Glassmorphic DAW Dark Architecture, Tailwind CSS, Lucide Icons |
| **Audio Processing (Web)**| Web Audio API, Canvas 2D API, **Rust WebAssembly YIN (`practune_dsp.wasm`, ~25 KB, `+simd128`)** with TS fallback |
| **Sheet Music Engine** | OpenSheetMusicDisplay (OSMD), MusicXML 3.1 |
| **Backend Framework** | **Rust (`Axum 0.8` + `Tokio`)** — 100% standalone native binary, zero Python runtime needed |
| **Polyphonic ML Engine** | **`basic-pitch-rs`** (`tract-onnx` pure-Rust inference + bundled official `nmp.onnx`) |
| **DSP & Audio I/O** | `practune-dsp`, `symphonia`, `rubato`, `hound`, `realfft`, `rustfft` |
| **Music File Generation**| `midly` (Standard MIDI File Format 1.0), `quick-xml` (MusicXML 3.1) |
| **Architecture** | RESTful JSON API, Local File System Cache (`storage/`), Zero Cloud Lock-in |

---

## ⚡ Performance Highlights (vs. Legacy Python Stack)

| Metric | Legacy Python (FastAPI + TF) | Pure Rust (Axum + `tract`) | Gain |
| :--- | :---: | :---: | :---: |
| **Basic Pitch Model Cold Load** | `13,398.4 ms` | **`50.8 ms`** | **263.7× faster** |
| **Server RAM (Basic Pitch Loaded)** | `616.1 MB` | **`21.4 MB`** | **28.8× lower (-96.5%)** |
| **DSP Preprocessing (NR + Norm)** | `78.6 – 106.7 ms` | **`8.96 – 10.07 ms`** | **8.4× – 11.6× faster** |
| **DSP YIN Transcription (per track)** | `550.0 – 778.8 ms` | **`21.1 – 22.3 ms`** | **25.5× – 36.9× faster** |
| **Automated Rust Test Suite** | — | **23 / 23 PASS (`0.39s`)** | Full DSP + HTTP coverage |

---

## 💻 Installation, Build & Running (Pure Rust)

### Prerequisites
- **Rust Toolchain**: Stable Rust `1.91+` ([rustup.rs](https://rustup.rs/)) with `wasm32-unknown-unknown` target (for rebuilding WASM).
- **Node.js**: Version `18.0+` ([nodejs.org](https://nodejs.org/)) for the React/Vite frontend.

### Clone the Repository
```bash
git clone https://github.com/Abolfazlx74/practune-sudio.git
cd practune-sudio
```

### Quick Start (Windows)
Double-click or run from the repository root:
```powershell
# Launch both Rust Backend (:8000) and Vite Frontend (:5173)
.\run_all.bat

# Or launch services individually:
.\run_backend.bat
.\run_frontend.bat
```

### Building & Running from Source (Windows / macOS / Linux)

#### 1. Build Rust Backend & WASM Module
```powershell
# Windows (PowerShell)
cargo build --manifest-path rust/Cargo.toml --release --bin practune-server

rustup target add wasm32-unknown-unknown
$env:RUSTFLAGS = "-C target-feature=+simd128"
cargo build --manifest-path rust/Cargo.toml -p practune-wasm --target wasm32-unknown-unknown --release
$env:RUSTFLAGS = ""
Copy-Item rust/target/wasm32-unknown-unknown/release/practune_wasm.wasm frontend/public/practune_dsp.wasm
```
```bash
# macOS / Linux (Bash)
cargo build --manifest-path rust/Cargo.toml --release --bin practune-server

rustup target add wasm32-unknown-unknown
RUSTFLAGS="-C target-feature=+simd128" cargo build --manifest-path rust/Cargo.toml -p practune-wasm --target wasm32-unknown-unknown --release
cp rust/target/wasm32-unknown-unknown/release/practune_wasm.wasm frontend/public/practune_dsp.wasm
```

#### 2. Start Backend & Frontend
```bash
# Terminal 1 — Rust Backend API (http://127.0.0.1:8000)
./rust/target/release/practune-server   # or .\rust\target\release\practune-server.exe on Windows

# Terminal 2 — Frontend Studio (http://localhost:5173)
cd frontend
npm install
npm run dev
```

### Running Rust Test Suite
```powershell
# Run all 23 Rust unit, DSP matching, edge-case & Axum HTTP API tests
cargo test --manifest-path rust/Cargo.toml --release
```

> **Optional Environment Variables (`practune-server`):**
> - `PRACTUNE_HOST` (default `127.0.0.1`), `PRACTUNE_PORT` (default `8000`)
> - `PRACTUNE_STORAGE_DIR` (default auto-resolves `storage/`)

---

## 📡 RESTful API Reference

| Method | Endpoint | Description |
|---|---|---|
| `GET` | `/` | API welcome, health status & endpoint discovery |
| `GET` | `/api/health` | Service health status check |
| `POST` | `/api/audio/upload` | Multipart file upload for WAV, MP3, FLAC, OGG |
| `GET` | `/api/audio/list` | List all uploaded and processed audio tracks |
| `GET` | `/api/audio/{audio_id}` | Fetch audio metadata & waveform peaks |
| `GET` | `/api/audio/{audio_id}/file` | Stream raw audio binary for playback (with byte-range support) |
| `POST` | `/api/audio/{audio_id}/trim` | Slice audio within start & end bounds |
| `POST` | `/api/audio/{audio_id}/preprocess` | Apply DSP noise reduction and peak normalization |
| `POST` | `/api/audio/{audio_id}/transcribe` | Execute Basic Pitch or YIN transcription & key/BPM analysis |
| `GET` | `/api/audio/{audio_id}/transcription` | Retrieve cached transcription (or compute if absent) |
| `POST` | `/api/audio/{audio_id}/correct` | Apply NewTone pitch centering & variation smoothing |
| `POST` | `/api/practice/evaluate` | Evaluate live microphone pitch frames against reference notes |
| `POST` | `/api/practice/evaluate-recording` | Decode and evaluate an uploaded recording against reference notes |
| `GET` / `POST` | `/api/audio/{audio_id}/export/midi` | Download standard Format 1 MIDI file (`.mid`) |
| `GET` / `POST` | `/api/audio/{audio_id}/export/musicxml`| Download standard MusicXML 3.1 score (`.musicxml`) |

---

## ⌨️ Shortcuts & Interaction Guide

| Action | Control |
|---|---|
| **Waveform Zoom In / Out** | Click `+` / `-` buttons, or hold `Ctrl` + Mouse Wheel |
| **Waveform Reset Zoom** | Click `1x` button |
| **Slice / Cut Audio** | Click `✂ Slice Audio` $\rightarrow$ Click Waveform for Start $\rightarrow$ Click for End $\rightarrow$ `✓ Apply Cut` |
| **Audition Note** | Click any note block on the Piano Roll |
| **A Cappella Mode** | Click the `Volume2` / `VolumeX` icon during Practice Studio |
| **Close Modal** | Press `Escape` or click outside the modal overlay |
| **Transpose Key** | Click `+` / `-` semitone buttons in Practice Studio |
| **Playback Speed** | Select `50%`, `75%`, or `100%` buttons |

---

## 📂 Project Directory Structure

```text
practune/
├── rust/
│   ├── Cargo.toml                   # Pure-Rust workspace configuration
│   └── crates/
│       ├── practune-types/          # Canonical JSON schemas & constants
│       ├── practune-dsp/            # YIN, STFT onsets, key, BPM, NewTone, evaluation, WAV
│       ├── practune-audio-io/       # symphonia decode, rubato resample, spectral gate NR, hound
│       ├── practune-transcription/  # basic-pitch-rs (tract) & YIN transcription orchestrator
│       ├── practune-export/         # Standard MIDI (.mid) & MusicXML 3.1 (.musicxml)
│       ├── practune-storage/        # Disk asset persistence & atomic cache
│       ├── practune-server/         # Axum HTTP server + integration tests
│       └── practune-wasm/           # Zero-copy WASM YIN pitch tracker (+simd128)
├── storage/                         # Local storage (uploads, processed, transcriptions, exports)
├── frontend/
│   ├── public/
│   │   └── practune_dsp.wasm        # Compiled Rust WebAssembly DSP module
│   ├── src/
│   │   ├── App.tsx                  # Main studio interface
│   │   ├── index.css                # Tailwind v4 + Master DAW dark stylesheet
│   │   ├── components/              # React studio views & modals
│   │   ├── services/
│   │   │   ├── api.ts               # Backend API client
│   │   │   ├── synth.ts             # Web Audio polyphonic synthesizer
│   │   │   ├── wasmPitch.ts         # Zero-copy WASM loader
│   │   │   └── micPitchTracker.ts   # 60 FPS client-side WASM/TS YIN detector
│   │   └── types/index.ts           # TypeScript type definitions
│   ├── vite.config.ts               # Vite + Tailwind v4 Node plugin + API proxy
│   └── package.json
├── run_all.bat                      # One-click launch (Rust server + Vite frontend)
├── run_backend.bat                  # Launch Rust Axum server
├── run_frontend.bat                 # Launch Vite frontend
├── MIGRATION_REPORT.md              # Architecture, benchmarks & migration report
├── LICENSE                          # MIT License
├── .gitignore                       # Git ignore configuration
└── README.md                        # Documentation
```

---

## 📄 License

This project is licensed under the [MIT License](LICENSE). Built for musicians, audio engineers, vocalists, and developers passionate about intelligent music technology.

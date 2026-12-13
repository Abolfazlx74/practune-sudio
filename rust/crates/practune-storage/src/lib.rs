//! Disk storage layer preserving 100% layout compatibility with `backend/storage/`.
//!
//! Layout:
//! - `uploads/<uuid>.<ext>` + `uploads/metadata/<uuid>.json`
//! - `processed/{trim_|proc_}<hex10>.wav` + `processed/{trim_|proc_}<hex10>.json`
//! - `transcriptions/<audio_id>.json`
//! - `exports/<audio_id>.mid` & `exports/<audio_id>.musicxml`

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use practune_audio_io::{decode_audio_file, load_audio, preprocess_samples, trim_samples, write_wav_pcm16};
use practune_dsp::round_dec;
use practune_dsp::spectral::generate_waveform_peaks;
use practune_types::{
    AudioInfo, DEFAULT_SAMPLE_RATE, PIPELINE_VERSION, PreprocessRequest, SUPPORTED_EXTENSIONS,
    TranscriptionResult,
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Unsupported audio format '{0}'. Supported: .wav, .mp3, .flac, .ogg")]
    UnsupportedFormat(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Audio I/O error: {0}")]
    AudioIo(#[from] practune_audio_io::AudioIoError),
    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct StorageManager {
    pub storage_dir: PathBuf,
    pub uploads_dir: PathBuf,
    pub metadata_dir: PathBuf,
    pub processed_dir: PathBuf,
    pub transcriptions_dir: PathBuf,
    pub exports_dir: PathBuf,
}

impl StorageManager {
    pub fn new(storage_dir: impl AsRef<Path>) -> Result<Self, StorageError> {
        let storage_dir = storage_dir.as_ref().to_path_buf();
        let uploads_dir = storage_dir.join("uploads");
        let metadata_dir = uploads_dir.join("metadata");
        let processed_dir = storage_dir.join("processed");
        let transcriptions_dir = storage_dir.join("transcriptions");
        let exports_dir = storage_dir.join("exports");

        for dir in [
            &storage_dir,
            &uploads_dir,
            &metadata_dir,
            &processed_dir,
            &transcriptions_dir,
            &exports_dir,
        ] {
            fs::create_dir_all(dir)?;
        }

        Ok(Self {
            storage_dir,
            uploads_dir,
            metadata_dir,
            processed_dir,
            transcriptions_dir,
            exports_dir,
        })
    }

    /// Atomically writes bytes via sibling temporary file + rename.
    fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), StorageError> {
        let tmp_name = format!(
            ".{}.{}.tmp",
            target.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
            Uuid::new_v4().simple()
        );
        let tmp_path = target.with_file_name(tmp_name);
        fs::write(&tmp_path, bytes)?;
        // On Windows `rename` fails if destination exists, so remove target first if needed.
        if target.exists() {
            let _ = fs::remove_file(target);
        }
        fs::rename(&tmp_path, target)?;
        Ok(())
    }

    /// Saves an uploaded audio file, extracts metadata & 200-point waveform overview.
    pub fn save_uploaded_file(
        &self,
        contents: &[u8],
        original_filename: &str,
    ) -> Result<AudioInfo, StorageError> {
        if contents.is_empty() {
            return Err(StorageError::InvalidInput("Uploaded audio file is empty".into()));
        }

        let ext = Path::new(original_filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.to_lowercase()))
            .unwrap_or_default();

        if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
            return Err(StorageError::UnsupportedFormat(ext));
        }

        let audio_id = Uuid::new_v4().to_string();
        let stored_filename = format!("{audio_id}{ext}");
        let target_path = self.uploads_dir.join(&stored_filename);
        Self::write_atomic(&target_path, contents)?;

        let decoded = decode_audio_file(&target_path, None, true)?;
        let peaks = generate_waveform_peaks(&decoded.samples, 200);

        let info = AudioInfo {
            id: audio_id.clone(),
            filename: stored_filename,
            original_filename: original_filename.to_string(),
            format: ext.trim_start_matches('.').to_string(),
            duration: round_dec(decoded.duration_sec, 2),
            sample_rate: decoded.original_sample_rate,
            channels: decoded.original_channels,
            file_size: contents.len() as u64,
            waveform_overview: peaks,
            is_processed: false,
            original_id: None,
        };

        let meta_path = self.metadata_dir.join(format!("{audio_id}.json"));
        let json_bytes = serde_json::to_vec_pretty(&info)?;
        Self::write_atomic(&meta_path, &json_bytes)?;

        Ok(info)
    }

    pub fn get_audio_info(&self, audio_id: &str) -> Result<Option<AudioInfo>, StorageError> {
        let meta_path = self.metadata_dir.join(format!("{audio_id}.json"));
        if meta_path.exists() {
            let raw = fs::read_to_string(meta_path)?;
            let info: AudioInfo = serde_json::from_str(&raw)?;
            return Ok(Some(info));
        }
        let proc_meta = self.processed_dir.join(format!("{audio_id}.json"));
        if proc_meta.exists() {
            let raw = fs::read_to_string(proc_meta)?;
            let info: AudioInfo = serde_json::from_str(&raw)?;
            return Ok(Some(info));
        }
        Ok(None)
    }

    pub fn get_audio_filepath(&self, audio_id: &str) -> Option<PathBuf> {
        for dir in [&self.uploads_dir, &self.processed_dir] {
            for ext in SUPPORTED_EXTENSIONS {
                let candidate = dir.join(format!("{audio_id}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    pub fn list_all_audios(&self) -> Result<Vec<AudioInfo>, StorageError> {
        let mut entries: Vec<(SystemTime, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&self.metadata_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                entries.push((mtime, path));
            }
        }
        entries.sort_by(|a, b| b.0.cmp(&a.0));

        let mut audios = Vec::with_capacity(entries.len());
        for (_, path) in entries {
            if let Ok(raw) = fs::read_to_string(path) {
                if let Ok(info) = serde_json::from_str::<AudioInfo>(&raw) {
                    audios.push(info);
                }
            }
        }
        Ok(audios)
    }

    pub fn trim_audio(
        &self,
        audio_id: &str,
        start_time: f64,
        end_time: f64,
    ) -> Result<AudioInfo, StorageError> {
        let src_path = self
            .get_audio_filepath(audio_id)
            .ok_or_else(|| StorageError::NotFound(format!("Audio {audio_id} not found")))?;
        let orig_info = self.get_audio_info(audio_id)?;
        let decoded = load_audio(&src_path, DEFAULT_SAMPLE_RATE)?;
        let y_trimmed = trim_samples(&decoded.samples, decoded.sample_rate, start_time, end_time)?;

        let hex10 = &Uuid::new_v4().simple().to_string()[..10];
        let trimmed_id = format!("trim_{hex10}");
        let out_filename = format!("{trimmed_id}.wav");
        let out_path = self.processed_dir.join(&out_filename);
        write_wav_pcm16(&out_path, &y_trimmed, decoded.sample_rate)?;

        let duration = y_trimmed.len() as f64 / decoded.sample_rate as f64;
        let peaks = generate_waveform_peaks(&y_trimmed, 200);
        let file_size = fs::metadata(&out_path)?.len();
        let orig_name = orig_info
            .as_ref()
            .map(|i| i.original_filename.as_str())
            .unwrap_or("audio.wav");

        let info = AudioInfo {
            id: trimmed_id.clone(),
            filename: out_filename,
            original_filename: format!("cut_{orig_name}"),
            format: "wav".to_string(),
            duration: round_dec(duration, 2),
            sample_rate: decoded.sample_rate,
            channels: 1,
            file_size,
            waveform_overview: peaks,
            is_processed: true,
            original_id: Some(audio_id.to_string()),
        };

        let meta_path = self.processed_dir.join(format!("{trimmed_id}.json"));
        Self::write_atomic(&meta_path, &serde_json::to_vec_pretty(&info)?)?;
        Ok(info)
    }

    pub fn apply_preprocessing(
        &self,
        audio_id: &str,
        opts: &PreprocessRequest,
    ) -> Result<AudioInfo, StorageError> {
        let src_path = self
            .get_audio_filepath(audio_id)
            .ok_or_else(|| StorageError::NotFound(format!("Audio {audio_id} not found")))?;
        let orig_info = self.get_audio_info(audio_id)?;
        let decoded = load_audio(&src_path, DEFAULT_SAMPLE_RATE)?;
        let y = preprocess_samples(&decoded.samples, decoded.sample_rate, opts);

        let hex10 = &Uuid::new_v4().simple().to_string()[..10];
        let processed_id = format!("proc_{hex10}");
        let out_filename = format!("{processed_id}.wav");
        let out_path = self.processed_dir.join(&out_filename);
        write_wav_pcm16(&out_path, &y, decoded.sample_rate)?;

        let duration = y.len() as f64 / decoded.sample_rate as f64;
        let peaks = generate_waveform_peaks(&y, 200);
        let file_size = fs::metadata(&out_path)?.len();
        let orig_name = orig_info
            .as_ref()
            .map(|i| i.original_filename.as_str())
            .unwrap_or("audio.wav");

        let info = AudioInfo {
            id: processed_id.clone(),
            filename: out_filename,
            original_filename: format!("processed_{orig_name}"),
            format: "wav".to_string(),
            duration: round_dec(duration, 2),
            sample_rate: decoded.sample_rate,
            channels: 1,
            file_size,
            waveform_overview: peaks,
            is_processed: true,
            original_id: Some(audio_id.to_string()),
        };

        let meta_path = self.processed_dir.join(format!("{processed_id}.json"));
        Self::write_atomic(&meta_path, &serde_json::to_vec_pretty(&info)?)?;
        Ok(info)
    }

    pub fn save_transcription(&self, result: &TranscriptionResult) -> Result<(), StorageError> {
        let out_file = self.transcriptions_dir.join(format!("{}.json", result.audio_id));
        Self::write_atomic(&out_file, &serde_json::to_vec_pretty(result)?)
    }

    pub fn load_cached_transcription(
        &self,
        audio_id: &str,
    ) -> Result<Option<TranscriptionResult>, StorageError> {
        let out_file = self.transcriptions_dir.join(format!("{audio_id}.json"));
        if !out_file.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(out_file)?;
        match serde_json::from_str::<TranscriptionResult>(&raw) {
            Ok(tr) if tr.pipeline_version.as_deref() == Some(PIPELINE_VERSION) => Ok(Some(tr)),
            _ => Ok(None),
        }
    }
}

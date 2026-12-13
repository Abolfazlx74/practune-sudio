//! Shared data transfer types for Practune Studio.
//!
//! All structs preserve exact JSON field names and default semantics matching
//! `backend/app/models/schemas.py` and `frontend/src/types/index.ts` so the
//! React frontend remains 100% compatible with the Rust backend.

use serde::{Deserialize, Serialize};

pub const SUPPORTED_EXTENSIONS: &[&str] = &[".wav", ".mp3", ".flac", ".ogg"];
pub const DEFAULT_SAMPLE_RATE: u32 = 22_050;
pub const PIPELINE_VERSION: &str = "2.7.0";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioInfo {
    pub id: String,
    pub filename: String,
    pub original_filename: String,
    pub format: String,
    pub duration: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub file_size: u64,
    #[serde(default)]
    pub waveform_overview: Vec<f64>,
    #[serde(default)]
    pub is_processed: bool,
    #[serde(default)]
    pub original_id: Option<String>,
}

fn default_noise_intensity() -> f64 {
    0.5
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreprocessRequest {
    #[serde(default)]
    pub noise_reduction_enabled: bool,
    #[serde(default = "default_noise_intensity")]
    pub noise_reduction_intensity: f64,
    #[serde(default = "default_true")]
    pub normalize_enabled: bool,
    #[serde(default)]
    pub time_range_start: Option<f64>,
    #[serde(default)]
    pub time_range_end: Option<f64>,
}

impl Default for PreprocessRequest {
    fn default() -> Self {
        Self {
            noise_reduction_enabled: false,
            noise_reduction_intensity: 0.5,
            normalize_enabled: true,
            time_range_start: None,
            time_range_end: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrimRequest {
    pub start_time: f64,
    pub end_time: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteItem {
    pub id: String,
    pub midi: i32,
    pub note_name: String,
    pub octave: i32,
    pub start: f64,
    pub end: f64,
    pub duration: f64,
    pub confidence: f64,
    pub frequency: f64,
    #[serde(default)]
    pub cents_deviation: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PitchFrame {
    pub time: f64,
    pub frequency: f64,
    pub midi: f64,
    pub confidence: f64,
}

fn default_transition_type() -> String {
    "slide".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransitionRegion {
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub from_note: Option<String>,
    #[serde(default)]
    pub to_note: Option<String>,
    #[serde(default)]
    pub from_midi: Option<f64>,
    #[serde(default)]
    pub to_midi: Option<f64>,
    #[serde(default = "default_transition_type")]
    pub transition_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VibratoInfo {
    pub note_id: String,
    #[serde(default)]
    pub rate_hz: f64,
    #[serde(default)]
    pub extent_cents: f64,
    #[serde(default)]
    pub has_vibrato: bool,
}

fn default_engine_name() -> String {
    "DSP YIN & Onset Tracker".to_string()
}

fn default_pipeline_version() -> Option<String> {
    Some(PIPELINE_VERSION.to_string())
}

fn default_some_true() -> Option<bool> {
    Some(true)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TranscriptionResult {
    pub audio_id: String,
    pub notes: Vec<NoteItem>,
    #[serde(default)]
    pub pitch_contour: Vec<PitchFrame>,
    #[serde(default)]
    pub transitions: Vec<TransitionRegion>,
    #[serde(default)]
    pub vibratos: Vec<VibratoInfo>,
    pub bpm: f64,
    pub key_estimate: String,
    pub scale_estimate: String,
    pub duration: f64,
    pub confidence_overall: f64,
    #[serde(default = "default_engine_name")]
    pub transcription_engine: String,
    #[serde(default = "default_pipeline_version")]
    pub pipeline_version: Option<String>,
    #[serde(default = "default_some_true")]
    pub is_monophonic: Option<bool>,
    #[serde(default)]
    pub audio_suitability_warning: Option<String>,
}

fn default_half() -> f64 {
    0.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorrectionRequest {
    #[serde(default = "default_half")]
    pub pitch_center_strength: f64,
    #[serde(default = "default_half")]
    pub pitch_variation_reduction: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteScore {
    pub note_id: String,
    pub target_note: String,
    pub target_midi: i32,
    pub start: f64,
    pub end: f64,
    pub user_avg_cents_error: f64,
    #[serde(default)]
    pub user_detected_midi: Option<f64>,
    pub is_hit: bool,
    pub score: f64,
}

fn default_tolerance() -> f64 {
    50.0
}

fn default_eval_mode() -> String {
    "live".to_string()
}

fn default_studio_type() -> String {
    "vocal".to_string()
}

fn default_practice_mode() -> String {
    "full".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationRequest {
    pub reference_notes: Vec<NoteItem>,
    pub performance_pitches: Vec<PitchFrame>,
    #[serde(default = "default_tolerance")]
    pub tolerance_cents: f64,
    #[serde(default)]
    pub transitions: Option<Vec<TransitionRegion>>,
    #[serde(default = "default_eval_mode")]
    pub evaluation_mode: String,
    #[serde(default = "default_studio_type")]
    pub studio_type: String,
    #[serde(default = "default_practice_mode")]
    pub practice_mode: String,
}

fn default_hundred() -> f64 {
    100.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvaluationResponse {
    pub pitch_accuracy: f64,
    pub timing_accuracy: f64,
    pub sequence_accuracy: f64,
    #[serde(default = "default_hundred")]
    pub note_coverage: f64,
    pub overall_score: f64,
    pub feedback: Vec<String>,
    #[serde(default)]
    pub note_scores: Vec<NoteScore>,
    #[serde(default)]
    pub performance_contour: Option<Vec<PitchFrame>>,
    #[serde(default)]
    pub detected_reference_notes_count: usize,
    #[serde(default)]
    pub detected_live_notes_count: usize,
    #[serde(default)]
    pub missed_notes_count: usize,
    #[serde(default)]
    pub extra_notes_count: usize,
    #[serde(default)]
    pub alignment_offset_ms: f64,
    #[serde(default)]
    pub avg_cents_error: f64,
    #[serde(default = "default_eval_mode")]
    pub evaluation_mode: String,
    #[serde(default = "default_studio_type")]
    pub studio_type: String,
}

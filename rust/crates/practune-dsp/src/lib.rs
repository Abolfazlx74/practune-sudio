//! Pure-Rust DSP, pitch detection, transcription, pitch correction, and evaluation core.
//!
//! Designed with zero OS or filesystem dependencies so the exact same algorithms
//! compile for both the native Axum server and `wasm32-unknown-unknown`.

pub mod correction;
pub mod evaluation;
pub mod spectral;
pub mod tempo;
pub mod transcription_yin;
pub mod wav_codec;
pub mod yin;

pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Converts frequency in Hz to continuous MIDI note number (A4/A5 = 440 Hz -> 69.0).
#[inline]
pub fn hz_to_midi(freq: f64) -> f64 {
    if freq <= 0.0 || freq.is_nan() {
        return 0.0;
    }
    69.0 + 12.0 * (freq / 440.0).log2()
}

/// Converts MIDI note number to frequency in Hz.
#[inline]
pub fn midi_to_hz(midi: f64) -> f64 {
    440.0 * 2.0_f64.powf((midi - 69.0) / 12.0)
}

/// Converts MIDI note number to (note_name, octave, cents_deviation).
/// Preserves Practune's FL Studio / Yamaha convention: MIDI 60 = C5, MIDI 69 = A5.
pub fn midi_to_note_info(midi_num: f64) -> (String, i32, f64) {
    let rounded_midi = midi_num.round() as i32;
    let octave = rounded_midi.div_euclid(12);
    let note_idx = rounded_midi.rem_euclid(12) as usize;
    let note_name = format!("{}{}", NOTE_NAMES[note_idx], octave);
    let cents_dev = (midi_num - rounded_midi as f64) * 100.0;
    (note_name, octave, round_dec(cents_dev, 1))
}

/// Rounds `val` to `decimals` decimal places matching Python's `round(val, dec)` behavior.
#[inline]
pub fn round_dec(val: f64, decimals: u32) -> f64 {
    let factor = 10.0_f64.powi(decimals as i32);
    (val * factor).round() / factor
}

/// Computes the median of a slice without mutating the input.
pub fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| !v.is_nan()).collect();
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    }
}

/// Computes linear-interpolated percentile (0.0..=100.0) matching `numpy.percentile`.
pub fn percentile(values: &[f64], pct: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| !v.is_nan()).collect();
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    if n == 1 {
        return sorted[0];
    }
    let pos = (pct.clamp(0.0, 100.0) / 100.0) * (n - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

/// Computes RMS amplitude of a float slice.
#[inline]
pub fn rms_f32(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt()
}

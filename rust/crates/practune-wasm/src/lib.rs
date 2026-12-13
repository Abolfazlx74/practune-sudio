//! Zero-copy WebAssembly DSP module for real-time 60 FPS browser pitch detection.
//!
//! Uses a pre-allocated static input buffer in WASM linear memory so JavaScript can call
//! `analyser.getFloatTimeDomainData(wasmInputView)` directly with ZERO per-frame allocation
//! and ZERO serialization overhead.

use practune_dsp::yin::yin_detect_realtime;

const MAX_BUFFER_LEN: usize = 4096;

// Single-threaded WASM linear memory buffers (wasm32 without threads)
static mut INPUT_BUFFER: [f32; MAX_BUFFER_LEN] = [0.0; MAX_BUFFER_LEN];
static mut LAST_FREQ: f32 = 0.0;
static mut LAST_CONFIDENCE: f32 = 0.0;
static mut LAST_RMS: f32 = 0.0;

/// Returns a pointer to the pre-allocated `f32` audio input buffer inside WASM linear memory.
#[unsafe(no_mangle)]
pub extern "C" fn get_input_buffer_ptr() -> *mut f32 {
    (&raw mut INPUT_BUFFER) as *mut f32
}

/// Returns the maximum capacity (in `f32` samples) of the input buffer.
#[unsafe(no_mangle)]
pub extern "C" fn get_input_buffer_capacity() -> usize {
    MAX_BUFFER_LEN
}

/// Runs RMS + real-time YIN pitch detection in-place on the first `len` samples written into
/// `INPUT_BUFFER`. Results are read via `get_last_frequency`, `get_last_confidence`, `get_last_rms`.
/// Returns `1` if voiced, `0` otherwise.
#[unsafe(no_mangle)]
pub extern "C" fn process_pitch_frame(len: usize, sample_rate: f32) -> i32 {
    let safe_len = len.min(MAX_BUFFER_LEN);
    if safe_len < 64 || sample_rate <= 0.0 {
        unsafe {
            LAST_FREQ = 0.0;
            LAST_CONFIDENCE = 0.0;
            LAST_RMS = 0.0;
        }
        return 0;
    }

    // SAFETY: WASM32 without atomics executes single-threaded; JS writes before calling this.
    let slice: &[f32] = unsafe { core::slice::from_raw_parts((&raw const INPUT_BUFFER) as *const f32, safe_len) };

    let mut sum_sq = 0.0_f32;
    for &s in slice {
        sum_sq += s * s;
    }
    let rms = (sum_sq / safe_len as f32).sqrt();
    let (freq, confidence) = yin_detect_realtime(slice, sample_rate);

    let is_voiced = ((rms > 0.004 && confidence > 0.55) || (rms > 0.007 && confidence > 0.44))
        && (55.0..=2200.0).contains(&freq);

    unsafe {
        LAST_RMS = rms;
        LAST_FREQ = freq;
        LAST_CONFIDENCE = confidence;
    }

    if is_voiced { 1 } else { 0 }
}

#[unsafe(no_mangle)]
pub extern "C" fn get_last_frequency() -> f32 {
    unsafe { LAST_FREQ }
}

#[unsafe(no_mangle)]
pub extern "C" fn get_last_confidence() -> f32 {
    unsafe { LAST_CONFIDENCE }
}

#[unsafe(no_mangle)]
pub extern "C" fn get_last_rms() -> f32 {
    unsafe { LAST_RMS }
}

//! Audio decoding, resampling, encoding, trimming, and DSP preprocessing.
//!
//! Uses `symphonia` for pure-Rust WAV/MP3/FLAC/OGG decoding, `rubato` for high-quality
//! FFT/sinc resampling to 22,050 Hz, and `hound` for PCM_16 WAV output.

use std::fs::File;
use std::path::Path;

use practune_dsp::spectral::{normalize_peak, spectral_gate_noise_reduction};
use practune_types::{DEFAULT_SAMPLE_RATE, PreprocessRequest};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioIoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Audio decode error: {0}")]
    Decode(String),
    #[error("Resample error: {0}")]
    Resample(String),
    #[error("WAV encode error: {0}")]
    WavEncode(#[from] hound::Error),
    #[error("Invalid audio parameters: {0}")]
    InvalidInput(String),
}

/// Decoded audio buffer together with original file metadata.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub original_sample_rate: u32,
    pub original_channels: u16,
    pub duration_sec: f64,
}

/// Decodes any supported audio file (`.wav`, `.mp3`, `.flac`, `.ogg`) to mono `f32` samples
/// at `target_sr` using `symphonia` and `rubato`.
pub fn decode_audio_file(
    path: &Path,
    target_sr: Option<u32>,
    remove_dc_bias: bool,
) -> Result<DecodedAudio, AudioIoError> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| AudioIoError::Decode(e.to_string()))?;

    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| AudioIoError::Decode("No supported audio track found".to_string()))?;

    let track_id = track.id;
    let orig_sr = track
        .codec_params
        .sample_rate
        .unwrap_or(DEFAULT_SAMPLE_RATE);
    let orig_channels = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(1);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| AudioIoError::Decode(e.to_string()))?;

    let mut mono_samples: Vec<f32> = Vec::new();
    let mut detected_sr = orig_sr;
    let mut detected_ch = orig_channels;

    loop {
        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => return Err(AudioIoError::Decode(e.to_string())),
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                detected_sr = spec.rate;
                let ch = spec.channels.count();
                detected_ch = ch as u16;

                let num_frames = decoded.frames();
                if num_frames == 0 {
                    continue;
                }

                let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                buf.copy_interleaved_ref(decoded);
                let interleaved = buf.samples();

                if ch <= 1 {
                    mono_samples.extend_from_slice(interleaved);
                } else {
                    mono_samples.reserve(num_frames);
                    let inv_ch = 1.0_f32 / ch as f32;
                    for frame in interleaved.chunks_exact(ch) {
                        let sum: f32 = frame.iter().sum();
                        mono_samples.push(sum * inv_ch);
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => {
                // Skip corrupted packet frame gracefully
                continue;
            }
            Err(e) => return Err(AudioIoError::Decode(e.to_string())),
        }
    }

    if remove_dc_bias {
        remove_dc_bias_in_place(&mut mono_samples);
    }

    let final_sr = target_sr.unwrap_or(detected_sr);
    let final_samples = if final_sr != detected_sr && !mono_samples.is_empty() {
        resample_mono(&mono_samples, detected_sr, final_sr)?
    } else {
        mono_samples
    };

    let duration_sec = final_samples.len() as f64 / final_sr.max(1) as f64;

    Ok(DecodedAudio {
        samples: final_samples,
        sample_rate: final_sr,
        original_sample_rate: detected_sr,
        original_channels: detected_ch.max(1),
        duration_sec,
    })
}

/// Removes DC offset in-place when its magnitude exceeds `1e-5`.
pub fn remove_dc_bias_in_place(samples: &mut [f32]) {
    if samples.is_empty() {
        return;
    }
    let dc_offset: f64 =
        samples.iter().map(|&s| s as f64).sum::<f64>() / samples.len() as f64;
    if dc_offset.abs() > 1e-5 {
        let dc = dc_offset as f32;
        for s in samples {
            *s -= dc;
        }
    }
}

/// Returns a DC-bias-removed copy of `samples` without re-decoding the source file.
pub fn remove_dc_bias_copy(samples: &[f32]) -> Vec<f32> {
    let mut out = samples.to_vec();
    remove_dc_bias_in_place(&mut out);
    out
}

/// Convenience loader (mono, DC bias removed, resampled to `target_sr`).
pub fn load_audio(path: &Path, target_sr: u32) -> Result<DecodedAudio, AudioIoError> {
    decode_audio_file(path, Some(target_sr), true)
}

/// High-quality sinc resampling for mono `f32` audio using `rubato`.
pub fn resample_mono(input: &[f32], from_sr: u32, to_sr: u32) -> Result<Vec<f32>, AudioIoError> {
    if from_sr == to_sr || input.is_empty() {
        return Ok(input.to_vec());
    }

    let ratio = to_sr as f64 / from_sr as f64;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };

    let chunk_size = 1024usize.min(input.len().max(16));
    let mut resampler = SincFixedIn::<f32>::new(ratio, 2.0, params, chunk_size, 1)
        .map_err(|e| AudioIoError::Resample(e.to_string()))?;

    let expected_len = ((input.len() as f64) * ratio).round() as usize;
    let mut output: Vec<f32> = Vec::with_capacity(expected_len + chunk_size);
    let delay = resampler.output_delay();

    let mut pos = 0usize;
    while pos + chunk_size <= input.len() {
        let wave_out = resampler
            .process(&[&input[pos..pos + chunk_size]], None)
            .map_err(|e| AudioIoError::Resample(e.to_string()))?;
        output.extend_from_slice(&wave_out[0]);
        pos += chunk_size;
    }

    // Flush remaining samples + filter delay
    let remaining = &input[pos..];
    if !remaining.is_empty() {
        let mut padded = vec![0.0_f32; chunk_size];
        padded[..remaining.len()].copy_from_slice(remaining);
        let wave_out = resampler
            .process(&[padded], None)
            .map_err(|e| AudioIoError::Resample(e.to_string()))?;
        output.extend_from_slice(&wave_out[0]);
    }
    let zeros = vec![vec![0.0_f32; chunk_size]];
    if let Ok(tail) = resampler.process(&zeros, None) {
        output.extend_from_slice(&tail[0]);
    }

    // Compensate filter group delay and trim to exact expected sample count
    let start = delay.min(output.len());
    let end = (start + expected_len).min(output.len());
    Ok(output[start..end].to_vec())
}

/// Writes mono `f32` audio samples to a 16-bit PCM WAV file using `hound`.
pub fn write_wav_pcm16(path: &Path, samples: &[f32], sr: u32) -> Result<(), AudioIoError> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: sr,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for &sample in samples {
        let s = sample.clamp(-1.0, 1.0);
        let pcm = if s < 0.0 {
            (s * 32768.0) as i16
        } else {
            (s * 32767.0) as i16
        };
        writer.write_sample(pcm)?;
    }
    writer.finalize()?;
    Ok(())
}

/// Trims mono audio samples between `start_time` and `end_time` (seconds).
pub fn trim_samples(
    samples: &[f32],
    sr: u32,
    start_time: f64,
    end_time: f64,
) -> Result<Vec<f32>, AudioIoError> {
    let orig_duration = samples.len() as f64 / sr.max(1) as f64;
    let start_sec = start_time.clamp(0.0, orig_duration);
    let end_sec = end_time.clamp((start_sec + 0.1).min(orig_duration), orig_duration);

    let start_samp = ((start_sec * sr as f64) as usize).min(samples.len());
    let end_samp = ((end_sec * sr as f64) as usize).clamp(start_samp, samples.len());

    let sliced = &samples[start_samp..end_samp];
    if sliced.is_empty() {
        return Err(AudioIoError::InvalidInput(
            "Invalid trim range: resulting slice is empty".to_string(),
        ));
    }
    Ok(sliced.to_vec())
}

/// Applies optional time slicing, stationary spectral gating noise reduction, and `-1.0 dB` peak normalization.
pub fn preprocess_samples(samples: &[f32], sr: u32, opts: &PreprocessRequest) -> Vec<f32> {
    let mut y = if opts.time_range_start.is_some() || opts.time_range_end.is_some() {
        let start_s = opts.time_range_start.unwrap_or(0.0);
        let end_s = opts
            .time_range_end
            .unwrap_or(samples.len() as f64 / sr.max(1) as f64);
        let start_samp = ((start_s * sr as f64) as usize).min(samples.len());
        let end_samp = ((end_s * sr as f64) as usize).clamp(start_samp, samples.len());
        samples[start_samp..end_samp].to_vec()
    } else {
        samples.to_vec()
    };

    if opts.noise_reduction_enabled {
        y = spectral_gate_noise_reduction(&y, opts.noise_reduction_intensity);
    }

    if opts.normalize_enabled {
        normalize_peak(&mut y);
    }

    y
}

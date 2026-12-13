//! YIN fundamental frequency (F0) estimator.
//!
//! Provides exact numerical parity with `backend/app/services/dsp_utils.py::compute_yin_pitch`
//! as well as the real-time browser variant (`frontend/src/services/micPitchTracker.ts`).

/// Computes fundamental frequency (Hz) and confidence [0.0, 1.0] for a single audio frame
/// using YIN with CMNDF, absolute thresholding, half-tau octave validation, and parabolic
/// sub-sample interpolation.
pub fn compute_yin_pitch(
    frame: &[f32],
    sr: u32,
    fmin: f64,
    fmax: f64,
    threshold: f64,
) -> (f64, f64) {
    let w_len = frame.len();
    let min_tau = 2usize.max((sr as f64 / fmax) as usize);
    let max_tau = (w_len / 2).min((sr as f64 / fmin) as usize);

    if max_tau <= min_tau {
        return (0.0, 0.0);
    }

    // Stack fast-path (zero heap allocation for standard 2048-sample frames)
    if max_tau <= 1024 {
        let mut d = [0.0_f64; 1024];
        let mut cmndf = [0.0_f64; 1024];
        return compute_yin_pitch_core(
            frame,
            sr,
            fmin,
            fmax,
            threshold,
            min_tau,
            max_tau,
            &mut d[..max_tau],
            &mut cmndf[..max_tau],
        );
    }

    let mut d = vec![0.0_f64; max_tau];
    let mut cmndf = vec![0.0_f64; max_tau];
    compute_yin_pitch_core(
        frame,
        sr,
        fmin,
        fmax,
        threshold,
        min_tau,
        max_tau,
        &mut d,
        &mut cmndf,
    )
}

#[allow(clippy::too_many_arguments)]
fn compute_yin_pitch_core(
    frame: &[f32],
    sr: u32,
    fmin: f64,
    fmax: f64,
    threshold: f64,
    min_tau: usize,
    max_tau: usize,
    d: &mut [f64],
    cmndf: &mut [f64],
) -> (f64, f64) {
    let w_len = frame.len();

    // 1. Difference function d(tau) = sum_{j=0}^{w_len - tau - 1} (x[j] - x[j + tau])^2
    for tau in 1..max_tau {
        let mut sum = 0.0_f64;
        let limit = w_len - tau;
        for j in 0..limit {
            let diff = frame[j] as f64 - frame[j + tau] as f64;
            sum += diff * diff;
        }
        d[tau] = sum;
    }

    // 2. Cumulative Mean Normalized Difference Function (CMNDF)
    cmndf[0] = 1.0;
    let mut running_sum = 0.0_f64;
    for tau in 1..max_tau {
        running_sum += d[tau];
        if running_sum == 0.0 {
            cmndf[tau] = 1.0;
        } else {
            cmndf[tau] = d[tau] / (running_sum / tau as f64);
        }
    }

    // 3. Absolute thresholding (first local valley below threshold prevents octave halving)
    let mut tau_chosen: Option<usize> = None;
    let mut tau = min_tau;
    while tau < max_tau {
        if cmndf[tau] < threshold {
            while tau + 1 < max_tau && cmndf[tau + 1] < cmndf[tau] {
                tau += 1;
            }
            tau_chosen = Some(tau);
            break;
        }
        tau += 1;
    }

    let mut chosen = match tau_chosen {
        Some(t) => t,
        None => {
            let mut min_val = f64::INFINITY;
            let mut min_idx = min_tau;
            for t in min_tau..max_tau {
                if cmndf[t] < min_val {
                    min_val = cmndf[t];
                    min_idx = t;
                }
            }
            if min_val > 0.40 {
                return (0.0, 0.0);
            }
            min_idx
        }
    };

    // 4. Octave error validation: check if half-period is also a valid local minimum
    let half_tau = chosen / 2;
    if half_tau >= min_tau && cmndf[half_tau] < threshold * 1.35 {
        let left_ok = half_tau == min_tau || cmndf[half_tau] <= cmndf[half_tau - 1];
        let right_ok = half_tau == max_tau - 1 || cmndf[half_tau] <= cmndf[half_tau + 1];
        if left_ok && right_ok {
            chosen = half_tau;
        }
    }

    // 5. Parabolic interpolation for sub-sample accuracy
    let final_tau = if chosen > 0 && chosen < max_tau - 1 {
        let alpha = cmndf[chosen - 1];
        let beta = cmndf[chosen];
        let gamma = cmndf[chosen + 1];
        let denom = 2.0 * (alpha - 2.0 * beta + gamma);
        if denom.abs() > 1e-9 {
            let delta = ((alpha - gamma) / denom).clamp(-0.5, 0.5);
            chosen as f64 + delta
        } else {
            chosen as f64
        }
    } else {
        chosen as f64
    };

    let f0 = if final_tau > 0.0 {
        sr as f64 / final_tau
    } else {
        0.0
    };
    let confidence = (1.0 - cmndf[chosen]).clamp(0.0, 1.0);

    if f0 >= fmin && f0 <= fmax {
        (f0, confidence)
    } else {
        (0.0, 0.0)
    }
}

/// Real-time YIN pitch detector matching `frontend/src/services/micPitchTracker.ts::yinDetect`
/// (fixed `halfLen` difference window, 60..2200 Hz range, convexity-guarded parabolic fit).
pub fn yin_detect_realtime(buffer: &[f32], sample_rate: f32) -> (f32, f32) {
    let threshold = 0.15_f32;
    let min_tau = (sample_rate / 2200.0).floor() as usize;
    let max_tau = (sample_rate / 60.0).floor() as usize;
    let half_len = buffer.len() / 2;

    if max_tau >= half_len || max_tau <= min_tau {
        return (0.0, 0.0);
    }

    // Stack fast-path (eliminates 120 heap allocations/sec at 60 FPS inside WASM)
    if max_tau <= 2048 {
        let mut df = [0.0_f32; 2048];
        let mut cmndf = [0.0_f32; 2048];
        return yin_detect_realtime_core(
            buffer,
            sample_rate,
            threshold,
            min_tau,
            max_tau,
            half_len,
            &mut df[..max_tau],
            &mut cmndf[..max_tau],
        );
    }

    let mut df = vec![0.0_f32; max_tau];
    let mut cmndf = vec![0.0_f32; max_tau];
    yin_detect_realtime_core(
        buffer,
        sample_rate,
        threshold,
        min_tau,
        max_tau,
        half_len,
        &mut df,
        &mut cmndf,
    )
}

#[allow(clippy::too_many_arguments)]
fn yin_detect_realtime_core(
    buffer: &[f32],
    sample_rate: f32,
    threshold: f32,
    min_tau: usize,
    max_tau: usize,
    half_len: usize,
    df: &mut [f32],
    cmndf: &mut [f32],
) -> (f32, f32) {
    for tau in 1..max_tau {
        let mut sum = 0.0_f32;
        for j in 0..half_len {
            let delta = buffer[j] - buffer[j + tau];
            sum += delta * delta;
        }
        df[tau] = sum;
    }

    cmndf[0] = 1.0;
    let mut running_sum = 0.0_f32;
    for tau in 1..max_tau {
        running_sum += df[tau];
        cmndf[tau] = if running_sum == 0.0 {
            1.0
        } else {
            df[tau] / (running_sum / tau as f32)
        };
    }

    let mut tau_chosen: Option<usize> = None;
    let mut tau = min_tau;
    while tau < max_tau {
        if cmndf[tau] < threshold {
            while tau + 1 < max_tau && cmndf[tau + 1] < cmndf[tau] {
                tau += 1;
            }
            tau_chosen = Some(tau);
            break;
        }
        tau += 1;
    }

    let chosen = match tau_chosen {
        Some(t) => t,
        None => {
            let mut min_val = 999.0_f32;
            let mut min_idx = min_tau;
            for t in min_tau..max_tau {
                if cmndf[t] < min_val {
                    min_val = cmndf[t];
                    min_idx = t;
                }
            }
            if min_val > 0.45 {
                return (0.0, 0.0);
            }
            min_idx
        }
    };

    let mut better_tau = chosen as f32;
    if chosen > 0 && chosen < max_tau - 1 {
        let s0 = cmndf[chosen - 1];
        let s1 = cmndf[chosen];
        let s2 = cmndf[chosen + 1];
        let denom = 2.0 * (s0 - 2.0 * s1 + s2);
        if denom > 0.0001 {
            better_tau = chosen as f32 + (s0 - s2) / denom;
        }
    }

    let freq = if better_tau > 0.0 {
        sample_rate / better_tau
    } else {
        0.0
    };
    let confidence = (1.0 - cmndf[chosen]).clamp(0.0, 1.0);
    (freq, confidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yin_detects_440hz_sine_accurately() {
        let sr = 22_050u32;
        let frame: Vec<f32> = (0..2048)
            .map(|i| (2.0 * std::f64::consts::PI * 440.0 * i as f64 / sr as f64).sin() as f32)
            .collect();
        let (f0, conf) = compute_yin_pitch(&frame, sr, 65.4, 2093.0, 0.15);
        assert!((f0 - 440.0).abs() < 0.5, "expected ~440 Hz, got {f0}");
        assert!(conf > 0.98, "expected high confidence, got {conf}");
    }

    #[test]
    fn yin_rejects_silence() {
        let frame = vec![0.0_f32; 2048];
        let (f0, conf) = compute_yin_pitch(&frame, 22_050, 65.4, 2093.0, 0.15);
        assert_eq!(f0, 0.0);
        assert_eq!(conf, 0.0);
    }
}

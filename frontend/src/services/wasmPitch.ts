/**
 * Zero-copy WebAssembly loader for `practune-wasm` (compiled from Rust `practune-dsp`).
 *
 * Uses a pre-allocated static `f32` buffer inside WASM linear memory so the 60 FPS
 * real-time microphone tracker writes `AnalyserNode.getFloatTimeDomainData()` directly
 * into WASM memory with zero per-frame allocations and zero serialization overhead.
 * Falls back gracefully to the TypeScript implementation if WASM is unavailable.
 */

interface PractuneWasmExports {
  memory: WebAssembly.Memory;
  get_input_buffer_ptr: () => number;
  get_input_buffer_capacity: () => number;
  process_pitch_frame: (len: number, sampleRate: number) => number;
  get_last_frequency: () => number;
  get_last_confidence: () => number;
  get_last_rms: () => number;
}

export interface WasmPitchEngine {
  readonly capacity: number;
  getInputView(len: number): Float32Array;
  processFrame(len: number, sampleRate: number): {
    isVoiced: boolean;
    freq: number;
    confidence: number;
    rms: number;
  };
}

let cachedEngine: WasmPitchEngine | null = null;
let loadAttempted = false;
let loadPromise: Promise<WasmPitchEngine | null> | null = null;

export async function loadWasmPitchEngine(): Promise<WasmPitchEngine | null> {
  if (cachedEngine) return cachedEngine;
  if (loadAttempted) return loadPromise;

  loadAttempted = true;
  loadPromise = (async () => {
    try {
      if (typeof WebAssembly === 'undefined' || typeof fetch === 'undefined') {
        return null;
      }
      const res = await fetch('/practune_dsp.wasm');
      if (!res.ok) {
        return null;
      }
      const bytes = await res.arrayBuffer();
      const { instance } = await WebAssembly.instantiate(bytes, {});
      const exports = instance.exports as unknown as PractuneWasmExports;

      if (
        !exports.memory ||
        typeof exports.get_input_buffer_ptr !== 'function' ||
        typeof exports.process_pitch_frame !== 'function'
      ) {
        return null;
      }

      const ptr = exports.get_input_buffer_ptr();
      const capacity = exports.get_input_buffer_capacity();

      const engine: WasmPitchEngine = {
        capacity,
        getInputView(len: number): Float32Array {
          const safeLen = Math.min(len, capacity);
          // Re-create lightweight view on `memory.buffer` in case WASM memory ever grew
          return new Float32Array(exports.memory.buffer, ptr, safeLen);
        },
        processFrame(len: number, sampleRate: number) {
          const voiced = exports.process_pitch_frame(len, sampleRate) === 1;
          return {
            isVoiced: voiced,
            freq: exports.get_last_frequency(),
            confidence: exports.get_last_confidence(),
            rms: exports.get_last_rms(),
          };
        },
      };

      cachedEngine = engine;
      return engine;
    } catch (err) {
      console.warn('[Practune] Rust WASM pitch engine unavailable, using TS fallback:', err);
      return null;
    }
  })();

  return loadPromise;
}

export function getLoadedWasmPitchEngine(): WasmPitchEngine | null {
  return cachedEngine;
}

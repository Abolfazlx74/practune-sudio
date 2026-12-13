import React, { useRef, useState, useEffect } from 'react';
import {
  Mic,
  MicOff,
  Play,
  Square,
  Volume2,
  VolumeX,
  Target,
  Music,
  ChevronLeft,
  ChevronRight,
  Clock,
  Repeat,
  History,
  Timer,
  Eye,
  EyeOff,
  Mic2,
  Piano,
  Upload,
  Zap,
  Maximize2,
  Minimize2,
} from 'lucide-react';
import type { NoteItem, TranscriptionResult, EvaluationResponse, PitchFrame, AudioInfo, PracticeConfigSettings, Project } from '../types';
import { MicPitchTracker, isValidInstrumentalNoteOnset } from '../services/micPitchTracker';
import type { LivePitchData } from '../services/micPitchTracker';
import { getAudioFileUrl, evaluatePractice, evaluateRecordedPerformance } from '../services/api';
import { synth } from '../services/synth';
import { recordPracticeSession } from '../services/historyService';
import { recordPerformanceToProject } from '../services/projectService';
import { EvaluationModal } from './EvaluationModal';
import { SmartHistoryModal } from './SmartHistoryModal';
import { SmartMetronome } from './SmartMetronome';
import type { MetronomeGridState } from './SmartMetronome';

export function hasPolyphonicNotes(notes: NoteItem[]): boolean {
  if (!notes || notes.length < 2) return false;
  const sorted = [...notes].sort((a, b) => a.start - b.start);
  for (let i = 0; i < sorted.length - 1; i++) {
    const cur = sorted[i];
    const nxt = sorted[i + 1];
    if (nxt.start < cur.end - 0.04) {
      return true;
    }
  }
  return false;
}

export function findSmartPhraseEndIndex(notes: NoteItem[], startIdx: number): number {
  if (startIdx < 0 || startIdx >= notes.length) return startIdx;
  const startNote = notes[startIdx];

  // 1. Identify the cluster/chord of notes that sound together at or around startNote.start
  let maxClusterEnd = startNote.end;
  let maxDur = startNote.duration;

  // Scan concurrent / overlapping notes in the immediate onset window
  for (let j = 0; j < notes.length; j++) {
    const n = notes[j];
    const isConcurrent = (Math.abs(n.start - startNote.start) <= 0.15) ||
                         (n.start <= startNote.start && n.end > startNote.start + 0.05);
    if (isConcurrent) {
      if (n.end > maxClusterEnd) {
        maxClusterEnd = n.end;
      }
      if (n.duration > maxDur) {
        maxDur = n.duration;
      }
    }
  }

  // 2. Select all sub-notes (زیرمجموعه‌ها) whose end time falls within or right at this longest note's duration
  let endIdx = startIdx;
  for (let j = startIdx; j < notes.length; j++) {
    const cur = notes[j];
    if (cur.end <= maxClusterEnd + 0.06) {
      endIdx = Math.max(endIdx, j);
    } else {
      if (Math.abs(cur.start - startNote.start) <= 0.08) {
        endIdx = Math.max(endIdx, j);
      } else {
        break;
      }
    }
  }
  return endIdx;
}

const NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

interface PracticeStudioProps {
  transcription: TranscriptionResult;
  audioId: string;
  audioInfo?: AudioInfo | null;
  currentProjectId?: string | null;
  onRestoreTrack?: (
    audio: AudioInfo,
    transcription: TranscriptionResult,
    settings: PracticeConfigSettings
  ) => void;
  onOpenProject?: (project: Project) => void;
  onPracticeModified?: () => void;
}

export const PracticeStudio: React.FC<PracticeStudioProps> = ({
  transcription,
  audioId,
  audioInfo,
  currentProjectId,
  onRestoreTrack,
  onOpenProject,
  onPracticeModified,
}) => {
  // Practice session states
  const [isPracticing, setIsPracticing] = useState(false);
  const [micActive, setMicActive] = useState(false);
  const [isMuted, setIsMuted] = useState(false);
  const [playbackSpeed, setPlaybackSpeed] = useState<number>(1.0);
  const [transposeSemitones, setTransposeSemitones] = useState<number>(0);
  const [livePitch, setLivePitch] = useState<LivePitchData | null>(null);
  const [evaluation, setEvaluation] = useState<EvaluationResponse | null>(null);
  const [isEvaluating, setIsEvaluating] = useState(false);
  const [isImporting, setIsImporting] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [isHistoryOpen, setIsHistoryOpen] = useState(false);

  // Studio Domain Mode (Vocal vs Instrument) with Basic Pitch Locking for Instruments
  const uploadedSourceType = (typeof window !== 'undefined' ? localStorage.getItem('practune_source_type') : null) || 'instrument';
  const instrumentEngine = (typeof window !== 'undefined' ? localStorage.getItem('practune_instrument_engine') : null) || 'basic_pitch';
  const isInstrumentLocked = uploadedSourceType === 'instrument' && instrumentEngine === 'basic_pitch';

  const [studioType, setStudioType] = useState<'vocal' | 'instrument'>(() => {
    if (uploadedSourceType === 'instrument' && instrumentEngine === 'basic_pitch') {
      return 'instrument';
    }
    return uploadedSourceType === 'vocal' ? 'vocal' : 'instrument';
  });

  useEffect(() => {
    if (isInstrumentLocked && studioType !== 'instrument') {
      setStudioType('instrument');
    }
  }, [isInstrumentLocked, studioType]);

  // Check if current piece has genuine polyphony and should suppress real-time single-pitch indicator
  const isPolyphonicInstrument = React.useMemo(() => {
    if (studioType !== 'instrument') return false;
    const engineStr = (transcription.transcription_engine || '').toLowerCase();
    const isBasicPitch = engineStr.includes('basic') || engineStr.includes('spotify');
    if (!isBasicPitch) return false;
    return hasPolyphonicNotes(transcription.notes);
  }, [studioType, transcription]);
  const [blindMode, setBlindMode] = useState<boolean>(false);
  const [showPostBlindAnalysis, setShowPostBlindAnalysis] = useState<boolean>(false);

  // Metronome visual grid state
  const [metronomeGrid, setMetronomeGrid] = useState<MetronomeGridState>({
    enabled: false,
    bpm: transcription.bpm || 120,
    timeSignature: '4/4',
    anchorTime: transcription.notes[0]?.start ?? 0,
  });

  // Pre-Practice Countdown Timer (Enabled by default, 3s default, customizable)
  const [countdownEnabled, setCountdownEnabled] = useState<boolean>(true);
  const [countdownDuration, setCountdownDuration] = useState<number>(3);
  const [countdownValue, setCountdownValue] = useState<number | null>(null);
  const [beepSoundEnabled, setBeepSoundEnabled] = useState<boolean>(true);
  const beepSoundEnabledRef = useRef<boolean>(true);
  useEffect(() => {
    beepSoundEnabledRef.current = beepSoundEnabled;
  }, [beepSoundEnabled]);
  const countdownIntervalRef = useRef<number | null>(null);

  // Start Trigger Mode (Timer countdown vs Auto-start on first note strike)
  const [startTriggerMode, setStartTriggerMode] = useState<'timer' | 'first_note'>('timer');
  const [isWaitingForFirstNote, setIsWaitingForFirstNote] = useState<boolean>(false);
  const [firstNoteFeedback, setFirstNoteFeedback] = useState<{
    detectedNote: string;
    targetNote: string;
    isWrong: boolean;
  } | null>(null);

  // Range End Drag Handle states
  const isDraggingEndMarkerRef = useRef<boolean>(false);
  const [isHoveringEndMarker, setIsHoveringEndMarker] = useState<boolean>(false);

  // Practice Mode (Full Song vs Section / Range Mode)
  const [practiceMode, setPracticeMode] = useState<'full' | 'note'>('full');
  const [rangeStartIndex, setRangeStartIndex] = useState<number>(0);
  const [rangeEndIndex, setRangeEndIndex] = useState<number>(0);
  const [loopSection, setLoopSection] = useState<boolean>(true);
  const [loopRepeatCount, setLoopRepeatCount] = useState<number>(0); // 0 = infinite (continuous), 1 = 1x, 2 = 2x...
  const [loopDelayEnabled, setLoopDelayEnabled] = useState<boolean>(false);
  const [loopDelayDuration, setLoopDelayDuration] = useState<number>(2.0);
  const [loopDelayCountdown, setLoopDelayCountdown] = useState<number | null>(null);
  const loopDelayDurationRef = useRef<number>(2.0);
  useEffect(() => {
    loopDelayDurationRef.current = loopDelayDuration;
  }, [loopDelayDuration]);
  const currentLoopIterationRef = useRef<number>(1);
  const isLoopDelayingRef = useRef<boolean>(false);
  const loopDelayTimerRef = useRef<number | null>(null);

  // Backward compatibility alias for single-note references
  const actualStartIdx = Math.min(rangeStartIndex, rangeEndIndex);
  const actualEndIdx = Math.max(rangeStartIndex, rangeEndIndex);
  const selectedNoteIndex = actualStartIdx;
  const loopNote = loopSection;
  const setLoopNote = setLoopSection;
  const setSelectedNoteIndex = (idx: number) => {
    setRangeStartIndex(idx);
    setRangeEndIndex(idx);
  };

  // Digital timeline clock
  const [currentTimeDisplay, setCurrentTimeDisplay] = useState<number>(0);
  const lastDisplayUpdateRef = useRef<number>(0);

  const audioRef = useRef<HTMLAudioElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const trackerRef = useRef<MicPitchTracker | null>(null);
  const userPitchHistory = useRef<PitchFrame[]>([]);
  const livePitchRef = useRef<LivePitchData | null>(null);
  const recentMicMidisRef = useRef<number[]>([]);
  const smoothedMidiRef = useRef<number | null>(null);
  const animRef = useRef<number | null>(null);
  const auditionTimerRef = useRef<number | null>(null);
  const isAuditioningRef = useRef<boolean>(false);
  const [isAuditioning, setIsAuditioning] = useState<boolean>(false);
  const auditionLoopIterationRef = useRef<number>(1);

  // Piano Roll Fullscreen, Height Resize, and Scrolling states
  const [isFullscreen, setIsFullscreen] = useState<boolean>(false);
  const [pianoRollHeight, setPianoRollHeight] = useState<number>(360);
  const [isResizingHeight, setIsResizingHeight] = useState<boolean>(false);
  const pianoRollContainerRef = useRef<HTMLDivElement | null>(null);
  const resizeStartYRef = useRef<number>(0);
  const resizeStartHeightRef = useRef<number>(360);

  const [pitchScrollOffset, setPitchScrollOffsetState] = useState<number>(0);
  const pitchScrollOffsetRef = useRef<number>(0);
  const maxScrollYRef = useRef<number>(0);
  const hasInitializedScrollRef = useRef<boolean>(false);

  const setPitchScrollOffset = (val: number | ((prev: number) => number)) => {
    setPitchScrollOffsetState((prev) => {
      const next = typeof val === 'function' ? val(prev) : val;
      pitchScrollOffsetRef.current = next;
      return next;
    });
  };

  const isPanningCanvasRef = useRef<boolean>(false);
  const panStartXRef = useRef<number>(0);
  const panStartTimeRef = useRef<number>(0);
  const panStartYRef = useRef<number>(0);
  const panStartScrollYRef = useRef<number>(0);

  const toggleFullscreen = () => {
    setIsFullscreen((prev) => !prev);
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isFullscreen) {
        setIsFullscreen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [isFullscreen]);

  const handleHeightResizeMouseDown = (e: React.MouseEvent) => {
    e.preventDefault();
    setIsResizingHeight(true);
    resizeStartYRef.current = e.clientY;
    resizeStartHeightRef.current = pianoRollHeight;

    const onMouseMove = (moveEvent: MouseEvent) => {
      const delta = moveEvent.clientY - resizeStartYRef.current;
      const nextHeight = Math.max(220, Math.min(1000, resizeStartHeightRef.current + delta));
      setPianoRollHeight(nextHeight);
    };

    const onMouseUp = () => {
      setIsResizingHeight(false);
      window.removeEventListener('mousemove', onMouseMove);
      window.removeEventListener('mouseup', onMouseUp);
    };

    window.addEventListener('mousemove', onMouseMove);
    window.addEventListener('mouseup', onMouseUp);
  };

  const handleTimelineScrub = (clientX: number, rect: DOMRect) => {
    if (duration <= 0) return;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    const newT = ratio * duration;
    if (audioRef.current) {
      audioRef.current.currentTime = newT;
    }
    setCurrentTimeDisplay(newT);
    if (!isPracticing && !isAuditioningRef.current) {
      drawPracticeCanvas();
    }
  };

  const handleTimelineScrubMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    e.preventDefault();
    const rect = e.currentTarget.getBoundingClientRect();
    handleTimelineScrub(e.clientX, rect);

    const onMouseMove = (moveEvent: MouseEvent) => {
      handleTimelineScrub(moveEvent.clientX, rect);
    };
    const onMouseUp = () => {
      window.removeEventListener('mousemove', onMouseMove);
      window.removeEventListener('mouseup', onMouseUp);
    };
    window.addEventListener('mousemove', onMouseMove);
    window.addEventListener('mouseup', onMouseUp);
  };

  const handleCanvasWheel = (e: React.WheelEvent<HTMLCanvasElement>) => {
    const isHorizontalScroll = e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY);

    if (isHorizontalScroll) {
      // Horizontal time scrolling (time navigation across the track)
      const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
      const timeDelta = (delta / 145) * 0.6;
      if (audioRef.current && duration > 0) {
        const newTime = Math.max(0, Math.min(duration, audioRef.current.currentTime + timeDelta));
        audioRef.current.currentTime = newTime;
        setCurrentTimeDisplay(newTime);
        if (!isPracticing && !isAuditioningRef.current) {
          drawPracticeCanvas();
        }
      }
    } else {
      // Vertical pitch scrolling (scroll through octaves/notes)
      if (maxScrollYRef.current > 0) {
        const newOffset = Math.max(0, Math.min(maxScrollYRef.current, pitchScrollOffsetRef.current + e.deltaY * 0.75));
        pitchScrollOffsetRef.current = newOffset;
        setPitchScrollOffset(newOffset);
        if (!isPracticing && !isAuditioningRef.current) {
          drawPracticeCanvas();
        }
      } else if (duration > 0 && audioRef.current) {
        // If all vertical notes already fit, vertical wheel scrolls time
        const timeDelta = (e.deltaY / 145) * 0.6;
        const newTime = Math.max(0, Math.min(duration, audioRef.current.currentTime + timeDelta));
        audioRef.current.currentTime = newTime;
        setCurrentTimeDisplay(newTime);
        if (!isPracticing && !isAuditioningRef.current) {
          drawPracticeCanvas();
        }
      }
    }
  };

  // Sync mute state with reference audio element
  useEffect(() => {
    if (audioRef.current) {
      audioRef.current.muted = isMuted;
    }
  }, [isMuted]);

  const toggleMute = () => {
    setIsMuted((prev) => !prev);
  };

  // Customizable Speed Handler
  const handleSpeedChange = (speed: number) => {
    const clamped = Math.max(0.25, Math.min(2.0, Math.round(speed * 100) / 100));
    setPlaybackSpeed(clamped);
    if (audioRef.current) {
      audioRef.current.playbackRate = clamped;
      audioRef.current.preservesPitch = true;
    }
  };

  // Transpose notes for practice if user changes key (FL Studio octave convention: MIDI 60 = C5)
  const effectiveNotes: NoteItem[] = transcription.notes.map((n) => {
    const newMidi = n.midi + transposeSemitones;
    const NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    const octave = Math.floor(newMidi / 12);
    const name = `${NOTE_NAMES[((newMidi % 12) + 12) % 12]}${octave}`;
    return { ...n, midi: newMidi, octave, note_name: name };
  });

  // De-spiked, Octave-Tower-Suppressed & Smoothed Continuous F0 Contour (matches reference video style)
  const rawContour: PitchFrame[] = React.useMemo(() => {
    const source: PitchFrame[] =
      (transcription as any).pitch_contour || (transcription as any).f0_contour || [];
    if (source.length === 0) return [];

    // Step 1: Octave-jump & harmonic tower suppression using a ±0.50s local register window
    const registerCleaned: PitchFrame[] = source.map((curr, idx) => {
      if (curr.midi <= 0 || (curr.confidence !== undefined && curr.confidence < 0.25)) {
        return { ...curr, midi: 0 };
      }
      const localVals: number[] = [];
      for (let k = 0; k < source.length; k++) {
        const nb = source[k];
        if (nb.time < curr.time - 0.50) continue;
        if (nb.time > curr.time + 0.50) break;
        if (nb.midi > 0 && (nb.confidence === undefined || nb.confidence >= 0.25)) {
          localVals.push(nb.midi);
        }
      }
      if (localVals.length < 3) {
        return { ...curr, midi: 0 };
      }
      localVals.sort((a, b) => a - b);
      const localMed = localVals[Math.floor(localVals.length / 2)];
      let m = curr.midi;

      // Fold back harmonic octave / fifth spikes (e.g. +7 or +12 semitone square towers)
      if (m - localMed >= 6.0) {
        const foldedOctave = m - 12.0;
        if (Math.abs(foldedOctave - localMed) <= 3.5) {
          m = foldedOctave;
        } else {
          m = localMed;
        }
      } else if (localMed - m >= 6.0) {
        const foldedUp = m + 12.0;
        if (Math.abs(foldedUp - localMed) <= 3.5) {
          m = foldedUp;
        } else {
          m = localMed;
        }
      }
      return { ...curr, midi: m };
    });

    // Step 2: 11-point Median Filter for clean melodic contour
    const despiked: PitchFrame[] = registerCleaned.map((curr, idx) => {
      if (curr.midi <= 0) return { ...curr, midi: 0 };
      const windowVals: number[] = [];
      for (let k = Math.max(0, idx - 5); k <= Math.min(registerCleaned.length - 1, idx + 5); k++) {
        const neighbor = registerCleaned[k];
        if (neighbor.midi > 0 && Math.abs(neighbor.time - curr.time) <= 0.25) {
          windowVals.push(neighbor.midi);
        }
      }
      if (windowVals.length < 3) return { ...curr, midi: 0 };
      windowVals.sort((a, b) => a - b);
      return { ...curr, midi: windowVals[Math.floor(windowVals.length / 2)] };
    });

    // Step 3: Gaussian smoothing over continuous voiced phrases
    const smoothed: PitchFrame[] = [];
    const weights = [0.06, 0.12, 0.20, 0.24, 0.20, 0.12, 0.06];
    for (let i = 0; i < despiked.length; i++) {
      const curr = despiked[i];
      if (curr.midi <= 0) {
        smoothed.push({ ...curr, midi: 0 });
        continue;
      }
      let wSum = 0;
      let valSum = 0;
      for (let offset = -3; offset <= 3; offset++) {
        const j = i + offset;
        if (j >= 0 && j < despiked.length && despiked[j].midi > 0) {
          const dt = Math.abs(despiked[j].time - curr.time);
          const dm = Math.abs(despiked[j].midi - curr.midi);
          if (dt <= 0.16 && dm <= 4.0) {
            const w = weights[offset + 3];
            valSum += despiked[j].midi * w;
            wSum += w;
          }
        }
      }
      smoothed.push({
        ...curr,
        midi: (wSum > 0 ? valSum / wSum : curr.midi) + transposeSemitones,
      });
    }
    return smoothed;
  }, [transcription, transposeSemitones]);

  // Helper to get reference MIDI at any timestamp
  const getTargetMidiAtTime = (t: number): number | null => {
    if (studioType === 'vocal' && rawContour.length > 0) {
      let lo = 0;
      let hi = rawContour.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (rawContour[mid].time < t) lo = mid + 1;
        else hi = mid;
      }
      const p2 = rawContour[lo];
      const p1 = lo > 0 ? rawContour[lo - 1] : p2;

      if (p1 && p2 && p1.midi > 0 && p2.midi > 0 && p2.time - p1.time <= 0.15 && p2.time > p1.time) {
        const ratio = Math.max(0, Math.min(1, (t - p1.time) / (p2.time - p1.time)));
        return p1.midi + (p2.midi - p1.midi) * ratio;
      }
      if (p2 && p2.midi > 0 && Math.abs(p2.time - t) <= 0.12) {
        return p2.midi;
      }
      return null;
    }
    const refNote = practiceMode === 'note' && selectedNote
      ? selectedNote
      : effectiveNotes.find((n) => t >= n.start && t <= n.end);
    return refNote ? refNote.midi : null;
  };

  // Check if a sung MIDI matches the reference contour within a ±0.20s window
  const isUserPitchMatchedWithWindow = (t: number, userMidi: number): boolean => {
    if (studioType === 'vocal' && rawContour.length > 0) {
      let hasVoicedRefNearby = false;
      for (let i = 0; i < rawContour.length; i++) {
        const pt = rawContour[i];
        if (pt.time < t - 0.20) continue;
        if (pt.time > t + 0.20) break;
        if (pt.midi > 0) {
          hasVoicedRefNearby = true;
          if (Math.abs(userMidi - pt.midi) <= 0.85) {
            return true;
          }
        }
      }
      if (!hasVoicedRefNearby) return true;
      return false;
    }
    const targetMidi = getTargetMidiAtTime(t);
    return targetMidi !== null && Math.abs(userMidi - targetMidi) <= 0.65;
  };

  // Multi-stage Mic Stabilizer: Median Despike + Octave Lock + Smooth EMA
  const stabilizeUserMidi = (rawMidi: number, timestamp: number): number => {
    let corrected = rawMidi;
    const refMidi = getTargetMidiAtTime(timestamp);

    if (refMidi !== null) {
      if (Math.abs((corrected - 12) - refMidi) <= 1.6) corrected -= 12;
      else if (Math.abs((corrected + 12) - refMidi) <= 1.6) corrected += 12;
    } else if (smoothedMidiRef.current !== null) {
      if (Math.abs((corrected - 12) - smoothedMidiRef.current) <= 1.6) corrected -= 12;
      else if (Math.abs((corrected + 12) - smoothedMidiRef.current) <= 1.6) corrected += 12;
    }

    const buf = recentMicMidisRef.current;
    buf.push(corrected);
    if (buf.length > 5) buf.shift();
    const sorted = [...buf].sort((a, b) => a - b);
    const medianMidi = sorted[Math.floor(sorted.length / 2)];

    if (smoothedMidiRef.current === null || Math.abs(medianMidi - smoothedMidiRef.current) > 6) {
      smoothedMidiRef.current = medianMidi;
    } else {
      smoothedMidiRef.current = smoothedMidiRef.current * 0.65 + medianMidi * 0.35;
    }
    return smoothedMidiRef.current;
  };

  const duration = transcription.duration || 10;
  const rangeStartNote: NoteItem | undefined = effectiveNotes[actualStartIdx];
  const rangeEndNote: NoteItem | undefined = effectiveNotes[actualEndIdx] || rangeStartNote;
  const rawSliceNotes = effectiveNotes.slice(actualStartIdx, actualEndIdx + 1);

  // Exact boundary of the longest note in the active section (plus sub-notes)
  const maxSectionEndSec: number = React.useMemo(() => {
    if (!rangeStartNote) return 0;
    if (rawSliceNotes.length === 0) return rangeEndNote?.end || rangeStartNote.end;
    return Math.max(...rawSliceNotes.map((n) => n.end), rangeEndNote?.end || rangeStartNote.end);
  }, [rawSliceNotes, rangeEndNote, rangeStartNote]);

  // All notes occurring within the active section window [sectionStart, maxSectionEndSec]
  const allSectionNotes: NoteItem[] = React.useMemo(() => {
    if (!rangeStartNote) return [];
    const secStart = rangeStartNote.start;
    const secEnd = maxSectionEndSec;
    return effectiveNotes.filter((n) => {
      const startsInside = n.start >= secStart - 0.05 && n.start < secEnd - 0.04;
      const sustainsInside = n.start <= secStart && n.end > secStart + 0.10;
      return startsInside || sustainsInside;
    });
  }, [effectiveNotes, rangeStartNote, maxSectionEndSec]);

  // Evaluated and highlighted notes in section: includes parent note and all concurrent sub-notes
  const selectedSectionNotes: NoteItem[] = allSectionNotes.length > 0 ? allSectionNotes : rawSliceNotes;
  const selectedNote: NoteItem | undefined = rangeStartNote;

  // Stop Audition playback cleanly
  const stopAudition = () => {
    isAuditioningRef.current = false;
    setIsAuditioning(false);
    if (audioRef.current && !isPracticing) {
      audioRef.current.pause();
      if (rangeStartNote) {
        const prevNote = effectiveNotes[actualStartIdx - 1];
        let loopStart = Math.max(0, rangeStartNote.start - 0.02);
        if (prevNote) {
          loopStart = Math.max(prevNote.end, rangeStartNote.start - 0.02);
        }
        audioRef.current.currentTime = loopStart;
      }
    }
    drawPracticeCanvas();
  };

  // Toggle Audition (Hear Section) with 60fps timeline rendering and loop support
  const handleToggleAudition = () => {
    if (isAuditioningRef.current) {
      stopAudition();
      return;
    }

    if (!audioRef.current || !rangeStartNote || !rangeEndNote) {
      if (rangeStartNote) synth.playMidiNote(rangeStartNote.midi, 0.6);
      return;
    }

    const prevNote = effectiveNotes[actualStartIdx - 1];
    let auditStart = Math.max(0, rangeStartNote.start - 0.02);
    if (prevNote) {
      auditStart = Math.max(prevNote.end, rangeStartNote.start - 0.02);
    }

    isAuditioningRef.current = true;
    setIsAuditioning(true);
    auditionLoopIterationRef.current = 1;

    audioRef.current.currentTime = auditStart;
    audioRef.current.play().catch(() => {});

    // Start butter-smooth 60fps render loop
    startCanvasRenderLoop();
  };

  // Cancel loop delay interstitial
  const cancelLoopDelay = () => {
    if (loopDelayTimerRef.current) {
      clearInterval(loopDelayTimerRef.current);
      loopDelayTimerRef.current = null;
    }
    isLoopDelayingRef.current = false;
    setLoopDelayCountdown(null);
  };

  // Trigger pause between loop iterations using dedicated loopDelayDuration seconds
  const triggerLoopDelay = (nextIteration: number, loopStart: number) => {
    if (!audioRef.current || isLoopDelayingRef.current) return;
    isLoopDelayingRef.current = true;
    audioRef.current.pause();

    const delaySecs = loopDelayDurationRef.current > 0 ? loopDelayDurationRef.current : 2.0;
    const delayTotalMs = delaySecs * 1000;
    const delayStartTime = performance.now();
    // Mute countdown beeps completely when delay is less than 1.0s or beeps are toggled off
    const shouldBeep = delaySecs >= 1.0 && beepSoundEnabledRef.current;

    setLoopDelayCountdown(delaySecs);

    if (shouldBeep) {
      playCountdownBeep(false);
    }
    let lastSecondBeeped = Math.floor(delaySecs);

    if (loopDelayTimerRef.current) {
      clearInterval(loopDelayTimerRef.current);
    }

    loopDelayTimerRef.current = window.setInterval(() => {
      const elapsedMs = performance.now() - delayStartTime;
      const remainingSec = Math.max(0, (delayTotalMs - elapsedMs) / 1000);
      setLoopDelayCountdown(remainingSec);

      // Play beeps for each integer second passed only if delay is at least 1.0s
      if (shouldBeep && remainingSec >= 1.0) {
        const curSec = Math.floor(remainingSec);
        if (curSec < lastSecondBeeped) {
          playCountdownBeep(false);
          lastSecondBeeped = curSec;
        }
      }

      if (remainingSec <= 0.03) {
        if (loopDelayTimerRef.current) {
          clearInterval(loopDelayTimerRef.current);
          loopDelayTimerRef.current = null;
        }
        if (shouldBeep) {
          playCountdownBeep(true);
        }
        setLoopDelayCountdown(null);
        isLoopDelayingRef.current = false;
        if (audioRef.current) {
          audioRef.current.currentTime = loopStart;
          audioRef.current.play().catch(() => {});
        }
      }
    }, 35);
  };

  // Stop mic, countdown and loop timers on unmount
  useEffect(() => {
    return () => {
      if (trackerRef.current) {
        trackerRef.current.stop();
      }
      if (countdownIntervalRef.current) {
        clearInterval(countdownIntervalRef.current);
      }
      if (loopDelayTimerRef.current) {
        clearInterval(loopDelayTimerRef.current);
      }
      if (animRef.current) cancelAnimationFrame(animRef.current);
      if (auditionTimerRef.current) clearTimeout(auditionTimerRef.current);
    };
  }, []);

  // Global Spacebar (Play / Stop & Evaluate) and Escape keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      // Don't trigger if user is typing in an input, textarea, or select
      const activeTag = document.activeElement?.tagName.toLowerCase();
      if (activeTag === 'input' || activeTag === 'textarea' || activeTag === 'select') {
        return;
      }

      if (e.key === 'Escape') {
        if (isAuditioningRef.current) {
          stopAudition();
          return;
        }
        if (isWaitingForFirstNote) {
          cancelWaitingForFirstNote();
        } else if (countdownValue !== null) {
          cancelCountdown();
        } else if (loopDelayCountdown !== null) {
          cancelLoopDelay();
        }
      } else if (e.code === 'Space' || e.key === ' ') {
        e.preventDefault();
        if (isAuditioningRef.current) {
          stopAudition();
          return;
        }
        if (isPracticing) {
          stopPracticeSession();
        } else if (isWaitingForFirstNote) {
          cancelWaitingForFirstNote();
        } else if (countdownValue !== null) {
          cancelCountdown();
        } else {
          handleStartPracticeClick();
        }
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [isPracticing, isWaitingForFirstNote, startTriggerMode, countdownValue, countdownEnabled, countdownDuration, loopDelayCountdown, practiceMode, rangeStartNote]);

  // Audio beep generator for studio countdown lead-in
  const playCountdownBeep = (isFinal: boolean) => {
    if (!beepSoundEnabledRef.current) return;
    try {
      if (isFinal) {
        synth.playTone(1760, 0.22, 0.5);
      } else {
        synth.playTone(880, 0.1, 0.35);
      }
    } catch {
      // Audio context error ignore
    }
  };

  const cancelWaitingForFirstNote = () => {
    if (trackerRef.current) {
      trackerRef.current.stop();
      trackerRef.current = null;
    }
    setIsWaitingForFirstNote(false);
    setFirstNoteFeedback(null);
  };

  const cancelCountdown = () => {
    if (countdownIntervalRef.current) {
      clearInterval(countdownIntervalRef.current);
      countdownIntervalRef.current = null;
    }
    setCountdownValue(null);
  };

  // Pre-Practice trigger with countdown logic or auto-start on first note strike
  const handleStartPracticeClick = async () => {
    if (isAuditioningRef.current) {
      stopAudition();
    }
    if (isPracticing) return;
    if (isWaitingForFirstNote) {
      cancelWaitingForFirstNote();
      return;
    }

    if (startTriggerMode === 'first_note') {
      try {
        setIsWaitingForFirstNote(true);
        setFirstNoteFeedback(null);
        const tracker = new MicPitchTracker();
        trackerRef.current = tracker;

        const targetNote = practiceMode === 'note' && rangeStartNote ? rangeStartNote : effectiveNotes[0];

        await tracker.start((data) => {
          if (isValidInstrumentalNoteOnset(data)) {
            const isMatch = targetNote ? Math.abs(data.midi - targetNote.midi) <= 0.85 : true;
            if (isMatch) {
              setIsWaitingForFirstNote(false);
              setFirstNoteFeedback(null);
              executeStartPractice(tracker, data, true);
            } else {
              setFirstNoteFeedback({
                detectedNote: data.noteName,
                targetNote: targetNote ? targetNote.note_name : '--',
                isWrong: true,
              });
            }
          }
        });
      } catch (err: any) {
        alert('Microphone error: Please enable microphone access in your browser.');
        setIsWaitingForFirstNote(false);
      }
      return;
    }

    if (!countdownEnabled || countdownDuration <= 0) {
      executeStartPractice();
      return;
    }

    cancelCountdown();
    let currentCount = countdownDuration;
    setCountdownValue(currentCount);
    playCountdownBeep(false);

    countdownIntervalRef.current = window.setInterval(() => {
      currentCount -= 1;
      if (currentCount > 0) {
        setCountdownValue(currentCount);
        playCountdownBeep(false);
      } else {
        if (countdownIntervalRef.current) {
          clearInterval(countdownIntervalRef.current);
          countdownIntervalRef.current = null;
        }
        setCountdownValue(0);
        playCountdownBeep(true);

        setTimeout(() => {
          setCountdownValue(null);
          executeStartPractice();
        }, 320);
      }
    }, 1000);
  };

  // Actual execution of practice session
  const executeStartPractice = async (
    existingTracker?: MicPitchTracker,
    initialLive?: LivePitchData,
    fromFirstNoteTrigger?: boolean
  ) => {
    try {
      userPitchHistory.current = [];
      livePitchRef.current = initialLive || null;
      recentMicMidisRef.current = [];
      smoothedMidiRef.current = null;
      setShowPostBlindAnalysis(false);

      const tracker = existingTracker || new MicPitchTracker();
      trackerRef.current = tracker;

      const pitchHandler = (data: LivePitchData) => {
        if (data.isVoiced && audioRef.current) {
          const rawTime = audioRef.current.currentTime;
          // Compensate ~150ms round-trip audio/DSP latency
          const alignedTime = Math.max(0, Math.round((rawTime - 0.15) * 1000) / 1000);
          const cleanMidi = stabilizeUserMidi(data.midi, alignedTime);
          const stabilizedData: LivePitchData = { ...data, midi: cleanMidi };
          livePitchRef.current = stabilizedData;
          setLivePitch(stabilizedData);

          userPitchHistory.current.push({
            time: alignedTime,
            frequency: 440 * Math.pow(2, (cleanMidi - 69) / 12),
            midi: cleanMidi,
            confidence: data.confidence,
          });
        } else {
          recentMicMidisRef.current = [];
          smoothedMidiRef.current = null;
          livePitchRef.current = data;
          setLivePitch(data);
        }
      };

      if (!existingTracker) {
        await tracker.start(pitchHandler);
      } else {
        (tracker as any).onPitchCallback = pitchHandler;
        if (initialLive && initialLive.isVoiced && audioRef.current) {
          pitchHandler(initialLive);
        }
      }

      cancelLoopDelay();
      currentLoopIterationRef.current = 1;
      isLoopDelayingRef.current = false;
      setLoopDelayCountdown(null);
      setMicActive(true);
      setIsPracticing(true);

      if (audioRef.current) {
        if (practiceMode === 'note' && rangeStartNote) {
          const prevNote = effectiveNotes[actualStartIdx - 1];
          let startSec = Math.max(0, rangeStartNote.start - 0.02);
          if (prevNote) {
            startSec = Math.max(prevNote.end, rangeStartNote.start - 0.02);
          }
          audioRef.current.currentTime = startSec;
        } else {
          audioRef.current.currentTime = 0;
        }
        audioRef.current.playbackRate = playbackSpeed;
        audioRef.current.preservesPitch = true;
        audioRef.current.muted = isMuted;

        // Smooth volume ramp on First Note Strike to prevent acoustic clashing with live instrument
        if (fromFirstNoteTrigger && !isMuted) {
          const originalVolume = audioRef.current.volume || 1.0;
          audioRef.current.volume = 0.25;
          const targetNoteDur = (practiceMode === 'note' && rangeStartNote ? rangeStartNote.duration : effectiveNotes[0]?.duration) || 0.6;
          const fadeDurationMs = Math.min(650, Math.max(160, targetNoteDur * 800));
          const fadeStart = performance.now();
          const fadeTimer = window.setInterval(() => {
            const elapsed = performance.now() - fadeStart;
            const progress = Math.min(1, elapsed / fadeDurationMs);
            if (audioRef.current) {
              audioRef.current.volume = 0.25 + (originalVolume - 0.25) * progress;
            }
            if (progress >= 1) {
              clearInterval(fadeTimer);
              if (audioRef.current) audioRef.current.volume = originalVolume;
            }
          }, 25);
        }

        await audioRef.current.play();
      }

      startCanvasRenderLoop();
    } catch (err: any) {
      alert('Microphone error: Please enable microphone access in your browser.');
      setMicActive(false);
      setIsPracticing(false);
    }
  };

  const stopPracticeSession = async () => {
    cancelWaitingForFirstNote();
    cancelCountdown();
    cancelLoopDelay();
    if (trackerRef.current) {
      trackerRef.current.stop();
    }
    if (audioRef.current) {
      audioRef.current.pause();
    }
    setMicActive(false);
    setIsPracticing(false);
    livePitchRef.current = null;
    recentMicMidisRef.current = [];
    smoothedMidiRef.current = null;
    if (blindMode) {
      setShowPostBlindAnalysis(true);
    }

    if (userPitchHistory.current.length > 0) {
      setIsEvaluating(true);
      try {
        const evalTargetNotes =
          practiceMode === 'note'
            ? (selectedSectionNotes.length > 0 ? selectedSectionNotes : effectiveNotes)
            : effectiveNotes;
        const tolerance = studioType === 'instrument' ? 70.0 : 65.0;
        const resp = await evaluatePractice(
          evalTargetNotes,
          userPitchHistory.current,
          tolerance,
          studioType,
          practiceMode
        );
        setEvaluation(resp);

        const currentSettings: PracticeConfigSettings = {
          mode: practiceMode,
          target_note_name: practiceMode === 'note' && rangeStartNote
            ? (actualStartIdx === actualEndIdx
              ? rangeStartNote.note_name
              : `${rangeStartNote.note_name} → ${rangeEndNote?.note_name || rangeStartNote.note_name} (${selectedSectionNotes.length} notes)`)
            : undefined,
          target_midi: practiceMode === 'note' && selectedNote ? selectedNote.midi : undefined,
          playback_speed: playbackSpeed,
          transpose_semitones: transposeSemitones,
          tolerance_cents: tolerance,
        };

        const sessionAudio = audioInfo || {
          id: audioId,
          filename: `${transcription.key_estimate || 'Melody'}_practice.wav`,
          duration: duration,
        };

        recordPracticeSession(sessionAudio, currentSettings, resp);
        await recordPerformanceToProject(
          currentProjectId || audioId,
          sessionAudio,
          currentSettings,
          resp
        );
        onPracticeModified?.();
      } catch (err: any) {
        console.error('Evaluation error:', err?.message || JSON.stringify(err));
      } finally {
        setIsEvaluating(false);
      }
    }
  };

  const handleImportPerformanceClick = () => {
    if (fileInputRef.current) {
      fileInputRef.current.value = '';
      fileInputRef.current.click();
    }
  };

  const handlePerformanceFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    setIsImporting(true);
    try {
      const tolerance = studioType === 'vocal' ? 60.0 : 70.0;
      const secStart = practiceMode === 'note' && rangeStartNote ? rangeStartNote.start : undefined;
      const secEnd = practiceMode === 'note' && rangeStartNote ? maxSectionEndSec : undefined;
      const resp = await evaluateRecordedPerformance(
        audioId,
        file,
        tolerance,
        transposeSemitones,
        studioType,
        secStart,
        secEnd
      );
      setEvaluation(resp);

      const currentSettings: PracticeConfigSettings = {
        mode: practiceMode,
        playback_speed: playbackSpeed,
        transpose_semitones: transposeSemitones,
        tolerance_cents: tolerance,
      };

      const sessionAudio = audioInfo || {
        id: audioId,
        filename: `${transcription.key_estimate || 'Melody'}_imported.wav`,
        duration: duration,
      };

      recordPracticeSession(sessionAudio, currentSettings, resp);
      await recordPerformanceToProject(
        currentProjectId || audioId,
        sessionAudio,
        currentSettings,
        resp
      );
      onPracticeModified?.();
    } catch (err: any) {
      alert(`Import evaluation error: ${err.message || 'Failed to analyze recording.'}`);
    } finally {
      setIsImporting(false);
    }
  };

  // Canvas Real-time Render Loop (Runs at butter-smooth 60fps for practice AND audition)
  const startCanvasRenderLoop = () => {
    if (animRef.current) cancelAnimationFrame(animRef.current);
    const render = () => {
      drawPracticeCanvas();
      if (isPracticing || isAuditioningRef.current) {
        animRef.current = requestAnimationFrame(render);
      }
    };
    animRef.current = requestAnimationFrame(render);
  };

  // Helper to check if user sang near a reference contour point ONLY for already-passed timestamps
  const isReferencePointMatchedByUser = (
    t: number,
    refMidi: number,
    currentTime: number,
    history: PitchFrame[]
  ): boolean => {
    if (t > currentTime) return false;
    if (history.length === 0) return false;

    let lo = 0;
    let hi = history.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (history[mid].time < t - 0.18) lo = mid + 1;
      else hi = mid;
    }
    for (let i = lo; i < history.length; i++) {
      const pt = history[i];
      if (pt.time > Math.min(currentTime, t + 0.18)) break;
      if (Math.abs(pt.midi - refMidi) <= 0.85) {
        return true;
      }
    }
    return false;
  };

  // Helper to render subtle vertical metronome beat grid lines on the scrolling canvas
  const drawMetronomeBeatGrid = (
    ctx: CanvasRenderingContext2D,
    timeToX: (t: number) => number,
    leftMargin: number,
    width: number,
    axisY: number
  ) => {
    if (!metronomeGrid.enabled || metronomeGrid.bpm <= 0) return;
    const beatDur = 60.0 / metronomeGrid.bpm;
    const beatsPerBar =
      metronomeGrid.timeSignature === '3/4'
        ? 3
        : metronomeGrid.timeSignature === '6/8'
          ? 6
          : metronomeGrid.timeSignature === '2/4'
            ? 2
            : 4;

    let beatIdx = 0;
    for (let t = metronomeGrid.anchorTime; t <= duration; t += beatDur) {
      const bx = timeToX(t);
      if (bx >= leftMargin && bx <= width) {
        const isDownbeat = beatIdx % beatsPerBar === 0;
        ctx.save();
        ctx.strokeStyle = isDownbeat
          ? 'rgba(251, 191, 36, 0.22)'
          : 'rgba(148, 163, 184, 0.10)';
        ctx.lineWidth = isDownbeat ? 1.5 : 1;
        ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.moveTo(bx, 22);
        ctx.lineTo(bx, axisY);
        ctx.stroke();
        ctx.restore();
      }
      beatIdx++;
    }
  };

  const drawPracticeCanvas = () => {
    try {
      const canvas = canvasRef.current;
      if (!canvas) return;
      const ctx = canvas.getContext('2d');
      if (!ctx) return;

      const dpr = window.devicePixelRatio || 1;
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      canvas.width = width * dpr;
      canvas.height = height * dpr;
      ctx.scale(dpr, dpr);

      ctx.clearRect(0, 0, width, height);

      // Dark sleek DAW background
      ctx.fillStyle = '#070b12';
      ctx.fillRect(0, 0, width, height);

      const currentTime = audioRef.current ? audioRef.current.currentTime : 0;

      // Handle section / phrase looping & repeat limits during active practice
      if (isPracticing && practiceMode === 'note' && rangeStartNote && rangeEndNote && audioRef.current) {
        const nextNote = effectiveNotes[actualEndIdx + 1];
        const prevNote = effectiveNotes[actualStartIdx - 1];

        // Exact cutoff right on the orange marker line (maxSectionEndSec)
        const loopEnd = maxSectionEndSec;

        // Clean start at note onset without bleeding from previous note
        let loopStart = Math.max(0, rangeStartNote.start - 0.02);
        if (prevNote) {
          loopStart = Math.max(prevNote.end, rangeStartNote.start - 0.02);
        }

        if (currentTime >= loopEnd && !isLoopDelayingRef.current) {
          audioRef.current.currentTime = loopEnd;
          if (!loopSection) {
            // Loop is OFF: finish session and evaluate immediately
            stopPracticeSession();
          } else {
            // Loop is ON: check repetition count
            const nextIteration = currentLoopIterationRef.current + 1;
            if (loopRepeatCount > 0 && currentLoopIterationRef.current >= loopRepeatCount) {
              // Target repeat count reached: finish session and evaluate
              stopPracticeSession();
            } else {
              currentLoopIterationRef.current = nextIteration;
              if (loopDelayEnabled) {
                triggerLoopDelay(nextIteration, loopStart);
              } else {
                audioRef.current.currentTime = loopStart;
              }
            }
          }
        }
      }

      // Handle Audition Section Looping & Repeat Limits (Hear Section - Independent of delay)
      if (isAuditioningRef.current && practiceMode === 'note' && rangeStartNote && rangeEndNote && audioRef.current) {
        const prevNote = effectiveNotes[actualStartIdx - 1];
        let auditStart = Math.max(0, rangeStartNote.start - 0.02);
        if (prevNote) {
          auditStart = Math.max(prevNote.end, rangeStartNote.start - 0.02);
        }
        const auditEnd = maxSectionEndSec;

        if (currentTime >= auditEnd) {
          if (!loopSection) {
            // Loop is OFF: stop audition immediately
            stopAudition();
          } else {
            // Loop is ON: check repeat limit
            const nextIteration = auditionLoopIterationRef.current + 1;
            if (loopRepeatCount > 0 && auditionLoopIterationRef.current >= loopRepeatCount) {
              // Target repeat count reached
              stopAudition();
            } else {
              // Seamless instant loop repetition without any delay interference
              auditionLoopIterationRef.current = nextIteration;
              audioRef.current.currentTime = auditStart;
              audioRef.current.play().catch(() => {});
            }
          }
        }
      }

      // Smoothly update digital clock display
      const nowPerf = performance.now();
      if (nowPerf - lastDisplayUpdateRef.current > 40) {
        lastDisplayUpdateRef.current = nowPerf;
        setCurrentTimeDisplay(currentTime);
      }

      // Pitch Range derived from clean contour or notes with padding for exploration
      const validContourMidis = rawContour.filter((p) => p.midi > 0).map((p) => p.midi);
      const allMidis = validContourMidis.length > 0 ? validContourMidis : effectiveNotes.map((n) => n.midi);
      const minMidi = allMidis.length > 0 ? Math.max(24, Math.floor(Math.min(...allMidis)) - 4) : 36;
      const maxMidi = allMidis.length > 0 ? Math.min(96, Math.ceil(Math.max(...allMidis)) + 4) : 76;
      const totalKeys = maxMidi - minMidi + 1;

      const axisY = height - 20;
      const hideReferenceGraph = blindMode && isPracticing;

      const keyHeight = Math.max(16, Math.floor(axisY / totalKeys));
      const totalContentHeight = totalKeys * keyHeight;
      const maxScrollY = Math.max(0, totalContentHeight - axisY);
      maxScrollYRef.current = maxScrollY;

      // Auto-center vertically on notes on first load
      if (!hasInitializedScrollRef.current && allMidis.length > 0 && maxScrollY > 0) {
        const avgMidi = (Math.min(...allMidis) + Math.max(...allMidis)) / 2;
        const targetY = (maxMidi - avgMidi) * keyHeight;
        const initialScroll = Math.max(0, Math.min(maxScrollY, targetY - axisY / 2));
        pitchScrollOffsetRef.current = initialScroll;
        hasInitializedScrollRef.current = true;
      }

      const currentScrollY = Math.max(0, Math.min(maxScrollY, pitchScrollOffsetRef.current));
      pitchScrollOffsetRef.current = currentScrollY;

      const midiToY = (m: number) => (maxMidi - m) * keyHeight - currentScrollY;

      // =========================================================================
      // VOCAL MODE: Reference-Video Style Smooth Contour + Concentric Ring
      // =========================================================================
      if (studioType === 'vocal') {
        const leftMargin = 38;
        const plotWidth = width - leftMargin;
        const centerX = leftMargin + plotWidth * 0.45;
        const pixelsPerSecond = 145;

        const timeToX = (t: number) => centerX + (t - currentTime) * pixelsPerSecond;

        // 1. Subtle Horizontal Staff Lines & Left Note Axis
        for (let m = minMidi; m <= maxMidi; m++) {
          const y = midiToY(m);
          if (y < -10 || y > axisY + 10) continue;
          ctx.strokeStyle = m % 12 === 0 ? 'rgba(51, 65, 85, 0.35)' : 'rgba(30, 41, 59, 0.18)';
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(leftMargin, y);
          ctx.lineTo(width, y);
          ctx.stroke();

          const NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
          const octave = Math.floor(m / 12);
          ctx.fillStyle = m % 12 === 0 ? '#94a3b8' : '#475569';
          ctx.font = '9px monospace';
          ctx.fillText(`${NOTE_NAMES[m % 12]}${octave}`, 6, y + 3);
        }

        ctx.save();
        ctx.beginPath();
        ctx.rect(leftMargin, 0, plotWidth, axisY);
        ctx.clip();

        // Optional Metronome Beat Grid Lines
        drawMetronomeBeatGrid(ctx, timeToX, leftMargin, width, axisY);

        const history = userPitchHistory.current;

        // 2. Smooth Reference Vocal Contour (Ice-Blue ahead of cursor; Glowing Neon Green behind when matched)
        if (!hideReferenceGraph && rawContour.length > 1) {
          ctx.lineCap = 'round';
          ctx.lineJoin = 'round';

          for (let i = 1; i < rawContour.length; i++) {
            const p1 = rawContour[i - 1];
            const p2 = rawContour[i];
            if (p1.midi <= 0 || p2.midi <= 0 || p2.time - p1.time > 0.22) continue;

            const x1 = timeToX(p1.time);
            const x2 = timeToX(p2.time);
            if (x2 < leftMargin - 20 || x1 > width + 20) continue;

            const y1 = midiToY(p1.midi);
            const y2 = midiToY(p2.midi);

            const isPassed = p2.time <= currentTime;
            const isMatched = isPassed && isReferencePointMatchedByUser(p2.time, p2.midi, currentTime, history);

            if (isMatched) {
              ctx.strokeStyle = '#39ff14';
              ctx.lineWidth = 4.5;
              ctx.shadowColor = '#39ff14';
              ctx.shadowBlur = 14;
            } else if (isPassed) {
              // Passed but not matched: dim slate-blue
              ctx.strokeStyle = 'rgba(100, 116, 139, 0.30)';
              ctx.lineWidth = 3;
              ctx.shadowBlur = 0;
            } else {
              // Upcoming path ahead of cursor: clean silver-blue guide like reference video
              ctx.strokeStyle = 'rgba(125, 211, 252, 0.36)';
              ctx.lineWidth = 3.5;
              ctx.shadowBlur = 0;
            }

            ctx.beginPath();
            ctx.moveTo(x1, y1);
            ctx.lineTo(x2, y2);
            ctx.stroke();
          }
          ctx.shadowBlur = 0;

          // Subtle note labels along sustained plateaus
          effectiveNotes.forEach((n) => {
            if (n.duration < 0.28) return;
            const nx = timeToX(n.start);
            if (nx < leftMargin || nx > width) return;
            const refY = getTargetMidiAtTime(n.start + 0.05) ?? n.midi;
            const ny = midiToY(refY);
            ctx.fillStyle = 'rgba(186, 230, 253, 0.65)';
            ctx.font = 'bold 9px monospace';
            ctx.fillText(n.note_name, nx + 2, ny - 10);
          });
        } else if (hideReferenceGraph) {
          ctx.fillStyle = 'rgba(148, 163, 184, 0.22)';
          ctx.font = 'bold 12px sans-serif';
          ctx.textAlign = 'center';
          ctx.fillText('BLIND MEMORY MODE — Sing from memory', leftMargin + plotWidth / 2, height / 2);
          ctx.textAlign = 'left';
        }

        // 3. Off-Pitch User Trace (Smooth Coral-Red trace behind cursor where user deviated from melody)
        if (history.length > 1) {
          ctx.lineCap = 'round';
          ctx.lineJoin = 'round';

          for (let i = 1; i < history.length; i++) {
            const p1 = history[i - 1];
            const p2 = history[i];
            if (p2.time - p1.time > 0.20 || p2.time > currentTime) continue;

            const x1 = timeToX(p1.time);
            const x2 = timeToX(p2.time);
            if (x2 < leftMargin - 20 || x1 > width + 20) continue;

            const isMatched = isUserPitchMatchedWithWindow(p2.time, p2.midi);
            if (isMatched && !hideReferenceGraph) continue;

            const y1 = midiToY(p1.midi);
            const y2 = midiToY(p2.midi);

            ctx.strokeStyle = hideReferenceGraph ? '#38bdf8' : '#ef4444';
            ctx.lineWidth = 3.2;
            ctx.shadowColor = hideReferenceGraph ? '#38bdf8' : '#ef4444';
            ctx.shadowBlur = 8;

            ctx.beginPath();
            ctx.moveTo(x1, y1);
            ctx.lineTo(x2, y2);
            ctx.stroke();
          }
          ctx.shadowBlur = 0;
        }

        ctx.restore();

        // 4. Scrolling Bottom Time Axis
        ctx.fillStyle = '#0a101d';
        ctx.fillRect(0, axisY, width, 20);
        ctx.strokeStyle = '#1e293b';
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(leftMargin, axisY);
        ctx.lineTo(width, axisY);
        ctx.stroke();

        const startSec = Math.max(0, Math.floor(currentTime - (centerX - leftMargin) / pixelsPerSecond));
        const endSec = Math.min(Math.ceil(duration), Math.ceil(currentTime + (width - centerX) / pixelsPerSecond));
        ctx.fillStyle = '#64748b';
        ctx.font = '9px monospace';
        for (let t = startSec; t <= endSec; t += 1) {
          const tx = timeToX(t);
          if (tx < leftMargin || tx > width) continue;
          ctx.strokeStyle = '#334155';
          ctx.beginPath();
          ctx.moveTo(tx, axisY);
          ctx.lineTo(tx, axisY + 4);
          ctx.stroke();
          ctx.fillText(`${t}s`, tx - 6, height - 6);
        }

        // 5. Fixed Center Playhead Beam & Concentric Live Pitch Ring Pointer
        const beamGrad = ctx.createLinearGradient(centerX - 10, 0, centerX + 10, 0);
        beamGrad.addColorStop(0, 'rgba(56, 189, 248, 0.0)');
        beamGrad.addColorStop(0.5, 'rgba(56, 189, 248, 0.08)');
        beamGrad.addColorStop(1, 'rgba(56, 189, 248, 0.0)');
        ctx.fillStyle = beamGrad;
        ctx.fillRect(centerX - 10, 0, 20, axisY);

        ctx.strokeStyle = 'rgba(248, 250, 252, 0.30)';
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.moveTo(centerX, 0);
        ctx.lineTo(centerX, axisY);
        ctx.stroke();

        const currentLive = livePitchRef.current;
        const targetMidiNow = getTargetMidiAtTime(currentTime);
        let pointerMidi: number | null = null;
        let isPointerInTune = true;

        if (isPracticing && currentLive?.isVoiced) {
          pointerMidi = currentLive.midi;
          isPointerInTune = isUserPitchMatchedWithWindow(Math.max(0, currentTime - 0.15), currentLive.midi);
        } else if (targetMidiNow !== null && !hideReferenceGraph) {
          pointerMidi = targetMidiNow;
          isPointerInTune = true;
        }

        if (pointerMidi !== null) {
          const clampedMidi = Math.max(minMidi, Math.min(maxMidi, pointerMidi));
          const ballY = midiToY(clampedMidi);
          const ballColor =
            isPracticing && currentLive?.isVoiced
              ? (hideReferenceGraph ? '#38bdf8' : isPointerInTune ? '#39ff14' : '#ef4444')
              : '#38bdf8';

          ctx.save();
          // Outer concentric halo ring
          ctx.strokeStyle = ballColor;
          ctx.globalAlpha = 0.45;
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.arc(centerX, ballY, 11, 0, Math.PI * 2);
          ctx.stroke();

          // Inner glowing core
          ctx.globalAlpha = 1.0;
          ctx.fillStyle = ballColor;
          ctx.shadowColor = ballColor;
          ctx.shadowBlur = 14;
          ctx.beginPath();
          ctx.arc(centerX, ballY, 5.5, 0, Math.PI * 2);
          ctx.fill();

          ctx.strokeStyle = '#ffffff';
          ctx.lineWidth = 1.8;
          ctx.stroke();
          ctx.restore();
        }

        // Floating Current Second Badge on Fixed Center Playhead
        const timeText = `${currentTime.toFixed(2)}s`;
        ctx.font = 'bold 10px monospace';
        const textMetrics = ctx.measureText(timeText);
        const badgeW = textMetrics.width + 12;
        const badgeH = 18;
        const badgeX = centerX - badgeW / 2;
        const badgeY = 6;

        ctx.fillStyle = 'rgba(15, 23, 42, 0.94)';
        ctx.strokeStyle = '#38bdf8';
        ctx.lineWidth = 1.2;
        ctx.beginPath();
        ctx.roundRect(badgeX, badgeY, badgeW, badgeH, 4);
        ctx.fill();
        ctx.stroke();

        ctx.fillStyle = '#ffffff';
        ctx.fillText(timeText, badgeX + 6, badgeY + 13);
        return;
      }

      // =========================================================================
      // INSTRUMENT MODE: Interactive Piano Roll View (Synced to Analysis Style)
      // =========================================================================
      const PIANO_WIDTH = 54;
      const plotWidth = width - PIANO_WIDTH;
      const gateX = PIANO_WIDTH + plotWidth * 0.25;
      const pixelsPerSecond = 145;
      const timeToX = (t: number) => gateX + (t - currentTime) * pixelsPerSecond;

      // Detect live pitch & target match
      const currentLive = livePitchRef.current;
      let activeGateNote: NoteItem | null = null;
      effectiveNotes.forEach((n) => {
        if (currentTime >= n.start - 0.08 && currentTime <= n.end + 0.08) {
          activeGateNote = n;
        }
      });

      const isLiveVoiced = !isPolyphonicInstrument && isPracticing && !!currentLive?.isVoiced;
      const isTargetHit = isLiveVoiced && !!activeGateNote && Math.abs(currentLive.midi - activeGateNote.midi) <= 0.70;

      // 1. Draw Grid Rows & Left Piano Keyboard
      for (let m = maxMidi; m >= minMidi; m--) {
        const y = midiToY(m);
        if (y + keyHeight < 0 || y > axisY) continue;

        const noteIdx = ((m % 12) + 12) % 12;
        const isBlack = [1, 3, 6, 8, 10].includes(noteIdx);
        const isKeyActive = isLiveVoiced && Math.round(currentLive.midi) === m;
        const isKeyTarget = activeGateNote && activeGateNote.midi === m;

        // Row background in DAW grid
        ctx.fillStyle = isBlack ? '#0c1222' : '#0f172a';
        ctx.fillRect(PIANO_WIDTH, y, width - PIANO_WIDTH, keyHeight);

        // Horizontal grid line
        ctx.strokeStyle = '#1e293b';
        ctx.lineWidth = 0.5;
        ctx.beginPath();
        ctx.moveTo(PIANO_WIDTH, y + keyHeight);
        ctx.lineTo(width, y + keyHeight);
        ctx.stroke();

        // Left Piano Key
        if (isKeyActive) {
          ctx.fillStyle = isTargetHit ? '#39ff14' : '#ef4444';
          ctx.shadowColor = isTargetHit ? '#39ff14' : '#ef4444';
          ctx.shadowBlur = 10;
        } else if (isKeyTarget) {
          ctx.fillStyle = '#0284c7';
          ctx.shadowBlur = 0;
        } else {
          ctx.fillStyle = isBlack ? '#1e293b' : '#334155';
          ctx.shadowBlur = 0;
        }

        ctx.fillRect(0, y, PIANO_WIDTH - 2, keyHeight - 1);
        ctx.shadowBlur = 0;

        // Key Note Label
        ctx.fillStyle = isKeyActive ? '#0f172a' : isBlack ? '#94a3b8' : '#e2e8f0';
        ctx.font = 'bold 8.5px monospace';
        const octave = Math.floor(m / 12);
        const noteName = `${NOTE_NAMES[noteIdx]}${octave}`;
        if (!isBlack || noteIdx === 1 || noteIdx === 6 || isKeyActive) {
          ctx.fillText(noteName, 4, y + keyHeight - 4);
        }
      }

      ctx.save();
      ctx.beginPath();
      ctx.rect(PIANO_WIDTH, 0, plotWidth, axisY);
      ctx.clip();

      // 2. Beat & Time Vertical Grid Lines
      drawMetronomeBeatGrid(ctx, timeToX, PIANO_WIDTH, width, axisY);

      // 3. Render Piano Roll Note Rectangles
      if (!hideReferenceGraph) {
        effectiveNotes.forEach((n, idx) => {
          const x = timeToX(n.start);
          const w = Math.max(8, n.duration * pixelsPerSecond);
          if (x + w < PIANO_WIDTH - 20 || x > width + 20) return;

          const y = midiToY(n.midi);
          const isInsideGate = currentTime >= n.start - 0.08 && currentTime <= n.end + 0.08;
          const isNoteInSection = practiceMode === 'note' && selectedSectionNotes.some((sn) => sn.id ? sn.id === n.id : (sn.start === n.start && sn.midi === n.midi));
          const isRangeAnchor = practiceMode === 'note' && rangeStartNote && ((rangeStartNote.id && n.id === rangeStartNote.id) || (n.start === rangeStartNote.start && n.midi === rangeStartNote.midi));
          const isRangeEnd = practiceMode === 'note' && idx === actualEndIdx;
          const isSubNote = isNoteInSection && !isRangeAnchor;
          const isRangeBoundary = isRangeAnchor || isRangeEnd;
          const isInRange = isNoteInSection;
          const isThisNoteHit = isInsideGate && isTargetHit;

          // Styling with distinctive Parent vs Sub-note highlighting
          if (isThisNoteHit) {
            ctx.fillStyle = '#39ff14'; // Neon Green Hit!
            ctx.shadowColor = '#39ff14';
            ctx.shadowBlur = 14;
            ctx.strokeStyle = '#bbf7d0';
            ctx.lineWidth = 2;
          } else if (isInsideGate) {
            ctx.fillStyle = '#38bdf8'; // Glowing Cyan Playhead
            ctx.shadowColor = '#06b6d4';
            ctx.shadowBlur = 12;
            ctx.strokeStyle = '#e0f2fe';
            ctx.lineWidth = 1.8;
          } else if (isRangeAnchor) {
            ctx.fillStyle = '#f59e0b'; // Vibrant Amber parent anchor
            ctx.shadowColor = '#d97706';
            ctx.shadowBlur = 12;
            ctx.strokeStyle = '#fef08a';
            ctx.lineWidth = 2.2;
          } else if (isSubNote) {
            ctx.fillStyle = 'rgba(245, 158, 11, 0.70)'; // Warm amber sub-note highlight
            ctx.shadowColor = '#d97706';
            ctx.shadowBlur = 7;
            ctx.strokeStyle = '#f59e0b';
            ctx.lineWidth = 1.4;
          } else if (isRangeBoundary) {
            ctx.fillStyle = '#f59e0b'; // Vibrant Amber boundary
            ctx.shadowColor = '#d97706';
            ctx.shadowBlur = 12;
            ctx.strokeStyle = '#fef08a';
            ctx.lineWidth = 2;
          } else if (isInRange) {
            ctx.fillStyle = 'rgba(217, 119, 6, 0.75)'; // Amber inner section block
            ctx.shadowColor = '#d97706';
            ctx.shadowBlur = 6;
            ctx.strokeStyle = '#f59e0b';
            ctx.lineWidth = 1.4;
          } else {
            ctx.fillStyle = '#0284c7'; // Deep ocean cyan from PianoRoll
            ctx.shadowBlur = 0;
            ctx.strokeStyle = '#38bdf8';
            ctx.lineWidth = 1;
          }

          ctx.beginPath();
          ctx.roundRect(x, y + 1, w, keyHeight - 2, 3.5);
          ctx.fill();
          ctx.stroke();
          ctx.shadowBlur = 0;

          // Inner note name text label
          if (w > 18) {
            ctx.fillStyle = isThisNoteHit || isInsideGate ? '#0f172a' : '#ffffff';
            ctx.font = 'bold 9px sans-serif';
            ctx.fillText(n.note_name, x + 4, y + keyHeight - 4);
          }
        });
      }

      // Render Draggable Range End Marker with Amber Handle (at longest note end)
      if (practiceMode === 'note' && rangeEndNote) {
        const markerX = timeToX(maxSectionEndSec);
        if (markerX >= PIANO_WIDTH && markerX <= width) {
          ctx.save();
          ctx.strokeStyle = '#f59e0b';
          ctx.lineWidth = 2.5;
          ctx.setLineDash([4, 4]);
          ctx.beginPath();
          ctx.moveTo(markerX, 0);
          ctx.lineTo(markerX, axisY);
          ctx.stroke();
          ctx.setLineDash([]);

          // Amber Handle Flag at top
          ctx.fillStyle = '#f59e0b';
          ctx.shadowColor = '#f59e0b';
          ctx.shadowBlur = 8;
          ctx.beginPath();
          ctx.moveTo(markerX, 2);
          ctx.lineTo(markerX + 11, 8);
          ctx.lineTo(markerX, 14);
          ctx.closePath();
          ctx.fill();
          ctx.shadowBlur = 0;
          ctx.restore();
        }
      }

      // 4. Playhead Beam & Detection Gate
      const beamColor = isTargetHit ? '#39ff14' : isLiveVoiced ? '#ef4444' : '#38bdf8';
      ctx.strokeStyle = beamColor;
      ctx.lineWidth = 2;
      ctx.shadowColor = beamColor;
      ctx.shadowBlur = isTargetHit ? 14 : 8;
      ctx.beginPath();
      ctx.moveTo(gateX, 0);
      ctx.lineTo(gateX, axisY);
      ctx.stroke();
      ctx.shadowBlur = 0;

      // Live User Pitch Indicator on Playhead Gate
      if (isLiveVoiced) {
        const clampedMidi = Math.max(minMidi, Math.min(maxMidi, currentLive.midi));
        const userY = midiToY(clampedMidi);
        ctx.fillStyle = isTargetHit ? '#39ff14' : '#ef4444';
        ctx.shadowColor = isTargetHit ? '#39ff14' : '#ef4444';
        ctx.shadowBlur = 12;

        ctx.beginPath();
        ctx.roundRect(gateX - 16, userY + 1, 32, keyHeight - 2, 4);
        ctx.fill();
        ctx.shadowBlur = 0;

        ctx.fillStyle = '#0f172a';
        ctx.font = 'bold 9px monospace';
        ctx.fillText(currentLive.noteName, gateX - 11, userY + keyHeight - 4);
      }

      ctx.restore();

      // 5. Bottom Scrolling Time Axis
      ctx.fillStyle = '#0a101d';
      ctx.fillRect(0, axisY, width, 20);
      ctx.strokeStyle = '#1e293b';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(PIANO_WIDTH, axisY);
      ctx.lineTo(width, axisY);
      ctx.stroke();

      const startSec = Math.max(0, Math.floor(currentTime - (gateX - PIANO_WIDTH) / pixelsPerSecond));
      const endSec = Math.min(Math.ceil(duration), Math.ceil(currentTime + (width - gateX) / pixelsPerSecond));
      ctx.fillStyle = '#64748b';
      ctx.font = '9px monospace';
      for (let t = startSec; t <= endSec; t += 1) {
        const tx = timeToX(t);
        if (tx < PIANO_WIDTH || tx > width) continue;
        ctx.strokeStyle = '#334155';
        ctx.beginPath();
        ctx.moveTo(tx, axisY);
        ctx.lineTo(tx, axisY + 4);
        ctx.stroke();
        ctx.fillText(`${t}s`, tx - 6, height - 6);
      }

      const timeText = `${currentTime.toFixed(2)}s`;
      ctx.font = 'bold 10px monospace';
      const textMetrics = ctx.measureText(timeText);
      const badgeW = textMetrics.width + 12;
      const badgeH = 18;
      const badgeX = gateX - badgeW / 2;
      const badgeY = 4;

      ctx.fillStyle = 'rgba(15, 23, 42, 0.94)';
      ctx.strokeStyle = beamColor;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.roundRect(badgeX, badgeY, badgeW, badgeH, 4);
      ctx.fill();
      ctx.stroke();

      ctx.fillStyle = '#ffffff';
      ctx.fillText(timeText, badgeX + 6, badgeY + 13);

      // Vertical Scrollbar Indicator (Visible when keys exceed canvas viewport)
      if (maxScrollY > 0) {
        const barWidth = 6;
        const barX = width - barWidth - 3;
        const trackH = axisY;
        const thumbH = Math.max(28, (axisY / totalContentHeight) * trackH);
        const thumbY = (currentScrollY / maxScrollY) * (trackH - thumbH);

        ctx.fillStyle = 'rgba(15, 23, 42, 0.65)';
        ctx.beginPath();
        ctx.roundRect(barX, 0, barWidth, trackH, 3);
        ctx.fill();

        ctx.fillStyle = 'rgba(56, 189, 248, 0.55)';
        ctx.beginPath();
        ctx.roundRect(barX, thumbY, barWidth, thumbH, 3);
        ctx.fill();
      }

// Central countdown HUD rendered as React overlay over canvas
    } catch (err) {
      console.error('Practice canvas render error:', err);
    }
  };

  useEffect(() => {
    drawPracticeCanvas();
  }, [
    currentTimeFromAudio(audioRef.current),
    transposeSemitones,
    practiceMode,
    rangeStartIndex,
    rangeEndIndex,
    studioType,
    blindMode,
    showPostBlindAnalysis,
    metronomeGrid,
    pitchScrollOffset,
    pianoRollHeight,
    isFullscreen,
  ]);

  // Click directly on canvas to select and audition a note, or drag to pan
  const handleCanvasMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas || effectiveNotes.length === 0) return;
    const rect = canvas.getBoundingClientRect();
    const clickX = e.clientX - rect.left;
    const clickY = e.clientY - rect.top;

    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    const currentTime = audioRef.current ? audioRef.current.currentTime : 0;
    const leftMargin = studioType === 'instrument' ? 54 : 38;
    const plotWidth = width - leftMargin;
    const anchorX = studioType === 'instrument' ? leftMargin + plotWidth * 0.25 : leftMargin + plotWidth * 0.45;
    const pixelsPerSecond = 145;

    // Check if clicking near the draggable end marker (at longest note end)
    if (practiceMode === 'note' && rangeEndNote) {
      const markerX = anchorX + (maxSectionEndSec - currentTime) * pixelsPerSecond;
      if (Math.abs(clickX - markerX) <= 12) {
        isDraggingEndMarkerRef.current = true;
        return;
      }
    }

    const validContourMidis = rawContour.filter((p) => p.midi > 0).map((p) => p.midi);
    const allMidis = validContourMidis.length > 0 ? validContourMidis : effectiveNotes.map((n) => n.midi);
    const minMidi = allMidis.length > 0 ? Math.max(24, Math.floor(Math.min(...allMidis)) - 4) : 36;
    const maxMidi = allMidis.length > 0 ? Math.min(96, Math.ceil(Math.max(...allMidis)) + 4) : 76;
    const totalKeys = maxMidi - minMidi + 1;
    const axisY = height - 20;
    const keyHeight = Math.max(16, Math.floor(axisY / totalKeys));
    const currentScrollY = pitchScrollOffsetRef.current;

    let clickedNote = false;
    for (let i = 0; i < effectiveNotes.length; i++) {
      const n = effectiveNotes[i];
      const nx = anchorX + (n.start - currentTime) * pixelsPerSecond;
      const nw = Math.max(8, n.duration * pixelsPerSecond);
      const ny = (maxMidi - n.midi) * keyHeight - currentScrollY;
      const nh = keyHeight;

      if (clickX >= nx - 4 && clickX <= nx + nw + 4 && clickY >= ny - 4 && clickY <= ny + nh + 4) {
        clickedNote = true;
        if (e.shiftKey) {
          if (i < rangeStartIndex) {
            setRangeStartIndex(i);
          } else {
            setRangeEndIndex(i);
          }
        } else {
          // Feature A: Smart range selection based on longest note window
          const smartEnd = findSmartPhraseEndIndex(effectiveNotes, i);
          setRangeStartIndex(i);
          setRangeEndIndex(smartEnd);
        }
        if (practiceMode !== 'note') {
          setPracticeMode('note');
        }
        synth.playMidiNote(n.midi, 0.5);
        if (audioRef.current && !isPracticing) {
          audioRef.current.currentTime = Math.max(0, n.start - 0.1);
          setCurrentTimeDisplay(audioRef.current.currentTime);
        }
        break;
      }
    }

    // If clicked empty canvas space, initiate panning
    if (!clickedNote) {
      isPanningCanvasRef.current = true;
      panStartXRef.current = e.clientX;
      panStartTimeRef.current = currentTime;
      panStartYRef.current = e.clientY;
      panStartScrollYRef.current = currentScrollY;
    }
  };

  const handleCanvasMouseMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas || effectiveNotes.length === 0) return;
    const rect = canvas.getBoundingClientRect();
    const mouseX = e.clientX - rect.left;

    const width = canvas.clientWidth;
    const currentTime = audioRef.current ? audioRef.current.currentTime : 0;
    const leftMargin = studioType === 'instrument' ? 54 : 38;
    const plotWidth = width - leftMargin;
    const anchorX = studioType === 'instrument' ? leftMargin + plotWidth * 0.25 : leftMargin + plotWidth * 0.45;
    const pixelsPerSecond = 145;

    // Pan canvas smoothly across time and pitch
    if (isPanningCanvasRef.current) {
      const deltaX = e.clientX - panStartXRef.current;
      const timeDelta = -(deltaX / pixelsPerSecond);
      if (audioRef.current && duration > 0) {
        const newTime = Math.max(0, Math.min(duration, panStartTimeRef.current + timeDelta));
        audioRef.current.currentTime = newTime;
        setCurrentTimeDisplay(newTime);
      }
      if (maxScrollYRef.current > 0) {
        const deltaY = e.clientY - panStartYRef.current;
        const newScroll = Math.max(0, Math.min(maxScrollYRef.current, panStartScrollYRef.current - deltaY));
        pitchScrollOffsetRef.current = newScroll;
        setPitchScrollOffset(newScroll);
      }
      if (!isPracticing && !isAuditioningRef.current) {
        drawPracticeCanvas();
      }
      return;
    }

    // Check hover on end marker
    if (practiceMode === 'note' && rangeEndNote) {
      const markerX = anchorX + (maxSectionEndSec - currentTime) * pixelsPerSecond;
      const hovering = Math.abs(mouseX - markerX) <= 12;
      if (hovering !== isHoveringEndMarker) {
        setIsHoveringEndMarker(hovering);
      }
    } else if (isHoveringEndMarker) {
      setIsHoveringEndMarker(false);
    }

    // Feature B: Draggable end marker with magnetic snapping
    if (isDraggingEndMarkerRef.current) {
      const hoverTime = currentTime + (mouseX - anchorX) / pixelsPerSecond;
      let bestIdx = actualStartIdx;
      let minDiff = Infinity;
      for (let j = actualStartIdx; j < effectiveNotes.length; j++) {
        const n = effectiveNotes[j];
        const diffEnd = Math.abs(hoverTime - n.end);
        const diffStart = Math.abs(hoverTime - n.start);
        const curMin = Math.min(diffEnd, diffStart);
        if (curMin < minDiff) {
          minDiff = curMin;
          bestIdx = j;
        }
      }
      setRangeEndIndex(bestIdx);
    }
  };

  const handleCanvasMouseUp = () => {
    isDraggingEndMarkerRef.current = false;
    isPanningCanvasRef.current = false;
  };

  // Double-click to reset phrase selection to default longest note cluster
  const handleCanvasDoubleClick = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas || effectiveNotes.length === 0) return;
    const rect = canvas.getBoundingClientRect();
    const clickX = e.clientX - rect.left;
    const clickY = e.clientY - rect.top;

    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    const currentTime = audioRef.current ? audioRef.current.currentTime : 0;
    const leftMargin = studioType === 'instrument' ? 54 : 38;
    const plotWidth = width - leftMargin;
    const anchorX = studioType === 'instrument' ? leftMargin + plotWidth * 0.25 : leftMargin + plotWidth * 0.45;
    const pixelsPerSecond = 145;

    const validContourMidis = rawContour.filter((p) => p.midi > 0).map((p) => p.midi);
    const allMidis = validContourMidis.length > 0 ? validContourMidis : effectiveNotes.map((n) => n.midi);
    const minMidi = allMidis.length > 0 ? Math.max(24, Math.floor(Math.min(...allMidis)) - 4) : 36;
    const maxMidi = allMidis.length > 0 ? Math.min(96, Math.ceil(Math.max(...allMidis)) + 4) : 76;
    const totalKeys = maxMidi - minMidi + 1;
    const axisY = height - 20;
    const keyHeight = Math.max(16, Math.floor(axisY / totalKeys));
    const currentScrollY = pitchScrollOffsetRef.current;

    for (let i = 0; i < effectiveNotes.length; i++) {
      const n = effectiveNotes[i];
      const nx = anchorX + (n.start - currentTime) * pixelsPerSecond;
      const nw = Math.max(8, n.duration * pixelsPerSecond);
      const ny = (maxMidi - n.midi) * keyHeight - currentScrollY;
      const nh = keyHeight;

      if (clickX >= nx - 4 && clickX <= nx + nw + 4 && clickY >= ny - 4 && clickY <= ny + nh + 4) {
        const smartEnd = findSmartPhraseEndIndex(effectiveNotes, i);
        setRangeStartIndex(i);
        setRangeEndIndex(smartEnd);
        synth.playMidiNote(n.midi, 0.5);
        break;
      }
    }
  };

  return (
    <div className="space-y-6">
      {/* Audio element for accompaniment / reference melody */}
      <audio
        ref={audioRef}
        src={getAudioFileUrl(audioId)}
        onEnded={stopPracticeSession}
        onTimeUpdate={(e) => {
          const t = e.currentTarget.currentTime;
          setCurrentTimeDisplay(t);
          if (!isPracticing && !isAuditioningRef.current) drawPracticeCanvas();
        }}
        preload="auto"
        muted={isMuted}
      />

      {/* Practice Header & Controls Bar */}
      <div className="daw-panel p-6 border border-slate-800 bg-slate-900/60 rounded-2xl shadow-xl space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex items-center gap-3">
            <div className={`p-3 rounded-2xl border transition-all ${micActive
              ? 'bg-emerald-950 border-emerald-600/70 text-emerald-400 shadow-lg shadow-emerald-500/20'
              : 'bg-slate-950 border-slate-800 text-slate-400'
              }`}>
              {micActive ? <Mic className="w-5 h-5 animate-pulse" /> : <MicOff className="w-5 h-5" />}
            </div>
            <div>
              <h2 className="text-base font-semibold text-white flex items-center gap-2">
                {studioType === 'instrument' ? 'Real-Time Instrument Practice Studio' : 'Real-Time Vocal Practice Studio'}
                {isPracticing && !isPolyphonicInstrument && (
                  <span className="text-xs px-2 py-0.5 rounded-full bg-emerald-950 border border-emerald-700/60 text-emerald-400 font-mono animate-pulse">
                    LIVE TRACKING
                  </span>
                )}
                {isPracticing && isPolyphonicInstrument && (
                  <span className="text-xs px-2 py-0.5 rounded-full bg-amber-950 border border-amber-700/60 text-amber-300 font-mono">
                    POLYPHONIC RECORDING
                  </span>
                )}
              </h2>
              <p className="text-xs text-slate-400">
                {studioType === 'instrument'
                  ? (practiceMode === 'note'
                    ? 'Section & Phrase Mode: Loop and master specific musical phrases or notes on the Piano Roll.'
                    : 'Full Song Mode: Play your instrument along with the scrolling Piano Roll while tracking pitch and timing in real time.')
                  : (practiceMode === 'note'
                    ? 'Section & Phrase Mode: Master specific melody phrases or notes one section at a time.'
                    : 'Full Song Mode: Sing along with the melody while the studio measures your vocal pitch.')}
              </p>
            </div>
          </div>

          {/* Action Buttons: History + Timeline Clock + Mute Toggle + Start / Stop Practice */}
          <div className="flex items-center gap-2.5">
            {/* Smart Performance History Button */}
            <button
              onClick={() => setIsHistoryOpen(true)}
              className="p-2.5 rounded-xl border border-slate-800 bg-slate-950/90 text-slate-400 hover:text-cyan-300 hover:border-slate-700 shadow-sm transition-all flex items-center justify-center"
              title="Smart Performance History"
              aria-label="Smart Performance History"
            >
              <History className="w-4 h-4" />
            </button>

            {/* Live Digital Timeline Seconds Readout */}
            <div className="flex items-center gap-1.5 px-3 py-2 rounded-xl bg-slate-950 border border-slate-800 font-mono text-xs shadow-inner">
              <Clock className="w-3.5 h-3.5 text-cyan-400" />
              <span className="font-bold text-white tracking-wider">
                {currentTimeDisplay.toFixed(2)}s
              </span>
              <span className="text-slate-600">/</span>
              <span className="text-slate-400">
                {duration.toFixed(2)}s
              </span>
            </div>

            {/* Track Mute / Unmute Icon */}
            <button
              onClick={toggleMute}
              className={`p-2.5 rounded-xl border transition-all flex items-center justify-center ${isMuted
                ? 'bg-rose-950/70 border-rose-700/70 text-rose-400 hover:bg-rose-900/80 shadow-md shadow-rose-950/50'
                : 'bg-slate-950/90 border-slate-800 text-slate-300 hover:text-cyan-300 hover:border-slate-700 shadow-sm'
                }`}
              title={isMuted ? "Unmute Reference Track" : "Mute Reference Track (Sing A Cappella)"}
              aria-label={isMuted ? "Unmute Reference Track" : "Mute Reference Track"}
            >
              {isMuted ? <VolumeX className="w-5 h-5" /> : <Volume2 className="w-5 h-5" />}
            </button>

            {/* Start / Finish Action Button & Import Performance Option */}
            {!isPracticing ? (
              countdownValue !== null ? (
                <button
                  onClick={cancelCountdown}
                  className="flex items-center gap-2 px-5 py-2.5 bg-amber-600 hover:bg-amber-500 text-slate-950 font-bold rounded-xl text-sm shadow-lg shadow-amber-600/25 transition-all animate-pulse"
                >
                  <Timer className="w-4 h-4" />
                  Starting in {countdownValue}s... (Cancel)
                </button>
              ) : (
                <div className="flex items-center gap-2">
                  <button
                    onClick={handleStartPracticeClick}
                    className="flex items-center gap-2 px-5 py-2.5 bg-gradient-to-r from-emerald-500 to-teal-600 hover:from-emerald-400 hover:to-teal-500 text-slate-950 font-bold rounded-xl text-sm shadow-lg shadow-emerald-500/25 transition-all cursor-pointer"
                    title="Start Practice Session (or press Space)"
                  >
                    <Play className="w-4 h-4 fill-current ml-0.5" />
                    <span>{practiceMode === 'note' ? (actualStartIdx === actualEndIdx ? 'Practice Note' : `Practice Section (${selectedSectionNotes.length} Notes)`) : 'Start Practice Session'}</span>
                    <kbd className="ml-1 px-1.5 py-0.5 rounded bg-black/25 text-slate-950 border border-slate-900/30 text-[10px] font-mono font-bold tracking-tight">Space</kbd>
                  </button>

                  <button
                    type="button"
                    onClick={handleImportPerformanceClick}
                    disabled={isImporting}
                    className="flex items-center gap-2 px-4 py-2.5 rounded-xl border border-slate-700 bg-slate-800/90 hover:bg-slate-700 text-slate-200 text-sm font-semibold shadow-md transition"
                    title="Import an audio recording of your performance to evaluate against reference"
                  >
                    <Upload className="w-4 h-4 text-cyan-400" />
                    {isImporting ? 'Analyzing Take...' : 'Import Performance'}
                  </button>
                  <input
                    ref={fileInputRef}
                    type="file"
                    accept="audio/*"
                    onChange={handlePerformanceFileChange}
                    className="hidden"
                  />
                </div>
              )
            ) : (
              <button
                onClick={stopPracticeSession}
                className="flex items-center gap-2 px-5 py-2.5 bg-rose-600 hover:bg-rose-500 text-white font-bold rounded-xl text-sm shadow-lg shadow-rose-600/25 transition-all cursor-pointer"
                title="Finish & Evaluate Performance (or press Space)"
              >
                <Square className="w-4 h-4 fill-current" />
                <span>Finish & Evaluate</span>
                <kbd className="ml-1 px-1.5 py-0.5 rounded bg-black/30 border border-white/20 text-[10px] font-mono text-white/90">Space</kbd>
              </button>
            )}
          </div>
        </div>

        {/* Practice Mode Switcher (Vocal vs Instrument + Full Song vs Note-by-Note + Blind Mode) */}
        <div className="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-slate-800/80">
          <div className="flex flex-wrap items-center gap-2">
            {/* Domain Mode: Vocal vs Instrument (Locked to Instrument if user selected Basic Pitch) */}
            {isInstrumentLocked ? (
              <div className="flex items-center gap-1.5 px-3 py-1.5 rounded-xl bg-cyan-950/80 border border-cyan-500/60 text-cyan-300 text-xs font-semibold shadow-sm" title="Instrument Practice Mode (Spotify Basic Pitch Neural)">
                <Piano className="w-3.5 h-3.5" />
                <span>Instrument Practice</span>
              </div>
            ) : (
              <div className="flex items-center gap-1.5 p-1 rounded-xl bg-slate-950 border border-slate-800">
                <button
                  onClick={() => setStudioType('vocal')}
                  className={`flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold transition-all ${studioType === 'vocal'
                    ? 'bg-emerald-950/60 border border-emerald-500/60 text-emerald-300 shadow-sm'
                    : 'text-slate-400 hover:text-slate-200'
                    }`}
                >
                  <Mic2 className="w-3.5 h-3.5" />
                  <span>Vocal</span>
                </button>
                <button
                  onClick={() => setStudioType('instrument')}
                  className={`flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold transition-all ${studioType === 'instrument'
                    ? 'bg-cyan-950 border border-cyan-700/60 text-cyan-300 shadow-sm'
                    : 'text-slate-400 hover:text-slate-200'
                    }`}
                >
                  <Piano className="w-3.5 h-3.5" />
                  <span>Instrument</span>
                </button>
              </div>
            )}

            {/* Phrase Scope: Full Song vs Note-by-Note */}
            <div className="flex items-center gap-1.5 p-1 rounded-xl bg-slate-950 border border-slate-800">
              <button
                onClick={() => {
                  if (isPracticing) stopPracticeSession();
                  cancelCountdown();
                  setPracticeMode('full');
                }}
                className={`flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold transition-all ${practiceMode === 'full'
                  ? 'bg-cyan-950 border border-cyan-700/60 text-cyan-300 shadow-sm'
                  : 'text-slate-400 hover:text-slate-200'
                  }`}
              >
                <Music className="w-3.5 h-3.5" />
                <span>Full Song Mode</span>
              </button>
              <button
                onClick={() => {
                  if (isPracticing) stopPracticeSession();
                  cancelCountdown();
                  setPracticeMode('note');
                }}
                className={`flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold transition-all ${practiceMode === 'note'
                  ? 'bg-amber-950/50 border border-amber-500/60 text-amber-300 shadow-sm'
                  : 'text-slate-400 hover:text-slate-200'
                  }`}
              >
                <Target className="w-3.5 h-3.5" />
                <span>Section & Phrase Mode</span>
              </button>
            </div>

            {/* Blind Memory Mode Toggle */}
            <button
              onClick={() => {
                setBlindMode((prev) => !prev);
                setShowPostBlindAnalysis(false);
              }}
              className={`flex items-center gap-1.5 px-3 py-2 rounded-xl border text-xs font-semibold transition-all ${blindMode
                ? 'bg-purple-950/60 border-purple-500/60 text-purple-300 shadow-sm'
                : 'bg-slate-950 border-slate-800 text-slate-400 hover:text-slate-200'
                }`}
              title="Hide target graph while singing to test memorization, then reveal comparison after stopping"
            >
              {blindMode ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
              <span>Blind Mode: {blindMode ? 'On' : 'Off'}</span>
            </button>
          </div>

          <div className="text-xs text-slate-500">
            {practiceMode === 'note'
              ? 'Select start & end notes below to practice a section, or click any note to isolate it'
              : studioType === 'vocal'
                ? 'Zoomed scrolling contour — center cursor tracks your voice in real time'
                : 'Rhythm Gate mode — play notes accurately as they pass through the gate'}
          </div>
        </div>

        {/* Section & Phrase Practice Dedicated Toolbar */}
        {practiceMode === 'note' && (
          <div className="p-4 sm:p-5 rounded-2xl bg-slate-950/85 border border-slate-800/80 shadow-xl flex flex-col gap-4" style={{ gap: '14px' }}>
            {/* Top Toolbar Row: Steppers, Section Range Badge & Action Buttons in a single non-wrapping flex row */}
            <div className="flex items-center justify-between gap-2 overflow-x-auto no-scrollbar py-0.5">
              <div className="flex items-center gap-2 shrink-0">
                {/* Steppers */}
                <div className="flex items-center gap-1 shrink-0">
                  <button
                    onClick={() => {
                      const span = actualEndIdx - actualStartIdx;
                      const step = span > 0 ? span + 1 : 1;
                      const newStart = Math.max(0, actualStartIdx - step);
                      const newEnd = Math.max(newStart, actualEndIdx - step);
                      setRangeStartIndex(newStart);
                      setRangeEndIndex(newEnd);
                      const note = effectiveNotes[newStart];
                      if (note) {
                        synth.playMidiNote(note.midi, 0.4);
                        if (audioRef.current && !isPracticing) {
                          audioRef.current.currentTime = Math.max(0, note.start - 0.01);
                          setCurrentTimeDisplay(audioRef.current.currentTime);
                        }
                      }
                    }}
                    disabled={actualStartIdx <= 0}
                    className="p-1.5 rounded-lg bg-slate-900 border border-slate-800 text-slate-300 hover:text-white disabled:opacity-30 disabled:cursor-not-allowed transition-all shadow-sm cursor-pointer"
                    title="Previous Phrase / Note (←)"
                  >
                    <ChevronLeft className="w-4 h-4" />
                  </button>
                  <button
                    onClick={() => {
                      const span = actualEndIdx - actualStartIdx;
                      const step = span > 0 ? span + 1 : 1;
                      const newStart = Math.min(effectiveNotes.length - 1, actualStartIdx + step);
                      const newEnd = Math.min(effectiveNotes.length - 1, actualEndIdx + step);
                      setRangeStartIndex(newStart);
                      setRangeEndIndex(newEnd);
                      const note = effectiveNotes[newStart];
                      if (note) {
                        synth.playMidiNote(note.midi, 0.4);
                        if (audioRef.current && !isPracticing) {
                          audioRef.current.currentTime = Math.max(0, note.start - 0.01);
                          setCurrentTimeDisplay(audioRef.current.currentTime);
                        }
                      }
                    }}
                    disabled={actualEndIdx >= effectiveNotes.length - 1}
                    className="p-1.5 rounded-lg bg-slate-900 border border-slate-800 text-slate-300 hover:text-white disabled:opacity-30 disabled:cursor-not-allowed transition-all shadow-sm cursor-pointer"
                    title="Next Phrase / Note (→)"
                  >
                    <ChevronRight className="w-4 h-4" />
                  </button>
                </div>

                {/* Target Section Badge - Compact and clean single-line */}
                {rangeStartNote && rangeEndNote && (
                  <div className="flex items-center gap-1.5 px-3 py-1 bg-amber-950/40 border border-amber-500/40 rounded-xl shadow-inner shrink-0">
                    <Target className="w-4 h-4 text-amber-400 shrink-0" />
                    {actualStartIdx === actualEndIdx ? (
                      <div className="flex items-center gap-1.5 text-xs whitespace-nowrap">
                        <span className="text-slate-400">Target #{actualStartIdx + 1}:</span>
                        <strong className="text-sm font-mono font-bold text-amber-300">{rangeStartNote.note_name}</strong>
                        <span className="text-slate-400 font-mono">({rangeStartNote.frequency.toFixed(0)} Hz)</span>
                        <span className="text-slate-500 font-mono">[{rangeStartNote.start.toFixed(2)}s - {rangeStartNote.end.toFixed(2)}s]</span>
                      </div>
                    ) : (
                      <div className="flex items-center gap-1.5 text-xs whitespace-nowrap">
                        <span className="text-slate-400">Section:</span>
                        <strong className="text-sm font-mono font-bold text-amber-300">
                          #{actualStartIdx + 1} ({rangeStartNote.note_name}) → #{actualEndIdx + 1} ({rangeEndNote.note_name})
                        </strong>
                        <span className="px-1.5 py-0.5 rounded-md bg-amber-500/20 text-amber-300 font-mono font-semibold">
                          {selectedSectionNotes.length} Notes
                        </span>
                        <span className="text-slate-400 font-mono">
                          ({(rangeEndNote.end - rangeStartNote.start).toFixed(2)}s)
                        </span>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {/* Action Buttons: Single Note, Audition, Loop, Delay */}
              <div className="flex items-center gap-2 shrink-0">
                {actualStartIdx !== actualEndIdx && (
                  <button
                    onClick={() => {
                      setRangeEndIndex(actualStartIdx);
                    }}
                    className="px-3 py-1.5 bg-slate-900 hover:bg-slate-800 border border-slate-700/80 rounded-lg text-xs font-semibold text-slate-300 hover:text-white transition-all shadow-sm cursor-pointer"
                    title="Collapse section to single note"
                  >
                    Single Note
                  </button>
                )}

                {/* Audition Section Pitch / Audio (60fps render loop with full loop support) */}
                <button
                  type="button"
                  onClick={handleToggleAudition}
                  className={`flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold transition-all shadow-sm cursor-pointer whitespace-nowrap ${
                    isAuditioning
                      ? 'bg-rose-950/80 border border-rose-600/80 text-rose-300 shadow-rose-950/40 animate-pulse'
                      : 'bg-slate-900 hover:bg-slate-800 border border-slate-700/80 text-cyan-300 hover:text-white'
                  }`}
                  title={
                    isAuditioning
                      ? "Stop audition"
                      : "Audition selected section (loops if Loop is enabled)"
                  }
                >
                  {isAuditioning ? (
                    <Square className="w-3.5 h-3.5 fill-rose-400 text-rose-400" />
                  ) : (
                    <Volume2 className="w-3.5 h-3.5" />
                  )}
                  <span>
                    {isAuditioning
                      ? `Stop ${actualStartIdx === actualEndIdx ? 'Pitch' : 'Section'}${
                          loopSection && loopRepeatCount > 0 ? ` (${auditionLoopIterationRef.current}/${loopRepeatCount})` : ''
                        }`
                      : actualStartIdx === actualEndIdx
                      ? 'Hear Pitch'
                      : 'Hear Section'}
                  </span>
                </button>

                {/* Loop Toggle & Repeat Stepper (Lead-In Style) */}
                <div className="flex items-center gap-1.5 bg-slate-950 border border-slate-800 p-1 rounded-xl shadow-sm">
                  <button
                    type="button"
                    onClick={() => setLoopSection((prev) => !prev)}
                    className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-semibold transition-all cursor-pointer ${
                      loopSection
                        ? 'bg-emerald-950 border border-emerald-700/70 text-emerald-300 shadow-sm'
                        : 'text-slate-500 hover:text-slate-300'
                    }`}
                    title={loopSection ? "Disable loop" : "Enable continuous section loop"}
                  >
                    <Repeat className="w-3.5 h-3.5" />
                    <span>Loop: {loopSection ? (loopRepeatCount === 0 ? '0 (∞)' : `${loopRepeatCount}x`) : 'Off'}</span>
                  </button>

                  {loopSection && (
                    <div className="flex items-center gap-1 px-1 border-l border-slate-800">
                      <button
                        type="button"
                        onClick={() => setLoopRepeatCount((c) => Math.max(0, c - 1))}
                        disabled={loopRepeatCount <= 0}
                        className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors cursor-pointer"
                        title="Decrease repeats (0 = infinite)"
                      >
                        -
                      </button>
                      <input
                        type="number"
                        min={0}
                        max={99}
                        value={loopRepeatCount}
                        onChange={(e) => {
                          const val = parseInt(e.target.value, 10);
                          setLoopRepeatCount(isNaN(val) ? 0 : Math.max(0, Math.min(99, val)));
                        }}
                        className="w-12 px-1 py-0.5 text-xs font-mono font-bold text-center bg-slate-900 border border-slate-700 rounded text-emerald-400 focus:outline-none focus:border-emerald-500"
                        title={loopRepeatCount === 0 ? "0: Infinite continuous loop" : `${loopRepeatCount} repetition(s)`}
                      />
                      <button
                        type="button"
                        onClick={() => setLoopRepeatCount((c) => Math.min(50, c + 1))}
                        disabled={loopRepeatCount >= 50}
                        className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors cursor-pointer"
                        title="Increase repeats"
                      >
                        +
                      </button>
                    </div>
                  )}
                </div>

                {/* Loop Delay Control (Active when Loop is ON, decoupled from Lead-in) */}
                <div className={`flex items-center gap-1.5 bg-slate-950 border p-1 rounded-xl shadow-sm transition-all ${
                  !loopSection ? 'opacity-35 pointer-events-none border-slate-900' : 'border-slate-800'
                }`}>
                  <button
                    type="button"
                    onClick={() => setLoopDelayEnabled((prev) => !prev)}
                    disabled={!loopSection}
                    className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-semibold transition-all cursor-pointer ${
                      loopDelayEnabled && loopSection
                        ? 'bg-amber-950 border border-amber-700/70 text-amber-300 shadow-sm'
                        : 'text-slate-500 hover:text-slate-300'
                    }`}
                    title={
                      !loopSection
                        ? "Enable Loop first to use Loop Delay"
                        : loopDelayEnabled
                        ? `Loop delay active: pauses ${loopDelayDuration}s between iterations`
                        : "Enable pause between loop repeats"
                    }
                  >
                    <Clock className="w-3.5 h-3.5" />
                    <span>Delay: {loopDelayEnabled && loopSection ? 'On' : 'Off'}</span>
                  </button>

                  {loopDelayEnabled && loopSection && (
                    <div className="flex items-center gap-1 px-1 border-l border-slate-800">
                      <button
                        type="button"
                        onClick={() => {
                          setLoopDelayDuration((prev) => {
                            if (prev > 1.05) {
                              return Math.max(1.0, Math.round((prev - 1.0) * 10) / 10);
                            } else {
                              return Math.max(0.1, Math.round((prev - 0.1) * 10) / 10);
                            }
                          });
                        }}
                        disabled={loopDelayDuration <= 0.1}
                        className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors cursor-pointer"
                        title="Decrease delay (-1s when >1s, -0.1s when <=1s)"
                      >
                        -
                      </button>

                      <input
                        type="number"
                        step="0.1"
                        min="0.1"
                        max="30"
                        value={loopDelayDuration}
                        onChange={(e) => {
                          const val = parseFloat(e.target.value);
                          if (!isNaN(val)) {
                            setLoopDelayDuration(Math.max(0.1, Math.min(30, Math.round(val * 10) / 10)));
                          }
                        }}
                        className="w-12 bg-slate-900 border border-slate-700/80 rounded px-1 py-0.5 text-xs font-mono font-bold text-amber-400 text-center focus:outline-none focus:border-amber-500"
                        title="Enter delay duration in seconds"
                      />
                      <span className="text-[10px] font-mono text-slate-400 select-none">s</span>

                      <button
                        type="button"
                        onClick={() => {
                          setLoopDelayDuration((prev) => {
                            if (prev < 0.95) {
                              return Math.min(1.0, Math.round((prev + 0.1) * 10) / 10);
                            } else {
                              return Math.min(30.0, Math.round((prev + 1.0) * 10) / 10);
                            }
                          });
                        }}
                        disabled={loopDelayDuration >= 30}
                        className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors cursor-pointer"
                        title="Increase delay (+0.1s when <1s, +1s when >=1s)"
                      >
                        +
                      </button>
                    </div>
                  )}
                </div>
              </div>
            </div>

            {/* Middle Row: Start & End Note Selectors & Quick Presets */}
            <div className="flex flex-wrap items-center justify-between gap-3 border-t border-slate-800/60" style={{ marginTop: '12px', paddingTop: '12px' }}>
              <div className="flex flex-wrap items-center gap-3 text-xs">
                <div className="flex items-center gap-1.5">
                  <span className="text-slate-400 font-medium">From Note:</span>
                  <select
                    value={actualStartIdx}
                    onChange={(e) => {
                      const val = Number(e.target.value);
                      setRangeStartIndex(val);
                      if (val > actualEndIdx) {
                        setRangeEndIndex(val);
                      }
                      const note = effectiveNotes[val];
                      if (note) {
                        synth.playMidiNote(note.midi, 0.35);
                        if (audioRef.current && !isPracticing) {
                          audioRef.current.currentTime = Math.max(0, note.start - 0.01);
                          setCurrentTimeDisplay(audioRef.current.currentTime);
                        }
                      }
                    }}
                    className="px-2.5 py-1 rounded-lg bg-slate-900 border border-slate-700 text-amber-300 font-mono text-xs focus:outline-none focus:border-amber-400 shadow-sm cursor-pointer"
                  >
                    {effectiveNotes.map((n, i) => (
                      <option key={`start_${n.id || i}`} value={i}>
                        #{i + 1}: {n.note_name} ({n.start.toFixed(2)}s)
                      </option>
                    ))}
                  </select>
                </div>

                <div className="flex items-center gap-1.5">
                  <span className="text-slate-400 font-medium">To Note:</span>
                  <select
                    value={actualEndIdx}
                    onChange={(e) => {
                      const val = Number(e.target.value);
                      setRangeEndIndex(val);
                      if (val < actualStartIdx) {
                        setRangeStartIndex(val);
                      }
                      const note = effectiveNotes[val];
                      if (note) {
                        synth.playMidiNote(note.midi, 0.35);
                      }
                    }}
                    className="px-2.5 py-1 rounded-lg bg-slate-900 border border-slate-700 text-amber-300 font-mono text-xs focus:outline-none focus:border-amber-400 shadow-sm cursor-pointer"
                  >
                    {effectiveNotes.map((n, i) => (
                      <option key={`end_${n.id || i}`} value={i}>
                        #{i + 1}: {n.note_name} ({n.end.toFixed(2)}s)
                      </option>
                    ))}
                  </select>
                </div>

                <span className="text-[11px] text-slate-500">
                  • Click any note pill to set start/end, or Shift-click to extend range
                </span>
              </div>

              {/* Quick Preset Buttons */}
              <div className="flex items-center gap-1.5 text-xs">
                <button
                  type="button"
                  onClick={() => {
                    setRangeStartIndex(0);
                    setRangeEndIndex(Math.min(3, effectiveNotes.length - 1));
                  }}
                  className="px-2.5 py-1 rounded-lg bg-slate-900 border border-slate-800 hover:border-slate-700 text-slate-300 hover:text-white transition text-xs font-medium cursor-pointer shadow-sm"
                >
                  Intro (4 Notes)
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setRangeStartIndex(0);
                    setRangeEndIndex(effectiveNotes.length - 1);
                  }}
                  className="px-2.5 py-1 rounded-lg bg-slate-900 border border-slate-800 hover:border-slate-700 text-slate-300 hover:text-white transition text-xs font-medium cursor-pointer shadow-sm"
                >
                  All Notes
                </button>
              </div>
            </div>

            {/* Bottom Row: Interactive Note Pills Track inside a cushioned container with soft white border */}
            <div className="rounded-xl bg-slate-950/60 p-2.5 sm:p-3 shadow-inner border border-solid" style={{ borderColor: 'rgba(255, 255, 255, 0.08)' }}>
              <div className="flex items-center gap-1.5 overflow-x-auto max-w-full py-0.5 px-0.5">
                {effectiveNotes.map((note, idx) => {
                  const isStart = idx === actualStartIdx;
                  const isEnd = idx === actualEndIdx;
                  const isInRange = idx >= actualStartIdx && idx <= actualEndIdx;

                  return (
                    <button
                      key={note.id || idx}
                      type="button"
                      onClick={(e) => {
                        if (e.shiftKey) {
                          if (idx < actualStartIdx) {
                            setRangeStartIndex(idx);
                          } else {
                            setRangeEndIndex(idx);
                          }
                        } else {
                          if (actualStartIdx === actualEndIdx && idx !== actualStartIdx) {
                            if (idx > actualStartIdx) {
                              setRangeEndIndex(idx);
                            } else {
                              setRangeStartIndex(idx);
                            }
                          } else {
                            setRangeStartIndex(idx);
                            setRangeEndIndex(idx);
                          }
                        }
                        synth.playMidiNote(note.midi, 0.4);
                        if (audioRef.current && !isPracticing) {
                          audioRef.current.currentTime = Math.max(0, note.start - 0.01);
                          setCurrentTimeDisplay(audioRef.current.currentTime);
                        }
                      }}
                      className={`px-3 py-1.5 rounded-xl text-xs font-mono font-bold transition-all shrink-0 flex items-center gap-1.5 cursor-pointer ${isStart || isEnd
                        ? 'bg-amber-500 text-slate-950 shadow-md shadow-amber-500/25 ring-2 ring-amber-300'
                        : isInRange
                          ? 'bg-amber-950/70 border border-amber-600/70 text-amber-300 shadow-sm'
                          : 'bg-slate-900/90 border border-slate-800 text-slate-400 hover:text-white hover:border-slate-700'
                        }`}
                      title={`Note #${idx + 1}: ${note.note_name} [${note.start.toFixed(2)}s - ${note.end.toFixed(2)}s]. Click to select, Shift-click to extend.`}
                    >
                      {isStart && actualStartIdx !== actualEndIdx && (
                        <span className="text-[9px] px-1.5 py-0.5 rounded-md bg-slate-950 text-amber-300 font-extrabold leading-none">
                          START
                        </span>
                      )}
                      <span>{idx + 1}. {note.note_name}</span>
                      {isEnd && actualStartIdx !== actualEndIdx && (
                        <span className="text-[9px] px-1.5 py-0.5 rounded-md bg-slate-950 text-amber-300 font-extrabold leading-none">
                          END
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          </div>
        )}
        {/* Live Pitch Gauge / Meter */}
        <div className="p-4 rounded-xl bg-slate-950/80 border border-slate-800/80 grid grid-cols-1 md:grid-cols-4 gap-4 items-center">
          {/* Note Display */}
          <div className="flex items-center gap-3">
            <span className="text-xs text-slate-400 uppercase tracking-wider font-semibold">Sung Pitch:</span>
            <div className="px-3 py-1 bg-slate-900 border border-slate-700 rounded-lg font-mono text-lg font-bold text-cyan-400">
              {livePitch?.isVoiced ? livePitch.noteName : '--'}
            </div>
          </div>

          {/* Frequency (Hz) */}
          <div className="text-xs text-slate-300 font-mono">
            <span className="text-slate-500">Frequency: </span>
            <strong>{livePitch?.isVoiced ? `${livePitch.frequency} Hz` : '--'}</strong>
          </div>

          {/* Cents Flat / Sharp Meter */}
          <div className="md:col-span-2 space-y-1">
            <div className="flex justify-between text-xs font-mono">
              <span className={livePitch && livePitch.centsDeviation < -15 ? 'text-amber-400' : 'text-slate-500'}>
                Flat (-50¢)
              </span>
              <span className={livePitch && Math.abs(livePitch.centsDeviation) <= 15 ? 'text-emerald-400 font-bold' : 'text-slate-400'}>
                In Tune ({livePitch?.isVoiced ? (livePitch.centsDeviation > 0 ? `+${livePitch.centsDeviation}` : livePitch.centsDeviation) : 0}¢)
              </span>
              <span className={livePitch && livePitch.centsDeviation > 15 ? 'text-amber-400' : 'text-slate-500'}>
                Sharp (+50¢)
              </span>
            </div>
            {/* Visual Balance Bar */}
            <div className="w-full h-2 rounded-full bg-slate-800 overflow-hidden relative">
              <div className="absolute top-0 bottom-0 left-1/2 w-0.5 bg-slate-400 z-10"></div>
              {livePitch?.isVoiced && (
                <div
                  className={`h-full transition-all duration-75 ${Math.abs(livePitch.centsDeviation) <= 15 ? 'bg-emerald-400' : 'bg-amber-400'
                    }`}
                  style={{
                    width: `${Math.min(50, Math.abs(livePitch.centsDeviation))}%`,
                    marginLeft: livePitch.centsDeviation >= 0 ? '50%' : `${50 - Math.min(50, Math.abs(livePitch.centsDeviation))}%`,
                  }}
                />
              )}
            </div>
          </div>
        </div>

        {/* Practice Toolbar: Customizable Speed, Pre-Practice Countdown & Key Shift */}
        <div className="flex flex-wrap items-center justify-between gap-4 mt-4 pt-3 border-t border-slate-800/80">
          {/* Customizable Playback Speed */}
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-xs text-slate-400 font-semibold">Speed:</span>
            <div className="flex items-center gap-1.5 bg-slate-950 border border-slate-800 px-2 py-1 rounded-xl">
              <button
                onClick={() => handleSpeedChange(playbackSpeed - 0.05)}
                disabled={playbackSpeed <= 0.25}
                className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors"
                title="Decrease speed by 5%"
              >
                -
              </button>

              <input
                type="range"
                min="0.25"
                max="2.0"
                step="0.05"
                value={playbackSpeed}
                onChange={(e) => handleSpeedChange(parseFloat(e.target.value))}
                className="w-20 md:w-24 h-1.5 bg-slate-800 rounded-lg appearance-none cursor-pointer accent-cyan-400"
                title={`Playback Speed: ${Math.round(playbackSpeed * 100)}%`}
              />

              <button
                onClick={() => handleSpeedChange(playbackSpeed + 0.05)}
                disabled={playbackSpeed >= 2.0}
                className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors"
                title="Increase speed by 5%"
              >
                +
              </button>

              <span className="text-xs font-mono font-bold text-cyan-400 min-w-10 text-center select-none">
                {Math.round(playbackSpeed * 100)}%
              </span>
            </div>

            {/* Quick Presets */}
            <div className="hidden sm:flex items-center gap-1 bg-slate-950/70 border border-slate-800/80 p-1 rounded-xl">
              {[0.5, 0.75, 1.0, 1.25].map((rate) => (
                <button
                  key={rate}
                  onClick={() => handleSpeedChange(rate)}
                  className={`px-2 py-0.5 rounded-lg text-[11px] font-semibold transition-all ${playbackSpeed === rate
                    ? 'bg-cyan-950 border border-cyan-700/60 text-cyan-300'
                    : 'text-slate-500 hover:text-slate-300'
                    }`}
                >
                  {Math.round(rate * 100)}%
                </button>
              ))}
            </div>
          </div>

          {/* Start Trigger Mode Toggle: Countdown Timer vs Auto-start on First Note Strike */}
          <div className="flex items-center gap-1 bg-slate-950 border border-slate-800 p-1 rounded-xl shadow-sm">
            <button
              type="button"
              onClick={() => setStartTriggerMode('timer')}
              className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-semibold transition-all cursor-pointer ${
                startTriggerMode === 'timer'
                  ? 'bg-slate-800 text-cyan-300 shadow-sm'
                  : 'text-slate-500 hover:text-slate-300'
              }`}
              title="Start with Countdown Lead-In Timer"
            >
              <Timer className="w-3.5 h-3.5" />
              <span>Timer</span>
            </button>
            <button
              type="button"
              onClick={() => setStartTriggerMode('first_note')}
              className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-semibold transition-all cursor-pointer ${
                startTriggerMode === 'first_note'
                  ? 'bg-emerald-950 border border-emerald-700/70 text-emerald-300 shadow-sm'
                  : 'text-slate-500 hover:text-slate-300'
              }`}
              title="Auto-start session as soon as you strike your first note"
            >
              <Zap className="w-3.5 h-3.5" />
              <span>First Note Strike</span>
            </button>
          </div>

          {/* Pre-Practice Countdown Setting (Toggleable, default 3s, customizable) */}
          <div className="flex items-center gap-1.5 bg-slate-950 border border-slate-800 p-1 rounded-xl">
            <button
              onClick={() => setCountdownEnabled((prev) => !prev)}
              className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-semibold transition-all ${countdownEnabled
                ? 'bg-cyan-950 border border-cyan-800/60 text-cyan-300'
                : 'text-slate-500 hover:text-slate-300'
                }`}
              title={countdownEnabled ? "Disable pre-practice countdown" : "Enable pre-practice countdown"}
            >
              <Timer className="w-3.5 h-3.5" />
              <span>Lead-in: {countdownEnabled ? `${countdownDuration}s` : 'Off'}</span>
            </button>

            {countdownEnabled && (
              <div className="flex items-center gap-1 px-1 border-l border-slate-800">
                <button
                  onClick={() => setCountdownDuration((d) => Math.max(1, d - 1))}
                  disabled={countdownDuration <= 1}
                  className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors"
                  title="Decrease countdown (-1s)"
                >
                  -
                </button>
                <span className="text-xs font-mono font-bold text-cyan-400 min-w-6 text-center select-none">
                  {countdownDuration}s
                </span>
                <button
                  onClick={() => setCountdownDuration((d) => Math.min(10, d + 1))}
                  disabled={countdownDuration >= 10}
                  className="w-5 h-5 flex items-center justify-center rounded bg-slate-900 hover:bg-slate-800 text-slate-300 disabled:opacity-30 text-xs font-bold transition-colors"
                  title="Increase countdown (+1s)"
                >
                  +
                </button>
              </div>
            )}
          </div>

          {/* Lead-in Audio Beep Toggle */}
          <button
            type="button"
            onClick={() => setBeepSoundEnabled((prev) => !prev)}
            className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-xl border text-xs font-semibold transition-all cursor-pointer ${
              beepSoundEnabled
                ? 'bg-amber-950/50 border-amber-800/60 text-amber-300 hover:bg-amber-900/60 shadow-sm'
                : 'bg-slate-950 border-slate-800 text-slate-500 hover:text-slate-300'
            }`}
            title={beepSoundEnabled ? "Mute lead-in countdown audio beeps" : "Enable lead-in countdown audio beeps"}
          >
            {beepSoundEnabled ? <Volume2 className="w-3.5 h-3.5 text-amber-400" /> : <VolumeX className="w-3.5 h-3.5 text-slate-500" />}
            <span>Beep: {beepSoundEnabled ? 'On' : 'Off'}</span>
          </button>

          {/* Transposition */}
          <div className="flex items-center gap-2">
            <span className="text-xs text-slate-400 font-semibold">Key Shift:</span>
            <div className="flex items-center gap-2 bg-slate-950 border border-slate-800 px-3 py-1 rounded-xl">
              <button
                onClick={() => setTransposeSemitones((t) => t - 1)}
                className="text-sm font-bold text-slate-400 hover:text-white px-1"
                title="Shift -1 semitone"
              >
                -
              </button>
              <span className="text-xs font-mono font-bold text-cyan-400 min-w-10 text-center">
                {transposeSemitones > 0 ? `+${transposeSemitones}` : transposeSemitones} st
              </span>
              <button
                onClick={() => setTransposeSemitones((t) => t + 1)}
                className="text-sm font-bold text-slate-400 hover:text-white px-1"
                title="Shift +1 semitone"
              >
                +
              </button>
            </div>
          </div>
        </div>
      </div>

      {/* Smart Beat-Synced Metronome */}
      <SmartMetronome
        detectedBpm={transcription.bpm}
        firstBeatTime={effectiveNotes[0]?.start ?? 0}
        isPlaying={isPracticing}
        currentTime={currentTimeDisplay}
        playbackSpeed={playbackSpeed}
        defaultEnabled={false}
        onGridChange={setMetronomeGrid}
      />

      {/* Dual Layer Real-time Pitch Canvas Container */}
      <div
        ref={pianoRollContainerRef}
        className={
          isFullscreen
            ? "fixed inset-0 z-50 p-4 md:p-6 bg-slate-950 flex flex-col justify-between overflow-hidden shadow-2xl backdrop-blur-xl"
            : "daw-panel p-4 border border-slate-800 bg-slate-900/50 rounded-2xl space-y-2 relative"
        }
      >
        <div className="flex items-center justify-between text-xs text-slate-400 px-1 pb-1">
          <div className="flex items-center gap-4 flex-wrap">
            <span className={`flex items-center gap-1.5 ${studioType === 'vocal' ? 'text-sky-300' : 'text-cyan-300'}`}>
              <span className={`w-3 h-2 rounded-xs ${studioType === 'vocal' ? 'bg-sky-400/30 border border-sky-400' : 'bg-cyan-500/30 border border-cyan-400'}`}></span>
              {studioType === 'vocal' ? 'Upcoming Melody Contour' : 'Incoming Notes -> Rectangular Gate'}
            </span>
            <span className="flex items-center gap-1.5 text-rose-300">
              <span className="w-2.5 h-2.5 bg-rose-500 rounded-full"></span>
              {studioType === 'vocal' ? 'Off-Pitch Singing Trace (Red)' : 'Gate Turns Green on Hit / Red on Wrong'}
            </span>
          </div>

          <div className="flex items-center gap-2">
            {!isFullscreen && (
              <div className="flex items-center gap-1 text-[11px] font-mono bg-slate-950 border border-slate-800 rounded-lg px-2 py-0.5">
                <span className="text-slate-400 text-[10px] uppercase font-bold mr-1">Height:</span>
                <button
                  type="button"
                  onClick={() => setPianoRollHeight((h) => Math.max(220, h - 50))}
                  className="text-slate-400 hover:text-white px-1 font-bold cursor-pointer"
                  title="Decrease height (-50px)"
                >
                  -
                </button>
                <span className="text-slate-300 min-w-8 text-center">{pianoRollHeight}px</span>
                <button
                  type="button"
                  onClick={() => setPianoRollHeight((h) => Math.min(1000, h + 50))}
                  className="text-slate-400 hover:text-white px-1 font-bold cursor-pointer"
                  title="Increase height (+50px)"
                >
                  +
                </button>
              </div>
            )}

            {/* Small, White Fullscreen Toggle Button in the Top Right */}
            <button
              type="button"
              onClick={toggleFullscreen}
              className="p-1.5 rounded-lg bg-white hover:bg-slate-200 text-slate-950 shadow-md transition-all cursor-pointer flex items-center justify-center shrink-0"
              title={isFullscreen ? "Exit Fullscreen (Esc)" : "Fullscreen Piano Roll"}
              aria-label="Toggle Fullscreen"
            >
              {isFullscreen ? (
                <Minimize2 className="w-3.5 h-3.5 text-slate-950 stroke-[2.5]" />
              ) : (
                <Maximize2 className="w-3.5 h-3.5 text-slate-950 stroke-[2.5]" />
              )}
            </button>
          </div>
        </div>

        <div
          className={`relative rounded-xl overflow-hidden border border-slate-800/90 bg-[#070b12] flex flex-col ${
            isFullscreen ? "flex-1 w-full min-h-0" : ""
          }`}
          style={!isFullscreen ? { height: `${pianoRollHeight}px` } : undefined}
        >
          <canvas
            ref={canvasRef}
            onMouseDown={handleCanvasMouseDown}
            onMouseMove={handleCanvasMouseMove}
            onMouseUp={handleCanvasMouseUp}
            onMouseLeave={handleCanvasMouseUp}
            onDoubleClick={handleCanvasDoubleClick}
            onWheel={handleCanvasWheel}
            className="w-full h-full block flex-1"
            style={{
              cursor: isDraggingEndMarkerRef.current || isHoveringEndMarker
                ? 'col-resize'
                : isPanningCanvasRef.current
                ? 'grabbing'
                : 'grab',
            }}
            title="Wheel to scroll pitch/time, drag background to pan, click note to select phrase, drag amber marker to adjust"
          />

          {/* Waiting for First Note HUD Overlay */}
          {isWaitingForFirstNote && (
            <div className="absolute inset-0 z-20 flex flex-col items-center justify-center bg-slate-950/85 backdrop-blur-md rounded-xl animate-fade-in select-none">
              <div className="flex flex-col items-center gap-3">
                <div className={`p-4 rounded-full border shadow-lg transition-all ${
                  firstNoteFeedback?.isWrong
                    ? 'bg-rose-950/80 border-rose-500/60 shadow-rose-500/30 animate-bounce'
                    : 'bg-emerald-950/80 border-emerald-500/50 shadow-emerald-500/30 animate-pulse'
                }`}>
                  <Mic className={`w-12 h-12 ${firstNoteFeedback?.isWrong ? 'text-rose-400' : 'text-emerald-400'}`} />
                </div>
                <div className={`text-2xl font-bold font-mono drop-shadow-[0_0_20px_rgba(16,185,129,0.5)] ${
                  firstNoteFeedback?.isWrong ? 'text-rose-400' : 'text-emerald-300'
                }`}>
                  {firstNoteFeedback?.isWrong ? 'Wrong Note Detected!' : 'Listening for First Note...'}
                </div>
                <p className="text-sm font-semibold tracking-wider text-slate-300">
                  {firstNoteFeedback?.isWrong
                    ? `Detected ${firstNoteFeedback.detectedNote} — Please play target note: ${firstNoteFeedback.targetNote}`
                    : (practiceMode === 'note' && rangeStartNote
                        ? `Play note: ${rangeStartNote.note_name} to begin seamlessly`
                        : (effectiveNotes[0]
                            ? `Play note: ${effectiveNotes[0].note_name} to begin seamlessly`
                            : 'Play your first note to begin seamlessly'))}
                </p>
                <button
                  onClick={cancelWaitingForFirstNote}
                  className="mt-3 px-4 py-1.5 rounded-xl bg-slate-900 hover:bg-slate-800 border border-slate-700/80 text-xs font-semibold text-slate-400 hover:text-white transition-all shadow-md"
                >
                  Cancel (Esc)
                </button>
              </div>
            </div>
          )}

          {/* Central Minimal Countdown HUD: Clean White Number, Low-Opacity Dark Box (Active for both Lead-in & Loop Delay) */}
          {(countdownValue !== null || (isPracticing && loopDelayCountdown !== null)) && (
            <div className="absolute inset-0 z-20 flex items-center justify-center pointer-events-none select-none">
              <div className="min-w-[84px] h-[84px] px-5 rounded-2xl bg-slate-950/80 border border-slate-700/60 shadow-xl backdrop-blur-sm flex items-center justify-center">
                <span className="text-[46px] font-mono font-bold text-white tracking-wider leading-none">
                  {countdownValue !== null
                    ? countdownValue
                    : loopDelayCountdown !== null
                    ? (loopDelayCountdown >= 1.0
                        ? Math.ceil(loopDelayCountdown)
                        : loopDelayCountdown <= 0.05
                        ? '0'
                        : loopDelayCountdown.toFixed(1))
                    : ''}
                </span>
              </div>
            </div>
          )}
        </div>

        {/* Mini Overview Timeline Scrubber */}
        <div className="px-3 py-2 bg-slate-950/90 border border-slate-800/80 rounded-xl flex items-center gap-3 select-none">
          <div className="flex items-center gap-1.5 text-[11px] font-mono text-slate-400 shrink-0">
            <Clock className="w-3 h-3 text-cyan-400" />
            <span className="font-semibold text-white">{currentTimeDisplay.toFixed(1)}s</span>
            <span className="text-slate-600">/</span>
            <span>{duration.toFixed(1)}s</span>
          </div>

          <div
            onMouseDown={handleTimelineScrubMouseDown}
            className="relative flex-1 h-3.5 bg-slate-900 hover:bg-slate-850 rounded-full cursor-pointer overflow-hidden border border-slate-800 transition-colors"
            title="Click or drag to scroll anywhere across the timeline"
          >
            {/* Note Distribution Markers */}
            {effectiveNotes.map((n, i) => {
              const leftPct = (n.start / (duration || 1)) * 100;
              const widthPct = Math.max(0.6, (n.duration / (duration || 1)) * 100);
              return (
                <div
                  key={i}
                  className="absolute top-0 bottom-0 bg-cyan-600/40 rounded-xs pointer-events-none"
                  style={{ left: `${leftPct}%`, width: `${widthPct}%` }}
                />
              );
            })}

            {/* Section Loop Window Highlight */}
            {practiceMode === 'note' && rangeStartNote && (
              <div
                className="absolute top-0 bottom-0 bg-amber-500/35 border-x border-amber-400 pointer-events-none"
                style={{
                  left: `${(rangeStartNote.start / (duration || 1)) * 100}%`,
                  width: `${Math.max(1, ((maxSectionEndSec - rangeStartNote.start) / (duration || 1)) * 100)}%`,
                }}
              />
            )}

            {/* Playhead Marker */}
            <div
              className="absolute top-0 bottom-0 w-1.5 bg-cyan-300 shadow-[0_0_8px_rgba(56,189,248,0.9)] rounded-full -translate-x-1/2 pointer-events-none"
              style={{ left: `${((audioRef.current?.currentTime || currentTimeDisplay) / (duration || 1)) * 100}%` }}
            />
          </div>

          {/* Quick Jump Buttons */}
          <div className="flex items-center gap-1.5 shrink-0">
            <button
              type="button"
              onClick={() => {
                if (audioRef.current) {
                  audioRef.current.currentTime = 0;
                  setCurrentTimeDisplay(0);
                  drawPracticeCanvas();
                }
              }}
              className="px-2 py-0.5 rounded-md bg-slate-800 hover:bg-slate-700 text-[10px] font-mono text-slate-300 hover:text-white transition-all cursor-pointer"
              title="Rewind to Start (0s)"
            >
              0s
            </button>
            {rangeStartNote && (
              <button
                type="button"
                onClick={() => {
                  if (audioRef.current) {
                    const t = Math.max(0, rangeStartNote.start - 0.05);
                    audioRef.current.currentTime = t;
                    setCurrentTimeDisplay(t);
                    drawPracticeCanvas();
                  }
                }}
                className="px-2 py-0.5 rounded-md bg-amber-950/80 hover:bg-amber-900 border border-amber-600/50 text-[10px] font-mono text-amber-300 transition-all cursor-pointer"
                title="Scroll to Section Start"
              >
                Section
              </button>
            )}
          </div>
        </div>

        {/* Drag Handle to Resize Piano Roll Height (When NOT in Fullscreen) */}
        {!isFullscreen && (
          <div
            onMouseDown={handleHeightResizeMouseDown}
            className="group w-full py-1.5 cursor-ns-resize flex items-center justify-center hover:bg-slate-800/60 transition-colors rounded-b-xl border-t border-slate-800/80 select-none bg-slate-950/40"
            title="Drag up or down to resize Piano Roll height"
          >
            <div className="w-14 h-1 bg-slate-700/80 group-hover:bg-cyan-400 group-hover:w-20 rounded-full transition-all" />
          </div>
        )}

        {/* Floating Mini Practice Bar in Fullscreen Mode */}
        {isFullscreen && (
          <div className="flex items-center justify-between gap-3 p-3 bg-slate-900/90 border border-slate-800 rounded-xl mt-2 select-none">
            {/* Section Controls */}
            {practiceMode === 'note' && rangeStartNote && rangeEndNote ? (
              <div className="flex items-center gap-2">
                <span className="text-xs font-mono text-amber-300 font-bold">
                  Section: #{actualStartIdx + 1} ({rangeStartNote.note_name}) → #{actualEndIdx + 1} ({rangeEndNote.note_name})
                </span>
                <button
                  type="button"
                  onClick={playAudition}
                  className="px-3 py-1 rounded-lg bg-sky-950/80 hover:bg-sky-900 border border-sky-600/60 text-xs font-semibold text-sky-300 transition-all cursor-pointer"
                >
                  Hear Section
                </button>
              </div>
            ) : (
              <div className="text-xs text-slate-400 font-mono">Full Audio Practice Mode</div>
            )}

            {/* Play/Stop Button in Fullscreen */}
            <div className="flex items-center gap-3">
              {!isPracticing ? (
                <button
                  onClick={handleStartPracticeClick}
                  className="flex items-center gap-2 px-5 py-2 bg-gradient-to-r from-emerald-500 to-teal-600 hover:from-emerald-400 hover:to-teal-500 text-slate-950 font-bold rounded-xl text-xs shadow-lg transition-all cursor-pointer"
                >
                  <Play className="w-4 h-4 fill-slate-950" />
                  Start Practice
                </button>
              ) : (
                <button
                  onClick={stopPracticeSession}
                  className="flex items-center gap-2 px-5 py-2 bg-gradient-to-r from-rose-500 to-red-600 hover:from-rose-400 hover:to-red-500 text-white font-bold rounded-xl text-xs shadow-lg transition-all cursor-pointer"
                >
                  <Square className="w-4 h-4 fill-white" />
                  Stop Practice
                </button>
              )}
            </div>
          </div>
        )}
      </div>

      {/* Evaluation Results Modal */}
      {evaluation && (
        <EvaluationModal
          evaluation={evaluation}
          onClose={() => setEvaluation(null)}
          onRetry={() => {
            setEvaluation(null);
            handleStartPracticeClick();
          }}
        />
      )}

      {/* Smart Performance History Modal */}
      {isHistoryOpen && (
        <SmartHistoryModal
          currentAudioId={audioId}
          currentProjectId={currentProjectId}
          onClose={() => setIsHistoryOpen(false)}
          onOpenProject={(proj) => {
            setIsHistoryOpen(false);
            if (onOpenProject) {
              onOpenProject(proj);
            } else if (onRestoreTrack && proj.transcription) {
              onRestoreTrack(
                proj.audioInfo,
                proj.transcription,
                proj.practiceSettings || {
                  mode: 'full',
                  playback_speed: 1.0,
                  transpose_semitones: 0,
                  tolerance_cents: 50.0,
                }
              );
            }
          }}
          onApplySettingsOnly={(settings) => {
            setPlaybackSpeed(settings.playback_speed);
            if (audioRef.current) {
              audioRef.current.playbackRate = settings.playback_speed;
              audioRef.current.preservesPitch = true;
            }
            setTransposeSemitones(settings.transpose_semitones);
            setPracticeMode(settings.mode);
            if (settings.mode === 'note' && settings.target_note_name) {
              const matchIdx = effectiveNotes.findIndex(
                (n) => n.note_name === settings.target_note_name
              );
              if (matchIdx >= 0) setSelectedNoteIndex(matchIdx);
            }
          }}
          onRestore={(newAudio, newTranscription, settings) => {
            if (onRestoreTrack) {
              onRestoreTrack(newAudio, newTranscription, settings);
            } else {
              setPlaybackSpeed(settings.playback_speed);
              setTransposeSemitones(settings.transpose_semitones);
              setPracticeMode(settings.mode);
            }
          }}
        />
      )}
    </div>
  );
};

function currentTimeFromAudio(audio: HTMLAudioElement | null): number {
  return audio ? audio.currentTime : 0;
}
import { useEffect, useRef } from "react";

export type WaveformMode = "listening" | "processing" | "idle";

interface WaveformProps {
  /** Live mic input level, 0..1. Only read while listening. */
  amplitude: number;
  mode: WaveformMode;
}

const WIDTH = 184;
const HEIGHT = 38;
const BAR_WIDTH = 3;
const BAR_GAP = 3;
const BAR_COUNT = Math.floor((WIDTH + BAR_GAP) / (BAR_WIDTH + BAR_GAP));
/** Quiet bars rest as round dots, like the shortest bars of a voice print. */
const MIN_HEIGHT = BAR_WIDTH;
const MAX_HEIGHT = HEIGHT;
/** The backend reports RMS × 3.5, clamped to 1 (voxflow-audio `level`). */
const LEVEL_GAIN = 3.5;
/** Room noise sits below this; the bars rest as dots. */
const FLOOR_DB = -50;
/** Loud, close speech; the bars reach full height. */
const CEILING_DB = -22;

/**
 * Speech RMS spans tens of decibels, so a linear mapping leaves normal
 * conversation as a twitch near the floor. Map loudness in dB instead.
 */
function loudness(level: number): number {
  const db = 20 * Math.log10(Math.max(level / LEVEL_GAIN, 1e-6));
  return clamp((db - FLOOR_DB) / (CEILING_DB - FLOOR_DB), 0, 1);
}

const clamp = (value: number, min: number, max: number) =>
  Math.max(min, Math.min(max, value));

/**
 * Fixed per-bar character: a few soft clusters with ragged neighbours, so a
 * loud syllable reads as bursts of tall and short bars rather than a smooth
 * hill. Deterministic, so the shape is stable from frame to frame.
 */
function barProfile(count: number): number[] {
  const clusters = [
    { center: 0.14, width: 0.09, height: 0.9 },
    { center: 0.4, width: 0.07, height: 0.7 },
    { center: 0.66, width: 0.09, height: 1 },
    { center: 0.9, width: 0.06, height: 0.8 },
  ];
  const raw = Array.from({ length: count }, (_, index) => {
    const x = index / (count - 1);
    const envelope = clusters.reduce(
      (sum, c) => sum + c.height * Math.exp(-((x - c.center) ** 2) / (2 * c.width ** 2)),
      0,
    );
    const ragged = 0.45 + 0.55 * Math.abs((Math.sin(index * 12.9898) * 43758.5453) % 1);
    return Math.pow(envelope, 0.8) * ragged;
  });
  // Normalise so the loudest cluster reaches full height.
  const peak = Math.max(...raw);
  return raw.map((value) => clamp(Math.pow(value / peak, 1.6), 0.08, 1));
}

/**
 * Mirrored bar waveform. Listening: bar heights follow the microphone level,
 * shaped by a clustered profile and a slow drift so it breathes. Processing:
 * a low wave sweeps across the same bars. Silence settles into dots.
 */
export function Waveform({ amplitude, mode }: WaveformProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const amplitudeRef = useRef(0);
  const modeRef = useRef<WaveformMode>(mode);

  amplitudeRef.current = mode === "listening" ? clamp(amplitude, 0, 1) : 0;
  modeRef.current = mode;

  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;

    const dpr = window.devicePixelRatio || 1;
    canvas.width = WIDTH * dpr;
    canvas.height = HEIGHT * dpr;
    ctx.scale(dpr, dpr);

    const profile = barProfile(BAR_COUNT);
    const heights = Array.from({ length: BAR_COUNT }, () => MIN_HEIGHT);
    const startX = (WIDTH - (BAR_COUNT * BAR_WIDTH + (BAR_COUNT - 1) * BAR_GAP)) / 2;
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let level = 0;
    let lastFrame = performance.now();
    let frame = 0;

    const render = (now: number) => {
      const delta = Math.min(32, now - lastFrame) / 16.67;
      lastFrame = now;
      const currentMode = modeRef.current;

      // Fast attack, slower release keeps syllables readable without jitter.
      const incoming = loudness(amplitudeRef.current);
      level += (incoming - level) * (incoming > level ? 0.38 : 0.12) * delta;
      const energy = level > 0.04 ? level : 0;
      const t = reduceMotion ? 0 : now / 1000;

      ctx.clearRect(0, 0, WIDTH, HEIGHT);
      ctx.fillStyle = "#ffffff";

      for (let i = 0; i < BAR_COUNT; i += 1) {
        let target = MIN_HEIGHT;
        if (currentMode === "listening" && energy > 0) {
          // Drift the profile sideways slowly so the shape is alive, not static.
          const drift = profile[(i + Math.floor(t * 6)) % BAR_COUNT];
          const flutter = 0.82 + 0.18 * Math.sin(t * 9 + i * 1.3);
          target = MIN_HEIGHT + (MAX_HEIGHT - MIN_HEIGHT) * energy * drift * flutter;
        } else if (currentMode === "processing") {
          const phase = (i / BAR_COUNT) * Math.PI * 2 - t * 5;
          const crest = Math.pow(Math.max(0, Math.sin(phase)), 3);
          target = MIN_HEIGHT + (MAX_HEIGHT * 0.42 - MIN_HEIGHT) * crest * (0.6 + 0.4 * profile[i]);
        }
        heights[i] += (target - heights[i]) * (target > heights[i] ? 0.42 : 0.16) * delta;

        const h = clamp(heights[i], MIN_HEIGHT, MAX_HEIGHT);
        ctx.globalAlpha = currentMode === "idle" ? 0.35 : 0.55 + 0.45 * (h / MAX_HEIGHT);
        ctx.beginPath();
        ctx.roundRect(startX + i * (BAR_WIDTH + BAR_GAP), (HEIGHT - h) / 2, BAR_WIDTH, h, BAR_WIDTH / 2);
        ctx.fill();
      }

      frame = requestAnimationFrame(render);
    };

    frame = requestAnimationFrame(render);
    return () => cancelAnimationFrame(frame);
  }, []);

  return (
    <canvas
      ref={canvasRef}
      aria-label={mode === "processing" ? "Transcribing" : "Live microphone level"}
      role="img"
      style={{ width: WIDTH, height: HEIGHT }}
    />
  );
}

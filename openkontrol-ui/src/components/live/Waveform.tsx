import { useEffect, useRef, useState } from "react";
import { AudioLines } from "lucide-react";

interface Props {
  peaks: number[];
  position: number;
  duration: number;
  playing: boolean;
  cues: number[];
  color: string;
  height?: number;
  zoom?: number;
}

interface Cache {
  key: string;
  ahead: HTMLCanvasElement;
  played: HTMLCanvasElement;
}

function makeMaster(
  peaks: number[],
  color: string,
  height: number,
): { ahead: HTMLCanvasElement; played: HTMLCanvasElement } {
  const mw = Math.min(4096, Math.max(1024, peaks.length * 3));
  const mh = Math.max(24, height * 2);
  const make = (fill: string, alpha: number) => {
    const c = document.createElement("canvas");
    c.width = mw;
    c.height = mh;
    const g = c.getContext("2d")!;
    const middle = mh / 2;
    const drawable = middle - 2;
    const step = peaks.length / mw;
    const amp = new Float32Array(mw);
    for (let x = 0; x < mw; x++) {
      const start = Math.floor(x * step);
      const end = Math.min(peaks.length, Math.ceil((x + 1) * step));
      const sample = Math.min(peaks.length - 1, x * step);
      const next = peaks[Math.min(start + 1, peaks.length - 1)];
      let peak = peaks[start] + (next - peaks[start]) * (sample - start);
      for (let i = start; step >= 1 && i < end; i++) peak = Math.max(peak, peaks[i]);
      amp[x] = Math.pow(peak / 255, 1.45) * drawable;
    }
    const envelope = (gain: number) => {
      const path = new Path2D();
      path.moveTo(0, middle - amp[0] * gain);
      for (let x = 1; x < mw; x++) path.lineTo(x, middle - amp[x] * gain);
      for (let x = mw - 1; x >= 0; x--) path.lineTo(x, middle + amp[x] * gain);
      path.closePath();
      return path;
    };

    g.globalAlpha = alpha * .52;
    g.fillStyle = fill;
    g.fill(envelope(1));
    g.globalAlpha = alpha;
    const body = envelope(.72);
    g.fill(body);
    g.globalAlpha = alpha * .85;
    g.fillStyle = "#eff7ff";
    g.fill(envelope(.22));
    g.globalAlpha = alpha * .9;
    g.strokeStyle = fill;
    g.lineWidth = 1.2;
    g.stroke(envelope(1));
    return c;
  };
  return {
    ahead: make(color, 0.7),
    played: make(color, 1),
  };
}

export function Waveform({
  peaks,
  position,
  duration,
  playing,
  cues,
  color,
  height = 44,
  zoom = 1,
}: Props) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [width, setWidth] = useState(0);
  const cache = useRef<Cache | null>(null);
  const base = useRef({ pos: position, t: performance.now() });
  const live = useRef({ peaks, position, playing, duration, cues, color, height, zoom });
  live.current = { peaks, position, playing, duration, cues, color, height, zoom };

  useEffect(() => {
    base.current = { pos: position, t: performance.now() };
  }, [position, playing]);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) =>
      setWidth(Math.floor(entry.contentRect.width)),
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !width || !peaks.length || duration <= 0) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const pixelWidth = Math.round(width * dpr);
    const pixelHeight = Math.round(height * dpr);
    if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
    if (canvas.height !== pixelHeight) canvas.height = pixelHeight;

    // A checksum, not just the endpoints: two different tracks can share a
    // length, a colour and their first/last bins.
    const checksum = peaks.reduce(
      (sum, peak, index) => (index % 32 === 0 ? sum + peak : sum),
      0,
    );
    const key = `${peaks.length}|${checksum}|${duration}|${height}|${color}|${dpr}`;
    if (!cache.current || cache.current.key !== key) {
      const masters = makeMaster(peaks, color, height);
      cache.current = { key, ...masters };
    }
    const masters = cache.current;

    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let shownZoom = live.current.zoom;
    let lastDraw = performance.now();
    let raf = 0;
    const draw = () => {
      const s = live.current;
      const now = performance.now();
      const pos = s.playing
        ? Math.min(
            s.duration,
            base.current.pos + Math.min(0.9, (now - base.current.t) / 1000),
          )
        : s.position;
      const overviewHeight = 20;
      const detailTop = overviewHeight + 2;
      const detailHeight = height - detailTop;
      const blend = reducedMotion ? 1 : 1 - Math.exp(-(now - lastDraw) / 75);
      shownZoom += (s.zoom - shownZoom) * blend;
      if (Math.abs(s.zoom - shownZoom) < 0.001) shownZoom = s.zoom;
      lastDraw = now;
      const defaultSpan = Math.max(12, (128 / s.peaks.length) * s.duration);
      const span = Math.min(s.duration, Math.max(2, defaultSpan / shownZoom));
      const start = pos - span / 2;
      const xOf = (t: number) => ((t - start) / span) * width;
      const cursor = width / 2;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, height);

      ctx.save();
      ctx.translate(0, detailTop);
      // Time grid.
      const step = span > 120 ? 10 : span > 45 ? 5 : span > 18 ? 2 : 1;
      ctx.fillStyle = "rgba(255,255,255,0.10)";
      for (
        let t = Math.ceil(start / step) * step;
        t < start + span;
        t += step
      ) {
        const major = Math.round(t / step) % 5 === 0;
        ctx.fillRect(Math.round(xOf(t)), 0, 1, major ? detailHeight : 7);
      }
      // Zero line.
      ctx.fillStyle = "rgba(255,255,255,0.14)";
      ctx.fillRect(0, Math.floor(detailHeight / 2), width, 1);

      // Draw detail directly from the source bins at the display resolution.
      // A max per column preserves narrow attacks when several bins coincide.
      const from = Math.max(0, start);
      const to = Math.min(s.duration, start + span);
      const binsPerPixel = span * s.peaks.length / (s.duration * width * dpr);
      const mid = detailHeight / 2;
      ctx.beginPath();
      const first = Math.ceil(xOf(from) * dpr);
      const last = Math.floor(xOf(to) * dpr);
      const samples = s.peaks;
      for (let px = first; px < last; px++) {
        const index = Math.max(0, (start + px / (width * dpr) * span) * samples.length / s.duration);
        const i = Math.min(samples.length - 1, Math.floor(index));
        const next = samples[Math.min(i + 1, samples.length - 1)];
        let amplitude = samples[i] + (next - samples[i]) * (index - i);
        if (binsPerPixel >= 1) {
          for (let j = i; j < Math.min(samples.length, Math.ceil(index + binsPerPixel)); j++) {
            amplitude = Math.max(amplitude, samples[j]);
          }
        }
        const extent = Math.pow(amplitude / 255, 1.7) * (mid - 1);
        const x = (px + .5) / dpr;
        ctx.moveTo(x, mid - extent);
        ctx.lineTo(x, mid + extent);
      }
      ctx.strokeStyle = s.color;
      ctx.lineWidth = 1 / dpr;
      ctx.stroke();
      // Cues.
      for (const cue of s.cues) {
        if (cue < start || cue > start + span) continue;
        const x = Math.min(width - 1, xOf(cue));
        ctx.fillStyle = "#ffb020";
        ctx.fillRect(x, 0, 2, detailHeight);
        ctx.beginPath();
        ctx.moveTo(x - 4, 0);
        ctx.lineTo(x + 4, 0);
        ctx.lineTo(x, 6);
        ctx.fill();
      }

      // Playhead: a strong 2 px white line, readable at a distance.
      ctx.fillStyle = "rgba(0,0,0,0.7)";
      ctx.fillRect(cursor - 2.5, 0, 5, detailHeight);
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(cursor - 1, 0, 2, detailHeight);
      ctx.beginPath();
      ctx.moveTo(cursor - 6, 0);
      ctx.lineTo(cursor + 6, 0);
      ctx.lineTo(cursor, 8);
      ctx.fill();

      ctx.restore();
      const overviewTop = 0;
      const overviewX = (time: number) => (time / s.duration) * width;
      ctx.fillStyle = "#49515e";
      ctx.fillRect(0, overviewHeight, width, 1);
      ctx.drawImage(masters.played, 0, 0, masters.played.width, masters.played.height / 2, 0, overviewTop, width, overviewHeight);
      ctx.strokeStyle = "#a5b4c7";
      ctx.strokeRect(overviewX(from), overviewTop + .5, overviewX(to - from), overviewHeight - 1);
      ctx.fillStyle = "#ffb020";
      for (const cue of s.cues) {
        if (cue >= 0 && cue < s.duration) ctx.fillRect(overviewX(cue), overviewTop, 1, overviewHeight);
      }
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(Math.min(width - 2, overviewX(pos)), overviewTop, 2, overviewHeight);

      raf = requestAnimationFrame(draw);
    };
    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, [width, height, peaks, duration, color]);

  const empty = !peaks.length || duration <= 0;

  return (
    <div
      ref={wrapRef}
      className="relative w-full overflow-hidden border border-line"
      style={{ height, background: "var(--bg)" }}
    >
      {empty ? (
        <div
          className="hatch flex items-center justify-center gap-1.5 h-full"
          title="Waiting for waveform data from the deck source."
        >
          <AudioLines size={11} style={{ color: "var(--text-4)" }} />
          <span className="text-[11px] font-semibold uppercase tracking-[0.07em]" style={{ color: "var(--text-3)" }}>
            No analysis
          </span>
        </div>
      ) : (
        <>
          <canvas
            ref={canvasRef}
            role="img"
            aria-label="Scrolling waveform and full track overview"
            style={{ display: "block", width: "100%", height }}
          />

        </>
      )}
    </div>
  );
}

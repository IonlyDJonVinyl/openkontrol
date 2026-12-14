import { useEffect, useRef } from "react";

export type WaveformPreview =
  | { kind: "blue"; points: number[] }
  | { kind: "rgb"; points: [number, number, number, number][] }
  | { kind: "three_band"; points: [number, number, number][] };

export type GridBeat = [milliseconds: number, phase: number];

export type TrackAnalysis = {
  track: string; library: string; record: number; title: string; duration_seconds: number;
  waveform: WaveformPreview | null; grid: GridBeat[];
};

export type LiveAnalysis = {
  track: { id: string; deck: number; title: string; duration: number; position: number | null; grid_position: boolean };
  analysis: TrackAnalysis;
};

export function AnalysisWaveform({
  waveform, grid, duration, position, zoom = 1,
}: {
  waveform?: WaveformPreview | null;
  grid: GridBeat[];
  duration: number;
  position?: number | null;
  zoom?: number;
}) {
  const ref = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = ref.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    function paint() {
      if (!canvas || !context) return;
      const { width, height } = canvas.getBoundingClientRect();
      if (!width || !height) return;
      const ratio = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      context.scale(ratio, ratio);
      const axis = height * 0.47;
      const amplitude = axis * 0.88;
      const span = duration / Math.max(1, zoom);
      const from = Math.max(0, Math.min(duration - span, (position ?? 0) - span / 2));
      const screenX = (seconds: number) => (seconds - from) * width / span;
      const path = (points: number[], maximum: number, color: string) => {
        context.beginPath();
        const x = (index: number) => screenX(index * duration / Math.max(1, points.length - 1));
        const y = (index: number) => points[index] * amplitude / maximum;
        context.moveTo(x(0), axis);
        points.forEach((_, index) => context.lineTo(x(index), axis - y(index)));
        for (let index = points.length - 1; index >= 0; index--) {
          context.lineTo(x(index), axis + y(index));
        }
        context.closePath();
        context.fillStyle = color;
        context.fill();
      };

      if (waveform?.kind === "blue") {
        path(waveform.points, 255, "#52a4f6");
      } else if (waveform?.kind === "three_band") {
        const outline = waveform.points.map(([low, mid, high]) => low + mid + high);
        const maximum = Math.max(255, ...outline);
        path(outline, maximum, "#277ee2");
        path(waveform.points.map(([, mid, high]) => mid + high), maximum, "#efa43f");
        path(waveform.points.map(([, , high]) => high), maximum, "#edf5ff");
      } else if (waveform?.kind === "rgb") {
        const step = width * duration / (span * waveform.points.length);
        waveform.points.forEach(([peak, red, green, blue], index) => {
          const previous = waveform.points[Math.max(index - 1, 0)][0] * amplitude / 255;
          const next = peak * amplitude / 255;
          context.fillStyle = `rgb(${red} ${green} ${blue})`;
          const x = screenX(index * duration / waveform.points.length);
          if (x + step < 0 || x > width) return;
          context.beginPath();
          context.moveTo(x, axis - previous);
          context.lineTo(x + step + 0.5, axis - next);
          context.lineTo(x + step + 0.5, axis + next);
          context.lineTo(x, axis + previous);
          context.fill();
        });
      }

      context.fillStyle = "#37516a";
      context.fillRect(0, axis, width, 1);
      let last = -10;
      for (const [milliseconds, phase] of grid) {
        const x = screenX(milliseconds / 1000);
        if (phase !== 1 || x < 0 || x - last < 5 || x >= width) continue;
        context.fillStyle = "#7895b1";
        context.fillRect(Math.floor(x), height - 10, 1, 10);
        last = x;
      }
      if (position != null) {
        context.fillStyle = "#f4f8ff";
        context.fillRect(Math.min(width - 1, screenX(position)), 0, 1, height);
      }
    }
    const observer = new ResizeObserver(paint);
    observer.observe(canvas);
    paint();
    return () => observer.disconnect();
  }, [waveform, grid, duration, position, zoom]);

  return <canvas ref={ref} className="pointer-events-none absolute inset-0 h-full w-full"
    aria-label={waveform ? "Imported waveform" : "Imported beat grid"} />;
}

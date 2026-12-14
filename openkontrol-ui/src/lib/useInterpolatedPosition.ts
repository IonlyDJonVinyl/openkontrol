import { useEffect, useRef, useState } from "react";

/**
 * Smooths a playhead position that only updates on network events into a
 * value the time readout can render a few times per second.
 *
 * The waveform does its own 60 fps extrapolation directly on the canvas, so
 * this hook deliberately ticks at 4 Hz: re-rendering an entire deck row 60
 * times a second would spend React time for no visible benefit.
 */
export function useInterpolatedPosition(
  serverPosition: number,
  playing: boolean,
): number {
  const base = useRef({ pos: serverPosition, t: performance.now() });
  const [, tick] = useState(0);

  useEffect(() => {
    base.current = { pos: serverPosition, t: performance.now() };
  }, [serverPosition, playing]);

  useEffect(() => {
    if (!playing) return;
    const id = setInterval(() => tick((n) => n + 1), 250);
    return () => clearInterval(id);
  }, [playing]);

  if (!playing) return serverPosition;
  return base.current.pos + Math.min(0.85, (performance.now() - base.current.t) / 1000);
}

import { useEffect, useRef, useState } from "react";

/**
 * Eases a displayed number toward its true value so readouts settle instead of
 * snapping between samples.
 *
 * Correctness guard: this always converges to the exact incoming value and
 * snaps outright on large jumps (a track change, or a deck going from silence
 * to tempo). It smooths the last fraction of a BPM, never a meaningful
 * difference - a readout an engineer beat-matches against must not lie, so the
 * tolerance is deliberately tighter than the 2dp actually displayed.
 */
export function useSmoothed(target: number, { snapOver = 4, epsilon = 0.002 } = {}) {
  const [shown, setShown] = useState(target);
  const raf = useRef<number | null>(null);
  const current = useRef(target);

  useEffect(() => {
    // Big change: jump. Easing across it would show a long sweep of values
    // that were never real.
    if (Math.abs(target - current.current) > snapOver) {
      current.current = target;
      setShown(target);
      return;
    }

    const step = () => {
      const delta = target - current.current;
      if (Math.abs(delta) < epsilon) {
        current.current = target;
        setShown(target);
        raf.current = null;
        return;
      }
      current.current += delta * 0.28;
      setShown(current.current);
      raf.current = requestAnimationFrame(step);
    };

    if (raf.current == null) raf.current = requestAnimationFrame(step);
    return () => {
      if (raf.current != null) {
        cancelAnimationFrame(raf.current);
        raf.current = null;
      }
    };
  }, [target, snapOver, epsilon]);

  return shown;
}

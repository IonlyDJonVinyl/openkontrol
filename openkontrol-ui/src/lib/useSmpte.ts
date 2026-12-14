import { useEffect, useState } from "react";
import {
  isDesktop,
  smpteDevices,
  smpteStart,
  smpteStatus,
  smpteStop,
} from "./api";
import { useStore } from "../stores/useStore";

export const FRAME_RATES = ["24", "25", "29.97", "29.97 DF", "30"] as const;
export type FrameRate = (typeof FRAME_RATES)[number];

/**
 * Shared SMPTE LTC transport control. Starting LTC puts a real signal on an
 * audio device, so this is always an explicit, user-driven action.
 */
export function useSmpteControls() {
  const smpte = useStore((s) => s.smpte);
  const setSmpte = useStore((s) => s.setSmpte);
  const [devices, setDevices] = useState<string[]>([]);
  const [device, setDevice] = useState("");
  const [frameRate, setFrameRate] = useState<FrameRate>("25");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isDesktop) return;
    smpteDevices()
      .then(setDevices)
      .catch((reason) => setError(String(reason)));
  }, []);

  useEffect(() => {
    if (smpte?.running && smpte.frame_rate) {
      const rate = FRAME_RATES.find((r) => r === smpte.frame_rate);
      if (rate) setFrameRate(rate);
    }
  }, [smpte?.running, smpte?.frame_rate]);

  const running = smpte?.running ?? false;

  async function start() {
    setBusy(true);
    setError(null);
    try {
      setSmpte(await smpteStart(device || null, frameRate));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function stop() {
    setBusy(true);
    setError(null);
    try {
      await smpteStop();
      setSmpte(await smpteStatus());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return {
    smpte,
    running,
    devices,
    device,
    setDevice,
    frameRate,
    setFrameRate,
    busy,
    error,
    start,
    stop,
    isDesktop,
  };
}

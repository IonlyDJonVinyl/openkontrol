import { invoke } from "@tauri-apps/api/tauri";
import { useEffect, useState } from "react";
import { isDesktop } from "../../lib/api";
import { useStore } from "../../stores/useStore";
import { Button } from "../ui/Button";

interface RecordedEvent {
  timestamp: string;
  event: { type: string };
}

interface CaptureStatus {
  active: boolean;
  events: number;
  missed_events: number;
  size_limit_reached: boolean;
}

export default function ShowView() {
  const show = useStore((s) => s.show);
  const setShow = useStore((s) => s.setShow);
  const [files, setFiles] = useState<string[]>([]);
  const [selected, setSelected] = useState("");
  const [captureStatus, setCaptureStatus] = useState<CaptureStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [events, setEvents] = useState<RecordedEvent[]>([]);
  const [playing, setPlaying] = useState(false);
  const [index, setIndex] = useState(0);

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    let timer: number;
    void invoke<string[]>("recording_list").then((items) => {
      if (!active) return;
      setFiles(items);
      setSelected(items[0] ?? "");
    }).catch((error) => { if (active) setMessage(String(error)); });
    async function refresh() {
      try {
        const status = await invoke<CaptureStatus>("recording_status");
        if (active) setCaptureStatus(status);
      } catch {
        if (active) setCaptureStatus(null);
      } finally {
        if (active) timer = window.setTimeout(refresh, 700);
      }
    }
    void refresh();
    return () => { active = false; window.clearTimeout(timer); };
  }, []);

  useEffect(() => {
    if (!playing || events.length === 0) return;
    const start = performance.now();
    const origin = Date.parse(events[0].timestamp);
    let cursor = 0;
    let timer: number;
    function tick() {
      const elapsed = performance.now() - start;
      while (cursor < events.length && Date.parse(events[cursor].timestamp) - origin <= elapsed) {
        cursor++;
      }
      setIndex(cursor);
      if (cursor >= events.length) setPlaying(false);
      else timer = window.setTimeout(tick, Math.max(4, Math.min(500, Date.parse(events[cursor].timestamp) - origin - elapsed)));
    }
    tick();
    return () => window.clearTimeout(timer);
  }, [playing, events]);

  async function setArmed(armed: boolean) {
    if (armed && !window.confirm("Arm the show and allow configured outputs?")) return;
    try {
      setShow(await invoke("show_arm", { armed }));
    } catch (error) {
      setMessage(String(error));
    }
  }

  async function capture() {
    setBusy(true);
    setMessage("");
    try {
      const current = await invoke<CaptureStatus>("recording_status");
      if (current.active || current.events > 0) {
        const saved = await invoke<{ filename: string; status: CaptureStatus }>("recording_save");
        setFiles((items) => [saved.filename, ...items]);
        setSelected(saved.filename);
        setMessage(saved.status.missed_events
          ? `Recording saved with ${saved.status.missed_events} missing events. Rehearsal is unavailable for this recording.`
          : saved.status.size_limit_reached ? "Recording saved through the size limit." : "Recording saved.");
      } else {
        await invoke("recording_start");
      }
    } catch (error) {
      setMessage(String(error));
    } finally {
      setCaptureStatus(await invoke<CaptureStatus>("recording_status").catch(() => null));
      setBusy(false);
    }
  }

  async function rehearse() {
    setBusy(true);
    setMessage("");
    try {
      const stored = await invoke<RecordedEvent[]>("recording_read", { filename: selected });
      setIndex(0);
      setEvents(stored);
      setPlaying(stored.length > 0);
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="p-5 space-y-5 max-w-3xl text-white" aria-label="Show rehearsal">
      {isDesktop && (
        <div className="border border-line bg-[#10141d] p-4 space-y-3">
          <h2 className="text-lg font-bold">Show arming</h2>
          <p role="status" className={show?.armed ? "text-[#73ed9f]" : "text-[#ffcc66]"}>
            {show ? (show.required ? (show.restore_blocked ? "Deployment recovery required · outputs blocked" : show.handover ? "Handover in progress · outputs blocked" : show.armed ? "Armed" : "Disarmed · outputs blocked") : "Arming bypassed by configuration") : "Arming status unavailable"}
          </p>
          {show?.required && <Button disabled={show.handover || show.restore_blocked} onClick={() => void setArmed(!show.armed)}>{show.armed ? "Disarm show" : "Arm show"}</Button>}
        </div>
      )}
      <div className="border border-line bg-[#10141d] p-4 space-y-3">
        <h2 className="text-lg font-bold">Capture live events</h2>
        <Button disabled={!isDesktop || busy || !captureStatus} onClick={() => void capture()}>
          {captureStatus?.active ? "Stop and save" : captureStatus?.events ? "Save recording" : "Start recording"}
        </Button>
        {captureStatus?.active && <p role="status">{captureStatus.events} events recorded</p>}
        {!!captureStatus?.missed_events && <p role="alert" className="text-[#ffcc66]">
          Recording missed {captureStatus.missed_events} events and cannot be rehearsed.
        </p>}
        {captureStatus?.size_limit_reached && <p role="status">Recording stopped at the size limit. Save the captured events.</p>}
      </div>
      <div className="border border-line bg-[#10141d] p-4 space-y-3">
        <h2 className="text-lg font-bold">Rehearsal</h2>
        <p className="text-[#c7d3e6]">Playback runs inside this screen. Show outputs are isolated.</p>
        <label className="block">
          Recording
          <select aria-label="Saved recording" className="field mt-1 w-full" value={selected} disabled={playing || busy} onChange={(e) => setSelected(e.target.value)}>
            {!files.length && <option value="">No saved recordings</option>}
            {files.map((file) => <option key={file} value={file}>{file}</option>)}
          </select>
        </label>
        <div className="flex flex-wrap items-center gap-3">
          <Button disabled={!selected || busy || playing} onClick={() => void rehearse()}>Play recording</Button>
          <Button disabled={!playing} onClick={() => setPlaying(false)}>Stop playback</Button>
          <output>{index} / {events.length} events</output>
        </div>
        {index > 0 && <p className="mono">{events[index - 1]?.event.type}</p>}
      </div>
      {message && <p role="status">{message}</p>}
      {!isDesktop && <p>Recording and rehearsal are available in the Windows app.</p>}
    </section>
  );
}

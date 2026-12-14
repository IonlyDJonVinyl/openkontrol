import { invoke } from "@tauri-apps/api/tauri";
import { useEffect, useState as useProbeState } from "react";
import { isDesktop as isProbeDesktop } from "../../lib/api";
import type { ReactNode } from "react";
import { AudioLines, Cable, Radio, Send, Waypoints } from "lucide-react";
import { useStore } from "../../stores/useStore";
import { useSmpteControls, FRAME_RATES } from "../../lib/useSmpte";
import { Panel } from "../ui/Panel";
import { Badge, StatusDot, type Tone } from "../ui/Badge";
import { Button } from "../ui/Button";
import { Segmented } from "../ui/Segmented";
import { SegDisplay } from "../ui/SegDisplay";

function routeTone(configured: boolean, active: boolean): Tone {
  if (!configured) return "neutral";
  return active ? "ok" : "warn";
}

function OscVerification() {
  const [endpoint, setEndpoint] = useProbeState("127.0.0.1:9000");
  const [result, setResult] = useProbeState("");
  const [busy, setBusy] = useProbeState(false);
  if (!isProbeDesktop) return null;

  async function verify() {
    setBusy(true);
    setResult("");
    try {
      const reply = await invoke<{ endpoint: string; round_trip_ms: number }>("osc_verify_receiver", { endpoint });
      setResult(`${reply.endpoint} acknowledged the probe · ${reply.round_trip_ms} ms`);
    } catch (error) {
      setResult(String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Panel title="Verify OSC receiver">
      <div className="p-4 space-y-3">
        <label className="block">Receiver endpoint<input className="field mt-1 w-full" disabled={busy}
          value={endpoint} onChange={(event) => { setEndpoint(event.target.value); setResult(""); }} /></label>
        <p className="text-sm">For receivers that implement the OpenKontrol acknowledgement probe.</p>
        <Button disabled={busy || !endpoint.trim()} onClick={() => void verify()}>{busy ? "Waiting for receiver" : "Send verification probe"}</Button>
        {result && <p role="status">{result}</p>}
      </div>
    </Panel>
  );
}

function OscHandover() {
  const show = useStore((s) => s.show);
  const [primary, setPrimary] = useProbeState("");
  const [busy, setBusy] = useProbeState(false);
  const [result, setResult] = useProbeState("");
  if (!isProbeDesktop) return null;
  async function switchReceiver() {
    if (!window.confirm("Request stop on the primary, verify both receivers and select the approved reserve?")) return;
    setBusy(true);
    setResult("");
    try {
      const reserve = await invoke<string>("osc_switch_to_reserve", { primary });
      setResult(`Reserve selected at ${reserve}. The show remains disarmed. After rearming, the reserve waits for a new pause-to-play transition.`);
    } catch (error) {
      setResult(String(error));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Panel title="OSC receiver handover">
      <div className="p-4 space-y-3">
        <p>Disarm first. Both receivers must report their transport state. If the primary cannot confirm stop, check it directly and retry.</p>
        <label className="block">Configured primary endpoint<input className="field mt-1 w-full" disabled={busy}
          value={primary} onChange={(event) => { setPrimary(event.target.value); setResult(""); }} /></label>
        <Button disabled={busy || !primary.trim() || show?.armed} onClick={() => void switchReceiver()}>
          {busy ? "Verifying receivers" : "Switch to approved reserve"}
        </Button>
        {result && <p role="status">{result}</p>}
      </div>
    </Panel>
  );
}

function ResolumeFeedback() {
  const [endpoint, setEndpoint] = useProbeState("127.0.0.1:8080");
  const [layerId, setLayerId] = useProbeState("");
  const [expectedClipId, setExpectedClipId] = useProbeState("");
  const [observation, setObservation] = useProbeState<{ matches: boolean; checkedAt: number } | null>(null);
  const [fault, setFault] = useProbeState("");
  const [watching, setWatching] = useProbeState(false);
  const [singleCheck, setSingleCheck] = useProbeState(false);
  const [busy, setBusy] = useProbeState(false);
  const locked = watching || singleCheck;
  const valid = Boolean(endpoint.trim() && /^[1-9][0-9]*$/.test(layerId) && /^[1-9][0-9]*$/.test(expectedClipId));

  useEffect(() => {
    if (!isProbeDesktop || (!watching && !singleCheck)) return;
    let active = true;
    let timer: number | undefined;
    let delay = 1000;

    async function poll() {
      if (!active) return;
      setBusy(true);
      try {
        const reply = await invoke<{ matches: boolean }>("resolume_observe_clip", { endpoint, layerId, expectedClipId });
        if (!active) return;
        setObservation({ matches: reply.matches, checkedAt: Date.now() });
        setFault("");
        delay = 1000;
      } catch (error) {
        if (!active) return;
        setObservation(null);
        setFault(String(error));
        delay = Math.min(delay * 2, 8000);
      } finally {
        if (active) {
          setBusy(false);
          if (watching) timer = window.setTimeout(() => void poll(), delay);
          else setSingleCheck(false);
        }
      }
    }
    void poll();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [watching, singleCheck, endpoint, layerId, expectedClipId]);

  if (!isProbeDesktop) return null;

  function clearObservation() {
    setObservation(null);
    setFault("");
  }
  function toggleWatch() {
    clearObservation();
    setBusy(false);
    setWatching(!watching);
  }

  return (
    <Panel title="Resolume clip status">
      <div className="p-4 space-y-3">
        <label className="block">Resolume Webserver<input className="field mt-1 w-full" disabled={locked} value={endpoint} onChange={(event) => { setEndpoint(event.target.value); clearObservation(); }} /></label>
        <label className="block">Layer ID<input className="field mt-1 w-full" inputMode="numeric" disabled={locked} value={layerId} onChange={(event) => { setLayerId(event.target.value); clearObservation(); }} /></label>
        <label className="block">Expected clip ID<input className="field mt-1 w-full" inputMode="numeric" disabled={locked} value={expectedClipId} onChange={(event) => { setExpectedClipId(event.target.value); clearObservation(); }} /></label>
        <div className="flex gap-2 flex-wrap">
          <Button disabled={locked || !valid} onClick={() => { clearObservation(); setSingleCheck(true); }}>Check active clip</Button>
          <Button variant="outline" disabled={singleCheck || !valid} onClick={toggleWatch}>{watching ? "Stop monitoring" : "Monitor active clip"}</Button>
        </div>
        {busy && <p role="status">Reading Resolume status</p>}
        {observation && (
          <p role="status">
            {observation.matches ? `Resolume reports that clip ${expectedClipId} is active.` : "Resolume reports a different active clip."}
            {" Observed at "}{new Date(observation.checkedAt).toLocaleTimeString()}.
          </p>
        )}
        {fault && <p role="status" className="text-[#ffcc66]">{fault}{watching && " Retrying. Current clip status is unknown."}</p>}
      </div>
    </Panel>
  );
}

export default function OutputsView() {
  const outputs = useStore((s) => s.outputs);
  const {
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
  } = useSmpteControls();

  const show = useStore((s) => s.show);
  const disarmed = Boolean(show?.required && !show.armed);
  const osc = outputs?.osc_runtime;
  let oscStatus = "runtime status unavailable";
  if (osc?.last_error) oscStatus = osc.last_error;
  else if (osc?.bound && osc.datagrams_sent > 0) oscStatus = `${osc.datagrams_sent} sent · receiver unverified`;
  else if (osc?.bound && osc.destinations > 0) oscStatus = "ready to send";
  else if (osc?.bound) oscStatus = "no destinations";
  else if (osc) oscStatus = "sender offline";
  const oscActive = outputs?.osc.active ?? false;
  const midi = outputs?.midi_runtime;
  const midiActive = outputs?.midi.active ?? false;
  const wsActive = useStore((s) => s.wsConnected);

  return (
    <div className="p-4 xl:p-5 grid gap-4 xl:grid-cols-[minmax(0,1.1fr)_minmax(0,0.9fr)] items-start">
      <Panel
        title={smpte?.studio ? "Graph Studio LTC" : smpte?.simulator_deck ? `Simulator deck ${smpte.simulator_deck} LTC` : smpte?.native_deck ? `Native deck ${smpte.native_deck} LTC` : "Free-running SMPTE LTC"}
        actions={
          <Badge tone={running ? "ok" : "neutral"} dot pulse={running}>
            {running ? (smpte?.signal_active === false ? (disarmed ? "Muted · show disarmed" : "Waiting for position") : "Generating · unverified") : "Stopped"}
          </Badge>
        }
      >
        <div className="p-4 space-y-4">
          {smpte?.audio && (
            <div className="border border-line p-3 text-sm space-y-1">
              <p className="font-semibold">{smpte.audio.mode} · {smpte.audio.sample_rate_hz} Hz · {smpte.audio.sample_format} · {smpte.audio.channels} channels</p>
              <p>Buffer: {smpte.audio.buffer}. The encoder sends identical LTC on every channel.</p>
              {!smpte.audio.receiver_verified && <p className="text-[#ffcc66]">Output unverified. Confirm continuous frames at an independent decoder before relying on this device.</p>}
            </div>
          )}
          <div className="well px-5 py-5 grid place-items-center relative overflow-hidden">
            <div
              className="absolute inset-0 opacity-[0.35]"
              style={{
                background:
                  "radial-gradient(ellipse at 50% 120%, rgba(46,144,250,0.18), transparent 65%)",
              }}
            />
            <SegDisplay
              value={smpte?.timecode ?? "00:00:00:00"}
              tone={running && smpte?.signal_active !== false ? "green" : "faint"}
              height={38}
            />
            <div className="mt-3 flex items-center gap-2">
              <StatusDot tone={running ? "ok" : "neutral"} pulse={running} />
              <span className="label" style={{ color: "var(--text-3)" }}>
                {running
                  ? `${smpte?.frame_rate ?? "—"} fps · ${smpte?.device ?? "default output"}`
                  : "generator idle"}
              </span>
            </div>
          </div>

          {smpte?.studio ? <a className="studio-legacy-link" href="#studio/routes">Manage in Graph Studio</a> : <>
          <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_auto]">
            <label className="flex flex-col gap-1.5">
              <span className="label">Audio output</span>
              <select
                className="field w-full"
                value={device}
                onChange={(e) => setDevice(e.target.value)}
                disabled={running || busy || !isDesktop}
              >
                <option value="">System default</option>
                {devices.map((d) => (
                  <option key={d} value={d}>
                    {d}
                  </option>
                ))}
              </select>
            </label>
            <div className="flex flex-col gap-1.5">
              <span className="label">Frame rate</span>
              <Segmented
                value={frameRate}
                options={FRAME_RATES}
                onChange={setFrameRate}
                disabled={running || busy || !isDesktop}
                label="Frame rate"
              />
            </div>
          </div>

          <div className="flex items-center gap-2">
            <Button
              variant={running ? "danger" : "primary"}
              onClick={running ? stop : start}
              disabled={busy || !isDesktop || !smpte}
            >
              {running ? "Stop LTC" : "Start LTC"}
            </Button>
            <span className="text-[12px] text-[var(--text-3)]">
              {isDesktop
                ? "Drives the selected audio device. Never starts on its own."
                : "Available in the desktop app."}
            </span>
          </div>

          </>}
          {error && (
            <div
              className="text-[11px] rounded-md px-3 py-2 border"
              style={{
                color: "#fca5a5",
                background: "var(--err-dim)",
                borderColor: "rgba(239,68,68,0.3)",
              }}
            >
              {error}
            </div>
          )}
        </div>
      </Panel>

      <div className="flex flex-col gap-4">
        <Panel title="Transport diagnostics" actions={<Send size={13} className="text-faint" />}>
          <div className="px-3 py-2"><a className="studio-legacy-link" href="#studio/routes">Open active routes in Graph Studio</a></div>
          <div className="divide-y divide-line">
            <Route
              icon={<Radio size={15} />}
              name="Deck OSC"
              endpoint={outputs?.osc.endpoint ?? "udp/9000"}
              description="Deck transport sender status."
              configured={outputs?.osc.configured ?? false}
              active={oscActive}
              statusText={disarmed ? "show disarmed" : oscStatus}
            />
            <Route
              icon={<Waypoints size={15} />}
              name="MIDI beat notes"
              endpoint={outputs?.midi.endpoint ?? "auto"}
              description="Deck beat-note port status."
              configured={outputs?.midi.configured ?? false}
              active={midiActive}
              statusText={disarmed ? "show disarmed" : midi?.last_error ?? (midi?.connected ? `${midi.messages_sent} messages sent` : midi ? "port closed" : "runtime status unavailable")}
            />
            <Route
              icon={<Cable size={15} />}
              name="WebSocket"
              endpoint={outputs?.websocket.endpoint ?? "ws/8081"}
              description="Full SystemEvent stream for this UI and any external client."
              configured={outputs?.websocket.configured ?? wsActive}
              active={wsActive}
              statusText={wsActive ? "stream connected" : "stream disconnected"}
            />
          </div>
        </Panel>

        <Panel title="Signal path" actions={<AudioLines size={13} className="text-faint" />}>
          <div className="p-4 text-[12.5px] leading-relaxed text-[var(--text-2)] space-y-2">
            <p>
              Show-critical outputs run in the Rust engine. Graph Studio controls the installed routes.
            </p>
            <p className="text-faint">
              The active indicator reflects recent local transmission or a connected event stream.
            </p>
          </div>
        </Panel>
      </div>
      <OscVerification />
      <OscHandover />
      <ResolumeFeedback />
      {!!osc?.startup_failover?.length && (
        <Panel title="OSC startup selection">
          <ul className="p-4 space-y-2">{osc.startup_failover.map((reason, index) => <li key={index}>{reason}</li>)}</ul>
        </Panel>
      )}
    </div>
  );
}

function Route({
  icon,
  name,
  endpoint,
  description,
  configured,
  active,
  statusText,
}: {
  icon: ReactNode;
  name: string;
  endpoint: string;
  description: string;
  configured: boolean;
  active: boolean;
  statusText: string;
}) {
  return (
    <div className="flex items-start gap-3 px-4 py-3">
      <div
        className="grid place-items-center w-8 h-8 rounded-md border border-line shrink-0"
        style={{ background: "var(--raised)", color: "var(--text-2)" }}
      >
        {icon}
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="text-[13.5px] font-semibold text-white">{name}</span>
          <span className="mono text-[11px] text-[var(--text-3)]">{endpoint}</span>
          <span className="ml-auto flex items-center gap-1.5">
            <StatusDot tone={routeTone(configured, active)} pulse={active} />
            <span className="text-[11px] font-semibold uppercase tracking-[0.05em] text-[var(--text-2)]">
              {statusText}
            </span>
          </span>
        </div>
        <p className="text-[12px] text-[var(--text-2)] mt-1 leading-relaxed">{description}</p>
      </div>
    </div>
  );
}

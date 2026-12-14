import { Cable, Radio } from "lucide-react";
import { formatModel, useStore } from "../../stores/useStore";
import { useSmpteControls } from "../../lib/useSmpte";
import { Panel, Row, Val } from "../ui/Panel";
import { Badge, StatusDot, type Tone } from "../ui/Badge";
import { Button } from "../ui/Button";
import { Segmented } from "../ui/Segmented";
import { SegDisplay } from "../ui/SegDisplay";
import { FRAME_RATES } from "../../lib/useSmpte";

function routeTone(configured: boolean, active: boolean): Tone {
  if (!configured) return "neutral";
  return active ? "ok" : "warn";
}

function routeLabel(configured: boolean, active: boolean): string {
  if (!configured) return "off";
  return active ? "sending" : "not sending";
}

export default function RightDock() {
  const outputs = useStore((s) => s.outputs);
  const devices = useStore((s) => s.devices);
  const decks = useStore((s) => s.deckStates);
  const smpteControls = useSmpteControls();
  const {
    smpte,
    running,
    devices: audioDevices,
    device,
    setDevice,
    frameRate,
    setFrameRate,
    busy,
    error,
    start,
    stop,
    isDesktop,
  } = smpteControls;

  const players = devices
    .filter((d) => d.connected && d.player_number != null && d.player_number >= 1 && d.player_number <= 6)
    .sort((a, b) => (a.player_number ?? 99) - (b.player_number ?? 99));

  return (
    <aside className="flex flex-col gap-4">
      <Panel
        title="SMPTE LTC"
        actions={
          <Badge tone={running ? "ok" : "neutral"} dot pulse={running}>
            {running ? "Sending" : "Stopped"}
          </Badge>
        }
      >
        <div className="p-3 space-y-3">
          <div className="well px-3 py-2.5 grid place-items-center">
            <SegDisplay
              value={smpte?.timecode ?? "00:00:00:00"}
              tone={running ? "green" : "faint"}
              height={30}
            />
          </div>

          <select
            className="field w-full"
            value={device}
            onChange={(e) => setDevice(e.target.value)}
            disabled={running || busy || !isDesktop}
            aria-label="LTC audio output"
          >
            <option value="">System default</option>
            {audioDevices.map((d) => (
              <option key={d} value={d}>
                {d}
              </option>
            ))}
          </select>

          <div className="flex items-center gap-2">
            <Segmented
              value={frameRate}
              options={FRAME_RATES}
              onChange={setFrameRate}
              disabled={running || busy || !isDesktop}
              label="Frame rate"
            />
            <Button
              variant={running ? "danger" : "primary"}
              size="sm"
              className="ml-auto"
              onClick={running ? stop : start}
              disabled={busy || !isDesktop || !smpte}
            >
              {running ? "Stop" : "Start"}
            </Button>
          </div>

          <p className="text-[11.5px] text-lo leading-relaxed">
            {error
              ? <span style={{ color: "var(--err)" }}>{error}</span>
              : running
                ? `${smpte?.frame_rate ?? "—"} fps → ${smpte?.device ?? "default output"}`
                : isDesktop
                  ? "Pick an output and frame rate, then start."
                  : "LTC transport is available in the desktop app."}
          </p>
        </div>
      </Panel>

      <Panel title="Outputs" actions={<Cable size={15} className="text-[var(--text-3)]" />}>
        <div className="py-1">
          <Row label="OSC" title={outputs?.osc.endpoint}>
            <StatusDot tone={routeTone(outputs?.osc.configured ?? false, outputs?.osc.active ?? false)} />
            <Val tone={outputs?.osc.active ? "mid" : "faint"}>
              {outputs?.osc.active ? outputs.osc.endpoint : routeLabel(outputs?.osc.configured ?? false, false)}
            </Val>
          </Row>
          <Row label="MIDI" title="MIDI output is not wired to a port yet">
            <StatusDot tone={routeTone(outputs?.midi.configured ?? false, outputs?.midi.active ?? false)} />
            <Val tone="faint">stub</Val>
          </Row>
          <Row label="WebSocket" title={outputs?.websocket.endpoint}>
            <StatusDot tone={outputs?.websocket.configured ? "ok" : "neutral"} pulse={outputs?.websocket.configured} />
            <Val tone="mid">{outputs?.websocket.endpoint ?? "—"}</Val>
          </Row>
        </div>
      </Panel>

      <Panel title="Pro DJ Link" actions={<Radio size={15} className="text-[var(--text-3)]" />}>
        <div className="py-1">
          {players.length === 0 ? (
            <div className="px-4 py-5 text-center">
              <div className="label" style={{ color: "var(--text-3)" }}>
                No players
              </div>
              <p className="text-[11.5px] text-lo mt-1.5">
                Waiting for a CDJ on the network.
              </p>
            </div>
          ) : (
            players.map((d) => {
              const player = d.player_number!;
              const deck = decks.get(player);
              const pps = deck?.packets_per_sec;
              const jitter = deck?.jitter_ms;
              const tone: Tone =
                pps == null ? "neutral" : pps < 2 ? "err" : (jitter ?? 0) > 25 ? "warn" : "ok";
              return (
                <div
                  key={d.id}
                  className="flex items-center gap-2.5 px-4 py-1.5 min-h-[28px]"
                  title={`${d.device_name} · ${d.ip} · firmware ${d.firmware_version}`}
                >
                  <span
                    className="mono text-[12.5px] font-bold w-3.5"
                    style={{ color: deck?.on_air ? "var(--onair)" : "var(--text)" }}
                  >
                    {player}
                  </span>
                  <div className="min-w-0">
                    <div className="text-[12px] text-[var(--text-2)] truncate">{formatModel(d.model)}</div>
                    <div className="text-[10.5px] text-[var(--text-3)] truncate">{d.ip}</div>
                  </div>
                  <div className="ml-auto flex items-center gap-1.5">
                    <span className="mono text-[10.5px] text-[var(--text-3)]">
                      {jitter != null ? `${jitter.toFixed(1)}ms` : "—"}
                    </span>
                    <StatusDot tone={tone} pulse={tone === "ok"} />
                  </div>
                </div>
              );
            })
          )}
        </div>
      </Panel>
    </aside>
  );
}

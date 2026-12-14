import { useBridgeIssues } from "../../lib/useBridgeIssues";
import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/tauri";
import { isDesktop } from "../../lib/api";
import { Activity, Gauge, MonitorSpeaker, Timer } from "lucide-react";
import { formatModel, selectTiming, useStore } from "../../stores/useStore";
import { uptime, deckColor } from "../../lib/format";
import { useSmoothed } from "../../lib/useSmoothed";
import { Panel, Group, Row, Val } from "../ui/Panel";
import { StatusDot } from "../ui/Badge";
import { EmptyState } from "../ui/EmptyState";

export default function DiagnosticsView() {
  const issues = useBridgeIssues();
  const [adapters, setAdapters] = useState<{ name: string; address: string; link_local: boolean }[] | null>(null);

  useEffect(() => {
    if (!isDesktop) return;
    let current = true;
    async function refresh() {
      const result = await invoke<{ name: string; address: string; link_local: boolean }[]>("bridge_adapters").catch(() => null);
      if (current) setAdapters(result);
    }
    void refresh();
    const timer = window.setInterval(() => void refresh(), 2500);
    return () => { current = false; window.clearInterval(timer); };
  }, []);
  const devices = useStore((s) => s.devices);
  const deckStates = useStore((s) => s.deckStates);
  const playerTiming = useStore((s) => s.playerTiming);
  const ws = useStore((s) => s.wsConnected);
  const latency = useStore((s) => s.restLatencyMs);
  const skipped = useStore((s) => s.skippedDeliveries);
  const rate = useStore((s) => s.eventsPerSec);
  const startedAt = useStore((s) => s.startedAt);

  const timing = useMemo(
    () => selectTiming({ deckStates, playerTiming, timing: null }),
    [deckStates, playerTiming],
  );
  const bpm = useSmoothed(timing?.master_bpm ?? 0);

  const sorted = useMemo(
    () =>
      [...devices]
        .filter((d) => d.player_number != null)
        .sort((a, b) => (a.player_number ?? 99) - (b.player_number ?? 99)),
    [devices],
  );

  return (
    <div className="p-4 xl:p-5 grid gap-4 xl:grid-cols-2 items-start">
      {issues.length > 0 && (
        <section className="border border-line p-4 xl:col-span-2" aria-label="Bridge issues">
          <h2 className="text-lg font-bold">Bridge issues</h2>
          <p className="mt-2">If another OpenKontrol window or daemon is running, close the duplicate before using this bridge.</p>
          <dl className="mt-3 space-y-2">
            {issues.map(([source, reason]) => (
              <div key={source}>
                <dt className="font-semibold text-[var(--warn)]">{source}</dt>
                <dd className="break-words">{reason}</dd>
              </div>
            ))}
          </dl>
        </section>
      )}
      {isDesktop && (
        <Panel title="IPv4 adapters">
          {adapters?.map((adapter) => (
            <Row key={`${adapter.name}-${adapter.address}`} label={adapter.name}>
              <Val tone="mid">{adapter.address}{adapter.link_local ? " · link-local" : ""}</Val>
            </Row>
          ))}
          {!adapters?.length && <p className="p-4">{adapters ? "No IPv4 adapters detected" : "Adapter inventory unavailable"}</p>}
        </Panel>
      )}
      <Panel
        title="Transport"
        actions={
          <span className="flex items-center gap-1.5">
            <StatusDot tone={ws ? "ok" : "err"} pulse={ws} />
            <span className="label" style={{ color: ws ? "var(--text-2)" : "var(--err)" }}>
              {ws ? "stream connected" : "stream down"}
            </span>
          </span>
        }
      >
        <div className="py-1">
          <Group label="Event stream" />
          <Row label="WebSocket">
            <StatusDot tone={ws ? "ok" : "err"} pulse={ws} />
            <Val tone={ws ? "ok" : "err"}>{ws ? "connected" : "down"}</Val>
          </Row>
          <Row label="Event rate" title="SystemEvents received over the WebSocket per second">
            <Val tone="mid">{rate != null ? `${rate.toFixed(0)} /s` : "—"}</Val>
          </Row>
          <Row label="Skipped event deliveries" title="Total deliveries skipped across backend subscribers since startup">
            <Val tone={skipped == null ? "faint" : skipped > 0 ? "warn" : "mid"}>
              {skipped == null ? "—" : skipped.toLocaleString()}
            </Val>
          </Row>
          <Row label="API latency" title="Round-trip of the local REST poll">
            <Val tone={latency == null ? "faint" : latency > 100 ? "warn" : "mid"}>
              {latency != null ? `${latency.toFixed(0)} ms` : "—"}
            </Val>
          </Row>
          <Row label="Uptime">
            <Val tone="mid">{uptime(Date.now() - startedAt)}</Val>
          </Row>
        </div>
      </Panel>

      <Panel title="Clock" actions={<Timer size={13} className="text-faint" />}>
        <div className="px-4 pt-3 pb-2">
          <div className="flex items-baseline gap-2">
            <span
              className="mono text-[32px] font-bold leading-none tracking-[-0.03em]"
              style={{ color: timing?.master_bpm ? "var(--text)" : "var(--text-4)" }}
            >
              {timing?.master_bpm ? bpm.toFixed(2) : "—"}
            </span>
            <span className="label">master BPM</span>
          </div>
          <div className="text-[12px] text-[var(--text-2)] mt-1">
            {timing?.master_player != null
              ? `Tempo from deck ${timing.master_player}`
              : "No player acting as tempo master"}
          </div>
        </div>
        <div className="py-1">
          <Group label="Beat" />
          <Row label="Bar / beat">
            <Val tone={timing ? "hi" : "faint"}>
              {timing ? `${timing.current_bar} . ${timing.current_beat}` : "—"}
            </Val>
          </Row>
          <Row label="Phase">
            <Val tone="mid">
              {timing ? `${(timing.current_phase * 100).toFixed(0)}%` : "—"}
            </Val>
          </Row>
          <Row label="Quality">
            <StatusDot
              tone={
                timing?.clock_quality === "good"
                  ? "ok"
                  : timing?.clock_quality === "fair"
                    ? "warn"
                    : timing?.clock_quality === "poor"
                      ? "err"
                      : "neutral"
              }
              pulse={timing?.clock_quality === "good"}
            />
            <Val tone={timing?.clock_quality ? "mid" : "faint"}>
              {timing?.clock_quality ?? "no signal"}
            </Val>
          </Row>
          <Row label="Jitter" title="Standard deviation of status-packet inter-arrival time">
            <Val tone="mid">
              {timing?.jitter_ms != null ? `${timing.jitter_ms.toFixed(2)} ms` : "—"}
            </Val>
          </Row>
          <Row label="Packet rate" title="Status packets received per second from the master player">
            <Val
              tone={
                timing?.packets_per_sec != null && timing.packets_per_sec < 2
                  ? "err"
                  : "mid"
              }
            >
              {timing?.packets_per_sec != null
                ? `${timing.packets_per_sec.toFixed(1)} /s`
                : "—"}
            </Val>
          </Row>
          <Row label="Drift correction">
            <StatusDot tone={timing?.drift_correction_active ? "ok" : "neutral"} />
            <Val tone={timing?.drift_correction_active ? "ok" : "faint"}>
              {timing?.drift_correction_active ? "active" : "inactive"}
            </Val>
          </Row>
        </div>
      </Panel>

      <Panel
        title="Pro DJ Link"
        actions={<Gauge size={13} className="text-faint" />}
        className="xl:col-span-2"
      >
        {sorted.length === 0 ? (
          <EmptyState
            icon={<MonitorSpeaker size={22} strokeWidth={1.5} />}
            title="No players on the network"
            hint="Waiting for a CDJ to announce on UDP 50000."
          />
        ) : (
          <div className="overflow-x-auto">
            <table className="table min-w-[720px]">
              <thead>
                <tr>
                  <th>Player</th>
                  <th>Model</th>
                  <th>IP</th>
                  <th>Packets/sec</th>
                  <th>Jitter</th>
                  <th>Source address</th>
                  <th className="text-right">State</th>
                </tr>
              </thead>
              <tbody>
                {sorted.map((d) => {
                  const deck = deckStates.get(d.player_number!);
                  const pps = deck?.packets_per_sec;
                  const jitter = deck?.jitter_ms;
                  const tone =
                    pps == null ? "neutral" : pps < 2 ? "err" : (jitter ?? 0) > 25 ? "warn" : "ok";
                  return (
                    <tr key={d.id}>
                      <td>
                        <span
                          className="mono text-[12px] font-semibold"
                          style={{ color: deckColor(d.player_number!) }}
                        >
                          {d.player_number}
                        </span>
                      </td>
                      <td className="text-[13px] text-white">{formatModel(d.model)}</td>
                      <td className="mono text-[12px]">{d.ip}</td>
                      <td className="mono text-[12px]">
                        {pps != null ? pps.toFixed(1) : "—"}
                      </td>
                      <td className="mono text-[12px]">
                        {jitter != null ? `${jitter.toFixed(1)} ms` : "—"}
                      </td>
                      <td className="mono text-[12px] text-[var(--text-3)]">{d.device_name}</td>
                      <td>
                        <div className="flex items-center justify-end gap-2">
                          <StatusDot tone={tone} pulse={tone === "ok"} />
                          <span className="text-[12px] text-[var(--text-2)]">
                            {d.connected ? "connected" : "lost"}
                          </span>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            <p className="px-4 py-2.5 text-[10.5px] text-faint border-t border-line">
              Packet loss is not measurable: Pro DJ Link status packets carry no
              sequence numbers. Packet rate is the honest proxy.
            </p>
          </div>
        )}
      </Panel>

      <Panel title="Process" actions={<Activity size={13} className="text-faint" />} className="xl:col-span-2">
        <div className="grid sm:grid-cols-2">
          <div className="py-1">
            <Group label="Session" />
            <Row label="Uptime"><Val tone="mid">{uptime(Date.now() - startedAt)}</Val></Row>
            <Row label="Started"><Val tone="mid">{new Date(startedAt).toLocaleTimeString()}</Val></Row>
          </div>
          <div className="py-1">
            <Group label="Counters" />
            <Row label="Devices"><Val tone="mid">{devices.length}</Val></Row>
            <Row label="Decks"><Val tone="mid">{deckStates.size}</Val></Row>
          </div>
        </div>
      </Panel>
    </div>
  );
}

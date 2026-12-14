import { invoke } from "@tauri-apps/api/tauri";
import { useEffect, useState } from "react";
import { isDesktop } from "../../lib/api";
import { useStore } from "../../stores/useStore";

type Route = { node: string; protocol: string; target: string; status: string; detail: string | null };
type CueCheck = { id: string; name: string; deck: number | null; ready: boolean; detail: string };
type Runtime = {
  installed: boolean;
  routes: Route[];
  cue_checks: CueCheck[];
  master: { selected: number | null; candidate: number | null };
};

export default function PreflightView() {
  const devices = useStore((s) => s.devices);
  const decks = useStore((s) => s.deckStates);
  const outputs = useStore((s) => s.outputs);
  const smpte = useStore((s) => s.smpte);
  const ws = useStore((s) => s.wsConnected);
  const rest = useStore((s) => s.restLatencyMs !== null);
  const [runtime, setRuntime] = useState<Runtime | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    let timer: number;
    async function refresh() {
      try {
        const status = await invoke<Runtime>("studio_routes");
        if (active) {
          setRuntime(status);
          setError("");
        }
      } catch (reason) {
        if (active) {
          setRuntime(null);
          setError(String(reason));
        }
      } finally {
        if (active) timer = window.setTimeout(refresh, 700);
      }
    }
    void refresh();
    return () => { active = false; window.clearTimeout(timer); };
  }, []);

  const online = devices.filter((d) => d.connected && d.player_number != null && d.player_number >= 1 && d.player_number <= 6);
  const slots = online.map((d) => d.player_number!);
  const masters = slots.filter((n) => decks.get(n)?.master);
  const unique = new Set(slots);
  const masterDetail = runtime
    ? runtime.master.selected ? `Deck ${runtime.master.selected} selected`
      : runtime.master.candidate ? `Waiting for deck ${runtime.master.candidate} to stabilize`
        : "Waiting for an unambiguous master source"
    : masters.length === 1 ? `Deck ${masters[0]} reports master`
      : masters.length ? "Multiple decks report master" : "No deck reports master";
  const checks = [
    ["Data connection", ws ? "Live event stream connected" : rest ? "REST polling fallback" : "Bridge unreachable", ws],
    ["Deck mapping", !slots.length ? "Waiting for decks" : unique.size !== slots.length ? "Duplicate player number detected" : "Decks " + slots.sort().join(", "), slots.length > 0 && unique.size === slots.length],
    ["Tempo master", masterDetail, runtime ? runtime.master.selected !== null : masters.length === 1],
    ["Deck status", slots.length && slots.every((n) => decks.has(n)) ? "Status received for every detected deck" : "Waiting for player status", slots.length > 0 && slots.every((n) => decks.has(n))],
  ] as const;
  return (
    <section className="p-5 max-w-4xl text-white">
      <h2 className="text-xl font-bold mb-3">Input checks</h2>
      <dl>{checks.map(([label, detail, ok]) => (
        <div key={label} className="grid grid-cols-[minmax(140px,1fr)_2fr] border-b border-line py-3">
          <dt className="font-bold">{label}</dt>
          <dd style={{ color: ok ? "#71f5a6" : "#ffcc66" }}>{detail}</dd>
        </div>
      ))}</dl>
      {error && <p role="alert" className="mt-4 text-[#ffcc66]">Graph Studio status unavailable. {error}</p>}
      {!!runtime?.cue_checks.length && <section aria-label="Cue readiness" className="mt-6">
        <h2 className="text-xl font-bold mb-2">Cue readiness</h2>
        <dl>{runtime.cue_checks.map(({ id, name, deck, ready, detail }) => (
          <div className="grid grid-cols-[minmax(140px,1fr)_2fr] border-b border-line py-3" key={id} title={id}>
            <dt className="font-bold">{name}{deck ? ` · Deck ${deck}` : ""}</dt>
            <dd className={ready ? "text-[#71f5a6]" : "text-[#ffcc66]"}>{detail}</dd>
          </div>
        ))}</dl>
      </section>}
      <h2 className="text-xl font-bold mt-6 mb-2">Output verification</h2>
      <p className="mb-3">Confirm signal at the receiving console before the show.</p>
      {runtime?.installed && <dl aria-label="Graph Studio outputs">
        {runtime.routes.map(({ node, protocol, target, status, detail }) => (
          <div className="grid grid-cols-[minmax(100px,1fr)_3fr] gap-3 border-b border-line py-3" key={node}>
            <dt className="font-bold">{protocol}</dt>
            <dd className="min-w-0 break-words">{target} · {status}{detail && ` · ${detail}`}</dd>
          </div>
        ))}
      </dl>}
      <dl>{(["osc", "midi"] as const).map((key) => (
        runtime?.routes.some(({ protocol }) => protocol.toLowerCase().includes(key)) ? null :
        <div className="border-b border-line py-3 flex gap-5" key={key}>
          <dt className="font-bold uppercase">{key}</dt>
          <dd>{!rest || !outputs ? "Status unavailable" : outputs[key].configured ? outputs[key].endpoint || "Configured" : "Unconfigured"}</dd>
        </div>
      ))}</dl>
      {!runtime?.routes.some(({ protocol }) => protocol === "LTC") &&
        <p className="py-3"><strong>LTC</strong>　{smpte == null ? "Status unavailable" : smpte.running ? "Generator running · " + (smpte.device || "Default output") : "Generator stopped"}</p>}
    </section>
  );
}

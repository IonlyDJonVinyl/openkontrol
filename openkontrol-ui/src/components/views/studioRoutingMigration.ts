import { invoke } from "@tauri-apps/api/tauri";
import { importRoute, type RouteDraft } from "./routeDraft";
import type { StudioDraft, StudioNode } from "./studioDocument";
import { appendRoute, oscTarget } from "./studioWorkflows";

export type LegacyOsc = {
  primary: string;
  reserve: string | null;
  selected: string | null;
  deck: number | null;
  on_air: boolean;
  editor_managed: boolean;
  ready: boolean;
};

function endpoint(address: string) {
  const [host, port] = address.split(":");
  return oscTarget(host, Number(port));
}

export function addDeckOsc(draft: StudioDraft, spec: Pick<LegacyOsc, "primary" | "reserve" | "deck" | "on_air">) {
  const target = endpoint(spec.primary);
  const reserve = spec.reserve ? endpoint(spec.reserve) : null;
  if (draft.document.nodes.some(({ kind, params }) => kind === "osc_out_deck_link"
    && params.host === target.host && params.port === target.port)) {
    throw new Error(`There is already a deck OSC node for ${spec.primary} in this draft.`);
  }
  const params: StudioNode["params"] = { ...target, on_air: spec.on_air };
  if (spec.deck !== null) params.deck = spec.deck;
  if (reserve) {
    params.reserve_host = reserve.host;
    params.reserve_port = reserve.port;
  }
  return appendRoute(draft, "OpenKontrol deck OSC", ({ node }) => node("osc_out_deck_link", 0, 0, params));
}

export function addDeckMidi(draft: StudioDraft, destination: { deck: number; port: string }) {
  const { deck, port } = destination;
  if (!port.trim()) throw new Error("Select the exact MIDI port in the legacy MIDI file before importing.");
  if (draft.document.nodes.some(({ kind }) => kind === "midi_out_deck_notes")) {
    throw new Error("The graph already contains a MIDI deck beat-note output.");
  }
  return appendRoute(draft, "MIDI deck beat notes", ({ node }) => node("midi_out_deck_notes", 0, 0, { deck, port }));
}

export function addDeckLtc(draft: StudioDraft, destination: { deck: number; native: boolean; device: string; rate: string }) {
  const { deck, native, device, rate } = destination;
  if (!device.trim()) throw new Error("Select the exact audio output in the legacy LTC file before importing.");
  if (!["24", "25", "29.97", "29.97 DF", "30"].includes(rate)) throw new Error("The LTC file has an unsupported frame rate.");
  if (draft.document.nodes.some(({ kind }) => kind.startsWith("ltc_out"))) {
    throw new Error("Remove the existing LTC output before adding the legacy chase.");
  }
  return appendRoute(draft, "LTC deck chase", ({ node }) => node("ltc_out_deck_chase", 0, 0,
    { deck, native, device, frame_rate: rate }));
}

export function isLegacyRoute(value: unknown) {
  if (!value || typeof value !== "object") return false;
  const data = value as Record<string, { version?: number } | undefined>;
  return (value as { version?: number }).version === 1
    || [data.graph, data.simulator_graph, data.native_graph].some((graph) => graph?.version === 1);
}

export function readLegacyRoute(value: unknown): RouteDraft {
  const route = importRoute(value);
  const data = value as Record<string, unknown>;
  if (route.output === "osc" && (typeof data.host !== "string" || data.port == null)) {
    throw new Error("The old graph has no receiver settings. Open it in Legacy Routing and export the complete route.");
  }
  return route;
}

export async function migrateLegacyRoute(draft: StudioDraft, route: RouteDraft) {
  if (route.routeOptions.enabled === false) throw new Error("This route is disabled. Its original settings are preserved in Legacy Routing.");
  await invoke("routing_validate_graph", { output: route.output, graph: route.graph });
  const source = route.graph.nodes.find((node) => node.kind === "deck_input");
  const deck = source?.kind === "deck_input" ? source.deck : null;
  if (route.output === "ltc" && deck != null) {
    const rate = route.routeOptions.frame_rate;
    return addDeckLtc(draft, { deck, native: route.ltcSource === "native", device: route.device,
      rate: typeof rate === "string" ? rate : "25" });
  }
  if (route.output === "midi" && deck != null) {
    return addDeckMidi(draft, { deck, port: route.device });
  }
  if (route.output !== "osc") throw new Error("The route needs an explicit source deck.");
  return addDeckOsc(draft, {
    primary: `${route.host}:${route.port}`,
    reserve: route.useReserve ? `${route.reserveHost}:${route.reservePort}` : null,
    deck: deck ?? null,
    on_air: route.graph.nodes.some((node) => node.kind === "require_on_air"),
  });
}

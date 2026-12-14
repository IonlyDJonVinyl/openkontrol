import { type Graph, type Layout, readGraph, readLayout } from "./GraphCanvas";

export type RouteOutput = "osc" | "midi" | "ltc";

export interface RouteDraft {
  graph: Graph;
  layout: Layout;
  output: RouteOutput;
  host: string;
  port: string;
  useReserve: boolean;
  reserveHost: string;
  reservePort: string;
  device: string;
  ltcSource: "native" | "simulator";
  routeOptions: Record<string, unknown>;
}

export const defaultRouteDraft: RouteDraft = {
  graph: {
    version: 1,
    nodes: [{ id: 1, kind: "deck_input", deck: 1 }, { id: 2, kind: "require_on_air" }, { id: 3, kind: "osc_output" }],
    edges: [{ from: 1, to: 2 }, { from: 2, to: 3 }],
  },
  layout: {},
  output: "osc",
  host: "127.0.0.1",
  port: "9000",
  useReserve: false,
  reserveHost: "",
  reservePort: "9001",
  device: "",
  ltcSource: "simulator",
  routeOptions: {},
};

function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected a JSON object");
  return value as Record<string, unknown>;
}

function string(value: unknown, fallback: string): string {
  return typeof value === "string" ? value : fallback;
}

function port(value: unknown, fallback: string): string {
  return typeof value === "number" ? String(value) : string(value, fallback);
}

export function importRoute(value: unknown): RouteDraft {
  const draft = object(value);
  const stored = [draft.graph, draft.native_graph, draft.simulator_graph].filter((item) => item != null);
  if (stored.length > 1) throw new Error("Open one route graph at a time");
  const graph = readGraph(stored[0] ?? draft);
  const kind = graph.nodes.find((node) => node.kind.endsWith("_output"))?.kind;
  const explicit = draft.editor_output;
  const output = explicit === "osc" || explicit === "ltc" || explicit === "midi" ? explicit
    : kind === "ltc_output" || draft.native_graph || draft.simulator_graph ? "ltc"
    : kind === "midi_output" || typeof draft.output_port_name === "string" ? "midi" : "osc";
  const standby = draft.standby == null ? null : object(draft.standby);
  const routeOptions = Object.fromEntries(["template", "enabled", "clock_enabled", "auto_start", "frame_rate"]
    .filter((key) => Object.prototype.hasOwnProperty.call(draft, key))
    .map((key) => [key, draft[key]]));
  return {
    ...defaultRouteDraft,
    graph,
    output,
    layout: readLayout(draft.layout),
    host: string(draft.host, defaultRouteDraft.host),
    port: port(draft.port, defaultRouteDraft.port),
    useReserve: standby !== null,
    reserveHost: string(standby?.host, defaultRouteDraft.reserveHost),
    reservePort: port(standby?.port, defaultRouteDraft.reservePort),
    device: string(draft.output_port_name ?? draft.device, ""),
    ltcSource: draft.native_graph ? "native" : "simulator",
    routeOptions,
  };
}

export function readRouteDraft(value: unknown): RouteDraft {
  const draft = object(value);
  const { output, ltcSource, useReserve } = draft;
  if ((output !== "osc" && output !== "midi" && output !== "ltc")
    || (ltcSource !== "native" && ltcSource !== "simulator")
    || typeof useReserve !== "boolean") throw new Error("Invalid draft settings");
  const fields = ["host", "port", "reserveHost", "reservePort", "device"] as const;
  const settings = Object.fromEntries(fields.map((field) => {
    const value = draft[field];
    if (typeof value !== "string") throw new Error(`Invalid draft field: ${field}`);
    return [field, value];
  })) as Pick<RouteDraft, typeof fields[number]>;
  return {
    ...settings,
    graph: readGraph(draft.graph), layout: readLayout(draft.layout), output, ltcSource,
    useReserve, routeOptions: object(draft.routeOptions),
  };
}

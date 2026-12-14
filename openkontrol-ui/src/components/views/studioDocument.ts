import type { NodeCategory } from "./studioCatalog";

type SignalType = "number" | "bool" | "trigger" | "text";
export type Signal = { type: "number"; value: number } | { type: "bool"; value: boolean } | { type: "trigger" } | { type: "text"; value: string };
export type PortRef = { node: string; socket: string };
export type StudioEdge = { id: string; from: PortRef; to: PortRef };
export type StudioNode = { id: string; kind: string; params: Record<string, number | boolean | string> };
export type StudioDocument = { version: 2; id: string; nodes: StudioNode[]; edges: StudioEdge[] };
export type Point = { x: number; y: number };
export type StudioFrame = { id: string; title: string; nodes: string[] };
export type StudioComment = { id: string; text: string; position: Point };
export type StudioAnnotations = { frames: StudioFrame[]; comments: StudioComment[] };
export type StudioModule = {
  id: string; revision: number; label: string; nodes: StudioNode[]; edges: StudioEdge[];
  inputs: { id: string; to: PortRef }[]; outputs: { id: string; from: PortRef }[];
};
export type ModuleDescriptor = {
  id: string; revision: number; label: string; inputs: SocketDescriptor[]; outputs: SocketDescriptor[];
};
export type StudioDraft = { document: StudioDocument; layout: Record<string, Point>; annotations?: StudioAnnotations; modules?: StudioModule[]; nodeLabels?: Record<string, string> };
export const annotationLimit = 128;
export const frameTitleLimit = 120;
export const commentTextLimit = 2048;
export type SocketDescriptor = { id: string; signal_type: SignalType; required: boolean };
export type Parameter = SocketDescriptor & { min: number | null; max: number | null; integer: boolean; text_format?: string | null };
export type NodeDescriptor = {
  kind: string; label: string; inputs: SocketDescriptor[]; outputs: SocketDescriptor[];
  parameters: Parameter[]; source: SignalType | null; bypassable?: boolean; category?: NodeCategory; description?: string;
};
export type GraphIssue = { message: string; node?: string; edge?: string; socket?: string };
export type TraceEntry = { port: PortRef; before: Signal | null; after: Signal | null };
export type StudioState = {
  generation: number; restoring?: boolean; restore_error?: string | null; document: StudioDocument | null; modules: StudioModule[] | null; values: Record<string, Record<string, Signal>> | null;
  trace: { sequence: number; time_ms: number; changes: TraceEntry[] }[] | null; error: string | null;
  elapsed_ms: number | null; outputs_blocked: boolean;
};

export function createStudio(): StudioDraft {
  return { document: { version: 2, id: crypto.randomUUID(), nodes: [], edges: [] }, layout: {} };
}

function record(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected an object");
  return value as Record<string, unknown>;
}

function identifier(value: unknown): string {
  if (typeof value !== "string" || !/^[A-Za-z0-9_.:-]{1,128}$/.test(value)) throw new Error("Invalid graph identifier");
  return value;
}

function port(value: unknown): PortRef {
  const item = record(value);
  return { node: identifier(item.node), socket: identifier(item.socket) };
}

function position(value: unknown, label: string): Point {
  const { x, y } = record(value);
  if (typeof x !== "number" || typeof y !== "number" || !Number.isFinite(x) || !Number.isFinite(y)
    || Math.abs(x) > 1e6 || Math.abs(y) > 1e6) throw new Error(`Invalid layout position for ${label}`);
  return { x, y };
}

function annotationList(value: unknown) {
  if (!Array.isArray(value) || value.length > annotationLimit) throw new Error("Invalid project annotations");
  return value.map(record);
}

function readAnnotations(value: unknown, nodes: Set<string>): StudioAnnotations {
  const data = record(value);
  const frames = annotationList(data.frames).map((item) => {
    const { title } = item;
    if (typeof title !== "string" || title.length > frameTitleLimit || !Array.isArray(item.nodes)
      || !item.nodes.length || item.nodes.length > nodes.size) throw new Error("Invalid project frame");
    const members = item.nodes.map(identifier);
    if (new Set(members).size !== members.length || members.some((node) => !nodes.has(node))) throw new Error("Invalid frame membership");
    return { id: identifier(item.id), title, nodes: members };
  });
  const comments = annotationList(data.comments).map((item) => {
    const { text } = item;
    if (typeof text !== "string" || text.length > commentTextLimit) throw new Error("Invalid project comment");
    const id = identifier(item.id);
    return { id, text, position: position(item.position, id) };
  });
  const unique = (entries: { id: string }[]) => new Set(entries.map(({ id }) => id)).size === entries.length;
  if (!unique(frames) || !unique(comments)) throw new Error("Duplicate visual annotation ID");
  return { frames, comments };
}

export function readStudio(value: unknown): StudioDraft {
  const outer = record(value);
  const document = record(outer.document ?? value);
  if (document.version !== 2 || !Array.isArray(document.nodes) || document.nodes.length > 512
    || !Array.isArray(document.edges) || document.edges.length > 2048) {
    throw new Error("Expected an OpenKontrol graph document, version 2");
  }
  const nodes = document.nodes.map((node) => {
    const item = record(node);
    const params = Object.fromEntries(Object.entries(record(item.params ?? {})).map(([name, value]) => {
      if (typeof value !== "boolean" && (typeof value !== "string" || value.length > 2048) && (typeof value !== "number" || !Number.isFinite(value))) {
        throw new Error(`Invalid parameter ${name}`);
      }
      return [name, value] as const;
    }));
    return { id: identifier(item.id), kind: identifier(item.kind), params };
  });
  const edges = document.edges.map((edge) => {
    const item = record(edge);
    return { id: identifier(item.id), from: port(item.from), to: port(item.to) };
  });
  const layout = Object.fromEntries(Object.entries(record(outer.layout ?? {}))
    .map(([id, value]) => [identifier(id), position(value, id)]));
  const annotations = outer.annotations === undefined ? undefined
    : readAnnotations(outer.annotations, new Set(nodes.map(({ id }) => id)));
  const nodeIds = new Set(nodes.map(({ id }) => id));
  const nodeLabels = Object.fromEntries(Object.entries(record(outer.nodeLabels ?? {})).filter(([id, label]) =>
    nodeIds.has(id) && typeof label === "string" && label.length > 0 && label.length <= 120)) as Record<string, string>;
  const modules = outer.modules === undefined ? undefined : readModules(outer.modules);
  return { document: { version: 2, id: identifier(document.id), nodes, edges }, layout,
    ...(annotations ? { annotations } : {}), ...(modules ? { modules } : {}),
    ...(Object.keys(nodeLabels).length ? { nodeLabels } : {}) };
}

export function readModules(value: unknown): StudioModule[] {
  if (!Array.isArray(value) || value.length > 128) throw new Error("Invalid module library");
  const moduleKeys = new Set<string>();
  return value.map((entry) => {
    const item = record(entry);
    const id = identifier(item.id);
    const revision = item.revision;
    if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 1 || revision > 0xffffffff) {
      throw new Error("Invalid module revision");
    }
    const key = moduleKey(id, revision);
    if (moduleKeys.has(key)) throw new Error(`Duplicate module ${key}`);
    moduleKeys.add(key);
    const { document } = readStudio({ version: 2, id, nodes: item.nodes, edges: item.edges });
    if (!Array.isArray(item.inputs) || !Array.isArray(item.outputs)
      || item.inputs.length > 128 || item.outputs.length > 128) throw new Error("Invalid module sockets");
    const sockets = (entries: unknown[], side: "from" | "to") => entries.map((value) => {
      const item = record(value);
      return { id: identifier(item.id), port: port(item[side]) };
    });
    const label = typeof item.label === "string" ? item.label.slice(0, 120) : "";
    return { id, revision, label, nodes: document.nodes, edges: document.edges,
      inputs: sockets(item.inputs, "to").map(({ id, port }) => ({ id, to: port })),
      outputs: sockets(item.outputs, "from").map(({ id, port }) => ({ id, from: port })) };
  });
}

export function moduleKey(id: string, revision: number) {
  return `${id}@${revision}`;
}

export function signalText(signal?: Signal | null) {
  if (!signal) return "—";
  if (signal.type === "trigger") return "Pulse";
  return signal.type === "number" ? String(Number(signal.value.toFixed(3))) : String(signal.value);
}

export function documentKey(graph: unknown) {
  return JSON.stringify(graph, (_, value) => value && typeof value === "object" && !Array.isArray(value)
    ? Object.fromEntries(Object.keys(value).sort().map((key) => [key, value[key]]))
    : value);
}

export function clampPoint({ x, y }: Point): Point {
  return { x: Math.max(-1e6, Math.min(1e6, x)), y: Math.max(-1e6, Math.min(1e6, y)) };
}

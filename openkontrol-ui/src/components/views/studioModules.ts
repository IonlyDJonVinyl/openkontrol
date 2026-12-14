import { createStudio, moduleKey, readStudio, type PortRef, type StudioDraft, type StudioModule, type StudioNode } from "./studioDocument";

function samePort(a: PortRef, b: PortRef) {
  return a.node === b.node && a.socket === b.socket;
}

export function extractModule(state: StudioDraft, selected: string[], label: string, existing?: string) {
  const members = new Set(selected);
  const { document, layout, annotations } = state;
  const nodes = document.nodes.filter(({ id }) => members.has(id));
  if (!nodes.length) throw new Error("Select the nodes to move into the module");
  const id = existing ?? crypto.randomUUID();
  const revision = Math.max(0, ...(state.modules ?? []).filter((item) => item.id === id).map((item) => item.revision)) + 1;
  const definition: StudioModule = { id, revision, label, nodes, edges: [], inputs: [], outputs: [] };
  const instance: StudioNode = { id: crypto.randomUUID(), kind: "module", params: { module: id, revision } };
  const nextEdges = [];
  for (const edge of document.edges) {
    const from = members.has(edge.from.node);
    const to = members.has(edge.to.node);
    if (from && to) {
      definition.edges.push(edge);
    } else if (from) {
      let output = definition.outputs.find((socket) => samePort(socket.from, edge.from));
      if (!output) {
        output = { id: `out_${definition.outputs.length + 1}`, from: edge.from };
        definition.outputs.push(output);
      }
      nextEdges.push({ ...edge, from: { node: instance.id, socket: output.id } });
    } else if (to) {
      const input = { id: `in_${definition.inputs.length + 1}`, to: edge.to };
      definition.inputs.push(input);
      nextEdges.push({ ...edge, to: { node: instance.id, socket: input.id } });
    } else {
      nextEdges.push(edge);
    }
  }
  const cleanAnnotations = annotations && {
    ...annotations,
    frames: annotations.frames.map((frame) => ({ ...frame, nodes: frame.nodes.filter((node) => !members.has(node)) }))
      .filter((frame) => frame.nodes.length),
  };
  const next: StudioDraft = {
    ...state, document: { ...document, nodes: [...document.nodes.filter(({ id }) => !members.has(id)), instance], edges: nextEdges },
    layout: { ...Object.fromEntries(Object.entries(layout).filter(([id]) => !members.has(id))),
      [instance.id]: layout[nodes[0].id] ?? { x: 28, y: 24 } },
    annotations: cleanAnnotations,
    modules: [...(state.modules ?? []), definition],
  };
  return { draft: next, instance };
}

export function mergeModules(available: StudioModule[], incoming: StudioModule[]) {
  const library = new Map(available.map((item) => [moduleKey(item.id, item.revision), item]));
  for (const item of incoming) {
    const key = moduleKey(item.id, item.revision);
    const previous = library.get(key);
    if (previous && JSON.stringify(previous) !== JSON.stringify(item)) {
      throw new Error(`Conflicting definition for ${item.label || item.id} revision ${item.revision}`);
    }
    library.set(key, item);
  }
  if (library.size > 128) throw new Error("Module library reached its limit");
  return [...library.values()];
}

export function tempoTemplate(): StudioDraft {
  const draft = createStudio();
  draft.document.nodes = [
    { id: "deck", kind: "deck_bpm", params: { deck: 1 } },
    { id: "threshold", kind: "number", params: { value: 128 } },
    { id: "compare", kind: "greater", params: {} },
  ];
  draft.document.edges = [
    { id: "wire_deck", from: { node: "deck", socket: "out" }, to: { node: "compare", socket: "a" } },
    { id: "wire_limit", from: { node: "threshold", socket: "out" }, to: { node: "compare", socket: "b" } },
  ];
  draft.layout = { deck: { x: 24, y: 24 }, threshold: { x: 24, y: 240 }, compare: { x: 360, y: 95 } };
  return draft;
}

export function instantiateTemplate(value: unknown): StudioDraft {
  const draft = readStudio(value);
  const remapEndpoint = (node: StudioNode): StudioNode => {
    if (node.kind.startsWith("osc_out_")) {
      const params = { ...node.params, host: "" } as StudioNode["params"];
      if ("reserve_host" in params) params.reserve_host = "";
      return { ...node, params };
    }
    if (node.kind.startsWith("osc_in_") && ("listen_host" in node.params || "sender_host" in node.params)) {
      const params = { ...node.params };
      delete params.listen_host;
      delete params.sender_host;
      return { ...node, params };
    }
    if (node.kind.startsWith("midi_in_") || node.kind.startsWith("midi_out_")) return { ...node, params: { ...node.params, port: "" } };
    if (node.kind.startsWith("ltc_out")) return { ...node, params: { ...node.params, device: "" } };
    return node;
  };
  // Module revisions are immutable. A template containing output endpoints in
  // its packaged modules must be opened explicitly as a project and reviewed.
  if (draft.modules?.some((module) => module.nodes.some((node) => remapEndpoint(node) !== node))) {
    throw new Error("Review module output endpoints in the original project before creating a template");
  }
  return { ...draft, document: { ...draft.document, id: crypto.randomUUID(), nodes: draft.document.nodes.map(remapEndpoint) } };
}
export function inlineModule(state: StudioDraft, instance: StudioNode) {
  const definition = state.modules?.find(({ id, revision }) => instance.params.module === id && instance.params.revision === revision);
  if (!definition || instance.kind !== "module") throw new Error("The pinned module revision is unavailable");
  const { document, layout, annotations } = state;
  if (document.nodes.length + definition.nodes.length - 1 > 512 || document.edges.length + definition.edges.length > 2048) {
    throw new Error("Ungrouping would exceed the graph limits");
  }
  const ids = new Map(definition.nodes.map(({ id }) => [id, crypto.randomUUID()]));
  const nodes = definition.nodes.map((node) => ({ ...node, id: ids.get(node.id)! }));
  const internal = (port: PortRef) => {
    const node = ids.get(port.node);
    if (!node) throw new Error("Module socket is disconnected");
    return { ...port, node };
  };
  const outer = (port: PortRef, side: "from" | "to") => {
    if (port.node !== instance.id) return port;
    const ref = side === "from" ? definition.outputs.find(({ id }) => id === port.socket)?.from
      : definition.inputs.find(({ id }) => id === port.socket)?.to;
    if (!ref) throw new Error("Module connection references a missing socket");
    return internal(ref);
  };
  const edges = [
    ...document.edges.map((edge) => ({ ...edge, from: outer(edge.from, "from"), to: outer(edge.to, "to") })),
    ...definition.edges.map(({ from, to }) => ({ id: crypto.randomUUID(), from: internal(from), to: internal(to) })),
  ];
  const origin = layout[instance.id] ?? { x: 28, y: 24 };
  const nextLayout = { ...layout };
  delete nextLayout[instance.id];
  nodes.forEach(({ id }, index) => { nextLayout[id] = {
    x: Math.min(1e6, origin.x + index % 3 * 306), y: Math.min(1e6, origin.y + Math.floor(index / 3) * 318),
  }; });
  const next: StudioDraft = { ...state, document: { ...document, nodes: [
    ...document.nodes.filter(({ id }) => id !== instance.id), ...nodes,
  ], edges }, layout: nextLayout,
  ...(annotations ? { annotations: { ...annotations, frames: annotations.frames.map((frame) => ({
    ...frame, nodes: frame.nodes.flatMap((id) => id === instance.id ? nodes.map(({ id }) => id) : [id]),
  })).filter((frame) => frame.nodes.length) } } : {}) };
  return { draft: next, nodes };
}
export type StudioPreset = { id: string; label: string; node: StudioNode };
const PRESETS_KEY = "openkontrol.studio-node-presets";

export function readPresets(): StudioPreset[] {
  const raw: unknown = JSON.parse(window.localStorage.getItem(PRESETS_KEY) ?? "[]");
  if (!Array.isArray(raw) || raw.length > 32) throw new Error("Invalid saved presets");
  return raw.map((item) => {
    if (!item || typeof item.id !== "string" || typeof item.label !== "string" || item.label.length > 100) {
      throw new Error("Invalid saved node preset");
    }
    const { document } = readStudio({ version: 2, id: item.id, nodes: [item.node], edges: [] });
    return { id: item.id, label: item.label, node: document.nodes[0] };
  });
}

export function savePreset(presets: StudioPreset[], label: string, node: StudioNode) {
  if (node.kind === "module") throw new Error("Use the module library to reuse pinned modules");
  const { document } = instantiateTemplate({
    version: 2, id: "preset", nodes: [node], edges: [],
  });
  const preset = { id: crypto.randomUUID(), label: label.trim().slice(0, 100), node: document.nodes[0] };
  if (!preset.label) throw new Error("Name the preset before saving");
  const next = [preset, ...presets.slice(0, 31)];
  window.localStorage.setItem(PRESETS_KEY, JSON.stringify(next));
  return next;
}

export function deletePreset(presets: StudioPreset[], id: string) {
  const next = presets.filter((item) => item.id !== id);
  window.localStorage.setItem(PRESETS_KEY, JSON.stringify(next));
  return next;
}

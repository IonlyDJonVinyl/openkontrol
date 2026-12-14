import { useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { GraphViewport } from "./GraphViewport";
import type { Box } from "./GraphViewport";
import type { Cable, Point } from "./GraphWireLayer";

export type NodeKind = "deck_input" | "require_on_air" | "osc_output" | "midi_output" | "ltc_output";
export type GraphNode = { id: number; kind: NodeKind; deck?: number | null };
export type GraphFrame = { id: number; title: string; nodes: number[] };
export type Graph = { version: number; nodes: GraphNode[]; edges: { from: number; to: number }[]; frames?: GraphFrame[] };
export type Layout = Record<number, Point>;

export const nodeNames: Record<NodeKind, string> = {
  deck_input: "Deck input", require_on_air: "On-air gate", osc_output: "OSC output",
  midi_output: "MIDI output", ltc_output: "LTC output",
};

const nodeLimit = 64;
const edgeLimit = 128;
const clipboardFormat = "openkontrol/route-nodes";
const width = 208;
const height = 104;
const coordinateLimit = 10_000_000;
type Draft = { graph: Graph; layout: Layout };
type Connection = { from: number; replace?: number };

const isId = (id: number) => Number.isInteger(id) && id >= 0 && id <= 0xffffffff;
const hasKind = (value: unknown): value is NodeKind => typeof value === "string"
  && Object.prototype.hasOwnProperty.call(nodeNames, value);

export function readGraph(value: unknown): Graph {
  if (!value || typeof value !== "object") throw new Error("Missing graph");
  const graph = value as Graph;
  if (!Number.isInteger(graph.version) || !Array.isArray(graph.nodes) || graph.nodes.length > nodeLimit
    || !Array.isArray(graph.edges) || graph.edges.length > edgeLimit
    || graph.nodes.some((node) => !node || !isId(node.id) || !hasKind(node.kind))
    || new Set(graph.nodes.map((node) => node.id)).size !== graph.nodes.length
    || graph.edges.some((edge) => !edge || !isId(edge.from) || !isId(edge.to))) {
    throw new Error("Invalid graph structure or graph size exceeds editor limits");
  }
  if (graph.frames !== undefined && (!Array.isArray(graph.frames) || graph.frames.length > nodeLimit
    || new Set(graph.frames.map((frame) => frame?.id)).size !== graph.frames.length
    || graph.frames.some((frame) => !frame || !isId(frame.id) || typeof frame.title !== "string"
      || frame.title.length > 120 || !Array.isArray(frame.nodes) || frame.nodes.length > nodeLimit
      || frame.nodes.some((id) => !isId(id))))) {
    throw new Error("Invalid graph frames");
  }
  return graph;
}

export function readLayout(value: unknown): Layout {
  if (!value || typeof value !== "object") return {};
  const entries = Object.entries(value).filter(([id, point]) =>
    /^\d+$/.test(id) && isId(Number(id)) && point && Number.isFinite(point.x) && Number.isFinite(point.y)
    && Math.abs(point.x) <= coordinateLimit && Math.abs(point.y) <= coordinateLimit);
  return Object.fromEntries(entries);
}

function positions(graph: Graph, layout: Layout): Layout {
  return Object.fromEntries(graph.nodes.map((node, index) => [
    node.id, layout[node.id] ?? { x: 20 + index % 6 * 240, y: 20 + Math.floor(index / 6) * 126 },
  ]));
}

function nextId(taken: Set<number>) {
  let id = 1;
  while (taken.has(id)) id++;
  taken.add(id);
  return id;
}

function translate(point: Point, delta: Point) {
  const clamp = (value: number) => Math.min(coordinateLimit, Math.max(-coordinateLimit, value));
  return { x: clamp(point.x + delta.x), y: clamp(point.y + delta.y) };
}

function isTextField(target: EventTarget | null) {
  return target instanceof Element && !!target.closest("input, textarea, select, [contenteditable]");
}

export default function GraphCanvas({ graph, layout, onGraph, onLayout }: {
  graph: Graph; layout: Layout; onGraph: (graph: Graph) => void; onLayout: (layout: Layout) => void;
}) {
  const [source, setSource] = useState<Connection | null>(null);
  const [selection, setSelection] = useState<string[]>([]);
  const [notice, setNotice] = useState("");
  const [history, setHistory] = useState<{ past: Draft[]; future: Draft[] }>({ past: [], future: [] });
  const [clipboard, setClipboard] = useState<Draft | null>(null);
  const draggedWire = useRef<number | null>(null);
  const point = positions(graph, layout);
  const boxes = Object.fromEntries(Object.entries(point).map(([id, origin]) => [id, { ...origin, width, height }]));
  const activeSource = source && point[source.from] ? source : null;
  const selected = selection.filter((id) => point[Number(id)]);

  function restore(draft: Draft) {
    onGraph(draft.graph);
    onLayout(draft.layout);
  }

  function commit(draft: Draft) {
    setHistory(({ past }) => ({ past: [...past.slice(-49), { graph, layout }], future: [] }));
    restore(draft);
  }

  function stepHistory(direction: "undo" | "redo") {
    const { past, future } = history;
    const previous = direction === "undo" ? past[past.length - 1] : future[future.length - 1];
    if (!previous) return;
    setHistory(direction === "undo"
      ? { past: past.slice(0, -1), future: [...future, { graph, layout }] }
      : { past: [...past, { graph, layout }], future: future.slice(0, -1) });
    setSource(null);
    setNotice("");
    restore(previous);
  }

  function add(kind: NodeKind, location?: Point) {
    if (graph.nodes.length >= nodeLimit) return;
    const id = nextId(new Set(graph.nodes.map((node) => node.id)));
    const nextGraph = { ...graph, nodes: [...graph.nodes, { id, kind, ...(kind === "deck_input" ? { deck: 1 } : {}) }] };
    const nextLayout = location ? { ...point, [id]: translate(location, { x: 0, y: 0 }) } : positions(nextGraph, point);
    commit({ graph: nextGraph, layout: nextLayout });
    setSelection([String(id)]);
  }

  function removeNodes(ids: number[]) {
    if (!ids.length) return;
    const removed = new Set(ids);
    const next = {
      ...graph, nodes: graph.nodes.filter(({ id }) => !removed.has(id)),
      edges: graph.edges.filter(({ from, to }) => !removed.has(from) && !removed.has(to)),
    };
    if (next.frames) next.frames = next.frames.map((frame) => ({
      ...frame, nodes: frame.nodes.filter((id) => !removed.has(id)),
    })).filter((frame) => frame.nodes.length);
    commit({ graph: next, layout: positions(next, point) });
    if (source && removed.has(source.from)) setSource(null);
    setSelection(selected.filter((id) => !removed.has(Number(id))));
  }

  function extractSelection(): Draft | null {
    if (!selected.length) return null;
    const copied = new Set(selected.map(Number));
    const nodes = graph.nodes.filter(({ id }) => copied.has(id));
    const edges = graph.edges.filter(({ from, to }) => copied.has(from) && copied.has(to));
    const frames = graph.frames?.filter((frame) => frame.nodes.every((id) => copied.has(id)));
    return { graph: { version: graph.version, nodes, edges, frames }, layout: positions({ ...graph, nodes }, point) };
  }

  function paste(draft: Draft) {
    if (!draft.graph.nodes.length) return;
    if (graph.nodes.length + draft.graph.nodes.length > nodeLimit || graph.edges.length + draft.graph.edges.length > edgeLimit
      || (graph.frames?.length ?? 0) + (draft.graph.frames?.length ?? 0) > nodeLimit) {
      setNotice("Paste exceeds the graph limits.");
      return;
    }
    const taken = new Set(graph.nodes.map(({ id }) => id));
    const ids = new Map(draft.graph.nodes.map(({ id }) => [id, nextId(taken)]));
    const nodes = draft.graph.nodes.map((node) => ({ ...node, id: ids.get(node.id)! }));
    const edges = draft.graph.edges.filter(({ from, to }) => ids.has(from) && ids.has(to))
      .map(({ from, to }) => ({ from: ids.get(from)!, to: ids.get(to)! }));
    const coords = positions(draft.graph, draft.layout);
    const nextLayout = { ...point };
    const existing = Object.values(point);
    const copied = Object.values(coords);
    const offset = { x: 32, y: 32 };
    for (const node of copied) {
      for (const other of existing) {
        const x = node.x + offset.x;
        const y = node.y + offset.y;
        if (x < other.x + width + 12 && x + width + 12 > other.x && y < other.y + height + 12) {
          offset.y = other.y + height + 12 - node.y;
        }
      }
    }
    for (const [id, mapped] of ids) nextLayout[mapped] = translate(coords[id], offset);
    const frameIds = new Set(graph.frames?.map((frame) => frame.id));
    const frames = [...(graph.frames ?? []), ...(draft.graph.frames ?? []).map((frame) => ({
      ...frame, id: nextId(frameIds), nodes: frame.nodes.filter((id) => ids.has(id)).map((id) => ids.get(id)!),
    }))];
    commit({ graph: { ...graph, nodes: [...graph.nodes, ...nodes], edges: [...graph.edges, ...edges],
      ...(frames.length ? { frames } : {}) }, layout: nextLayout });
    setSelection(nodes.map(({ id }) => String(id)));
    setNotice("");
  }

  function duplicate() {
    const draft = extractSelection();
    if (draft) paste(draft);
  }

  function moveNodes(ids: string[], delta: Point) {
    const next = { ...point };
    for (const id of ids.map(Number)) if (point[id]) next[id] = translate(point[id], delta);
    commit({ graph, layout: next });
  }

  function connect(connection: Connection, to: number) {
    if (connection.from === to || !point[connection.from] || !point[to]) return;
    const previous = connection.replace === undefined ? null : graph.edges[connection.replace];
    if (previous?.to === to) { setSource(null); return; }
    const edges = graph.edges.filter((_, index) => index !== connection.replace);
    if (edges.some((edge) => edge.to === to)) {
      setNotice("This input already has a connection.");
      return;
    }
    if (edges.length >= edgeLimit) return;
    commit({ graph: { ...graph, edges: [...edges, { from: connection.from, to }] }, layout });
    setSource(null);
    setNotice("");
  }

  function frameSelection() {
    if (!selected.length || (graph.frames?.length ?? 0) >= nodeLimit) return;
    const frames = graph.frames ?? [];
    const id = nextId(new Set(frames.map((frame) => frame.id)));
    commit({ graph: { ...graph, frames: [...frames, { id, title: "Frame " + id, nodes: selected.map(Number) }] }, layout });
  }

  function keyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (isTextField(event.target)) return;
    const mod = event.ctrlKey || event.metaKey;
    const key = event.key.toLowerCase();
    if (mod && key === "z") stepHistory(event.shiftKey ? "redo" : "undo");
    else if (mod && key === "y") stepHistory("redo");
    else if (mod && key === "a") setSelection(graph.nodes.map(({ id }) => String(id)));
    else if (mod && key === "d") duplicate();
    else if (key === "delete" || key === "backspace") removeNodes(selected.map(Number));
    else if (key === "escape") { setSource(null); setSelection([]); setNotice(""); }
    else return;
    event.preventDefault();
  }

  function makeCables(rendered: Record<string, Box>, cursor: Point | null): Cable[] {
    const fromPort = (box: Box) => ({ x: box.x + width - 26, y: box.y + 84 });
    const toPort = (box: Box) => ({ x: box.x + 20, y: box.y + 84 });
    const cables: Cable[] = graph.edges.flatMap(({ from, to }, index) => {
      const a = rendered[from];
      const b = rendered[to];
      return a && b ? [{ index, from: fromPort(a), to: toPort(b), muted: activeSource?.replace === index }] : [];
    });
    if (activeSource && cursor) cables.push({ index: -1, from: fromPort(rendered[activeSource.from]), to: cursor, preview: true });
    return cables;
  }


  return (
    <div className="space-y-3" onKeyDown={keyDown}
      onCopy={(event) => {
        if (isTextField(event.target)) return;
        const draft = extractSelection();
        if (!draft) return;
        setClipboard(draft);
        event.clipboardData.setData("text/plain", JSON.stringify({ format: clipboardFormat, ...draft }));
        event.preventDefault();
      }}
      onPaste={(event) => {
        if (isTextField(event.target)) return;
        const input = event.clipboardData.getData("text/plain");
        if (!input || input.length > 256 * 1024) return;
        try {
          const value = JSON.parse(input);
          if (value?.format !== clipboardFormat) return;
          paste({ graph: readGraph(value.graph), layout: readLayout(value.layout) });
          event.preventDefault();
        } catch { setNotice("Invalid graph clipboard data."); }
      }}
      onPointerUp={(event) => {
        const from = draggedWire.current;
        draggedWire.current = null;
        if (from === null) return;
        const target = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-graph-input]");
        if (target?.dataset.graphInput) connect({ from }, Number(target.dataset.graphInput));
      }}
      onPointerCancel={() => { draggedWire.current = null; }}>
      <div className="flex flex-wrap items-center gap-2" aria-label="Node palette">
        {Object.entries(nodeNames).map(([kind, label]) => (
          <button key={kind} type="button" className="field" disabled={graph.nodes.length >= nodeLimit}
            draggable onDragStart={(event) => event.dataTransfer.setData("application/x-openkontrol-node", kind)}
            onClick={() => add(kind as NodeKind)}>+ {label}</button>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-2" aria-label="Canvas editing">
        <button type="button" className="field" disabled={!history.past.length} onClick={() => stepHistory("undo")}>Undo</button>
        <button type="button" className="field" disabled={!history.future.length} onClick={() => stepHistory("redo")}>Redo</button>
        <button type="button" className="field" disabled={!selected.length} onClick={duplicate}>Duplicate</button>
        <button type="button" className="field" disabled={!selected.length} onClick={() => setClipboard(extractSelection())}>Copy</button>
        <button type="button" className="field" disabled={!clipboard} onClick={() => { if (clipboard) paste(clipboard); }}>Paste</button>
        <button type="button" className="field" disabled={!selected.length || (graph.frames?.length ?? 0) >= nodeLimit}
          onClick={frameSelection}>New frame</button>
        {activeSource && <button type="button" className="field" onClick={() => setSource(null)}>Cancel connection</button>}
      </div>
      <GraphViewport boxes={boxes} selected={selected} onSelect={setSelection} onMove={moveNodes}
        cables={makeCables} onCable={(index) => setSource({ from: graph.edges[index].from, replace: index })}
        onDrop={(event, location) => {
          const kind = event.dataTransfer.getData("application/x-openkontrol-node");
          if (hasKind(kind)) add(kind, location);
        }}>
        {({ boxes: rendered, beginMove }) => <>
          {graph.frames?.map((frame) => {
            const ids = frame.nodes.filter((id) => rendered[id]);
            if (!ids.length) return null;
            const members = ids.map((id) => rendered[id]);
            const x = Math.min(...members.map((box) => box.x)) - 14;
            const y = Math.min(...members.map((box) => box.y)) - 45;
            const right = Math.max(...members.map((box) => box.x + box.width)) + 14;
            const bottom = Math.max(...members.map((box) => box.y + box.height)) + 14;
            return <div key={frame.id} aria-label={frame.title}
              className="pointer-events-none absolute border border-[#527294] bg-[#18304944]"
              style={{ left: x, top: y, width: right - x, height: bottom - y }}>
              <div data-graph-control className="pointer-events-auto flex h-8 items-center gap-2 border-b border-[#527294] bg-[#192c43] px-2">
                <button type="button" aria-label={`Move ${frame.title}`} className="cursor-move font-bold"
                  onPointerDown={(event) => beginMove(event, String(ids[0]), ids.map(String))}>⠿</button>
                <input aria-label="Frame title" className="min-w-0 flex-1 bg-transparent font-bold"
                  key={frame.title} defaultValue={frame.title} maxLength={120} onBlur={(event) => {
                    const title = event.target.value.trim();
                    if (title && title !== frame.title) commit({
                      graph: { ...graph, frames: graph.frames?.map((item) => item.id === frame.id ? { ...item, title } : item) }, layout,
                    });
                  }} />
                <button type="button" aria-label={`Remove frame ${frame.title}`}
                  onClick={() => commit({ graph: { ...graph, frames: graph.frames?.filter((item) => item.id !== frame.id) }, layout })}>×</button>
              </div>
            </div>;
          })}
          {graph.nodes.map((node) => {
            const origin = rendered[node.id];
            const id = String(node.id);
            const isSelected = selected.includes(id);
            return (
              <article key={node.id} data-graph-control aria-label={`${nodeNames[node.kind]} ${node.id}`}
                data-selected={isSelected}
                className={`absolute border bg-[#121b2b] ${isSelected ? "border-[#70b2ff] ring-2 ring-[#70b2ff]" : "border-[#4d688c]"}`}
                style={{ left: origin.x, top: origin.y, width, height }}>
                <div className="flex items-center bg-[#233653]">
                  <button type="button" className="flex-1 px-2 py-1 text-left font-bold touch-none cursor-move"
                    aria-pressed={isSelected}
                    onFocus={() => { if (!isSelected) setSelection([id]); }}
                    onPointerDown={(event) => beginMove(event, id)}
                    onKeyDown={(event) => {
                      const offsets: Record<string, Point> = {
                        ArrowLeft: { x: -12, y: 0 }, ArrowRight: { x: 12, y: 0 },
                        ArrowUp: { x: 0, y: -12 }, ArrowDown: { x: 0, y: 12 },
                      };
                      const offset = offsets[event.key];
                      if (!offset) return;
                      event.preventDefault();
                      moveNodes(isSelected ? selected : [id], offset);
                    }}>{nodeNames[node.kind]} · {node.id}</button>
                  <button type="button" className="px-2" aria-label={`Remove node ${node.id}`}
                    onClick={() => removeNodes([node.id])}>×</button>
                </div>
                <div className="px-2 h-9">
                  {node.kind === "deck_input" && <label>Source deck{" "}
                    <select className="field" value={node.deck ?? ""} onChange={(event) => commit({
                      graph: { ...graph, nodes: graph.nodes.map((item) => item.id === node.id
                        ? { ...item, deck: event.target.value ? Number(event.target.value) : null } : item) }, layout,
                    })}>
                      <option value="">Any</option>
                      {[1, 2, 3, 4, 5, 6].map((deck) => <option key={deck}>{deck}</option>)}
                    </select>
                  </label>}
                </div>
                <div className="flex justify-between px-2">
                  <span>{node.kind !== "deck_input" && <button type="button" className="field" data-graph-input={node.id}
                    aria-label={`Connect to node ${node.id}`} disabled={!activeSource || activeSource.from === node.id}
                    onClick={() => { if (activeSource) connect(activeSource, node.id); }}>In</button>}</span>
                  {(node.kind === "deck_input" || node.kind === "require_on_air") &&
                    <button type="button" className="field" aria-pressed={activeSource?.from === node.id}
                      aria-label={`Connect from node ${node.id}`}
                      onPointerDown={(event) => {
                        if (event.button !== 0) return;
                        draggedWire.current = node.id;
                        event.currentTarget.setPointerCapture(event.pointerId);
                        setSource({ from: node.id });
                      }}
                      onLostPointerCapture={() => { draggedWire.current = null; }}
                      onClick={(event) => {
                        if (event.detail === 0) setSource(activeSource?.from === node.id ? null : { from: node.id });
                      }}>Out</button>}
                </div>
              </article>
            );
          })}
        </>}
      </GraphViewport>
      <div className="flex flex-wrap items-center gap-2 text-sm text-[var(--text-3)]">
        {selected.length > 0 && <span>{selected.length} selected</span>}
        {notice && <span role="status" className="text-[#ffcc66]">{notice}</span>}
        {activeSource && <span role="status">{activeSource.replace === undefined ? "Choose an input to connect" : "Choose a new input for this connection"}</span>}
      </div>
      <div className="flex flex-wrap gap-2" aria-label="Connections">
        {graph.edges.map(({ from, to }, index) => (
          <div className="flex items-center" key={index}>
            <button type="button" className="field" aria-label={`Rewire connection ${from} to ${to}`}
              onClick={() => setSource({ from, replace: index })}>{from} → {to}</button>
            <button type="button" className="field" aria-label={`Remove connection ${from} to ${to}`}
              onClick={() => {
                commit({ graph: { ...graph, edges: graph.edges.filter((_, i) => i !== index) }, layout });
                setSource(null);
              }}>×</button>
          </div>
        ))}
      </div>
    </div>
  );
}

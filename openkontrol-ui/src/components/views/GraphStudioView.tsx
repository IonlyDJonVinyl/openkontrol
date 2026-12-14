import { invoke } from "@tauri-apps/api/tauri";
import { useCallback, useEffect, useRef, useState, type PointerEvent } from "react";
import { Cable as RouteIcon, FileText, Library, ListTree, Play, Plus, Redo2, Square, Undo2, Zap } from "lucide-react";
import { isDesktop } from "../../lib/api";
import { DraftJournal } from "../../lib/draftJournal";
import { useDraftJournal } from "../../lib/useDraftJournal";
import { useStore } from "../../stores/useStore";
import { Button } from "../ui/Button";
import { GraphViewport, type Box, type CanvasMenuPoint } from "./GraphViewport";
import { readRouteDraft, type RouteDraft } from "./routeDraft";
import { StudioRoutes } from "./StudioRoutes";
import { addDeckLtc, isLegacyRoute, migrateLegacyRoute, readLegacyRoute } from "./studioRoutingMigration";
import { StudioQuickSetup } from "./StudioQuickSetup";
import { addWorkflow, type WorkflowSettings } from "./studioWorkflows";
import { StudioMenu, type MenuAction } from "./StudioMenu";
import { inlineSockets, nodeCategory, socketHelp } from "./studioCatalog";
import type { Cable, Point } from "./GraphWireLayer";
import { deletePreset, extractModule, inlineModule, instantiateTemplate, mergeModules, readPresets, savePreset, tempoTemplate } from "./studioModules";
import { clampPoint, createStudio, documentKey, moduleKey, readModules, readStudio, signalText, type GraphIssue, type ModuleDescriptor, type NodeDescriptor, type PortRef,
  annotationLimit, frameTitleLimit, commentTextLimit, type Signal, type SocketDescriptor, type StudioAnnotations, type StudioDocument, type StudioDraft, type StudioNode, type StudioState } from "./studioDocument";

const socketColors = { number: "#62b4ff", bool: "#7dedaf", trigger: "#ffcb6e", text: "#dda6ff" };
const width = 244;
const socketTop = 144;
const socketSpace = 36;
const commentWidth = 244;
const commentHeight = 150;
const noteId = (id: string) => "@comment:" + id;
const emptyAnnotations: StudioAnnotations = { frames: [], comments: [] };

type CreateMenu = CanvasMenuPoint & { type: "create"; source?: PortRef; insert?: string };
type EditorMenu = CreateMenu | (CanvasMenuPoint & { type: "node"; node: string }) |
  (CanvasMenuPoint & { type: "wire"; edge: string });

const nodeDefaults: Record<string, number> = {
  min: 0, max: 1, in_min: 0, in_max: 1, out_min: 0, out_max: 1,
  amount: 1, response_ms: 160, duration_ms: 250, threshold: 128, count: 4,
};

export default function GraphStudioView() {
  const { draft, setDraft, storageMessage, checkpoints, checkpoint } = useDraftJournal("openkontrol.studio-draft", readStudio, createStudio);
  const { document: graph, layout, annotations = emptyAnnotations } = draft;
  const [deviceInventory, setDeviceInventory] = useState<Record<string, string[]>>({});
  const [deviceErrors, setDeviceErrors] = useState<Record<string, string>>({});
  const [registry, setRegistry] = useState<NodeDescriptor[]>([]);
  const [moduleRegistry, setModuleRegistry] = useState<ModuleDescriptor[]>([]);
  const [presets, setPresets] = useState(() => {
    try { return readPresets(); } catch { return []; }
  });
  const [presetLabel, setPresetLabel] = useState("");
  const [presetId, setPresetId] = useState("");
  const [moduleLabel, setModuleLabel] = useState("");
  const [moduleFamily, setModuleFamily] = useState("");
  const [drawer, setDrawer] = useState<"project" | "library" | "trace" | "setup" | "routes" | null>(
    () => ["#studio/routes", "#routing"].includes(window.location.hash) ? "routes" : null,
  );
  const [menu, setMenu] = useState<EditorMenu | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState("");
  const workspace = useRef<HTMLElement>(null);
  const focusCanvas = useCallback(() => workspace.current?.querySelector<HTMLElement>("[aria-label='Graph canvas']")?.focus({ preventScroll: true }), []);
  const closeMenu = useCallback(() => { setMenu(null); setFrom(null); focusCanvas(); }, [focusCanvas]);
  function setPanel(panel: typeof drawer) { setDrawer(drawer === panel ? null : panel); }
  const [selected, setSelected] = useState<string[]>([]);
  const [focusNodes, setFocusNodes] = useState<string[]>();
  const [wire, setWire] = useState<string | null>(null);
  const [history, setHistory] = useState<{ past: StudioDraft[]; future: StudioDraft[] }>({ past: [], future: [] });
  const clipboard = useRef<StudioDraft | null>(null);
  const editingAnnotation = useRef<string | null>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const cableDrag = useRef<{ port: PortRef; x: number; y: number; moved: boolean } | null>(null);
  const ignoreCableClick = useRef(false);
  const [from, setFrom] = useState<PortRef | null>(null);
  const [issue, setIssue] = useState<{ key: string; error: GraphIssue | null } | null>(null);
  const [status, setStatus] = useState<StudioState | null>(null);
  const [checkpointId, setCheckpointId] = useState("");
  const [notice, setNotice] = useState("");
  const [pending, setPending] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const show = useStore((state) => state.show);
  const graphKey = documentKey({ document: graph, modules: draft.modules ?? [] });
  const moduleLibraryKey = documentKey(draft.modules ?? []);
  const accepted = issue?.key === graphKey && issue.error === null;
  const diagnostic = issue?.key === graphKey ? issue.error : null;
  const disarmed = !!show?.required && !show.armed && !show.handover;
  const sameGraph = status?.document != null
    && documentKey({ document: status.document, modules: status.modules ?? [] }) === graphKey;
  const manualInputAllowed = sameGraph && disarmed;
  const kinds = new Map(registry.map((kind) => [kind.kind, kind]));
  for (const entry of moduleRegistry) {
    const kind = `module:${moduleKey(entry.id, entry.revision)}`;
    kinds.set(kind, { kind, label: `${entry.label || entry.id} · r${entry.revision}`, inputs: entry.inputs,
      outputs: entry.outputs, parameters: [], source: null });
  }
  function definitionFor(node: StudioNode) {
    return kinds.get(node.kind === "module" ? `module:${moduleKey(String(node.params.module), Number(node.params.revision))}` : node.kind);
  }
  const nodeById = new Map(graph.nodes.map((node) => [node.id, node]));
  const selectedNodes = selected.filter((id) => nodeById.has(id));
  const commentIds = annotations.comments.map(({ id }) => noteId(id));
  const position = (id: string) => {
    const index = graph.nodes.findIndex((node) => node.id === id);
    const stored = Object.prototype.hasOwnProperty.call(layout, id) ? layout[id] : undefined;
    return stored ?? { x: 28 + index % 3 * 306, y: 24 + Math.floor(index / 3) * 318 };
  };

  useEffect(() => {
    if (!isDesktop) return;
    let current = true;
    invoke<NodeDescriptor[]>("studio_registry").then((descriptors) => {
      if (current) setRegistry(descriptors);
    }).catch((error) => { if (current) setNotice(String(error)); });
    return () => { current = false; };
  }, []);

  const inventoryRequired = drawer === "setup" || graph.nodes.some((node) => node.kind.startsWith("midi_") || node.kind.startsWith("ltc_out"));
  useEffect(() => {
    if (!isDesktop || !inventoryRequired) return;
    let current = true;
    const checks = [["midi_in", "studio_midi_input_ports"], ["midi_out", "routing_midi_ports"], ["ltc", "smpte_devices"]];
    async function refresh() {
      const results = await Promise.all(checks.map(async ([key, command]) => {
        try { return { key, names: await invoke<string[]>(command), error: "" }; }
        catch (error) { return { key, names: [], error: String(error) }; }
      }));
      if (current) {
        setDeviceInventory(Object.fromEntries(results.map(({ key, names }) => [key, names])));
        setDeviceErrors(Object.fromEntries(results.map(({ key, error }) => [key, error])));
      }
    }
    void refresh();
    const interval = window.setInterval(() => void refresh(), 3500);
    return () => { current = false; window.clearInterval(interval); };
  }, [inventoryRequired]);

  useEffect(() => {
    if (!isDesktop) return;
    let current = true;
    const modules = JSON.parse(moduleLibraryKey);
    if (modules.length === 0) {
      setModuleRegistry([]);
      return;
    }
    invoke<ModuleDescriptor[]>("studio_module_registry", { modules }).then((descriptors) => {
      if (current) setModuleRegistry(descriptors);
    }).catch((error) => {
      if (current) {
        setModuleRegistry([]);
        setNotice(error?.message ?? String(error));
      }
    });
    return () => { current = false; };
  }, [moduleLibraryKey]);

  useEffect(() => {
    if (!isDesktop) return;
    let current = true;
    const timer = window.setTimeout(() => {
      void invoke("studio_validate", JSON.parse(graphKey)).then(() => {
        if (current) setIssue({ key: graphKey, error: null });
      }).catch((error) => {
        if (current) setIssue({ key: graphKey, error: error && typeof error.message === "string"
          ? error as GraphIssue : { message: String(error) } });
      });
    }, 180);
    return () => { current = false; window.clearTimeout(timer); };
  }, [graphKey]);

  useEffect(() => {
    if (!isDesktop) return;
    let current = true;
    let timer: number | undefined;
    async function refresh() {
      try {
        const snapshot = await invoke<StudioState>("studio_inspect");
        if (current) setStatus(snapshot);
      } catch (error) {
        if (current) setNotice(String(error));
      } finally {
        if (current) timer = window.setTimeout(refresh, 220);
      }
    }
    void refresh();
    return () => { current = false; window.clearTimeout(timer); };
  }, []);

  function commit(next: StudioDraft, editKey: string | null = null) {
    if (editKey === null || editingAnnotation.current !== editKey) {
      setHistory({ past: [...history.past.slice(-49), draft], future: [] });
    }
    editingAnnotation.current = editKey;
    setDraft(next);
  }

  function updateAnnotations(next: StudioAnnotations, editKey: string | null = null) {
    commit({ ...draft, annotations: next }, editKey);
  }

  function addFrame(members = selectedNodes) {
    if (!members.length || annotations.frames.length >= annotationLimit) return;
    const id = crypto.randomUUID();
    updateAnnotations({ ...annotations, frames: [...annotations.frames, {
      id, title: "Frame " + (annotations.frames.length + 1), nodes: members,
    }] });
  }

  function addComment() {
    if (annotations.comments.length >= annotationLimit) return;
    const id = crypto.randomUUID();
    const anchor = selected[0] ? boxes[selected[0]] : undefined;
    const position = anchor ? { x: anchor.x + anchor.width + 26, y: anchor.y }
      : { x: 28, y: 24 + annotations.comments.length * 168 };
    updateAnnotations({ ...annotations, comments: [...annotations.comments, {
      id, text: "", position: clampPoint(position),
    }] });
    setSelected([noteId(id)]);
  }

  function moveItems(ids: string[], delta: Point) {
    const moved = new Set(ids);
    const translate = (base: Point) => clampPoint({ x: base.x + delta.x, y: base.y + delta.y });
    commit({ ...draft, layout: { ...layout, ...Object.fromEntries(ids.filter((id) => nodeById.has(id))
      .map((id) => [id, translate(position(id))])) },
      annotations: { ...annotations, comments: annotations.comments.map((note) =>
        moved.has(noteId(note.id)) ? { ...note, position: translate(note.position) } : note) } });
  }

  function undo() {
    const previous = history.past[history.past.length - 1];
    if (!previous) return;
    editingAnnotation.current = null;
    setDraft(previous);
    setHistory({ past: history.past.slice(0, -1), future: [draft, ...history.future] });
    setSelected([]);
    setFrom(null);
    setWire(null);
  }

  function redo() {
    const next = history.future[0];
    if (!next) return;
    editingAnnotation.current = null;
    setDraft(next);
    setHistory({ past: [...history.past, draft], future: history.future.slice(1) });
    setSelected([]);
    setFrom(null);
    setWire(null);
  }

  function updateGraph(edit: (document: StudioDocument) => StudioDocument) {
    commit({ ...draft, document: edit(graph) });
  }

  function addNode(kind: string, point?: Point, wiring?: { source: PortRef; input: string; edge?: StudioDocument["edges"][number]; output?: string }) {
    const definition = kinds.get(kind);
    if (!definition || graph.nodes.length >= 512) return;
    const id = crypto.randomUUID();
    let params: StudioNode["params"] = Object.fromEntries(definition.parameters.filter(({ required }) => required)
      .map(({ id, signal_type, min, text_format }) => [id, signal_type === "bool" ? false : signal_type === "text"
        ? text_format === "ipv4_unicast" ? "127.0.0.1" : text_format === "osc_path" ? "/openkontrol/signal" : ""
        : id === "port" ? 9000 : nodeDefaults[id] ?? min ?? 0]));
    if (kind.startsWith("module:")) {
      const descriptor = moduleRegistry.find((entry) => `module:${moduleKey(entry.id, entry.revision)}` === kind);
      if (!descriptor) return;
      params = { module: descriptor.id, revision: descriptor.revision };
      kind = "module";
    }
    if (kind.startsWith("ltc_out")) params.frame_rate = "25";
    const next = graph.nodes.length;
    const defaultPoint = { x: 28 + next % 3 * 306, y: 24 + Math.floor(next / 3) * 318 };
    const extra = wiring ? 1 : 0;
    if (graph.edges.length + extra > 2048) return;
    const edges = graph.edges.filter((edge) => edge.id !== wiring?.edge?.id);
    if (wiring) {
      edges.push({ id: wiring.edge?.id ?? crypto.randomUUID(), from: wiring.source, to: { node: id, socket: wiring.input } });
      if (wiring.edge && wiring.output) {
        edges.push({ id: crypto.randomUUID(), from: { node: id, socket: wiring.output }, to: wiring.edge.to });
      }
    }
    commit({ ...draft, document: { ...graph, edges, nodes: [...graph.nodes, { id, kind, params }] },
      layout: { ...layout, [id]: clampPoint(point ?? defaultPoint) } });
    setFrom(null);
    setWire(null);
    setSelected([id]);
  }

  function removeNodes(selected: string[]) {
    const ids = new Set(selected);
    if (!ids.size) return;
    const nodes = graph.nodes.filter((node) => !ids.has(node.id));
    commit({
      ...draft,
      document: { ...graph, nodes, edges: graph.edges.filter((edge) => !ids.has(edge.from.node) && !ids.has(edge.to.node)) },
      layout: Object.fromEntries(nodes.map(({ id }) => [id, position(id)])),
      nodeLabels: Object.fromEntries(Object.entries(draft.nodeLabels ?? {}).filter(([id]) => !ids.has(id))),
      annotations: {
        frames: annotations.frames.map((frame) => ({ ...frame, nodes: frame.nodes.filter((id) => !ids.has(id)) }))
          .filter((frame) => frame.nodes.length),
        comments: annotations.comments.filter(({ id }) => !ids.has(noteId(id))),
      },
    });
    setSelected((selected) => selected.filter((node) => !ids.has(node)));
    if (from && ids.has(from.node)) setFrom(null);
  }

  function selectionDocument(selection = selected): StudioDraft | null {
    const ids = new Set(selection);
    const nodes = graph.nodes.filter((node) => ids.has(node.id));
    const comments = annotations.comments.filter(({ id }) => ids.has(noteId(id)));
    if (!nodes.length && !comments.length) return null;
    return {
      document: { ...graph, nodes, edges: graph.edges.filter(({ from, to }) => ids.has(from.node) && ids.has(to.node)) },
      layout: Object.fromEntries(nodes.map(({ id }) => [id, position(id)])),
      annotations: { frames: annotations.frames.filter((frame) => frame.nodes.every((id) => ids.has(id))), comments },
      modules: draft.modules,
      nodeLabels: Object.fromEntries(Object.entries(draft.nodeLabels ?? {}).filter(([id]) => ids.has(id))),
    };
  }

  function copy(ids = selected) {
    const selection = selectionDocument(ids);
    if (!selection) return;
    clipboard.current = selection;
    void navigator.clipboard?.writeText(JSON.stringify(selection)).catch(() => {});
  }

  function paste(source: StudioDraft | null) {
    if (!source) return;
    const pasted = source.annotations ?? emptyAnnotations;
    if (graph.nodes.length + source.document.nodes.length > 512 || graph.edges.length + source.document.edges.length > 2048
      || annotations.frames.length + pasted.frames.length > annotationLimit
      || annotations.comments.length + pasted.comments.length > annotationLimit) {
      setNotice("Paste exceeds the project limits.");
      return;
    }
    let modules;
    try { modules = mergeModules(draft.modules ?? [], source.modules ?? []); }
    catch (error) { setNotice(String(error)); return; }
    const remap = new Map(source.document.nodes.map(({ id }) => [id, crypto.randomUUID()]));
    const nodes = source.document.nodes.map((node) => ({ ...node, id: remap.get(node.id)! }));
    const edges = source.document.edges.flatMap(({ from, to }) => {
      const a = remap.get(from.node);
      const b = remap.get(to.node);
      return a && b ? [{ id: crypto.randomUUID(), from: { ...from, node: a }, to: { ...to, node: b } }] : [];
    });
    const points = [...source.document.nodes.map(({ id }) => source.layout[id]?.x ?? 0),
      ...pasted.comments.map(({ position }) => position.x)];
    if (!points.length) return;
    const spacing = Math.max(...points) - Math.min(...points) + width + 36;
    const moved = Object.fromEntries(source.document.nodes.map(({ id }) => {
      const point = source.layout[id] ?? { x: 0, y: 0 };
      return [remap.get(id)!, clampPoint({ x: point.x + spacing, y: point.y })];
    }));
    const frames = pasted.frames.map((frame) => ({ ...frame, id: crypto.randomUUID(),
      nodes: frame.nodes.map((id) => remap.get(id)!) }));
    const comments = pasted.comments.map((comment) => ({
      ...comment, id: crypto.randomUUID(),
      position: clampPoint({ ...comment.position, x: comment.position.x + spacing }),
    }));
    const labels = Object.fromEntries(Object.entries(source.nodeLabels ?? {}).flatMap(([old, label]) => {
      const id = remap.get(old);
      return id ? [[id, label]] : [];
    }));
    commit({ ...draft, modules, nodeLabels: { ...draft.nodeLabels, ...labels },
      document: { ...graph, nodes: [...graph.nodes, ...nodes], edges: [...graph.edges, ...edges] },
      layout: { ...layout, ...moved }, annotations: { frames: [...annotations.frames, ...frames],
        comments: [...annotations.comments, ...comments] } });
    setSelected([...nodes.map(({ id }) => id), ...comments.map(({ id }) => noteId(id))]);
  }

  async function pasteFromClipboard() {
    let source = clipboard.current;
    try {
      const text = await navigator.clipboard?.readText();
      if (text && text.length <= 1_048_576) source = readStudio(JSON.parse(text));
    } catch {
      // WebView clipboard permission varies. The local graph clipboard remains available.
    }
    if (draftRef.current === draft) paste(source);
  }

  function removeWire() {
    if (!wire) return;
    updateGraph((graph) => ({ ...graph, edges: graph.edges.filter(({ id }) => id !== wire) }));
    setWire(null);
  }

  function connect(node: StudioNode, socket: SocketDescriptor, sourcePort = from, existing = wire) {
    if (!sourcePort || sourcePort.node === node.id || (graph.edges.length >= 2048 && !existing)) return;
    const source = nodeById.get(sourcePort.node);
    const output = source && definitionFor(source)?.outputs.find((port) => port.id === sourcePort.socket);
    if (output?.signal_type !== socket.signal_type) {
      setNotice("These sockets use different signal types.");
      return;
    }
    const occupied = graph.edges.find((edge) => edge.to.node === node.id && edge.to.socket === socket.id);
    if (occupied && occupied.id !== existing) {
      setNotice("Disconnect the existing wire before connecting to this input.");
      return;
    }
    const connection = { id: existing ?? crypto.randomUUID(), from: sourcePort, to: { node: node.id, socket: socket.id } };
    updateGraph((graph) => ({ ...graph, edges: existing
      ? graph.edges.map((edge) => edge.id === existing ? connection : edge)
      : [...graph.edges, connection] }));
    setFrom(null);
    setWire(null);
    setNotice("");
  }

  function startWire(event: PointerEvent<HTMLButtonElement>, port: PortRef) {
    if (event.button !== 0) return;
    ignoreCableClick.current = false;
    cableDrag.current = { port, x: event.clientX, y: event.clientY, moved: false };
    setWire(null);
    setFrom(port);
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function endWire(event: PointerEvent<HTMLButtonElement>, world: (point: { clientX: number; clientY: number }) => Point) {
    const drag = cableDrag.current;
    cableDrag.current = null;
    if (!drag?.moved) return;
    ignoreCableClick.current = true;
    const target = window.document.elementFromPoint(event.clientX, event.clientY);
    const input = target?.closest<HTMLElement>("[data-studio-input]");
    const node = nodeById.get(input?.dataset.studioNode ?? "");
    const socket = node && definitionFor(node)?.inputs.find(({ id }) => id === input?.dataset.studioInput);
    if (node && socket) connect(node, socket, drag.port, null);
    else if (target?.closest(".graph-surface") && !target.closest("[data-graph-control]")) {
      setMenu({ type: "create", source: drag.port, screen: { x: event.clientX, y: event.clientY }, world: world(event) });
    } else setFrom(null);
  }

  function sourceType(ref: PortRef) {
    const node = nodeById.get(ref.node);
    return node && definitionFor(node)?.outputs.find((output) => output.id === ref.socket)?.signal_type;
  }

  function catalogFor(current: CreateMenu) {
    const definitions = [...kinds.values()];
    const type = current.source && sourceType(current.source);
    if (!current.source) return definitions;
    if (!type) return [];
    return definitions.filter((node) => current.insert ? inlineSockets(node, type) :
      node.inputs.some((input) => input.signal_type === type));
  }

  function addFromMenu(current: CreateMenu, kind: string) {
    if (!current.source) { addNode(kind, current.world); return; }
    const definition = kinds.get(kind);
    const type = sourceType(current.source);
    if (!definition || !type) return;
    if (current.insert) {
      const edge = graph.edges.find(({ id }) => id === current.insert);
      const sockets = inlineSockets(definition, type);
      if (!edge || !sockets) return;
      addNode(kind, current.world, { source: edge.from, input: sockets.input.id, edge, output: sockets.output.id });
    } else {
      const input = definition.inputs.find((input) => input.signal_type === type);
      if (input) addNode(kind, current.world, { source: current.source, input: input.id });
    }
  }

  function openAdd(point: CanvasMenuPoint) {
    setMenu({ ...point, type: "create" });
  }

  function canvasMenu(point: CanvasMenuPoint) {
    if (point.node) {
      setWire(null);
      setFrom(null);
      if (!selected.includes(point.node)) setSelected([point.node]);
      setMenu({ ...point, type: "node", node: point.node });
      return;
    }
    const edge = point.wire === undefined ? null : graph.edges[point.wire];
    if (edge) {
      setWire(edge.id);
      setSelected([]);
      setMenu({ ...point, type: "wire", edge: edge.id });
    } else openAdd(point);
  }

  function contextActions(current: Exclude<EditorMenu, CreateMenu>): MenuAction[] {
    if (current.type === "wire") {
      const edge = graph.edges.find(({ id }) => id === current.edge);
      return edge ? [
        { name: "Insert node", run: () => setMenu({ type: "create", screen: current.screen, world: current.world, source: edge.from, insert: edge.id }),
          disabled: !sourceType(edge.from) },
        { name: "Rewire", run: () => { setWire(edge.id); setFrom(edge.from); } },
        { name: "Remove connection", shortcut: "Delete", run: () => {
          updateGraph((graph) => ({ ...graph, edges: graph.edges.filter(({ id }) => id !== edge.id) }));
          setWire(null); setFrom(null);
        } },
      ] : [];
    }
    const node = nodeById.get(current.node);
    if (!node) return [];
    const members = selected.includes(node.id) ? selected : [node.id];
    const bypass = node.params._bypass === true;
    return [
      { name: "Duplicate", shortcut: "Ctrl+D", run: () => paste(selectionDocument(members)) },
      { name: "Copy", shortcut: "Ctrl+C", run: () => copy(members) },
      { name: "Rename", shortcut: "F2", run: () => rename(node.id) },
      { name: bypass ? "Enable processing" : "Bypass", shortcut: "M", disabled: !definitionFor(node)?.bypassable,
        run: () => setParameter(node.id, "_bypass", bypass ? undefined : true) },
      { name: "Disconnect", disabled: !graph.edges.some((edge) => edge.from.node === node.id || edge.to.node === node.id),
        run: () => updateGraph((graph) => ({ ...graph, edges: graph.edges.filter((edge) =>
          edge.from.node !== node.id && edge.to.node !== node.id) })) },
      { name: "Group in frame", shortcut: "Ctrl+J", run: () => addFrame(members.filter((id) => nodeById.has(id))) },
      { name: "Delete", shortcut: "Delete", run: () => removeNodes(members) },
    ];
  }

  function nodeLabel(id: string) {
    const value = draft.nodeLabels?.[id];
    return typeof value === "string" ? value : undefined;
  }

  function rename(id: string) { setNameDraft(nodeLabel(id) ?? ""); setRenaming(id); }

  function applyName() {
    if (!renaming) return;
    const labels = { ...draft.nodeLabels };
    const name = nameDraft.trim();
    if (name) labels[renaming] = name; else delete labels[renaming];
    commit({ ...draft, nodeLabels: labels });
    setRenaming(null);
    focusCanvas();
  }

  function setParameter(id: string, parameter: string, value: number | boolean | string | undefined) {
    updateGraph((graph) => ({ ...graph, nodes: graph.nodes.map((node) => {
      if (node.id !== id) return node;
      const params = { ...node.params };
      if (value === undefined) delete params[parameter];
      else params[parameter] = value;
      return { ...node, params };
    }) }));
  }

  async function install(next = draft) {
    if (!disarmed || pending || !status || status.restoring) return;
    setPending(true);
    try {
      await invoke<number>("studio_install", { document: next.document,
        modules: next.modules ?? [], expectedGeneration: status.generation });
      setNotice("Graph installed. Arm the show when ready.");
    } catch (error) {
      setNotice(String(error));
    } finally {
      setPending(false);
    }
  }

  async function createWorkflow(settings: WorkflowSettings, deploy: boolean) {
    try {
      const next = addWorkflow(draft, settings);
      commit(next);
      const added = next.document.nodes.slice(graph.nodes.length).map(({ id }) => id);
      setSelected(added);
      setFocusNodes(added);
      setFrom(null);
      setWire(null);
      setDrawer(null);
      focusCanvas();
      if (deploy) await install(next);
      else setNotice("Workflow added to the draft. Run graph to install it.");
    } catch (error) {
      setNotice(error instanceof Error ? error.message : String(error));
    }
  }

  async function stop() {
    if (!status?.document) return;
    setPending(true);
    try {
      await invoke("studio_stop", { generation: status.generation });
      setNotice("Graph stopped.");
    } catch (error) {
      setNotice(String(error));
    } finally {
      setPending(false);
    }
  }

  async function feed(node: string, signal: Signal) {
    if (!status || !manualInputAllowed) return;
    try {
      await invoke("studio_input", { generation: status.generation, node, signal });
    } catch (error) {
      setNotice(String(error));
    }
  }

  function showMigrated(next: StudioDraft) {
    commit(next);
    const added = next.document.nodes.slice(graph.nodes.length).map(({ id }) => id);
    setSelected(added);
    setFocusNodes(added);
    setWire(null);
    setFrom(null);
    setDrawer(null);
    setNotice("Legacy route added. Run graph while disarmed to transfer ownership.");
    focusCanvas();
  }

  function loadInstalledDraft() {
    if (!status?.document) return;
    try {
      const next = readStudio({ document: status.document, modules: status.modules ?? [],
        layout: status.document.id === graph.id ? layout : {} });
      commit(next);
      setSelected([]);
      setFrom(null);
      setWire(null);
      setNotice("Installed graph copied to draft. Undo restores your previous draft.");
      focusCanvas();
    } catch (error) { setNotice(String(error)); }
  }

  function migrateLtc(destination: Parameters<typeof addDeckLtc>[1]) {
    try { showMigrated(addDeckLtc(draft, destination)); }
    catch (error) { setNotice(String(error)); }
  }

  async function importLegacy(route: RouteDraft) {
    showMigrated(await migrateLegacyRoute(draft, route));
  }

  async function recoverLegacy() {
    try {
      const { entries } = new DraftJournal(window.localStorage, "openkontrol.route-draft", readRouteDraft).read();
      const saved = entries[0]?.record.draft;
      if (!saved) throw new Error("No legacy routing draft is saved on this computer.");
      await importLegacy(saved);
    } catch (error) { setNotice(String(error)); }
  }

  async function open(file: File) {
    try {
      if (file.size > 1_048_576) throw new Error("Project file exceeds 1 MB");
      const fileData = JSON.parse(await file.text());
      if (isLegacyRoute(fileData)) {
        await importLegacy(readLegacyRoute(fileData));
        return;
      }
      if (fileData?.kind === "openkontrol_module_library") {
        const modules = mergeModules(draft.modules ?? [], readModules(fileData.modules));
        if (isDesktop) await invoke("studio_module_registry", { modules });
        commit({ ...draft, modules });
      } else {
        commit(fileData?.kind === "openkontrol_template" ? instantiateTemplate(fileData.project) : readStudio(fileData));
      }
      setSelected([]);
      setWire(null);
      setFrom(null);
      setNotice(`Opened ${file.name}`);
    } catch (error) {
      setNotice(String(error));
    }
  }

  function publishModule() {
    if ((draft.modules?.length ?? 0) >= 128) return;
    try {
      const label = moduleLabel.trim() || moduleRegistry.find((entry) => entry.id === moduleFamily)?.label || "Subgraph";
      const { draft: next, instance } = extractModule(draft, selected, label, moduleFamily || undefined);
      commit(next);
      setSelected([instance.id]);
      setFrom(null);
      setWire(null);
      setNotice(`Published ${label} revision ${instance.params.revision}.`);
    } catch (error) {
      setNotice(String(error));
    }
  }

  const selectedNode = selected.length === 1 ? nodeById.get(selected[0]) : undefined;
  const preset = presets.find(({ id }) => id === presetId);
  function storePreset() {
    if (!selectedNode) return;
    try {
      const next = savePreset(presets, presetLabel, selectedNode);
      setPresets(next);
      setPresetId(next[0].id);
      setNotice(`Saved preset ${next[0].label}.`);
    } catch (error) {
      setNotice(String(error));
    }
  }

  function applyPreset() {
    if (!selectedNode || !preset || preset.node.kind !== selectedNode.kind) return;
    updateGraph((graph) => ({ ...graph, nodes: graph.nodes.map((node) => node.id === selectedNode.id
      ? { ...node, params: { ...preset.node.params } } : node) }));
    setNotice(`Applied preset ${preset.label}.`);
  }

  function ungroup() {
    if (!selectedNode) return;
    try {
      const result = inlineModule(draft, selectedNode);
      commit(result.draft);
      setSelected(result.nodes.map(({ id }) => id));
      setFrom(null);
      setWire(null);
    } catch (error) {
      setNotice(String(error));
    }
  }

  function download(value: unknown, filename: string) {
    const url = URL.createObjectURL(new Blob([JSON.stringify(value, null, 2)], { type: "application/json" }));
    const link = window.document.createElement("a");
    link.href = url;
    link.download = filename;
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  const boxes: Record<string, Box> = Object.fromEntries(graph.nodes.map((node) => {
    const { id } = node;
    const definition = definitionFor(node);
    return [id, { ...position(id), width, height: 128 + socketSpace * Math.max(
      1, definition?.inputs.length ?? 0, definition?.outputs.length ?? 0,
    ) }];
  }));

  for (const comment of annotations.comments) {
    boxes[noteId(comment.id)] = { ...comment.position, width: commentWidth, height: commentHeight };
  }

  function endpoint(port: PortRef, output: boolean, positions: Record<string, Box>) {
    const node = nodeById.get(port.node);
    const box = positions[port.node];
    const definition = node && definitionFor(node);
    const sockets = output ? definition?.outputs : definition?.inputs;
    const index = sockets?.findIndex(({ id }) => id === port.socket) ?? -1;
    if (!box || !sockets || index < 0) return null;
    return { point: { x: box.x + (output ? width : 0), y: box.y + socketTop + index * socketSpace },
      type: sockets[index].signal_type };
  }

  const recentPulses = new Set<string>();
  if (sameGraph && status?.elapsed_ms != null) {
    for (const event of status.trace ?? []) {
      if (status.elapsed_ms - event.time_ms > 350) continue;
      for (const { port, after } of event.changes) {
        if (after?.type === "trigger") recentPulses.add(`${port.node}/${port.socket}`);
      }
    }
  }

  function liveSignal(port: PortRef): Signal | undefined {
    if (!sameGraph) return;
    const signal = status?.values?.[port.node]?.[port.socket];
    return signal ?? (recentPulses.has(`${port.node}/${port.socket}`) ? { type: "trigger" } : undefined);
  }

  function cables(positions: Record<string, Box>, cursor: Point | null) {
    const result: Cable[] = graph.edges.flatMap((edge, index) => {
      const start = endpoint(edge.from, true, positions);
      const end = endpoint(edge.to, false, positions);
      if (!start || !end) return [];
      const active = liveSignal(edge.from);
      return [{ index, from: start.point, to: end.point, muted: !active,
        color: diagnostic?.edge === edge.id ? "#ff765e" : wire === edge.id ? "#fff5ce" : active ? socketColors[start.type] : undefined }];
    });
    const start = from && endpoint(from, true, positions);
    if (start && cursor) result.push({ index: -1, from: start.point, to: cursor, preview: true, color: socketColors[start.type] });
    return result;
  }

  function displayNode(id: string) {
    const node = nodeById.get(id);
    return nodeLabel(id) ?? (node ? definitionFor(node)?.label ?? node.kind : id);
  }

  return (
    <section ref={workspace} className="studio-workspace" aria-label="Graph Studio" onKeyDown={(event) => {
      if ((event.target as HTMLElement).closest("input, select, textarea, [contenteditable='true']")) return;
      const key = event.key.toLowerCase();
      const modifier = event.metaKey || event.ctrlKey;
      if (modifier && key === "z") event.shiftKey ? redo() : undo();
      else if (modifier && key === "y") redo();
      else if (modifier && key === "d") paste(selectionDocument());
      else if (modifier && key === "c") copy();
      else if (modifier && key === "v") void pasteFromClipboard();
      else if (modifier && key === "j") addFrame();
      else if (modifier && key === "o") fileInput.current?.click();
      else if (modifier && key === "s") download(draft, "openkontrol-graph.json");
      else if (!modifier && key === "f2" && selectedNodes.length === 1) rename(selectedNodes[0]);
      else if (!modifier && key === "m" && selectedNodes.length === 1) {
        const node = nodeById.get(selectedNodes[0]);
        if (node && definitionFor(node)?.bypassable) setParameter(node.id, "_bypass", node.params._bypass ? undefined : true);
      }
      else if (modifier && key === "a") setSelected([...graph.nodes.map(({ id }) => id), ...commentIds]);
      else if (key === "delete" || key === "backspace") wire ? removeWire() : removeNodes(selected);
      else if (key === "escape") { if (renaming) setRenaming(null); else { setFrom(null); setWire(null); setSelected([]); } }
      else return;
      event.preventDefault();
    }}>
      {Object.entries(deviceInventory).map(([kind, names]) => <datalist key={kind} id={`studio-devices-${kind}`}>
        {[...new Set(names)].map((name) => <option key={name} value={name} />)}
      </datalist>)}
      {drawer === "setup" && <aside className="studio-drawer studio-setup" aria-label="Quick Setup">
        <header><h2>Quick Setup</h2><button type="button" aria-label="Close Quick Setup" onClick={() => setDrawer(null)}>×</button></header>
        <StudioQuickSetup inventory={deviceInventory} errors={deviceErrors} pending={pending} canRun={isDesktop && disarmed && !!status && !status.restoring} onCreate={createWorkflow} />
      </aside>}
      {drawer === "routes" && <aside className="studio-drawer" aria-label="Active routes">
        <header><h2>Active routes</h2><button type="button" aria-label="Close Active routes" onClick={() => setDrawer(null)}>×</button></header>
        <StudioRoutes onLoadInstalled={loadInstalledDraft} draftMatches={sameGraph} onMigrateLtc={migrateLtc} onOpen={() => fileInput.current?.click()} onReadSaved={() => void recoverLegacy()} />
      </aside>}
      {drawer === "project" && <aside className="studio-drawer" aria-label="Graph project">
        <header><h2>Project</h2><button type="button" aria-label="Close project panel" onClick={() => setDrawer(null)}>×</button></header>
      <div className="studio-panel-actions">
        <Button onClick={() => { commit(createStudio()); setSelected([]); setFrom(null); setWire(null); }}>New graph</Button>
        <Button onClick={() => fileInput.current?.click()}>Open project</Button>
        <Button onClick={() => download(draft, "openkontrol-graph.json")}>Save project</Button>
        <Button onClick={() => {
          try { download({ kind: "openkontrol_template", project: instantiateTemplate(draft) }, "openkontrol-template.json"); }
          catch (error) { setNotice(String(error)); }
        }}>Export workflow template</Button>
        <Button onClick={() => { commit(tempoTemplate()); setSelected([]); setFrom(null); setWire(null); }}>Tempo example</Button>
        <Button onClick={checkpoint}>Save checkpoint</Button>
        {checkpoints.length > 0 && <>
          <select className="field" aria-label="Checkpoint" value={checkpointId} onChange={(event) => setCheckpointId(event.target.value)}>
            <option value="">Select checkpoint</option>
            {checkpoints.map(({ revision, savedAt }) => <option key={revision} value={revision}>
              {revision} · {new Date(savedAt).toLocaleString()}
            </option>)}
          </select>
          <Button disabled={!checkpointId} onClick={() => {
            const saved = checkpoints.find(({ revision }) => String(revision) === checkpointId);
            if (!saved) return;
            commit(saved.draft);
            setSelected([]);
            setWire(null);
            setFrom(null);
            setNotice(`Restored checkpoint ${saved.revision}.`);
          }}>Restore checkpoint</Button>
        </>}
      </div>
      </aside>}
      {drawer === "library" && <aside className="studio-drawer" aria-label="Graph library">
        <header><h2>Library</h2><button type="button" aria-label="Close library panel" onClick={() => setDrawer(null)}>×</button></header>
      <details className="studio-panel-section" aria-label="Module library">
        <summary className="cursor-pointer">Module library</summary>
        <div className="flex flex-wrap items-center gap-2 pt-2">
          <input className="field" aria-label="Module name" value={moduleLabel} maxLength={120}
            onChange={(event) => setModuleLabel(event.target.value)} />
          <select className="field" aria-label="Module family" value={moduleFamily} onChange={(event) => setModuleFamily(event.target.value)}>
            <option value="">New module</option>
            {[...new Map(moduleRegistry.map((entry) => [entry.id, entry])).values()].map((entry) =>
              <option key={entry.id} value={entry.id}>{entry.label || entry.id}</option>)}
          </select>
          <Button disabled={!isDesktop || !selected.some((id) => nodeById.has(id))}
            onClick={publishModule}>Publish selected as module</Button>
          <Button disabled={selectedNode?.kind !== "module"} onClick={ungroup}>Ungroup module</Button>
          <Button disabled={!draft.modules?.length} onClick={() => download({
            kind: "openkontrol_module_library", modules: draft.modules,
          }, "openkontrol-modules.json")}>Export module library</Button>
        </div>
        <ul>{moduleRegistry.map((entry) => <li key={moduleKey(entry.id, entry.revision)}>
          {entry.label || entry.id} · r{entry.revision} · {entry.inputs.length} in / {entry.outputs.length} out
        </li>)}</ul>
      </details>
      <details className="studio-panel-section" aria-label="Node presets">
        <summary className="cursor-pointer">Node presets</summary>
        <p className="studio-panel-copy">Save or apply the settings of a single node.</p>
        <div className="flex flex-wrap items-center gap-2 pt-2">
          <input className="field" aria-label="Preset name" value={presetLabel} maxLength={100}
            onChange={(event) => setPresetLabel(event.target.value)} />
          <Button disabled={!selectedNode || selectedNode.kind === "module" || !presetLabel.trim()}
            onClick={storePreset}>Save selected node preset</Button>
          <select className="field" aria-label="Preset" value={presetId} onChange={(event) => setPresetId(event.target.value)}>
            <option value="">Select preset</option>
            {presets.map((item) => <option key={item.id} value={item.id}>{item.label}</option>)}
          </select>
          <Button disabled={!preset || preset.node.kind !== selectedNode?.kind} onClick={applyPreset}>Apply preset</Button>
          <Button disabled={!preset} onClick={() => {
            try { setPresets(deletePreset(presets, presetId)); setPresetId(""); }
            catch (error) { setNotice(String(error)); }
          }}>Delete preset</Button>
        </div>
      </details>
      </aside>}
      <header className="studio-topbar">
        <h1>Graph Studio</h1>
        <div className="studio-tools">
          <button type="button" className="studio-quick-button" aria-pressed={drawer === "setup"} onClick={() => setPanel("setup")}><Zap size={15} /><span>Quick Setup</span></button>
          <button type="button" title="Active routes" aria-label="Active routes" aria-pressed={drawer === "routes"} onClick={() => setPanel("routes")}><RouteIcon size={15} /><span>Routes</span></button>
          <button type="button" aria-label="Project" aria-pressed={drawer === "project"} title="Project" onClick={() => setPanel("project")}><FileText size={15} /> Project</button>
          <button type="button" aria-label="Library" aria-pressed={drawer === "library"} title="Modules and presets" onClick={() => setPanel("library")}><Library size={15} /> Library</button>
          <button type="button" aria-label="Trace" aria-pressed={drawer === "trace"} title="Event trace" onClick={() => setPanel("trace")}><ListTree size={15} /> Trace</button>
        </div>
        {isDesktop && <div className="studio-tools studio-transport">
          <button type="button" className="studio-run" disabled={!accepted || !status || status.restoring || !disarmed || pending}
            onClick={() => void install()} title="Install this graph while disarmed"><Play size={15} /> Run graph</button>
          <button type="button" disabled={!status?.document || !disarmed || pending} onClick={() => void stop()}><Square size={14} /> Stop graph</button>
        </div>}
      </header>
      <input type="file" accept=".json,application/json" hidden ref={fileInput} onChange={(event) => {
        if (event.target.files?.[0]) void open(event.target.files[0]);
        event.target.value = "";
      }} />
      <GraphViewport key={graph.id} cameraKey={graph.id} focusNodes={focusNodes} immersive onContext={canvasMenu} onAdd={openAdd} tracking={!!from} toolbar={(addAtCursor) => <>
        <button type="button" className="studio-add" title="Add node (Shift+A)" disabled={!kinds.size} onClick={addAtCursor}><Plus size={16} /> Add node</button>
        <button type="button" aria-label="Undo" title="Undo (Ctrl+Z)" onClick={undo} disabled={!history.past.length}><Undo2 size={16} /></button>
        <button type="button" aria-label="Redo" title="Redo (Ctrl+Shift+Z)" onClick={redo} disabled={!history.future.length}><Redo2 size={16} /></button>
        <button type="button" onClick={() => addFrame()} disabled={!selectedNodes.length || annotations.frames.length >= annotationLimit}>New frame</button>
        <button type="button" onClick={addComment} disabled={annotations.comments.length >= annotationLimit}>New comment</button>
      </>} boxes={boxes} selected={selected} onSelect={(ids) => { setSelected(ids); setWire(null); }}
        onMove={moveItems} cables={cables} onCable={(index) => {
          setWire(graph.edges[index]?.id ?? null);
          setSelected([]);
        }} onDrop={(event, point) => addNode(event.dataTransfer.getData("application/x-openkontrol-node"), point)}>
        {({ boxes, beginMove, world }) => <>
          {annotations.frames.map((frame) => {
            const members = frame.nodes.map((id) => boxes[id]).filter(Boolean);
            if (!members.length) return null;
            const x = Math.min(...members.map((box) => box.x)) - 14;
            const y = Math.min(...members.map((box) => box.y)) - 42;
            const right = Math.max(...members.map((box) => box.x + box.width)) + 14;
            const bottom = Math.max(...members.map((box) => box.y + box.height)) + 14;
            return <section key={frame.id} aria-label={frame.title || "Untitled frame"}
              className="pointer-events-none absolute border border-[#527294] bg-[#18304944]"
              style={{ left: x, top: y, width: right - x, height: bottom - y }}>
              <div data-graph-control className="pointer-events-auto flex h-8 items-center gap-2 border-b border-[#527294] bg-[#192c43] px-2">
                <button type="button" aria-label={`Move ${frame.title || "frame"}`} className="cursor-move font-bold"
                  onPointerDown={(event) => beginMove(event, frame.nodes[0], frame.nodes)}>⠿</button>
                <input aria-label="Frame title" className="min-w-0 flex-1 bg-transparent font-bold"
                  value={frame.title} maxLength={frameTitleLimit} placeholder="Untitled frame"
                  onBlur={() => { editingAnnotation.current = null; }}
                  onChange={(event) => {
                    const title = event.target.value;
                    updateAnnotations({ ...annotations, frames: annotations.frames.map((item) =>
                      item.id === frame.id ? { ...item, title } : item) }, frame.id);
                  }} />
                <button type="button" aria-label={`Remove ${frame.title || "frame"}`}
                  onClick={() => updateAnnotations({ ...annotations, frames: annotations.frames.filter(({ id }) => id !== frame.id) })}>×</button>
              </div>
            </section>;
          })}
          {annotations.comments.map((comment) => {
            const id = noteId(comment.id);
            const box = boxes[id];
            return <article key={id} data-graph-control aria-label="Graph comment"
              className={`absolute z-30 flex flex-col border bg-[#28231a] ${selected.includes(id) ? "border-[#ffe2a3]" : "border-[#806630]"}`}
              style={{ left: box.x, top: box.y, width: box.width, height: box.height }}>
              <header className="flex bg-[#493a22]">
                <button type="button" className="flex-1 cursor-move px-2 py-1 text-left font-bold"
                  onPointerDown={(event) => beginMove(event, id)}>Comment</button>
                <button type="button" className="px-3" aria-label="Remove comment" onClick={() => removeNodes([id])}>×</button>
              </header>
              <textarea className="min-h-0 flex-1 resize-none bg-transparent p-2"
                aria-label="Comment text" placeholder="Add a note about this patch…" maxLength={commentTextLimit}
                value={comment.text} onBlur={() => { editingAnnotation.current = null; }}
                onChange={(event) => {
                  const text = event.target.value;
                  updateAnnotations({ ...annotations, comments: annotations.comments.map((item) =>
                    item.id === comment.id ? { ...item, text } : item) }, comment.id);
                }} />
            </article>;
          })}
          {graph.nodes.map((node) => {
            const definition = definitionFor(node);
            const origin = boxes[node.id];
            const editable = node.kind.startsWith("input_") ? definition?.source : null;
            const name = displayNode(node.id);
            const bypass = node.params._bypass === true;
            return <article key={node.id} data-graph-control aria-label={name} data-node-id={node.id}
              onPointerDown={(event) => {
                if (!(event.target as HTMLElement).closest("button, input, select, textarea, label")) beginMove(event, node.id);
              }}
              className="studio-node"
              data-selected={selected.includes(node.id)} data-invalid={diagnostic?.node === node.id} data-bypass={bypass}
              data-category={nodeCategory(definition?.kind ?? node.kind, definition?.category)}
              style={{ left: origin.x, top: origin.y, width }}>
              <header className="studio-node-header">
                <button type="button" className="studio-node-title" title={definition?.description ?? name}
                  onPointerDown={(event) => beginMove(event, node.id)}>{name}</button>
                {bypass && <span className="studio-bypass" aria-label="Bypassed">BYP</span>}
                <button type="button" className="px-3" aria-label={`Remove ${definition?.label ?? node.kind}`}
                  onClick={() => removeNodes([node.id])}>×</button>
              </header>
              <div className="h-[88px] overflow-auto px-2 py-2">
                {definition?.parameters.map((param) => <label key={param.id} className="flex items-center justify-between gap-2">
                  <span>{param.id}</span>
                  {param.signal_type === "bool"
                    ? <input type="checkbox" checked={node.params[param.id] === true}
                      onChange={(event) => setParameter(node.id, param.id, event.target.checked)} />
                    : param.signal_type === "text"
                    ? <input className="field w-36" type="text" maxLength={2048} value={String(node.params[param.id] ?? "")}
                      list={node.kind.startsWith("ltc_out") && param.id === "device" ? "studio-devices-ltc"
                        : param.id === "port" && node.kind.startsWith("midi_in_") ? "studio-devices-midi_in"
                        : param.id === "port" && node.kind.startsWith("midi_out_") ? "studio-devices-midi_out" : undefined}
                      onChange={(event) => setParameter(node.id, param.id, !param.required && !event.target.value ? undefined : event.target.value)} />
                    : <input className="field w-28" type="number" value={node.params[param.id] !== undefined ? Number(node.params[param.id]) : param.required ? param.min ?? 0 : ""}
                      min={param.min ?? undefined} max={param.max ?? undefined} step={param.integer ? 1 : "any"}
                      onChange={(event) => {
                        if (!param.required && !event.target.value) setParameter(node.id, param.id, undefined);
                        else if (Number.isFinite(event.target.valueAsNumber)) setParameter(node.id, param.id, event.target.valueAsNumber);
                      }} />}
                </label>)}
                {editable === "trigger" && <Button disabled={!manualInputAllowed} onClick={() => void feed(node.id, { type: "trigger" })}>Pulse</Button>}
                {editable === "bool" && <label>Send level <input type="checkbox" disabled={!manualInputAllowed}
                  onChange={(event) => void feed(node.id, { type: "bool", value: event.target.checked })} /></label>}
                {editable === "text" && <label>Send text <input className="field w-36" type="text" maxLength={1024}
                  disabled={!manualInputAllowed} onBlur={(event) => void feed(node.id, { type: "text", value: event.target.value })} /></label>}
                {editable === "number" && <label>Send level <input className="field w-28" type="number" step="any"
                  disabled={!manualInputAllowed} onChange={(event) => { if (Number.isFinite(event.target.valueAsNumber))
                    void feed(node.id, { type: "number", value: event.target.valueAsNumber }); }} /></label>}
              </div>
              <div className="flex justify-between">
                <div>{definition?.inputs.map((socket) => (
                  <button key={socket.id} type="button" className="studio-port studio-port-input"
                    title={socketHelp(socket, true)} style={{ color: socketColors[socket.signal_type] }}
                    data-studio-input={socket.id} data-studio-node={node.id}
                    aria-label={`${definition.label} input ${socket.id}`} aria-disabled={!from} onClick={() => connect(node, socket)}>
                    <span className="studio-port-dot" aria-hidden />{socket.id}
                  </button>))}</div>
                <div>{definition?.outputs.map((socket) => (
                  <button key={socket.id} type="button" className="studio-port studio-port-output"
                    title={socketHelp(socket, false)} style={{ color: socketColors[socket.signal_type] }}
                    aria-label={`${definition.label} output ${socket.id}`}
                    aria-pressed={from?.node === node.id && from.socket === socket.id}
                    onPointerDown={(event) => startWire(event, { node: node.id, socket: socket.id })}
                    onPointerMove={(event) => {
                      const drag = cableDrag.current;
                      if (drag && Math.hypot(event.clientX - drag.x, event.clientY - drag.y) > 4) drag.moved = true;
                    }}
                    onPointerUp={(event) => endWire(event, world)}
                    onPointerCancel={() => { cableDrag.current = null; setFrom(null); }}
                    onClick={() => {
                      if (ignoreCableClick.current) { ignoreCableClick.current = false; return; }
                      setWire(null); setFrom({ node: node.id, socket: socket.id });
                    }}>
                    <span className="mono">{signalText(liveSignal({ node: node.id, socket: socket.id }))}</span> {socket.id}<span className="studio-port-dot" aria-hidden />
                  </button>))}</div>
              </div>
            </article>;
          })}
        </>}
      </GraphViewport>
      {drawer === "trace" && <aside className="studio-drawer" aria-label="Graph event trace">
        <header><h2>Event trace</h2><button type="button" aria-label="Close trace panel" onClick={() => setDrawer(null)}>×</button></header>
        {sameGraph && status?.trace?.length ? <ol className="max-h-60 overflow-auto">
          {status.trace.slice().reverse().map((frame) => <li key={frame.sequence} className="border-t border-line py-1">
            <span className="mono">#{frame.sequence} · {frame.time_ms} ms</span>
            {frame.changes.map((change) => <div key={`${change.port.node}/${change.port.socket}`}>
              {displayNode(change.port.node)}.{change.port.socket}{" "}
              {signalText(change.before)} → {signalText(change.after)}
            </div>)}
          </li>)}
        </ol> : <p>No events for this revision.</p>}
      </aside>}
      <div className="studio-status" aria-label="Graph status">
      <p className="studio-validation" role="status">
        {!isDesktop ? "Graph execution is available in the desktop app."
          : diagnostic ? diagnostic.message : accepted ? "Graph validated." : "Validating graph…"}
      </p>



      {status?.document ? <p className="text-[#a9c8ea]">
        {sameGraph ? `Running revision ${status.generation}` : `Running revision ${status.generation} · Draft differs`}
      </p> : <p>{status?.restoring ? "Restoring installed graph" : status?.restore_error ? "Deployment recovery required" : "Graph stopped"}</p>}
        <span className={show?.armed ? "studio-armed" : ""}>{!show ? "Show state unavailable" : !show.required ? "Show arming disabled" : show.armed ? "Show armed" : "Show disarmed"}</span>
      </div>
      {(status?.error || storageMessage || notice) && <div className="studio-notice" role={status?.error ? "alert" : "status"}>
        <span>{status?.error ?? (storageMessage || notice)}
          {status?.error && status.outputs_blocked && " Outputs disabled until reinstalled while disarmed."}</span>
        {notice && !status?.error && !storageMessage && <button type="button" onClick={() => setNotice("")} aria-label="Dismiss message">×</button>}
      </div>}
      {menu && (menu.type === "create" ? <StudioMenu key={`create:${menu.insert ?? menu.source?.node ?? ""}`}
        screen={menu.screen} title={menu.insert ? "Insert node" : menu.source ? "Connect to node" : "Add node"}
        nodes={catalogFor(menu)} onChoose={(kind) => addFromMenu(menu, kind)} close={closeMenu} />
        : <StudioMenu key={menu.type} screen={menu.screen} title={menu.type === "node" ? displayNode(menu.node) : "Connection"}
          actions={contextActions(menu)} close={closeMenu} />)}
      {renaming && <div className="studio-dialog" onPointerDown={(event) => { if (event.target === event.currentTarget) setRenaming(null); }}>
        <form role="dialog" aria-label="Rename node" onSubmit={(event) => { event.preventDefault(); applyName(); }}
          onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); setRenaming(null); focusCanvas(); } }}>
          <h2>Rename node</h2>
          <input className="field w-full" autoFocus aria-label="Node name" value={nameDraft} maxLength={120}
            placeholder={definitionFor(nodeById.get(renaming)!)?.label ?? "Node name"}
            onChange={(event) => setNameDraft(event.target.value)} />
          <div className="studio-panel-actions">
            <button className="field" type="button" onClick={() => { setRenaming(null); focusCanvas(); }}>Cancel</button>
            <button className="field" type="submit">Rename</button>
          </div>
        </form>
      </div>}
    </section>
  );
}

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { DragEvent, KeyboardEvent, MouseEvent, PointerEvent, ReactNode } from "react";
import { GraphWireLayer, cableAt } from "./GraphWireLayer";
import type { Cable, Point, Viewport } from "./GraphWireLayer";

export type CanvasMenuPoint = { screen: Point; world: Point; wire?: number; node?: string };

export type Box = Point & { width: number; height: number };
export type GraphViewportControls = {
  boxes: Record<string, Box>;
  world: (event: { clientX: number; clientY: number }) => Point;
  beginMove: (event: PointerEvent, id: string, group?: string[]) => void;
};

type Gesture = { pointer: number; start: Point } & (
  | { kind: "pan"; view: Viewport }
  | { kind: "nodes"; ids: string[]; delta: Point }
  | { kind: "select"; prior: string[] }
);
type BeginGesture = Gesture extends infer G
  ? G extends Gesture ? Omit<G, "pointer" | "start"> : never : never;

const initial: Viewport = { x: 0, y: 0, scale: 1 };
const origin: Point = { x: 0, y: 0 };
const minScale = 0.0001;
const cameras = new Map<string, Viewport>();

function enclosing(boxes: Box[], padding = 0): Box {
  const x = Math.min(...boxes.map((box) => box.x)) - padding;
  const y = Math.min(...boxes.map((box) => box.y)) - padding;
  return {
    x, y,
    width: Math.max(...boxes.map((box) => box.x + box.width)) + padding - x,
    height: Math.max(...boxes.map((box) => box.y + box.height)) + padding - y,
  };
}

function relative(point: Point, view: Viewport) {
  return { x: (point.x - view.x) / view.scale, y: (point.y - view.y) / view.scale };
}

function isControl(target: EventTarget | null): boolean {
  return target instanceof Element && !!target.closest("[data-graph-control]");
}

export function GraphViewport({ boxes, selected, onSelect, onMove, cables, onCable, onDrop, onContext, onAdd, toolbar, tracking = true, cameraKey, focusNodes, immersive = false, children }: {
  boxes: Record<string, Box>;
  selected: string[];
  onSelect: (ids: string[]) => void;
  onMove: (ids: string[], delta: Point) => void;
  cables?: (boxes: Record<string, Box>, cursor: Point | null) => Cable[];
  onCable?: (index: number) => void;
  onDrop?: (event: DragEvent<HTMLDivElement>, location: Point) => void;
  onContext?: (point: CanvasMenuPoint) => void;
  onAdd?: (point: CanvasMenuPoint) => void;
  toolbar?: (open: () => void) => ReactNode;
  tracking?: boolean;
  cameraKey?: string;
  focusNodes?: string[];
  immersive?: boolean;
  children: (controls: GraphViewportControls) => ReactNode;
}) {
  const [view, setView] = useState(() => (cameraKey && cameras.get(cameraKey)) || initial);
  const [size, setSize] = useState({ x: 760, y: 440 });
  const [preview, setPreview] = useState<{ ids: string[]; delta: Point } | null>(null);
  const [cursor, setCursor] = useState<Point | null>(null);
  const [marquee, setMarquee] = useState<Box | null>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const gesture = useRef<Gesture | null>(null);
  const space = useRef(false);
  const lastPointer = useRef<Point | null>(null);
  const contextPointer = useRef<{ x: number; y: number; at: number } | null>(null);
  const addShortcut = useRef<() => void>(() => {});
  addShortcut.current = addAtCursor;
  const rendered = preview ? { ...boxes } : boxes;
  if (preview) for (const id of preview.ids) if (boxes[id]) rendered[id] = {
    ...boxes[id], x: boxes[id].x + preview.delta.x, y: boxes[id].y + preview.delta.y,
  };
  const visibleCables = cables?.(rendered, cursor) ?? [];
  const gridStep = 18 * 5 ** Math.max(0, Math.ceil(Math.log(9 / (18 * view.scale)) / Math.log(5)));
  const grid = gridStep * view.scale;
  const coarseGrid = grid * 5;
  const zoomText = (view.scale * 100).toFixed(view.scale >= 0.1 ? 0 : view.scale >= 0.01 ? 1 : 2);

  useLayoutEffect(() => {
    if (!cameraKey) return;
    cameras.delete(cameraKey);
    cameras.set(cameraKey, view);
    if (cameras.size > 16) {
      const oldest = cameras.keys().next().value;
      if (oldest !== undefined) cameras.delete(oldest);
    }
  }, [cameraKey, view]);

  useLayoutEffect(() => {
    const element = surface.current!;
    const measure = () => setSize({ x: element.clientWidth, y: element.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  function local(event: { clientX: number; clientY: number }) {
    const element = surface.current!;
    const rect = element.getBoundingClientRect();
    return { x: event.clientX - rect.left - element.clientLeft,
      y: event.clientY - rect.top - element.clientTop };
  }

  function zoom(anchor: Point, factor: number) {
    setView((current) => {
      const scale = Math.max(minScale, Math.min(3, current.scale * factor));
      const world = relative(anchor, current);
      return { x: anchor.x - world.x * scale, y: anchor.y - world.y * scale, scale };
    });
  }

  function centre(world: Point) {
    setView({ ...view, x: size.x / 2 - world.x * view.scale, y: size.y / 2 - world.y * view.scale });
  }

  function fit(ids: string[] = Object.keys(boxes)) {
    const visible = ids.map((id) => boxes[id]).filter(Boolean);
    if (!visible.length) {
      setView(initial);
      return;
    }
    const bounds = enclosing(visible, 42);
    const scale = Math.max(minScale, Math.min(1.25, size.x / bounds.width, size.y / bounds.height));
    setView({ x: (size.x - bounds.width * scale) / 2 - bounds.x * scale,
      y: (size.y - bounds.height * scale) / 2 - bounds.y * scale, scale });
  }

  useLayoutEffect(() => {
    if (focusNodes?.some((id) => boxes[id])) fit(focusNodes);
  }, [focusNodes]);

  useEffect(() => {
    const element = surface.current!;
    function wheel(event: WheelEvent) {
      event.preventDefault();
      const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1);
      zoom(local(event), Math.exp(-delta * 0.0015));
    }
    function release(event: globalThis.KeyboardEvent) {
      if (event.code === "Space") space.current = false;
    }
    function clear() { space.current = false; }
    element.addEventListener("wheel", wheel, { passive: false });
    window.addEventListener("keyup", release);
    window.addEventListener("blur", clear);
    return () => {
      element.removeEventListener("wheel", wheel);
      window.removeEventListener("keyup", release);
      window.removeEventListener("blur", clear);
    };
  }, []);

  function start(event: PointerEvent, action: BeginGesture) {
    if (gesture.current) return;
    event.preventDefault();
    event.stopPropagation();
    surface.current!.focus({ preventScroll: true });
    surface.current!.setPointerCapture(event.pointerId);
    gesture.current = { ...action, pointer: event.pointerId, start: local(event) };
  }

  function beginMove(event: PointerEvent, id: string, group?: string[]) {
    if (event.button !== 0 || space.current) return;
    const toggle = event.shiftKey || event.metaKey || event.ctrlKey;
    const ids = group ?? (toggle
      ? selected.includes(id) ? selected.filter((item) => item !== id) : [...selected, id]
      : selected.includes(id) ? selected : [id]);
    onSelect(ids);
    start(event, { kind: "nodes", ids, delta: origin });
  }

  function beginBackground(event: PointerEvent<HTMLDivElement>) {
    if (event.button === 1 || (event.button === 0 && (space.current || event.pointerType === "touch") && !isControl(event.target))) {
      start(event, { kind: "pan", view });
      return;
    }
    if (event.button !== 0 || isControl(event.target)) return;
    const hit = canvas.current ? cableAt(canvas.current, visibleCables, local(event)) : undefined;
    if (hit !== undefined && onCable) {
      surface.current?.focus({ preventScroll: true });
      onCable(hit);
      return;
    }
    const prior = event.shiftKey ? selected : [];
    onSelect(prior);
    start(event, { kind: "select", prior });
  }

  function selectionBox(first: Point, last: Point): Box {
    const a = relative(first, view);
    const b = relative(last, view);
    return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width: Math.abs(b.x - a.x), height: Math.abs(b.y - a.y) };
  }

  function move(event: PointerEvent<HTMLDivElement>) {
    const screen = local(event);
    lastPointer.current = { x: event.clientX, y: event.clientY };
    if (tracking) setCursor(relative(screen, view));
    const active = gesture.current;
    if (!active || active.pointer !== event.pointerId) return;
    const delta = { x: screen.x - active.start.x, y: screen.y - active.start.y };
    if (active.kind === "pan") {
      setView({ ...active.view, x: active.view.x + delta.x, y: active.view.y + delta.y });
    } else if (active.kind === "nodes" && (active.delta !== origin || Math.hypot(delta.x, delta.y) > 3)) {
      const axis = (value: number) => event.altKey ? Math.round(value / view.scale / 18) * 18 : value / view.scale;
      active.delta = { x: axis(delta.x), y: axis(delta.y) };
      setPreview({ ids: active.ids, delta: active.delta });
    } else if (active.kind === "select") {
      setMarquee(selectionBox(active.start, screen));
    }
  }

  function end(event: PointerEvent<HTMLDivElement>, cancel: boolean) {
    const active = gesture.current;
    if (!active || active.pointer !== event.pointerId) return;
    gesture.current = null;
    setPreview(null);
    setMarquee(null);
    if (cancel) return;
    if (active.kind === "nodes" && (active.delta.x || active.delta.y)) onMove(active.ids, active.delta);
    if (active.kind === "select") {
      const box = selectionBox(active.start, local(event));
      if (box.width * view.scale < 4 && box.height * view.scale < 4) return;
      const ids = Object.entries(boxes).filter(([, node]) =>
        node.x < box.x + box.width && node.x + node.width > box.x
        && node.y < box.y + box.height && node.y + node.height > box.y).map(([id]) => id);
      onSelect([...new Set([...active.prior, ...ids])]);
    }
  }

  function addAtCursor() {
    const rect = surface.current?.getBoundingClientRect();
    if (!rect) return;
    const point = lastPointer.current;
    const screen = point && point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
      ? point : { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
    onAdd?.({ screen, world: relative(local({ clientX: screen.x, clientY: screen.y }), view) });
  }

  useEffect(() => {
    if (!onAdd) return;
    function key(event: globalThis.KeyboardEvent) {
      if (!event.shiftKey || event.ctrlKey || event.metaKey || event.altKey || event.repeat
        || event.isComposing || (event.code !== "KeyA" && event.key.toLowerCase() !== "a")) return;
      const target = event.target;
      if (target instanceof Element && target.closest("input, select, textarea, [contenteditable='true'], [role='dialog'], [role='menu']")) return;
      const element = surface.current;
      const point = lastPointer.current;
      const hovered = point && document.elementFromPoint(point.x, point.y);
      if (!element || (!element.contains(hovered || null) && !element.contains(document.activeElement))) return;
      event.preventDefault();
      event.stopPropagation();
      addShortcut.current();
    }
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [!!onAdd]);

  function keyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (!surface.current || event.ctrlKey || event.metaKey || event.altKey
      || (event.target as HTMLElement).closest("input, select, textarea, [contenteditable='true']")) return;
    if (event.key === "Home") fit();
    else if (event.key.toLowerCase() === "f") fit(selected.length ? selected : undefined);
    else if (event.code === "Space" && event.target === surface.current) space.current = true;
    else return;
    event.preventDefault();
  }

  function contextMenu(event: MouseEvent<HTMLDivElement> | PointerEvent<HTMLDivElement>) {
    if (!onContext || (event.type === "pointerup" && event.button !== 2)) return;
    const target = event.target;
    if (target instanceof Element && target.closest("input, select, textarea, [contenteditable='true']")) return;
    const node = target instanceof Element ? target.closest<HTMLElement>("[data-node-id]")?.dataset.nodeId : undefined;
    if (!node && isControl(target)) return;
    event.preventDefault();
    const previous = contextPointer.current;
    const now = performance.now();
    if (event.type === "contextmenu" && previous && now - previous.at < 400
      && Math.hypot(previous.x - event.clientX, previous.y - event.clientY) < 3) return;
    if (event.type === "pointerup") contextPointer.current = { x: event.clientX, y: event.clientY, at: now };
    surface.current?.focus({ preventScroll: true });
    const point = local(event);
    const wire = !node && canvas.current ? cableAt(canvas.current, visibleCables, point) : undefined;
    onContext({ screen: { x: event.clientX, y: event.clientY }, world: relative(point, view), wire, node });
  }

  return (
    <div className={immersive ? "graph-viewport" : "space-y-2"}>
      <div className={immersive ? "graph-viewport-tools" : "flex flex-wrap items-center gap-2"} aria-label="Viewport controls">
        {toolbar?.(addAtCursor)}
        <button type="button" className="field" onClick={() => fit()}>Fit all</button>
        <button type="button" className="field" disabled={!selected.length} onClick={() => fit(selected)}>Fit selection</button>
        <button type="button" className="field" aria-label="Zoom out" onClick={() => zoom({ x: size.x / 2, y: size.y / 2 }, 0.8)}>−</button>
        <span className="text-sm tabular-nums text-[var(--text-3)]" aria-label="Canvas zoom">{zoomText}%</span>
        <button type="button" className="field" aria-label="Zoom in" onClick={() => zoom({ x: size.x / 2, y: size.y / 2 }, 1.25)}>+</button>
      </div>
      <div ref={surface} tabIndex={0} aria-label="Graph canvas"
        className={immersive ? "graph-surface" : "relative h-[min(60vh,680px)] min-h-[330px] overflow-hidden border border-line bg-[#090d15] touch-none"}
        style={{ backgroundImage: `radial-gradient(circle, #5b739647 1px, transparent 1.2px), radial-gradient(circle, #60739337 0.7px, transparent 1px)`,
          backgroundSize: `${coarseGrid}px ${coarseGrid}px, ${grid}px ${grid}px`,
          backgroundPosition: `${view.x - coarseGrid / 2}px ${view.y - coarseGrid / 2}px, ${view.x - grid / 2}px ${view.y - grid / 2}px` }}
        onContextMenu={contextMenu} onPointerEnter={(event) => { lastPointer.current = { x: event.clientX, y: event.clientY }; }}
        onPointerDown={beginBackground} onPointerMove={move} onPointerLeave={() => { lastPointer.current = null; if (!gesture.current) setCursor(null); }}
        onPointerUp={(event) => { end(event, false); if (event.button === 2) contextMenu(event); }} onPointerCancel={(event) => end(event, true)}
        onLostPointerCapture={(event) => end(event, true)} onKeyDown={keyDown}
        onDragOver={(event) => { if (onDrop) { event.preventDefault(); event.dataTransfer.dropEffect = "copy"; } }}
        onDrop={(event) => { if (onDrop) { event.preventDefault(); onDrop(event, relative(local(event), view)); } }}>
        <GraphWireLayer ref={canvas} cables={visibleCables} view={view} size={size} />
        <div className="absolute left-0 top-0 origin-top-left" style={{ transform: `translate(${view.x}px,${view.y}px) scale(${view.scale})` }}>
          {children({ boxes: rendered, world: (event) => relative(local(event), view), beginMove })}
          {marquee && <div className="pointer-events-none absolute border border-[#7fbcff] bg-[#589fff30]"
            style={{ left: marquee.x, top: marquee.y, width: marquee.width, height: marquee.height }} />}
        </div>
        <MiniMap boxes={rendered} selected={selected} view={view} size={size} onCentre={centre} />
      </div>
      {!immersive && <p className="text-sm text-[var(--text-3)]">Wheel to zoom · Middle drag or Space + drag to pan · Drag to select</p>}
    </div>
  );
}

function MiniMap({ boxes, selected, view, size, onCentre }: {
  boxes: Record<string, Box>; selected: string[]; view: Viewport; size: Point; onCentre: (point: Point) => void;
}) {
  const start = relative(origin, view);
  const frame = { ...start, width: size.x / view.scale, height: size.y / view.scale };
  const bounds = enclosing([...Object.values(boxes), frame], 35);
  const width = 156;
  const height = 94;
  const scale = Math.min(width / bounds.width, height / bounds.height);
  const offset = { x: (width - bounds.width * scale) / 2, y: (height - bounds.height * scale) / 2 };
  const project = (box: Box) => ({
    left: offset.x + (box.x - bounds.x) * scale, top: offset.y + (box.y - bounds.y) * scale,
    width: Math.max(1, box.width * scale), height: Math.max(1, box.height * scale),
  });
  return <button type="button" data-graph-control aria-label="Graph minimap" title="Centre the canvas"
    className="absolute bottom-2 right-2 border border-[#527294] bg-[#0c1724]"
    style={{ width: width + 2, height: height + 2 }}
    onClick={(event) => {
      const rect = event.currentTarget.getBoundingClientRect();
      onCentre(event.detail === 0 ? { x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height / 2 }
        : { x: (event.clientX - rect.left - 1 - offset.x) / scale + bounds.x,
          y: (event.clientY - rect.top - 1 - offset.y) / scale + bounds.y });
    }}>
    {Object.entries(boxes).map(([id, box]) => <span key={id} aria-hidden
      className={`pointer-events-none absolute ${selected.includes(id) ? "bg-[#87beff]" : "bg-[#50749c]"}`} style={project(box)} />)}
    <span aria-hidden className="pointer-events-none absolute border border-[#a6caff] bg-[#9fc2ff18]" style={project(frame)} />
  </button>;
}

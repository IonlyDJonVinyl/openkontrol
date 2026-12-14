import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronRight, Search } from "lucide-react";
import { categoryOrder, nodeCategory, searchTerms, signalHelp, type SocketType, type NodeCategory } from "./studioCatalog";
import type { NodeDescriptor } from "./studioDocument";
import type { Point } from "./GraphWireLayer";

export type MenuAction = { name: string; run: () => void; shortcut?: string; disabled?: boolean };

export function StudioMenu({ screen, title, nodes, actions, onChoose, close }: {
  screen: Point;
  title: string;
  nodes?: NodeDescriptor[];
  actions?: MenuAction[];
  onChoose?: (kind: string) => void;
  close: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [signal, setSignal] = useState<SocketType | null>(null);
  const [query, setQuery] = useState("");
  const [cursor, setCursor] = useState(0);
  const [category, setCategory] = useState<NodeCategory | null>(null);
  const [position, setPosition] = useState(screen);
  const [openLeft, setOpenLeft] = useState(false);
  const [groupCursor, setGroupCursor] = useState(-1);
  const normalized = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const filtered = (nodes ?? []).filter((node) => !signal || [...node.inputs, ...node.outputs].some((port) => port.signal_type === signal));
  const categories = categoryOrder.filter((item) => filtered.some((node) => nodeCategory(node.kind, node.category) === item));
  const matching = filtered.filter((node) => {
    const group = nodeCategory(node.kind, node.category);
    const index = `${node.label} ${node.kind} ${group} ${node.description ?? ""} ${searchTerms[node.kind] ?? ""}`.toLowerCase();
    return (!category || group === category || normalized.length > 0) && normalized.every((word) => index.includes(word));
  });
  const groups = categoryOrder.map((kind) => ({
    kind, nodes: matching.filter((node) => nodeCategory(node.kind, node.category) === kind),
  })).filter((group) => group.nodes.length);
  const choices = groups.flatMap((group) => group.nodes);
  const actionRows = (actions ?? []).filter((action) => !action.disabled);
  const rows = nodes ? choices : actionRows;
  const focused = Math.min(cursor, Math.max(0, rows.length - 1));
  const active = useRef<HTMLButtonElement>(null);
  const hasCatalog = nodes !== undefined;
  const browsing = hasCatalog && !normalized.length;
  const showResults = hasCatalog && (!browsing || category !== null);

  useLayoutEffect(() => {
    const rect = menu.current?.getBoundingClientRect();
    if (!rect) return;
    setOpenLeft(screen.x + rect.width + 265 > window.innerWidth);
    setPosition({
      x: Math.max(6, Math.min(screen.x, window.innerWidth - rect.width - 6)),
      y: Math.max(6, Math.min(screen.y, window.innerHeight - rect.height - 6)),
    });
  }, [screen, query, category, signal]);

  useEffect(() => {
    (search.current ?? menu.current)?.focus();
    function outside(event: PointerEvent) {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) close();
    }
    document.addEventListener("pointerdown", outside, true);
    return () => document.removeEventListener("pointerdown", outside, true);
  }, [close]);

  function select(kind: string) { close(); onChoose?.(kind); }
  function act(item: MenuAction) { close(); item.run(); }

  return createPortal(<div ref={menu} className={`studio-menu ${nodes ? "studio-menu-catalog" : ""}`}
    role={hasCatalog ? "dialog" : "menu"} aria-label={title} tabIndex={-1}
    style={{ left: position.x, top: position.y }}
    onContextMenu={(event) => event.preventDefault()}
    onKeyDown={(event) => {
      event.stopPropagation();
      if (event.key === "Escape") { event.preventDefault(); close(); }
      else if (browsing && event.key === "ArrowLeft") {
        event.preventDefault(); setCategory(null); setCursor(0); search.current?.focus();
      } else if (browsing && !category && ["ArrowRight", "Enter"].includes(event.key) && categories.length) {
        event.preventDefault(); setCategory(categories[Math.max(groupCursor, 0)]); setCursor(0);
      } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        if (browsing && !category && categories.length) {
          event.preventDefault();
          setGroupCursor((index) => index < 0 ? (event.key === "ArrowDown" ? 0 : categories.length - 1)
            : (index + (event.key === "ArrowDown" ? 1 : categories.length - 1)) % categories.length);
          return;
        }
        event.preventDefault();
        if (!rows.length) return;
        const next = (focused + (event.key === "ArrowDown" ? 1 : rows.length - 1)) % rows.length;
        setCursor(next);
        window.requestAnimationFrame(() => active.current?.scrollIntoView({ block: "nearest" }));
      } else if (event.key === "Enter" && rows[focused] && (event.target === search.current || event.target === menu.current)) {
        event.preventDefault();
        if (nodes) select(choices[focused].kind);
        else act(rows[focused] as MenuAction);
      }
    }}>
    <div className="studio-menu-title">{title}</div>
    {nodes ? <>
      <label className="studio-menu-search"><Search size={15} aria-hidden />
        <input ref={search} aria-label="Search nodes" placeholder="Search nodes" value={query}
          onChange={(event) => { setQuery(event.target.value); setCursor(0); }} />
      </label>
      <div className="studio-signal-tabs" role="group" aria-label="Filter by signal type">
        {([null, ...Object.keys(signalHelp)] as (SocketType | null)[]).map((type) => (
          <button key={type ?? "all"} type="button" aria-pressed={signal === type}
            title={type ? signalHelp[type][1] : "Show all signal types"}
            onClick={() => { setSignal(type); setCategory(null); setCursor(0); setGroupCursor(-1); search.current?.focus(); }}>
            {type ? signalHelp[type][0] : "All"}
          </button>
        ))}
      </div>
      {browsing && <div className="studio-menu-categories" aria-label="Node categories">
        {categories.map((item, index) => <button type="button" key={item} aria-expanded={item === category}
          data-cursor={groupCursor === index}
          onPointerEnter={() => { setCategory(item); setCursor(0); setGroupCursor(index); }}
          onClick={() => { setCategory(item); setCursor(0); setGroupCursor(index); search.current?.focus(); }}>
          {item}<ChevronRight size={13} aria-hidden />
        </button>)}
      </div>}
      {!filtered.length && <p className="studio-menu-help">No nodes available for this connection.</p>}
      {showResults && <div className={browsing ? "studio-menu-flyout" : "studio-menu-matches"} data-open-left={openLeft}>
        <div className="studio-menu-list">
          {!choices.length && <p className="px-3 py-2 text-[var(--text-2)]">No matching nodes.</p>}
          {groups.map((group) => <div key={group.kind}>
            {!browsing && <h3>{group.kind}</h3>}
            {group.nodes.map((node) => <button type="button" key={node.kind}
              ref={choices[focused] === node ? active : undefined} data-cursor={choices[focused] === node}
              title={node.description}
              onPointerMove={() => setCursor(choices.indexOf(node))} onClick={() => select(node.kind)}>
              <span>{node.label}</span><small>{node.inputs.length} in · {node.outputs.length} out</small>
            </button>)}
          </div>)}
        </div>
        {choices[focused] && <div className="studio-menu-help">
          <p>{choices[focused].description ?? "Reusable graph with a typed interface."}</p>
          <small>{["inputs", "outputs"].map((side) => {
            const ports = choices[focused][side as "inputs" | "outputs"];
            return ports.length ? `${side === "inputs" ? "In" : "Out"} · ${ports.map(({ id, signal_type }) => `${id} (${signal_type})`).join(", ")}` : "";
          }).filter(Boolean).join(" · ")}</small>
        </div>}
      </div>}
    </> : <div className="studio-menu-list" role="presentation">
      {actions?.map((item) => <button type="button" role="menuitem" key={item.name} disabled={item.disabled}
        ref={rows[focused] === item ? active : undefined} data-cursor={rows[focused] === item}
        onPointerMove={() => { const index = actionRows.indexOf(item); if (index >= 0) setCursor(index); }}
        onClick={() => act(item)}><span>{item.name}</span>{item.shortcut && <kbd>{item.shortcut}</kbd>}</button>)}
    </div>}
  </div>, document.body);
}

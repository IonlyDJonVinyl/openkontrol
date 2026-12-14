import {
  Activity,
  Network,
  AudioLines,
  PanelLeftClose,
  PanelLeftOpen,
  Film,
  ClipboardCheck,
  Gauge,
  MonitorSpeaker,
  Radio,
  type LucideIcon,
} from "lucide-react";
import { useState } from "react";
import { useStore } from "../../stores/useStore";
import { cn } from "../../lib/cn";
import { StatusDot } from "../ui/Badge";

export type View = "live" | "devices" | "outputs" | "routing" | "studio" | "cues" | "show" | "preflight" | "diagnostics";

const ITEMS: { id: View; label: string; icon: LucideIcon }[] = [
  { id: "live", label: "Live", icon: Activity },
  { id: "studio", label: "Graph Studio", icon: Network },
  { id: "cues", label: "Cue timeline", icon: AudioLines },
  { id: "show", label: "Show", icon: Film },
  { id: "preflight", label: "Preflight", icon: ClipboardCheck },
  { id: "devices", label: "Devices", icon: MonitorSpeaker },
  { id: "outputs", label: "Outputs", icon: Radio },
  { id: "diagnostics", label: "Diagnostics", icon: Gauge },
];

export default function Sidebar({
  view,
  onChange,
}: {
  view: View;
  onChange: (view: View) => void;
}) {
  const devices = useStore((s) => s.devices);
  const ws = useStore((s) => s.wsConnected);
  const [compact, setCompact] = useState(() => {
    try { return window.localStorage.getItem("openkontrol.navigation.compact") === "true"; }
    catch { return false; }
  });
  function toggle() {
    setCompact(!compact);
    try { window.localStorage.setItem("openkontrol.navigation.compact", String(!compact)); }
    catch { /* The rail still toggles without preferences access. */ }
  }
  const online = devices.filter((d) => d.connected).length;

  return (
    <nav
      className="flex flex-col shrink-0 overflow-hidden border-r border-line transition-[width] duration-150 ease-out motion-reduce:transition-none"
      style={{ width: compact ? 50 : 184, background: "var(--surface)" }}
      aria-label="Main navigation"
    >
      <div className="flex items-center justify-between h-10 px-2">
        {!compact && <span className="text-[12px] font-semibold tracking-wide text-[var(--text-2)] pl-2">Workspace</span>}
        <button type="button" onClick={toggle} className="grid place-items-center h-8 w-8 text-[var(--text-2)] hover:bg-raised"
          aria-label={compact ? "Expand navigation" : "Collapse navigation"} title={compact ? "Expand navigation" : "Collapse navigation"}>
          {compact ? <PanelLeftOpen size={17} /> : <PanelLeftClose size={17} />}
        </button>
      </div>

      <div className="flex flex-col gap-0.5 px-1.5">
        {ITEMS.map(({ id, label, icon: Icon }) => {
          const active = view === id;
          return (
            <button
              key={id}
              onClick={() => onChange(id)}
              title={label}
              aria-label={label}
              aria-current={active ? "page" : undefined}
              className={cn(
                "flex items-center gap-3 h-9 px-2.5 rounded text-[13px] font-semibold text-left transition-colors",
                id === "preflight" && "mt-3",
                active
                  ? "text-hi"
                  : "text-lo hover:text-mid hover:bg-raised",
              )}
              style={
                active
                  ? { background: "var(--primary-dim)", color: "var(--text)" }
                  : undefined
              }
            >
              <Icon
                size={17}
                strokeWidth={2}
                style={{ color: active ? "var(--primary-hi)" : "var(--text-3)" }}
              />
              {!compact && label}
            </button>
          );
        })}
      </div>

      <div className="mt-auto flex items-center gap-2 p-3 text-xs text-[var(--text-2)]" title={`${online} players online`}>
        <StatusDot tone={ws ? "ok" : "err"} pulse={ws} />
        {!compact && <span>Pro DJ Link · {online}</span>}
      </div>
    </nav>
  );
}

import { isDesktop } from "../../lib/api";
import { useStore } from "../../stores/useStore";
import { StatusDot } from "../ui/Badge";
import { version } from "../../../package.json";

function Sep() {
  return <span className="text-[var(--border-strong)]">·</span>;
}

export default function StatusBar() {
  const ws = useStore((s) => s.wsConnected);
  const latency = useStore((s) => s.restLatencyMs);
  const rate = useStore((s) => s.eventsPerSec);
  const decks = useStore((s) => s.deckStates.size);
  const devices = useStore((s) => s.devices.filter((d) => d.connected).length);

  return (
    <footer className="flex items-center gap-2.5 h-[30px] px-4 border-t border-line text-[11.5px] text-[var(--text-3)] shrink-0">
      <StatusDot tone={ws ? "ok" : "err"} pulse={ws} />
      <span className="text-mid">
        {ws ? "Event stream connected" : "Event stream down"}
      </span>
      <Sep />
      <span>{devices} devices</span>
      <Sep />
      <span>{decks} decks</span>

      <div className="ml-auto flex items-center gap-2">
        <span>
          REST{" "}
          <span className="mono text-mid">
            {latency == null ? "—" : `${latency.toFixed(0)} ms`}
          </span>
        </span>
        <Sep />
        <span>
          <span className="mono text-mid">{rate == null ? "—" : rate.toFixed(0)}</span> evt/s
        </span>
        <Sep />
        <span>{isDesktop ? "Desktop" : "Web"}</span>
        <Sep />
        <span className="text-faint">v{version}</span>
      </div>
    </footer>
  );
}

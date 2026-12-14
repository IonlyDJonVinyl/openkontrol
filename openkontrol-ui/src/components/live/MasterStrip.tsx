import type { TimingInfo } from "../../stores/useStore";
import type { SmpteStatus } from "../../lib/api";
import { useSmoothed } from "../../lib/useSmoothed";
import { Badge } from "../ui/Badge";
import { SegDisplay } from "../ui/SegDisplay";

export default function MasterStrip({
  timing,
  smpte,
}: {
  timing: TimingInfo | null;
  smpte: SmpteStatus | null;
}) {
  const raw = timing?.master_bpm ?? 0;
  const bpm = useSmoothed(raw);
  const quality = timing?.clock_quality ?? null;

  return (
    <section className="booth-clock grid grid-cols-2 lg:grid-cols-[1.25fr_repeat(4,1fr)] overflow-hidden">
      <div className="flex items-center gap-4 px-4 py-3.5 border-b lg:border-b-0 lg:border-r border-line">
        <div className="min-w-0">
          <div className="label">Show clock</div>
          <div className="flex items-baseline gap-2 mt-1.5">
            <span
              className="mono text-[52px] font-bold leading-none tracking-[-0.04em]"
              style={{ color: raw > 0 ? "var(--text)" : "var(--text-4)" }}
            >
              {raw > 0 ? bpm.toFixed(2) : "—"}
            </span>
            <span className="label">BPM</span>
          </div>
        </div>
      </div>

      <div className="px-4 py-3.5 border-b lg:border-b-0 lg:border-r border-line">
        <div className="label">Clock source</div>
        <div className="mt-1.5 text-[24px] font-semibold text-hi">
          {timing?.master_player != null ? `Deck ${timing.master_player}` : "No master"}
        </div>
        <div className="text-[11px] text-[var(--text-2)] mt-0.5">
          {timing?.master_player != null ? "tempo master" : "waiting for playback"}
        </div>
      </div>

      <div className="px-4 py-3.5 lg:border-r border-line">
        <div className="label">Bar · beat</div>
        <div className="mt-1.5 mono text-[26px] font-semibold text-white leading-none">
          {timing ? `${timing.current_bar} . ${timing.current_beat}` : "—"}
        </div>
        <div className="mt-2 h-[4px] rounded-full bg-line overflow-hidden">
          <div
            className="h-full rounded-full transition-[width] duration-75"
            style={{
              width: `${Math.min(100, Math.max(0, (timing?.current_phase ?? 0) * 100))}%`,
              background: "var(--primary)",
            }}
          />
        </div>
      </div>

      <div className="px-4 py-3.5 border-r border-line">
        <div className="label">Clock quality</div>
        <div className="mt-2">
          {quality ? (
            <Badge
              tone={quality === "good" ? "ok" : quality === "fair" ? "warn" : "err"}
              dot
              pulse={quality === "good"}
            >
              {quality}
            </Badge>
          ) : (
            <span className="text-[12px] text-faint">No signal</span>
          )}
        </div>
        <div className="text-[11px] text-[var(--text-3)] mt-1.5">
          {timing?.jitter_ms != null ? `${timing.jitter_ms.toFixed(1)} ms jitter` : "jitter unmeasured"}
        </div>
      </div>

      <div className="px-4 py-3.5">
        <div className="label">SMPTE LTC</div>
        <div className="mt-2">
          <SegDisplay
            value={smpte?.running ? smpte.timecode ?? "--:--:--:--" : "--:--:--:--"}
            height={24}
            tone={smpte?.running ? "green" : "dim"}
            glow={false}
          />
        </div>
        <div className="text-[11px] text-[var(--text-3)] mt-1.5">
          {smpte?.running
            ? `${smpte.frame_rate ?? "—"} fps · ${smpte.device ?? "default out"}`
            : "Output stopped"}
        </div>
      </div>
    </section>
  );
}

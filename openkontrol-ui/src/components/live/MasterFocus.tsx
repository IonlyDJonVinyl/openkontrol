import type {
  DeckState,
  TimingInfo,
  TrackMetadata,
  WaveformInfo,
} from "../../stores/useStore";
import { deckColor, remaining } from "../../lib/format";
import { useInterpolatedPosition } from "../../lib/useInterpolatedPosition";
import { Panel } from "../ui/Panel";
import { Badge } from "../ui/Badge";
import { Waveform } from "./Waveform";

/** Large-format view of the tempo master: the same data as its row, at a size
 * an operator can read from across the booth. */
export default function MasterFocus({
  timing,
  player,
  state,
  track,
  waveform,
}: {
  timing: TimingInfo | null;
  player: number | null;
  state?: DeckState;
  track?: TrackMetadata;
  waveform?: WaveformInfo;
}) {
  // Hooks must run on every render, including the no-master branch.
  const elapsed = useInterpolatedPosition(
    state?.position_seconds ?? 0,
    state?.playing ?? false,
  );

  if (player == null || !state) {
    return (
      <Panel title="Master deck">
        <div className="px-4 py-6 text-[11.5px] text-faint">
          No tempo master yet — load a track and start playback.
        </div>
      </Panel>
    );
  }

  const color = deckColor(player);
  const title = waveform?.title || track?.title;
  const artist = waveform?.artist || track?.artist;
  const duration = waveform?.duration_seconds ?? track?.duration_seconds ?? 0;
  const peaks = waveform?.peaks ?? [];
  const cues = waveform?.cuePoints ?? [];
  const position = Math.min(elapsed, duration || elapsed);
  const phase = timing?.current_phase ?? state.beat_phase;
  const bpm = timing?.master_bpm ?? state.bpm;

  return (
    <Panel
      title="Master deck"
      actions={
        <>
          <Badge tone={state.on_air ? "err" : "primary"} dot pulse={state.on_air}>
            {state.on_air ? "On Air" : `Deck ${player}`}
          </Badge>
          <span className="text-[11.5px] text-mid">
            {state.on_air ? "audible in mix" : state.playing ? "playing" : "paused"}
          </span>
        </>
      }
    >
      <div className="p-4">
        <div className="flex items-start justify-between gap-6">
          <div className="min-w-0">
            <div className="text-[20px] font-semibold leading-tight text-hi truncate" title={title}>
              {title ||
                (state.track_loaded ? "Title unavailable" : "No track loaded")}
            </div>
            <div className="text-[13px] text-[var(--text-2)] truncate mt-1">
              {artist ||
                (title
                  ? "Unknown artist"
                  : state.track_loaded
                    ? "Metadata unavailable"
                    : "Idle")}
              {track?.key && <span className="mono"> · {track.key}</span>}
            </div>
          </div>

          <div className="flex items-end gap-6 shrink-0">
            <Metric value={bpm > 0 ? bpm.toFixed(2) : "—"} label="BPM" big />
            <Metric
              value={duration > 0 ? remaining(Math.max(0, duration - position)) : "--:--"}
              label="Remaining"
            />
            <Metric
              value={duration > 0 ? `${Math.floor(position / 60)}:${String(Math.floor(position) % 60).padStart(2, "0")}` : "--:--"}
              label="Elapsed"
            />
            <Metric
              value={timing ? `${timing.current_bar} . ${timing.current_beat}` : "—"}
              label="Bar · beat"
            />
          </div>
        </div>

        <div className="mt-3">
          <Waveform
            peaks={peaks}
            position={position}
            duration={duration}
            playing={state.playing}
            cues={cues}
            color={color}
            height={124}
          />
        </div>

        <div className="flex items-center gap-4 mt-3">
          <div className="flex-1 flex gap-3">
            {[0, 1, 2, 3].map((offset) => (
              <div key={offset} className="flex-1 min-w-0">
                <div className="flex gap-[3px]">
                  {[1, 2, 3, 4].map((n) => {
                    const current = offset === 0 && n === (timing?.current_beat ?? 0);
                    const past = offset === 0 && n < (timing?.current_beat ?? 0);
                    return (
                      <div
                        key={n}
                        className="flex-1 overflow-hidden rounded-[2px]"
                        style={{
                          height: 16,
                          background: current
                            ? "rgba(255,255,255,0.08)"
                            : past
                              ? `${color}88`
                              : "var(--border)",
                          border: current ? `2px solid ${color}` : "1px solid transparent",
                        }}
                      >
                        {current && (
                          <div
                            style={{
                              height: "100%",
                              width: `${Math.min(100, Math.max(0, phase * 100))}%`,
                              background: color,
                              opacity: 0.85,
                            }}
                          />
                        )}
                      </div>
                    );
                  })}
                </div>
                <div className="label mt-1 text-center" style={{ color: "var(--text-4)" }}>
                  {(timing?.current_bar ?? 0) + offset}
                </div>
              </div>
            ))}
          </div>
          <span className="label shrink-0" style={{ color: "var(--text-3)" }}>
            {timing?.clock_quality ? `clock ${timing.clock_quality}` : "clock —"}
          </span>
        </div>
      </div>
    </Panel>
  );
}

function Metric({
  value,
  label,
  big = false,
}: {
  value: string;
  label: string;
  big?: boolean;
}) {
  return (
    <div className="text-right">
      <div
        className="mono font-bold leading-none text-white"
        style={{ fontSize: big ? 32 : 17, letterSpacing: "-0.03em" }}
      >
        {value}
      </div>
      <div className="label mt-1.5" style={{ color: "var(--text-3)" }}>{label}</div>
    </div>
  );
}

import { memo, type CSSProperties } from "react";
import {
  formatModel,
  type DeckState,
  type Device,
  type PlayerTiming,
  type TrackMetadata,
  type WaveformInfo,
} from "../../stores/useStore";
import { clock, deckColor, signedPercent } from "../../lib/format";
import { useInterpolatedPosition } from "../../lib/useInterpolatedPosition";
import { useSmoothed } from "../../lib/useSmoothed";
import { StatusDot, type Tone } from "../ui/Badge";
import { Waveform } from "./Waveform";
import { AnalysisWaveform, type LiveAnalysis } from "./AnalysisWaveform";
import { SegDisplay } from "../ui/SegDisplay";

const COLS =
  "5px 82px minmax(240px, 1fr) 110px 212px 88px";

interface Props {
  player: number;
  state?: DeckState;
  timing?: PlayerTiming;
  track?: TrackMetadata;
  waveform?: WaveformInfo;
  nativeAnalysis?: LiveAnalysis;
  waveformHeight?: number;
  waveformZoom?: number;
  device?: Device;
  isMaster: boolean;
}

function linkTone(state?: DeckState): { tone: Tone; label: string } {
  if (!state || state.packets_per_sec == null)
    return { tone: "neutral", label: "—" };
  if (state.packets_per_sec < 2) return { tone: "err", label: "LINK" };
  if (state.jitter_ms != null && state.jitter_ms > 25)
    return { tone: "warn", label: `${state.jitter_ms.toFixed(1)}ms` };
  return { tone: "ok", label: `${state.jitter_ms?.toFixed(1) ?? "—"}ms` };
}

export const EmptyDeckRow = memo(function EmptyDeckRow({
  player,
}: {
  player: number;
}) {
  return (
    <div
      className="booth-row booth-row-empty"
      style={{ gridTemplateColumns: COLS, height: 62, background: "transparent" }}
    >
      <div style={{ background: "transparent", height: "100%" }} />
      <div className="flex flex-col items-center gap-0.5">
        <span className="mono text-[17px] font-semibold" style={{ color: "var(--text-3)" }}>
          {player}
        </span>
      </div>
      <div className="min-w-0">
        <span className="text-[13px] font-semibold" style={{ color: "var(--text-3)" }}>
          No player
        </span>
      </div>
      <div className="min-w-0 pr-2">
        <div className="h-[30px] rounded-[4px] hatch border border-line/70" />
      </div>
      <div className="text-[11px] uppercase tracking-[0.07em]" style={{ color: "var(--text-4)" }}>
        —
      </div>
      <div />
      <div />
      <div className="label" style={{ color: "var(--text-4)" }}>
        Available
      </div>
    </div>
  );
});

export const DeckRow = memo(function DeckRow({
  player,
  state,
  timing,
  track,
  waveform,
  nativeAnalysis,
  waveformHeight = 92,
  waveformZoom = 1,
  device,
  isMaster,
}: Props) {
  const playing = state?.playing ?? false;
  const onAir = state?.on_air ?? false;
  const rawBpm = timing?.current_bpm || state?.bpm || 0;
  const bpm = useSmoothed(rawBpm);
  const beat = timing?.current_beat ?? state?.beat ?? 0;
  const bar = timing?.current_bar ?? state?.bar ?? 0;
  const phase = timing?.current_phase ?? state?.beat_phase ?? 0;
  const pitch = state?.pitch ?? 0;

  const title = nativeAnalysis?.track.title ?? (waveform?.title || track?.title);
  const artist = nativeAnalysis ? undefined : waveform?.artist || track?.artist;
  const duration = nativeAnalysis?.track.duration ?? waveform?.duration_seconds ?? track?.duration_seconds ?? 0;
  const peaks = waveform?.peaks ?? [];
  const cues = waveform?.cuePoints ?? [];
  const loaded = state?.track_loaded ?? false;
  const hasTrack = loaded || Boolean(title) || peaks.length > 0;
  const hasPosition = nativeAnalysis ? nativeAnalysis.track.position != null
    : Boolean(state && hasTrack && (state.position_seconds > 0 || peaks.length > 0));
  const hasRemaining = hasPosition && duration > 0;

  const elapsed = useInterpolatedPosition(nativeAnalysis ? nativeAnalysis.track.position ?? 0 : state?.position_seconds ?? 0,
    playing && hasPosition && !nativeAnalysis?.track.grid_position);
  const position = Math.min(elapsed, duration || elapsed);
  const elapsedTenths = Math.floor(position * 10);
  const remainingTenths = Math.ceil(Math.max(0, duration - position) * 10);
  const color = deckColor(player);
  const master = isMaster || state?.master === true;
  const link = linkTone(state);
  const activeBeat = beat > 0 ? ((beat - 1) % 4) + 1 : 0;
  const railColor = onAir
    ? "var(--onair)"
    : master
      ? "var(--master)"
      : playing
        ? color
        : "var(--border-strong)";
  const background = onAir
    ? "rgba(255,43,43,0.045)"
    : master
      ? "rgba(255,176,32,0.03)"
      : playing
        ? "rgba(59,130,246,0.02)"
        : "transparent";

  const platterBorder = onAir
    ? "var(--onair)"
    : playing
      ? "var(--text)"
      : loaded
        ? "var(--border-strong)"
        : "var(--border)";

  return (
    <article
      className="booth-row"
      style={
        {
          gridTemplateColumns: COLS,
          minHeight: Math.max(153, waveformHeight + 24),
          background,
        } as CSSProperties
      }
      data-on-air={onAir}
      aria-label={`Deck ${player}`}
    >
      <div style={{ height: "100%", background: railColor }} />

      <div className="flex flex-col items-center justify-center gap-1.5">
        <div
          className="grid place-items-center w-[54px] h-[54px] border-2"
          style={{
            borderColor: platterBorder,
            
            background: "var(--surface)",
          }}
        >
          <span className="mono text-[34px] font-bold leading-none text-white">
            {player}
          </span>
        </div>
        <span
          className="text-[13px] font-bold uppercase tracking-[0.08em]"
          style={{ color: onAir ? "var(--onair)" : "var(--text-4)" }}
        >
          {onAir ? "On Air" : "Deck"}
        </span>
      </div>

      <div className="min-w-0 pr-3">
        <div
          className="truncate text-[25px] font-semibold leading-tight"
          title={title || undefined}
          style={{
            color:
              playing || master ? "var(--text)" : hasTrack ? "var(--text-2)" : "var(--text-3)",
          }}
        >
          {title || (loaded ? "Title unavailable" : "No track loaded")}
        </div>
        <div className="truncate text-[14px]" style={{ color: "var(--text-2)" }}>
          {artist ||
            (nativeAnalysis ? nativeAnalysis.track.grid_position ? "Beat-grid position" : "rekordbox Device Library"
              : title
              ? "Unknown artist"
              : loaded
                ? "Metadata unavailable"
                : device
                  ? formatModel(device.model)
                  : "—")}
          {device && hasTrack && (
            <span style={{ color: "var(--text-4)" }}> · {formatModel(device.model)}</span>
          )}
          {track?.key && (
            <span className="mono" style={{ color: "var(--text-3)" }}>
              {" "}
              · {track.key}
            </span>
          )}
        </div>
      </div>

      <div className="min-w-0 pr-3">
        {nativeAnalysis ? <div className="relative border border-line bg-[#090d15]" style={{ height: waveformHeight }}>
          <AnalysisWaveform waveform={nativeAnalysis.analysis.waveform} grid={nativeAnalysis.analysis.grid}
            duration={duration} position={hasPosition ? nativeAnalysis.track.position : null} zoom={waveformZoom} />
        </div> : <Waveform
          peaks={peaks}
          position={position}
          duration={duration}
          playing={playing}
          cues={cues}
          color={color}
          height={waveformHeight}
          zoom={waveformZoom}
        />}
      </div>

      <div className="flex flex-col justify-center gap-1">
        <span
          className="mono text-[34px] font-bold leading-none tracking-[-0.04em]"
          style={{ color: rawBpm > 0 ? "var(--text)" : "var(--text-4)" }}
        >
          {rawBpm > 0 ? bpm.toFixed(2) : "—"}
        </span>
        <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
          <span className="label">BPM</span>
          <span
            className="mono text-[11px]"
            style={{
              color:
                hasTrack && Math.abs(pitch) > 0.05 ? "var(--warn)" : "var(--text-4)",
            }}
          >
            {hasTrack ? signedPercent(pitch) : "—"}
          </span>
        </div>
      </div>

      <div className="deck-time">
        <div className="label">Remaining</div>
        <div className="deck-time-primary">
          <SegDisplay
            value={hasRemaining ? `-${clock(remainingTenths / 10)}.${remainingTenths % 10}` : "--:--.-"}
            height={46}
            tone={hasRemaining ? (playing ? "green" : "white") : "dim"}
            glow={false}
          />
        </div>
        <div className="deck-time-secondary">
          <span className="label">Elapsed</span>
          <SegDisplay
            value={hasPosition ? `${clock(elapsedTenths / 10)}.${elapsedTenths % 10}` : "--:--.-"}
            height={24}
            tone={hasPosition ? "white" : "dim"}
            glow={false}
          />
        </div>
      </div>
      <div className="flex flex-col justify-center gap-1.5">
        <div className="flex gap-[3px]" role="img" aria-label={beat ? `Beat ${activeBeat} of 4` : "No beat"}>
          {[1, 2, 3, 4].map((n) => {
            const on = playing && n === activeBeat;
            return (
              <span
                key={n}
                style={{
                  width: 11,
                  height: 5,
                  borderRadius: 1,
                  background: on
                    ? n === 1
                      ? "var(--master)"
                      : color
                    : "var(--border-strong)",
                  boxShadow: on
                    ? `0 0 6px ${n === 1 ? "var(--master)" : color}66`
                    : "none",
                }}
              />
            );
          })}
        </div>
        <div style={{ height: 3, background: "var(--border)", borderRadius: 2 }}>
          <div
            style={{
              height: "100%",
              width: `${Math.min(100, Math.max(0, phase * 100))}%`,
              borderRadius: 2,
              background: playing ? color : "var(--text-4)",
            }}
          />
        </div>
        <span className="mono text-[10.5px]" style={{ color: "var(--text-3)" }}>
          {beat ? `BAR ${bar}.${beat}` : "BAR —"}
        </span>
      </div>

      <div className="flex flex-col gap-1.5 pr-1">
        <div className="flex items-center gap-1.5">
          <StatusDot
            tone={onAir ? "err" : playing ? "ok" : "neutral"}
            pulse={false}
          />
          <span
            className="booth-transport text-[17px] font-bold uppercase"
            style={{
              color: onAir
                ? "var(--onair)"
                : playing
                  ? "var(--ok)"
                  : hasTrack
                    ? "var(--text-2)"
                    : "var(--text-4)",
            }}
          >
            {onAir ? "On Air" : playing ? "Play" : state?.cue ? "Cue" : hasTrack ? "Pause" : "Idle"}
          </span>
          {master && (
            <span
              className="text-[12px] font-bold uppercase tracking-[0.05em]"
              style={{ color: "var(--master)" }}
            >
              MST
            </span>
          )}
          {state?.sync && (
            <span
              className="text-[12px] font-bold uppercase tracking-[0.05em]"
              style={{ color: "var(--sync)" }}
            >
              SYNC
            </span>
          )}
        </div>
        <div
          className="flex items-center gap-1.5"
          title={`Status packets/sec: ${state?.packets_per_sec?.toFixed(1) ?? "—"}`}
        >
          <StatusDot tone={link.tone} pulse={link.tone === "ok"} />
          <span className="mono text-[10.5px]" style={{ color: "var(--text-3)" }}>
            {link.label}
          </span>
          <span className="label" style={{ color: "var(--text-4)" }}>
            link
          </span>
        </div>
      </div>
    </article>
  );
});

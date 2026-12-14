import { invoke } from "@tauri-apps/api/tauri";
import { useEffect, useMemo, useRef, useState } from "react";
import { LayoutGrid, RadioTower, SlidersHorizontal } from "lucide-react";
import {
  masterPlayer,
  selectTiming,
  useStore,
} from "../../stores/useStore";
import { Button } from "../ui/Button";
import { EmptyState } from "../ui/EmptyState";
import { Badge } from "../ui/Badge";
import { Panel } from "../ui/Panel";
import MasterStrip from "../live/MasterStrip";
import MasterFocus from "../live/MasterFocus";
import { DeckRow, EmptyDeckRow } from "../live/DeckRow";
import RightDock from "../live/RightDock";
import { isDesktop } from "../../lib/api";
import type { LiveAnalysis, TrackAnalysis } from "../live/AnalysisWaveform";

const SLOTS = [1, 2, 3, 4, 5, 6];

export default function LiveView() {
  const connectionHelp = useRef<HTMLDialogElement>(null);
  const [showTools, setShowTools] = useState(false);
  const [waveformHeight, setWaveformHeight] = useState(92);
  const [waveformZoom, setWaveformZoom] = useState(1);
  const [showEmpty, setShowEmpty] = useState(false);
  const [analyses, setAnalyses] = useState<Map<number, LiveAnalysis>>(() => new Map());
  const devices = useStore((s) => s.devices);
  const deckStates = useStore((s) => s.deckStates);
  const playerTiming = useStore((s) => s.playerTiming);
  const tracks = useStore((s) => s.trackMetadata);
  const waveforms = useStore((s) => s.waveforms);
  const smpte = useStore((s) => s.smpte);
  const online = useStore((s) => s.wsConnected || s.restLatencyMs !== null);

  const connected = useMemo(
    () =>
      devices.filter(
        (d) =>
          d.connected &&
          d.player_number != null &&
          d.player_number >= 1 &&
          d.player_number <= 6,
      ),
    [devices],
  );
  const active = useMemo(
    () =>
      SLOTS.filter((player) =>
        connected.some((d) => d.player_number === player),
      ),
    [connected],
  );
  const showNative = isDesktop && online && active.length > 0;
  useEffect(() => {
    if (!showNative) return;
    let active = true;
    let timer: number;
    let revision = -1;
    let cache = new Map<string, TrackAnalysis>();
    async function refresh() {
      try {
        const snapshot = await invoke<{ revision: number; tracks: LiveAnalysis["track"][] }>("cue_live_tracks");
        if (snapshot.revision !== revision) {
          revision = snapshot.revision;
          cache.clear();
        }
        const next = new Map<number, LiveAnalysis>();
        await Promise.all(snapshot.tracks.map(async (track) => {
          const analysis = cache.get(track.id) ?? await invoke<TrackAnalysis | null>("cue_track_analysis", { track: track.id });
          if (analysis) next.set(track.deck, { track, analysis });
        }));
        cache = new Map(Array.from(next.values(), ({ track, analysis }) => [track.id, analysis]));
        if (active) setAnalyses(next);
      } catch {
        if (active) setAnalyses(new Map());
      } finally {
        if (active) timer = window.setTimeout(refresh, 450);
      }
    }
    void refresh();
    return () => { active = false; window.clearTimeout(timer); };
  }, [showNative]);

  const master = useMemo(
    () => masterPlayer({ deckStates }),
    [deckStates],
  );
  const timing = useMemo(
    () => selectTiming({ deckStates, playerTiming, timing: null }),
    [deckStates, playerTiming],
  );

  useEffect(() => {
    if (online && active.length > 0) connectionHelp.current?.close();
  }, [active.length, online]);

  const rows = showEmpty ? SLOTS : active;

  return (
    <div className="booth-view">
      <dialog
        ref={connectionHelp}
        aria-labelledby="connection-help-title"
        className="w-[min(92vw,580px)] border border-line bg-[#080b13] p-6 text-white backdrop:bg-black/75"
      >
        <h2 className="text-2xl font-bold" id="connection-help-title">
          {online ? "No deck data" : "Bridge offline"}
        </h2>
        <p className="my-3 text-base">
          {online
            ? "Waiting for Pro DJ Link packets. Reconnect the Ethernet cable or move it to another adapter. Decks return automatically when packets arrive."
            : "The local bridge is unreachable. OpenKontrol keeps trying. Open Diagnostics to check the service status."}
        </p>
        <div className="mt-5 flex flex-wrap gap-3">
          <Button onClick={() => connectionHelp.current?.close()}>Keep waiting</Button>
          <a className="btn" href="#devices" onClick={() => connectionHelp.current?.close()}>Devices</a>
          <a className="btn" href="#diagnostics" onClick={() => connectionHelp.current?.close()}>Diagnostics</a>
        </div>
      </dialog>
      <MasterStrip timing={timing} smpte={smpte} />

      <div className="booth-body">
        <div className="booth-decks">
        <Panel
          title="Live decks"
          actions={
            <>
              <Button variant="outline" size="sm" aria-pressed={showTools} onClick={() => setShowTools((value) => !value)}>Show tools</Button>
              <label className="flex items-center gap-2 text-[13px] font-semibold">
                Waveform zoom
                <input type="range" min={0.5} max={3} step={0.25} value={waveformZoom}
                  onChange={(event) => setWaveformZoom(Number(event.target.value))}
                  aria-valuetext={`${waveformZoom} times`} className="w-20" />
              </label>
              <label className="flex items-center gap-2 text-[13px] font-semibold">
                Height
                <select className="field" value={waveformHeight}
                  onChange={(event) => setWaveformHeight(Number(event.target.value))}>
                  <option value={72}>Compact</option>
                  <option value={92}>Standard</option>
                  <option value={142}>Large</option>
                </select>
              </label>
              <Badge tone={active.length ? "ok" : "neutral"} dot pulse={active.length > 0}>
                {active.length} online
              </Badge>
              <Button
                variant="outline"
                size="sm"
                aria-pressed={showEmpty}
                onClick={() => setShowEmpty((v) => !v)}
              >
                <LayoutGrid size={12} />
                {showEmpty ? "Connected only" : "All six slots"}
              </Button>
            </>
          }
          bodyClassName="overflow-x-auto"
          className="min-w-0"
        >
          <div className="booth-deck-list">
            {rows.length === 0 ? (
              <EmptyState
                icon={<RadioTower size={22} strokeWidth={1.5} />}
                title={online ? "Waiting for decks" : "Waiting for the bridge"}
                hint={
                  online
                    ? "Bridge online. No Pro DJ Link decks detected. Check the Ethernet link or start the simulator."
                    : "Live data appears as soon as the local bridge connects."
                }
                action={
                  <Button variant="outline" size="sm" onClick={() => connectionHelp.current?.showModal()}>
                    <SlidersHorizontal size={12} />
                    Connection help
                  </Button>
                }
              />
            ) : (
              rows.map((player) => {
                const device = connected.find((d) => d.player_number === player);
                if (!device) return <EmptyDeckRow key={player} player={player} />;
                return (
                  <DeckRow
                    key={player}
                    player={player}
                    device={device}
                    state={deckStates.get(player)}
                    timing={playerTiming.get(player)}
                    track={tracks.get(player)}
                    waveform={waveforms.get(player)}
                    nativeAnalysis={showNative ? analyses.get(player) : undefined}
                    waveformHeight={waveformHeight}
                    waveformZoom={waveformZoom}
                    isMaster={master === player}
                  />
                );
              })
            )}
          </div>
        </Panel>

        {showTools && <MasterFocus
          timing={timing}
          player={master}
          state={master != null ? deckStates.get(master) : undefined}
          track={master != null ? tracks.get(master) : undefined}
          waveform={master != null ? waveforms.get(master) : undefined}
        />}
        </div>

        {showTools && <RightDock />}
      </div>
    </div>
  );
}

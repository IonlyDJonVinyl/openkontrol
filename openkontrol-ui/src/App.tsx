import { invoke } from "@tauri-apps/api/tauri";
import { useEffect, useRef, useState } from "react";
import { blankDeck, useStore, type Device } from "./stores/useStore";
import {
  connectWebSocket,
  fetchDevices,
  fetchPlayers,
  fetchStatus,
  fetchWaveform,
  isDesktop,
  smpteStatus,
} from "./lib/api";
import TitleBar from "./components/shell/TitleBar";
import Sidebar, { type View } from "./components/shell/Sidebar";
import TopBar from "./components/shell/TopBar";
import StatusBar from "./components/shell/StatusBar";
import UpdateBanner from "./components/shell/UpdateBanner";
import ShowView from "./components/views/ShowView";
import CueTimelineView from "./components/views/CueTimelineView";
import GraphStudioView from "./components/views/GraphStudioView";
import PreflightView from "./components/views/PreflightView";
import LiveView from "./components/views/LiveView";
import DevicesView from "./components/views/DevicesView";
import OutputsView from "./components/views/OutputsView";
import DiagnosticsView from "./components/views/DiagnosticsView";

/** Wire format of the daemon's WebSocket snapshot (sent once per connection). */
interface SnapshotData {
  devices: Device[];
  players: Array<{
    player: number;
    playing: boolean;
    master: boolean;
    sync: boolean;
    on_air: boolean;
    cue: boolean;
    bpm: number;
    pitch: number;
    beat: number;
    bar: number;
    beat_phase: number;
    position: number;
    track_loaded: boolean;
    packets_per_sec: number | null;
    jitter_ms: number | null;
  }>;
  timing: Array<{
    player: number;
    current_bpm: number;
    current_beat: number;
    current_bar: number;
    current_phase: number;
    master_clock_time: number;
    packet_smoothing_active: boolean;
    drift_correction_active: boolean;
  }>;
  outputs: ReturnType<typeof useStore.getState>["outputs"];
}

function applySnapshot(data: Partial<SnapshotData>, store: ReturnType<typeof useStore.getState>) {
  if (data.devices) store.setDevices(data.devices);
  if (data.players) {
    const decks = new Map(
      data.players.map((p) => [
        p.player,
        {
          ...blankDeck(p.player),
                playing: p.playing,
                master: p.master,
                sync: p.sync,
                on_air: p.on_air ?? false,
                cue: p.cue,
          bpm: p.bpm,
          pitch: p.pitch,
          beat: p.beat,
          bar: p.bar,
          beat_phase: p.beat_phase,
          position_seconds: p.position,
          track_loaded: p.track_loaded,
          packets_per_sec: p.packets_per_sec,
          jitter_ms: p.jitter_ms,
        },
      ]),
    );
    store.setDeckStates(decks);
  }
  for (const t of data.timing ?? []) store.setPlayerTiming(t);
  if (data.outputs) store.setOutputs(data.outputs);
}

/**
 * Maps one wire message to the store. Tags are the Rust variant names verbatim
 * (SystemEvent's own serde tag), not the dotted `event_type()` strings.
 */
function handleEvent(data: any, store: ReturnType<typeof useStore.getState>) {
  switch (data?.type) {
    case "Snapshot":
      applySnapshot(data.data, store);
      break;
    case "DeviceConnected":
    case "DeviceUpdated":
      store.upsertDevice(data.data);
      break;
    case "DeviceDisconnected": {
      const id = data.data;
      store.removeDevice(id);

      break;
    }
    case "DeckPlay":
    case "DeckPause":
    case "DeckCue":
      store.patchDeckState(data.data.player, {
        playing: data.data.playing,
        master: data.data.master,
        sync: data.data.sync,
        on_air: data.data.on_air,
        cue: data.data.cue,
        bpm: data.data.bpm,
        pitch: data.data.pitch,
        beat: data.data.beat,
        bar: data.data.bar,
        track_loaded: data.data.track_loaded,
      });
      break;
    case "DeckTrackLoaded": {
      const player = data.data.player;
      const m = data.data.metadata ?? {};
      store.patchDeckState(player, { track_loaded: true });
      store.updateTrackMetadata(player, {
        player,
        title: m.title ?? "",
        artist: m.artist ?? "",
        duration_seconds: m.duration ?? 0,
        key: m.key ?? null,
      });
      break;
    }
    case "DeckPositionUpdate":
      if (data.data.native) {
        const matches = store.devices.filter((device) => device.connected && device.player_number === data.data.player);
        if (matches.length !== 1 || matches[0].ip !== data.data.source) break;
      }
      store.patchDeckState(data.data.player, {
        position_seconds: data.data.position_seconds,
      });
      break;
    case "BeatEvent": {
      const beat = data.data;
      if (beat?.Tick) {
        const { player, beat: b, bar } = beat.Tick;
        store.patchDeckState(player, { beat: b, bar });
      }
      break;
    }
    case "TimingUpdate": {
      // Deck rows read the timing map directly, so this must not also clone the
      // whole deck-state map at 30 Hz per player just to carry the phase.
      store.setPlayerTiming(data.data);
      break;
    }
    default:
      break;
  }
}

const VIEWS: View[] = ["live", "preflight", "devices", "outputs", "studio", "cues", "show", "diagnostics"];

function viewFromHash(): View {
  const hash = window.location.hash.slice(1).split("/")[0] as View;
  if (hash === "routing") return "studio";
  return VIEWS.includes(hash) ? hash : "live";
}

export default function App() {
  const [view, setView] = useState<View>(viewFromHash);
  const changeView = (next: View) => {
    setView(next);
    history.replaceState(null, "", `#${next}`);
  };
  const eventCount = useRef(0);
  const devices = useStore((s) => s.devices);
  const wsConnected = useStore((s) => s.wsConnected);
  const show = useStore((s) => s.show);

  useEffect(() => {
    const onHash = () => setView(viewFromHash());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  useEffect(() => {
    let stopped = false;
    let ws: WebSocket | undefined;
    let reconnect: ReturnType<typeof setTimeout>;
    let retryDelay = 500;
    const waveformRequests = new Map<number, symbol>();

    async function loadWaveforms(list: Device[]) {
      const connected = list.filter(
        (d) =>
          d.connected &&
          d.player_number != null &&
          d.player_number >= 1 &&
          d.player_number <= 6,
      );
      await Promise.all(
        connected.map(async (device) => {
          const player = device.player_number!;
          const request = Symbol();
          waveformRequests.set(player, request);
          try {
            const w = await fetchWaveform(player);
            if (stopped || waveformRequests.get(player) !== request || !useStore.getState().devices.some(
              (current) => current.connected && current.id === device.id && current.player_number === player,
            )) return;
            useStore.getState().setWaveform(
              player,
              w.available
                ? {
                    title: w.title ?? "",
                    artist: w.artist ?? "",
                    duration_seconds: w.duration_seconds ?? 0,
                    peaks: w.peaks ?? [],
                    cuePoints: w.cue_points ?? [],
                  }
                : null,
            );
          } catch {
            // A transport timeout does not invalidate the last confirmed analysis.
          }
        }),
      );
    }

    async function connect() {
      const socket = await connectWebSocket(
        (data) => {
          if (stopped) return;
          eventCount.current += 1;
          if (data?.type === "DeckTrackLoaded" && typeof data.data?.player === "number") {
            const player = data.data.player;
            waveformRequests.delete(player);
            useStore.getState().setWaveform(player, null);
          }
          handleEvent(data, useStore.getState());
          if (data?.type === "Snapshot") {
            const store = useStore.getState();
            void loadWaveforms(store.devices);
          }
        },
        () => {
          if (stopped) return;
          retryDelay = 500;
          useStore.getState().setWsConnected(true);
        },
        () => {
          if (stopped) return;
          useStore.getState().setWsConnected(false);
          reconnect = setTimeout(connect, retryDelay);
          retryDelay = Math.min(retryDelay * 2, 5000);
        },
      );
      if (stopped) socket.close();
      else ws = socket;
    }

    void connect();

    // REST is a fallback and a health probe, never the live deck transport:
    //  - when the socket is down, re-sync the full state;
    //  - either way, ping /status for latency + configured outputs.
    let busy = false;
    async function pollFallback() {
      if (busy) return;
      busy = true;
      const store = useStore.getState();
      const t0 = performance.now();
      try {
        if (!store.wsConnected) {
          const [players, devices] = await Promise.all([
            fetchPlayers(),
            fetchDevices(),
          ]);
          if (stopped) return;
          if (!useStore.getState().wsConnected) {
            applySnapshot({
              devices: Array.isArray(devices) ? devices : undefined,
              players: Array.isArray(players) ? players : undefined,
            }, store);
          }
        }
        const status = await fetchStatus();
        if (stopped) return;
        store.setRestLatency(performance.now() - t0);
        if (status?.outputs) store.setOutputs(status.outputs);
        if (!isDesktop) store.setShow(typeof status?.show?.required === "boolean" && typeof status?.show?.armed === "boolean" ? status.show : null);
        store.setSkippedDeliveries(typeof status?.event_bus_skipped_deliveries === "number" ? status.event_bus_skipped_deliveries : null);
      } catch {
        if (!stopped) {
          store.setRestLatency(null);
          if (!isDesktop) store.setShow(null);
          useStore.setState({ outputs: null });
          store.setSkippedDeliveries(null);
          if (!useStore.getState().wsConnected) {
            applySnapshot({ devices: [], players: [] }, store);
          }
        }
      } finally {
        busy = false;
      }
    }
    void pollFallback();
    const fallback = setInterval(pollFallback, 2500);

    const waveformPoll = setInterval(() => {
      void loadWaveforms(useStore.getState().devices);
    }, 2500);

    const rateTick = setInterval(() => {
      useStore.getState().setEventsPerSec(eventCount.current);
      eventCount.current = 0;
    }, 1000);

    let showBusy = false;
    async function pollShow() {
      if (showBusy) return;
      showBusy = true;
      const previous = useStore.getState().show;
      try {
        const state = await invoke<{ required: boolean; armed: boolean; handover?: boolean }>("show_status");
        if (!stopped && useStore.getState().show === previous) useStore.getState().setShow(state);
      } catch {
        if (!stopped && useStore.getState().show === previous) useStore.getState().setShow(null);
      } finally {
        showBusy = false;
      }
    }
    if (isDesktop) void pollShow();
    const showPoll = isDesktop ? setInterval(pollShow, 1000) : undefined;

    let smpteBusy = false;
    async function pollSmpte() {
      if (smpteBusy) return;
      smpteBusy = true;
      try {
        const status = await smpteStatus();
        if (!stopped) useStore.getState().setSmpte(status);
      } catch {
        /* desktop-only command; ignore in a browser */
      } finally {
        smpteBusy = false;
      }
    }
    if (isDesktop) void pollSmpte();
    const smptePoll = isDesktop ? setInterval(pollSmpte, 120) : undefined;

    return () => {
      stopped = true;
      clearTimeout(reconnect);
      ws?.close();
      clearInterval(fallback);
      clearInterval(waveformPoll);
      clearInterval(rateTick);
      clearInterval(smptePoll);
      clearInterval(showPoll);
    };
  }, []);

  const online = devices.filter(
    (d) =>
      d.connected &&
      d.player_number != null &&
      d.player_number >= 1 &&
      d.player_number <= 6,
  ).length;

  const heading =
    view === "live"
      ? {
          title: "Live",
          subtitle: `${online} ${online === 1 ? "deck" : "decks"} online · Pro DJ Link`,
        }
      : view === "preflight" ? { title: "Preflight", subtitle: "Show connections and routing" }
      : view === "devices"
        ? { title: "Devices", subtitle: "Pro DJ Link network" }
        : view === "show" ? { title: "Show", subtitle: "Record and rehearse" }
        : view === "cues" ? { title: "Cue timeline", subtitle: "Track cues and show projects" }
        : view === "outputs"
          ? { title: "Outputs", subtitle: "OSC · MIDI · SMPTE LTC" }
          : { title: "Diagnostics", subtitle: "Transport, timing and link health" };

  return (
    <div className="flex flex-col h-full" style={{ background: "var(--bg)" }}>
      <TitleBar />
      <div className="flex flex-1 min-h-0">
        <Sidebar view={view} onChange={changeView} />
        <div className="flex flex-col flex-1 min-w-0 min-h-0">
          <UpdateBanner disarmed={show?.armed === false && !show.handover} />
          {view !== "studio" && <TopBar title={heading.title} subtitle={heading.subtitle} actions={show?.required && (
            <button type="button" onClick={() => changeView("show")}
              className={`border px-3 py-1.5 font-bold ${show.armed ? "border-[#73ed9f] text-[#73ed9f]" : "border-[#ffcc66] text-[#ffcc66]"}`}>
              {show.armed ? "Show armed" : "Show disarmed"}
            </button>
          )} />}
          <main className={view === "studio" ? "flex flex-1 min-h-0 overflow-hidden" : "flex-1 min-h-0 overflow-auto"}>
            {view === "live" && <LiveView />}
            {view === "preflight" && <PreflightView />}
            {view === "devices" && <DevicesView />}
            {view === "outputs" && <OutputsView />}
            {view === "studio" && <GraphStudioView />}
            {view === "cues" && <CueTimelineView />}
            {view === "show" && <ShowView />}
            {view === "diagnostics" && <DiagnosticsView />}
          </main>
          <StatusBar />
        </div>
      </div>
      {!wsConnected && (
        <span className="sr-only" role="status">
          Polling fallback mode
        </span>
      )}
    </div>
  );
}

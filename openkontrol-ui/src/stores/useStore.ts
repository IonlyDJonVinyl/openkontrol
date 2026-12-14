import { create } from "zustand";
import type { SmpteStatus } from "../lib/api";

export interface Device {
  id: string;
  model: string | Record<string, string>;
  ip: string;
  mac: number[];
  player_number: number | null;
  device_name: string;
  firmware_version: string;
  connected: boolean;
  last_seen: string;
  first_seen: string;
}

export function formatModel(model: Device["model"]): string {
  if (typeof model === "string") {
    return (
      ({
        Cdj3000: "CDJ-3000",
        Cdj2000Nxs2: "CDJ-2000NXS2",
        Cdj2000Nxs: "CDJ-2000NXS",
        Xdj: "XDJ",
        DjmA9: "DJM-A9",
        Djm900Nxs2: "DJM-900NXS2",
        Djm750: "DJM-750",
        DjmV10: "DJM-V10",
      }) as Record<string, string>
    )[model] ?? model;
  }
  const [kind, value] = Object.entries(model)[0] ?? ["", "Unknown"];
  if (kind === "AlphaTheta") return `AlphaTheta ${value}`;
  return value;
}

export interface DeckState {
  player: number;
  playing: boolean;
  sync: boolean;
  master: boolean;
  on_air: boolean;
  cue: boolean;
  bpm: number;
  pitch: number;
  beat: number;
  bar: number;
  beat_phase: number;
  position_seconds: number;
  track_loaded: boolean;
  packets_per_sec: number | null;
  jitter_ms: number | null;
}

export interface TimingInfo {
  master_bpm: number;
  current_beat: number;
  current_bar: number;
  current_phase: number;
  jitter_ms: number | null;
  packets_per_sec: number | null;
  clock_quality: "good" | "fair" | "poor" | null;
  master_player: number | null;
  drift_correction_active: boolean;
  packet_smoothing_active?: boolean;
}

export interface PlayerTiming {
  player: number;
  current_bpm: number;
  current_beat: number;
  current_bar: number;
  current_phase: number;
  master_clock_time: number;
  packet_smoothing_active: boolean;
  drift_correction_active: boolean;
}

export interface OutputChannel {
  configured: boolean;
  active: boolean;
  endpoint: string;
}

export interface OutputsInfo {
  osc: OutputChannel;
  osc_runtime?: {
    bound: boolean;
    destinations: number;
    datagrams_sent: number;
    startup_failover?: string[];
    send_errors: number;
    last_error: string | null;
  } | null;
  midi: OutputChannel;
  midi_runtime?: {
    connected: boolean;
    ports: string[];
    messages_sent: number;
    last_error: string | null;
  } | null;
  websocket: OutputChannel;
}

export interface TrackMetadata {
  player: number;
  title: string;
  artist: string;
  duration_seconds: number;
  key: string | null;
}

export interface WaveformInfo {
  title: string;
  artist: string;
  duration_seconds: number;
  peaks: number[];
  cuePoints: number[];
}

export function blankDeck(player: number): DeckState {
  return {
    player,
    playing: false,
    sync: false,
    master: false,
    on_air: false,
    cue: false,
    bpm: 0,
    pitch: 0,
    beat: 0,
    bar: 0,
    beat_phase: 0,
    position_seconds: 0,
    track_loaded: false,
    packets_per_sec: null,
    jitter_ms: null,
  };
}

interface AppStore {
  devices: Device[];
  deckStates: Map<number, DeckState>;
  playerTiming: Map<number, PlayerTiming>;
  trackMetadata: Map<number, TrackMetadata>;
  waveforms: Map<number, WaveformInfo>;
  timing: TimingInfo | null;
  outputs: OutputsInfo | null;
  smpte: SmpteStatus | null;
  wsConnected: boolean;

  restLatencyMs: number | null;
  eventsPerSec: number | null;
  skippedDeliveries: number | null;
  show: { required: boolean; armed: boolean; handover?: boolean; restore_blocked?: boolean } | null;
  startedAt: number;

  setDevices: (devices: Device[]) => void;
  upsertDevice: (device: Device) => void;
  removeDevice: (id: string) => void;
  setDeckStates: (states: Map<number, DeckState>) => void;
  updateDeckState: (player: number, state: DeckState) => void;
  patchDeckState: (player: number, patch: Partial<DeckState>) => void;
  setPlayerTiming: (timing: PlayerTiming) => void;
  updateTrackMetadata: (player: number, meta: TrackMetadata) => void;
  setWaveform: (player: number, info: WaveformInfo | null) => void;
  setTiming: (timing: TimingInfo) => void;
  setOutputs: (outputs: OutputsInfo) => void;
  setSmpte: (smpte: SmpteStatus) => void;
  setWsConnected: (connected: boolean) => void;
  setRestLatency: (ms: number | null) => void;
  setEventsPerSec: (n: number) => void;
  setSkippedDeliveries: (count: number | null) => void;
  setShow: (show: AppStore["show"]) => void;
}

function reconcileDevices(previous: AppStore, devices: Device[]) {
  const lost = previous.devices.filter((old) => old.player_number != null && old.connected &&
    !devices.some((d) => d.connected && d.id === old.id && d.player_number === old.player_number));
  if (!lost.length) return { devices };
  const deckStates = new Map(previous.deckStates);
  const playerTiming = new Map(previous.playerTiming);
  const trackMetadata = new Map(previous.trackMetadata);
  const waveforms = new Map(previous.waveforms);
  for (const device of lost) {
    const player = device.player_number!;
    deckStates.delete(player);
    playerTiming.delete(player);
    trackMetadata.delete(player);
    waveforms.delete(player);
  }
  return { devices, deckStates, playerTiming, trackMetadata, waveforms };
}

export const useStore = create<AppStore>((set) => ({
  devices: [],
  deckStates: new Map(),
  playerTiming: new Map(),
  trackMetadata: new Map(),
  waveforms: new Map(),
  timing: null,
  outputs: null,
  smpte: null,
  wsConnected: false,
  restLatencyMs: null,
  eventsPerSec: null,
  skippedDeliveries: null,
  show: null,
  startedAt: Date.now(),

  setDevices: (devices) => set((prev) => reconcileDevices(prev, devices)),

  upsertDevice: (device) =>
    set((prev) => {
      const others = prev.devices.filter((d) => d.id !== device.id);
      return reconcileDevices(prev, [...others, device]);
    }),

  removeDevice: (id) =>
    set((prev) => reconcileDevices(prev, prev.devices.filter((d) => d.id !== id))),

  setDeckStates: (deckStates) => set({ deckStates }),

  updateDeckState: (player, state) =>
    set((prev) => {
      const next = new Map(prev.deckStates);
      next.set(player, state);
      return { deckStates: next };
    }),

  patchDeckState: (player, patch) =>
    set((prev) => {
      const next = new Map(prev.deckStates);
      const base = next.get(player) ?? blankDeck(player);
      next.set(player, { ...base, ...patch });
      return { deckStates: next };
    }),

  setPlayerTiming: (timing) =>
    set((prev) => {
      const next = new Map(prev.playerTiming);
      next.set(timing.player, timing);
      return { playerTiming: next };
    }),

  updateTrackMetadata: (player, meta) =>
    set((prev) => {
      const next = new Map(prev.trackMetadata);
      next.set(player, meta);
      return { trackMetadata: next };
    }),

  setWaveform: (player, info) =>
    set((prev) => {
      const next = new Map(prev.waveforms);
      if (info) next.set(player, info);
      else next.delete(player);
      return { waveforms: next };
    }),

  setTiming: (timing) => set({ timing }),
  setOutputs: (outputs) => set({ outputs }),
  setSmpte: (smpte) => set({ smpte }),
  setWsConnected: (connected) => set({ wsConnected: connected }),
  setRestLatency: (ms) => set({ restLatencyMs: ms }),
  setEventsPerSec: (n) => set({ eventsPerSec: n }),
  setSkippedDeliveries: (count) => set({ skippedDeliveries: count }),
  setShow: (show) => set({ show }),
}));

/** The player the show clock should follow: flagged master first, then the
 * lowest active deck reporting a BPM. */
export function masterPlayer(state: {
  deckStates: Map<number, DeckState>;
}): number | null {
  // A deck with a default BPM but no track must not become the show clock.
  const players = [...state.deckStates.values()].filter(
    (d) => d.bpm > 0 && d.track_loaded,
  );
  if (!players.length) return null;
  const flagged = players.find((d) => d.master);
  if (flagged) return flagged.player;
  // A loaded deck is the tempo master even while paused; prefer a playing one
  // when several decks have a BPM, so the show clock follows the live source.
  const playing = players.filter((d) => d.playing);
  const pool = playing.length ? playing : players;
  return pool.reduce((a, b) => (b.player < a.player ? b : a)).player;
}

/** Aggregate master timing, preferring measured per-player engine state. */
export function selectTiming(state: {
  deckStates: Map<number, DeckState>;
  playerTiming: Map<number, PlayerTiming>;
  timing: TimingInfo | null;
}): TimingInfo | null {
  const player = masterPlayer(state);
  if (player == null) return state.timing;
  const deck = state.deckStates.get(player);
  const t = state.playerTiming.get(player);
  if (!deck) return state.timing;
  return {
    master_bpm: t?.current_bpm ?? deck.bpm,
    current_beat: t?.current_beat ?? deck.beat,
    current_bar: t?.current_bar ?? deck.bar,
    current_phase: t?.current_phase ?? deck.beat_phase,
    jitter_ms: deck.jitter_ms,
    packets_per_sec: deck.packets_per_sec,
    clock_quality:
      deck.jitter_ms == null
        ? null
        : deck.jitter_ms < 8
          ? "good"
          : deck.jitter_ms < 25
            ? "fair"
            : "poor",
    master_player: player,
    drift_correction_active: t?.drift_correction_active ?? false,
    packet_smoothing_active: t?.packet_smoothing_active ?? false,
  };
}

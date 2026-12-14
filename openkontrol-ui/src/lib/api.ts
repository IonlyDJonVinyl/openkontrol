import { invoke } from "@tauri-apps/api/tauri";

// The desktop app runs the engines and the local API in-process, so these point
// at ourselves rather than a separately-launched daemon. A browser build talks
// to a daemon on the same host over its normal ports.
export const isDesktop = "__TAURI_IPC__" in window;

// The desktop shell always talks to its own loopback bridge. A browser build
// may be served from another host, so it follows the page's hostname.
const host = isDesktop
  ? "127.0.0.1"
  : typeof window !== "undefined" && window.location.hostname
    ? window.location.hostname
    : "127.0.0.1";

const ports = isDesktop
  ? invoke<{ rest: number; websocket: number }>("bridge_ports").catch(() => ({
      rest: 8080,
      websocket: 8081,
    }))
  : Promise.resolve({ rest: 8080, websocket: 8081 });

async function getJson(path: string) {
  const { rest } = await ports;
  const res = await fetch(`http://${host}:${rest}${path}`, {
    signal: AbortSignal.timeout(2500),
  });
  if (!res.ok) throw new Error(`${path} -> ${res.status}`);
  return res.json();
}

export const fetchStatus = () => getJson("/status");
export const fetchTrack = () => getJson("/track");
export const fetchDevices = () => getJson("/devices");
export const fetchPlayers = () => getJson("/players");
export const fetchPlayerState = (player: number) => getJson(`/players/${player}`);
export const fetchBpm = () => getJson("/bpm");
export const fetchBeat = () => getJson("/beat");
export const fetchTiming = () => getJson("/timing");

export interface WaveformResponse {
  available: boolean;
  title?: string;
  artist?: string;
  duration_seconds?: number;
  peaks?: number[];
  cue_points?: number[];
}

// Only ever populated when testing against the CDJ Simulator - real Pro DJ
// Link hardware has no equivalent metadata channel, so this reports
// `available: false` there, which the deck row treats as "no analysis".
export const fetchWaveform = (player: number): Promise<WaveformResponse> =>
  getJson(`/waveform/${player}`);

// ---------------------------------------------------------------------------
// SMPTE LTC timecode
//
// These go through Tauri commands rather than HTTP: starting the generator puts
// a live signal on a real audio output, so it stays an explicit action from the
// app itself rather than something any page could trigger.
// ---------------------------------------------------------------------------

export interface SmpteStatus {
  running: boolean;
  timecode: string | null;
  frame_rate: string | null;
  simulator_deck?: number | null;
  native_deck?: number | null;
  signal_active?: boolean;
  studio?: boolean;
  audio?: {
    mode: string;
    sample_rate_hz: number;
    channels: number;
    sample_format: string;
    buffer: string;
    receiver_verified: boolean;
  } | null;
  device: string | null;
}

export const smpteStatus = (): Promise<SmpteStatus> => invoke("smpte_status");
export const smpteDevices = (): Promise<string[]> => invoke("smpte_devices");
export const smpteStart = (
  device: string | null,
  frameRate: string,
): Promise<SmpteStatus> => invoke("smpte_start", { device, frameRate });
export const smpteStop = (): Promise<void> => invoke("smpte_stop");

export async function connectWebSocket(
  onMessage: (data: any) => void,
  onConnected: () => void,
  onDisconnected: () => void,
): Promise<WebSocket> {
  const { websocket } = await ports;
  const ws = new WebSocket(`ws://${host}:${websocket}/ws`);

  ws.onopen = () => onConnected();
  ws.onclose = () => onDisconnected();
  ws.onerror = () => ws.close();

  ws.onmessage = (event) => {
    try {
      onMessage(JSON.parse(event.data));
    } catch (e) {
      console.error("Failed to parse WebSocket message:", e);
    }
  };

  return ws;
}

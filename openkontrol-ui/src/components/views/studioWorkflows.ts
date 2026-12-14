import type { Point, StudioDocument, StudioDraft, StudioEdge, StudioNode } from "./studioDocument";
import { annotationLimit, clampPoint } from "./studioDocument";

export const workflowTemplates = [
  { id: "resolume", name: "Deck → Resolume", description: "Launch a clip on a confirmed pause-to-play transition." },
  { id: "ltc", name: "Master → LTC", description: "Follow the confirmed master deck on an audio output." },
  { id: "midi-clock", name: "BPM → MIDI Clock", description: "Send tempo to a MIDI device while the selected source plays." },
  { id: "deck-osc", name: "Deck OSC transport", description: "Forward deck transport with an optional on-air filter and verified reserve." },
  { id: "beat-osc", name: "Beat → OSC", description: "Send an OSC pulse on each observed beat of a deck." },
] as const;

export type WorkflowId = typeof workflowTemplates[number]["id"];
type OscTarget = { host: string; port: number };
export type WorkflowSettings =
  | ({ id: "resolume"; deck: number; layer: number; clip: number } & OscTarget)
  | { id: "ltc"; source: "native" | "teensy"; device: string; frameRate: string }
  | { id: "midi-clock"; deck: number | "master"; port: string }
  | ({ id: "deck-osc"; deck: number | "all"; onAir: boolean; reserve: OscTarget | null } & OscTarget)
  | ({ id: "beat-osc"; deck: number; path: string } & OscTarget);

export function resolumePath(layer: number, clip: number) {
  return `/composition/layers/${layer}/clips/${clip}/connect`;
}

function boundedInteger(value: number, minimum: number, maximum: number) {
  return Number.isInteger(value) && value >= minimum && value <= maximum;
}

export function oscTarget(host: string, port: number) {
  const parts = host.trim().split(".");
  if (parts.length !== 4 || !parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255)
    || Number(parts[0]) < 1 || Number(parts[0]) >= 224 || Number(parts[3]) === 255) {
    throw new Error("Enter the receiver's unicast IPv4 address.");
  }
  if (!boundedInteger(port, 1, 65535)) throw new Error("Enter a UDP port from 1 to 65535.");
  return { host: parts.join("."), port };
}

export function appendRoute(draft: StudioDraft, name: string, build: (route: {
  node: (kind: string, column: number, row: number, params?: StudioNode["params"]) => string;
  connect: (from: string, to: string, socket: string) => void;
}) => void): StudioDraft {
  const frames = draft.annotations?.frames ?? [];
  if (frames.length >= annotationLimit) throw new Error("The graph has reached its frame limit.");
  const fallbackPosition = (index: number) => ({ x: 28 + index % 3 * 306, y: 24 + Math.floor(index / 3) * 318 });
  const existingPositions = [
    ...draft.document.nodes.map(({ id }, index) => draft.layout[id] ?? fallbackPosition(index)),
    ...(draft.annotations?.comments ?? []).map(({ position }) => position),
  ];
  const origin: Point = existingPositions.length
    ? { x: Math.min(...existingPositions.map(({ x }) => x)), y: Math.max(...existingPositions.map(({ y }) => y)) + 440 }
    : { x: 32, y: 50 };
  const nodes: StudioNode[] = [];
  const edges: StudioEdge[] = [];
  const positions: Record<string, Point> = {};
  const node = (kind: string, column: number, row: number, params: StudioNode["params"] = {}) => {
    const id = crypto.randomUUID();
    nodes.push({ id, kind, params });
    positions[id] = clampPoint({ x: origin.x + column * 310, y: origin.y + row * 280 });
    return id;
  };
  const connect = (from: string, to: string, socket: string) => {
    edges.push({ id: crypto.randomUUID(), from: { node: from, socket: "out" }, to: { node: to, socket } });
  };

  build({ node, connect });
  const document: StudioDocument = { ...draft.document,
    nodes: [...draft.document.nodes, ...nodes], edges: [...draft.document.edges, ...edges] };
  if (document.nodes.length > 512 || document.edges.length > 2048) throw new Error("The graph is full.");
  return {
    ...draft, document, layout: { ...draft.layout, ...positions },
    annotations: { frames: [...frames, { id: crypto.randomUUID(), title: name, nodes: nodes.map(({ id }) => id) }],
      comments: draft.annotations?.comments ?? [] },
  };
}

export function addWorkflow(draft: StudioDraft, settings: WorkflowSettings): StudioDraft {
  const name = workflowTemplates.find((workflow) => workflow.id === settings.id)!.name;
  return appendRoute(draft, name, ({ node, connect }) => {
    if ("deck" in settings && settings.deck !== "master" && settings.deck !== "all" && !boundedInteger(settings.deck, 1, 6)) {
      throw new Error("Choose a deck from 1 to 6.");
    }
    switch (settings.id) {
      case "resolume": {
        const { deck, layer, clip } = settings;
        const target = oscTarget(settings.host, settings.port);
        if (!boundedInteger(layer, 1, 65535) || !boundedInteger(clip, 1, 65535)) {
          throw new Error("Choose the Resolume layer and clip slot.");
        }
        const playing = node("deck_playing", 0, 0, { deck });
        const edge = node("rising_edge", 1, 0);
        const value = node("number", 1, 1, { value: 1 });
        const output = node("osc_out_int", 2, 0, { ...target, path: resolumePath(layer, clip) });
        connect(playing, edge, "in");
        connect(edge, output, "trigger");
        connect(value, output, "in");
        break;
      }
      case "ltc": {
        const { source, device, frameRate } = settings;
        if (!device || !["24", "25", "29.97", "29.97 DF", "30"].includes(frameRate)) {
          throw new Error("Choose an audio output and frame rate.");
        }
        const position = node(source === "teensy" ? "master_teensy_position" : "master_position", 0, 0);
        const playing = node("master_playing", 0, 1);
        const output = node("ltc_out", 1, 0, { device, frame_rate: frameRate });
        connect(position, output, "seconds");
        connect(playing, output, "playing");
        break;
      }
      case "midi-clock": {
        const { deck, port } = settings;
        if (!port) throw new Error("Choose a MIDI output port.");
        const bpm = deck === "master" ? node("master_bpm", 0, 0) : node("deck_bpm", 0, 0, { deck });
        const playing = deck === "master" ? node("master_playing", 0, 1) : node("deck_playing", 0, 1, { deck });
        const clock = node("midi_clock", 1, 0);
        const output = node("midi_out_clock", 2, 0, { port });
        connect(bpm, clock, "bpm");
        connect(playing, clock, "playing");
        connect(clock, output, "in");
        break;
      }
      case "deck-osc": {
        const target = oscTarget(settings.host, settings.port);
        const reserve = settings.reserve ? oscTarget(settings.reserve.host, settings.reserve.port) : null;
        if (reserve && reserve.host === target.host && reserve.port === target.port) {
          throw new Error("Choose a distinct reserve receiver.");
        }
        node("osc_out_deck_link", 0, 0, { ...target, on_air: settings.onAir,
          ...(settings.deck === "all" ? {} : { deck: settings.deck }),
          ...(reserve ? { reserve_host: reserve.host, reserve_port: reserve.port } : {}) });
        break;
      }
      case "beat-osc": {
        const target = oscTarget(settings.host, settings.port);
        const path = settings.path.trim();
        if (!/^\/(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+$/.test(path) || path.length > 256
          || path.split("/").some((part) => part === "." || part === "..")) {
          throw new Error("Enter a concrete OSC address such as /visuals/beat.");
        }
        connect(node("deck_beat", 0, 0, { deck: settings.deck }),
          node("osc_out_trigger", 1, 0, { ...target, path }), "in");
        break;
      }
    }
  });
}

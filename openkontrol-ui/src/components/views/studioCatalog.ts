import type { NodeDescriptor, SocketDescriptor } from "./studioDocument";

export type NodeCategory = "Sources" | "Logic & math" | "Timing" | "Outputs" | "Utility" | "Modules";

export function nodeCategory(kind: string, category?: NodeCategory): NodeCategory {
  if (category) return category;
  if (kind.startsWith("module:")) return "Modules";
  if (/^(deck_|teensy_|input_|osc_in_|midi_in_|track_cue|track_change)/.test(kind)) return "Sources";
  if (/^(osc_out_|midi_out_|ltc_out)/.test(kind)) return "Outputs";
  if (/^(delay|timer|cooldown|every_n|sequence|beat_)/.test(kind)) return "Timing";
  if (/^(reroute_|monitor_|number$|boolean$|text$)/.test(kind)) return "Utility";
  return "Logic & math";
}

export function inlineSockets(node: NodeDescriptor, type: SocketDescriptor["signal_type"]) {
  if (!["Logic & math", "Timing", "Utility"].includes(nodeCategory(node.kind))) return null;
  const required = node.inputs.filter((socket) => socket.required);
  const input = required.length === 1 ? required[0] : null;
  const output = node.outputs.find((socket) => socket.signal_type === type);
  return input?.signal_type === type && output ? { input, output } : null;
}

export const categoryOrder: NodeCategory[] = ["Sources", "Logic & math", "Timing", "Outputs", "Utility", "Modules"];

export const searchTerms: Record<string, string> = {
  deck_position: "playback playhead time seconds DJ Link",
  teensy_position: "playback playhead time seconds simulator",
  deck_bpm: "tempo speed beats per minute",
  input_trigger: "manual pulse event button bang",
  track_cue: "cue scheduling show cue point",
  rising_edge: "boolean pulse rising edge detection",
  track_change: "metadata new track load",
  teensy_title: "track metadata title name song",
  teensy_artist: "track metadata artist performer",
  teensy_duration: "track metadata duration length time",
  deck_track_loaded: "track metadata presence loaded source",
  deck_downbeat: "bar beat one",
  clamp: "limit min max constrain",
  range_map: "normalize map scale",
  monitor_number: "debug watch inspect preview meter",
};

export const signalHelp = {
  number: ["Number", "A continuous value, such as BPM, seconds or a control amount."],
  bool: ["Boolean", "A true/false state. Use it as a condition for a Gate or Switch."],
  trigger: ["Event", "A one-shot pulse, such as a beat or cue. It carries no level."],
  text: ["Text", "A string, such as a track title or an OSC message value."],
} as const;
export type SocketType = keyof typeof signalHelp;

export function socketHelp(socket: SocketDescriptor, input: boolean) {
  const [type, explanation] = signalHelp[socket.signal_type];
  const usage = input && socket.required ? " Required input." : "";
  const modulation: Record<string, string> = {
    base: " The starting value before modulation.",
    modulator: " The signal that changes the base value.",
    depth: " Another live signal controls how much modulation is applied. Unconnected: use the node's amount.",
  };
  return `${input ? "Input" : "Output"} · ${socket.id} · ${type}
${explanation}${usage}${input ? modulation[socket.id] ?? "" : ""}`;
}

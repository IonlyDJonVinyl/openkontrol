use std::collections::BTreeSet;

use super::{
    builtins::socket, single, valid_device_name, GraphDocument, GraphError, GraphNode,
    NodeDescriptor, ParameterDescriptor, Registry, Signal, SignalType, SocketDescriptor,
    TextFormat, TimerContext, Values,
};

const fn integer(id: &'static str, min: u8, max: u8) -> ParameterDescriptor {
    ParameterDescriptor {
        id,
        signal_type: SignalType::Number,
        required: true,
        min: Some(min as f64),
        max: Some(max as f64),
        integer: true,
        text_format: None,
    }
}

const PORT: ParameterDescriptor = ParameterDescriptor {
    id: "port",
    signal_type: SignalType::Text,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: Some(TextFormat::DeviceName),
};
const CHANNEL: ParameterDescriptor = integer("channel", 1, 16);
const NOTE: ParameterDescriptor = integer("note", 0, 127);
const VELOCITY: ParameterDescriptor = integer("velocity", 1, 127);
const CONTROLLER: ParameterDescriptor = integer("controller", 0, 127);
const DECK_NOTES: &str = "midi_out_deck_notes";
const DECK_NOTE_PARAMS: &[ParameterDescriptor] = &[PORT, integer("deck", 1, 6)];

pub fn deck_midi_binding(node: &GraphNode) -> Option<(&str, u8)> {
    if node.kind != DECK_NOTES {
        return None;
    }
    let port = node
        .params
        .get("port")?
        .as_str()
        .filter(|port| valid_device_name(port))?;
    let deck = u8::try_from(node.params.get("deck")?.as_u64()?).ok()?;
    (1..=6).contains(&deck).then_some((port, deck))
}

const NOTE_INPUT: &[ParameterDescriptor] = &[PORT, CHANNEL, NOTE];
const NOTE_OUTPUT: &[ParameterDescriptor] = &[PORT, CHANNEL, NOTE, VELOCITY];
const CC: &[ParameterDescriptor] = &[PORT, CHANNEL, CONTROLLER];

const OUT_TRIGGER: &[SocketDescriptor] = &[socket("out", SignalType::Trigger)];
const OUT_NUMBER: &[SocketDescriptor] = &[socket("out", SignalType::Number)];
const IN_TRIGGER: &[SocketDescriptor] = &[socket("in", SignalType::Trigger)];
const CLOCK_INPUTS: &[SocketDescriptor] = &[
    socket("bpm", SignalType::Number),
    socket("playing", SignalType::Bool),
];
const IN_CC: &[SocketDescriptor] = &[
    socket("in", SignalType::Number),
    socket("trigger", SignalType::Trigger),
];
const SEND_CC: &[SocketDescriptor] = &[
    socket("out", SignalType::Number),
    socket("send", SignalType::Trigger),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiBinding<'a> {
    pub port: &'a str,
    pub channel: u8,
    pub kind: MidiBindingKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiBindingKind {
    InNoteOn { note: u8 },
    InNoteOff { note: u8 },
    InCc { controller: u8 },
    InCcTrigger { controller: u8 },
    OutNote { note: u8, velocity: u8 },
    OutCc { controller: u8 },
    OutClock,
}

pub fn midi_binding(node: &GraphNode) -> Option<MidiBinding<'_>> {
    let integer = |key, min, max| {
        let number = node.params.get(key)?.as_f64()?;
        (number >= f64::from(min) && number <= f64::from(max) && number.fract() == 0.0)
            .then_some(number as u8)
    };
    let note = || integer("note", 0, 127);
    let controller = || integer("controller", 0, 127);
    let kind = match node.kind.as_str() {
        "midi_in_note_on" => MidiBindingKind::InNoteOn { note: note()? },
        "midi_in_note_off" => MidiBindingKind::InNoteOff { note: note()? },
        "midi_in_cc" => MidiBindingKind::InCc {
            controller: controller()?,
        },
        "midi_in_cc_trigger" => MidiBindingKind::InCcTrigger {
            controller: controller()?,
        },
        "midi_out_note" => MidiBindingKind::OutNote {
            note: note()?,
            velocity: integer("velocity", 1, 127)?,
        },
        "midi_out_clock" => MidiBindingKind::OutClock,
        "midi_out_cc" => MidiBindingKind::OutCc {
            controller: controller()?,
        },
        _ => return None,
    };
    let port = node
        .params
        .get("port")?
        .as_str()
        .filter(|port| valid_device_name(port))?;
    Some(MidiBinding {
        port,
        channel: if kind == MidiBindingKind::OutClock {
            0
        } else {
            integer("channel", 1, 16)?
        },
        kind,
    })
}

pub fn midi_cc_value(signal: &Signal) -> Option<u8> {
    if let Signal::Number(value) = signal {
        if (0.0..=127.0).contains(value) && value.fract() == 0.0 {
            return Some(*value as u8);
        }
    }
    None
}

fn clock_tick(
    values: &Values,
    state: &mut Values,
    clock: &mut TimerContext<'_>,
) -> Result<Values, &'static str> {
    let bpm = match values.get("bpm") {
        Some(Signal::Number(bpm)) if (20.0..=300.0).contains(bpm) => Some(*bpm),
        _ => None,
    };
    let Some(bpm) = bpm.filter(|_| values.get("playing") == Some(&Signal::Bool(true))) else {
        state.clear();
        clock.cancel();
        return Ok(Values::new());
    };
    let period = 60_000.0 / (24.0 * bpm);
    let now = clock.time_ms() as f64;
    let horizon = clock.horizon_ms() as f64;
    let (next, emit) = match (state.get("period"), state.get("next")) {
        (Some(Signal::Number(old_period)), Some(Signal::Number(next))) if clock.due() => {
            // Skip missed ticks after a stall instead of delivering a MIDI burst.
            let skipped = ((horizon - next) / period).floor().max(0.0);
            let first_future = next + (skipped + 1.0) * period;
            (
                first_future,
                horizon - now <= period / 2.0 && *old_period == period,
            )
        }
        (Some(Signal::Number(old_period)), Some(Signal::Number(next))) if *old_period != period => {
            let phase_remaining = ((next - now) / old_period).clamp(0.0, 1.0);
            (now + phase_remaining * period, false)
        }
        (Some(_), Some(_)) => return Ok(Values::new()),
        _ => (now + period, false),
    };
    clock.cancel();
    clock.schedule_after(((next - now).round() as u64).max(1))?;
    state.insert("period".into(), Signal::Number(period));
    state.insert("next".into(), Signal::Number(next));
    Ok(if emit {
        single("out", Signal::Trigger)
    } else {
        Values::new()
    })
}

pub(super) fn register(registry: &mut Registry) {
    registry
        .register_timed(
            NodeDescriptor {
                kind: "midi_clock",
                label: "Tempo to MIDI Clock",
                inputs: CLOCK_INPUTS,
                outputs: OUT_TRIGGER,
                parameters: &[],
                source: None,
            },
            |values, _, state, clock| clock_tick(values, state, clock),
        )
        .expect("built-in MIDI timing descriptor");
    registry
        .register(
            NodeDescriptor {
                kind: "midi_out_clock",
                label: "MIDI Clock output",
                inputs: IN_TRIGGER,
                outputs: OUT_TRIGGER,
                parameters: &[PORT],
                source: None,
            },
            Some(|values, _, _| {
                Ok(values
                    .get("in")
                    .cloned()
                    .map_or_else(Values::new, |signal| single("out", signal)))
            }),
        )
        .expect("built-in MIDI Clock output descriptor");
    for (kind, label, outputs, parameters) in [
        ("midi_in_note_on", "MIDI note-on", OUT_TRIGGER, NOTE_INPUT),
        ("midi_in_note_off", "MIDI note-off", OUT_TRIGGER, NOTE_INPUT),
        ("midi_in_cc", "MIDI control value", OUT_NUMBER, CC),
        (
            "midi_in_cc_trigger",
            "MIDI control trigger",
            OUT_TRIGGER,
            CC,
        ),
    ] {
        registry
            .register(
                NodeDescriptor {
                    kind,
                    label,
                    inputs: &[],
                    outputs,
                    parameters,
                    source: Some(outputs[0].signal_type),
                },
                None,
            )
            .expect("built-in MIDI input descriptor");
    }
    registry
        .register(
            NodeDescriptor {
                kind: "midi_out_note",
                label: "MIDI note pulse",
                inputs: IN_TRIGGER,
                outputs: OUT_TRIGGER,
                parameters: NOTE_OUTPUT,
                source: None,
            },
            Some(|values, _, _| {
                Ok(values
                    .get("in")
                    .cloned()
                    .map_or_else(Values::new, |signal| single("out", signal)))
            }),
        )
        .expect("built-in MIDI note descriptor");

    registry
        .register(
            NodeDescriptor {
                kind: "midi_out_cc",
                label: "MIDI control output",
                inputs: IN_CC,
                outputs: SEND_CC,
                parameters: CC,
                source: None,
            },
            Some(|values, _, _| {
                let Some(value) = values.get("in") else {
                    return Ok(Values::new());
                };
                if midi_cc_value(value).is_none() {
                    return if values.contains_key("trigger") {
                        Err("MIDI control value must be an integer from 0 to 127")
                    } else {
                        Ok(Values::new())
                    };
                }
                let mut output = single("out", value.clone());
                if values.contains_key("trigger") {
                    output.insert("send".into(), Signal::Trigger);
                }
                Ok(output)
            }),
        )
        .expect("built-in MIDI control descriptor");
    registry
        .register(
            NodeDescriptor {
                kind: DECK_NOTES,
                label: "MIDI deck beat notes",
                inputs: &[],
                outputs: &[],
                parameters: DECK_NOTE_PARAMS,
                source: None,
            },
            Some(|_, _, _| Ok(Values::new())),
        )
        .expect("built-in MIDI deck note descriptor");
    registry.register_validator(validate_bindings);
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Family {
    Note,
    Control,
    Clock,
}

fn endpoint(binding: MidiBinding<'_>) -> (&str, u8, Family, u8) {
    let (family, key) = match binding.kind {
        MidiBindingKind::OutClock => (Family::Clock, 0),
        MidiBindingKind::InNoteOn { note }
        | MidiBindingKind::InNoteOff { note }
        | MidiBindingKind::OutNote { note, .. } => (Family::Note, note),
        MidiBindingKind::InCc { controller }
        | MidiBindingKind::InCcTrigger { controller }
        | MidiBindingKind::OutCc { controller } => (Family::Control, controller),
    };
    (binding.port, binding.channel, family, key)
}

fn validate_bindings(document: &GraphDocument) -> Result<(), GraphError> {
    let mut inputs = BTreeSet::new();
    let mut outputs = Vec::new();
    for node in &document.nodes {
        let Some(binding) = midi_binding(node) else {
            continue;
        };
        match binding.kind {
            MidiBindingKind::OutNote { .. }
            | MidiBindingKind::OutCc { .. }
            | MidiBindingKind::OutClock => {
                outputs.push((node, endpoint(binding)));
            }
            _ => {
                inputs.insert(endpoint(binding));
            }
        }
    }

    let mut deck_outputs = document.nodes.iter().filter(|node| node.kind == DECK_NOTES);
    if let Some(node) = deck_outputs.next() {
        let (port, _) = deck_midi_binding(node).ok_or_else(|| {
            GraphError::new("midi_deck_config", "Choose an exact MIDI output and deck")
                .at_node(&node.id)
        })?;
        if let Some(duplicate) = deck_outputs.next() {
            return Err(GraphError::new(
                "midi_deck_route",
                "Only one MIDI deck beat-note transport is supported",
            )
            .at_node(&duplicate.id));
        }
        if outputs.iter().any(|(_, endpoint)| endpoint.0 == port)
            || inputs.iter().any(|(name, channel, family, note)| {
                *name == port
                    && *channel == 1
                    && *family == Family::Note
                    && [48, 50, 52, 53].contains(note)
            })
        {
            return Err(GraphError::new(
                "midi_deck_overlap",
                "MIDI deck beat-note port overlaps another graph output or matching input",
            )
            .at_node(&node.id));
        }
    }
    let mut destinations = BTreeSet::new();
    for (node, destination) in outputs {
        if inputs.contains(&destination) {
            return Err(GraphError::new(
                "midi_feedback",
                "MIDI output would match an input on the same named port",
            )
            .at_node(&node.id));
        }
        if !destinations.insert(destination) {
            return Err(GraphError::new(
                "midi_duplicate_destination",
                "MIDI destination already has an output node",
            )
            .at_node(&node.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{GraphRuntime, InputUpdate};

    fn clock_runtime() -> GraphRuntime {
        let document = serde_json::from_value(serde_json::json!({
            "version": 2, "id": "clock-test",
            "nodes": [
                {"id": "bpm", "kind": "input_number"},
                {"id": "playing", "kind": "input_bool"},
                {"id": "clock", "kind": "midi_clock"},
                {"id": "port", "kind": "midi_out_clock", "params": {"port": "MIDI test"}}
            ],
            "edges": [
                {"id": "bpm-clock", "from": {"node": "bpm", "socket": "out"}, "to": {"node": "clock", "socket": "bpm"}},
                {"id": "playing-clock", "from": {"node": "playing", "socket": "out"}, "to": {"node": "clock", "socket": "playing"}},
                {"id": "clock-port", "from": {"node": "clock", "socket": "out"}, "to": {"node": "port", "socket": "in"}}
            ]
        })).unwrap();
        GraphRuntime::new(Registry::builtin().compile(&document).unwrap()).unwrap()
    }

    #[test]
    fn clock_has_24_pulses_per_quarter_note_and_skips_stalled_ticks() {
        let mut graph = clock_runtime();
        graph.apply("bpm", Signal::Number(120.0)).unwrap();
        assert_eq!(graph.next_deadline(), None);
        graph.apply("playing", Signal::Bool(true)).unwrap();
        let times: Vec<_> = (1..=1000)
            .flat_map(|now| graph.advance_to(now).unwrap())
            .filter(|frame| frame.pulsed.contains_key("port"))
            .map(|frame| frame.time_ms)
            .collect();
        assert_eq!(times.len(), 48);
        assert_eq!(times.first(), Some(&21));
        assert_eq!(times.last(), Some(&1000));
        assert!(times
            .windows(2)
            .all(|pair| (20..=21).contains(&(pair[1] - pair[0]))));

        let frames = graph.advance_to(2501).unwrap();
        assert!(frames.len() <= 2);
        assert!(
            frames
                .iter()
                .filter(|frame| frame.pulsed.contains_key("port"))
                .count()
                <= 1
        );
        assert!(graph.next_deadline().unwrap() > 2501);
        graph
            .apply_batch(&[InputUpdate {
                node: "bpm".into(),
                signal: None,
            }])
            .unwrap();
        assert_eq!(graph.next_deadline(), None);
        assert!(graph.advance_to(5000).unwrap().is_empty());
    }

    #[test]
    fn tempo_change_preserves_phase_and_a_paused_source_cancels_deadlines() {
        let mut graph = clock_runtime();
        graph.apply("bpm", Signal::Number(120.0)).unwrap();
        graph.apply("playing", Signal::Bool(true)).unwrap();
        graph.advance_to(10).unwrap();
        graph.apply("bpm", Signal::Number(60.0)).unwrap();
        assert_eq!(graph.next_deadline(), Some(32));
        graph.apply("playing", Signal::Bool(false)).unwrap();
        assert_eq!(graph.next_deadline(), None);
        graph.apply("playing", Signal::Bool(true)).unwrap();
        assert!(graph.next_deadline().unwrap() > 32);
        graph.reset().unwrap();
        assert_eq!(graph.next_deadline(), None);
    }
}

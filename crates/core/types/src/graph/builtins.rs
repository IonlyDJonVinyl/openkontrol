use super::{
    single, NodeDescriptor, NodeKernel, ParameterDescriptor, Registry, Signal, SignalType,
    SocketDescriptor, TimedNodeKernel, Values, MAX_DELAY_MS,
};

pub(super) const fn socket(id: &'static str, signal_type: SignalType) -> SocketDescriptor {
    SocketDescriptor {
        id,
        signal_type,
        required: true,
    }
}

const NUMBER: &[SocketDescriptor] = &[socket("out", SignalType::Number)];
const BOOL: &[SocketDescriptor] = &[socket("out", SignalType::Bool)];
const TEXT: &[SocketDescriptor] = &[socket("out", SignalType::Text)];
const TRIGGER: &[SocketDescriptor] = &[socket("out", SignalType::Trigger)];
const REROUTE_NUMBER: &[SocketDescriptor] = &[socket("in", SignalType::Number)];
const REROUTE_BOOL: &[SocketDescriptor] = &[socket("in", SignalType::Bool)];
const REROUTE_TEXT: &[SocketDescriptor] = &[socket("in", SignalType::Text)];
const REROUTE_TRIGGER: &[SocketDescriptor] = &[socket("in", SignalType::Trigger)];
const NUMBER_PAIR: &[SocketDescriptor] = &[
    socket("a", SignalType::Number),
    socket("b", SignalType::Number),
];
const BOOL_PAIR: &[SocketDescriptor] =
    &[socket("a", SignalType::Bool), socket("b", SignalType::Bool)];
const BOOL_INPUT: &[SocketDescriptor] = &[socket("in", SignalType::Bool)];
const GATE_INPUT: &[SocketDescriptor] = &[
    socket("trigger", SignalType::Trigger),
    socket("condition", SignalType::Bool),
];
const COUNTER_INPUT: &[SocketDescriptor] = &[
    socket("trigger", SignalType::Trigger),
    SocketDescriptor {
        id: "reset",
        signal_type: SignalType::Trigger,
        required: false,
    },
];
const NUMBER_SWITCH: &[SocketDescriptor] = &[
    socket("condition", SignalType::Bool),
    socket("if_true", SignalType::Number),
    socket("if_false", SignalType::Number),
];
const BOOL_SWITCH: &[SocketDescriptor] = &[
    socket("condition", SignalType::Bool),
    socket("if_true", SignalType::Bool),
    socket("if_false", SignalType::Bool),
];
const NUMBER_PARAMETER: &[ParameterDescriptor] = &[ParameterDescriptor {
    id: "value",
    signal_type: SignalType::Number,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: None,
}];
const BOOL_PARAMETER: &[ParameterDescriptor] = &[ParameterDescriptor {
    id: "value",
    signal_type: SignalType::Bool,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: None,
}];
const TEXT_PARAMETER: &[ParameterDescriptor] = &[ParameterDescriptor {
    id: "value",
    signal_type: SignalType::Text,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: None,
}];
const DECK: &[ParameterDescriptor] = &[ParameterDescriptor {
    id: "deck",
    signal_type: SignalType::Number,
    required: true,
    min: Some(1.0),
    max: Some(6.0),
    integer: true,
    text_format: None,
}];

const DELAY_MS: &[ParameterDescriptor] = &[ParameterDescriptor {
    id: "duration_ms",
    signal_type: SignalType::Number,
    required: true,
    min: Some(1.0),
    max: Some(MAX_DELAY_MS as f64),
    integer: true,
    text_format: None,
}];

const CUE_ID: &[ParameterDescriptor] = &[ParameterDescriptor {
    id: "cue_id",
    signal_type: SignalType::Text,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: None,
}];

pub(super) fn register(registry: &mut Registry) {
    for (kind, label, outputs, parameters) in [
        ("input_number", "Number input", NUMBER, &[][..]),
        ("input_bool", "Boolean input", BOOL, &[][..]),
        ("input_text", "Text input", TEXT, &[][..]),
        ("input_trigger", "Trigger input", TRIGGER, &[][..]),
        ("track_cue", "Track cue", TRIGGER, CUE_ID),
        ("deck_bpm", "Deck BPM", NUMBER, DECK),
        ("deck_beat", "Deck beat", TRIGGER, DECK),
        ("deck_downbeat", "Deck downbeat", TRIGGER, DECK),
        ("track_change", "Track change", TRIGGER, DECK),
        ("deck_position", "DJ Link position", NUMBER, DECK),
        ("teensy_position", "Teensy position", NUMBER, DECK),
        ("deck_playing", "Deck playing", BOOL, DECK),
        ("deck_on_air", "Deck on-air", BOOL, DECK),
        ("deck_master", "Deck master", BOOL, DECK),
        ("master_deck_number", "Selected master deck", NUMBER, &[]),
        ("master_bpm", "Master BPM", NUMBER, &[]),
        ("master_playing", "Master playing", BOOL, &[]),
        ("master_position", "Master DJ Link position", NUMBER, &[]),
        (
            "master_teensy_position",
            "Master Teensy position",
            NUMBER,
            &[],
        ),
        ("deck_track_loaded", "Deck track loaded", BOOL, DECK),
        ("teensy_title", "Teensy track title", TEXT, DECK),
        ("teensy_artist", "Teensy track artist", TEXT, DECK),
        ("teensy_duration", "Teensy track duration", NUMBER, DECK),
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
            .expect("built-in source descriptor");
    }

    registry.register_validator(|document| {
        for node in document
            .nodes
            .iter()
            .filter(|node| node.kind == "track_cue")
        {
            if !node
                .params
                .get("cue_id")
                .and_then(serde_json::Value::as_str)
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .is_some_and(|id| !id.is_nil())
            {
                return Err(super::GraphError::new(
                    "cue_id",
                    "Enter a cue ID from the cue project",
                )
                .at_node(&node.id));
            }
        }
        Ok(())
    });

    for (kind, label, signal_type, outputs) in [
        (
            "reroute_number",
            "Reroute number",
            SignalType::Number,
            NUMBER,
        ),
        ("reroute_text", "Reroute text", SignalType::Text, TEXT),
        ("reroute_bool", "Reroute boolean", SignalType::Bool, BOOL),
        (
            "reroute_trigger",
            "Reroute trigger",
            SignalType::Trigger,
            TRIGGER,
        ),
    ] {
        let inputs = match signal_type {
            SignalType::Number => REROUTE_NUMBER,
            SignalType::Bool => REROUTE_BOOL,
            SignalType::Trigger => REROUTE_TRIGGER,
            SignalType::Text => REROUTE_TEXT,
        };
        registry
            .register(
                NodeDescriptor {
                    kind,
                    label,
                    inputs,
                    outputs,
                    parameters: &[],
                    source: None,
                },
                Some(|values, _, _| {
                    Ok(values
                        .get("in")
                        .map_or_else(Values::new, |value| single("out", value.clone())))
                }),
            )
            .expect("built-in reroute descriptor");
    }

    let kernels: &[(
        &str,
        &str,
        &[SocketDescriptor],
        &[SocketDescriptor],
        &[ParameterDescriptor],
        NodeKernel,
    )] = &[
        (
            "number",
            "Number",
            &[],
            NUMBER,
            NUMBER_PARAMETER,
            |_, params, _| {
                Ok(single(
                    "out",
                    Signal::Number(params["value"].as_f64().expect("validated parameter")),
                ))
            },
        ),
        (
            "boolean",
            "Boolean",
            &[],
            BOOL,
            BOOL_PARAMETER,
            |_, params, _| {
                Ok(single(
                    "out",
                    Signal::Bool(params["value"].as_bool().expect("validated parameter")),
                ))
            },
        ),
        ("text", "Text", &[], TEXT, TEXT_PARAMETER, |_, params, _| {
            let text = params["value"].as_str().expect("validated parameter");
            Ok(single("out", Signal::Text(text.to_owned())))
        }),
        ("add", "Add", NUMBER_PAIR, NUMBER, &[], |values, _, _| {
            Ok(number_pair(values, |a, b| Signal::Number(a + b)))
        }),
        (
            "subtract",
            "Subtract",
            NUMBER_PAIR,
            NUMBER,
            &[],
            |values, _, _| Ok(number_pair(values, |a, b| Signal::Number(a - b))),
        ),
        (
            "multiply",
            "Multiply",
            NUMBER_PAIR,
            NUMBER,
            &[],
            |values, _, _| Ok(number_pair(values, |a, b| Signal::Number(a * b))),
        ),
        (
            "divide",
            "Divide",
            NUMBER_PAIR,
            NUMBER,
            &[],
            |values, _, _| {
                if values.get("b") == Some(&Signal::Number(0.0)) {
                    return Err("Division by zero");
                }
                Ok(number_pair(values, |a, b| Signal::Number(a / b)))
            },
        ),
        (
            "greater",
            "Greater than",
            NUMBER_PAIR,
            BOOL,
            &[],
            |values, _, _| Ok(number_pair(values, |a, b| Signal::Bool(a > b))),
        ),
        (
            "less",
            "Less than",
            NUMBER_PAIR,
            BOOL,
            &[],
            |values, _, _| Ok(number_pair(values, |a, b| Signal::Bool(a < b))),
        ),
        ("equal", "Equal", NUMBER_PAIR, BOOL, &[], |values, _, _| {
            Ok(number_pair(values, |a, b| Signal::Bool(a == b)))
        }),
        ("and", "And", BOOL_PAIR, BOOL, &[], |values, _, _| {
            Ok(bool_pair(values, |a, b| a && b))
        }),
        ("or", "Or", BOOL_PAIR, BOOL, &[], |values, _, _| {
            Ok(bool_pair(values, |a, b| a || b))
        }),
        ("not", "Not", BOOL_INPUT, BOOL, &[], |values, _, _| {
            Ok(match values.get("in") {
                Some(Signal::Bool(value)) => single("out", Signal::Bool(!value)),
                _ => Values::new(),
            })
        }),
        (
            "switch_number",
            "Number switch",
            NUMBER_SWITCH,
            NUMBER,
            &[],
            |values, _, _| Ok(switch(values)),
        ),
        (
            "switch_bool",
            "Boolean switch",
            BOOL_SWITCH,
            BOOL,
            &[],
            |values, _, _| Ok(switch(values)),
        ),
        (
            "gate",
            "Trigger gate",
            GATE_INPUT,
            TRIGGER,
            &[],
            |values, _, _| {
                Ok(
                    if values.get("condition") == Some(&Signal::Bool(true))
                        && values.contains_key("trigger")
                    {
                        single("out", Signal::Trigger)
                    } else {
                        Values::new()
                    },
                )
            },
        ),
        (
            "rising_edge",
            "Rising edge",
            BOOL_INPUT,
            TRIGGER,
            &[],
            |values, _, state| {
                Ok(match values.get("in").cloned() {
                    Some(value) => {
                        let previous = state.insert("last".into(), value.clone());
                        if previous == Some(Signal::Bool(false)) && value == Signal::Bool(true) {
                            single("out", Signal::Trigger)
                        } else {
                            Values::new()
                        }
                    }
                    None => {
                        state.remove("last");
                        Values::new()
                    }
                })
            },
        ),
        (
            "counter",
            "Counter",
            COUNTER_INPUT,
            NUMBER,
            &[],
            |values, _, state| {
                let previous = state.get("count").cloned().unwrap_or(Signal::Number(0.0));
                let Signal::Number(mut count) = previous else {
                    return Err("Invalid counter state");
                };
                if values.contains_key("reset") {
                    count = 0.0;
                } else if values.contains_key("trigger") {
                    const MAX_EXACT_COUNT: f64 = 9_007_199_254_740_991.0;
                    if count >= MAX_EXACT_COUNT {
                        return Err("Counter exceeded exact integer range");
                    }
                    count += 1.0;
                }
                let value = Signal::Number(count);
                state.insert("count".into(), value.clone());
                Ok(single("out", value))
            },
        ),
    ];
    for &(kind, label, inputs, outputs, parameters, kernel) in kernels {
        registry
            .register(
                NodeDescriptor {
                    kind,
                    label,
                    inputs,
                    outputs,
                    parameters,
                    source: None,
                },
                Some(kernel),
            )
            .expect("built-in kernel descriptor");
    }
    let timers: &[(&str, &str, TimedNodeKernel)] = &[
        (
            "timer",
            "Retriggerable timer",
            |values, params, _, clock| {
                if values.contains_key("reset") {
                    clock.cancel();
                    return Ok(Values::new());
                }
                if values.contains_key("trigger") {
                    clock.cancel();
                    clock.schedule_after(duration_ms(params))?;
                }
                Ok(trigger_when(clock.due()))
            },
        ),
        ("delay", "Trigger delay", |values, params, _, clock| {
            if values.contains_key("reset") {
                clock.cancel();
                return Ok(Values::new());
            }
            if values.contains_key("trigger") {
                clock.schedule_after(duration_ms(params))?;
            }
            Ok(trigger_when(clock.due()))
        }),
    ];
    for &(kind, label, kernel) in timers {
        registry
            .register_timed(
                NodeDescriptor {
                    kind,
                    label,
                    inputs: COUNTER_INPUT,
                    outputs: TRIGGER,
                    parameters: DELAY_MS,
                    source: None,
                },
                kernel,
            )
            .expect("built-in timer definition");
    }
}

fn number_pair(values: &Values, operator: impl FnOnce(f64, f64) -> Signal) -> Values {
    match (values.get("a"), values.get("b")) {
        (Some(Signal::Number(a)), Some(Signal::Number(b))) => single("out", operator(*a, *b)),
        _ => Values::new(),
    }
}

fn bool_pair(values: &Values, operator: impl FnOnce(bool, bool) -> bool) -> Values {
    match (values.get("a"), values.get("b")) {
        (Some(Signal::Bool(a)), Some(Signal::Bool(b))) => {
            single("out", Signal::Bool(operator(*a, *b)))
        }
        _ => Values::new(),
    }
}

fn switch(values: &Values) -> Values {
    let socket = match values.get("condition") {
        Some(Signal::Bool(true)) => "if_true",
        Some(Signal::Bool(false)) => "if_false",
        _ => return Values::new(),
    };
    values
        .get(socket)
        .cloned()
        .map_or_else(Values::new, |value| single("out", value))
}

fn duration_ms(params: &super::Parameters) -> u64 {
    params["duration_ms"].as_f64().expect("validated duration") as u64
}

fn trigger_when(due: bool) -> Values {
    if due {
        single("out", Signal::Trigger)
    } else {
        Values::new()
    }
}

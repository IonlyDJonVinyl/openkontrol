use super::{
    GraphDocument, GraphError, NodeDescriptor, NodeKernel, ParameterDescriptor, Registry, Signal,
    SignalType, SocketDescriptor, Values, builtins::socket, single,
};

const NUMBER: &[SocketDescriptor] = &[socket("out", SignalType::Number)];
const BOOLEAN: &[SocketDescriptor] = &[socket("out", SignalType::Bool)];
const TEXT: &[SocketDescriptor] = &[socket("out", SignalType::Text)];
const MONITOR_BOOL: &[SocketDescriptor] = &[socket("in", SignalType::Bool)];
const MONITOR_TEXT: &[SocketDescriptor] = &[socket("in", SignalType::Text)];
const MONITOR_PULSE: &[SocketDescriptor] = &[socket("in", SignalType::Trigger)];
const PULSE: &[SocketDescriptor] = &[socket("out", SignalType::Trigger)];
const VALUE: &[SocketDescriptor] = &[socket("in", SignalType::Number)];
const CONTROL: &[SocketDescriptor] = &[
    socket("in", SignalType::Trigger),
    SocketDescriptor {
        id: "reset",
        signal_type: SignalType::Trigger,
        required: false,
    },
];
const SEQUENCE: &[SocketDescriptor] = &[
    socket("out", SignalType::Number),
    socket("cycle", SignalType::Trigger),
];
const fn number(id: &'static str) -> ParameterDescriptor {
    ParameterDescriptor {
        id,
        signal_type: SignalType::Number,
        required: true,
        min: None,
        max: None,
        integer: false,
        text_format: None,
    }
}
const fn integer(id: &'static str, min: f64, max: f64) -> ParameterDescriptor {
    ParameterDescriptor {
        min: Some(min),
        max: Some(max),
        integer: true,
        ..number(id)
    }
}
const MODULATION: &[SocketDescriptor] = &[
    socket("base", SignalType::Number),
    socket("modulator", SignalType::Number),
    SocketDescriptor {
        id: "depth",
        signal_type: SignalType::Number,
        required: false,
    },
];
const AMOUNT: &[ParameterDescriptor] = &[number("amount")];
const LIMIT: &[ParameterDescriptor] = &[number("threshold")];
const BOUNDS: &[ParameterDescriptor] = &[number("min"), number("max")];
const RANGE: &[ParameterDescriptor] = &[
    number("in_min"),
    number("in_max"),
    number("out_min"),
    number("out_max"),
];
const RESPONSE: &[ParameterDescriptor] = &[integer("response_ms", 20.0, 4000.0)];
const COOLDOWN: &[ParameterDescriptor] = &[integer("duration_ms", 1.0, 86_400_000.0)];
const DIVISION: &[ParameterDescriptor] = &[integer("count", 1.0, 512.0)];

fn read(values: &Values, key: &str) -> Option<f64> {
    match values.get(key) {
        Some(Signal::Number(value)) => Some(*value),
        _ => None,
    }
}

fn descriptor(
    kind: &'static str,
    label: &'static str,
    inputs: &'static [SocketDescriptor],
    outputs: &'static [SocketDescriptor],
    parameters: &'static [ParameterDescriptor],
) -> NodeDescriptor {
    NodeDescriptor {
        kind,
        label,
        inputs,
        outputs,
        parameters,
        source: None,
    }
}

pub(super) fn register(registry: &mut Registry) {
    let nodes: &[(NodeDescriptor, NodeKernel)] = &[
        (
            descriptor("modulate", "Modulate value", MODULATION, NUMBER, AMOUNT),
            |values, params, _| {
                let (Some(base), Some(modulator)) =
                    (read(values, "base"), read(values, "modulator"))
                else {
                    return Ok(Values::new());
                };
                let depth =
                    read(values, "depth").unwrap_or_else(|| params["amount"].as_f64().unwrap());
                Ok(single(
                    "out",
                    Signal::Number(modulator.mul_add(depth, base)),
                ))
            },
        ),
        (
            descriptor("threshold", "Threshold", VALUE, BOOLEAN, LIMIT),
            |values, params, _| {
                Ok(read(values, "in").map_or_else(Values::new, |value| {
                    single(
                        "out",
                        Signal::Bool(value >= params["threshold"].as_f64().unwrap()),
                    )
                }))
            },
        ),
        (
            descriptor("clamp", "Clamp", VALUE, NUMBER, BOUNDS),
            |values, params, _| {
                Ok(read(values, "in").map_or_else(Values::new, |value| {
                    single(
                        "out",
                        Signal::Number(value.clamp(
                            params["min"].as_f64().unwrap(),
                            params["max"].as_f64().unwrap(),
                        )),
                    )
                }))
            },
        ),
        (
            descriptor("range_map", "Map range", VALUE, NUMBER, RANGE),
            |values, params, _| {
                let Some(value) = read(values, "in") else {
                    return Ok(Values::new());
                };
                let [a, b, c, d] = ["in_min", "in_max", "out_min", "out_max"]
                    .map(|key| params[key].as_f64().unwrap());
                let fraction = ((value - a) / (b - a)).clamp(0.0, 1.0);
                Ok(single(
                    "out",
                    Signal::Number(c * (1.0 - fraction) + d * fraction),
                ))
            },
        ),
        (
            descriptor("absolute", "Absolute value", VALUE, NUMBER, &[]),
            |values, _, _| {
                Ok(read(values, "in").map_or_else(Values::new, |value| {
                    single("out", Signal::Number(value.abs()))
                }))
            },
        ),
        (
            descriptor("toggle", "Toggle", CONTROL, BOOLEAN, &[]),
            |values, _, state| {
                let previous = state.get("value") == Some(&Signal::Bool(true));
                let current =
                    !values.contains_key("reset") && (previous ^ values.contains_key("in"));
                state.insert("value".into(), Signal::Bool(current));
                Ok(single("out", Signal::Bool(current)))
            },
        ),
        (
            descriptor("every_n", "Every N pulses", CONTROL, PULSE, DIVISION),
            |values, params, state| {
                if values.contains_key("reset") {
                    state.clear();
                    return Ok(Values::new());
                }
                if !values.contains_key("in") {
                    return Ok(Values::new());
                }
                let modulo = params["count"].as_f64().unwrap() as u64;
                let next = (read(state, "step").unwrap_or(0.0) as u64 + 1) % modulo;
                state.insert("step".into(), Signal::Number(next as f64));
                Ok(if next == 0 {
                    single("out", Signal::Trigger)
                } else {
                    Values::new()
                })
            },
        ),
        (
            descriptor("sequence", "Step sequence", CONTROL, SEQUENCE, DIVISION),
            |values, params, state| {
                let length = params["count"].as_f64().unwrap() as u64;
                let previous = read(state, "step").unwrap_or(0.0) as u64;
                let trigger = values.contains_key("in") && !values.contains_key("reset");
                let next = if values.contains_key("reset") {
                    0
                } else if trigger {
                    previous % length + 1
                } else {
                    previous
                };
                state.insert("step".into(), Signal::Number(next as f64));
                let mut result = single("out", Signal::Number(next as f64));
                if trigger && previous == length {
                    result.insert("cycle".into(), Signal::Trigger);
                }
                Ok(result)
            },
        ),
    ];
    for (descriptor, kernel) in nodes {
        registry
            .register(*descriptor, Some(*kernel))
            .expect("processing descriptor");
    }
    registry
        .register_timed(
            descriptor("cooldown", "Trigger cooldown", CONTROL, PULSE, COOLDOWN),
            |values, params, state, clock| {
                if values.contains_key("reset") {
                    state.clear();
                    return Ok(Values::new());
                }
                let now = clock.time_ms() as f64;
                if values.contains_key("in") && now >= read(state, "next").unwrap_or(0.0) {
                    state.insert(
                        "next".into(),
                        Signal::Number(now + params["duration_ms"].as_f64().unwrap()),
                    );
                    return Ok(single("out", Signal::Trigger));
                }
                Ok(Values::new())
            },
        )
        .expect("cooldown descriptor");
    registry
        .register_timed(
            descriptor("smooth", "Smooth value", VALUE, NUMBER, RESPONSE),
            |values, params, state, clock| {
                let Some(value) = read(values, "in") else {
                    state.clear();
                    clock.cancel();
                    return Ok(Values::new());
                };
                let now = clock.time_ms() as f64;
                let from = read(state, "value").unwrap_or(value);
                let target = read(state, "target").unwrap_or(value);
                let elapsed = now - read(state, "time").unwrap_or(now);
                let weight = (-elapsed / params["response_ms"].as_f64().unwrap()).exp();
                let mut next = target * (1.0 - weight) + from * weight;
                let epsilon = 0.00001 * next.abs().max(value.abs()).max(1.0);
                clock.cancel();
                if (next - value).abs() <= epsilon {
                    next = value;
                } else {
                    clock.schedule_after(20)?;
                }
                state.insert("time".into(), Signal::Number(now));
                state.insert("target".into(), Signal::Number(value));
                state.insert("value".into(), Signal::Number(next));
                Ok(single("out", Signal::Number(next)))
            },
        )
        .expect("smoothing descriptor");

    for (kind, label, inputs, outputs) in [
        ("monitor_number", "Monitor number", VALUE, NUMBER),
        ("monitor_bool", "Monitor boolean", MONITOR_BOOL, BOOLEAN),
        ("monitor_text", "Monitor text", MONITOR_TEXT, TEXT),
        ("monitor_trigger", "Monitor trigger", MONITOR_PULSE, PULSE),
    ] {
        registry
            .register(
                descriptor(kind, label, inputs, outputs, &[]),
                Some(|values, _, _| {
                    Ok(values
                        .get("in")
                        .map_or_else(Values::new, |value| single("out", value.clone())))
                }),
            )
            .expect("monitor descriptor");
    }
    registry.register_validator(validate_ranges);
}

fn validate_ranges(document: &GraphDocument) -> Result<(), GraphError> {
    for node in &document.nodes {
        let value = |key: &str| node.params.get(key).and_then(serde_json::Value::as_f64);
        let valid = match node.kind.as_str() {
            "clamp" => value("min").zip(value("max")).is_some_and(|(a, b)| a <= b),
            "range_map" => value("in_min")
                .zip(value("in_max"))
                .is_some_and(|(a, b)| a < b && (b - a).is_finite()),
            _ => true,
        };
        if !valid {
            return Err(GraphError::new(
                "parameter_range",
                "Minimum and maximum do not form a valid range",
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
    use serde_json::{Value, json};

    fn document(kind: &str, params: Value, source: &str) -> GraphDocument {
        serde_json::from_value(json!({"version":2, "id":"processing", "nodes":[
            {"id":"source","kind":source},{"id":"test","kind":kind,"params":params}
        ], "edges":[{"id":"wire","from":{"node":"source","socket":"out"},"to":{"node":"test","socket":"in"}}]}))
            .unwrap()
    }

    fn run(kind: &str, params: Value, source: &str) -> GraphRuntime {
        GraphRuntime::new(
            Registry::builtin()
                .compile(&document(kind, params, source))
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn range_nodes_validate_bounds_and_propagate_missing_values() {
        let registry = Registry::builtin();
        let invalid = document("clamp", json!({"min":12,"max":5}), "input_number");
        assert_eq!(
            registry.compile(&invalid).err().unwrap().code,
            "parameter_range"
        );
        let mut clamp = run("clamp", json!({"min":2,"max":4}), "input_number");
        clamp.apply("source", Signal::Number(8.0)).unwrap();
        assert_eq!(clamp.snapshot()["test"]["out"], Signal::Number(4.0));
        clamp
            .apply_batch(&[InputUpdate {
                node: "source".into(),
                signal: None,
            }])
            .unwrap();
        assert!(clamp.snapshot()["test"].is_empty());
        let mut map = run(
            "range_map",
            json!({"in_min":0,"in_max":10,"out_min":100,"out_max":200}),
            "input_number",
        );
        map.apply("source", Signal::Number(2.5)).unwrap();
        assert_eq!(map.snapshot()["test"]["out"], Signal::Number(125.0));
        let mut threshold = run("threshold", json!({"threshold":128}), "input_number");
        threshold.apply("source", Signal::Number(128.0)).unwrap();
        assert_eq!(threshold.snapshot()["test"]["out"], Signal::Bool(true));
    }

    #[test]
    fn smoothing_uses_virtual_time_and_clears_stale_signal() {
        let mut smooth = run("smooth", json!({"response_ms":100}), "input_number");
        smooth.apply("source", Signal::Number(0.0)).unwrap();
        smooth.apply("source", Signal::Number(1.0)).unwrap();
        assert_eq!(smooth.next_deadline(), Some(20));
        smooth.advance_to(100).unwrap();
        let value = read(&smooth.snapshot()["test"], "out").unwrap();
        assert!((value - (1.0 - (-1.0_f64).exp())).abs() < 1e-9);
        smooth
            .apply_batch(&[InputUpdate {
                node: "source".into(),
                signal: None,
            }])
            .unwrap();
        assert!(smooth.snapshot()["test"].is_empty());
        assert_eq!(smooth.next_deadline(), None);
    }

    #[test]
    fn trigger_processing_has_no_replayed_pulses() {
        let mut every = run("every_n", json!({"count":2}), "input_trigger");
        assert!(
            !every
                .apply("source", Signal::Trigger)
                .unwrap()
                .pulsed
                .contains_key("test")
        );
        assert_eq!(
            every.apply("source", Signal::Trigger).unwrap().pulsed["test"]["out"],
            Signal::Trigger
        );
        assert!(!every.apply_batch(&[]).unwrap().pulsed.contains_key("test"));
        let mut cooldown = run("cooldown", json!({"duration_ms":40}), "input_trigger");
        assert!(
            cooldown
                .apply("source", Signal::Trigger)
                .unwrap()
                .pulsed
                .contains_key("test")
        );
        cooldown.advance_to(39).unwrap();
        assert!(
            !cooldown
                .apply("source", Signal::Trigger)
                .unwrap()
                .pulsed
                .contains_key("test")
        );
        cooldown.advance_to(40).unwrap();
        assert!(
            cooldown
                .apply("source", Signal::Trigger)
                .unwrap()
                .pulsed
                .contains_key("test")
        );
        let mut toggle = run("toggle", json!({}), "input_trigger");
        toggle.apply("source", Signal::Trigger).unwrap();
        assert_eq!(toggle.snapshot()["test"]["out"], Signal::Bool(true));
        toggle.apply("source", Signal::Trigger).unwrap();
        assert_eq!(toggle.snapshot()["test"]["out"], Signal::Bool(false));
        let mut sequence = run("sequence", json!({"count":2}), "input_trigger");
        sequence.apply("source", Signal::Trigger).unwrap();
        assert_eq!(sequence.snapshot()["test"]["out"], Signal::Number(1.0));
        sequence.apply("source", Signal::Trigger).unwrap();
        assert_eq!(sequence.snapshot()["test"]["out"], Signal::Number(2.0));
        assert_eq!(
            sequence.apply("source", Signal::Trigger).unwrap().pulsed["test"]["cycle"],
            Signal::Trigger
        );
    }

    #[test]
    fn bypass_routes_the_live_input_and_never_invents_an_integration_effect() {
        let mut bypass = run("not", json!({"_bypass":true}), "input_bool");
        bypass.apply("source", Signal::Bool(true)).unwrap();
        assert_eq!(bypass.snapshot()["test"]["out"], Signal::Bool(true));
        let out = document(
            "osc_out_trigger",
            json!({
                "_bypass":true, "host":"127.0.0.1", "port":9123, "path":"/test"
            }),
            "input_trigger",
        );
        assert_eq!(
            Registry::builtin().compile(&out).err().unwrap().code,
            "bypass"
        );
    }

    #[test]
    fn depth_can_be_modulated_and_falls_back_to_the_configured_amount() {
        let document = serde_json::from_value(json!({"version":2,"id":"mod","nodes":[
            {"id":"base","kind":"number","params":{"value":10}},
            {"id":"signal","kind":"number","params":{"value":3}},
            {"id":"depth","kind":"input_number"},
            {"id":"mod","kind":"modulate","params":{"amount":2}}
        ],"edges":[
            {"id":"a","from":{"node":"base","socket":"out"},"to":{"node":"mod","socket":"base"}},
            {"id":"b","from":{"node":"signal","socket":"out"},"to":{"node":"mod","socket":"modulator"}},
            {"id":"c","from":{"node":"depth","socket":"out"},"to":{"node":"mod","socket":"depth"}}
        ]})).unwrap();
        let mut runtime =
            GraphRuntime::new(Registry::builtin().compile(&document).unwrap()).unwrap();
        assert_eq!(runtime.snapshot()["mod"]["out"], Signal::Number(16.0));
        runtime.apply("depth", Signal::Number(-1.0)).unwrap();
        assert_eq!(runtime.snapshot()["mod"]["out"], Signal::Number(7.0));
        runtime
            .apply_batch(&[InputUpdate {
                node: "depth".into(),
                signal: None,
            }])
            .unwrap();
        assert_eq!(runtime.snapshot()["mod"]["out"], Signal::Number(16.0));
    }
}

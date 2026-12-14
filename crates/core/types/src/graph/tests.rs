use super::*;

fn document(nodes: &[(&str, &str)], edges: &[(&str, &str, &str, &str)]) -> GraphDocument {
    GraphDocument {
        version: GRAPH_VERSION,
        id: "show-graph".into(),
        nodes: nodes
            .iter()
            .map(|&(id, kind)| GraphNode {
                id: id.into(),
                kind: kind.into(),
                params: Parameters::new(),
            })
            .collect(),
        edges: edges
            .iter()
            .enumerate()
            .map(|(index, &(from, from_socket, to, to_socket))| GraphEdge {
                id: format!("edge-{index}"),
                from: PortRef {
                    node: from.into(),
                    socket: from_socket.into(),
                },
                to: PortRef {
                    node: to.into(),
                    socket: to_socket.into(),
                },
            })
            .collect(),
    }
}

fn error(doc: GraphDocument) -> GraphError {
    Registry::builtin()
        .compile(&doc)
        .err()
        .expect("must reject malformed graph")
}

#[test]
fn branching_and_independent_levels_evaluate_in_fixed_order() {
    let graph = document(
        &[
            ("volume", "input_number"),
            ("limit", "input_number"),
            ("sum", "add"),
            ("gate_open", "greater"),
            ("unconnected", "input_bool"),
        ],
        &[
            ("volume", "out", "sum", "a"),
            ("limit", "out", "sum", "b"),
            ("volume", "out", "gate_open", "a"),
            ("limit", "out", "gate_open", "b"),
        ],
    );
    let registry = Registry::builtin();
    let mut ordered = GraphRuntime::new(registry.compile(&graph).unwrap()).unwrap();
    let mut permuted = graph.clone();
    permuted.nodes.reverse();
    permuted.edges.reverse();
    let mut reversed = GraphRuntime::new(registry.compile(&permuted).unwrap()).unwrap();
    for (node, signal) in [
        ("limit", Signal::Number(120.0)),
        ("volume", Signal::Number(124.0)),
        ("unconnected", Signal::Bool(false)),
    ] {
        assert_eq!(
            ordered.apply(node, signal.clone()).unwrap(),
            reversed.apply(node, signal).unwrap()
        );
        assert_eq!(ordered.snapshot(), reversed.snapshot());
    }
    assert_eq!(ordered.snapshot()["sum"]["out"], Signal::Number(244.0));
    assert_eq!(ordered.snapshot()["gate_open"]["out"], Signal::Bool(true));
    assert_eq!(
        ordered.snapshot()["unconnected"]["out"],
        Signal::Bool(false)
    );
    ordered
        .apply_batch(&[InputUpdate {
            node: "limit".into(),
            signal: None,
        }])
        .unwrap();
    assert!(ordered.snapshot()["sum"].is_empty());
    assert!(ordered.snapshot()["gate_open"].is_empty());
}

#[test]
fn validation_identifies_mismatches_connections_and_cycles() {
    let mismatch = error(document(
        &[("switch", "input_bool"), ("sum", "add")],
        &[("switch", "out", "sum", "a")],
    ));
    assert_eq!(mismatch.code, "socket_type");
    assert_eq!(mismatch.node.as_deref(), Some("sum"));
    assert_eq!(mismatch.edge.as_deref(), Some("edge-0"));
    assert_eq!(mismatch.socket.as_deref(), Some("a"));
    assert_eq!(
        error(document(
            &[("a", "not"), ("b", "not")],
            &[("a", "out", "b", "in"), ("b", "out", "a", "in")]
        ))
        .code,
        "cycle"
    );
    assert_eq!(error(document(&[("a", "not")], &[])).code, "required_input");
    assert_eq!(
        error(document(&[("beat", "deck_beat")], &[])).code,
        "parameter"
    );
    assert_eq!(
        error(document(&[("x", "input_bool"), ("x", "not")], &[])).code,
        "node_id"
    );
    assert_eq!(
        error(document(
            &[("a", "input_bool"), ("b", "input_bool"), ("not", "not")],
            &[("a", "out", "not", "in"), ("b", "out", "not", "in")]
        ))
        .code,
        "multiple_inputs"
    );
}

#[test]
fn repeated_pulses_count_once_and_level_updates_cannot_replay_them() {
    let graph = document(
        &[
            ("pulse", "input_trigger"),
            ("enable", "input_bool"),
            ("gate", "gate"),
            ("count", "counter"),
            ("reset", "input_trigger"),
        ],
        &[
            ("pulse", "out", "gate", "trigger"),
            ("enable", "out", "gate", "condition"),
            ("gate", "out", "count", "trigger"),
            ("reset", "out", "count", "reset"),
        ],
    );
    let mut runtime = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    assert_eq!(runtime.snapshot()["count"]["out"], Signal::Number(0.0));
    runtime.apply("pulse", Signal::Trigger).unwrap();
    runtime.apply("enable", Signal::Bool(true)).unwrap();
    assert_eq!(runtime.snapshot()["count"]["out"], Signal::Number(0.0));
    for count in [1.0, 2.0] {
        let report = runtime.apply("pulse", Signal::Trigger).unwrap();
        assert!(
            report
                .changes
                .iter()
                .any(|change| change.port.node == "gate" && change.after == Some(Signal::Trigger))
        );
        assert_eq!(runtime.snapshot()["count"]["out"], Signal::Number(count));
    }
    runtime.apply("enable", Signal::Bool(true)).unwrap();
    assert_eq!(runtime.snapshot()["count"]["out"], Signal::Number(2.0));
    assert!(runtime.snapshot()["gate"].is_empty());
    runtime.apply("reset", Signal::Trigger).unwrap();
    assert_eq!(runtime.snapshot()["count"]["out"], Signal::Number(0.0));
}

#[test]
fn rejected_batches_leave_previous_runtime_state_and_sequence_intact() {
    let graph = document(
        &[
            ("division", "divide"),
            ("a", "input_number"),
            ("b", "input_number"),
            ("c", "counter"),
            ("trigger", "input_trigger"),
        ],
        &[
            ("a", "out", "division", "a"),
            ("b", "out", "division", "b"),
            ("trigger", "out", "c", "trigger"),
        ],
    );
    let mut runtime = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    runtime.apply("a", Signal::Number(4.0)).unwrap();
    runtime.apply("b", Signal::Number(2.0)).unwrap();
    let saved = runtime.snapshot().clone();
    let failure = runtime
        .apply_batch(&[
            InputUpdate {
                node: "trigger".into(),
                signal: Some(Signal::Trigger),
            },
            InputUpdate {
                node: "b".into(),
                signal: Some(Signal::Number(0.0)),
            },
        ])
        .unwrap_err();
    assert_eq!(failure.node.as_deref(), Some("division"));
    assert_eq!(runtime.snapshot(), &saved);
    assert_eq!(runtime.sequence(), 2);
    assert_eq!(
        runtime
            .apply("a", Signal::Number(f64::NAN))
            .unwrap_err()
            .code,
        "input_type"
    );
    assert_eq!(
        runtime.apply("a", Signal::Bool(false)).unwrap_err().code,
        "input_type"
    );
    runtime.apply("trigger", Signal::Trigger).unwrap();
    assert_eq!(runtime.snapshot()["division"]["out"], Signal::Number(2.0));
    assert_eq!(runtime.snapshot()["c"]["out"], Signal::Number(1.0));
}

#[test]
fn deserializes_a_graph_document_and_returns_descriptors() {
    let json = serde_json::json!({
        "version":2,"id":"graph-1",
        "nodes":[{"id":"a","kind":"deck_bpm","params":{"deck":2}}],
        "edges":[]
    });
    let doc: GraphDocument = serde_json::from_value(json).unwrap();
    let registry = Registry::builtin();
    let descriptors = serde_json::to_value(registry.descriptors()).unwrap();
    let bpm = descriptors
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["kind"] == "deck_bpm")
        .unwrap();
    assert_eq!(bpm["source"], "number");
    assert_eq!(bpm["parameters"][0]["id"], "deck");
    assert_eq!(bpm["outputs"][0]["signal_type"], "number");
    let plan = registry.compile(&doc).unwrap();
    let mut runtime = GraphRuntime::new(plan).unwrap();
    let signal = serde_json::from_value(serde_json::json!({"type":"number","value":120})).unwrap();
    runtime.apply("a", signal).unwrap();
    assert_eq!(runtime.snapshot()["a"]["out"], Signal::Number(120.0));
}

#[test]
fn explicit_virtual_clock_delivers_each_delay_and_restarts_retriggerable_timer() {
    let mut graph = document(
        &[
            ("source", "input_trigger"),
            ("delay", "delay"),
            ("timer", "timer"),
            ("delayed_count", "counter"),
            ("timer_count", "counter"),
        ],
        &[
            ("source", "out", "delay", "trigger"),
            ("source", "out", "timer", "trigger"),
            ("delay", "out", "delayed_count", "trigger"),
            ("timer", "out", "timer_count", "trigger"),
        ],
    );
    for node in &mut graph.nodes {
        if matches!(node.kind.as_str(), "delay" | "timer") {
            node.params
                .insert("duration_ms".into(), serde_json::json!(20));
        }
    }
    let mut runner = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    runner.apply("source", Signal::Trigger).unwrap();
    runner.advance_to(5).unwrap();
    runner.apply("source", Signal::Trigger).unwrap();
    runner.apply("source", Signal::Trigger).unwrap();
    assert_eq!(runner.next_deadline(), Some(20));
    let frames = runner.advance_to(30).unwrap();
    assert_eq!(
        frames.iter().map(|f| f.time_ms).collect::<Vec<_>>(),
        vec![20, 25, 25]
    );
    assert_eq!(
        runner.snapshot()["delayed_count"]["out"],
        Signal::Number(3.0)
    );
    assert_eq!(runner.snapshot()["timer_count"]["out"], Signal::Number(1.0));
    assert_eq!(runner.next_deadline(), None);
    assert_eq!(runner.advance_to(29).unwrap_err().code, "clock_reversed");
}

#[test]
fn schedules_are_bounded_and_reset_removes_pending_work() {
    let mut graph = document(
        &[
            ("source", "input_trigger"),
            ("delay", "delay"),
            ("count", "counter"),
            ("reset", "input_trigger"),
        ],
        &[
            ("source", "out", "delay", "trigger"),
            ("delay", "out", "count", "trigger"),
            ("reset", "out", "delay", "reset"),
        ],
    );
    graph.nodes[1]
        .params
        .insert("duration_ms".into(), serde_json::json!(5));
    let mut runner = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    for _ in 0..MAX_PENDING_PER_NODE {
        runner.apply("source", Signal::Trigger).unwrap();
    }
    let sequence = runner.sequence();
    assert_eq!(
        runner.apply("source", Signal::Trigger).unwrap_err().code,
        "evaluation"
    );
    assert_eq!(runner.sequence(), sequence);
    runner.apply("reset", Signal::Trigger).unwrap();
    assert!(runner.advance_to(100).unwrap().is_empty());
    assert_eq!(runner.snapshot()["count"]["out"], Signal::Number(0.0));
    runner.apply("source", Signal::Trigger).unwrap();
    assert_eq!(runner.next_deadline(), Some(105));
    runner.reset().unwrap();
    assert_eq!(runner.next_deadline(), None);
    assert!(runner.advance_to(110).unwrap().is_empty());
}

#[test]
fn excessive_catch_up_is_rejected_without_publishing_a_partial_advance() {
    let mut graph = document(&[("source", "input_trigger")], &[]);
    for delay in 1..=5 {
        let id = format!("delay-{delay}");
        graph.nodes.push(GraphNode {
            id: id.clone(),
            kind: "delay".into(),
            params: BTreeMap::from([("duration_ms".into(), serde_json::json!(delay))]),
        });
        graph.edges.push(GraphEdge {
            id: format!("edge-{delay}"),
            from: PortRef {
                node: "source".into(),
                socket: "out".into(),
            },
            to: PortRef {
                node: id,
                socket: "trigger".into(),
            },
        });
    }
    let mut runner = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    for _ in 0..MAX_PENDING_PER_NODE {
        runner.apply("source", Signal::Trigger).unwrap();
    }
    let sequence = runner.sequence();
    assert_eq!(runner.advance_to(100).unwrap_err().code, "deadline_budget");
    assert_eq!(runner.sequence(), sequence);
    assert_eq!(runner.next_deadline(), Some(1));
    assert_eq!(runner.advance_to(1).unwrap().len(), MAX_PENDING_PER_NODE);
    assert_eq!(runner.next_deadline(), Some(2));
}

#[test]
fn kernel_can_be_registered_without_modifying_builtin_compiler_or_runtime() {
    let mut registry = Registry::builtin();
    let node = NodeDescriptor {
        kind: "custom_constant",
        label: "Custom constant",
        inputs: &[],
        outputs: &[SocketDescriptor {
            id: "out",
            signal_type: SignalType::Number,
            required: true,
        }],
        parameters: &[],
        source: None,
    };
    let kernel: NodeKernel = |_, _, _| Ok(single("out", Signal::Number(42.0)));
    registry.register(node, Some(kernel)).unwrap();
    assert_eq!(
        registry.register(node, Some(kernel)).unwrap_err().code,
        "duplicate_kind"
    );
    let runner = GraphRuntime::new(
        registry
            .compile(&document(&[("n", "custom_constant")], &[]))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(runner.snapshot()["n"]["out"], Signal::Number(42.0));
}

#[test]
fn osc_levels_do_not_send_until_trigger_and_frame_captures_each_delayed_value() {
    let mut graph = document(
        &[
            ("pulse", "osc_in_trigger"),
            ("delay", "delay"),
            ("counter", "counter"),
            ("sender", "osc_out_number"),
        ],
        &[
            ("pulse", "out", "delay", "trigger"),
            ("delay", "out", "counter", "trigger"),
            ("delay", "out", "sender", "trigger"),
            ("counter", "out", "sender", "in"),
        ],
    );
    graph.nodes[0].params = BTreeMap::from([
        ("port".into(), serde_json::json!(9001)),
        ("path".into(), serde_json::json!("/event/start")),
    ]);
    graph.nodes[1]
        .params
        .insert("duration_ms".into(), serde_json::json!(10));
    graph.nodes[3].params = BTreeMap::from([
        ("port".into(), serde_json::json!(9002)),
        ("host".into(), serde_json::json!("127.0.0.1")),
        ("path".into(), serde_json::json!("/cue/value")),
    ]);
    let mut runner = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    assert_eq!(runner.snapshot()["sender"]["out"], Signal::Number(0.0));
    assert!(!runner.snapshot()["sender"].contains_key("send"));
    for _ in 0..2 {
        assert!(
            !runner
                .apply("pulse", Signal::Trigger)
                .unwrap()
                .pulsed
                .contains_key("sender")
        );
    }
    let frames = runner.advance_to(100).unwrap();
    assert_eq!(frames.len(), 2);
    for (idx, frame) in frames.iter().enumerate() {
        assert_eq!(frame.pulsed["sender"]["send"], Signal::Trigger);
        assert_eq!(
            frame.pulsed["sender"]["out"],
            Signal::Number((idx + 1) as f64)
        );
    }
    assert!(!runner.reset().unwrap().pulsed.contains_key("sender"));
}

#[test]
fn osc_binding_validation_rejects_feedback_duplicate_sinks_and_invalid_parameters() {
    let mut graph = document(
        &[
            ("pulse", "osc_in_trigger"),
            ("first", "osc_out_trigger"),
            ("second", "osc_out_trigger"),
        ],
        &[
            ("pulse", "out", "first", "in"),
            ("pulse", "out", "second", "in"),
        ],
    );
    graph.nodes[0].params = BTreeMap::from([
        ("port".into(), serde_json::json!(9000)),
        ("path".into(), serde_json::json!("/clip/start")),
    ]);
    let endpoint = |host: &str, port: u16, path: &str| {
        BTreeMap::from([
            ("host".into(), serde_json::json!(host)),
            ("port".into(), serde_json::json!(port)),
            ("path".into(), serde_json::json!(path)),
        ])
    };
    graph.nodes[1].params = endpoint("127.0.0.1", 9000, "/clip/start");
    graph.nodes[2].params = endpoint("192.0.2.1", 9000, "/clip/start");
    assert_eq!(error(graph.clone()).code, "osc_feedback");
    graph.nodes[1].params = graph.nodes[2].params.clone();
    let duplicate = error(graph.clone());
    assert_eq!(duplicate.code, "osc_duplicate_destination");
    assert_eq!(duplicate.node.as_deref(), Some("second"));
    for (host, port, path) in [
        ("0.0.0.0", 9000, "/clip/start"),
        ("239.0.0.1", 9000, "/clip/start"),
        ("192.0.2.255", 9000, "/clip/start"),
        ("localhost", 9000, "/clip/start"),
        ("192.0.2.1", 0, "/clip/start"),
        ("192.0.2.1", 9000, "/clip/*"),
        ("192.0.2.1", 9000, "/clip//start"),
        ("192.0.2.1", 9000, "clip/start"),
    ] {
        graph.nodes[1].params = endpoint(host, port, path);
        assert_eq!(error(graph.clone()).code, "parameter");
    }
    graph.nodes[1].params = endpoint("192.0.2.1", 9000, "/clip/second");
    assert!(Registry::builtin().compile(&graph).is_ok());
}

#[test]
fn text_is_typed_and_bounded_for_both_parameters_and_external_values() {
    let mut graph = document(&[("input", "input_text"), ("constant", "text")], &[]);
    graph.nodes[1]
        .params
        .insert("value".into(), serde_json::json!("cue"));
    let registry = Registry::builtin();
    let mut runner = GraphRuntime::new(registry.compile(&graph).unwrap()).unwrap();
    let signal: Signal =
        serde_json::from_value(serde_json::json!({"type":"text","value":"Intro"})).unwrap();
    runner.apply("input", signal.clone()).unwrap();
    assert_eq!(runner.snapshot()["input"]["out"], signal);
    assert_eq!(
        runner.snapshot()["constant"]["out"],
        Signal::Text("cue".into())
    );
    assert_eq!(
        runner
            .apply("input", Signal::Text("x".repeat(MAX_TEXT_BYTES + 1)))
            .unwrap_err()
            .code,
        "input_type"
    );
    assert_eq!(
        runner
            .apply("input", Signal::Text("a\0b".into()))
            .unwrap_err()
            .code,
        "input_type"
    );
    graph.nodes[1]
        .params
        .insert("value".into(), serde_json::json!("a\0b"));
    assert_eq!(error(graph).code, "parameter");
}

#[test]
fn midi_note_and_control_outputs_require_trigger_and_validate_values() {
    let mut graph = document(
        &[
            ("press", "midi_in_note_on"),
            ("cc", "midi_in_cc"),
            ("sender", "midi_out_cc"),
            ("note", "midi_out_note"),
        ],
        &[
            ("press", "out", "sender", "trigger"),
            ("cc", "out", "sender", "in"),
            ("press", "out", "note", "in"),
        ],
    );
    for node in &mut graph.nodes {
        let port = if node.kind.starts_with("midi_in") {
            "Controller input"
        } else {
            "Show output"
        };
        node.params.insert("port".into(), serde_json::json!(port));
        node.params.insert("channel".into(), serde_json::json!(16));
        if node.kind.ends_with("_cc") {
            node.params
                .insert("controller".into(), serde_json::json!(12));
        } else {
            node.params.insert("note".into(), serde_json::json!(72));
        }
    }
    graph.nodes[3]
        .params
        .insert("velocity".into(), serde_json::json!(127));
    assert_eq!(
        midi_binding(&graph.nodes[3]),
        Some(MidiBinding {
            port: "Show output",
            channel: 16,
            kind: MidiBindingKind::OutNote {
                note: 72,
                velocity: 127
            },
        })
    );
    let mut runner = GraphRuntime::new(Registry::builtin().compile(&graph).unwrap()).unwrap();
    let frame = runner.apply("cc", Signal::Number(127.0)).unwrap();
    assert!(frame.pulsed.is_empty());
    let frame = runner.apply("press", Signal::Trigger).unwrap();
    assert_eq!(frame.pulsed["sender"]["out"], Signal::Number(127.0));
    assert_eq!(frame.pulsed["sender"]["send"], Signal::Trigger);
    assert_eq!(frame.pulsed["note"]["out"], Signal::Trigger);
    runner.apply("cc", Signal::Number(4.5)).unwrap();
    assert_eq!(
        runner
            .apply("press", Signal::Trigger)
            .unwrap_err()
            .node
            .as_deref(),
        Some("sender")
    );
    assert_eq!(midi_cc_value(&Signal::Number(128.0)), None);
    assert_eq!(midi_cc_value(&Signal::Number(0.0)), Some(0));
}

#[test]
fn rejects_invalid_midi_channel_and_same_endpoint_feedback() {
    let mut graph = document(
        &[("press", "midi_in_note_off"), ("note", "midi_out_note")],
        &[("press", "out", "note", "in")],
    );
    for node in &mut graph.nodes {
        node.params = BTreeMap::from([
            ("port".into(), serde_json::json!("Loopback Controller")),
            ("channel".into(), serde_json::json!(1)),
            ("note".into(), serde_json::json!(1)),
        ]);
    }
    graph.nodes[1]
        .params
        .insert("velocity".into(), serde_json::json!(100));
    assert_eq!(error(graph.clone()).code, "midi_feedback");
    graph.nodes[1]
        .params
        .insert("channel".into(), serde_json::json!(17));
    assert_eq!(error(graph.clone()).code, "parameter");
    graph.nodes[1]
        .params
        .insert("channel".into(), serde_json::json!(16));
    assert!(Registry::builtin().compile(&graph).is_ok());
}

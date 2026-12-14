use super::*;
use crate::graph::{GraphRuntime, Parameters, Signal};
use serde_json::json;

fn node(id: &str, kind: &str) -> GraphNode {
    GraphNode {
        id: id.into(),
        kind: kind.into(),
        params: Parameters::new(),
    }
}

fn port(node: &str, socket: &str) -> PortRef {
    PortRef {
        node: node.into(),
        socket: socket.into(),
    }
}

fn edge(id: &str, from: PortRef, to: PortRef) -> GraphEdge {
    GraphEdge {
        id: id.into(),
        from,
        to,
    }
}

fn instance(id: &str, module: &str, revision: u32) -> GraphNode {
    GraphNode {
        params: BTreeMap::from([
            ("module".into(), json!(module)),
            ("revision".into(), json!(revision)),
        ]),
        ..node(id, "module")
    }
}

fn inverter(revision: u32) -> ModuleDefinition {
    ModuleDefinition {
        id: "invert".into(),
        revision,
        label: "Invert".into(),
        nodes: vec![node("not", "not")],
        edges: vec![],
        inputs: vec![ModuleInput {
            id: "boolean".into(),
            to: port("not", "in"),
        }],
        outputs: vec![ModuleOutput {
            id: "result".into(),
            from: port("not", "out"),
        }],
    }
}

fn wrap(working: ModuleDefinition) -> ModuleDefinition {
    ModuleDefinition {
        id: "nested".into(),
        revision: 1,
        label: "Nested".into(),
        nodes: vec![instance("inner", &working.id, working.revision)],
        edges: vec![],
        inputs: vec![ModuleInput {
            id: "value".into(),
            to: port("inner", "boolean"),
        }],
        outputs: vec![ModuleOutput {
            id: "result".into(),
            from: port("inner", "result"),
        }],
    }
}

#[test]
fn nested_module_pins_compile_and_flat_ids_stay_stable_and_unique() {
    let invert = inverter(1);
    let nested = wrap(invert.clone());
    let modules = [invert, nested];
    let root = GraphDocument {
        version: GRAPH_VERSION,
        id: "main".into(),
        nodes: vec![
            node("source", "input_bool"),
            instance("outer1", "nested", 1),
            instance("outer2", "nested", 1),
            node("end", "not"),
        ],
        edges: vec![
            edge("first", port("source", "out"), port("outer1", "value")),
            edge("second", port("outer1", "result"), port("outer2", "value")),
            edge("third", port("outer2", "result"), port("end", "in")),
        ],
    };
    let registry = Registry::builtin();
    let descriptors = module_descriptors(&registry, &modules).unwrap();
    assert_eq!(descriptors[1].inputs[0].signal_type, SignalType::Bool);
    let expanded = expand_modules_with_ports(&root, &modules).unwrap();
    let outer1 = expanded_id(&["outer1", "inner"], "not");
    let outer2 = expanded_id(&["outer2", "inner"], "not");
    assert_eq!(outer1.len(), 36);
    assert_ne!(outer1, outer2);
    assert_eq!(
        expanded.instance_inputs["outer1"]["value"],
        port(&outer1, "in")
    );
    assert_eq!(
        expanded.instance_outputs["outer1"]["result"],
        port(&outer1, "out")
    );
    let mut runtime = GraphRuntime::new(registry.compile(&expanded.document).unwrap()).unwrap();
    runtime.apply("source", Signal::Bool(true)).unwrap();
    assert_eq!(runtime.snapshot()[&outer1]["out"], Signal::Bool(false));
    assert_eq!(runtime.snapshot()[&outer2]["out"], Signal::Bool(true));
    assert_eq!(runtime.snapshot()["end"]["out"], Signal::Bool(false));
}

#[test]
fn pins_do_not_upgrade_and_missing_revision_is_rejected() {
    let mut v2 = inverter(2);
    v2.nodes[0].kind = "rising_edge".into();
    let v1 = inverter(1);
    let root = GraphDocument {
        version: GRAPH_VERSION,
        id: "main".into(),
        nodes: vec![node("source", "input_bool"), instance("box", "invert", 1)],
        edges: vec![edge("wire", port("source", "out"), port("box", "boolean"))],
    };
    assert_eq!(
        expand_modules(&root, &[v2.clone()]).unwrap_err().code,
        "module_missing"
    );
    let expanded = expand_modules(&root, &[v2, v1]).unwrap();
    assert_eq!(expanded.nodes[1].kind, "not");
}

#[test]
fn bad_aliases_duplicate_revisions_recursion_and_expansion_bomb_fail_closed() {
    let mut bad = inverter(1);
    bad.inputs.push(ModuleInput {
        id: "alias".into(),
        to: port("not", "in"),
    });
    let registry = Registry::builtin();
    assert_eq!(
        module_descriptors(&registry, &[bad]).unwrap_err().code,
        "module_input"
    );
    let copy = inverter(1);
    assert_eq!(
        module_descriptors(&registry, &[copy.clone(), copy])
            .unwrap_err()
            .code,
        "module_duplicate"
    );

    let mut looping = inverter(1);
    looping.nodes = vec![instance("self", "invert", 1)];
    assert_eq!(
        module_descriptors(&registry, &[looping]).unwrap_err().code,
        "module_recursion"
    );

    let mut six = inverter(1);
    six.inputs.clear();
    six.outputs.clear();
    six.nodes = (0..6)
        .map(|n| node(&format!("input-{n}"), "input_bool"))
        .collect();
    let root = GraphDocument {
        version: GRAPH_VERSION,
        id: "main".into(),
        nodes: (0..100)
            .map(|n| instance(&format!("use-{n}"), "invert", 1))
            .collect(),
        edges: vec![],
    };
    assert_eq!(
        expand_modules(&root, &[six]).unwrap_err().code,
        "module_limit"
    );
}

#[test]
fn descriptor_creation_validates_the_module_body_with_only_exported_inputs_exempted() {
    let registry = Registry::builtin();
    let mut module = inverter(1);
    module.nodes.push(node("hidden", "not"));
    assert_eq!(
        module_descriptors(&registry, &[module.clone()])
            .unwrap_err()
            .code,
        "required_input"
    );

    module.nodes.push(node("numeric", "input_number"));
    module.edges.push(edge(
        "invalid",
        port("numeric", "out"),
        port("hidden", "in"),
    ));
    let mismatch = module_descriptors(&registry, &[module.clone()]).unwrap_err();
    assert_eq!(mismatch.code, "socket_type");
    assert_eq!(mismatch.edge.as_deref(), Some("invalid"));

    module.edges[0].from = port("not", "out");
    assert_eq!(
        module_descriptors(&registry, &[module]).unwrap()[0].inputs[0].signal_type,
        SignalType::Bool
    );
}

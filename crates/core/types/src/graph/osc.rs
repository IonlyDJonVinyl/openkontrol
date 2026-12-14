use std::{
    collections::BTreeSet,
    net::{Ipv4Addr, SocketAddrV4},
};

use super::{
    builtins::socket, single, GraphDocument, GraphError, GraphNode, NodeDescriptor,
    ParameterDescriptor, Registry, Signal, SignalType, SocketDescriptor, TextFormat, Values,
};

use crate::routing::OscRoute;

const PORT: ParameterDescriptor = ParameterDescriptor {
    id: "port",
    signal_type: SignalType::Number,
    required: true,
    min: Some(1.0),
    max: Some(65535.0),
    integer: true,
    text_format: None,
};
const PATH: ParameterDescriptor = ParameterDescriptor {
    id: "path",
    signal_type: SignalType::Text,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: Some(TextFormat::OscPath),
};
const HOST: ParameterDescriptor = ParameterDescriptor {
    id: "host",
    text_format: Some(TextFormat::Ipv4Unicast),
    ..PATH
};

const DECK_ROUTE: &str = "osc_out_deck_link";
const DECK_ROUTE_PARAMS: &[ParameterDescriptor] = &[
    HOST,
    PORT,
    ParameterDescriptor {
        id: "deck",
        required: false,
        max: Some(6.0),
        ..PORT
    },
    ParameterDescriptor {
        id: "on_air",
        signal_type: SignalType::Bool,
        required: false,
        min: None,
        max: None,
        integer: false,
        text_format: None,
    },
    ParameterDescriptor {
        id: "reserve_host",
        required: false,
        ..HOST
    },
    ParameterDescriptor {
        id: "reserve_port",
        required: false,
        ..PORT
    },
];

/// The original show OSC protocol is dispatched by the existing safe transport adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckOscBinding {
    pub primary: SocketAddrV4,
    pub reserve: Option<SocketAddrV4>,
    pub route: OscRoute,
}

pub fn deck_osc_binding(node: &GraphNode) -> Option<DeckOscBinding> {
    if node.kind != DECK_ROUTE {
        return None;
    }
    let endpoint = |host, port| {
        let ip = unicast_ipv4(node.params.get(host)?.as_str()?)?;
        let port = node
            .params
            .get(port)?
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())?;
        (port > 0).then_some(SocketAddrV4::new(ip, port))
    };
    let primary = endpoint("host", "port")?;
    let reserve =
        if node.params.contains_key("reserve_host") || node.params.contains_key("reserve_port") {
            let address = endpoint("reserve_host", "reserve_port")?;
            if address == primary {
                return None;
            }
            Some(address)
        } else {
            None
        };
    let deck = node
        .params
        .get("deck")
        .and_then(|value| value.as_u64())
        .map(|value| value as u8);
    let on_air = node
        .params
        .get("on_air")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    Some(DeckOscBinding {
        primary,
        reserve,
        route: OscRoute::new(deck, on_air).ok()?,
    })
}

const INPUT_PARAMS: &[ParameterDescriptor] = &[
    PORT,
    PATH,
    ParameterDescriptor {
        id: "listen_host",
        required: false,
        ..HOST
    },
    ParameterDescriptor {
        id: "sender_host",
        required: false,
        ..HOST
    },
];

const OUT_NUMBER: &[SocketDescriptor] = &[socket("out", SignalType::Number)];
const OUT_BOOL: &[SocketDescriptor] = &[socket("out", SignalType::Bool)];
const OUT_TEXT: &[SocketDescriptor] = &[socket("out", SignalType::Text)];
const OUT_TRIGGER: &[SocketDescriptor] = &[socket("out", SignalType::Trigger)];
const IN_TRIGGER: &[SocketDescriptor] = &[socket("in", SignalType::Trigger)];
const IN_NUMBER: &[SocketDescriptor] = &[
    socket("in", SignalType::Number),
    socket("trigger", SignalType::Trigger),
];
const IN_BOOL: &[SocketDescriptor] = &[
    socket("in", SignalType::Bool),
    socket("trigger", SignalType::Trigger),
];
const IN_TEXT: &[SocketDescriptor] = &[
    socket("in", SignalType::Text),
    socket("trigger", SignalType::Trigger),
];
const SEND_TEXT: &[SocketDescriptor] = &[
    socket("out", SignalType::Text),
    socket("send", SignalType::Trigger),
];
const SEND_NUMBER: &[SocketDescriptor] = &[
    socket("out", SignalType::Number),
    socket("send", SignalType::Trigger),
];
const SEND_BOOL: &[SocketDescriptor] = &[
    socket("out", SignalType::Bool),
    socket("send", SignalType::Trigger),
];

#[derive(Debug, Clone, Copy)]
pub enum OscBinding<'a> {
    Input {
        listen_host: Ipv4Addr,
        sender_host: Option<Ipv4Addr>,
        port: u16,
        path: &'a str,
        signal_type: SignalType,
    },
    Output {
        host: Ipv4Addr,
        port: u16,
        path: &'a str,
        signal_type: SignalType,
    },
}

/// Reads the canonical endpoint of a recognized OSC node. Use after compilation.
pub fn osc_binding(node: &GraphNode) -> Option<OscBinding<'_>> {
    let (direction, signal_type) = match node.kind.as_str() {
        "osc_in_number" => (false, SignalType::Number),
        "osc_in_bool" => (false, SignalType::Bool),
        "osc_in_text" => (false, SignalType::Text),
        "osc_in_trigger" => (false, SignalType::Trigger),
        "osc_out_number" | "osc_out_int" => (true, SignalType::Number),
        "osc_out_bool" => (true, SignalType::Bool),
        "osc_out_text" => (true, SignalType::Text),
        "osc_out_trigger" => (true, SignalType::Trigger),
        _ => return None,
    };
    let port = node.params.get("port")?.as_f64()?;
    if !(1.0..=65535.0).contains(&port) || port.fract() != 0.0 {
        return None;
    }
    let port = port as u16;
    let path = node
        .params
        .get("path")?
        .as_str()
        .filter(|path| valid_path(path))?;
    if direction {
        let host = unicast_ipv4(node.params.get("host")?.as_str()?)?;
        Some(OscBinding::Output {
            host,
            port,
            path,
            signal_type,
        })
    } else {
        let listen = node
            .params
            .get("listen_host")
            .and_then(|value| value.as_str());
        let sender = node
            .params
            .get("sender_host")
            .and_then(|value| value.as_str());
        let (listen_host, sender_host) = match (listen, sender) {
            (None, None) => (Ipv4Addr::LOCALHOST, None),
            (Some(listen), Some(sender)) => {
                let local = unicast_ipv4(listen)?;
                let remote = unicast_ipv4(sender)?;
                if local.is_loopback() != remote.is_loopback() {
                    return None;
                }
                (local, Some(remote))
            }
            _ => return None,
        };
        Some(OscBinding::Input {
            listen_host,
            sender_host,
            port,
            path,
            signal_type,
        })
    }
}

/// OSC 1.0 integer arguments are signed, 32-bit, and never rounded.
pub fn osc_integer(signal: &Signal) -> Option<i32> {
    let Signal::Number(value) = signal else {
        return None;
    };
    (value.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(value))
        .then_some(*value as i32)
}

pub(super) fn valid_path(path: &str) -> bool {
    path.len() <= 256
        && path.strip_prefix('/').is_some_and(|rest| {
            rest.split('/').all(|part| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
            })
        })
}

pub(super) fn unicast_ipv4(text: &str) -> Option<Ipv4Addr> {
    let address: Ipv4Addr = text.parse().ok()?;
    let [first, _, _, last] = address.octets();
    ((1..224).contains(&first) && last != 255).then_some(address)
}

pub(super) fn register(registry: &mut Registry) {
    for (kind, label, outputs) in [
        ("osc_in_number", "OSC number input", OUT_NUMBER),
        ("osc_in_bool", "OSC boolean input", OUT_BOOL),
        ("osc_in_text", "OSC text input", OUT_TEXT),
        ("osc_in_trigger", "OSC trigger input", OUT_TRIGGER),
    ] {
        registry
            .register(
                NodeDescriptor {
                    kind,
                    label,
                    inputs: &[],
                    outputs,
                    parameters: INPUT_PARAMS,
                    source: Some(outputs[0].signal_type),
                },
                None,
            )
            .expect("built-in OSC source descriptor");
    }

    for (kind, label, inputs, outputs) in [
        (
            "osc_out_number",
            "OSC number output",
            IN_NUMBER,
            SEND_NUMBER,
        ),
        ("osc_out_int", "OSC integer output", IN_NUMBER, SEND_NUMBER),
        ("osc_out_bool", "OSC boolean output", IN_BOOL, SEND_BOOL),
        ("osc_out_text", "OSC text output", IN_TEXT, SEND_TEXT),
    ] {
        registry
            .register(
                NodeDescriptor {
                    kind,
                    label,
                    inputs,
                    outputs,
                    parameters: &[HOST, PORT, PATH],
                    source: None,
                },
                Some(|values, _, _| {
                    let Some(value) = values.get("in") else {
                        return Ok(Values::new());
                    };
                    let mut outputs = single("out", value.clone());
                    if values.contains_key("trigger") {
                        outputs.insert("send".into(), Signal::Trigger);
                    }
                    Ok(outputs)
                }),
            )
            .expect("built-in OSC signal output descriptor");
    }

    registry
        .register(
            NodeDescriptor {
                kind: "osc_out_trigger",
                label: "OSC trigger output",
                inputs: IN_TRIGGER,
                outputs: OUT_TRIGGER,
                parameters: &[HOST, PORT, PATH],
                source: None,
            },
            Some(|values, _, _| {
                Ok(values
                    .get("in")
                    .cloned()
                    .map_or_else(Values::new, |value| single("out", value)))
            }),
        )
        .expect("built-in OSC trigger output descriptor");
    registry
        .register(
            NodeDescriptor {
                kind: DECK_ROUTE,
                label: "OpenKontrol deck OSC",
                inputs: &[],
                outputs: &[],
                parameters: DECK_ROUTE_PARAMS,
                source: None,
            },
            Some(|_, _, _| Ok(Values::new())),
        )
        .expect("built-in OpenKontrol deck OSC descriptor");
    registry.register_validator(validate_bindings);
}

fn validate_bindings(document: &GraphDocument) -> Result<(), GraphError> {
    let mut inputs = BTreeSet::new();
    for node in &document.nodes {
        if node.kind.starts_with("osc_in_") {
            let Some(OscBinding::Input {
                port,
                path,
                listen_host,
                ..
            }) = osc_binding(node)
            else {
                return Err(GraphError::new("osc_input_scope",
                    "Set both the local listen address and allowed sender, or leave both empty for loopback.")
                    .at_node(&node.id));
            };
            inputs.insert((listen_host, port, path));
        }
    }
    let mut outputs = BTreeSet::new();
    for node in &document.nodes {
        let Some(OscBinding::Output {
            host, port, path, ..
        }) = osc_binding(node)
        else {
            continue;
        };
        if !outputs.insert((host, port, path)) {
            return Err(GraphError::new(
                "osc_duplicate_destination",
                format!("OSC destination {host}:{port}{path} already has an output node"),
            )
            .at_node(&node.id));
        }
        if inputs.iter().any(|(listen, bound_port, bound_path)| {
            (*listen == host || (listen.is_loopback() && host.is_loopback()))
                && *bound_port == port
                && *bound_path == path
        }) {
            return Err(GraphError::new(
                "osc_feedback",
                format!(
                    "OSC destination {host}:{port}{path} would feed a local source in this graph"
                ),
            )
            .at_node(&node.id));
        }
    }
    let mut deck_endpoints = BTreeSet::new();
    for node in document.nodes.iter().filter(|node| node.kind == DECK_ROUTE) {
        let binding = deck_osc_binding(node).ok_or_else(|| {
            GraphError::new(
                "deck_osc_route",
                "Set a valid OSC destination and supply both fields for an approved reserve.",
            )
            .at_node(&node.id)
        })?;
        for endpoint in [Some(binding.primary), binding.reserve]
            .into_iter()
            .flatten()
        {
            if !deck_endpoints.insert(endpoint)
                || outputs
                    .iter()
                    .any(|(host, port, _)| host == endpoint.ip() && *port == endpoint.port())
            {
                return Err(GraphError::new(
                    "osc_duplicate_destination",
                    format!("OpenKontrol deck OSC already owns {endpoint}"),
                )
                .at_node(&node.id));
            }
            if inputs.iter().any(|(host, port, _)| {
                *port == endpoint.port()
                    && (host == endpoint.ip()
                        || (host.is_loopback() && endpoint.ip().is_loopback()))
            }) {
                return Err(GraphError::new(
                    "osc_feedback",
                    format!("OpenKontrol deck OSC would feed a local listener at {endpoint}"),
                )
                .at_node(&node.id));
            }
        }
    }
    Ok(())
}

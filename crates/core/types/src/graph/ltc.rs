use super::{
    builtins::socket, single, GraphDocument, GraphError, GraphNode, NodeDescriptor,
    ParameterDescriptor, Registry, Signal, SignalType, Values,
};

const KIND: &str = "ltc_out";
const DECK_KIND: &str = "ltc_out_deck_chase";
const TEXT: ParameterDescriptor = ParameterDescriptor {
    id: "",
    signal_type: SignalType::Text,
    required: true,
    min: None,
    max: None,
    integer: false,
    text_format: None,
};
const PARAMS: &[ParameterDescriptor] = &[
    ParameterDescriptor {
        id: "device",
        ..TEXT
    },
    ParameterDescriptor {
        id: "frame_rate",
        ..TEXT
    },
];

const DECK_PARAMS: &[ParameterDescriptor] = &[
    PARAMS[0],
    PARAMS[1],
    ParameterDescriptor {
        id: "deck",
        signal_type: SignalType::Number,
        required: true,
        min: Some(1.0),
        max: Some(6.0),
        integer: true,
        text_format: None,
    },
    ParameterDescriptor {
        id: "native",
        signal_type: SignalType::Bool,
        ..TEXT
    },
];

#[derive(Debug, PartialEq, Eq)]
pub struct LtcBinding<'a> {
    pub device: &'a str,
    pub frame_rate: &'a str,
    pub deck: Option<(u8, bool)>,
}

pub fn ltc_binding(node: &GraphNode) -> Option<LtcBinding<'_>> {
    if node.kind != KIND && node.kind != DECK_KIND {
        return None;
    }
    let device = node.params.get("device")?.as_str()?;
    let frame_rate = node.params.get("frame_rate")?.as_str()?;
    let deck = if node.kind == DECK_KIND {
        Some((
            u8::try_from(node.params.get("deck")?.as_u64()?)
                .ok()
                .filter(|deck| (1..=6).contains(deck))?,
            node.params.get("native")?.as_bool()?,
        ))
    } else {
        None
    };
    (!device.trim().is_empty() && matches!(frame_rate, "24" | "25" | "29.97" | "29.97 DF" | "30"))
        .then_some(LtcBinding {
            device,
            frame_rate,
            deck,
        })
}

fn validate(document: &GraphDocument) -> Result<(), GraphError> {
    let mut seen = false;
    for node in document
        .nodes
        .iter()
        .filter(|node| node.kind == KIND || node.kind == DECK_KIND)
    {
        if ltc_binding(node).is_none() {
            return Err(GraphError::new(
                "ltc_config",
                "Select an exact LTC audio device and supported frame rate",
            )
            .at_node(&node.id));
        }
        if seen {
            return Err(GraphError::new(
                "ltc_output",
                "Only one LTC output is supported by the audio engine",
            )
            .at_node(&node.id));
        }
        seen = true;
    }
    Ok(())
}

const INPUTS: &[super::SocketDescriptor] = &[
    socket("seconds", SignalType::Number),
    socket("playing", SignalType::Bool),
];
const OUTPUTS: &[super::SocketDescriptor] = &[socket("out", SignalType::Number)];

pub(super) fn register(registry: &mut Registry) {
    registry
        .register(
            NodeDescriptor {
                kind: KIND,
                label: "LTC output",
                inputs: INPUTS,
                outputs: OUTPUTS,
                parameters: PARAMS,
                source: None,
            },
            Some(
                |values, _, _| match (values.get("seconds"), values.get("playing")) {
                    (Some(Signal::Number(seconds)), Some(Signal::Bool(true)))
                        if (0.0..86_400.0).contains(seconds) =>
                    {
                        Ok(single("out", Signal::Number(*seconds)))
                    }
                    _ => Ok(Values::new()),
                },
            ),
        )
        .expect("built-in LTC descriptor");
    registry
        .register(
            NodeDescriptor {
                kind: DECK_KIND,
                label: "LTC deck chase",
                inputs: &[],
                outputs: &[],
                parameters: DECK_PARAMS,
                source: None,
            },
            Some(|_, _, _| Ok(Values::new())),
        )
        .expect("built-in LTC deck chase descriptor");
    registry.register_validator(validate);
}

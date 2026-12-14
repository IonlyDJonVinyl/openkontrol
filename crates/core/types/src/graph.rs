use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub const GRAPH_VERSION: u8 = 2;
const MAX_NODES: usize = 512;
const MAX_EDGES: usize = 2048;
const MAX_ID_BYTES: usize = 128;
const MAX_TEXT_BYTES: usize = 1024;

pub type Parameters = BTreeMap<String, Json>;
pub type Values = BTreeMap<String, Signal>;
pub type Snapshot = BTreeMap<String, Values>;
pub type NodeState = Values;
pub type NodeKernel = fn(&Values, &Parameters, &mut NodeState) -> Result<Values, &'static str>;
pub type TimedNodeKernel =
    fn(&Values, &Parameters, &mut NodeState, &mut TimerContext<'_>) -> Result<Values, &'static str>;

const MAX_DEADLINE_STEPS: usize = 256;
const MAX_PENDING_PER_NODE: usize = 64;
const MAX_DELAY_MS: u64 = 86_400_000;
type Deadlines = BTreeMap<u64, usize>;

pub struct TimerContext<'a> {
    time_ms: u64,
    due: bool,
    horizon_ms: u64,
    deadlines: &'a mut Deadlines,
}

impl TimerContext<'_> {
    pub fn time_ms(&self) -> u64 {
        self.time_ms
    }
    pub fn due(&self) -> bool {
        self.due
    }

    pub fn horizon_ms(&self) -> u64 {
        self.horizon_ms
    }

    pub fn cancel(&mut self) {
        self.deadlines.clear();
    }

    pub fn schedule_after(&mut self, delay_ms: u64) -> Result<(), &'static str> {
        if !(1..=MAX_DELAY_MS).contains(&delay_ms) {
            return Err("Delay outside supported range");
        }
        if self.deadlines.values().sum::<usize>() >= MAX_PENDING_PER_NODE {
            return Err("Node has too many pending deadlines");
        }
        let deadline = self
            .time_ms
            .checked_add(delay_ms)
            .ok_or("Deadline overflow")?;
        *self.deadlines.entry(deadline).or_insert(0) += 1;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphDocument {
    pub version: u8,
    pub id: String,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub params: Parameters,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub id: String,
    pub from: PortRef,
    pub to: PortRef,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PortRef {
    pub node: String,
    pub socket: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalType {
    Number,
    Bool,
    Text,
    Trigger,
}

/// A trigger is a pulse valid during one evaluation. Other signals are held by inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Signal {
    Number(f64),
    Bool(bool),
    Text(String),
    Trigger,
}

impl Signal {
    pub fn signal_type(&self) -> SignalType {
        match self {
            Self::Number(_) => SignalType::Number,
            Self::Bool(_) => SignalType::Bool,
            Self::Text(_) => SignalType::Text,
            Self::Trigger => SignalType::Trigger,
        }
    }

    fn valid(&self) -> bool {
        match self {
            Self::Number(value) => value.is_finite(),
            Self::Text(text) => valid_text(text),
            _ => true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct SocketDescriptor {
    pub id: &'static str,
    pub signal_type: SignalType,
    pub required: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFormat {
    DeviceName,
    Ipv4Unicast,
    OscPath,
}

fn valid_device_name(text: &str) -> bool {
    valid_text(text) && !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn valid_text(text: &str) -> bool {
    text.len() <= MAX_TEXT_BYTES && !text.contains('\0')
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ParameterDescriptor {
    pub id: &'static str,
    pub signal_type: SignalType,
    pub required: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub integer: bool,
    pub text_format: Option<TextFormat>,
}

impl ParameterDescriptor {
    fn accepts(self, value: &Json) -> bool {
        match self.signal_type {
            SignalType::Number => value.as_f64().is_some_and(|number| {
                number.is_finite()
                    && self.min.is_none_or(|min| number >= min)
                    && self.max.is_none_or(|max| number <= max)
                    && (!self.integer || number.fract() == 0.0)
            }),
            SignalType::Bool => value.is_boolean(),
            SignalType::Text => value.as_str().is_some_and(|text| {
                valid_text(text)
                    && match self.text_format {
                        Some(TextFormat::DeviceName) => valid_device_name(text),
                        Some(TextFormat::Ipv4Unicast) => osc::unicast_ipv4(text).is_some(),
                        Some(TextFormat::OscPath) => osc::valid_path(text),
                        None => true,
                    }
            }),
            SignalType::Trigger => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct NodeDescriptor {
    pub kind: &'static str,
    pub label: &'static str,
    pub inputs: &'static [SocketDescriptor],
    pub outputs: &'static [SocketDescriptor],
    pub parameters: &'static [ParameterDescriptor],
    /// The type accepted by the runtime host for a source node.
    pub source: Option<SignalType>,
}

impl NodeDescriptor {
    pub fn category(&self) -> &'static str {
        let kind = self.kind;
        if self.source.is_some() {
            "Sources"
        } else if kind.starts_with("osc_out_")
            || kind.starts_with("midi_out_")
            || kind.starts_with("ltc_out")
        {
            "Outputs"
        } else if matches!(
            kind,
            "delay" | "timer" | "cooldown" | "every_n" | "sequence" | "midi_clock"
        ) {
            "Timing"
        } else if kind.starts_with("monitor_")
            || kind.starts_with("reroute_")
            || matches!(kind, "number" | "boolean" | "text")
        {
            "Utility"
        } else {
            "Logic & math"
        }
    }

    pub fn description(&self) -> &'static str {
        match self.kind {
            "input_number" | "input_bool" | "input_text" => {
                "Set a test value manually while the show is disarmed."
            }
            "input_trigger" => "Send one manual pulse while the show is disarmed.",
            "track_cue" => "Pulse when the armed show reaches the matching cue ID.",
            "deck_bpm" => "Read the tempo of a confirmed deck in beats per minute.",
            "deck_beat" => "Pulse on each observed beat transition from the selected playing deck.",
            "deck_downbeat" => "Pulse on the first beat of a confirmed new bar.",
            "track_change" => "Pulse when verified track metadata identifies a different track.",
            "deck_position" | "teensy_position" => {
                "Read fresh playhead position in seconds from the named source."
            }
            "master_deck_number" => "Read the deck selected by the show master policy.",
            "master_bpm" => "Read tempo from the deck selected by the show master policy.",
            "master_playing" => "Read playback state from the deck selected by the show master policy.",
            "master_position" | "master_teensy_position" => {
                "Read fresh playhead seconds from the single confirmed master on this position feed."
            }
            "midi_clock" => {
                "Generate 24 clock pulses per quarter note while playback is true (20 to 300 BPM)."
            }
            "midi_out_deck_notes" => {
                "Forward beats as the original channel-one notes 48, 50, 52 and 53."
            }
            "midi_out_clock" => "Send MIDI Timing Clock bytes to the selected output port.",
            "osc_out_deck_link" => {
                "Forward OpenKontrol deck OSC using the original transport, on-air conditions and approved reserve."
            }
            "osc_out_int" => "Send a signed 32-bit OSC integer on a trigger.",
            "deck_playing" => "Report whether the selected deck is playing.",
            "deck_on_air" => "Report the selected deck’s mixer on-air flag.",
            "deck_master" => "Report the selected deck’s tempo master flag.",
            "deck_track_loaded" => "Report whether a track is loaded on the deck.",
            "teensy_title" | "teensy_artist" | "teensy_duration" => {
                "Read the named field from verified Teensy track metadata."
            }
            "number" | "boolean" | "text" => "Supply a constant value to downstream nodes.",
            "add" => "Sum two numbers.",
            "subtract" => "Subtract the second number from the first.",
            "multiply" => "Multiply two numbers.",
            "divide" => "Divide the first number by the second.",
            "greater" | "less" | "equal" => {
                "Compare two numbers and output the result as a boolean."
            }
            "and" => "Output true when both inputs are true.",
            "or" => "Output true when either input is true.",
            "not" => "Invert a boolean signal.",
            "switch_number" | "switch_bool" => {
                "Select one of two values using the condition input."
            }
            "rising_edge" => "Pulse when a known false signal changes to true.",
            "gate" => "Pass a pulse only while the condition is true.",
            "counter" => "Count incoming pulses and optionally reset the count.",
            "modulate" => {
                "Add a modulator to a base value. Connect another numeric signal to depth to control its strength."
            }
            "threshold" => "Output true at or above the configured threshold.",
            "clamp" => "Limit a number to the configured bounds.",
            "range_map" => "Scale a number from the input range to the output range.",
            "absolute" => "Remove the sign from a number.",
            "toggle" => "Flip a boolean on each pulse and clear it on reset.",
            "every_n" => "Emit one pulse for each group of N input pulses.",
            "sequence" => "Step through numbered positions and pulse when the sequence wraps.",
            "delay" => "Deliver each pulse after the configured delay.",
            "timer" => "Restart a countdown on each pulse and emit when it expires.",
            "cooldown" => "Pass the first pulse and suppress subsequent pulses during the holdoff.",
            "smooth" => "Ease a numeric signal towards its new value over time.",
            "ltc_out_deck_chase" => {
                "Chase a selected deck using its verified position and playback pitch."
            }
            "ltc_out" => "Send armed LTC from fresh playhead seconds to the selected audio device.",
            kind if kind.starts_with("monitor_") => {
                "Display a live signal and pass it through unchanged."
            }
            kind if kind.starts_with("reroute_") => "Pass the signal unchanged to organise wiring.",
            kind if kind.starts_with("osc_in_") => {
                "Receive an OSC message matching the configured address and signal type."
            }
            kind if kind.starts_with("osc_out_") => {
                "Send an OSC message to the configured destination on an armed trigger."
            }
            kind if kind.starts_with("midi_in_") => {
                "Receive matching MIDI events from the selected input device."
            }
            kind if kind.starts_with("midi_out_") => {
                "Send a MIDI message to the selected output device on an armed trigger."
            }
            _ => "Process the connected signals and expose the result on the output sockets.",
        }
    }

    pub fn bypass_ports(&self) -> Option<(&'static str, &'static str)> {
        // Bypass is opt-in for pure processing. Sources and I/O adapters
        // must never be converted to implicit pass-through effects.
        if !matches!(
            self.kind,
            "not"
                | "absolute"
                | "clamp"
                | "range_map"
                | "smooth"
                | "delay"
                | "timer"
                | "every_n"
                | "cooldown"
        ) {
            return None;
        }
        let mut required = self.inputs.iter().filter(|port| port.required);
        let input = required.next()?;
        let [output] = self.outputs else {
            return None;
        };
        (required.next().is_none() && input.signal_type == output.signal_type)
            .then_some((input.id, output.id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GraphError {
    pub code: &'static str,
    pub message: String,
    pub node: Option<String>,
    pub edge: Option<String>,
    pub socket: Option<String>,
}

impl GraphError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            node: None,
            edge: None,
            socket: None,
        }
    }

    fn at_node(mut self, node: &str) -> Self {
        self.node = Some(node.to_owned());
        self
    }

    fn at_socket(mut self, socket: &str) -> Self {
        self.socket = Some(socket.to_owned());
        self
    }

    fn at_edge(mut self, edge: &str) -> Self {
        self.edge = Some(edge.to_owned());
        self
    }
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for GraphError {}

#[derive(Clone, Copy)]
struct Definition {
    descriptor: NodeDescriptor,
    evaluator: Evaluator,
}

#[derive(Clone, Copy)]
enum Evaluator {
    External,
    Immediate(NodeKernel),
    Timed(TimedNodeKernel),
}

#[derive(Default)]
pub struct Registry {
    kinds: BTreeMap<&'static str, Definition>,
    validators: Vec<fn(&GraphDocument) -> Result<(), GraphError>>,
}

impl Registry {
    pub fn builtin() -> Self {
        let mut registry = Self::default();
        builtins::register(&mut registry);
        processing::register(&mut registry);
        osc::register(&mut registry);
        midi::register(&mut registry);
        ltc::register(&mut registry);
        registry
    }

    pub fn register(
        &mut self,
        descriptor: NodeDescriptor,
        kernel: Option<NodeKernel>,
    ) -> Result<(), GraphError> {
        self.register_evaluator(
            descriptor,
            kernel.map_or(Evaluator::External, Evaluator::Immediate),
        )
    }

    pub fn register_timed(
        &mut self,
        descriptor: NodeDescriptor,
        kernel: TimedNodeKernel,
    ) -> Result<(), GraphError> {
        self.register_evaluator(descriptor, Evaluator::Timed(kernel))
    }

    fn register_evaluator(
        &mut self,
        descriptor: NodeDescriptor,
        evaluator: Evaluator,
    ) -> Result<(), GraphError> {
        let valid_ids = |ids: &[&str]| {
            ids.iter().all(|id| valid_id(id))
                && ids.iter().copied().collect::<BTreeSet<_>>().len() == ids.len()
        };
        if !valid_id(descriptor.kind)
            || !valid_ids(
                &descriptor
                    .inputs
                    .iter()
                    .map(|port| port.id)
                    .collect::<Vec<_>>(),
            )
            || !valid_ids(
                &descriptor
                    .outputs
                    .iter()
                    .map(|port| port.id)
                    .collect::<Vec<_>>(),
            )
            || !valid_ids(
                &descriptor
                    .parameters
                    .iter()
                    .map(|param| param.id)
                    .collect::<Vec<_>>(),
            )
            || descriptor.source.is_some() != matches!(evaluator, Evaluator::External)
            || descriptor.source.is_some_and(|signal_type| {
                !descriptor.inputs.is_empty()
                    || descriptor.outputs.len() != 1
                    || descriptor.outputs[0].id != "out"
                    || descriptor.outputs[0].signal_type != signal_type
            })
        {
            return Err(GraphError::new(
                "invalid_definition",
                "Invalid node definition",
            ));
        }
        match self.kinds.entry(descriptor.kind) {
            std::collections::btree_map::Entry::Occupied(_) => Err(GraphError::new(
                "duplicate_kind",
                format!("Node kind already registered: {}", descriptor.kind),
            )),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Definition {
                    descriptor,
                    evaluator,
                });
                Ok(())
            }
        }
    }

    pub fn register_validator(&mut self, validator: fn(&GraphDocument) -> Result<(), GraphError>) {
        self.validators.push(validator);
    }

    pub fn descriptors(&self) -> Vec<NodeDescriptor> {
        self.kinds.values().map(|entry| entry.descriptor).collect()
    }

    pub fn compile(&self, document: &GraphDocument) -> Result<GraphPlan, GraphError> {
        self.compile_with_exposed_inputs(document, &BTreeSet::new())
    }

    fn compile_with_exposed_inputs(
        &self,
        document: &GraphDocument,
        exposed_inputs: &BTreeSet<PortRef>,
    ) -> Result<GraphPlan, GraphError> {
        if document.version != GRAPH_VERSION {
            return Err(GraphError::new(
                "version",
                "Unsupported graph document version",
            ));
        }
        if !valid_id(&document.id) {
            return Err(GraphError::new("graph_id", "Invalid graph ID"));
        }
        if document.nodes.len() > MAX_NODES || document.edges.len() > MAX_EDGES {
            return Err(GraphError::new("size", "Graph exceeds runtime size limits"));
        }

        let mut nodes = BTreeMap::new();
        for node in &document.nodes {
            if !valid_id(&node.id) || nodes.contains_key(&node.id) {
                return Err(
                    GraphError::new("node_id", "Invalid or duplicate node ID").at_node(&node.id)
                );
            }
            let definition = *self.kinds.get(node.kind.as_str()).ok_or_else(|| {
                GraphError::new("node_kind", format!("Unknown node kind: {}", node.kind))
                    .at_node(&node.id)
            })?;
            validate_parameters(node, definition.descriptor.parameters)?;
            let bypass = match node.params.get("_bypass") {
                None => None,
                Some(value) if value == &Json::Bool(true) => {
                    Some(definition.descriptor.bypass_ports().ok_or_else(|| {
                        GraphError::new("bypass", "This node cannot be bypassed").at_node(&node.id)
                    })?)
                }
                Some(_) => {
                    return Err(
                        GraphError::new("bypass", "Invalid bypass setting").at_node(&node.id)
                    );
                }
            };
            nodes.insert(
                node.id.clone(),
                PlanNode {
                    definition,
                    bypass,
                    params: node.params.clone(),
                    incoming: BTreeMap::new(),
                },
            );
        }

        for validate in &self.validators {
            validate(document)?;
        }

        let mut edge_ids = BTreeSet::new();
        let mut outgoing: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for edge in &document.edges {
            if !valid_id(&edge.id) || !edge_ids.insert(&edge.id) {
                return Err(
                    GraphError::new("edge_id", "Invalid or duplicate edge ID").at_edge(&edge.id)
                );
            }
            let from = port(&nodes, &edge.from, true).map_err(|error| error.at_edge(&edge.id))?;
            let to = port(&nodes, &edge.to, false).map_err(|error| error.at_edge(&edge.id))?;
            if to.signal_type != from.signal_type {
                return Err(GraphError::new(
                    "socket_type",
                    "Connected sockets have incompatible types",
                )
                .at_node(&edge.to.node)
                .at_socket(&edge.to.socket)
                .at_edge(&edge.id));
            }
            let target = nodes.get_mut(&edge.to.node).expect("destination checked");
            if target.incoming.insert(to.id, edge.from.clone()).is_some() {
                return Err(GraphError::new(
                    "multiple_inputs",
                    "Input socket already has a connection",
                )
                .at_node(&edge.to.node)
                .at_socket(&edge.to.socket)
                .at_edge(&edge.id));
            }
            outgoing
                .entry(edge.from.node.clone())
                .or_default()
                .push(edge.to.node.clone());
        }

        let mut degrees = BTreeMap::new();
        for (id, node) in &nodes {
            for socket in node.definition.descriptor.inputs {
                if socket.required
                    && !node.incoming.contains_key(socket.id)
                    && !exposed_inputs.contains(&PortRef {
                        node: id.clone(),
                        socket: socket.id.into(),
                    })
                {
                    return Err(GraphError::new(
                        "required_input",
                        "Required input socket is disconnected",
                    )
                    .at_node(id)
                    .at_socket(socket.id));
                }
            }
            degrees.insert(id.clone(), node.incoming.len());
        }

        let mut ready: BTreeSet<_> = degrees
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(id, _)| id.clone())
            .collect();
        let mut order = Vec::with_capacity(nodes.len());
        while let Some(id) = ready.pop_first() {
            for target in outgoing.get(&id).into_iter().flatten() {
                let degree = degrees.get_mut(target).expect("destination checked");
                *degree -= 1;
                if *degree == 0 {
                    ready.insert(target.clone());
                }
            }
            order.push(id);
        }
        if order.len() != nodes.len() {
            let id = degrees
                .iter()
                .find(|(_, degree)| **degree > 0)
                .expect("cyclic remainder")
                .0;
            return Err(
                GraphError::new("cycle", "Graph contains a cycle or depends on a cycle")
                    .at_node(id),
            );
        }

        Ok(GraphPlan { nodes, order })
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || [b'-', b'_', b'.', b':'].contains(&byte))
}

fn validate_parameters(
    node: &GraphNode,
    parameters: &[ParameterDescriptor],
) -> Result<(), GraphError> {
    for id in node.params.keys() {
        if id != "_bypass" && !parameters.iter().any(|parameter| parameter.id == id) {
            return Err(
                GraphError::new("parameter", format!("Unknown parameter: {id}")).at_node(&node.id),
            );
        }
    }
    for parameter in parameters {
        let valid = node
            .params
            .get(parameter.id)
            .map_or(!parameter.required, |value| parameter.accepts(value));
        if !valid {
            return Err(GraphError::new(
                "parameter",
                format!("Invalid or missing parameter: {}", parameter.id),
            )
            .at_node(&node.id));
        }
    }
    Ok(())
}

fn port(
    nodes: &BTreeMap<String, PlanNode>,
    reference: &PortRef,
    output: bool,
) -> Result<SocketDescriptor, GraphError> {
    let descriptor = nodes
        .get(&reference.node)
        .map(|node| node.definition.descriptor)
        .ok_or_else(|| {
            GraphError::new("edge_node", "Connection references a missing node")
                .at_node(&reference.node)
        })?;
    let sockets = if output {
        descriptor.outputs
    } else {
        descriptor.inputs
    };
    sockets
        .iter()
        .copied()
        .find(|socket| socket.id == reference.socket)
        .ok_or_else(|| {
            GraphError::new("edge_socket", "Connection references a missing socket")
                .at_node(&reference.node)
                .at_socket(&reference.socket)
        })
}

struct PlanNode {
    definition: Definition,
    bypass: Option<(&'static str, &'static str)>,
    params: Parameters,
    incoming: BTreeMap<&'static str, PortRef>,
}

pub struct GraphPlan {
    nodes: BTreeMap<String, PlanNode>,
    order: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputUpdate {
    pub node: String,
    pub signal: Option<Signal>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TraceEntry {
    pub port: PortRef,
    pub before: Option<Signal>,
    pub after: Option<Signal>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuntimeFrame {
    pub sequence: u64,
    pub time_ms: u64,
    pub changes: Vec<TraceEntry>,
    /// Values sampled in this evaluation at nodes producing a trigger.
    pub pulsed: Snapshot,
}

/// Runs the compiled graph on a serialized stream of atomic input batches.
/// Evaluators cannot access I/O, the wall clock, or a random source through this API.
pub struct GraphRuntime {
    plan: GraphPlan,
    state: Execution,
}

#[derive(Default, Clone)]
struct Execution {
    sequence: u64,
    time_ms: u64,
    levels: BTreeMap<String, Signal>,
    states: Snapshot,
    deadlines: BTreeMap<String, Deadlines>,
    snapshot: Snapshot,
}

impl Execution {
    fn next_deadline(&self) -> Option<u64> {
        self.deadlines
            .values()
            .filter_map(|deadlines| deadlines.keys().next().copied())
            .min()
    }

    fn step(
        &mut self,
        plan: &GraphPlan,
        pulses: &BTreeSet<&str>,
        horizon: Option<u64>,
    ) -> Result<RuntimeFrame, GraphError> {
        let next = evaluate(plan, self, pulses, horizon)?;
        let changes = trace(&self.snapshot, &next);
        let pulsed = next
            .iter()
            .filter(|(_, values)| values.values().any(|value| *value == Signal::Trigger))
            .map(|(node, values)| (node.clone(), values.clone()))
            .collect();
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| GraphError::new("sequence", "Graph sequence exhausted"))?;
        self.snapshot = next;
        Ok(RuntimeFrame {
            sequence: self.sequence,
            time_ms: self.time_ms,
            changes,
            pulsed,
        })
    }
}

impl GraphRuntime {
    pub fn new(plan: GraphPlan) -> Result<Self, GraphError> {
        let mut state = Execution::default();
        state.snapshot = evaluate(&plan, &mut state, &BTreeSet::new(), None)?;
        Ok(Self { plan, state })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.state.snapshot
    }

    pub fn sequence(&self) -> u64 {
        self.state.sequence
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.state.next_deadline()
    }

    /// Use a monotonically increasing elapsed time agreed on by the host.
    /// Every due pulse gets its own evaluation, even for repeated deadlines at one timestamp.
    /// The entire advance is rolled back if evaluation fails or catch-up would exceed its budget.
    pub fn advance_to(&mut self, target_ms: u64) -> Result<Vec<RuntimeFrame>, GraphError> {
        if target_ms < self.state.time_ms {
            return Err(GraphError::new(
                "clock_reversed",
                "Graph clock cannot go backwards",
            ));
        }
        if self
            .next_deadline()
            .is_none_or(|deadline| deadline > target_ms)
        {
            self.state.time_ms = target_ms;
            return Ok(Vec::new());
        }
        let mut next = self.state.clone();
        let mut frames = Vec::new();
        while let Some(deadline) = next
            .next_deadline()
            .filter(|&deadline| deadline <= target_ms)
        {
            if frames.len() == MAX_DEADLINE_STEPS {
                return Err(GraphError::new(
                    "deadline_budget",
                    "Too many pending graph evaluations",
                ));
            }
            next.time_ms = deadline;
            frames.push(next.step(&self.plan, &BTreeSet::new(), Some(target_ms))?);
        }
        next.time_ms = target_ms;
        self.state = next;
        Ok(frames)
    }

    /// Invalidate all sources and clear node state and deadlines after a stream loss.
    pub fn reset(&mut self) -> Result<RuntimeFrame, GraphError> {
        let mut next = Execution {
            sequence: self.state.sequence,
            time_ms: self.state.time_ms,
            snapshot: self.state.snapshot.clone(),
            ..Execution::default()
        };
        let frame = next.step(&self.plan, &BTreeSet::new(), None)?;
        self.state = next;
        Ok(frame)
    }

    pub fn apply(&mut self, node: &str, signal: Signal) -> Result<RuntimeFrame, GraphError> {
        self.apply_batch(&[InputUpdate {
            node: node.to_owned(),
            signal: Some(signal),
        }])
    }

    pub fn apply_batch(&mut self, updates: &[InputUpdate]) -> Result<RuntimeFrame, GraphError> {
        let mut next = self.state.clone();
        let mut seen = BTreeSet::new();
        let mut pulses = BTreeSet::new();
        for update in updates {
            let expected = self
                .plan
                .nodes
                .get(&update.node)
                .and_then(|node| node.definition.descriptor.source)
                .ok_or_else(|| {
                    GraphError::new("input_node", "Node is not an external source")
                        .at_node(&update.node)
                })?;
            if !seen.insert(&update.node) {
                return Err(GraphError::new(
                    "input_repeat",
                    "Batch contains two updates for one source",
                )
                .at_node(&update.node));
            }
            match &update.signal {
                Some(value) if !value.valid() || expected != value.signal_type() => {
                    return Err(GraphError::new(
                        "input_type",
                        "Source received an invalid or incompatible signal",
                    )
                    .at_node(&update.node));
                }
                Some(Signal::Trigger) => {
                    pulses.insert(update.node.as_str());
                }
                Some(value) => {
                    next.levels.insert(update.node.clone(), value.clone());
                }
                None => {
                    next.levels.remove(&update.node);
                }
            }
        }

        let frame = next.step(&self.plan, &pulses, None)?;
        self.state = next;
        Ok(frame)
    }
}

fn evaluate(
    plan: &GraphPlan,
    execution: &mut Execution,
    pulses: &BTreeSet<&str>,
    horizon: Option<u64>,
) -> Result<Snapshot, GraphError> {
    let mut snapshot = Snapshot::new();
    for id in &plan.order {
        let node = &plan.nodes[id];
        let outputs = if let Some((input, output)) = node.bypass {
            node.incoming
                .get(input)
                .and_then(|port| snapshot.get(&port.node)?.get(&port.socket))
                .map_or_else(Values::new, |value| single(output, value.clone()))
        } else if let Evaluator::External = node.definition.evaluator {
            let value = if pulses.contains(id.as_str()) {
                Some(Signal::Trigger)
            } else {
                execution.levels.get(id).cloned()
            };
            value.map_or_else(Values::new, |value| single("out", value))
        } else {
            let inputs = node
                .incoming
                .iter()
                .filter_map(|(socket, source)| {
                    let value = snapshot.get(&source.node)?.get(&source.socket)?;
                    Some(((*socket).to_owned(), value.clone()))
                })
                .collect();
            let mut state = execution.states.remove(id).unwrap_or_default();
            let result = match node.definition.evaluator {
                Evaluator::Immediate(kernel) => kernel(&inputs, &node.params, &mut state),
                Evaluator::Timed(kernel) => {
                    let mut deadlines = execution.deadlines.remove(id).unwrap_or_default();
                    let due = horizon.is_some() && take_due(&mut deadlines, execution.time_ms);
                    let result = kernel(
                        &inputs,
                        &node.params,
                        &mut state,
                        &mut TimerContext {
                            time_ms: execution.time_ms,
                            due,
                            horizon_ms: horizon.unwrap_or(execution.time_ms),
                            deadlines: &mut deadlines,
                        },
                    );
                    if !deadlines.is_empty() {
                        execution.deadlines.insert(id.clone(), deadlines);
                    }
                    result
                }
                Evaluator::External => unreachable!("external input handled"),
            };
            if !state.is_empty() {
                execution.states.insert(id.clone(), state);
            }
            result.map_err(|reason| GraphError::new("evaluation", reason).at_node(id))?
        };
        for (socket, value) in &outputs {
            if !value.valid()
                || !node
                    .definition
                    .descriptor
                    .outputs
                    .iter()
                    .any(|port| port.id == socket && port.signal_type == value.signal_type())
            {
                return Err(GraphError::new(
                    "output_type",
                    "Node produced an invalid or incompatible signal",
                )
                .at_node(id)
                .at_socket(socket));
            }
        }
        snapshot.insert(id.clone(), outputs);
    }
    Ok(snapshot)
}

fn take_due(deadlines: &mut Deadlines, time_ms: u64) -> bool {
    let Some(mut entry) = deadlines
        .first_entry()
        .filter(|entry| *entry.key() <= time_ms)
    else {
        return false;
    };
    if *entry.get() == 1 {
        entry.remove();
    } else {
        *entry.get_mut() -= 1;
    }
    true
}

fn trace(before: &Snapshot, after: &Snapshot) -> Vec<TraceEntry> {
    let mut changes = Vec::new();
    for (node, current) in after {
        let previous = &before[node];
        for socket in previous
            .keys()
            .chain(current.keys())
            .collect::<BTreeSet<_>>()
        {
            let before = previous.get(socket).cloned();
            let after = current.get(socket).cloned();
            if before != after || after == Some(Signal::Trigger) {
                changes.push(TraceEntry {
                    port: PortRef {
                        node: node.clone(),
                        socket: socket.clone(),
                    },
                    before,
                    after,
                });
            }
        }
    }
    changes
}

fn single(socket: &str, value: Signal) -> Values {
    BTreeMap::from([(socket.to_owned(), value)])
}

mod builtins;
mod ltc;
mod midi;
mod modules;
mod processing;
pub use ltc::{ltc_binding, LtcBinding};
pub use modules::{
    expand_modules, expand_modules_with_ports, expanded_id, module_descriptors, ExpandedGraph,
    ModuleDefinition, ModuleDescriptor, ModuleInput, ModuleOutput, ModuleSocket,
};
mod osc;
pub use midi::{deck_midi_binding, midi_binding, midi_cc_value, MidiBinding, MidiBindingKind};
pub use osc::{deck_osc_binding, osc_binding, osc_integer, DeckOscBinding, OscBinding};
#[cfg(test)]
mod tests;

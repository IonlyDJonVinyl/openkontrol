use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    GRAPH_VERSION, GraphDocument, GraphEdge, GraphError, GraphNode, MAX_EDGES, MAX_NODES, PortRef,
    Registry, SignalType, valid_id,
};

const MAX_DEFINITIONS: usize = 128;
const MAX_NESTING: usize = 16;
const MAX_INSTANCES: usize = 512;
const MAX_INTERFACE_PORTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleDefinition {
    pub id: String,
    pub revision: u32,
    #[serde(default)]
    pub label: String,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub inputs: Vec<ModuleInput>,
    pub outputs: Vec<ModuleOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleInput {
    pub id: String,
    pub to: PortRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleOutput {
    pub id: String,
    pub from: PortRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleDescriptor {
    pub id: String,
    pub revision: u32,
    pub label: String,
    pub inputs: Vec<ModuleSocket>,
    pub outputs: Vec<ModuleSocket>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleSocket {
    pub id: String,
    pub signal_type: SignalType,
    pub required: bool,
}

pub type PortAliases = BTreeMap<String, PortRef>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExpandedGraph {
    pub document: GraphDocument,
    pub instance_inputs: BTreeMap<String, PortAliases>,
    pub instance_outputs: BTreeMap<String, PortAliases>,
}

/// Stable IDs for nodes and connections inside a fully qualified instance path.
/// The NUL delimiters are unambiguous because original IDs forbid NUL.
pub fn expanded_id(instance_path: &[&str], local_id: &str) -> String {
    if instance_path.is_empty() {
        return local_id.to_owned();
    }
    let mut key = b"openkontrol/graph-module/v1\0".to_vec();
    for segment in instance_path {
        key.extend_from_slice(segment.as_bytes());
        key.push(0);
    }
    key.extend_from_slice(local_id.as_bytes());
    Uuid::new_v5(&Uuid::NAMESPACE_OID, &key).to_string()
}

pub fn expand_modules(
    document: &GraphDocument,
    modules: &[ModuleDefinition],
) -> Result<GraphDocument, GraphError> {
    expand_modules_with_ports(document, modules).map(|expanded| expanded.document)
}

pub fn expand_modules_with_ports(
    document: &GraphDocument,
    modules: &[ModuleDefinition],
) -> Result<ExpandedGraph, GraphError> {
    let catalog = Catalog::new(modules)?;
    let mut expansion = Expansion::new(catalog);
    let scope = expansion.body(&document.nodes, &document.edges)?;
    let mut instance_inputs = BTreeMap::new();
    let mut instance_outputs = BTreeMap::new();
    for (id, node) in scope {
        if let ScopeNode::Module(interface) = node {
            instance_inputs.insert(id.clone(), interface.inputs);
            instance_outputs.insert(id, interface.outputs);
        }
    }
    Ok(ExpandedGraph {
        document: GraphDocument {
            version: document.version,
            id: document.id.clone(),
            nodes: expansion.nodes,
            edges: expansion.edges,
        },
        instance_inputs,
        instance_outputs,
    })
}

pub fn module_descriptors(
    registry: &Registry,
    modules: &[ModuleDefinition],
) -> Result<Vec<ModuleDescriptor>, GraphError> {
    let catalog = Catalog::new(modules)?;
    let kinds: BTreeMap<_, _> = registry
        .descriptors()
        .into_iter()
        .map(|descriptor| (descriptor.kind, descriptor))
        .collect();
    catalog
        .definitions
        .values()
        .map(|definition| {
            let mut expansion = Expansion::new(catalog.clone());
            expansion
                .active
                .push((definition.id.as_str(), definition.revision));
            let scope = expansion.body(&definition.nodes, &definition.edges)?;
            let interface = expansion.interface(definition, &scope)?;
            let flat: BTreeMap<_, _> = expansion
                .nodes
                .iter()
                .map(|node| (node.id.as_str(), node))
                .collect();
            let sockets = |aliases: PortAliases, output: bool| {
                aliases
                    .into_iter()
                    .map(|(id, endpoint)| {
                        let node = flat[endpoint.node.as_str()];
                        let descriptor = kinds.get(node.kind.as_str()).ok_or_else(|| {
                            GraphError::new(
                                "node_kind",
                                format!("Unknown node kind: {}", node.kind),
                            )
                            .at_node(&node.id)
                        })?;
                        let ports = if output {
                            descriptor.outputs
                        } else {
                            descriptor.inputs
                        };
                        let port = ports
                            .iter()
                            .find(|port| port.id == endpoint.socket)
                            .ok_or_else(|| {
                                GraphError::new(
                                    "module_socket",
                                    "Module pin references a missing socket",
                                )
                                .at_node(&node.id)
                                .at_socket(&endpoint.socket)
                            })?;
                        Ok(ModuleSocket {
                            id,
                            signal_type: port.signal_type,
                            required: port.required,
                        })
                    })
                    .collect::<Result<Vec<_>, GraphError>>()
            };
            let exposed_inputs = interface.inputs.values().cloned().collect();
            let inputs = sockets(interface.inputs, false)?;
            let outputs = sockets(interface.outputs, true)?;
            registry.compile_with_exposed_inputs(
                &GraphDocument {
                    version: GRAPH_VERSION,
                    id: definition.id.clone(),
                    nodes: expansion.nodes,
                    edges: expansion.edges,
                },
                &exposed_inputs,
            )?;
            Ok(ModuleDescriptor {
                id: definition.id.clone(),
                revision: definition.revision,
                label: definition.label.clone(),
                inputs,
                outputs,
            })
        })
        .collect()
}

#[derive(Clone)]
struct Catalog<'a> {
    definitions: BTreeMap<(&'a str, u32), &'a ModuleDefinition>,
}

impl<'a> Catalog<'a> {
    fn new(modules: &'a [ModuleDefinition]) -> Result<Self, GraphError> {
        if modules.len() > MAX_DEFINITIONS {
            return Err(GraphError::new("module_limit", "Too many module revisions"));
        }
        let mut definitions = BTreeMap::new();
        for definition in modules {
            if !valid_id(&definition.id)
                || definition.revision == 0
                || definition.label.len() > 256
                || definition.label.chars().any(char::is_control)
            {
                return Err(GraphError::new(
                    "module_id",
                    "Invalid module ID, revision, or label",
                ));
            }
            if definition.nodes.len() > MAX_NODES
                || definition.edges.len() > MAX_EDGES
                || definition.inputs.len() > MAX_INTERFACE_PORTS
                || definition.outputs.len() > MAX_INTERFACE_PORTS
            {
                return Err(GraphError::new(
                    "module_limit",
                    "Module exceeds its structural size limits",
                ));
            }
            if definitions
                .insert((definition.id.as_str(), definition.revision), definition)
                .is_some()
            {
                return Err(GraphError::new(
                    "module_duplicate",
                    format!(
                        "Duplicate module revision: {}@{}",
                        definition.id, definition.revision
                    ),
                ));
            }
        }
        Ok(Self { definitions })
    }

    fn select(&self, instance: &GraphNode) -> Result<&'a ModuleDefinition, GraphError> {
        let malformed = || {
            GraphError::new(
                "module_reference",
                "Module node requires a module ID and an exact positive integer revision",
            )
            .at_node(&instance.id)
        };
        if instance.params.len() != 2 {
            return Err(malformed());
        }
        let module = instance
            .params
            .get("module")
            .and_then(|value| value.as_str())
            .ok_or_else(malformed)?;
        let revision = instance
            .params
            .get("revision")
            .and_then(|value| value.as_u64())
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| value > 0)
            .ok_or_else(malformed)?;
        self.definitions
            .get(&(module, revision))
            .copied()
            .ok_or_else(|| {
                GraphError::new(
                    "module_missing",
                    format!("Module revision is unavailable: {module}@{revision}"),
                )
                .at_node(&instance.id)
            })
    }
}

enum ScopeNode {
    Plain(String),
    Module(Interface),
}

type Scope = BTreeMap<String, ScopeNode>;

#[derive(Default)]
struct Interface {
    inputs: PortAliases,
    outputs: PortAliases,
}

struct Expansion<'a> {
    catalog: Catalog<'a>,
    path: Vec<&'a str>,
    active: Vec<(&'a str, u32)>,
    instances: usize,
    nodes: Vec<GraphNode>,
    edges: Vec<GraphEdge>,
    node_ids: BTreeSet<String>,
    edge_ids: BTreeSet<String>,
    wired_inputs: BTreeSet<PortRef>,
}

impl<'a> Expansion<'a> {
    fn new(catalog: Catalog<'a>) -> Self {
        Self {
            catalog,
            path: Vec::new(),
            active: Vec::new(),
            instances: 0,
            nodes: Vec::new(),
            edges: Vec::new(),
            node_ids: BTreeSet::new(),
            edge_ids: BTreeSet::new(),
            wired_inputs: BTreeSet::new(),
        }
    }

    fn body(&mut self, nodes: &'a [GraphNode], edges: &[GraphEdge]) -> Result<Scope, GraphError> {
        if nodes.len() > MAX_NODES || edges.len() > MAX_EDGES {
            return Err(GraphError::new(
                "module_limit",
                "Graph exceeds its structural size limits",
            ));
        }
        let mut scope = Scope::new();
        for node in nodes {
            if !valid_id(&node.id) || scope.contains_key(&node.id) {
                return Err(
                    GraphError::new("node_id", "Invalid or duplicate node ID").at_node(&node.id)
                );
            }
            let resolved = if node.kind == "module" {
                ScopeNode::Module(self.instance(node)?)
            } else {
                if self.nodes.len() == MAX_NODES {
                    return Err(GraphError::new(
                        "module_limit",
                        "Expanded graph has too many nodes",
                    ));
                }
                let id = expanded_id(&self.path, &node.id);
                if !self.node_ids.insert(id.clone()) {
                    return Err(
                        GraphError::new("module_collision", "Expanded node ID collision")
                            .at_node(&node.id),
                    );
                }
                self.nodes.push(GraphNode {
                    id: id.clone(),
                    kind: node.kind.clone(),
                    params: node.params.clone(),
                });
                ScopeNode::Plain(id)
            };
            scope.insert(node.id.clone(), resolved);
        }
        for edge in edges {
            if self.edges.len() == MAX_EDGES {
                return Err(GraphError::new(
                    "module_limit",
                    "Expanded graph has too many connections",
                ));
            }
            let id = expanded_id(&self.path, &edge.id);
            if !valid_id(&edge.id) || !self.edge_ids.insert(id.clone()) {
                return Err(
                    GraphError::new("edge_id", "Invalid or duplicate connection ID")
                        .at_edge(&edge.id),
                );
            }
            let from =
                resolve(&scope, &edge.from, true).map_err(|error| error.at_edge(&edge.id))?;
            let to = resolve(&scope, &edge.to, false).map_err(|error| error.at_edge(&edge.id))?;
            self.wired_inputs.insert(to.clone());
            self.edges.push(GraphEdge { id, from, to });
        }
        Ok(scope)
    }

    fn instance(&mut self, node: &'a GraphNode) -> Result<Interface, GraphError> {
        let definition = self.catalog.select(node)?;
        let key = (definition.id.as_str(), definition.revision);
        if self.active.contains(&key) {
            return Err(GraphError::new(
                "module_recursion",
                format!(
                    "Recursive module: {}@{}",
                    definition.id, definition.revision
                ),
            )
            .at_node(&node.id));
        }
        if self.path.len() == MAX_NESTING || self.instances == MAX_INSTANCES {
            return Err(GraphError::new(
                "module_limit",
                "Module expansion exceeds nesting or instance limits",
            )
            .at_node(&node.id));
        }
        self.instances += 1;
        self.path.push(&node.id);
        self.active.push(key);
        let scope = self.body(&definition.nodes, &definition.edges)?;
        let interface = self.interface(definition, &scope)?;
        self.active.pop();
        self.path.pop();
        Ok(interface)
    }

    fn interface(
        &self,
        definition: &ModuleDefinition,
        scope: &Scope,
    ) -> Result<Interface, GraphError> {
        let mut interface = Interface::default();
        let mut destinations = BTreeSet::new();
        for pin in &definition.inputs {
            let endpoint = resolve(scope, &pin.to, false)?;
            if !valid_id(&pin.id)
                || interface.inputs.contains_key(&pin.id)
                || !destinations.insert(endpoint.clone())
                || self.wired_inputs.contains(&endpoint)
            {
                return Err(GraphError::new(
                    "module_input",
                    "Module input is duplicated or already wired internally",
                )
                .at_node(&pin.to.node)
                .at_socket(&pin.id));
            }
            interface.inputs.insert(pin.id.clone(), endpoint);
        }
        for pin in &definition.outputs {
            let endpoint = resolve(scope, &pin.from, true)?;
            if !valid_id(&pin.id) || interface.outputs.insert(pin.id.clone(), endpoint).is_some() {
                return Err(
                    GraphError::new("module_output", "Invalid or duplicate module output")
                        .at_node(&pin.from.node)
                        .at_socket(&pin.id),
                );
            }
        }
        Ok(interface)
    }
}

fn resolve(scope: &Scope, endpoint: &PortRef, output: bool) -> Result<PortRef, GraphError> {
    let node = scope.get(&endpoint.node).ok_or_else(|| {
        GraphError::new("edge_node", "Connection references a missing node").at_node(&endpoint.node)
    })?;
    match node {
        ScopeNode::Plain(id) => Ok(PortRef {
            node: id.clone(),
            socket: endpoint.socket.clone(),
        }),
        ScopeNode::Module(interface) => {
            let aliases = if output {
                &interface.outputs
            } else {
                &interface.inputs
            };
            aliases.get(&endpoint.socket).cloned().ok_or_else(|| {
                GraphError::new(
                    "module_socket",
                    "Connection references a missing module socket",
                )
                .at_node(&endpoint.node)
                .at_socket(&endpoint.socket)
            })
        }
    }
}

#[cfg(test)]
mod tests;

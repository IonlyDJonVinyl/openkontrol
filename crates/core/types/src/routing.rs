use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteGraph {
    pub version: u8,
    pub nodes: Vec<RouteNode>,
    pub edges: Vec<RouteEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteNode {
    pub id: u32,
    #[serde(flatten)]
    pub kind: RouteNodeKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RouteNodeKind {
    DeckInput { deck: Option<u8> },
    RequireOnAir,
    OscOutput,
    MidiOutput,
    LtcOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteEdge {
    pub from: u32,
    pub to: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OscRoute {
    deck: Option<u8>,
    require_on_air: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteDecision {
    Deliver,
    Rehearsal,
    WrongDeck,
    OnAirUnconfirmed,
}

impl OscRoute {
    pub fn new(deck: Option<u8>, require_on_air: bool) -> Result<Self, &'static str> {
        if deck.is_some_and(|deck| !(1..=6).contains(&deck)) {
            return Err("Source deck must be between 1 and 6");
        }
        Ok(Self {
            deck,
            require_on_air,
        })
    }

    pub fn source_deck(self) -> Option<u8> {
        self.deck
    }

    pub fn requires_on_air(self) -> bool {
        self.require_on_air
    }

    pub fn decide(self, deck: u8, on_air: Option<bool>, rehearsal: bool) -> RouteDecision {
        if rehearsal {
            RouteDecision::Rehearsal
        } else if self.deck.is_some_and(|selected| selected != deck) {
            RouteDecision::WrongDeck
        } else if self.require_on_air && on_air != Some(true) {
            RouteDecision::OnAirUnconfirmed
        } else {
            RouteDecision::Deliver
        }
    }
}

impl RouteGraph {
    pub fn direct_osc(deck: Option<u8>) -> Self {
        Self {
            version: 1,
            nodes: vec![
                RouteNode {
                    id: 1,
                    kind: RouteNodeKind::DeckInput { deck },
                },
                RouteNode {
                    id: 2,
                    kind: RouteNodeKind::OscOutput,
                },
            ],
            edges: vec![RouteEdge { from: 1, to: 2 }],
        }
    }

    pub fn compile_osc(&self) -> Result<OscRoute, &'static str> {
        let (deck, require_on_air) = self.compile_path(RouteNodeKind::OscOutput)?;
        OscRoute::new(deck, require_on_air)
    }

    pub fn compile_midi(&self) -> Result<u8, &'static str> {
        self.compile_explicit_deck(RouteNodeKind::MidiOutput)
    }

    pub fn compile_ltc(&self) -> Result<u8, &'static str> {
        self.compile_explicit_deck(RouteNodeKind::LtcOutput)
    }

    fn compile_explicit_deck(&self, output: RouteNodeKind) -> Result<u8, &'static str> {
        let (deck, require_on_air) = self.compile_path(output)?;
        if require_on_air {
            return Err("This output does not support an on-air gate");
        }
        deck.ok_or("Output requires an explicit deck")
    }

    fn compile_path(
        &self,
        expected_output: RouteNodeKind,
    ) -> Result<(Option<u8>, bool), &'static str> {
        if self.version != 1 {
            return Err("Unsupported routing graph version");
        }
        let mut nodes = HashMap::new();
        let mut output = None;
        for node in &self.nodes {
            if nodes.insert(node.id, node.kind).is_some() {
                return Err("Duplicate routing node ID");
            }
            if matches!(
                node.kind,
                RouteNodeKind::OscOutput | RouteNodeKind::MidiOutput | RouteNodeKind::LtcOutput
            ) {
                if std::mem::discriminant(&node.kind) != std::mem::discriminant(&expected_output) {
                    return Err("Output node does not match the destination type");
                }
                if output.replace(node.id).is_some() {
                    return Err("Route requires exactly one output node");
                }
            }
        }

        let mut incoming = HashMap::new();
        for edge in &self.edges {
            if !nodes.contains_key(&edge.from) || !nodes.contains_key(&edge.to) {
                return Err("Route references a missing node");
            }
            if incoming.insert(edge.to, edge.from).is_some() {
                return Err("A route node cannot have multiple inputs");
            }
        }
        let mut current = output.ok_or("Output node missing")?;
        let mut visited = HashSet::new();
        let mut require_on_air = false;
        let deck = loop {
            if !visited.insert(current) {
                return Err("Cycle in routing graph");
            }
            match nodes[&current] {
                RouteNodeKind::DeckInput { deck } => {
                    if incoming.contains_key(&current) {
                        return Err("Deck input cannot receive an edge");
                    }
                    if deck.is_some_and(|deck| !(1..=6).contains(&deck)) {
                        return Err("Source deck must be between 1 and 6");
                    }
                    break deck;
                }
                RouteNodeKind::RequireOnAir => require_on_air = true,
                RouteNodeKind::OscOutput | RouteNodeKind::MidiOutput | RouteNodeKind::LtcOutput => {
                }
            }
            current = *incoming.get(&current).ok_or("Route has no deck input")?;
        };
        if visited.len() != nodes.len() {
            return Err("Route contains nodes outside the source-to-output path");
        }
        Ok((deck, require_on_air))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_path_requires_a_matching_output_and_an_explicit_deck() {
        let mut graph = RouteGraph::direct_osc(Some(3));
        assert!(graph.compile_midi().is_err());
        graph.nodes[1].kind = RouteNodeKind::MidiOutput;
        assert_eq!(graph.compile_midi(), Ok(3));
        graph.nodes[1].kind = RouteNodeKind::LtcOutput;
        assert_eq!(graph.compile_ltc(), Ok(3));
        graph.nodes[0].kind = RouteNodeKind::DeckInput { deck: None };
        assert!(graph.compile_ltc().is_err());
    }

    #[test]
    fn on_air_route_rejects_preview_rehearsal_and_unknown_sources() {
        let mut graph = RouteGraph::direct_osc(Some(2));
        graph.nodes.push(RouteNode {
            id: 3,
            kind: RouteNodeKind::RequireOnAir,
        });
        graph.edges = vec![RouteEdge { from: 1, to: 3 }, RouteEdge { from: 3, to: 2 }];
        let route = graph.compile_osc().unwrap();
        assert_eq!(route.decide(2, Some(true), false), RouteDecision::Deliver);
        assert_eq!(
            route.decide(2, Some(false), false),
            RouteDecision::OnAirUnconfirmed
        );
        assert_eq!(
            route.decide(2, None, false),
            RouteDecision::OnAirUnconfirmed
        );
        assert_eq!(route.decide(1, Some(true), false), RouteDecision::WrongDeck);
        assert_eq!(route.decide(2, Some(true), true), RouteDecision::Rehearsal);

        graph.edges[0].from = 2;
        assert!(graph.compile_osc().is_err());
        graph.edges[0].from = 99;
        assert!(graph.compile_osc().is_err());
    }
}

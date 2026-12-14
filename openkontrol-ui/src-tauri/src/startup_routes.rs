use openkontrol_config::AppConfig;
use openkontrol_types::{
    graph::{GraphDocument, GraphNode},
    routing::RouteGraph,
};
use serde_json::{json, Value};

use crate::deployment_store::Deployment;

/// Import deployment-at-startup routes once. Legacy LTC chase never started
/// automatically and remains an explicit choice in the route overview.
pub(crate) fn configured_routes(config: &AppConfig) -> Result<Option<Deployment>, String> {
    let mut nodes = Vec::new();
    if config.osc.enabled {
        for (index, destination) in config.osc.destinations.iter().enumerate() {
            if destination.graph.is_some() && destination.source_deck.is_some() {
                return Err(format!(
                    "OSC receiver {} has two deck filters",
                    destination.host
                ));
            }
            let direct = RouteGraph::direct_osc(destination.source_deck);
            let route = destination
                .graph
                .as_ref()
                .unwrap_or(&direct)
                .compile_osc()
                .map_err(|error| format!("OSC receiver {}: {error}", destination.host))?;
            let mut params = json!({
                "host": destination.host,
                "port": destination.port,
                "on_air": route.requires_on_air(),
            });
            if let Some(deck) = route.source_deck() {
                params["deck"] = Value::from(deck);
            }
            if let Some(reserve) = &destination.standby {
                params["reserve_host"] = Value::from(reserve.host.clone());
                params["reserve_port"] = Value::from(reserve.port);
            }
            nodes.push(GraphNode {
                id: format!("configured-osc-{}", index + 1),
                kind: "osc_out_deck_link".into(),
                params: serde_json::from_value(params).map_err(|error| error.to_string())?,
            });
        }
    }
    if config.midi.enabled {
        if let Some(port) = &config.midi.output_port_name {
            let deck = config
                .midi
                .route_source()
                .map_err(str::to_owned)?
                .filter(|deck| (1..=6).contains(deck))
                .ok_or("Configured MIDI requires an explicit source deck")?;
            nodes.push(GraphNode {
                id: "configured-midi".into(),
                kind: "midi_out_deck_notes".into(),
                params: [
                    ("port".into(), Value::from(port.clone())),
                    ("deck".into(), Value::from(deck)),
                ]
                .into_iter()
                .collect(),
            });
        }
    }
    Ok((!nodes.is_empty()).then_some(Deployment {
        document: GraphDocument {
            version: 2,
            id: "imported-startup-routes".into(),
            nodes,
            edges: vec![],
        },
        modules: vec![],
    }))
}

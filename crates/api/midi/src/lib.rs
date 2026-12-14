use std::sync::{Arc, Mutex};

use openkontrol_event_bus::EventBus;
use openkontrol_types::outputs::MidiRuntime;

pub mod studio;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckMidiRoute {
    pub port: String,
    pub deck: u8,
}

#[derive(Default)]
struct Ownership {
    managed: bool,
    epoch: Option<u64>,
}

/// One MIDI beat-note transport, with ownership shared by the startup route
/// and Graph Studio. Changing owners keeps the existing device connection.
pub struct MidiRouting {
    wanted: tokio::sync::watch::Sender<Option<DeckMidiRoute>>,
    ownership: Mutex<Ownership>,
}

impl MidiRouting {
    pub fn new(legacy: Option<DeckMidiRoute>) -> Self {
        let (wanted, _) = tokio::sync::watch::channel(legacy);
        Self {
            wanted,
            ownership: Mutex::default(),
        }
    }

    pub fn route(&self) -> Option<DeckMidiRoute> {
        self.wanted.borrow().clone()
    }

    pub fn graph_managed(&self) -> bool {
        self.ownership.lock().unwrap().managed
    }

    pub fn validate_graph_route(&self, route: Option<&DeckMidiRoute>) -> Result<(), &'static str> {
        let ownership = self.ownership.lock().unwrap();
        if let (Some(existing), Some(route)) = (self.route(), route) {
            if !ownership.managed && &existing != route {
                return Err(
                    "A different legacy MIDI route is installed. Move that route to Graph Studio first.",
                );
            }
        }
        Ok(())
    }

    /// Commit only after validation and preparation under the show handover.
    pub fn install_graph_route(&self, route: Option<DeckMidiRoute>) {
        let mut ownership = self.ownership.lock().unwrap();
        if route.is_some() || ownership.managed {
            ownership.managed = true;
            ownership.epoch = None;
            self.wanted.send_if_modified(|wanted| {
                if *wanted == route {
                    false
                } else {
                    *wanted = route.clone();
                    true
                }
            });
        }
    }

    pub fn set_graph_epoch(&self, epoch: Option<u64>) {
        self.ownership.lock().unwrap().epoch = epoch;
    }

    #[cfg(windows)]
    fn allows(&self, route: &DeckMidiRoute, epoch: Option<u64>) -> bool {
        let ownership = self.ownership.lock().unwrap();
        self.wanted.borrow().as_ref() == Some(route)
            && (!ownership.managed || epoch.is_some() && ownership.epoch == epoch)
    }
}

pub struct MidiApi {
    #[cfg(windows)]
    event_bus: EventBus,
    enabled: bool,
    routing: Option<Arc<MidiRouting>>,
    output_port: Option<String>,
    source_deck: Option<u8>,
    status: Arc<Mutex<MidiRuntime>>,
    show: Arc<openkontrol_types::show::ShowGate>,
}

impl MidiApi {
    pub fn new(event_bus: EventBus, enabled: bool, output_port: Option<String>) -> Self {
        #[cfg(not(windows))]
        let _ = event_bus;
        Self {
            #[cfg(windows)]
            event_bus,
            enabled,
            routing: None,
            output_port,
            source_deck: None,
            status: Arc::default(),
            show: Arc::default(),
        }
    }

    pub fn with_source(mut self, deck: Result<Option<u8>, &'static str>) -> Self {
        match deck {
            Ok(deck) => self.source_deck = deck,
            Err(error) => self.status.lock().unwrap().last_error = Some(error.into()),
        }
        self
    }

    pub fn with_routing(mut self, routing: Arc<MidiRouting>) -> Self {
        self.routing = Some(routing);
        self
    }

    pub fn with_show_gate(mut self, show: Arc<openkontrol_types::show::ShowGate>) -> Self {
        self.show = show;
        self
    }

    pub fn list_output_ports() -> anyhow::Result<Vec<String>> {
        #[cfg(windows)]
        return windows::list_output_ports();
        #[cfg(not(windows))]
        anyhow::bail!("MIDI output inventory requires Windows")
    }

    pub fn status_handle(&self) -> Arc<Mutex<MidiRuntime>> {
        self.status.clone()
    }

    pub async fn start(&self) -> anyhow::Result<()> {
        if !self.enabled
            || (self.routing.is_none() && self.status.lock().unwrap().last_error.is_some())
        {
            return Ok(());
        }
        let legacy = self
            .source_deck
            .filter(|deck| (1..=6).contains(deck))
            .zip(self.output_port.clone())
            .map(|(deck, port)| DeckMidiRoute { port, deck });
        if legacy.is_none() {
            self.status.lock().unwrap().last_error =
                Some("Select an explicit MIDI port and source deck".into());
        }
        if legacy.is_none() && self.routing.is_none() {
            return Ok(());
        }
        let fallback = MidiRouting::new(legacy);
        let routing = self.routing.as_deref().unwrap_or(&fallback);
        #[cfg(windows)]
        return windows::run(&self.event_bus, routing, &self.status, &self.show).await;
        #[cfg(not(windows))]
        {
            let _ = routing;
            self.status.lock().unwrap().last_error = Some("MIDI output requires Windows".into());
            Ok(())
        }
    }
}

#[cfg(windows)]
mod windows;

#[cfg(all(test, windows))]
mod routing_tests {
    use super::*;

    #[test]
    fn adoption_preserves_the_legacy_route_and_requires_the_graph_epoch() {
        let configured = DeckMidiRoute {
            port: "Deck MIDI".into(),
            deck: 2,
        };
        let other = DeckMidiRoute {
            port: "Deck MIDI".into(),
            deck: 4,
        };
        let routing = MidiRouting::new(Some(configured.clone()));
        assert!(routing.allows(&configured, Some(9)));
        assert!(routing.validate_graph_route(Some(&other)).is_err());
        routing.install_graph_route(None);
        assert_eq!(routing.route(), Some(configured.clone()));
        assert!(!routing.graph_managed());

        routing.validate_graph_route(Some(&configured)).unwrap();
        routing.install_graph_route(Some(configured.clone()));
        assert!(routing.graph_managed());
        assert_eq!(routing.route(), Some(configured.clone()));
        assert!(!routing.allows(&configured, Some(9)));
        routing.set_graph_epoch(Some(9));
        assert!(routing.allows(&configured, Some(9)));
        assert!(!routing.allows(&configured, Some(10)));
        routing.set_graph_epoch(None);
        assert!(!routing.allows(&configured, Some(9)));
        routing.install_graph_route(None);
        assert_eq!(routing.route(), None);
        assert!(!routing.allows(&configured, Some(9)));
    }
}

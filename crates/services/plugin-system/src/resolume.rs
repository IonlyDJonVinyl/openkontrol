use crate::Plugin;
use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;

pub struct ResolumePlugin {
    initialized: bool,
}

impl Default for ResolumePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ResolumePlugin {
    pub fn new() -> Self {
        Self { initialized: false }
    }
}

impl Plugin for ResolumePlugin {
    fn name(&self) -> &'static str {
        "resolume"
    }

    fn initialize(&mut self, _event_bus: &EventBus) {
        self.initialized = true;
    }

    fn handle_event(&self, event: SystemEvent) {
        match &event {
            SystemEvent::BeatEvent(_beat) => { /* map to resolume OSC */ }
            SystemEvent::TimingUpdate(_timing) => { /* update resolume parameters */ }
            _ => {}
        }
    }

    fn shutdown(&self) {}
}

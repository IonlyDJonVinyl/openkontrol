use crate::Plugin;
use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;

pub struct QlcPlusPlugin {
    initialized: bool,
}

impl Default for QlcPlusPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl QlcPlusPlugin {
    pub fn new() -> Self {
        Self { initialized: false }
    }
}

impl Plugin for QlcPlusPlugin {
    fn name(&self) -> &'static str {
        "qlcplus"
    }

    fn initialize(&mut self, _event_bus: &EventBus) {
        self.initialized = true;
    }

    fn handle_event(&self, event: SystemEvent) {
        if let SystemEvent::BeatEvent(_) = &event {}
    }

    fn shutdown(&self) {}
}

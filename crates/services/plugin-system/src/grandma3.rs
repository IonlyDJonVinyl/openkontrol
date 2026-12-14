use crate::Plugin;
use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;

pub struct GrandMA3Plugin {
    initialized: bool,
}

impl Default for GrandMA3Plugin {
    fn default() -> Self {
        Self::new()
    }
}

impl GrandMA3Plugin {
    pub fn new() -> Self {
        Self { initialized: false }
    }
}

impl Plugin for GrandMA3Plugin {
    fn name(&self) -> &'static str {
        "grandma3"
    }

    fn initialize(&mut self, _event_bus: &EventBus) {
        self.initialized = true;
    }

    fn handle_event(&self, event: SystemEvent) {
        if let SystemEvent::BeatEvent(_beat) = &event {}
    }

    fn shutdown(&self) {}
}

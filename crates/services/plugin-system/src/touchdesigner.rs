use crate::Plugin;
use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;

pub struct TouchDesignerPlugin {
    initialized: bool,
}

impl Default for TouchDesignerPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl TouchDesignerPlugin {
    pub fn new() -> Self {
        Self { initialized: false }
    }
}

impl Plugin for TouchDesignerPlugin {
    fn name(&self) -> &'static str {
        "touchdesigner"
    }

    fn initialize(&mut self, _event_bus: &EventBus) {
        self.initialized = true;
    }

    fn handle_event(&self, event: SystemEvent) {
        match &event {
            SystemEvent::BeatEvent(_) => {}
            SystemEvent::TimingUpdate(_) => {}
            _ => {}
        }
    }

    fn shutdown(&self) {}
}

use dashmap::DashMap;
use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;
use std::sync::Arc;
use tracing::info;

pub trait Plugin: Send + Sync {
    fn name(&self) -> &'static str;
    fn initialize(&mut self, event_bus: &EventBus);
    fn handle_event(&self, event: SystemEvent);
    fn shutdown(&self);
}

pub struct PluginRegistry {
    event_bus: EventBus,
    plugins: Arc<DashMap<String, Box<dyn Plugin>>>,
}

impl PluginRegistry {
    pub fn new(event_bus: EventBus) -> Self {
        Self {
            event_bus,
            plugins: Arc::new(DashMap::new()),
        }
    }

    pub fn register_plugin(&self, mut plugin: Box<dyn Plugin>) {
        let name = plugin.name().to_string();
        plugin.initialize(&self.event_bus);
        self.plugins.insert(name.clone(), plugin);
        info!("Plugin registered: {}", name);
    }

    pub fn get_plugin(&self, name: &str) -> Option<Box<dyn Plugin>> {
        self.plugins.remove(name).map(|(_, p)| p)
    }

    pub fn list_plugins(&self) -> Vec<String> {
        self.plugins.iter().map(|p| p.key().clone()).collect()
    }

    pub async fn start(&self) {
        let plugins = self.plugins.clone();
        let mut rx = self.event_bus.subscribe("*");
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                for entry in plugins.iter() {
                    entry.value().handle_event(event.clone());
                }
            }
        });
    }
}

pub struct PluginSdk {
    event_bus: EventBus,
}

impl PluginSdk {
    pub fn new(event_bus: EventBus) -> Self {
        Self { event_bus }
    }

    pub fn subscribe(&self) -> openkontrol_event_bus::Subscription {
        self.event_bus.subscribe("*")
    }

    pub fn emit(&self, event: SystemEvent) {
        self.event_bus.publish(event);
    }
}

pub mod grandma3;
pub mod qlcplus;
pub mod resolume;
pub mod touchdesigner;

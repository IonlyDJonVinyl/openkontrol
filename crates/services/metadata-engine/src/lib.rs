use dashmap::DashMap;
use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;
use openkontrol_types::track::TrackMetadata;
use std::sync::Arc;
use tracing::info;

pub struct MetadataEngine {
    event_bus: EventBus,
    cache: Arc<DashMap<u8, TrackMetadata>>,
}

impl MetadataEngine {
    pub fn new(event_bus: EventBus) -> Self {
        Self {
            event_bus,
            cache: Arc::new(DashMap::new()),
        }
    }

    pub async fn start(&self) {
        let cache = self.cache.clone();
        let event_bus = self.event_bus.clone();
        let mut rx = event_bus.subscribe("deck.trackLoaded");

        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let SystemEvent::DeckTrackLoaded { player, metadata } = &event {
                    info!(
                        "Track loaded on player {}: {} - {}",
                        player,
                        metadata.artist.as_deref().unwrap_or("Unknown"),
                        metadata.title.as_deref().unwrap_or("Unknown"),
                    );
                    cache.insert(*player, metadata.clone());
                }
            }
        });
    }

    pub fn get_metadata(&self, player: u8) -> Option<TrackMetadata> {
        self.cache.get(&player).map(|m| m.clone())
    }

    pub fn cache_metadata(&self, player: u8, metadata: TrackMetadata) {
        self.cache.insert(player, metadata);
    }
}

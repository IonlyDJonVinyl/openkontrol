pub mod rekordbox;

use dashmap::DashMap;
use openkontrol_event_bus::EventBus;
use openkontrol_types::track::WaveformData;
use std::sync::Arc;
use tracing::info;

pub struct WaveformEngine {
    // Kept for symmetry with the other services; waveform push events are TODO.
    _event_bus: EventBus,
    waveforms: Arc<DashMap<u8, WaveformData>>,
}

impl WaveformEngine {
    pub fn new(event_bus: EventBus) -> Self {
        Self {
            _event_bus: event_bus,
            waveforms: Arc::new(DashMap::new()),
        }
    }

    pub async fn start(&self) {
        info!("Waveform engine started");
    }

    pub fn get_waveform(&self, player: u8) -> Option<WaveformData> {
        self.waveforms.get(&player).map(|w| w.clone())
    }

    pub fn store_waveform(&self, player: u8, data: WaveformData) {
        self.waveforms.insert(player, data);
    }
}

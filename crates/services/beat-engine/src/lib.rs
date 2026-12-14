use dashmap::DashMap;
use openkontrol_event_bus::EventBus;
use openkontrol_types::beat::{BeatEvent, BeatInfo};
use openkontrol_types::events::SystemEvent;
use std::sync::Arc;
use tracing::{debug, info};

const BEATS_PER_BAR: u32 = 4;
// Reserved for phrase tracking (beat.phraseStart events) — not wired up yet.
#[allow(dead_code)]
const BEATS_PER_PHRASE: u32 = 16;

pub struct BeatEngine {
    event_bus: EventBus,
    beat_states: Arc<DashMap<u8, BeatInfo>>,
}

impl BeatEngine {
    pub fn new(event_bus: EventBus) -> Self {
        Self {
            event_bus,
            beat_states: Arc::new(DashMap::new()),
        }
    }

    pub async fn start(&self) {
        let _beat_states = self.beat_states.clone();
        let event_bus = self.event_bus.clone();
        let mut rx = event_bus.subscribe("beat.*");

        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let SystemEvent::BeatEvent(beat_event) = &event {
                    match beat_event {
                        BeatEvent::Tick { player, beat, bar } => {
                            debug!("Beat tick: player={}, beat={}, bar={}", player, beat, bar);
                        }
                        BeatEvent::BarStart { player, bar } => {
                            info!("Bar start: player={}, bar={}", player, bar);
                        }
                        BeatEvent::PhraseStart { player, phrase } => {
                            info!("Phrase start: player={}, phrase={}", player, phrase);
                        }
                        BeatEvent::Drop { player } => {
                            info!("Drop: player={}", player);
                        }
                        BeatEvent::Breakdown { player } => {
                            info!("Breakdown: player={}", player);
                        }
                    }
                }
            }
        });
    }

    pub fn process_beat(&self, player: u8, bpm: f64, phase: f64, confidence: f32) {
        let mut beat_info = self.beat_states.entry(player).or_insert_with(|| BeatInfo {
            player,
            bpm,
            beat: 0,
            bar: 0,
            phase: 0.0,
            confidence: 0.0,
            phrase_position: 0,
        });

        let crossed_beat = phase < beat_info.phase;
        beat_info.phase = phase;
        beat_info.bpm = bpm;
        beat_info.confidence = confidence;

        if crossed_beat {
            beat_info.beat += 1;
            if beat_info.beat > BEATS_PER_BAR {
                beat_info.beat = 1;
                beat_info.bar += 1;
                self.event_bus
                    .publish(SystemEvent::BeatEvent(BeatEvent::BarStart {
                        player,
                        bar: beat_info.bar,
                    }));
            }
            self.event_bus
                .publish(SystemEvent::BeatEvent(BeatEvent::Tick {
                    player,
                    beat: beat_info.beat,
                    bar: beat_info.bar,
                }));
            if beat_info.beat == 1 {
                let phrase = (beat_info.bar - 1) / 4 + 1;
                self.event_bus
                    .publish(SystemEvent::BeatEvent(BeatEvent::PhraseStart {
                        player,
                        phrase,
                    }));
            }
        }
    }

    pub fn get_beat_info(&self, player: u8) -> Option<BeatInfo> {
        self.beat_states.get(&player).map(|b| b.clone())
    }
}

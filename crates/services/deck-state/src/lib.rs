use dashmap::DashMap;
use openkontrol_event_bus::EventBus;
use openkontrol_types::deck::DeckState;
use openkontrol_types::events::SystemEvent;
use std::sync::Arc;

pub struct DeckStateEngine {
    event_bus: EventBus,
    decks: Arc<DashMap<u8, DeckState>>,
}

impl DeckStateEngine {
    pub fn new(event_bus: EventBus) -> Self {
        Self {
            event_bus,
            decks: Arc::new(DashMap::new()),
        }
    }

    pub async fn start(&self) {
        let decks = self.decks.clone();
        let event_bus = self.event_bus.clone();
        // TimingUpdate carries the engine's measured phase, which this deck
        // snapshot must include; a deck-only filter would silently drop it.
        let mut rx = event_bus.subscribe("*");

        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                match &event {
                    SystemEvent::DeckPlay(state)
                    | SystemEvent::DeckPause(state)
                    | SystemEvent::DeckCue(state) => {
                        let player = state.player.0;
                        decks.insert(player, state.clone());
                    }
                    SystemEvent::TimingUpdate(timing) => {
                        if let Some(mut deck) = decks.get_mut(&timing.player) {
                            deck.bpm = timing.current_bpm;
                            deck.beat = timing.current_beat;
                            deck.bar = timing.current_bar;
                            deck.beat_phase = timing.current_phase;
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    pub fn get_deck(&self, player: u8) -> Option<DeckState> {
        self.decks.get(&player).map(|d| d.clone())
    }

    pub fn get_all_decks(&self) -> Vec<DeckState> {
        self.decks.iter().map(|d| d.clone()).collect()
    }

    pub fn update_deck(&self, state: DeckState) {
        let player = state.player.0;
        self.decks.insert(player, state.clone());
    }
}

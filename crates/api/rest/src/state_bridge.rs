//! Keeps the API-facing state maps in sync with the event bus.
//!
//! The engines each hold their own internal state and only announce changes as
//! `SystemEvent`s. Without this bridge the maps handed to the REST/UI layer stay
//! empty forever, so `/devices`, `/players` and `/timing` would report nothing
//! even with hardware on the network. This task is the one place those events
//! get folded into the shared snapshot the UI reads.

use std::sync::Arc;

use dashmap::DashMap;
use tracing::debug;

use openkontrol_event_bus::EventBus;
use openkontrol_types::{
    deck::DeckState, device::DeviceInfo, events::SystemEvent, link_health::LinkHealth,
    timing::TimingState, track::TrackInfoExt,
};

pub fn spawn(
    event_bus: EventBus,
    devices: Arc<DashMap<String, DeviceInfo>>,
    decks: Arc<DashMap<u8, DeckState>>,
    timing: Arc<DashMap<u8, TimingState>>,
    track_info: Arc<DashMap<u8, TrackInfoExt>>,
    link_health: Arc<DashMap<u8, LinkHealth>>,
) {
    let mut rx = event_bus.subscribe("*");

    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let SystemEvent::DeviceDisconnected(id) = &event {
                        let player = devices.get(&id.0.to_string()).and_then(|d| d.player_number);
                        if let Some(player) = player {
                            decks.remove(&player);
                            timing.remove(&player);
                            track_info.remove(&player);
                            link_health.remove(&player);
                        }
                    }
                    apply(&event, &devices, &decks, &timing);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    // A missed disconnect can otherwise leave a stale deck
                    // online indefinitely. Announcements and status refill the maps.
                    devices.clear();
                    decks.clear();
                    timing.clear();
                    track_info.clear();
                    link_health.clear();
                    debug!("state bridge reset after missing {n} events");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// `DeckState::default()` hardcodes player 1, which would mislabel every other
/// deck when an event arrives before we have any state for it.
fn blank_deck(player: u8) -> DeckState {
    DeckState {
        player: openkontrol_types::PlayerId(player),
        ..Default::default()
    }
}

fn apply(
    event: &SystemEvent,
    devices: &Arc<DashMap<String, DeviceInfo>>,
    decks: &Arc<DashMap<u8, DeckState>>,
    timing: &Arc<DashMap<u8, TimingState>>,
) {
    match event {
        SystemEvent::DeviceConnected(info) | SystemEvent::DeviceUpdated(info) => {
            devices.insert(info.id.0.to_string(), info.clone());
        }
        SystemEvent::DeviceDisconnected(id) => {
            devices.remove(&id.0.to_string());
        }

        // Patches the fields this event actually carries onto the existing
        // entry - never a wholesale replace. `link_status`'s DeckState always
        // has `position_seconds: 0.0` (the real status packet has no such
        // field), so blindly replacing here would stomp the correct value
        // DeckPositionUpdate just patched in moments earlier, on every single
        // status tick (every ~50ms) - intermittently flashing the UI's time
        // readout back to zero depending on event arrival order.
        SystemEvent::DeckPlay(state)
        | SystemEvent::DeckPause(state)
        | SystemEvent::DeckCue(state) => {
            let mut entry = decks
                .entry(state.player.0)
                .or_insert_with(|| blank_deck(state.player.0));
            let position_seconds = entry.position_seconds;
            let beat_phase = entry.beat_phase;
            *entry = state.clone();
            // Position and phase arrive on their own faster channels; a status
            // packet carries neither, so preserve rather than zero them.
            entry.position_seconds = position_seconds;
            if state.beat_phase == 0.0 {
                entry.beat_phase = beat_phase;
            }
        }

        SystemEvent::DeckTrackLoaded { player, .. } => {
            let mut entry = decks.entry(*player).or_insert_with(|| blank_deck(*player));
            entry.track_loaded = true;
        }

        // Patches just position onto the existing entry - never replaces it -
        // since this fires independently of (and faster than) the events above.
        SystemEvent::DeckPositionUpdate {
            player,
            position_seconds,
            source,
            native,
            ..
        } => {
            if *native {
                let mut matches = devices
                    .iter()
                    .filter(|device| device.connected && device.player_number == Some(*player))
                    .map(|device| device.ip);
                let Some(ip) = matches.next() else { return };
                if *source != Some(std::net::IpAddr::V4(ip)) || matches.next().is_some() {
                    return;
                }
            }
            let mut entry = decks.entry(*player).or_insert_with(|| blank_deck(*player));
            entry.position_seconds = *position_seconds;
        }

        // Beat ticks are the highest-rate event and carry the live bar/beat the
        // deck cards show, so fold them into whatever deck state we already have.
        SystemEvent::BeatEvent(beat) => {
            use openkontrol_types::beat::BeatEvent;
            if let BeatEvent::Tick { player, beat, bar } = beat {
                let mut entry = decks.entry(*player).or_insert_with(|| blank_deck(*player));
                entry.beat = *beat;
                entry.bar = *bar;
            }
        }

        SystemEvent::TimingUpdate(state) => {
            timing.insert(state.player, state.clone());
            // The timing engine is the source of truth for phase, and it runs
            // at 30 Hz. Fold it into the deck snapshot too, so REST and the UI
            // never fall back to the stale 0.0 phase carried by status packets.
            if let Some(mut deck) = decks.get_mut(&state.player) {
                deck.bpm = state.current_bpm;
                deck.beat = state.current_beat;
                deck.bar = state.current_bar;
                deck.beat_phase = state.current_phase;
            }
        }

        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_position_needs_a_unique_discovered_sender() {
        use openkontrol_types::{device::DeviceModel, DeviceId, Timestamp};
        let devices = Arc::new(DashMap::new());
        let decks = Arc::new(DashMap::new());
        let timing = Arc::new(DashMap::new());
        let update = |ip: &str| SystemEvent::DeckPositionUpdate {
            player: 1,
            position_seconds: 12.25,
            source: Some(ip.parse().unwrap()),
            native: true,
            details: None,
        };
        apply(&update("192.0.2.2"), &devices, &decks, &timing);
        assert!(decks.is_empty());
        let id = DeviceId::new();
        let device = DeviceInfo {
            id,
            model: DeviceModel::Cdj3000,
            ip: "192.0.2.2".parse().unwrap(),
            mac: [0; 6],
            player_number: Some(1),
            device_name: "Fixture".into(),
            firmware_version: String::new(),
            connected: true,
            last_seen: Timestamp::now(),
            first_seen: Timestamp::now(),
        };
        apply(
            &SystemEvent::DeviceConnected(device),
            &devices,
            &decks,
            &timing,
        );
        apply(&update("192.0.2.4"), &devices, &decks, &timing);
        assert!(decks.is_empty());
        apply(&update("192.0.2.2"), &devices, &decks, &timing);
        assert_eq!(decks.get(&1).unwrap().position_seconds, 12.25);
        decks.clear();
        let id = DeviceId::new();
        let mut duplicate = devices.iter().next().unwrap().value().clone();
        duplicate.id = id;
        duplicate.ip = "192.0.2.3".parse().unwrap();
        apply(
            &SystemEvent::DeviceConnected(duplicate),
            &devices,
            &decks,
            &timing,
        );
        apply(&update("192.0.2.2"), &devices, &decks, &timing);
        assert!(decks.is_empty());
    }

    #[tokio::test]
    async fn lagged_bridge_invalidates_preexisting_deck_state() {
        let bus = EventBus::new(2);
        let decks = Arc::new(DashMap::new());
        decks.insert(1, blank_deck(1));
        spawn(
            bus.clone(),
            Arc::default(),
            decks.clone(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
        );
        for _ in 0..32 {
            bus.publish(SystemEvent::ServiceReady {
                name: "test".into(),
            });
        }
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while decks.contains_key(&1) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(bus.skipped_deliveries() > 0);
    }
}

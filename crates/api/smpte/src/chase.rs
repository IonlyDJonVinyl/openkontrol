use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

use openkontrol_event_bus::Subscription;
use openkontrol_types::{events::SystemEvent, DeviceId};
use parking_lot::Mutex;

use crate::FrameRate;

const MAX_AGE: Duration = Duration::from_millis(250);
const TRANSPORT_MAX_AGE: Duration = Duration::from_secs(2);

pub struct ChaseSource {
    pub deck: u8,
    pub native: bool,
    state: Mutex<SourceState>,
}

#[derive(Default)]
struct SourceState {
    devices: HashMap<DeviceId, IpAddr>,
    transport: Option<(f64, Instant)>,
    sample: Option<(f64, Instant)>,
}

impl SourceState {
    fn clear_transport(&mut self) {
        self.transport = None;
        self.sample = None;
    }

    fn confirms(&self, source: Option<IpAddr>) -> bool {
        self.devices.len() == 1
            && self.devices.values().copied().next() == source
            && source.is_some()
    }
}

impl ChaseSource {
    pub fn new(deck: u8, native: bool) -> Self {
        Self {
            deck,
            native,
            state: Mutex::default(),
        }
    }

    pub async fn listen(&self, mut events: Subscription) {
        loop {
            match events.recv().await {
                Ok(event) => self.observe(event, Instant::now()),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    *self.state.lock() = SourceState::default();
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    *self.state.lock() = SourceState::default();
                    break;
                }
            }
        }
    }

    pub fn clear(&self) {
        *self.state.lock() = SourceState::default();
    }

    pub fn observe(&self, event: SystemEvent, now: Instant) {
        let mut state = self.state.lock();
        if state
            .transport
            .is_some_and(|(_, status)| now.saturating_duration_since(status) > TRANSPORT_MAX_AGE)
        {
            state.clear_transport();
        }
        match event {
            SystemEvent::DeviceConnected(device) | SystemEvent::DeviceUpdated(device) => {
                if device.player_number == Some(self.deck) && device.connected {
                    let address = IpAddr::V4(device.ip);
                    if state.devices.insert(device.id, address) != Some(address) {
                        state.clear_transport();
                    }
                } else if state.devices.remove(&device.id).is_some() {
                    state.clear_transport();
                }
            }
            SystemEvent::DeviceDisconnected(id) => {
                if state.devices.remove(&id).is_some() {
                    state.clear_transport();
                }
            }
            SystemEvent::DeckPlay(deck) if deck.player.0 == self.deck => {
                let speed = 1.0 + deck.pitch / 100.0;
                if deck.playing
                    && speed.is_finite()
                    && speed > 0.0
                    && state.confirms(deck.status_source)
                {
                    state.transport = Some((speed, now));
                } else {
                    state.clear_transport();
                }
            }
            SystemEvent::DeckPause(deck) | SystemEvent::DeckCue(deck)
                if deck.player.0 == self.deck =>
            {
                state.clear_transport();
            }
            SystemEvent::DeckOnAirObserved { player, source, .. }
                if player == self.deck && state.confirms(Some(source)) =>
            {
                if let Some((_, observed)) = &mut state.transport {
                    *observed = now;
                }
            }
            SystemEvent::DeckTrackLoaded { player, .. } if player == self.deck => {
                state.sample = None
            }
            SystemEvent::DeckPositionUpdate {
                player,
                position_seconds,
                source,
                native,
                ..
            } if native == self.native
                && player == self.deck
                && position_seconds.is_finite()
                && position_seconds >= 0.0
                && state.transport.is_some()
                && state.confirms(source) =>
            {
                state.sample = Some((position_seconds, now));
            }
            _ => {}
        }
    }

    pub fn recent_sample(&self, now: Instant) -> Option<(f64, f64, Instant)> {
        let state = self.state.try_lock()?;
        let (seconds, timestamp) = state.sample?;
        let (speed, status) = state.transport?;
        (now.checked_duration_since(timestamp)? <= MAX_AGE
            && now.checked_duration_since(status)? <= TRANSPORT_MAX_AGE)
            .then_some((seconds, speed, timestamp))
    }

    pub fn frame_at(&self, now: Instant, rate: FrameRate) -> Option<u64> {
        let (seconds, speed, timestamp) = self.recent_sample(now)?;
        Some(
            ((seconds + now.duration_since(timestamp).as_secs_f64() * speed) * rate.real_fps())
                as u64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openkontrol_types::{
        deck::DeckState,
        device::{DeviceInfo, DeviceModel},
        PlayerId, Timestamp,
    };

    #[test]
    fn chase_requires_transport_and_fresh_position_and_reacquires_after_seek() {
        let now = Instant::now();
        let source = ChaseSource::new(2, false);
        let address = "192.0.2.2".parse().unwrap();
        let id = DeviceId::new();
        source.observe(
            SystemEvent::DeviceConnected(DeviceInfo {
                id,
                ip: address,
                mac: [0; 6],
                model: DeviceModel::Cdj3000,
                player_number: Some(2),
                connected: true,
                device_name: "Test deck".into(),
                firmware_version: String::new(),
                last_seen: Timestamp::now(),
                first_seen: Timestamp::now(),
            }),
            now,
        );
        let position = |player, position_seconds| SystemEvent::DeckPositionUpdate {
            player,
            position_seconds,
            source: Some(IpAddr::V4(address)),
            native: false,
            details: None,
        };
        let playing = DeckState {
            player: PlayerId(2),
            playing: true,
            status_source: Some(IpAddr::V4(address)),
            ..DeckState::default()
        };
        source.observe(position(2, 7.0), now);
        assert_eq!(source.frame_at(now, FrameRate::Fps25), None);
        source.observe(SystemEvent::DeckPlay(playing.clone()), now);
        source.observe(position(1, 7.0), now);
        source.observe(
            SystemEvent::DeckPositionUpdate {
                player: 2,
                position_seconds: 9.0,
                source: Some("192.0.2.3".parse().unwrap()),
                native: false,
                details: None,
            },
            now,
        );
        assert_eq!(source.frame_at(now, FrameRate::Fps25), None);
        source.observe(position(2, 8.0), now);
        assert_eq!(source.frame_at(now, FrameRate::Fps25), Some(200));
        assert_eq!(
            source.frame_at(now + MAX_AGE + Duration::from_millis(1), FrameRate::Fps25),
            None
        );
        source.observe(position(2, 4.0), now);
        assert_eq!(source.frame_at(now, FrameRate::Fps25), Some(100));
        let deadline = now + TRANSPORT_MAX_AGE;
        source.observe(position(2, 4.0), deadline);
        assert_eq!(source.frame_at(deadline, FrameRate::Fps25), Some(100));
        let late = deadline + Duration::from_millis(1);
        assert_eq!(source.frame_at(late, FrameRate::Fps25), None);
        source.observe(
            SystemEvent::DeckOnAirObserved {
                player: 2,
                source: IpAddr::V4(address),
                on_air: true,
            },
            late,
        );
        source.observe(position(2, 4.0), late);
        assert_eq!(source.frame_at(late, FrameRate::Fps25), None);

        source.observe(SystemEvent::DeckPlay(playing.clone()), late);
        let refreshed = late + Duration::from_secs(1);
        source.observe(
            SystemEvent::DeckOnAirObserved {
                player: 2,
                source: IpAddr::V4(address),
                on_air: false,
            },
            refreshed,
        );
        let resumed = refreshed + Duration::from_millis(1500);
        source.observe(position(2, 4.0), resumed);
        assert_eq!(source.frame_at(resumed, FrameRate::Fps25), Some(100));
        source.observe(SystemEvent::DeckPause(playing), resumed);
        assert_eq!(source.frame_at(resumed, FrameRate::Fps25), None);
    }
}

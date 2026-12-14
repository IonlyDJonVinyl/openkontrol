use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use dashmap::DashMap;
use parking_lot::RwLock;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{self, Duration};
use tracing::{debug, info};

use openkontrol_event_bus::EventBus;
use openkontrol_types::beat::BeatEvent;
use openkontrol_types::events::SystemEvent;
use openkontrol_types::timing::TimingState;

const SMOOTHING_WINDOW: usize = 8;
/// Phase is published at ~30 Hz so the UI can render a smooth beat indicator
/// without estimating timing itself. The audio/show outputs never read this -
/// they stay inside the engine.
const EMIT_INTERVAL_MS: u64 = 33;
const SOURCE_TIMEOUT: Duration = Duration::from_secs(2);

pub struct TimingEngine {
    event_bus: EventBus,
    players: Arc<DashMap<u8, PlayerTiming>>,
    master_clock: Arc<RwLock<MasterClock>>,
}

struct PlayerTiming {
    /// Latest BPM reported by the player.
    bpm: f64,
    /// BPM averaged over measured beat intervals.
    smoothed_bpm: f64,
    beat: u32,
    bar: u32,
    phase: f64,
    playing: bool,
    last_beat_time: Instant,
    last_signal: Instant,
    beat_intervals: VecDeque<f64>,
    /// True once the player has produced any state at all.
    tracked: bool,
}

struct MasterClock {
    start_time: Instant,
    elapsed: f64,
}

impl PlayerTiming {
    fn new(bpm: f64) -> Self {
        Self {
            bpm,
            smoothed_bpm: bpm,
            beat: 1,
            bar: 1,
            phase: 0.0,
            playing: false,
            last_beat_time: Instant::now(),
            last_signal: Instant::now(),
            beat_intervals: VecDeque::with_capacity(SMOOTHING_WINDOW),
            tracked: false,
        }
    }

    fn snapshot(&self, player: u8, clock_time: f64) -> TimingState {
        TimingState {
            player,
            // The player's reported BPM is authoritative. Measured beat
            // intervals are used for drift detection, not for replacing the
            // tempo an operator reads off the CDJ.
            current_bpm: if self.bpm > 0.0 {
                self.bpm
            } else {
                self.smoothed_bpm
            },
            current_beat: self.beat,
            current_bar: self.bar,
            current_phase: self.phase.clamp(0.0, 1.0),
            master_clock_time: clock_time,
            packet_smoothing_active: self.beat_intervals.len() > 1,
            drift_correction_active: (self.bpm - self.smoothed_bpm).abs() > 0.1,
        }
    }
}

impl TimingEngine {
    pub fn new(event_bus: EventBus) -> Self {
        Self {
            event_bus,
            players: Arc::new(DashMap::new()),
            master_clock: Arc::new(RwLock::new(MasterClock {
                start_time: Instant::now(),
                elapsed: 0.0,
            })),
        }
    }

    /// Subscribes to deck/beat events and publishes a phase-correct
    /// `TimingUpdate` at ~30 Hz for every playing player.
    pub async fn start(&self) {
        info!("Timing engine starting");
        let players = self.players.clone();
        let event_bus = self.event_bus.clone();
        let master_clock = self.master_clock.clone();
        let mut rx = event_bus.subscribe("*");

        tokio::spawn(async move {
            let mut devices = HashMap::new();
            let mut ticker = time::interval(Duration::from_millis(EMIT_INTERVAL_MS));
            ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    event = rx.recv() => {
                        match event {
                            Ok(SystemEvent::DeviceConnected(device) | SystemEvent::DeviceUpdated(device)) => {
                                if let Some(player) = device.player_number.filter(|_| device.connected) {
                                    if let Some(previous) = devices.insert(device.id, player) {
                                        if previous != player {
                                            players.remove(&previous);
                                        }
                                    }
                                } else if let Some(player) = devices.remove(&device.id) {
                                    players.remove(&player);
                                }
                            }
                            Ok(SystemEvent::DeviceDisconnected(id)) => {
                                if let Some(player) = devices.remove(&id) {
                                    players.remove(&player);
                                }
                            }
                            Ok(SystemEvent::DeckOnAirObserved { player, .. }) => {
                                if let Some(mut timing) = players.get_mut(&player) {
                                    timing.last_signal = Instant::now();
                                }
                            }
                            Ok(SystemEvent::DeckPlay(deck)) | Ok(SystemEvent::DeckPause(deck)) => {
                                let player = deck.player.0;
                                {
                                    let mut entry = players
                                        .entry(player)
                                        .or_insert_with(|| PlayerTiming::new(deck.bpm));
                                    let timing = entry.value_mut();
                                    timing.last_signal = Instant::now();
                                    timing.tracked = true;
                                    timing.playing = deck.playing;
                                    if deck.bpm > 0.0 {
                                        timing.bpm = deck.bpm;
                                        if timing.smoothed_bpm <= 0.0 {
                                            timing.smoothed_bpm = deck.bpm;
                                        }
                                    }
                                    if deck.beat > 0 {
                                        timing.beat = deck.beat;
                                        timing.bar = deck.bar.max(1);
                                    }
                                }
                                let clock = master_clock.read().elapsed;
                                if let Some(state) = players
                                    .get(&player)
                                    .map(|t| t.snapshot(player, clock))
                                {
                                    event_bus.publish(SystemEvent::TimingUpdate(state));
                                }
                            }
                            Ok(SystemEvent::BeatEvent(BeatEvent::Tick { player, beat, bar })) if (1..=4).contains(&beat) => {
                                let now = Instant::now();
                                {
                                    let mut entry = players
                                        .entry(player)
                                        .or_insert_with(|| PlayerTiming::new(0.0));
                                    let timing = entry.value_mut();
                                    let interval = now
                                        .duration_since(timing.last_beat_time)
                                        .as_secs_f64();
                                    timing.last_beat_time = now;
                                    timing.last_signal = now;
                                    timing.beat = beat.max(1);
                                    timing.bar = bar.max(1);
                                    timing.phase = 0.0;
                                    timing.tracked = true;
                                    if (0.1..5.0).contains(&interval) && timing.bpm > 0.0 {
                                        timing.beat_intervals.push_back(interval);
                                        if timing.beat_intervals.len() > SMOOTHING_WINDOW {
                                            timing.beat_intervals.pop_front();
                                        }
                                        let avg: f64 = timing.beat_intervals.iter().sum::<f64>()
                                            / timing.beat_intervals.len() as f64;
                                        if avg > 0.0 {
                                            timing.smoothed_bpm = 60.0 / avg;
                                        }
                                    }
                                }
                                let clock = master_clock.read().elapsed;
                                if let Some(state) = players
                                    .get(&player)
                                    .map(|t| t.snapshot(player, clock))
                                {
                                    event_bus.publish(SystemEvent::TimingUpdate(state));
                                }
                            }
                            Ok(_) => {}
                            Err(RecvError::Lagged(n)) => {
                                debug!("timing engine lagged by {n} events");
                                players.clear();
                            }
                            Err(RecvError::Closed) => break,
                        }
                    }
                    _ = ticker.tick() => {
                        let clock = {
                            let mut master = master_clock.write();
                            master.elapsed = master.start_time.elapsed().as_secs_f64();
                            master.elapsed
                        };

                        // Collect first, publish after the DashMap guards are
                        // dropped: publishing while holding a shard guard can
                        // deadlock if a subscriber re-reads the same map.
                        let mut snapshots = Vec::new();
                        for mut entry in players.iter_mut() {
                            let player = *entry.key();
                            let timing = entry.value_mut();
                            if timing.last_signal.elapsed() > SOURCE_TIMEOUT {
                                timing.playing = false;
                                continue;
                            }
                            if timing.playing && timing.bpm > 0.0 {
                                let beat_duration = 60.0 / timing.bpm.max(1.0);
                                let since_beat =
                                    timing.last_beat_time.elapsed().as_secs_f64();
                                timing.phase = (since_beat / beat_duration).rem_euclid(1.0);
                            }
                            if timing.playing && timing.tracked {
                                snapshots.push(timing.snapshot(player, clock));
                            }
                        }
                        for state in snapshots {
                            event_bus.publish(SystemEvent::TimingUpdate(state));
                        }
                    }
                }
            }
        });
    }

    /// Direct update, used by unit tests and by callers that already have a
    /// beat/phase pair. Runtime events drive the engine through `start()`.
    pub fn update_beat(&self, player: u8, bpm: f64, phase: f64) {
        {
            let mut entry = self
                .players
                .entry(player)
                .or_insert_with(|| PlayerTiming::new(bpm));
            let timing = entry.value_mut();
            timing.bpm = bpm;
            timing.phase = phase;
            timing.playing = bpm > 0.0;
            timing.tracked = true;
            let now = Instant::now();
            let interval = now.duration_since(timing.last_beat_time).as_secs_f64();
            if interval > 0.01 && bpm > 0.0 {
                timing.beat_intervals.push_back(60.0 / bpm);
                if timing.beat_intervals.len() > SMOOTHING_WINDOW {
                    timing.beat_intervals.pop_front();
                }
                let avg: f64 =
                    timing.beat_intervals.iter().sum::<f64>() / timing.beat_intervals.len() as f64;
                if avg > 0.0 {
                    timing.smoothed_bpm = 60.0 / avg;
                }
                timing.last_beat_time = now;
            } else if timing.smoothed_bpm <= 0.0 {
                timing.smoothed_bpm = bpm;
            }
        }
        self.emit_state(player);
    }

    pub fn get_state(&self, player: u8) -> Option<TimingState> {
        let clock = self.master_clock.read().elapsed;
        self.players.get(&player).map(|t| t.snapshot(player, clock))
    }

    fn emit_state(&self, player: u8) {
        if let Some(state) = self.get_state(player) {
            self.event_bus.publish(SystemEvent::TimingUpdate(state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;

    #[tokio::test]
    async fn disconnect_removes_internal_timing_source() {
        use openkontrol_types::{
            deck::DeckState,
            device::{DeviceInfo, DeviceModel},
            DeviceId, Timestamp,
        };

        let bus = EventBus::default();
        let engine = TimingEngine::new(bus.clone());
        engine.start().await;
        let mut timing_events = bus.subscribe("timing.update");
        let id = DeviceId::new();
        bus.publish(SystemEvent::DeviceConnected(DeviceInfo {
            id,
            ip: "192.0.2.2".parse().unwrap(),
            mac: [0; 6],
            model: DeviceModel::Cdj3000,
            player_number: Some(1),
            connected: true,
            device_name: "Test deck".into(),
            firmware_version: String::new(),
            last_seen: Timestamp::now(),
            first_seen: Timestamp::now(),
        }));
        bus.publish(SystemEvent::DeckPlay(DeckState {
            playing: true,
            bpm: 128.0,
            ..DeckState::default()
        }));
        let _ = tokio::time::timeout(Duration::from_secs(1), timing_events.recv())
            .await
            .unwrap()
            .unwrap();
        bus.publish(SystemEvent::DeviceDisconnected(id));
        tokio::time::timeout(Duration::from_secs(1), async {
            while engine.players.contains_key(&1) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn unknown_player_has_no_state() {
        let engine = TimingEngine::new(EventBus::new(16));
        assert!(engine.get_state(7).is_none());
    }

    #[test]
    fn update_beat_creates_player_state() {
        let engine = TimingEngine::new(EventBus::new(16));
        engine.update_beat(1, 128.0, 0.5);
        let s = engine.get_state(1).expect("state exists after update");
        assert_eq!(s.player, 1);
        assert_eq!(s.current_beat, 1);
        assert!((s.current_phase - 0.5).abs() < 1e-9);
        assert!((s.current_bpm - 128.0).abs() < 1e-9);
        assert!(!s.packet_smoothing_active);
    }

    #[test]
    fn bpm_smoothing_averages_reported_intervals() {
        let engine = TimingEngine::new(EventBus::new(16));
        engine.update_beat(2, 120.0, 0.0);
        // beats must be >10ms apart to register as smoothing samples
        sleep(Duration::from_millis(20));
        engine.update_beat(2, 120.0, 0.25);
        sleep(Duration::from_millis(20));
        engine.update_beat(2, 130.0, 0.5);
        let s = engine.get_state(2).unwrap();
        assert!(s.packet_smoothing_active);
        // The displayed tempo is the player's latest report, not a measured
        // interval average; drift tracking is separate.
        assert!((s.current_bpm - 130.0).abs() < 1e-9);
        assert!(s.drift_correction_active);
    }
}

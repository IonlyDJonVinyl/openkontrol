//! Real CDJ status packet listener (port 50002).
//!
//! To receive these, something must first announce itself as a "virtual CDJ"
//! by sending keep-alive packets on port 50000 (see `parse_pioneer_packet` in
//! lib.rs) - once a real player sees that announcement, it starts sending its
//! status directly to this port. This is the documented, minimal way to
//! observe a real Pro DJ Link network without implementing the full device-
//! number negotiation handshake.
//!
//! Packet layout confirmed against Deep Symmetry's "DJ Link Packet Analysis"
//! (the `dysentery` project), Section 4.2 "CDJ Status Packets" (Figure 11).
//! Field offsets below are exact hex offsets from that document. Packet
//! length varies by hardware generation (0xd0 non-nexus, 0xd4 nexus, 0x11c/
//! 0x124 nexus2, 0x200 CDJ-3000) but every field we read sits well inside the
//! smallest of those, so a single lower bound covers every generation:
//!
//! | offset      | size | field                                              |
//! |-------------|------|-----------------------------------------------------|
//! | 0-9         | 10   | magic "Qspt1WmJOL"                                  |
//! | 20 (0x14)   | 1    | subtype: 0x03 = CDJ status, 0x00 = mixer status     |
//! | 21 (0x15)   | 1    | device/player number                                |
//! | 27 (0x1b)   | 1    | activity flag: 0x00 idle, 0x01 playing/searching    |
//! | 141-143 (0x8d-0x8f) | 3 | current pitch adjustment (see `pitch_percent`) |
//! | 146-147 (0x92-0x93) | 2 | BPM, big-endian, ×100                        |
//! | 160-163 (0xa0-0xa3) | 4 | cumulative beat counter, big-endian, 0xffffffff = unknown |
//! | 166 (0xa6)  | 1    | beat within bar, cycles 1→2→3→4                     |
//!
//! We deliberately do not attempt to decode the `F` status-flags bitfield at
//! byte 0x89 (Play/Master/Sync/On-Air) - its exact bit assignment isn't
//! confirmed precisely enough to trust, and the activity flag at byte 0x1b
//! already gives us an unambiguous, documented play/idle signal.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use tokio::net::UdpSocket;
use tracing::info;

use openkontrol_event_bus::EventBus;
use openkontrol_types::beat::BeatEvent;
use openkontrol_types::cue::Uuid;
use openkontrol_types::deck::DeckState;
use openkontrol_types::dj_link::{MediaSlot, NativeDeckStatus, TrackReference, MEDIA_STATUS_AGE};
use openkontrol_types::events::SystemEvent;
use openkontrol_types::link_health::LinkHealth;
use openkontrol_types::PlayerId;

pub const STATUS_PORT: u16 = 50002;
const MIN_STATUS_LEN: usize = 0xa7; // through the beat-within-bar field
const PDJL_MAGIC: [u8; 10] = *b"Qspt1WmJOL";
const SUBTYPE_OFFSET: usize = 20;
const CDJ_STATUS_SUBTYPE: u8 = 0x03;
/// How many inter-arrival intervals to average jitter/rate over. ~2s of
/// history at a real player's ~5 packets/sec, so the readout settles quickly
/// but still smooths out one-off scheduling hiccups.
const HEALTH_WINDOW: usize = 32;

pub struct StatusListener {
    event_bus: EventBus,
    bind_address: String,
    port: u16,
    health: Arc<DashMap<u8, LinkHealth>>,
}

impl StatusListener {
    pub fn new(
        event_bus: EventBus,
        bind_address: String,
        health: Arc<DashMap<u8, LinkHealth>>,
    ) -> Self {
        Self {
            event_bus,
            bind_address,
            port: STATUS_PORT,
            health,
        }
    }

    pub async fn start(&self) -> Result<(), anyhow::Error> {
        let socket = UdpSocket::bind(format!("{}:{}", self.bind_address, self.port)).await?;
        info!(
            "Player status listener on {}:{}",
            self.bind_address, self.port
        );

        // Track the last bar/beat per player so we only emit a Tick on change,
        // rather than once per status packet (which repeats continuously).
        let mut last_tick: HashMap<u8, (u32, u32)> = Default::default();
        // Real players send ~5 status packets/sec, almost all repeating the
        // previous state. Publishing every packet produced a 100+ MB log and
        // woke every subscriber (UI included) for no new information.
        let mut last_observed: HashMap<u8, Instant> = HashMap::new();
        let mut last_published: HashMap<u8, PublishedStatus> = Default::default();
        let mut media = HashMap::<u8, ObservedMounts>::new();
        // Per-player packet arrival history, for the measured link health.
        let mut arrivals: HashMap<u8, (Instant, Vec<f64>)> = Default::default();
        let mut buf = vec![0u8; 512];

        loop {
            let (len, sender) = match socket.recv_from(&mut buf).await {
                Ok(v) => v,
                Err(error) => {
                    self.health.clear();
                    return Err(error.into());
                }
            };

            let Some(status) = parse_cdj_status(&buf[..len]) else {
                continue;
            };

            self.record_arrival(&mut arrivals, status.player);

            let deck = DeckState {
                player: PlayerId(status.player),
                playing: status.playing,
                position_seconds: 0.0, // not present in this packet on real hardware
                bpm: status.bpm,
                pitch: status.pitch,
                beat: status.beat_in_bar,
                bar: status.bar,
                track_loaded: status.track_loaded,
                master: status.master,
                sync: status.sync,
                on_air: status.on_air,
                status_source: Some(sender.ip()),
                ..Default::default()
            };

            let published = PublishedStatus {
                playing: status.playing,
                bpm_cent: (status.bpm * 100.0).round() as i64,
                pitch_cent: (status.pitch * 100.0).round() as i64,
                beat: status.beat_in_bar,
                bar: status.bar,
                track_loaded: status.track_loaded,
                master: status.master,
                sync: status.sync,
                on_air: status.on_air,
                status_source: Some(sender.ip()),
            };
            let changed = last_published.get(&status.player) != Some(&published);
            let now = Instant::now();
            if changed
                || last_observed.get(&status.player).is_none_or(|previous| {
                    now.duration_since(*previous) >= Duration::from_millis(500)
                })
            {
                self.event_bus.publish(SystemEvent::DeckOnAirObserved {
                    player: status.player,
                    on_air: status.on_air,
                    source: sender.ip(),
                });
                last_observed.insert(status.player, now);
            }
            if changed {
                self.event_bus.publish(if status.playing {
                    SystemEvent::DeckPlay(deck)
                } else {
                    SystemEvent::DeckPause(deck)
                });
                last_published.insert(status.player, published);
            }
            if let Some(native) = status.native {
                let observed =
                    media
                        .entry(status.player)
                        .or_default()
                        .observe(sender.ip(), native, now);
                self.event_bus.publish(SystemEvent::NativeDeckObserved {
                    player: status.player,
                    source: sender.ip(),
                    status: observed,
                });
            }

            let beat_changed = last_tick.insert(status.player, (status.bar, status.beat_in_bar))
                != Some((status.bar, status.beat_in_bar));
            if beat_changed && status.playing && status.beat_in_bar != 0 && status.bar != 0 {
                self.event_bus
                    .publish(SystemEvent::BeatEvent(BeatEvent::Tick {
                        player: status.player,
                        beat: status.beat_in_bar,
                        bar: status.bar,
                    }));
                if status.beat_in_bar == 1 {
                    self.event_bus
                        .publish(SystemEvent::BeatEvent(BeatEvent::BarStart {
                            player: status.player,
                            bar: status.bar,
                        }));
                }
            }
        }
    }
}

impl StatusListener {
    /// Folds one packet arrival into the per-player timing history and
    /// republishes the derived health figures. Jitter is the standard
    /// deviation of inter-arrival intervals; rate is 1/mean interval.
    fn record_arrival(&self, arrivals: &mut HashMap<u8, (Instant, Vec<f64>)>, player: u8) {
        let now = Instant::now();
        let entry = arrivals.entry(player).or_insert_with(|| (now, Vec::new()));
        let delta_ms = now.duration_since(entry.0).as_secs_f64() * 1000.0;
        entry.0 = now;

        // The very first packet has no previous arrival to measure against.
        if delta_ms > 0.0 {
            entry.1.push(delta_ms);
            if entry.1.len() > HEALTH_WINDOW {
                entry.1.remove(0);
            }
        }

        let samples = &entry.1;
        let (packets_per_sec, jitter_ms) = if samples.len() >= 2 {
            let mean = samples.iter().sum::<f64>() / samples.len() as f64;
            let variance =
                samples.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / samples.len() as f64;
            let rate = if mean > 0.0 { 1000.0 / mean } else { 0.0 };
            (rate, variance.sqrt())
        } else {
            (0.0, 0.0)
        };

        self.health.insert(
            player,
            LinkHealth {
                packets_per_sec,
                jitter_ms,
                last_packet_age_ms: 0,
            },
        );
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PublishedStatus {
    playing: bool,
    bpm_cent: i64,
    pitch_cent: i64,
    beat: u32,
    bar: u32,
    track_loaded: bool,
    master: bool,
    sync: bool,
    on_air: bool,
    status_source: Option<std::net::IpAddr>,
}

pub struct CdjStatus {
    pub player: u8,
    pub playing: bool,
    pub bpm: f64,
    /// Pitch adjustment as a percentage (0.0 = no adjustment, -8.0 = -8%).
    pub pitch: f64,
    pub beat_in_bar: u32,
    pub bar: u32,
    pub track_loaded: bool,
    pub master: bool,
    pub sync: bool,
    pub on_air: bool,
    pub(crate) native: Option<NativeStatusFields>,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub(crate) struct NativeStatusFields {
    usb_mounted: bool,
    sd_mounted: bool,
    track: Option<TrackReference>,
    cue_playback: bool,
    normal_playback: bool,
    beat: u32,
    bar: u32,
    beat_in_bar: u8,
    pitch_multiplier: u32,
}

#[derive(Default)]
struct ObservedMounts {
    seen: Option<(IpAddr, Instant)>,
    usb: Option<Uuid>,
    sd: Option<Uuid>,
}

impl ObservedMounts {
    fn observe(
        &mut self,
        source: IpAddr,
        fields: NativeStatusFields,
        now: Instant,
    ) -> NativeDeckStatus {
        if self.seen.is_none_or(|(last_source, at)| {
            last_source != source || now.saturating_duration_since(at) > MEDIA_STATUS_AGE
        }) {
            self.usb = None;
            self.sd = None;
        }
        self.seen = Some((source, now));
        self.usb = fields
            .usb_mounted
            .then(|| self.usb.unwrap_or_else(Uuid::new_v4));
        self.sd = fields
            .sd_mounted
            .then(|| self.sd.unwrap_or_else(Uuid::new_v4));
        NativeDeckStatus {
            usb_mount: self.usb,
            sd_mount: self.sd,
            track: fields.track,
            cue_playback: fields.cue_playback,
            normal_playback: fields.normal_playback,
            beat: fields.beat,
            bar: fields.bar,
            beat_in_bar: fields.beat_in_bar,
            pitch_multiplier: fields.pitch_multiplier,
        }
    }
}

/// Effective pitch adjustment as a fraction (0.0 = no change), decoded from the
/// three-byte fixed-point value at `Pitch1` per the documented formula:
/// `(byte[1]*10000 + byte[2]*100 + byte[3]) - 100000) / 100000`.
fn pitch_fraction(b1: u8, b2: u8, b3: u8) -> f64 {
    let raw = b1 as i64 * 10000 + b2 as i64 * 100 + b3 as i64;
    (raw - 100_000) as f64 / 100_000.0
}

pub(crate) fn parse_cdj_status(data: &[u8]) -> Option<CdjStatus> {
    if data.len() < MIN_STATUS_LEN || data[0..10] != PDJL_MAGIC {
        return None;
    }
    let flags = if data[10] == 0x0a && data.len() == 0xd0 && data[0x21] != 0 {
        0
    } else {
        data[0x89]
    };
    let native = data[10] == 0x0a && data.len() >= 0xd0 && (1..=6).contains(&data[0x21]);
    let simulator = data[SUBTYPE_OFFSET] == CDJ_STATUS_SUBTYPE && data[0x21] == 0;
    let (player, playing, pitch) = if native {
        let raw = u32::from_be_bytes([0, data[0x8d], data[0x8e], data[0x8f]]);
        (
            data[0x21],
            if data.len() < 0xd4 {
                matches!(data[0x7b], 3 | 4)
            } else {
                flags & 0x40 != 0
            },
            raw as f64 / 1_048_576.0 - 1.0,
        )
    } else if simulator && (1..=6).contains(&data[21]) {
        (
            data[21],
            data[27] == 1,
            pitch_fraction(data[0x8d], data[0x8e], data[0x8f]),
        )
    } else {
        return None;
    };
    let master = flags & 0x20 != 0;
    let sync = flags & 0x10 != 0;
    let on_air = flags & 0x08 != 0;

    let raw_bpm = u16::from_be_bytes([data[0x92], data[0x93]]) as f64 / 100.0;
    let bpm = if raw_bpm >= 655.34 {
        0.0 // 0xffff sentinel: no track loaded
    } else {
        raw_bpm * (1.0 + pitch)
    };

    let beat_counter = u32::from_be_bytes([data[0xa0], data[0xa1], data[0xa2], data[0xa3]]);
    let beat_in_bar = match data[0xa6] {
        beat @ 1..=4 => u32::from(beat),
        _ => 0,
    };
    let bar = if beat_counter == 0xffff_ffff || beat_counter == 0 {
        0
    } else {
        (beat_counter - 1) / 4 + 1
    };
    // https://djl-analysis.deepsymmetry.org/djl-analysis/vcdj.html
    // Only the documented USB/SD rekordbox sources have a usable local
    // mount status here. Streaming indices and raw file IDs are unrelated.
    let native_fields =
        (native && data[0x21] == data[0x24] && (3..=6).contains(&data[0x20])).then(|| {
            let record = u32::from_be_bytes(data[0x2c..0x30].try_into().unwrap());
            let track = match data[0x29] {
                2 => Some(MediaSlot::Sd),
                3 => Some(MediaSlot::Usb),
                _ => None,
            }
            .filter(|_| {
                (1..=6).contains(&data[0x28])
                    && data[0x2a] == 1
                    && !matches!(record, 0 | u32::MAX)
                    && !matches!(data[0x7b], 0 | 2)
                    && data[0xba] == 0
            })
            .map(|slot| TrackReference {
                source_player: data[0x28],
                slot,
                rekordbox_id: record,
            });
            let beat = if data.len() >= 0xd4 && bar > 0 {
                beat_counter
            } else {
                0
            };
            NativeStatusFields {
                usb_mounted: data[0x6f] == 0 && data[0xb8] == 0,
                sd_mounted: data[0x73] == 0 && data[0xb9] == 0,
                track,
                cue_playback: playing && matches!(data[0x7b], 3 | 4),
                normal_playback: playing && data[0x7b] == 3,
                beat,
                bar: if beat > 0 && (beat - 1) % 4 + 1 == beat_in_bar {
                    bar
                } else {
                    0
                },
                beat_in_bar: beat_in_bar as u8,
                pitch_multiplier: u32::from_be_bytes([0, data[0x8d], data[0x8e], data[0x8f]]),
            }
        });

    Some(CdjStatus {
        player,
        playing,
        bpm,
        pitch: pitch * 100.0, // fraction -> percent, as shown on the player
        beat_in_bar,
        bar,
        track_loaded: if native {
            data[0x7b] != 0
        } else {
            beat_counter != 0xffff_ffff
        },
        master,
        sync,
        on_air,
        native: native_fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic fixture for the existing decoder, not a hardware capture.
    fn status_packet() -> [u8; MIN_STATUS_LEN] {
        let mut packet = [0; MIN_STATUS_LEN];
        packet[..10].copy_from_slice(&PDJL_MAGIC);
        packet[SUBTYPE_OFFSET] = CDJ_STATUS_SUBTYPE;
        packet[21] = 2;
        packet[27] = 1;
        packet[0x89] = 0x38;
        packet[0x8d] = 10;
        packet[0x92..0x94].copy_from_slice(&12800_u16.to_be_bytes());
        packet[0xa0..0xa4].copy_from_slice(&5_u32.to_be_bytes());
        packet[0xa6] = 1;
        packet
    }

    #[test]
    fn older_status_uses_transport_state_without_inventing_master() {
        let mut bytes = [0; 0xd0];
        bytes[..10].copy_from_slice(&PDJL_MAGIC);
        bytes[10] = 0x0a;
        bytes[0x21] = 2;
        bytes[0x7b] = 4;
        bytes[0x89] = 0x20;
        let status = parse_cdj_status(&bytes).unwrap();
        assert!(status.playing);
        assert!(!status.master);
        bytes[0x7b] = 5;
        assert!(!parse_cdj_status(&bytes).unwrap().playing);
    }

    #[test]
    fn native_track_ref_uses_the_exporting_player_and_rejects_unproven_catalogs() {
        let mut bytes = [0; 0x200];
        bytes[..10].copy_from_slice(&PDJL_MAGIC);
        bytes[10] = 0x0a;
        bytes[0x20] = 3;
        bytes[0x21] = 2;
        bytes[0x24] = 2;
        bytes[0x28] = 5;
        bytes[0x29] = 3;
        bytes[0x2a] = 1;
        bytes[0x2c..0x30].copy_from_slice(&123_456_u32.to_be_bytes());
        bytes[0x6f] = 4;
        bytes[0x7b] = 3;
        bytes[0x89] = 0x40;
        bytes[0xa0..0xa4].copy_from_slice(&9_u32.to_be_bytes());
        bytes[0xa6] = 1;
        let fields = |bytes: &[u8]| parse_cdj_status(bytes).unwrap().native.unwrap();
        let status = fields(&bytes);
        assert_eq!(
            status.track,
            Some(TrackReference {
                source_player: 5,
                slot: MediaSlot::Usb,
                rekordbox_id: 123_456,
            })
        );
        assert!(!status.usb_mounted);
        assert!(status.cue_playback);
        assert_eq!((status.beat, status.bar), (9, 3));
        bytes[0xa6] = 2; // The player count and musical downbeat disagree.
        assert_eq!(fields(&bytes).bar, 0);
        bytes[0x7b] = 9; // Searching can still carry the previous reference.
        assert!(!fields(&bytes).cue_playback);
        bytes[0xba] = 1; // Emergency mode.
        assert!(fields(&bytes).track.is_none());
        bytes[0xba] = 0;
        bytes[0x29] = 4; // Laptop collection.
        assert!(fields(&bytes).track.is_none());
        bytes[0x29] = 2;
        bytes[0x2a] = 2; // Unanalysed file.
        assert!(fields(&bytes).track.is_none());
        assert!(parse_cdj_status(&status_packet()).unwrap().native.is_none());
    }

    #[test]
    fn mount_rotation_covers_eject_gap_and_source_change() {
        let now = Instant::now();
        let a = "192.0.2.2".parse().unwrap();
        let b = "192.0.2.3".parse().unwrap();
        let mut observed = ObservedMounts::default();
        let mut fields = NativeStatusFields {
            usb_mounted: true,
            sd_mounted: false,
            track: None,
            cue_playback: false,
            normal_playback: false,
            beat: 0,
            bar: 0,
            beat_in_bar: 0,
            pitch_multiplier: 0,
        };
        let first = observed.observe(a, fields, now).usb_mount;
        assert!(first.is_some());
        assert_eq!(
            observed
                .observe(a, fields, now + Duration::from_millis(200))
                .usb_mount,
            first
        );
        fields.usb_mounted = false;
        assert_eq!(
            observed
                .observe(a, fields, now + Duration::from_millis(201))
                .usb_mount,
            None
        );
        fields.usb_mounted = true;
        let second = observed
            .observe(a, fields, now + Duration::from_millis(202))
            .usb_mount;
        assert_ne!(second, first);
        let third = observed
            .observe(a, fields, now + Duration::from_secs(1))
            .usb_mount;
        assert_ne!(third, second);
        assert_ne!(
            observed
                .observe(b, fields, now + Duration::from_millis(1001))
                .usb_mount,
            third
        );
    }

    #[test]
    fn native_status_uses_binary_pitch_and_transport_flags() {
        let mut bytes = [0; 0x200];
        bytes[..10].copy_from_slice(&PDJL_MAGIC);
        bytes[10] = 0x0a;
        bytes[0x21] = 3;
        bytes[0x7b] = 3;
        bytes[0x89] = 0x60;
        bytes[0x8d..0x90].copy_from_slice(&[0x12, 0, 0]);
        bytes[0x92..0x94].copy_from_slice(&12800_u16.to_be_bytes());
        let status = parse_cdj_status(&bytes).unwrap();
        assert_eq!(status.player, 3);
        assert_eq!(status.bpm, 144.0);
        assert!(status.playing && status.master && status.track_loaded);
        bytes[0x89] = 0x20;
        assert!(!parse_cdj_status(&bytes).unwrap().playing);
    }

    #[test]
    fn decodes_supported_status_fields() {
        let status = parse_cdj_status(&status_packet()).unwrap();
        assert_eq!(status.player, 2);
        assert_eq!(status.bpm, 128.0);
        assert_eq!(status.pitch, 0.0);
        assert_eq!((status.beat_in_bar, status.bar), (1, 2));
        assert!(status.playing && status.master && status.sync && status.on_air);
    }

    #[test]
    fn rejects_truncated_packets_and_unrecognized_headers() {
        let mut packet = status_packet();
        for len in 0..packet.len() {
            assert!(parse_cdj_status(&packet[..len]).is_none());
        }
        packet[SUBTYPE_OFFSET] = 0xff;
        assert!(parse_cdj_status(&packet).is_none());
        packet[SUBTYPE_OFFSET] = CDJ_STATUS_SUBTYPE;
        packet[0] ^= 1;
        assert!(parse_cdj_status(&packet).is_none());
    }

    #[test]
    fn unknown_beat_is_not_displayed_as_a_valid_beat() {
        let mut packet = status_packet();
        for beat in [0, 5, 255] {
            packet[0xa6] = beat;
            assert_eq!(parse_cdj_status(&packet).unwrap().beat_in_bar, 0);
        }
    }
}

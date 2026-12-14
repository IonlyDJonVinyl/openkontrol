//! Optional, non-standard playhead-position listener (port 50005).
//!
//! Real Pro DJ Link status packets carry no elapsed-playback-time field at
//! all, so this isn't part of the real protocol - it only ever fires from the
//! CDJ Simulator, which tracks true position locally and reports it here at a
//! fast, lightweight cadence (just player + one f64, nothing else). Publishes
//! `SystemEvent::DeckPositionUpdate`, which the state bridge patches onto the
//! existing deck entry rather than replacing it - unlike a bare `DeckState`,
//! this can't clobber the bpm/beat/playing fields that came from the real
//! status packet a moment earlier.

use tokio::net::UdpSocket;
use tracing::info;

use openkontrol_event_bus::EventBus;
use openkontrol_types::dj_link::NativePositionDetails;
use openkontrol_types::events::SystemEvent;

pub const POSITION_EXT_PORT: u16 = 50005;
const MAGIC: [u8; 4] = *b"OKPS";
const PACKET_LEN: usize = 4 + 1 + 8;

pub struct PositionListener {
    event_bus: EventBus,
    bind_address: String,
    native: bool,
}

impl PositionListener {
    pub fn new(event_bus: EventBus, bind_address: String) -> Self {
        Self {
            event_bus,
            bind_address,
            native: false,
        }
    }

    pub fn native(mut self) -> Self {
        self.native = true;
        self
    }

    pub async fn start(&self) -> Result<(), anyhow::Error> {
        let port = if self.native {
            50001
        } else {
            POSITION_EXT_PORT
        };
        let socket = UdpSocket::bind(format!("{}:{}", self.bind_address, port)).await?;
        info!(port, "Position listener bound");

        let mut buf = vec![0u8; 512];
        loop {
            let (len, sender) = match socket.recv_from(&mut buf).await {
                Ok(v) => v,
                Err(error) => return Err(error.into()),
            };
            if self.native {
                if let Some((player, bpm, beat)) = parse_passive_beat(&buf[..len]) {
                    self.event_bus.publish(SystemEvent::PassiveBeat {
                        player,
                        bpm,
                        beat,
                        source: sender.ip(),
                    });
                    continue;
                }
            }
            let packet = if self.native {
                parse_native_position(&buf[..len])
            } else {
                parse_position(&buf[..len]).map(|(player, seconds)| (player, seconds, None))
            };
            let Some((player, position_seconds, details)) = packet else {
                continue;
            };
            self.event_bus.publish(SystemEvent::DeckPositionUpdate {
                player,
                position_seconds,
                source: Some(sender.ip()),
                native: self.native,
                details,
            });
        }
    }
}

pub(crate) fn parse_passive_beat(data: &[u8]) -> Option<(u8, f64, u8)> {
    if data.len() != 0x60 || !data.starts_with(b"Qspt1WmJOL") || data[10] != 0x28 {
        return None;
    }
    let player = data[0x21];
    let pitch = u32::from_be_bytes([0, data[0x55], data[0x56], data[0x57]]);
    let bpm = u16::from_be_bytes([data[0x5a], data[0x5b]]);
    if !(1..=6).contains(&player) || bpm == 0 || bpm == u16::MAX || pitch == 0 {
        return None;
    }
    let beat = data[0x5c];
    Some((
        player,
        f64::from(bpm) / 100.0 * f64::from(pitch) / 1_048_576.0,
        if (1..=4).contains(&beat) { beat } else { 0 },
    ))
}

pub(crate) fn parse_native_position(
    data: &[u8],
) -> Option<(u8, f64, Option<NativePositionDetails>)> {
    if data.len() != 0x3c || !data.starts_with(b"Qspt1WmJOL") || data[10] != 0x0b {
        return None;
    }
    let player = data[0x21];
    let millis = i32::from_be_bytes(data[0x28..0x2c].try_into().ok()?);
    if !(1..=6).contains(&player) || millis < 0 {
        return None;
    }
    // https://djl-analysis.deepsymmetry.org/djl-analysis/beats.html#absolute-position-packets
    let seconds = f64::from(millis) / 1000.0;
    let duration_seconds = u32::from_be_bytes(data[0x24..0x28].try_into().ok()?);
    let pitch = i32::from_be_bytes(data[0x2c..0x30].try_into().ok()?);
    let speed = 1.0 + f64::from(pitch) / 10_000.0;
    let has_duration = (1..86_400).contains(&duration_seconds);
    if has_duration && seconds >= f64::from(duration_seconds) + 1.0 {
        return None;
    }
    let details = (has_duration && (0.0..=3.0).contains(&speed)).then_some(NativePositionDetails {
        duration_seconds,
        speed,
    });
    Some((player, seconds, details))
}

pub(crate) fn parse_position(data: &[u8]) -> Option<(u8, f64)> {
    if data.len() != PACKET_LEN || !data.starts_with(&MAGIC) {
        return None;
    }
    let player = data[4];
    let seconds = f64::from_le_bytes(data[5..].try_into().ok()?);
    ((1..=6).contains(&player) && seconds.is_finite() && seconds >= 0.0)
        .then_some((player, seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_broadcast_tempo_without_inventing_transport() {
        let mut packet = [0; 0x60];
        packet[..10].copy_from_slice(b"Qspt1WmJOL");
        packet[10] = 0x28;
        packet[0x21] = 2;
        packet[0x55] = 0x10;
        packet[0x5a..0x5c].copy_from_slice(&12_800_u16.to_be_bytes());
        packet[0x5c] = 3;
        assert_eq!(parse_passive_beat(&packet), Some((2, 128.0, 3)));
        assert!(parse_native_position(&packet).is_none());
        packet[0x5a..0x5c].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(parse_passive_beat(&packet).is_none());
    }

    #[test]
    fn precise_position_validates_wire_type_length_and_timestamp() {
        let mut packet = [0; 0x3c];
        packet[..10].copy_from_slice(b"Qspt1WmJOL");
        packet[10] = 0x0b;
        packet[0x21] = 2;
        packet[0x24..0x28].copy_from_slice(&60_u32.to_be_bytes());
        packet[0x28..0x2c].copy_from_slice(&45_250_i32.to_be_bytes());
        packet[0x2c..0x30].copy_from_slice(&(-800_i32).to_be_bytes());
        let (player, seconds, details) = parse_native_position(&packet).unwrap();
        assert_eq!((player, seconds), (2, 45.25));
        let details = details.unwrap();
        assert_eq!(details.duration_seconds, 60);
        assert!((details.speed - 0.92).abs() < 1e-10);
        packet[0x24..0x28].copy_from_slice(&25_u32.to_be_bytes());
        assert!(parse_native_position(&packet).is_none());
        packet[0x24..0x28].fill(0);
        assert!(parse_native_position(&packet).unwrap().2.is_none());
        assert!(parse_native_position(&packet[..59]).is_none());
        packet[10] = 0x28;
        assert!(parse_native_position(&packet).is_none());
    }

    #[test]
    fn rejects_invalid_playhead_positions() {
        let mut packet = [0; PACKET_LEN];
        packet[..4].copy_from_slice(&MAGIC);
        packet[4] = 2;
        packet[5..].copy_from_slice(&42.5_f64.to_le_bytes());
        assert_eq!(parse_position(&packet), Some((2, 42.5)));
        assert_eq!(parse_position(&packet[..PACKET_LEN - 1]), None);
        for invalid in [f64::NAN, f64::INFINITY, -1.0] {
            packet[5..].copy_from_slice(&invalid.to_le_bytes());
            assert_eq!(parse_position(&packet), None);
        }
        packet[4] = 0;
        packet[5..].copy_from_slice(&42.5_f64.to_le_bytes());
        assert_eq!(parse_position(&packet), None);
    }
}

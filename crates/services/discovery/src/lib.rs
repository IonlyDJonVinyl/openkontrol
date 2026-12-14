pub mod link_status;
pub mod position_ext;
pub mod track_info_ext;

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use tokio::net::UdpSocket;
use tracing::info;
use uuid::Uuid;

use openkontrol_config::NetworkConfig;
use openkontrol_event_bus::EventBus;
use openkontrol_types::device::{DeviceInfo, DeviceModel};
use openkontrol_types::events::SystemEvent;
use openkontrol_types::{DeviceId, Timestamp};

/// Real devices send their announce/keep-alive packets as plain UDP broadcast
/// to port 50000, not to this multicast group - a socket bound to 0.0.0.0
/// already receives broadcast traffic for free. Joining the group is kept only
/// in case some device or `rekordbox` variant does use it; it's harmless
/// either way since it doesn't stop broadcast delivery.
#[allow(dead_code)]
const PRO_DJ_LINK_MULTICAST: &str = "239.255.60.60";

/// Fixed 10-byte signature that starts every Pro DJ Link packet, on every
/// port. Confirmed against Deep Symmetry's "DJ Link Packet Analysis" (the
/// `dysentery` project) - ASCII "Qspt1WmJOL".
const PDJL_MAGIC: [u8; 10] = *b"Qspt1WmJOL";

pub struct DiscoveryService {
    event_bus: EventBus,
    config: NetworkConfig,
    devices: Arc<DashMap<DeviceId, DeviceInfo>>,
    running: bool,
}

impl DiscoveryService {
    pub fn new(event_bus: EventBus, config: NetworkConfig) -> Self {
        Self {
            event_bus,
            config,
            devices: Arc::new(DashMap::new()),
            running: false,
        }
    }

    pub async fn start(&mut self) -> Result<(), anyhow::Error> {
        self.running = true;
        let bind_addr = format!(
            "{}:{}",
            self.config.bind_address, self.config.discovery_port
        );
        let socket = UdpSocket::bind(&bind_addr).await?;
        let mut memberships = std::collections::BTreeSet::new();
        refresh_memberships(&socket, &mut memberships, &self.config.bind_address);
        info!("Discovery service listening on {}", bind_addr);

        let devices = self.devices.clone();
        let event_bus = self.event_bus.clone();
        let timeout = self.config.heartbeat_timeout_ms;

        let socket_arc = Arc::new(socket);
        let mut buf = vec![0u8; 1024];

        let mut heartbeat = tokio::time::interval(Duration::from_millis(timeout.max(1)));
        let mut adapters = tokio::time::interval(Duration::from_secs(2));
        adapters.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                result = socket_arc.recv_from(&mut buf) => {
                    match result {
                        Ok((len, addr)) => {
                            let packet = &buf[..len];
                            if let Some(mut device) = parse_pioneer_packet(packet, addr.ip()) {
                                let id = device.id;
                                let existing = devices.get(&id).map(|d| d.clone());
                                let is_new = existing.is_none();
                                let was_disconnected = existing
                                    .as_ref()
                                    .map(|d| !d.connected)
                                    .unwrap_or(true);
                                // Keep the original sighting time; only last_seen advances.
                                if let Some(prev) = &existing {
                                    device.first_seen = prev.first_seen.clone();
                                }
                                devices.insert(id, device.clone());
                                if is_new || was_disconnected {
                                    event_bus.publish(SystemEvent::DeviceConnected(device.clone()));
                                    info!("Device connected: {} at {}", device.model, device.ip);
                                } else {
                                    event_bus.publish(SystemEvent::DeviceUpdated(device));
                                }
                            }
                        }
                        Err(error) => {
                            let disconnected: Vec<_> = devices.iter_mut()
                                .filter(|device| device.connected)
                                .map(|mut device| {
                                    device.connected = false;
                                    device.id
                                })
                                .collect();
                            for id in disconnected {
                                event_bus.publish(SystemEvent::DeviceDisconnected(id));
                            }
                            return Err(error.into());
                        }
                    }
                }
                _ = adapters.tick() => {
                    refresh_memberships(&socket_arc, &mut memberships, &self.config.bind_address);
                }
                _ = heartbeat.tick() => {
                    check_heartbeats(&devices, &event_bus, timeout);

                }
            }
        }
    }

    pub fn get_devices(&self) -> Vec<DeviceInfo> {
        self.devices.iter().map(|d| d.clone()).collect()
    }

    pub fn get_device(&self, id: &DeviceId) -> Option<DeviceInfo> {
        self.devices.get(id).map(|d| d.clone())
    }

    pub fn stop(&mut self) {
        self.running = false;
    }
}

#[derive(Debug, serde::Serialize)]
pub struct AdapterAddress {
    pub name: String,
    pub address: Ipv4Addr,
    pub link_local: bool,
}

pub fn ethernet_candidates() -> std::io::Result<Vec<AdapterAddress>> {
    let mut adapters: Vec<_> = if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|adapter| {
            let std::net::IpAddr::V4(address) = adapter.ip() else {
                return None;
            };
            (!address.is_loopback() && !address.is_unspecified()).then(|| AdapterAddress {
                name: adapter.name,
                address,
                link_local: address.is_link_local(),
            })
        })
        .collect();
    adapters.sort_unstable_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.address.cmp(&right.address))
    });
    adapters.dedup_by(|left, right| left.name == right.name && left.address == right.address);
    Ok(adapters)
}

fn membership_candidates(
    bind_address: &str,
    addresses: impl IntoIterator<Item = Ipv4Addr>,
) -> std::collections::BTreeSet<Ipv4Addr> {
    let wildcard = bind_address == "0.0.0.0";
    let fixed = bind_address.parse::<Ipv4Addr>().ok();
    addresses
        .into_iter()
        .filter(|address| wildcard || Some(*address) == fixed)
        .collect()
}

fn refresh_memberships(
    socket: &UdpSocket,
    joined: &mut std::collections::BTreeSet<Ipv4Addr>,
    bind_address: &str,
) {
    let Ok(adapters) = ethernet_candidates() else {
        return;
    };
    let desired = membership_candidates(
        bind_address,
        adapters.into_iter().map(|adapter| adapter.address),
    );
    let group = Ipv4Addr::new(239, 255, 60, 60);
    let removed: Vec<_> = joined.difference(&desired).copied().collect();
    for address in removed {
        let _ = socket.leave_multicast_v4(group, address);
        joined.remove(&address);
        tracing::debug!(%address, "Removed obsolete discovery multicast membership");
    }
    let added: Vec<_> = desired.difference(joined).copied().collect();
    for address in added {
        match socket.join_multicast_v4(group, address) {
            Ok(()) => {
                joined.insert(address);
                tracing::info!(%address, "Joined discovery multicast on adapter");
            }
            Err(error) => {
                tracing::debug!(%address, %error, "Discovery multicast unavailable on adapter")
            }
        }
    }
}

// Native keep-alive offsets match Beat Link DeviceAnnouncement. The
// 36-byte packet is retained for existing simulator firmware.
fn parse_pioneer_packet(data: &[u8], src_ip: std::net::IpAddr) -> Option<DeviceInfo> {
    let std::net::IpAddr::V4(ip) = src_ip else {
        return None;
    };
    if !data.starts_with(&PDJL_MAGIC) {
        return None;
    }
    let (name_bytes, player_num, mac_bytes, is_mixer) = match (data.len(), *data.get(10)?) {
        (0x36, 0x06) => (&data[0x0c..0x20], data[0x24], &data[0x26..0x2c], false),
        (36, 0x06 | 0x0a) => (&data[12..24], data[24], &data[26..32], data[25] == 0x02),
        _ => return None,
    };
    let name = String::from_utf8_lossy(name_bytes.split(|byte| *byte == 0).next()?)
        .trim()
        .to_owned();
    let mac: [u8; 6] = mac_bytes.try_into().ok()?;
    if mac == [0; 6] {
        return None;
    }
    let model = model_from_name(&name, is_mixer);

    // Identity must be stable across keepalives - a fresh UUID per packet would
    // register the same player as a new device several times a second and never
    // let the heartbeat timeout match it up again.
    let id = device_id_for(&mac);
    Some(DeviceInfo {
        id,
        model: model.clone(),
        ip,
        mac,
        player_number: (!matches!(
            model,
            DeviceModel::DjmA9
                | DeviceModel::Djm900Nxs2
                | DeviceModel::Djm750
                | DeviceModel::DjmV10
        ) && !is_mixer
            && (1..=6).contains(&player_num))
        .then_some(player_num),
        device_name: name,
        firmware_version: "unknown".to_string(),
        connected: true,
        last_seen: Timestamp::now(),
        first_seen: Timestamp::now(),
    })
}

/// The announce packet has no separate model code - only the self-reported
/// name string - so model is inferred from it. Falls back to a generic
/// CDJ/mixer classification (still useful and never wrong about the category)
/// when the name doesn't match a known product string.
fn model_from_name(name: &str, is_mixer: bool) -> DeviceModel {
    let upper = name.to_ascii_uppercase();
    match () {
        _ if upper.contains("CDJ-3000") => DeviceModel::Cdj3000,
        _ if upper.contains("CDJ-2000NXS2") || upper.contains("CDJ-2000NX2") => {
            DeviceModel::Cdj2000Nxs2
        }
        _ if upper.contains("CDJ-2000NXS") => DeviceModel::Cdj2000Nxs,
        _ if upper.contains("XDJ") => DeviceModel::Xdj,
        _ if upper.contains("DJM-A9") => DeviceModel::DjmA9,
        _ if upper.contains("DJM-900NXS2") => DeviceModel::Djm900Nxs2,
        _ if upper.contains("DJM-750") => DeviceModel::Djm750,
        _ if upper.contains("DJM-V10") => DeviceModel::DjmV10,
        _ if is_mixer => DeviceModel::Unknown(format!("Mixer ({name})")),
        _ => DeviceModel::Unknown(name.to_string()),
    }
}

/// Stable per-hardware id, derived from the device MAC so repeated keepalives
/// from the same player always resolve to the same `DeviceId`.
fn device_id_for(mac: &[u8; 6]) -> DeviceId {
    const NAMESPACE: Uuid = Uuid::from_bytes([
        0x6f, 0x70, 0x65, 0x6e, 0x6b, 0x6f, 0x6e, 0x74, 0x72, 0x6f, 0x6c, 0x64, 0x65, 0x76, 0x00,
        0x01,
    ]);
    DeviceId(Uuid::new_v5(&NAMESPACE, mac))
}

fn check_heartbeats(
    devices: &DashMap<DeviceId, DeviceInfo>,
    event_bus: &EventBus,
    timeout_ms: u64,
) {
    let now = chrono::Utc::now();
    let timeout = chrono::Duration::milliseconds(timeout_ms as i64);
    let mut to_remove = Vec::new();
    for item in devices.iter() {
        let elapsed = now - item.last_seen.0;
        if elapsed > timeout {
            to_remove.push(item.id);
        }
    }
    for id in to_remove {
        if let Some((_, device)) = devices.remove(&id) {
            event_bus.publish(SystemEvent::DeviceDisconnected(id));
            info!("Device disconnected: {} at {}", device.model, device.ip);
        }
    }
}

/// Backoff resets after a listener stayed open long enough to serve traffic.
#[derive(Debug)]
pub struct ListenerBackoff(std::time::Duration);

impl Default for ListenerBackoff {
    fn default() -> Self {
        Self(std::time::Duration::from_millis(500))
    }
}

impl ListenerBackoff {
    pub fn next_delay(&mut self, uptime: std::time::Duration) -> std::time::Duration {
        if uptime >= std::time::Duration::from_secs(10) {
            *self = Self::default();
        }
        let delay = self.0;
        self.0 = (delay * 2).min(std::time::Duration::from_secs(8));
        delay
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn native_announcement_uses_wire_offsets_and_observed_ip() {
        let mut bytes = [0; 0x36];
        bytes[..10].copy_from_slice(&PDJL_MAGIC);
        bytes[10] = 6;
        bytes[12..20].copy_from_slice(b"CDJ-3000");
        bytes[0x24] = 2;
        bytes[0x26..0x2c].copy_from_slice(&[2, 1, 2, 3, 4, 5]);
        let device = parse_pioneer_packet(&bytes, "192.0.2.2".parse().unwrap()).unwrap();
        assert_eq!(device.player_number, Some(2));
        assert_eq!(device.ip, Ipv4Addr::new(192, 0, 2, 2));
        assert_eq!(device.mac, [2, 1, 2, 3, 4, 5]);
        bytes[12..20].copy_from_slice(b"DJM-A9  ");
        let mixer = parse_pioneer_packet(&bytes, "192.0.2.3".parse().unwrap()).unwrap();
        assert_eq!(mixer.player_number, None);
    }

    #[test]
    fn wildcard_can_follow_a_replacement_but_fixed_binding_cannot() {
        let old = Ipv4Addr::new(169, 254, 1, 1);
        let new = Ipv4Addr::new(169, 254, 2, 2);
        assert_eq!(membership_candidates("0.0.0.0", [old, new]).len(), 2);
        assert_eq!(
            membership_candidates("0.0.0.0", [new])
                .into_iter()
                .collect::<Vec<_>>(),
            vec![new]
        );
        assert!(membership_candidates(&old.to_string(), [new]).is_empty());
    }

    #[tokio::test]
    async fn listener_can_bind_again_after_port_conflict() {
        let occupied = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = occupied.local_addr().unwrap();
        let mut config = openkontrol_config::AppConfig::default().network;
        config.bind_address = address.ip().to_string();
        config.discovery_port = address.port();
        let mut listener = DiscoveryService::new(EventBus::default(), config);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), listener.start())
                .await
                .unwrap()
                .is_err()
        );
        drop(occupied);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.start())
                .await
                .is_err()
        );
    }

    #[test]
    fn listener_backoff_is_bounded_and_resets_after_stability() {
        let mut backoff = ListenerBackoff::default();
        for milliseconds in [500, 1000, 2000, 4000, 8000, 8000] {
            assert_eq!(
                backoff.next_delay(Duration::ZERO),
                Duration::from_millis(milliseconds)
            );
        }
        assert_eq!(
            backoff.next_delay(Duration::from_secs(12)),
            Duration::from_millis(500)
        );
    }
}

/// Offline decoding only. Does not join DJ Link or publish to the live bus.
pub fn inspect_datagram(
    port: u16,
    sender: std::net::IpAddr,
    bytes: &[u8],
) -> Option<serde_json::Value> {
    match port {
        50000 => serde_json::to_value(parse_pioneer_packet(bytes, sender)?).ok(),
        50001 => {
            if let Some((deck, bpm, beat)) = position_ext::parse_passive_beat(bytes) {
                return Some(
                    serde_json::json!({"deck": deck, "bpm": bpm, "beat": beat, "kind": "passive_beat"}),
                );
            }
            let (deck, seconds, details) = position_ext::parse_native_position(bytes)?;
            let mut decoded = serde_json::json!({"deck": deck, "seconds": seconds});
            if let Some(details) = details {
                decoded["details"] = serde_json::to_value(details).ok()?;
            }
            Some(decoded)
        }
        50002 => {
            let status = link_status::parse_cdj_status(bytes)?;
            let mut decoded = serde_json::json!({
                "deck": status.player, "bpm": status.bpm, "pitch": status.pitch,
                "playing": status.playing, "master": status.master,
                "beat": status.beat_in_bar, "bar": status.bar, "on_air": status.on_air,
                "track_loaded": status.track_loaded,
            });
            if let Some(native) = status.native {
                decoded["native_track_status"] = serde_json::to_value(native).ok()?;
            }
            Some(decoded)
        }
        50004 => {
            let (deck, track) = track_info_ext::parse(bytes)?;
            Some(serde_json::json!({"deck": deck, "kind": "simulator_metadata", "track": track}))
        }
        50005 => {
            let (deck, seconds) = position_ext::parse_position(bytes)?;
            Some(
                serde_json::json!({"deck": deck, "kind": "simulator_position", "seconds": seconds}),
            )
        }
        _ => None,
    }
}

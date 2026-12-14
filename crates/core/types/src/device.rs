use crate::{DeviceId, Timestamp};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DeviceModel {
    Cdj3000,
    Cdj2000Nxs2,
    Cdj2000Nxs,
    Xdj,
    DjmA9,
    Djm900Nxs2,
    Djm750,
    DjmV10,
    AlphaTheta(String),
    Unknown(String),
}

impl std::fmt::Display for DeviceModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeviceModel::Cdj3000 => write!(f, "CDJ-3000"),
            DeviceModel::Cdj2000Nxs2 => write!(f, "CDJ-2000NXS2"),
            DeviceModel::Cdj2000Nxs => write!(f, "CDJ-2000NXS"),
            DeviceModel::Xdj => write!(f, "XDJ"),
            DeviceModel::DjmA9 => write!(f, "DJM-A9"),
            DeviceModel::Djm900Nxs2 => write!(f, "DJM-900NXS2"),
            DeviceModel::Djm750 => write!(f, "DJM-750"),
            DeviceModel::DjmV10 => write!(f, "DJM-V10"),
            DeviceModel::AlphaTheta(m) => write!(f, "AlphaTheta-{}", m),
            DeviceModel::Unknown(m) => write!(f, "Unknown-{}", m),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub model: DeviceModel,
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
    pub player_number: Option<u8>,
    pub device_name: String,
    pub firmware_version: String,
    pub connected: bool,
    pub last_seen: Timestamp,
    pub first_seen: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConnectionStatus {
    Connected,
    Disconnected,
    Unknown,
}

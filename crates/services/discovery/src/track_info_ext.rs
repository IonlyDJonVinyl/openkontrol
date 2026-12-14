//! Optional, non-standard track title/artist/waveform listener (port 50004).
//!
//! Real Pro DJ Link status packets carry none of this - track metadata on real
//! hardware requires the much larger dbserver/ANLZ query protocol, which isn't
//! implemented here. This channel exists purely so the CDJ Simulator (which
//! *does* have the actual audio file) can hand OpenKontrol a real title,
//! artist, and waveform to display while testing. Against real CDJs this map
//! simply never gets populated - GET /waveform/:player reports empty, which is
//! honest given there's no real data source for it in this codebase yet.
//!
//! Wire format (little-endian, variable length):
//!
//! | offset       | size | field                              |
//! |--------------|------|-------------------------------------|
//! | 0-3          | 4    | magic "OKTI"                        |
//! | 4            | 1    | player number                       |
//! | 5            | 1    | title length (bytes)                |
//! | 6..6+titlelen| N    | title (UTF-8)                       |
//! | next         | 1    | artist length (bytes)                |
//! | next..+len   | N    | artist (UTF-8)                      |
//! | next..+8     | 8    | duration in seconds (f64)            |
//! | next..+2     | 2    | peak count (u16)                     |
//! | next..+count | N    | peaks, one u8 (0-255) per bin         |
//! | next         | 1    | cue count (u8, optional)             |
//! | next..+8n    | 8n   | cue positions in seconds (f64 each)  |
//!
//! The cue block is optional: a sender that stops after the peaks parses fine
//! and simply reports no cues, so the two sides can be upgraded independently.

use std::sync::Arc;

use dashmap::DashMap;
use tokio::net::UdpSocket;
use tracing::info;

use openkontrol_event_bus::EventBus;
use openkontrol_types::events::SystemEvent;
use openkontrol_types::track::{TrackInfoExt, TrackMetadata};

pub const TRACK_INFO_EXT_PORT: u16 = 50004;
const MAGIC: [u8; 4] = *b"OKTI";

pub struct TrackInfoListener {
    bind_address: String,
    store: Arc<DashMap<u8, TrackInfoExt>>,
    event_bus: EventBus,
}

impl TrackInfoListener {
    pub fn new(
        bind_address: String,
        store: Arc<DashMap<u8, TrackInfoExt>>,
        event_bus: EventBus,
    ) -> Self {
        Self {
            bind_address,
            store,
            event_bus,
        }
    }

    pub async fn start(&self) -> Result<(), anyhow::Error> {
        let socket =
            UdpSocket::bind(format!("{}:{}", self.bind_address, TRACK_INFO_EXT_PORT)).await?;
        info!(
            "Track-info listener on {}:{}",
            self.bind_address, TRACK_INFO_EXT_PORT
        );

        let mut buf = vec![0u8; 2048];
        loop {
            let (len, addr) = match socket.recv_from(&mut buf).await {
                Ok(v) => v,
                Err(error) => return Err(error.into()),
            };
            if let Some((player, info)) = parse(&buf[..len]) {
                // The simulator repeats this packet at its announce cadence.
                // Only publish when the track actually changed, so the
                // metadata engine and the UI see one load, not a stream.
                let changed = self
                    .store
                    .get(&player)
                    .map(|previous| {
                        previous.title != info.title
                            || previous.artist != info.artist
                            || (previous.duration_seconds - info.duration_seconds).abs() > 0.01
                    })
                    .unwrap_or(true);
                self.store.insert(player, info.clone());
                self.event_bus.publish(SystemEvent::DeckTrackObserved {
                    player,
                    title: info.title.clone(),
                    artist: info.artist.clone(),
                    duration_seconds: info.duration_seconds,
                    source: addr.ip(),
                });
                if changed {
                    self.event_bus.publish(SystemEvent::DeckTrackLoaded {
                        player,
                        metadata: TrackMetadata {
                            title: Some(info.title),
                            artist: Some(info.artist),
                            album: None,
                            genre: None,
                            duration: Some(info.duration_seconds),
                            key: None,
                            rating: None,
                            artwork: None,
                        },
                    });
                }
            }
        }
    }
}

pub(crate) fn parse(data: &[u8]) -> Option<(u8, TrackInfoExt)> {
    if data.len() < 6 || data[0..4] != MAGIC {
        return None;
    }
    let player = data[4];
    let title_len = data[5] as usize;
    let mut pos = 6;
    if data.len() < pos + title_len {
        return None;
    }
    let title = String::from_utf8_lossy(&data[pos..pos + title_len]).to_string();
    pos += title_len;

    if data.len() < pos + 1 {
        return None;
    }
    let artist_len = data[pos] as usize;
    pos += 1;
    if data.len() < pos + artist_len {
        return None;
    }
    let artist = String::from_utf8_lossy(&data[pos..pos + artist_len]).to_string();
    pos += artist_len;

    if data.len() < pos + 8 {
        return None;
    }
    let duration_seconds = f64::from_le_bytes(data[pos..pos + 8].try_into().ok()?);
    pos += 8;

    if data.len() < pos + 2 {
        return None;
    }
    let peak_count = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2;
    if data.len() < pos + peak_count {
        return None;
    }
    let peaks = data[pos..pos + peak_count].to_vec();
    pos += peak_count;

    // Optional trailing cue block - absent from older senders, so a short
    // packet is valid and simply yields no cues rather than failing the parse.
    let mut cue_points = Vec::new();
    if data.len() > pos {
        let cue_count = data[pos] as usize;
        pos += 1;
        for i in 0..cue_count {
            let at = pos + i * 8;
            if data.len() < at + 8 {
                break;
            }
            if let Ok(bytes) = data[at..at + 8].try_into() {
                cue_points.push(f64::from_le_bytes(bytes));
            }
        }
    }

    Some((
        player,
        TrackInfoExt {
            title,
            artist,
            duration_seconds,
            peaks,
            cue_points,
        },
    ))
}

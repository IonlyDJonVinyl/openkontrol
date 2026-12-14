//! Outbound side of the simulated player, speaking the *real* documented Pro
//! DJ Link wire format (Deep Symmetry's "DJ Link Packet Analysis" /
//! `dysentery` project) rather than an invented one - so this simulator is
//! discovered and tracked by OpenKontrol through the exact same parser used
//! for real hardware, and behaves like a real player to any other DJ Link
//! tool on the network too.
//!
//! Two real packet types are sent (see `openkontrol_discovery::parse_pioneer_packet`
//! and `link_status::parse_cdj_status` for the receiving side, with the same
//! byte offsets documented there): the port-50000 announce/keep-alive, and the
//! port-50002 CDJ status packet. Real CDJ status packets don't carry elapsed
//! playback time at all, so this simulator also sends its own lightweight,
//! clearly-non-standard position packet (port 50005) purely so OpenKontrol's
//! "Time" readout has something to show while testing - real hardware has no
//! equivalent, so that readout still stays at 0:00 against real CDJs.

use std::net::UdpSocket;

pub const ANNOUNCE_PORT: u16 = 50000;
pub const STATUS_PORT: u16 = 50002;
pub const TRACK_INFO_EXT_PORT: u16 = 50004;
pub const POSITION_EXT_PORT: u16 = 50005;

const PDJL_MAGIC: [u8; 10] = *b"Qspt1WmJOL";

/// Device model - encoded purely via the self-reported name string, since the
/// real announce packet has no separate model-code field.
#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)] // full model surface — the sim can announce any of these
pub enum Model {
    Cdj3000,
    Cdj2000Nxs2,
    Cdj2000Nxs,
    Xdj,
}

impl Model {
    pub fn label(&self) -> &'static str {
        match self {
            Model::Cdj3000 => "CDJ-3000",
            Model::Cdj2000Nxs2 => "CDJ-2000NXS2",
            Model::Cdj2000Nxs => "CDJ-2000NXS",
            Model::Xdj => "XDJ",
        }
    }

    #[allow(dead_code)]
    pub const ALL: [Model; 4] = [
        Model::Cdj3000,
        Model::Cdj2000Nxs2,
        Model::Cdj2000Nxs,
        Model::Xdj,
    ];
}

pub struct Link {
    socket: UdpSocket,
    destination: std::net::Ipv4Addr,
}

impl Link {
    pub fn new(lan: bool) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_broadcast(lan)?;
        let destination = if lan {
            std::net::Ipv4Addr::BROADCAST
        } else {
            std::net::Ipv4Addr::LOCALHOST
        };
        Ok(Self {
            socket,
            destination,
        })
    }

    /// Announce/keep-alive packet, 36 bytes: magic(10) + type(1) + reserved(1)
    /// + name(12) + player(1) + device-type(1) + MAC(6) + IP(4).
    pub fn send_announce(
        &self,
        player: u8,
        name: &str,
        model: Model,
        mac: [u8; 6],
    ) -> std::io::Result<()> {
        let mut pkt = vec![0u8; 36];
        pkt[0..10].copy_from_slice(&PDJL_MAGIC);
        pkt[10] = 0x06; // ongoing keep-alive (0x0a is only the initial hello)
        pkt[11] = 0x00;

        // Real name field is short (12 bytes); use the model label so
        // OpenKontrol's name-based model lookup resolves correctly even if
        // the operator renamed the deck for display purposes.
        let name_bytes = model.label().as_bytes();
        let n = name_bytes.len().min(12);
        pkt[12..12 + n].copy_from_slice(&name_bytes[..n]);
        let _ = name; // display name is carried in the position-ext packet instead

        pkt[24] = player;
        pkt[25] = 0x01; // 0x01 = CDJ/player, 0x02 = mixer
        pkt[26..32].copy_from_slice(&mac);
        pkt[32..36].copy_from_slice(&[127, 0, 0, 1]);

        self.send(&pkt, ANNOUNCE_PORT)
    }

    /// CDJ status packet, real Nexus size (0xd4 = 212 bytes). Only the fields
    /// OpenKontrol's parser reads are filled in; everything else stays zeroed,
    /// matching an idle/no-track region of a real packet rather than random data.
    #[allow(clippy::too_many_arguments)]
    pub fn send_status(
        &self,
        player: u8,
        playing: bool,
        bpm: f64,
        beat_in_bar: u32,
        bar: u32,
        track_loaded: bool,
        on_air: bool,
    ) -> std::io::Result<()> {
        let mut pkt = vec![0u8; 0xd4];
        pkt[0..10].copy_from_slice(&PDJL_MAGIC);
        pkt[10] = 0x0a;
        pkt[20] = 0x03; // CDJ status subtype
        pkt[21] = player;
        pkt[24] = player; // documented redundant copy
        pkt[27] = if playing { 0x01 } else { 0x00 };

        // F status flags at 0x89: bit 6 Play, bit 5 Master, bit 4 Sync,
        // bit 3 On-Air. The red/white platter indication in ShowKontrol and
        // OpenKontrol comes from bit 3.
        let mut flags = 0u8;
        if playing {
            flags |= 0x40;
        }
        if on_air {
            flags |= 0x08;
        }
        pkt[0x89] = flags;

        // Pitch1 fixed at +0% adjustment. The receiving formula treats each of
        // these three bytes as a plain decimal digit-position value - byte[8d]
        // *10000 + byte[8e]*100 + byte[8f] - and "no adjustment" is exactly
        // 100000, i.e. byte[8d] = 10 (decimal). Writing 0x10 here (== 16
        // decimal) previously encoded a spurious +60% pitch, which is exactly
        // why a 128 BPM track was showing as 204.8 (128 * 1.6) in OpenKontrol
        // while the simulator's own tempo fader correctly still read 128.
        pkt[0x8d] = 10;
        pkt[0x8e] = 0;
        pkt[0x8f] = 0;

        let raw_bpm = if track_loaded {
            (bpm * 100.0).round() as u16
        } else {
            0xffff
        };
        pkt[0x92..0x94].copy_from_slice(&raw_bpm.to_be_bytes());

        let beat_counter: u32 = if track_loaded {
            ((bar.saturating_sub(1)) * 4 + beat_in_bar).max(1)
        } else {
            0xffff_ffff
        };
        pkt[0xa0..0xa4].copy_from_slice(&beat_counter.to_be_bytes());
        pkt[0xa6] = beat_in_bar.clamp(1, 4) as u8;

        self.send(&pkt, STATUS_PORT)
    }

    /// Non-standard extension (port 50004): title/artist/duration and a coarse
    /// waveform, none of which real Pro DJ Link status packets carry. Only
    /// OpenKontrol's own optional listener reads this; real hardware neither
    /// sends nor needs it.
    #[allow(clippy::too_many_arguments)]
    pub fn send_track_info(
        &self,
        player: u8,
        title: &str,
        artist: &str,
        duration_seconds: f64,
        peaks: &[f32],
        cue_points: &[f64],
    ) -> std::io::Result<()> {
        let title_bytes = title.as_bytes();
        let title_len = title_bytes.len().min(255);
        let artist_bytes = artist.as_bytes();
        let artist_len = artist_bytes.len().min(255);
        let peak_bytes: Vec<u8> = peaks
            .iter()
            .map(|p| (p.clamp(0.0, 1.0) * 255.0) as u8)
            .collect();
        let cues = &cue_points[..cue_points.len().min(255)];

        let mut pkt = Vec::with_capacity(
            4 + 1 + 1 + title_len + 1 + artist_len + 8 + 2 + peak_bytes.len() + 1 + cues.len() * 8,
        );
        pkt.extend_from_slice(b"OKTI");
        pkt.push(player);
        pkt.push(title_len as u8);
        pkt.extend_from_slice(&title_bytes[..title_len]);
        pkt.push(artist_len as u8);
        pkt.extend_from_slice(&artist_bytes[..artist_len]);
        pkt.extend_from_slice(&duration_seconds.to_le_bytes());
        pkt.extend_from_slice(&(peak_bytes.len() as u16).to_le_bytes());
        pkt.extend_from_slice(&peak_bytes);
        pkt.push(cues.len() as u8);
        for c in cues {
            pkt.extend_from_slice(&c.to_le_bytes());
        }

        self.send(&pkt, TRACK_INFO_EXT_PORT)
    }

    /// Non-standard extension (port 50005): playhead position alone, sent at a
    /// fast, lightweight cadence. Real hardware has no equivalent, and nothing
    /// else on this simulator's other channels carries live position.
    pub fn send_position(&self, player: u8, position_seconds: f64) -> std::io::Result<()> {
        let mut pkt = [0u8; 4 + 1 + 8];
        pkt[0..4].copy_from_slice(b"OKPS");
        pkt[4] = player;
        pkt[5..13].copy_from_slice(&position_seconds.to_le_bytes());
        self.send(&pkt, POSITION_EXT_PORT)
    }

    fn send(&self, pkt: &[u8], port: u16) -> std::io::Result<()> {
        self.socket
            .send_to(pkt, (self.destination, port))
            .map(|_| ())
    }
}

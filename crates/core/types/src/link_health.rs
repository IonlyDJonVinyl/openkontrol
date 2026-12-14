use serde::{Deserialize, Serialize};

/// Measured health of one player's status-packet stream.
///
/// Every field here is derived from actual packet arrival times - nothing is
/// estimated or synthesized. This is what the UI's "link" and "jitter" readouts
/// display, so it must never carry invented numbers: an operator reading a
/// healthy green LED during a show has to be able to trust it.
///
/// Note there is deliberately no "packet loss" figure: Pro DJ Link status
/// packets carry no sequence number, so genuine loss is not observable from
/// the wire. `packets_per_sec` falling below the ~5/sec a real player sends is
/// the honest, measurable proxy for a degraded link.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkHealth {
    /// Status packets received per second, averaged over the recent window.
    pub packets_per_sec: f64,
    /// Standard deviation of packet inter-arrival time, in milliseconds -
    /// the same "jitter" definition used for RTP streams.
    pub jitter_ms: f64,
    /// Milliseconds since the most recent packet from this player.
    pub last_packet_age_ms: u64,
}

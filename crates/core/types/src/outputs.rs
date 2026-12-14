use serde::{Deserialize, Serialize};

/// What the daemon's outbound integrations are actually configured to do.
///
/// Drives the UI's Outputs panel. Each entry reports `configured` (the
/// operator enabled it) separately from `active` (it is genuinely running),
/// because those differ in exactly the situation an engineer needs to spot
/// fastest: enabled in config but failed to start.
///
/// Ableton Link is intentionally absent - it is not implemented in this
/// codebase, and a panel LED for it would imply a capability that does not
/// exist. It should be added here only alongside a real implementation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputsInfo {
    pub osc: OutputChannel,
    #[serde(default)]
    pub osc_runtime: Option<OscRuntime>,
    pub midi: OutputChannel,
    #[serde(default)]
    pub midi_runtime: Option<MidiRuntime>,
    pub websocket: OutputChannel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputChannel {
    /// The operator enabled it in config.
    pub configured: bool,
    /// It is genuinely live right now (not merely configured). Kept separate
    /// so "enabled but not sending" is visible before doors open.
    #[serde(default)]
    pub active: bool,
    /// Human-readable endpoint - a port, device name, or address.
    pub endpoint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OscRuntime {
    pub bound: bool,
    pub destinations: usize,
    pub datagrams_sent: u64,
    #[serde(default)]
    pub startup_failover: Vec<String>,
    pub send_errors: u64,
    #[serde(skip)]
    pub last_sent: Option<std::time::Instant>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MidiRuntime {
    pub connected: bool,
    #[serde(default)]
    pub endpoint: Option<String>,
    pub ports: Vec<String>,
    pub messages_sent: u64,
    #[serde(skip)]
    pub last_sent: Option<std::time::Instant>,
    pub last_error: Option<String>,
}

pub fn recently_sent(last_sent: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last_sent.is_some_and(|sent| {
        now.checked_duration_since(sent)
            .is_some_and(|age| age <= std::time::Duration::from_secs(2))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn past_counters_cannot_keep_output_indicator_active() {
        let now = Instant::now();
        assert!(!recently_sent(None, now));
        assert!(recently_sent(Some(now), now + Duration::from_millis(500)));
        assert!(!recently_sent(Some(now), now + Duration::from_millis(2001)));
    }
}

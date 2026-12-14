use crate::PlayerId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckState {
    pub player: PlayerId,
    pub playing: bool,
    pub paused: bool,
    pub cue: bool,
    pub sync: bool,
    pub master: bool,
    /// Mixer integration: this player's channel is currently audible in the
    /// mix. A CDJ shows this as a red (on air) or white (not on air) platter
    /// ring. It is set by the mixer, not derived from play state.
    pub on_air: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_source: Option<std::net::IpAddr>,
    pub bpm: f64,
    pub pitch: f64,
    pub tempo_range: f64,
    pub beat: u32,
    pub bar: u32,
    pub beat_phase: f64,
    pub position_seconds: f64,
    pub remaining_seconds: f64,
    pub loop_active: bool,
    pub loop_start: Option<f64>,
    pub loop_end: Option<f64>,
    pub active_hot_cue: Option<u8>,
    pub quantize: bool,
    pub track_loaded: bool,
}

impl Default for DeckState {
    fn default() -> Self {
        Self {
            player: PlayerId(1),
            playing: false,
            paused: false,
            cue: false,
            sync: false,
            master: false,
            on_air: false,
            status_source: None,
            bpm: 0.0,
            pitch: 0.0,
            tempo_range: 0.0,
            beat: 0,
            bar: 0,
            beat_phase: 0.0,
            position_seconds: 0.0,
            remaining_seconds: 0.0,
            loop_active: false,
            loop_start: None,
            loop_end: None,
            active_hot_cue: None,
            quantize: false,
            track_loaded: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckSummary {
    pub player: u8,
    pub playing: bool,
    pub bpm: f64,
    pub beat: u32,
    pub bar: u32,
    pub position: f64,
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimingState {
    pub player: u8,
    pub current_bpm: f64,
    pub current_beat: u32,
    pub current_bar: u32,
    pub current_phase: f64,
    pub master_clock_time: f64,
    pub packet_smoothing_active: bool,
    pub drift_correction_active: bool,
}

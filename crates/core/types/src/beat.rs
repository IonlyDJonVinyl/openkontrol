use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeatInfo {
    pub player: u8,
    pub bpm: f64,
    pub beat: u32,
    pub bar: u32,
    pub phase: f64,
    pub confidence: f32,
    pub phrase_position: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeatPhase {
    pub phase: f64,
    pub beat: u32,
    pub bar: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BeatEvent {
    Tick { player: u8, beat: u32, bar: u32 },
    BarStart { player: u8, bar: u32 },
    PhraseStart { player: u8, phrase: u32 },
    Drop { player: u8 },
    Breakdown { player: u8 },
}

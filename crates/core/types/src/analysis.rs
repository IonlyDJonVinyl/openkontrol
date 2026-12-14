use serde::{Deserialize, Serialize};

use crate::cue::{rekordbox_track_id, Uuid};

pub const MAX_PREVIEW_POINTS: usize = 1_200;
pub const MAX_GRID_BEATS: usize = 32_768;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "points", rename_all = "snake_case")]
pub enum WaveformPreview {
    Blue(Vec<u8>),
    Rgb(Vec<[u8; 4]>),
    /// Ordered low, mid, high. Each value is the exported band height.
    ThreeBand(Vec<[u8; 3]>),
}

impl WaveformPreview {
    fn len(&self) -> usize {
        match self {
            Self::Blue(points) => points.len(),
            Self::Rgb(points) => points.len(),
            Self::ThreeBand(points) => points.len(),
        }
    }
}

/// One exported grid marker, stored as [track time in milliseconds, beat in bar].
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct GridBeat(pub u32, pub u8);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackAnalysis {
    pub track: Uuid,
    pub library: Uuid,
    pub record: u32,
    pub title: String,
    pub duration_seconds: u32,
    pub waveform: Option<WaveformPreview>,
    pub grid: Vec<GridBeat>,
}

impl TrackAnalysis {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.library.is_nil()
            || matches!(self.record, 0 | u32::MAX)
            || self.track != rekordbox_track_id(self.library, self.record)
            || self.title.trim().is_empty()
            || self.title.len() > 1024
            || self.title.contains('\0')
            || !(1..86_400).contains(&self.duration_seconds)
            || self.grid.len() > MAX_GRID_BEATS
            || self
                .waveform
                .as_ref()
                .is_some_and(|waveform| !(1..=MAX_PREVIEW_POINTS).contains(&waveform.len()))
            || (self.grid.is_empty() && self.waveform.is_none())
        {
            return Err("Invalid rekordbox analysis identity, duration or size");
        }
        let last_ms = (self.duration_seconds + 1) * 1_000;
        if self
            .grid
            .iter()
            .any(|GridBeat(ms, beat)| *ms >= last_ms || !(1..=4).contains(beat))
            || self.grid.windows(2).any(|beats| beats[0].0 >= beats[1].0)
        {
            return Err("Invalid rekordbox beat grid");
        }
        Ok(())
    }

    pub fn beat(&self, number: u32) -> Option<GridBeat> {
        self.grid.get(number.checked_sub(1)? as usize).copied()
    }

    pub fn bar_at(&self, beat: u32) -> Option<u32> {
        let beats = self.grid.get(..usize::try_from(beat).ok()?)?;
        Some(
            beats
                .iter()
                .filter(|GridBeat(_, phase)| *phase == 1)
                .count() as u32,
        )
    }
}

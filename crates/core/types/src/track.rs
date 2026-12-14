use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub duration: Option<f64>,
    pub key: Option<String>,
    pub rating: Option<u8>,
    pub artwork: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeatgridEntry {
    pub beat: u32,
    pub position_seconds: f64,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformData {
    pub preview: Vec<i16>,
    pub detailed: Vec<i16>,
    pub color_data: Option<Vec<u8>>,
}

/// Track title/artist/duration and a coarse waveform overview, as reported by
/// the CDJ Simulator over its own non-standard extension packet (port 50004).
/// Real Pro DJ Link hardware doesn't send anything like this - track metadata
/// there requires the much larger dbserver/ANLZ query protocol, which isn't
/// implemented - so this only ever populates when testing against the
/// simulator, and stays empty against real CDJs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackInfoExt {
    pub title: String,
    pub artist: String,
    pub duration_seconds: f64,
    /// Normalized 0-255 peak amplitude per bin, coarser than the simulator's
    /// own on-screen waveform to keep the packet small.
    pub peaks: Vec<u8>,
    /// Cue positions in seconds - the main cue plus any set hot cues. Empty
    /// when none are set, and always empty against real hardware (cue points
    /// live in the dbserver/ANLZ metadata protocol, not in status packets).
    #[serde(default)]
    pub cue_points: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CuePoint {
    pub index: u8,
    pub position_seconds: f64,
    pub label: Option<String>,
    pub kind: CueKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CueKind {
    HotCue,
    MemoryCue,
    Loop,
}

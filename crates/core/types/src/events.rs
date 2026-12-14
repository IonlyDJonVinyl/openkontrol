use crate::beat::BeatEvent;
use crate::deck::DeckState;
use crate::device::DeviceInfo;
use crate::dj_link::{NativeDeckStatus, NativePositionDetails};
use crate::timing::TimingState;
use crate::track::TrackMetadata;
use crate::DeviceId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum SystemEvent {
    // Device events
    DeviceConnected(DeviceInfo),
    DeviceDisconnected(DeviceId),
    DeviceUpdated(DeviceInfo),

    // Deck events
    DeckPlay(DeckState),
    DeckPause(DeckState),
    DeckCue(DeckState),
    PassiveBeat {
        player: u8,
        source: std::net::IpAddr,
        bpm: f64,
        beat: u8,
    },
    DeckOnAirObserved {
        player: u8,
        on_air: bool,
        source: std::net::IpAddr,
    },
    DeckTrackLoaded {
        player: u8,
        metadata: TrackMetadata,
    },
    /// Identified source of a Teensy/simulator extension track packet.
    DeckTrackObserved {
        player: u8,
        title: String,
        artist: String,
        duration_seconds: f64,
        source: std::net::IpAddr,
    },
    NativeDeckObserved {
        player: u8,
        source: std::net::IpAddr,
        status: NativeDeckStatus,
    },
    /// Playhead from a DJ Link absolute-position packet or simulator extension.
    /// Neither packet carries the loaded track's identity.
    DeckPositionUpdate {
        player: u8,
        position_seconds: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<std::net::IpAddr>,
        #[serde(default)]
        native: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        details: Option<NativePositionDetails>,
    },
    DeckLoopStart {
        player: u8,
        position: f64,
    },
    DeckLoopEnd {
        player: u8,
        position: f64,
    },
    DeckHotCueTriggered {
        player: u8,
        cue: u8,
    },

    // Beat events
    BeatEvent(BeatEvent),

    // Timing events
    TimingUpdate(TimingState),

    // System events
    ServiceReady {
        name: String,
    },
    ServiceError {
        name: String,
        error: String,
    },
    Shutdown,
}

impl SystemEvent {
    pub fn event_type(&self) -> &'static str {
        match self {
            SystemEvent::DeviceConnected(_) => "device.connected",
            SystemEvent::DeviceDisconnected(_) => "device.disconnected",
            SystemEvent::DeviceUpdated(_) => "device.updated",
            SystemEvent::DeckPlay(_) => "deck.play",
            SystemEvent::DeckPause(_) => "deck.pause",
            SystemEvent::PassiveBeat { .. } => "deck.passiveBeat",
            SystemEvent::DeckCue(_) => "deck.cue",
            SystemEvent::DeckOnAirObserved { .. } => "deck.onAirObserved",
            SystemEvent::DeckTrackLoaded { .. } => "deck.trackLoaded",
            SystemEvent::DeckTrackObserved { .. } => "deck.trackObserved",
            SystemEvent::NativeDeckObserved { .. } => "deck.nativeObserved",
            SystemEvent::DeckPositionUpdate { .. } => "deck.positionUpdate",
            SystemEvent::DeckLoopStart { .. } => "deck.loopStart",
            SystemEvent::DeckLoopEnd { .. } => "deck.loopEnd",
            SystemEvent::DeckHotCueTriggered { .. } => "deck.hotCueTriggered",
            SystemEvent::BeatEvent(b) => match b {
                BeatEvent::Tick { .. } => "beat.tick",
                BeatEvent::BarStart { .. } => "beat.barStart",
                BeatEvent::PhraseStart { .. } => "beat.phraseStart",
                BeatEvent::Drop { .. } => "beat.drop",
                BeatEvent::Breakdown { .. } => "beat.breakdown",
            },
            SystemEvent::TimingUpdate(_) => "timing.update",
            SystemEvent::ServiceReady { .. } => "service.ready",
            SystemEvent::ServiceError { .. } => "service.error",
            SystemEvent::Shutdown => "system.shutdown",
        }
    }
}

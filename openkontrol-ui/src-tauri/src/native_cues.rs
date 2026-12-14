use std::{
    collections::BTreeMap,
    net::IpAddr,
    time::{Duration, Instant},
};

use openkontrol_types::{
    analysis::TrackAnalysis,
    cue::{rekordbox_track_id, CueMediaProfile, CueSample, Uuid},
    dj_link::{
        MediaSlot, NativeDeckStatus, NativePositionDetails, TrackReference, MEDIA_STATUS_AGE,
    },
    DeviceId,
};
use serde::Serialize;

const SAMPLE_GAP: Duration = Duration::from_millis(120);
const MAX_POSITION_AGE: Duration = Duration::from_millis(350);
const BEAT_STATUS_WINDOW: Duration = Duration::from_millis(240);
const MAX_GRID_AGE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeckSource {
    pub id: DeviceId,
    pub ip: IpAddr,
    pub legacy_grid: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Mount {
    source: DeckSource,
    id: Uuid,
}

#[derive(Clone, Copy)]
struct Position {
    seconds: f64,
    details: NativePositionDetails,
    at: Instant,
}

impl Position {
    fn follows(self, previous: Self) -> bool {
        let elapsed = self.at.saturating_duration_since(previous.at);
        let delta = self.seconds - previous.seconds;
        let expected = elapsed.as_secs_f64() * (self.details.speed + previous.details.speed) / 2.0;
        elapsed >= Duration::from_millis(4)
            && elapsed <= SAMPLE_GAP
            && self.details.duration_seconds == previous.details.duration_seconds
            && delta > 0.0
            && (delta - expected).abs() <= 0.060
    }
}

struct Observation {
    source: DeckSource,
    at: Instant,
    status: NativeDeckStatus,
    media: Option<Mount>,
    position: Option<Position>,
    pending: Option<Position>,
    continuous: bool,
    grid: GridWindow,
}

#[derive(Clone, Copy)]
struct GridPulse {
    phase: u8,
    bpm: f64,
    at: Instant,
}

#[derive(Clone, Copy, Default)]
struct GridWindow {
    pending: Option<GridPulse>,
    changed_at: Option<Instant>,
    anchor: Option<CueSample>,
}

pub(crate) enum NativeCueSample {
    Absolute(CueSample),
    Grid {
        previous: CueSample,
        current: CueSample,
    },
}

#[derive(Serialize)]
pub(crate) struct MediaMount {
    player: u8,
    slot: MediaSlot,
    mount: Uuid,
    source: IpAddr,
    profile: Option<CueMediaProfile>,
}

#[derive(Serialize)]
pub(crate) struct NativeTrack {
    pub id: Uuid,
    #[serde(skip)]
    pub library: Uuid,
    deck: u8,
    title: String,
    duration: u32,
    pub position: Option<f64>,
    pub grid_position: bool,
    pub analysis_mismatch: bool,
    native: bool,
}

#[derive(Default)]
pub(crate) struct NativeCues {
    decks: BTreeMap<u8, Observation>,
    bindings: BTreeMap<(u8, MediaSlot), (Mount, CueMediaProfile)>,
}

impl NativeCues {
    fn fresh(&self, player: u8, now: Instant) -> Option<&Observation> {
        self.decks
            .get(&player)
            .filter(|deck| now.saturating_duration_since(deck.at) <= MEDIA_STATUS_AGE)
    }

    fn mount(&self, player: u8, slot: MediaSlot, now: Instant) -> Option<Mount> {
        let deck = self.fresh(player, now)?;
        Some(Mount {
            source: deck.source,
            id: deck.status.mount(slot)?,
        })
    }

    fn profile(&self, track: TrackReference, mount: Mount) -> Option<&CueMediaProfile> {
        let (confirmed, profile) = self.bindings.get(&(track.source_player, track.slot))?;
        (*confirmed == mount).then_some(profile)
    }

    pub(crate) fn mounts(&self, now: Instant) -> Vec<MediaMount> {
        (1..=6)
            .flat_map(|player| [MediaSlot::Usb, MediaSlot::Sd].map(|slot| (player, slot)))
            .filter_map(|(player, slot)| {
                let mount = self.mount(player, slot, now)?;
                let profile = self
                    .bindings
                    .get(&(player, slot))
                    .filter(|(confirmed, _)| *confirmed == mount)
                    .map(|(_, profile)| profile.clone());
                Some(MediaMount {
                    player,
                    slot,
                    mount: mount.id,
                    source: mount.source.ip,
                    profile,
                })
            })
            .collect()
    }

    pub(crate) fn bind(
        &mut self,
        player: u8,
        slot: MediaSlot,
        expected: Uuid,
        profile: Option<CueMediaProfile>,
        now: Instant,
    ) -> Result<(), &'static str> {
        let mount = self
            .mount(player, slot, now)
            .filter(|mount| mount.id == expected)
            .ok_or("Media mount changed. Select the current deck and slot.")?;
        if let Some(profile) = profile {
            profile.validate()?;
            if self.mounts(now).iter().any(|entry| {
                (entry.player, entry.slot) != (player, slot)
                    && entry
                        .profile
                        .as_ref()
                        .is_some_and(|other| other.id == profile.id)
            }) {
                return Err("This media profile is already confirmed at another slot.");
            }
            self.bindings.insert((player, slot), (mount, profile));
        } else {
            self.bindings.remove(&(player, slot));
        }
        for deck in self.decks.values_mut() {
            if deck
                .status
                .track
                .is_some_and(|track| track.source_player == player && track.slot == slot)
            {
                deck.position = None;
                deck.pending = None;
                deck.continuous = false;
                deck.grid = GridWindow::default();
            }
        }
        Ok(())
    }

    pub(crate) fn lose_player(&mut self, player: u8) {
        self.decks.remove(&player);
        self.bindings
            .retain(|(source_player, _), _| *source_player != player);
    }

    pub(crate) fn lose_device(&mut self, id: DeviceId) {
        self.decks.retain(|_, deck| deck.source.id != id);
        self.bindings.retain(|_, (mount, _)| mount.source.id != id);
    }

    pub(crate) fn reset_observations(&mut self) {
        self.decks.clear();
        // After arming, matches still require a fresh device identity and the
        // same uninterrupted mount token from the listening socket.
    }

    pub(crate) fn invalidate_grid_master(&mut self) {
        for deck in self.decks.values_mut() {
            if let Some(anchor) = &mut deck.grid.anchor {
                anchor.master = false;
            }
        }
    }

    pub(crate) fn observe_beat(&mut self, player: u8, phase: u8, bpm: f64, at: Instant) {
        if let Some(deck) = self.decks.get_mut(&player) {
            if deck.source.legacy_grid
                && deck.status.normal_playback
                && at.saturating_duration_since(deck.at) <= MEDIA_STATUS_AGE
                && (1..=4).contains(&phase)
                && (20.0..=400.0).contains(&bpm)
            {
                deck.grid.pending = Some(GridPulse { phase, bpm, at });
            }
        }
    }

    pub(crate) fn position(
        &mut self,
        player: u8,
        seconds: f64,
        details: Option<NativePositionDetails>,
        now: Instant,
    ) {
        let Some(deck) = self.decks.get_mut(&player) else {
            return;
        };
        let Some(details) = details.filter(|d| {
            (1..86_400).contains(&d.duration_seconds)
                && (0.0..f64::from(d.duration_seconds) + 1.0).contains(&seconds)
                && (0.0..=3.0).contains(&d.speed)
        }) else {
            deck.pending = None;
            deck.continuous = false;
            return;
        };
        if now <= deck.at || now.saturating_duration_since(deck.at) > MEDIA_STATUS_AGE {
            return;
        }
        let position = Position {
            seconds,
            details,
            at: now,
        };
        if let Some(last) = deck.pending.or(deck.position) {
            deck.continuous &= position.follows(last);
        }
        deck.pending = Some(position);
    }

    pub(crate) fn status(
        &mut self,
        player: u8,
        source: DeckSource,
        status: NativeDeckStatus,
        now: Instant,
        master: bool,
        analyses: &[TrackAnalysis],
    ) -> Option<(Uuid, NativeCueSample)> {
        let previous = self.decks.remove(&player);
        self.bindings.retain(|(deck, slot), (mount, _)| {
            *deck != player || (mount.source == source && status.mount(*slot) == Some(mount.id))
        });
        let mut current = Observation {
            source,
            at: now,
            status,
            media: None,
            position: None,
            pending: None,
            continuous: true,
            grid: GridWindow::default(),
        };
        if let Some(track) = status.track {
            current.media = if track.source_player == player {
                status.mount(track.slot).map(|id| Mount { source, id })
            } else {
                self.mount(track.source_player, track.slot, now)
            };
        }
        // Absolute position has no record ID. Wait for the next status and
        // require the same track and media on both sides of the samples.
        let verified = previous.filter(|last| {
            last.source == source
                && last.status.track == status.track
                && last.media.is_some()
                && last.media == current.media
                && now.saturating_duration_since(last.at) <= MEDIA_STATUS_AGE
        });
        if let Some(last) = &verified {
            current.position = last
                .pending
                .filter(|position| now.saturating_duration_since(position.at) <= SAMPLE_GAP);
        }
        let candidate = verified.as_ref().and_then(|last| {
            let reference = status.track?;
            let profile = self.profile(reference, current.media?)?;
            let library = profile.id;
            let track = rekordbox_track_id(library, reference.rekordbox_id);
            let analysis = analyses.iter().find(|analysis| analysis.track == track);
            if let Some(position) = current.position {
                if !last.status.cue_playback || !status.cue_playback || !last.continuous {
                    return None;
                }
                if analysis.is_some_and(|analysis| {
                    analysis
                        .duration_seconds
                        .abs_diff(position.details.duration_seconds)
                        > 1
                }) {
                    return None;
                }
                let bar = analysis
                    .filter(|analysis| {
                        analysis
                            .duration_seconds
                            .abs_diff(position.details.duration_seconds)
                            <= 1
                            && analysis
                                .beat(status.beat)
                                .is_some_and(|beat| beat.1 == status.beat_in_bar)
                    })
                    .and_then(|analysis| analysis.bar_at(status.beat))
                    .unwrap_or(status.bar);
                return Some((
                    library,
                    NativeCueSample::Absolute(CueSample {
                        deck: player,
                        track,
                        seconds: position.seconds,
                        speed: position.details.speed,
                        beat: status.beat,
                        bar,
                        master,
                        at: position.at,
                    }),
                ));
            }
            if !source.legacy_grid || !last.status.normal_playback || !status.normal_playback {
                return None;
            }
            let analysis = analysis?;
            current.grid = last.grid;
            let crossing =
                current
                    .grid
                    .advance(last.status.beat, status, analysis, now, player, master)?;
            Some((library, crossing))
        });
        self.decks.insert(player, current);
        candidate
    }

    pub(crate) fn track(
        &self,
        player: u8,
        now: Instant,
        analyses: &[TrackAnalysis],
    ) -> Result<NativeTrack, &'static str> {
        let deck = self
            .fresh(player, now)
            .ok_or("Waiting for track data from this deck")?;
        let track = deck
            .status
            .track
            .ok_or("Load a track from a rekordbox USB or SD export")?;
        let mount = self
            .mount(track.source_player, track.slot, now)
            .ok_or("The source media slot is unavailable")?;
        let profile = self
            .profile(track, mount)
            .ok_or("Confirm the source media in Cue Timeline while disarmed")?;
        let position = deck.position.filter(|position| {
            deck.media == Some(mount)
                && now.saturating_duration_since(position.at) <= MAX_POSITION_AGE
        });
        let grid = deck.grid.anchor.filter(|anchor| {
            deck.media == Some(mount)
                && deck.status.normal_playback
                && now.saturating_duration_since(anchor.at) <= MAX_GRID_AGE
        });
        let id = rekordbox_track_id(profile.id, track.rekordbox_id);
        let analysis = analyses.iter().find(|analysis| analysis.track == id);
        let duration = position
            .map(|playhead| playhead.details.duration_seconds)
            .or_else(|| analysis.map(|analysis| analysis.duration_seconds))
            .ok_or("Waiting for an absolute CDJ position or imported track analysis")?;
        // Both sources report whole seconds. A mismatch prevents using
        // imported metadata for this load.
        let analysis_mismatch =
            analysis.is_some_and(|analysis| analysis.duration_seconds.abs_diff(duration) > 1);
        let analysis = analysis.filter(|_| !analysis_mismatch);
        Ok(NativeTrack {
            id,
            library: profile.id,
            deck: player,
            title: analysis
                .map(|analysis| analysis.title.clone())
                .unwrap_or_else(|| format!("{} · #{}", profile.name, track.rekordbox_id)),
            duration,
            position: position
                .map(|playhead| playhead.seconds)
                .or(grid.map(|anchor| anchor.seconds)),
            grid_position: position.is_none() && grid.is_some(),
            analysis_mismatch,
            native: true,
        })
    }
}

impl GridWindow {
    fn advance(
        &mut self,
        previous_beat: u32,
        status: NativeDeckStatus,
        analysis: &TrackAnalysis,
        now: Instant,
        deck: u8,
        master: bool,
    ) -> Option<NativeCueSample> {
        if status.beat != previous_beat {
            if previous_beat == 0 || previous_beat.checked_add(1) != Some(status.beat) {
                *self = Self::default();
                return None;
            }
            self.changed_at = Some(now);
        }
        let changed_at = self.changed_at?;
        let pulse = self.pending?;
        let spread = changed_at
            .max(pulse.at)
            .duration_since(changed_at.min(pulse.at));
        if spread > BEAT_STATUS_WINDOW || now.saturating_duration_since(pulse.at) > MEDIA_STATUS_AGE
        {
            self.pending = None;
            return None;
        }
        let beat = analysis.beat(status.beat)?;
        let before = analysis.beat(status.beat.checked_sub(1)?)?;
        let speed = f64::from(status.pitch_multiplier) / 1_048_576.0;
        let bpm = 60_000.0 * speed / f64::from(beat.0.checked_sub(before.0)?);
        if beat.1 != status.beat_in_bar
            || pulse.phase != beat.1
            || !(0.1..=3.0).contains(&speed)
            || (pulse.bpm - bpm).abs() > bpm * 0.075
            || self.anchor.is_some_and(|anchor| pulse.at <= anchor.at)
        {
            return None;
        }
        self.pending = None;
        self.changed_at = None;
        let current = CueSample {
            deck,
            track: analysis.track,
            seconds: f64::from(beat.0) / 1000.0,
            speed,
            beat: status.beat,
            bar: analysis.bar_at(status.beat)?,
            master,
            at: pulse.at,
        };
        let previous = self.anchor.replace(current)?;
        Some(NativeCueSample::Grid { previous, current })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openkontrol_types::{
        analysis::GridBeat,
        cue::{CueEngine, CuePoint, CueProject, TrackCue},
    };

    fn source(ip: &str) -> DeckSource {
        DeckSource {
            id: DeviceId::new(),
            ip: ip.parse().unwrap(),
            legacy_grid: false,
        }
    }

    fn profile() -> CueMediaProfile {
        CueMediaProfile {
            id: Uuid::new_v4(),
            name: "Tour export".into(),
        }
    }

    #[test]
    fn resolves_remote_track_and_rejects_replaced_media_after_arming() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let player = source("192.0.2.1");
        let usb_player = source("192.0.2.2");
        let mut native = NativeCues::default();
        let mount = Uuid::new_v4();
        let media = NativeDeckStatus {
            usb_mount: Some(mount),
            ..Default::default()
        };
        let mut status = NativeDeckStatus {
            track: Some(TrackReference {
                source_player: 2,
                slot: MediaSlot::Usb,
                rekordbox_id: 7,
            }),
            cue_playback: true,
            beat: 5,
            bar: 2,
            ..Default::default()
        };
        let details = Some(NativePositionDetails {
            duration_seconds: 260,
            speed: 1.0,
        });
        native.status(2, usb_player, media, t, false, &[]);
        native.status(1, player, status, t, true, &[]);
        native.position(1, 10.1, details, at(100));
        assert!(native
            .status(1, player, status, at(110), true, &[])
            .is_none());
        assert!(native.track(1, at(110), &[]).is_err());
        assert!(native
            .bind(2, MediaSlot::Usb, Uuid::new_v4(), Some(profile()), at(111))
            .is_err());
        let profile = profile();
        let id = rekordbox_track_id(profile.id, 7);
        native
            .bind(2, MediaSlot::Usb, mount, Some(profile), at(112))
            .unwrap();
        native.reset_observations();
        native.status(2, usb_player, media, at(150), false, &[]);
        native.status(1, player, status, at(151), true, &[]);
        native.position(1, 10.2, details, at(200));
        let (_, NativeCueSample::Absolute(sample)) = native
            .status(1, player, status, at(210), true, &[])
            .unwrap()
        else {
            panic!("Expected an absolute position")
        };
        assert_eq!(
            (sample.track, sample.beat, sample.bar, sample.master),
            (id, 5, 2, true)
        );

        native.position(1, 10.23, details, at(230));
        status.track.as_mut().unwrap().rekordbox_id = 8;
        assert!(native
            .status(1, player, status, at(240), true, &[])
            .is_none());
        assert!(native.track(1, at(240), &[]).is_err());

        native.reset_observations();
        let replaced = NativeDeckStatus {
            usb_mount: Some(Uuid::new_v4()),
            ..media
        };
        native.status(2, usb_player, replaced, at(250), false, &[]);
        native.status(1, player, status, at(251), true, &[]);
        native.position(1, 20.25, details, at(280));
        assert!(native
            .status(1, player, status, at(290), true, &[])
            .is_none());
        assert!(native.track(1, at(290), &[]).is_err());
    }

    #[test]
    fn seek_gap_disconnect_and_duplicate_profile_cannot_authorize_a_crossing() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let player = source("192.0.2.1");
        let second = source("192.0.2.2");
        let mount = Uuid::new_v4();
        let other_mount = Uuid::new_v4();
        let profile = profile();
        let status = NativeDeckStatus {
            usb_mount: Some(mount),
            track: Some(TrackReference {
                source_player: 1,
                slot: MediaSlot::Usb,
                rekordbox_id: 90,
            }),
            cue_playback: true,
            ..Default::default()
        };
        let mut native = NativeCues::default();
        native.status(1, player, status, t, false, &[]);
        native.status(
            2,
            second,
            NativeDeckStatus {
                usb_mount: Some(other_mount),
                ..Default::default()
            },
            t,
            false,
            &[],
        );
        native
            .bind(1, MediaSlot::Usb, mount, Some(profile.clone()), t)
            .unwrap();
        assert!(native
            .bind(2, MediaSlot::Usb, other_mount, Some(profile), t)
            .is_err());
        let details = Some(NativePositionDetails {
            duration_seconds: 260,
            speed: 1.0,
        });
        native.status(1, player, status, at(10), false, &[]);
        native.position(1, 8.0, details, at(100));
        assert!(native
            .status(1, player, status, at(110), false, &[])
            .is_some());
        native.position(1, 15.0, details, at(130));
        native.position(1, 15.03, details, at(160));
        assert!(native
            .status(1, player, status, at(170), false, &[])
            .is_none());
        assert!(native.track(1, at(800), &[]).is_err());
        native.lose_device(player.id);
        native.status(1, player, status, at(810), false, &[]);
        native.position(1, 15.05, details, at(840));
        assert!(native
            .status(1, player, status, at(850), false, &[])
            .is_none());
    }

    #[test]
    fn older_deck_requires_two_beat_anchors_and_never_promotes_them_to_timecues() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let source = DeckSource {
            legacy_grid: true,
            ..source("192.0.2.1")
        };
        let profile = profile();
        let mount = Uuid::new_v4();
        let track = rekordbox_track_id(profile.id, 9);
        let analysis = TrackAnalysis {
            track,
            library: profile.id,
            record: 9,
            title: "Test track".into(),
            duration_seconds: 30,
            waveform: None,
            grid: (0..60)
                .map(|beat| GridBeat(beat * 500, (beat % 4 + 1) as u8))
                .collect(),
        };
        let analyses = [analysis];
        let status = |beat: u32| NativeDeckStatus {
            usb_mount: Some(mount),
            track: Some(TrackReference {
                source_player: 1,
                slot: MediaSlot::Usb,
                rekordbox_id: 9,
            }),
            cue_playback: true,
            normal_playback: true,
            beat,
            beat_in_bar: ((beat - 1) % 4 + 1) as u8,
            pitch_multiplier: 1_048_576,
            ..NativeDeckStatus::default()
        };
        let mut native = NativeCues::default();
        native.status(1, source, status(3), t, true, &analyses);
        native
            .bind(1, MediaSlot::Usb, mount, Some(profile.clone()), t)
            .unwrap();
        native.status(1, source, status(3), at(180), true, &analyses);
        native.status(1, source, status(3), at(360), true, &analyses);
        assert!(native
            .track(1, at(360), &analyses)
            .unwrap()
            .position
            .is_none());

        native.observe_beat(1, 4, 120.0, at(500));
        assert!(native
            .status(1, source, status(4), at(530), true, &analyses)
            .is_none());
        assert!(native.track(1, at(530), &analyses).unwrap().grid_position);
        native.status(1, source, status(4), at(700), true, &analyses);
        native.status(1, source, status(4), at(880), true, &analyses);
        assert!(native
            .status(1, source, status(5), at(960), true, &analyses)
            .is_none());
        native.observe_beat(1, 1, 120.0, at(1000));
        let (_, NativeCueSample::Grid { previous, current }) = native
            .status(1, source, status(5), at(1120), true, &analyses)
            .unwrap()
        else {
            panic!("Expected two verified beat-grid anchors")
        };
        assert_eq!(
            (previous.beat, current.beat, current.bar, current.seconds),
            (4, 5, 2, 2.0)
        );

        let mut engine = CueEngine::default();
        let beat = Uuid::new_v4();
        let bar = Uuid::new_v4();
        let time = Uuid::new_v4();
        engine
            .install(CueProject {
                version: 1,
                name: "Tour".into(),
                media: vec![profile],
                analyses: analyses.to_vec(),
                cues: [
                    (beat, CuePoint::Beat(5)),
                    (bar, CuePoint::Bar(2)),
                    (time, CuePoint::Seconds(1.75)),
                ]
                .into_iter()
                .map(|(id, point)| TrackCue {
                    id,
                    track,
                    name: "Cue".into(),
                    deck: None,
                    point,
                })
                .collect(),
            })
            .unwrap();
        assert!(engine
            .observe_grid_crossing(previous, current, false)
            .is_empty());
        assert_eq!(
            engine.observe_grid_crossing(previous, current, true),
            vec![beat, bar]
        );
        assert!(engine
            .observe_grid_crossing(previous, current, true)
            .is_empty());
        native.observe_beat(1, 4, 120.0, at(1240));
        assert!(native
            .status(1, source, status(8), at(1280), true, &analyses)
            .is_none());
        assert!(native
            .track(1, at(1290), &analyses)
            .unwrap()
            .position
            .is_none());
    }
}

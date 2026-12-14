use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use crate::analysis::TrackAnalysis;
use serde::{Deserialize, Serialize};
pub use uuid::Uuid;

/// Versioned identity for the simulator's stable metadata tuple.
pub fn simulator_track_id(title: &str, artist: &str, duration: f64) -> Option<Uuid> {
    if !duration.is_finite() || duration <= 0.0 || title.trim().is_empty() {
        return None;
    }
    let mut key = b"openkontrol:simulator-track:v1".to_vec();
    for value in [title.trim(), artist.trim()] {
        key.extend((value.len() as u64).to_be_bytes());
        key.extend(value.as_bytes());
    }
    key.extend((duration * 1000.0).round().to_be_bytes());
    Some(Uuid::new_v5(&Uuid::NAMESPACE_OID, &key))
}

/// A rekordbox record number is meaningful only within one export. The
/// collection UUID is saved in the show project and confirmed per live mount.
pub fn rekordbox_track_id(library: Uuid, record: u32) -> Uuid {
    Uuid::new_v5(&library, &record.to_be_bytes())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CueMediaProfile {
    pub id: Uuid,
    pub name: String,
}

impl CueMediaProfile {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.is_nil() || self.name.trim().is_empty() || self.name.len() > 100 {
            return Err("Invalid media profile ID or name");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CueProject {
    pub version: u8,
    pub name: String,
    pub cues: Vec<TrackCue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<CueMediaProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analyses: Vec<TrackAnalysis>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackCue {
    pub id: Uuid,
    pub track: Uuid,
    pub name: String,
    /// Null selects the deck claiming tempo master.
    pub deck: Option<u8>,
    #[serde(flatten)]
    pub point: CuePoint,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "unit", content = "at", rename_all = "snake_case")]
pub enum CuePoint {
    Seconds(f64),
    Beat(u32),
    Bar(u32),
}

impl CueProject {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1
            || self.name.trim().is_empty()
            || self.name.len() > 100
            || self.cues.len() > 512
            || self.media.len() > 32
            || self.analyses.len() > 512
        {
            return Err("Invalid cue project version, name or size");
        }
        let mut media = BTreeSet::new();
        let mut names = BTreeSet::new();
        for profile in &self.media {
            profile.validate()?;
            if !media.insert(profile.id) || !names.insert(profile.name.trim().to_lowercase()) {
                return Err("Media profile IDs and names must be unique");
            }
        }
        let mut tracks = BTreeSet::new();
        for analysis in &self.analyses {
            analysis.validate()?;
            if !media.contains(&analysis.library) || !tracks.insert(analysis.track) {
                return Err("Each analyzed track needs a unique record in a project media profile");
            }
        }
        let mut ids = BTreeSet::new();
        for cue in &self.cues {
            if cue.id.is_nil()
                || cue.track.is_nil()
                || !ids.insert(cue.id)
                || cue.name.trim().is_empty()
                || cue.name.len() > 100
                || cue.deck.is_some_and(|deck| !(1..=6).contains(&deck))
                || match cue.point {
                    CuePoint::Seconds(seconds) => {
                        !seconds.is_finite() || !(0.0..86_400.0).contains(&seconds)
                    }
                    CuePoint::Beat(beat) | CuePoint::Bar(beat) => !(1..=1_000_000).contains(&beat),
                }
            {
                return Err("Invalid cue ID, track, deck or cue position");
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct CueSample {
    pub deck: u8,
    pub track: Uuid,
    pub seconds: f64,
    pub speed: f64,
    pub beat: u32,
    pub bar: u32,
    pub master: bool,
    pub at: Instant,
}

#[derive(Default)]
pub struct CueEngine {
    project: Option<CueProject>,
    prior: BTreeMap<u8, CueSample>,
    fired: BTreeSet<Uuid>,
}

impl CueEngine {
    pub fn project(&self) -> Option<&CueProject> {
        self.project.as_ref()
    }

    pub fn analysis(&self, track: Uuid) -> Option<&TrackAnalysis> {
        self.project
            .as_ref()?
            .analyses
            .iter()
            .find(|analysis| analysis.track == track)
    }

    pub fn install(&mut self, project: CueProject) -> Result<(), &'static str> {
        project.validate()?;
        self.project = Some(project);
        self.prior.clear();
        Ok(())
    }

    pub fn clear_project(&mut self) {
        self.project = None;
        self.prior.clear();
    }

    pub fn reset_cursor(&mut self, deck: u8) {
        self.prior.remove(&deck);
    }
    pub fn reset_cursors(&mut self) {
        self.prior.clear();
    }

    pub fn invalidate_master(&mut self) {
        for sample in self.prior.values_mut() {
            sample.master = false;
        }
    }

    pub fn observe(&mut self, sample: CueSample, armed: bool) -> Vec<Uuid> {
        if !armed
            || !sample.seconds.is_finite()
            || sample.seconds < 0.0
            || !sample.speed.is_finite()
            || !(0.1..=3.0).contains(&sample.speed)
        {
            self.reset_cursor(sample.deck);
            return Vec::new();
        }
        let Some(previous) = self.prior.insert(sample.deck, sample) else {
            return Vec::new();
        };
        let elapsed = sample.at.saturating_duration_since(previous.at);
        let delta = sample.seconds - previous.seconds;
        let expected = elapsed.as_secs_f64() * (previous.speed + sample.speed) / 2.0;
        if previous.track != sample.track
            || elapsed.is_zero()
            || elapsed > Duration::from_millis(350)
            || delta <= 0.0
            || (delta - expected).abs() > 0.16
        {
            return Vec::new();
        }
        self.crossing(previous, sample, true)
    }

    /// Beat-grid anchors are discrete observations. A crossing between two
    /// anchors can prove a beat or bar, but no sub-beat time.
    pub fn observe_grid_crossing(
        &mut self,
        previous: CueSample,
        sample: CueSample,
        armed: bool,
    ) -> Vec<Uuid> {
        let elapsed = sample.at.saturating_duration_since(previous.at);
        let delta = sample.seconds - previous.seconds;
        let expected = elapsed.as_secs_f64() * (previous.speed + sample.speed) / 2.0;
        if !armed
            || previous.deck != sample.deck
            || previous.track != sample.track
            || previous.beat == 0
            || previous.beat.checked_add(1) != Some(sample.beat)
            || elapsed < Duration::from_millis(100)
            || elapsed > Duration::from_secs(2)
            || !delta.is_finite()
            || delta <= 0.0
            || !expected.is_finite()
            || (delta - expected).abs() > 0.12
        {
            return Vec::new();
        }
        self.crossing(previous, sample, false)
    }

    fn crossing(&mut self, previous: CueSample, sample: CueSample, timed: bool) -> Vec<Uuid> {
        let Some(project) = &self.project else {
            return Vec::new();
        };
        project
            .cues
            .iter()
            .filter_map(|cue| {
                if cue.track != sample.track
                    || match cue.deck {
                        Some(deck) => deck != sample.deck,
                        None => !(previous.master && sample.master),
                    }
                {
                    return None;
                }
                let crosses = match cue.point {
                    CuePoint::Seconds(at) => timed && previous.seconds < at && at <= sample.seconds,
                    CuePoint::Beat(at) => {
                        previous.beat > 0
                            && previous.beat.checked_add(1) == Some(sample.beat)
                            && sample.beat == at
                    }
                    CuePoint::Bar(at) => {
                        previous.bar > 0
                            && previous.bar.checked_add(1) == Some(sample.bar)
                            && sample.bar == at
                    }
                };
                (crosses && self.fired.insert(cue.id)).then_some(cue.id)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_track_ids_are_stable_across_media_profile_persistence() {
        let mut project: CueProject =
            serde_json::from_str(r#"{"version":1,"name":"Old show","cues":[]}"#).unwrap();
        assert!(project.media.is_empty());
        let id = Uuid::new_v4();
        project.media.push(CueMediaProfile {
            id,
            name: "Export A".into(),
        });
        let track = rekordbox_track_id(id, 17);
        let saved = serde_json::to_string(&project).unwrap();
        let mut loaded: CueProject = serde_json::from_str(&saved).unwrap();
        loaded.validate().unwrap();
        assert_eq!(track, rekordbox_track_id(loaded.media[0].id, 17));
        assert_ne!(track, rekordbox_track_id(Uuid::new_v4(), 17));
        assert_ne!(track, rekordbox_track_id(id, 18));
        loaded.media.push(CueMediaProfile {
            id: Uuid::new_v4(),
            name: " export A ".into(),
        });
        assert!(loaded.validate().is_err());
    }

    #[test]
    fn seek_loop_preview_and_master_changes_do_not_catch_up_or_duplicate() {
        let now = Instant::now();
        let track = simulator_track_id("Track", "Artist", 300.0).unwrap();
        assert_eq!(
            track,
            simulator_track_id(" Track ", "Artist", 300.0).unwrap()
        );
        let cue = Uuid::new_v4();
        let mut engine = CueEngine::default();
        engine
            .install(CueProject {
                version: 1,
                name: "Show".into(),
                media: vec![],
                analyses: vec![],
                cues: vec![TrackCue {
                    id: cue,
                    track,
                    name: "Cue".into(),
                    deck: None,
                    point: CuePoint::Seconds(10.0),
                }],
            })
            .unwrap();
        let sample = |seconds, ms, master| CueSample {
            deck: 1,
            track,
            seconds,
            speed: 1.0,
            beat: 1,
            bar: 1,
            master,
            at: now + Duration::from_millis(ms),
        };
        assert!(engine.observe(sample(9.0, 0, true), false).is_empty());
        assert!(engine.observe(sample(16.0, 40, true), true).is_empty());
        assert!(engine.observe(sample(9.9, 80, false), true).is_empty());
        assert!(engine.observe(sample(10.01, 190, true), true).is_empty());
        assert!(engine.observe(sample(9.9, 290, true), true).is_empty());
        assert_eq!(engine.observe(sample(10.01, 400, true), true), vec![cue]);
        assert!(engine.observe(sample(9.9, 500, true), true).is_empty());
        assert!(engine.observe(sample(10.01, 610, true), true).is_empty());
    }

    #[test]
    #[ignore = "requires the decoded physical Teensy PCAP"]
    fn captured_track_crosses_only_once_through_graph() {
        use crate::graph::{GraphDocument, GraphRuntime, Registry, Signal};
        let capture =
            std::fs::read_to_string(std::env::var("OPENKONTROL_TEENSY_REPLAY").unwrap()).unwrap();
        let rows: Vec<serde_json::Value> = capture
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let metadata = rows
            .iter()
            .find(|row| row["port"] == 50004 && row["decoded"]["deck"] == 1)
            .unwrap();
        let track = &metadata["decoded"]["track"];
        let track = simulator_track_id(
            track["title"].as_str().unwrap(),
            track["artist"].as_str().unwrap(),
            track["duration_seconds"].as_f64().unwrap(),
        )
        .unwrap();
        let id = Uuid::new_v4();
        let project = CueProject {
            version: 1,
            name: "Replay".into(),
            media: vec![],
            analyses: vec![],
            cues: vec![TrackCue {
                id,
                track,
                name: "Captured crossing".into(),
                deck: Some(1),
                point: CuePoint::Seconds(81.0),
            }],
        };
        let project: CueProject =
            serde_json::from_value(serde_json::to_value(project).unwrap()).unwrap();
        let mut engine = CueEngine::default();
        engine.install(project).unwrap();
        let document: GraphDocument = serde_json::from_value(serde_json::json!({
            "version":2, "id":"replay", "nodes":[
                {"id":"cue","kind":"track_cue","params":{"cue_id":id}},
                {"id":"counter","kind":"counter"}
            ], "edges":[{"id":"wire","from":{"node":"cue","socket":"out"},"to":{"node":"counter","socket":"trigger"}}]
        })).unwrap();
        let mut graph = GraphRuntime::new(Registry::builtin().compile(&document).unwrap()).unwrap();
        let samples: Vec<_> = rows
            .iter()
            .filter(|row| row["port"] == 50005 && row["decoded"]["deck"] == 1)
            .map(|row| {
                (
                    row["timestamp"].as_str().unwrap().parse::<f64>().unwrap(),
                    row["decoded"]["seconds"].as_f64().unwrap(),
                )
            })
            .collect();
        let now = Instant::now();
        for _ in 0..2 {
            engine.reset_cursors();
            for &(timestamp, seconds) in &samples {
                let sample = CueSample {
                    deck: 1,
                    track,
                    seconds,
                    speed: 1.0,
                    beat: 0,
                    bar: 0,
                    master: true,
                    at: now + Duration::from_secs_f64(timestamp - samples[0].0),
                };
                for cue in engine.observe(sample, true) {
                    assert_eq!(cue, id);
                    graph.apply("cue", Signal::Trigger).unwrap();
                }
            }
        }
        assert_eq!(graph.snapshot()["counter"]["out"], Signal::Number(1.0));
    }
}

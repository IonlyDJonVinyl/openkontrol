use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use openkontrol_event_bus::Subscription;
use openkontrol_osc_api::OscApi;
use openkontrol_smpte_api::SmpteApi;

use crate::{
    native_cues::{DeckSource, NativeCueSample, NativeCues},
    studio_ltc::StudioLtc,
    studio_midi::StudioMidi,
    studio_osc::StudioOsc,
};
use openkontrol_types::{
    analysis::TrackAnalysis,
    cue::{simulator_track_id, CueEngine, CueMediaProfile, CuePoint, CueProject, CueSample, Uuid},
    device::DeviceModel,
    dj_link::MediaSlot,
    events::SystemEvent,
    graph::{
        expand_modules_with_ports, GraphDocument, GraphError, GraphRuntime, InputUpdate,
        ModuleDefinition, PortRef, Registry, RuntimeFrame, Signal,
    },
    show::ShowGate,
    DeviceId,
};

const STATUS_AGE: Duration = Duration::from_secs(2);
const POSITION_AGE: Duration = Duration::from_millis(250);
const TRACE_FRAMES: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DeckSignal {
    Bpm,
    Beat,
    Downbeat,
    TrackChange,
    Position,
    TeensyPosition,
    Playing,
    OnAir,
    Master,
    TrackLoaded,
    Title,
    Artist,
    Duration,
    DeckNumber,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeckPulse {
    Beat { player: u8, downbeat: bool },
    TrackChange { player: u8 },
}

struct Binding {
    node: String,
    player: Option<u8>,
    signal: DeckSignal,
}

struct DeckSample {
    at: Instant,
    signal: Signal,
}

#[derive(Default)]
struct DeckInputs {
    devices: HashMap<DeviceId, (u8, IpAddr)>,
    legacy_grid_devices: HashSet<DeviceId>,
    status: BTreeMap<u8, Instant>,
    beats: BTreeMap<u8, (u32, u32)>,
    tracks: BTreeMap<u8, openkontrol_types::cue::Uuid>,
    samples: BTreeMap<(u8, DeckSignal), DeckSample>,
    timing: BTreeMap<u8, (f64, u32, u32)>,
    native: NativeCues,
}

impl DeckInputs {
    fn track(&self, deck: u8, now: Instant) -> Option<(openkontrol_types::cue::Uuid, String, f64)> {
        let get = |signal| self.read(deck, signal, now);
        match (
            get(DeckSignal::Title),
            get(DeckSignal::Artist),
            get(DeckSignal::Duration),
        ) {
            (
                Some(Signal::Text(title)),
                Some(Signal::Text(artist)),
                Some(Signal::Number(duration)),
            ) => Some((
                simulator_track_id(&title, &artist, duration)?,
                title,
                duration,
            )),
            _ => None,
        }
    }

    fn cue_sample(
        &self,
        event: &SystemEvent,
        now: Instant,
        master_deck: Option<u8>,
    ) -> Option<CueSample> {
        let SystemEvent::DeckPositionUpdate {
            player,
            source: Some(ip),
            native: false,
            position_seconds,
            ..
        } = event
        else {
            return None;
        };
        if self.unique_source(*player) != Some(*ip) {
            return None;
        }
        let (track, _, _) = self.track(*player, now)?;
        if self.read(*player, DeckSignal::Playing, now) != Some(Signal::Bool(true)) {
            return None;
        }
        let master = master_deck == Some(*player);
        let &(speed, beat, bar) = self.timing.get(player)?;
        let beat = if (1..=4).contains(&beat) && bar > 0 {
            (bar - 1).saturating_mul(4).saturating_add(beat)
        } else {
            0
        };
        Some(CueSample {
            deck: *player,
            track,
            seconds: *position_seconds,
            speed,
            beat,
            bar,
            master,
            at: now,
        })
    }

    fn unique_source(&self, player: u8) -> Option<IpAddr> {
        self.deck_source(player).map(|source| source.ip)
    }

    fn deck_source(&self, player: u8) -> Option<DeckSource> {
        let mut matches = self.devices.iter().filter(|(_, (deck, _))| *deck == player);
        let (id, (_, ip)) = matches.next()?;
        matches.next().is_none().then_some(DeckSource {
            id: *id,
            ip: *ip,
            legacy_grid: self.legacy_grid_devices.contains(id),
        })
    }

    fn reset_for_arming(&mut self) {
        let mut native = std::mem::take(&mut self.native);
        native.reset_observations();
        *self = Self {
            native,
            ..Self::default()
        };
    }

    fn clear(&mut self, player: u8) {
        self.status.remove(&player);
        self.beats.remove(&player);
        self.tracks.remove(&player);
        self.timing.remove(&player);
        self.samples.retain(|(deck, _), _| *deck != player);
    }

    fn device(&mut self, id: DeviceId, next: Option<(u8, IpAddr)>) {
        let previous = self.devices.remove(&id);
        if next.is_none() {
            self.legacy_grid_devices.remove(&id);
            self.native.lose_device(id);
        }
        if previous != next {
            if let Some((player, _)) = previous {
                self.clear(player);
                self.native.lose_player(player);
            }
            if let Some((player, _)) = next {
                self.clear(player);
                if self.devices.values().any(|(other, _)| *other == player) {
                    self.native.lose_player(player);
                }
            }
        }
        if let Some(next) = next {
            self.devices.insert(id, next);
        }
    }

    fn store(&mut self, player: u8, kind: DeckSignal, signal: Signal, at: Instant) {
        self.samples
            .insert((player, kind), DeckSample { at, signal });
    }

    fn master_observations(&self, now: Instant) -> Vec<MasterDeck> {
        (1..=6)
            .filter_map(|deck| {
                let Signal::Bool(native_master) = self.read(deck, DeckSignal::Master, now)? else {
                    return None;
                };
                Some(MasterDeck {
                    deck,
                    native_master,
                    on_air: self.read(deck, DeckSignal::OnAir, now) == Some(Signal::Bool(true)),
                    playing: self.read(deck, DeckSignal::Playing, now) == Some(Signal::Bool(true)),
                })
            })
            .collect()
    }

    #[cfg(test)]
    fn master(&self, now: Instant) -> Option<u8> {
        let mut masters = (1..=6).filter(|&player| {
            self.read(player, DeckSignal::Master, now) == Some(Signal::Bool(true))
        });
        let first = masters.next()?;
        masters.next().is_none().then_some(first)
    }

    fn read(&self, player: u8, signal: DeckSignal, now: Instant) -> Option<Signal> {
        let at = self.status.get(&player)?;
        if now.saturating_duration_since(*at) > STATUS_AGE {
            return None;
        }
        let sample = self.samples.get(&(player, signal))?;
        if matches!(signal, DeckSignal::Position | DeckSignal::TeensyPosition)
            && now.saturating_duration_since(sample.at) > POSITION_AGE
        {
            return None;
        }
        if matches!(
            signal,
            DeckSignal::Title | DeckSignal::Artist | DeckSignal::Duration
        ) && (now.saturating_duration_since(sample.at) > Duration::from_secs(4)
            || !self
                .samples
                .get(&(player, DeckSignal::TrackLoaded))
                .is_some_and(|sample| sample.signal == Signal::Bool(true)))
        {
            return None;
        }
        Some(sample.signal.clone())
    }

    fn observe(&mut self, event: &SystemEvent, now: Instant) -> Option<DeckPulse> {
        match event {
            SystemEvent::DeviceConnected(device) | SystemEvent::DeviceUpdated(device) => {
                if device.connected
                    && matches!(
                        device.model,
                        DeviceModel::Cdj2000Nxs | DeviceModel::Cdj2000Nxs2
                    )
                {
                    self.legacy_grid_devices.insert(device.id);
                } else {
                    self.legacy_grid_devices.remove(&device.id);
                }
                let next = device
                    .player_number
                    .filter(|_| device.connected)
                    .map(|player| (player, device.ip.into()));
                self.device(device.id, next);
            }
            SystemEvent::DeviceDisconnected(id) => self.device(*id, None),
            SystemEvent::DeckPlay(deck)
            | SystemEvent::DeckPause(deck)
            | SystemEvent::DeckCue(deck)
                if deck.status_source.is_some()
                    && self.unique_source(deck.player.0) == deck.status_source =>
            {
                let player = deck.player.0;
                if self
                    .status
                    .get(&player)
                    .is_some_and(|previous| now.saturating_duration_since(*previous) > STATUS_AGE)
                {
                    self.clear(player);
                }
                self.status.insert(player, now);
                self.timing
                    .insert(player, (1.0 + deck.pitch / 100.0, deck.beat, deck.bar));
                let pulse = if deck.playing && (1..=4).contains(&deck.beat) {
                    let beat = (deck.bar, deck.beat);
                    self.beats
                        .insert(player, beat)
                        .filter(|previous| *previous != beat)
                        .map(|(bar, previous)| DeckPulse::Beat {
                            player,
                            downbeat: previous == 4
                                && deck.beat == 1
                                && bar > 0
                                && bar.checked_add(1) == Some(deck.bar),
                        })
                } else {
                    self.beats.remove(&player);
                    None
                };
                if deck.bpm.is_finite() && deck.bpm > 0.0 {
                    self.store(player, DeckSignal::Bpm, Signal::Number(deck.bpm), now);
                } else {
                    self.samples.remove(&(player, DeckSignal::Bpm));
                }
                for (kind, value) in [
                    (DeckSignal::Playing, Signal::Bool(deck.playing)),
                    (DeckSignal::OnAir, Signal::Bool(deck.on_air)),
                    (DeckSignal::Master, Signal::Bool(deck.master)),
                    (DeckSignal::TrackLoaded, Signal::Bool(deck.track_loaded)),
                ] {
                    self.store(player, kind, value, now);
                }
                return pulse;
            }
            SystemEvent::DeckOnAirObserved {
                player,
                on_air,
                source,
            } if self.unique_source(*player) == Some(*source) => {
                if let Some(previous) = self.status.get_mut(player) {
                    if now.saturating_duration_since(*previous) <= STATUS_AGE {
                        *previous = now;
                        self.store(*player, DeckSignal::OnAir, Signal::Bool(*on_air), now);
                    } else {
                        self.clear(*player);
                    }
                }
            }
            SystemEvent::DeckTrackObserved {
                player,
                title,
                artist,
                duration_seconds,
                source,
            } if self.unique_source(*player) == Some(*source) => {
                if title.len() <= 1024 && !title.contains('\0') {
                    self.store(*player, DeckSignal::Title, Signal::Text(title.clone()), now);
                }
                if artist.len() <= 1024 && !artist.contains('\0') {
                    self.store(
                        *player,
                        DeckSignal::Artist,
                        Signal::Text(artist.clone()),
                        now,
                    );
                }
                if duration_seconds.is_finite() && *duration_seconds >= 0.0 {
                    self.store(
                        *player,
                        DeckSignal::Duration,
                        Signal::Number(*duration_seconds),
                        now,
                    );
                }
                if let Some((track, _, _)) = self.track(*player, now) {
                    if self
                        .tracks
                        .insert(*player, track)
                        .is_some_and(|previous| previous != track)
                    {
                        return Some(DeckPulse::TrackChange { player: *player });
                    }
                }
            }
            SystemEvent::DeckPositionUpdate {
                player,
                position_seconds,
                source,
                native,
                ..
            } if source.is_some()
                && self.unique_source(*player) == *source
                && position_seconds.is_finite()
                && *position_seconds >= 0.0 =>
            {
                self.store(
                    *player,
                    if *native {
                        DeckSignal::Position
                    } else {
                        DeckSignal::TeensyPosition
                    },
                    Signal::Number(*position_seconds),
                    now,
                );
            }
            _ => {}
        }
        None
    }
}

fn deck_bindings(document: &GraphDocument) -> Vec<Binding> {
    document
        .nodes
        .iter()
        .filter_map(|node| {
            let signal = match node.kind.as_str() {
                "master_deck_number" => DeckSignal::DeckNumber,
                "deck_bpm" | "master_bpm" => DeckSignal::Bpm,
                "deck_beat" => DeckSignal::Beat,
                "deck_downbeat" => DeckSignal::Downbeat,
                "track_change" => DeckSignal::TrackChange,
                "deck_position" | "master_position" => DeckSignal::Position,
                "teensy_position" | "master_teensy_position" => DeckSignal::TeensyPosition,
                "deck_playing" | "master_playing" => DeckSignal::Playing,
                "deck_on_air" => DeckSignal::OnAir,
                "deck_master" => DeckSignal::Master,
                "deck_track_loaded" => DeckSignal::TrackLoaded,
                "teensy_title" => DeckSignal::Title,
                "teensy_artist" => DeckSignal::Artist,
                "teensy_duration" => DeckSignal::Duration,
                _ => return None,
            };
            let player = (!node.kind.starts_with("master_")).then(|| {
                node.params
                    .get("deck")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(1) as u8
            });
            Some(Binding {
                node: node.id.clone(),
                player,
                signal,
            })
        })
        .collect()
}

type CueBindings = BTreeMap<openkontrol_types::cue::Uuid, Vec<String>>;

fn track_cue_bindings(document: &GraphDocument) -> CueBindings {
    let mut cue_nodes: BTreeMap<openkontrol_types::cue::Uuid, Vec<String>> = BTreeMap::new();
    for node in document
        .nodes
        .iter()
        .filter(|node| node.kind == "track_cue")
    {
        if let Some(id) = node
            .params
            .get("cue_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|id| id.parse().ok())
        {
            cue_nodes.entry(id).or_default().push(node.id.clone());
        }
    }
    cue_nodes
}

fn deck_updates(
    bindings: &[Binding],
    applied: &BTreeMap<String, Signal>,
    inputs: &DeckInputs,
    now: Instant,
    beat: Option<DeckPulse>,
    master: Option<u8>,
) -> (Vec<InputUpdate>, Vec<InputUpdate>) {
    bindings
        .iter()
        .filter_map(|binding| {
            if matches!(
                binding.signal,
                DeckSignal::Beat | DeckSignal::Downbeat | DeckSignal::TrackChange
            ) {
                let eligible = match (binding.signal, beat) {
                    (DeckSignal::Beat, Some(DeckPulse::Beat { player, .. }))
                    | (
                        DeckSignal::Downbeat,
                        Some(DeckPulse::Beat {
                            player,
                            downbeat: true,
                        }),
                    )
                    | (DeckSignal::TrackChange, Some(DeckPulse::TrackChange { player })) => {
                        Some(player) == binding.player
                    }
                    _ => false,
                };
                return eligible.then(|| InputUpdate {
                    node: binding.node.clone(),
                    signal: Some(Signal::Trigger),
                });
            }
            let signal = binding.player.or(master).and_then(|player| {
                if binding.signal == DeckSignal::DeckNumber {
                    Some(Signal::Number(f64::from(player)))
                } else {
                    inputs.read(player, binding.signal, now)
                }
            });
            (applied.get(&binding.node) != signal.as_ref()).then(|| InputUpdate {
                node: binding.node.clone(),
                signal,
            })
        })
        .partition(|update| update.signal.is_none())
}

fn apply_deck_updates(
    runtime: &mut GraphRuntime,
    applied: &mut BTreeMap<String, Signal>,
    updates: Vec<InputUpdate>,
) -> Result<Option<RuntimeFrame>, String> {
    if updates.is_empty() {
        return Ok(None);
    }
    let frame = runtime
        .apply_batch(&updates)
        .map_err(|error| error.to_string())?;
    for update in updates {
        match update.signal {
            Some(Signal::Trigger) => {}
            Some(signal) => {
                applied.insert(update.node, signal);
            }
            None => {
                applied.remove(&update.node);
            }
        }
    }
    Ok(Some(frame))
}

#[derive(serde::Serialize)]
pub(crate) struct CueRehearsalHit {
    cue_id: openkontrol_types::cue::Uuid,
    deck: u8,
    recording_ms: u64,
    position: f64,
}

fn observe_cues(
    inputs: &mut DeckInputs,
    cues: &mut CueEngine,
    event: &SystemEvent,
    now: Instant,
    master: Option<u8>,
    enabled: bool,
) -> Vec<(openkontrol_types::cue::Uuid, CueSample)> {
    let sample = match event {
        SystemEvent::DeckPositionUpdate {
            player,
            source,
            native: true,
            position_seconds,
            details,
        } => {
            if source.is_some() && inputs.unique_source(*player) == *source {
                inputs
                    .native
                    .position(*player, *position_seconds, *details, now);
            }
            return Vec::new();
        }
        SystemEvent::NativeDeckObserved {
            player,
            source,
            status,
        } => {
            let project = cues.project();
            let analyses = project.map_or(&[] as &[TrackAnalysis], |project| {
                project.analyses.as_slice()
            });
            let update = inputs
                .deck_source(*player)
                .filter(|device| device.ip == *source)
                .and_then(|device| {
                    inputs.native.status(
                        *player,
                        device,
                        *status,
                        now,
                        master == Some(*player),
                        analyses,
                    )
                })
                .filter(|(library, _)| {
                    project.is_some_and(|project| {
                        project.media.iter().any(|profile| profile.id == *library)
                    })
                });
            match update {
                Some((_, NativeCueSample::Absolute(sample))) => Some(sample),
                Some((_, NativeCueSample::Grid { previous, current })) => {
                    return cues
                        .observe_grid_crossing(previous, current, enabled)
                        .into_iter()
                        .map(|id| (id, current))
                        .collect();
                }
                None => None,
            }
        }
        SystemEvent::PassiveBeat {
            player,
            source,
            bpm,
            beat,
        } => {
            if inputs.unique_source(*player) == Some(*source) {
                inputs.native.observe_beat(*player, *beat, *bpm, now);
            }
            return Vec::new();
        }
        _ => inputs.cue_sample(event, now, master),
    };
    if let Some(sample) = sample {
        return cues
            .observe(sample, enabled)
            .into_iter()
            .map(|id| (id, sample))
            .collect();
    }
    match event {
        SystemEvent::DeckPositionUpdate { player, .. }
        | SystemEvent::NativeDeckObserved { player, .. }
        | SystemEvent::DeckTrackLoaded { player, .. } => cues.reset_cursor(*player),
        SystemEvent::DeckPause(deck) | SystemEvent::DeckCue(deck) => {
            cues.reset_cursor(deck.player.0)
        }
        SystemEvent::DeviceDisconnected(_) => cues.reset_cursors(),
        _ => {}
    }
    Vec::new()
}

#[derive(serde::Serialize)]
pub(crate) struct RehearsalOutput {
    node: String,
    kind: String,
    count: u64,
    first_ms: Option<u64>,
}

#[derive(serde::Serialize)]
pub(crate) struct CueRehearsal {
    hits: Vec<CueRehearsalHit>,
    graph_revision: Option<u64>,
    planned_outputs: Vec<RehearsalOutput>,
    unavailable_nodes: Vec<String>,
    unconfirmed_native_media: bool,
}

#[derive(serde::Serialize)]
pub(crate) struct RecordedMount {
    mount: Uuid,
    player: u8,
    slot: MediaSlot,
    source: IpAddr,
    first_ms: i64,
}

pub(crate) fn recorded_mounts(
    events: &[openkontrol_recording::RecordedEvent],
) -> Vec<RecordedMount> {
    let Some(first) = events.first() else {
        return Vec::new();
    };
    let mut mounts = BTreeMap::new();
    for entry in events {
        if let SystemEvent::NativeDeckObserved {
            player,
            source,
            status,
        } = entry.event
        {
            for slot in [MediaSlot::Usb, MediaSlot::Sd] {
                if let Some(mount) = status.mount(slot) {
                    mounts.entry(mount).or_insert_with(|| RecordedMount {
                        mount,
                        player,
                        slot,
                        source,
                        first_ms: (entry.timestamp - first.timestamp).num_milliseconds(),
                    });
                }
            }
        }
    }
    let mut mounts: Vec<_> = mounts.into_values().collect();
    mounts.sort_by_key(|mount| (mount.first_ms, mount.player, mount.slot, mount.mount));
    mounts
}

// Pure graph execution. No transport, audio, receiver or show-arming handles
// are created or passed to this object.
struct RehearsalGraph {
    runtime: GraphRuntime,
    bindings: Vec<Binding>,
    applied: BTreeMap<String, Signal>,
    cue_nodes: CueBindings,
    outputs: BTreeMap<String, RehearsalOutput>,
    unavailable_nodes: Vec<String>,
}

impl RehearsalGraph {
    fn new(graph: Deployment) -> Result<Self, String> {
        let document = expand_modules_with_ports(&graph.document, &graph.modules)
            .map_err(|error| error.to_string())?
            .document;
        let runtime = GraphRuntime::new(
            Registry::builtin()
                .compile(&document)
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let mut outputs = BTreeMap::new();
        let mut unavailable_nodes = Vec::new();
        for node in &document.nodes {
            let kind = node.kind.as_str();
            if matches!(
                kind,
                "osc_out_deck_link" | "midi_out_deck_notes" | "ltc_out_deck_chase"
            ) || kind.starts_with("osc_in_")
                || kind.starts_with("midi_in_")
                || kind.starts_with("input_")
            {
                unavailable_nodes.push(node.id.clone());
            } else if kind.starts_with("osc_out_")
                || kind.starts_with("midi_out_")
                || kind == "ltc_out"
            {
                outputs.insert(
                    node.id.clone(),
                    RehearsalOutput {
                        node: node.id.clone(),
                        kind: node.kind.clone(),
                        count: 0,
                        first_ms: None,
                    },
                );
            }
        }
        Ok(Self {
            runtime,
            bindings: deck_bindings(&document),
            applied: BTreeMap::new(),
            cue_nodes: track_cue_bindings(&document),
            outputs,
            unavailable_nodes,
        })
    }

    fn record(&mut self, frame: RuntimeFrame) {
        for (id, values) in &frame.pulsed {
            if let Some(output) = self.outputs.get_mut(id) {
                if values.get("send") == Some(&Signal::Trigger)
                    || values.get("out") == Some(&Signal::Trigger)
                {
                    output.first_ms.get_or_insert(frame.time_ms);
                    output.count += 1;
                }
            }
        }
        for change in frame.changes {
            if change.port.socket == "out" && matches!(change.after, Some(Signal::Number(_))) {
                if let Some(output) = self
                    .outputs
                    .get_mut(&change.port.node)
                    .filter(|out| out.kind == "ltc_out")
                {
                    output.first_ms.get_or_insert(frame.time_ms);
                    output.count += 1;
                }
            }
        }
    }

    fn step(
        &mut self,
        inputs: &DeckInputs,
        now: Instant,
        clock_ms: u64,
        beat: Option<DeckPulse>,
        master: Option<u8>,
        hits: &[(openkontrol_types::cue::Uuid, CueSample)],
    ) -> Result<(), String> {
        let (revoked, active) =
            deck_updates(&self.bindings, &self.applied, inputs, now, beat, master);
        if let Some(frame) = apply_deck_updates(&mut self.runtime, &mut self.applied, revoked)? {
            self.record(frame);
        }
        for frame in self
            .runtime
            .advance_to(clock_ms)
            .map_err(|error| error.to_string())?
        {
            self.record(frame);
        }
        if let Some(frame) = apply_deck_updates(&mut self.runtime, &mut self.applied, active)? {
            self.record(frame);
        }
        for (cue, _) in hits {
            if let Some(nodes) = self.cue_nodes.get(cue) {
                let pulses: Vec<_> = nodes
                    .iter()
                    .map(|node| InputUpdate {
                        node: node.clone(),
                        signal: Some(Signal::Trigger),
                    })
                    .collect();
                let frame = self
                    .runtime
                    .apply_batch(&pulses)
                    .map_err(|error| error.to_string())?;
                self.record(frame);
            }
        }
        Ok(())
    }
}

pub(crate) fn rehearse_cues(
    project: CueProject,
    events: &[openkontrol_recording::RecordedEvent],
    policy: MasterPolicy,
    deployment: Option<(u64, Deployment)>,
    media: BTreeMap<Uuid, Uuid>,
) -> Result<CueRehearsal, String> {
    let mounts = recorded_mounts(events);
    let mut unbound = BTreeMap::new();
    for (mount, library) in media {
        let profile = project
            .media
            .iter()
            .find(|profile| profile.id == library)
            .ok_or("Select a media profile from the cue draft")?;
        if !mounts.iter().any(|entry| entry.mount == mount) {
            return Err("The selected mount is absent from this recording".into());
        }
        unbound.insert(mount, profile.clone());
    }
    let has_mappings = !unbound.is_empty();
    let all_mounts_mapped = mounts
        .iter()
        .all(|mount| unbound.contains_key(&mount.mount));
    let mut cues = CueEngine::default();
    cues.install(project).map_err(str::to_owned)?;
    let first = events.first().map(|entry| entry.timestamp);
    let graph_revision = deployment.as_ref().map(|(revision, _)| *revision);
    let mut graph = deployment
        .map(|(_, graph)| RehearsalGraph::new(graph))
        .transpose()?;
    let origin = Instant::now();
    let mut inputs = DeckInputs::default();
    let mut previous = Duration::ZERO;
    let mut selector = MasterRouter::default();
    selector.policy = policy;
    let mut result = Vec::new();
    let mut has_native_tracks = false;
    for entry in events {
        let offset = (entry.timestamp - first.unwrap_or(entry.timestamp))
            .to_std()
            .map_err(|_| "Recording timestamps went backwards")?;
        if offset < previous {
            return Err("Recording timestamps went backwards".into());
        }
        previous = offset;
        let now = origin
            .checked_add(offset)
            .ok_or("Recording exceeds the rehearsal time range")?;
        let beat = inputs.observe(&entry.event, now);
        let prior_master = selector.selected;
        let master = selector.reconcile(&inputs.master_observations(now), now);
        if prior_master != master {
            cues.invalidate_master();
            inputs.native.invalidate_grid_master();
        }
        let hits = observe_cues(&mut inputs, &mut cues, &entry.event, now, master, true);
        if let SystemEvent::NativeDeckObserved {
            player,
            source,
            status,
        } = &entry.event
        {
            has_native_tracks |= status.track.is_some();
            if has_mappings && inputs.unique_source(*player) == Some(*source) {
                for slot in [MediaSlot::Usb, MediaSlot::Sd] {
                    if let Some(mount) = status.mount(slot) {
                        if let Some(profile) = unbound.get(&mount) {
                            if inputs
                                .native
                                .bind(*player, slot, mount, Some(profile.clone()), now)
                                .is_ok()
                            {
                                unbound.remove(&mount);
                            }
                        }
                    }
                }
            }
        }
        let clock_ms = offset.as_millis() as u64;
        if let Some(graph) = &mut graph {
            graph.step(&inputs, now, clock_ms, beat, master, &hits)?;
        }
        result.extend(hits.into_iter().map(|(cue_id, sample)| CueRehearsalHit {
            cue_id,
            deck: sample.deck,
            recording_ms: clock_ms,
            position: sample.seconds,
        }));
    }
    let (planned_outputs, unavailable_nodes) = graph
        .map(|graph| {
            (
                graph.outputs.into_values().collect(),
                graph.unavailable_nodes,
            )
        })
        .unwrap_or_default();
    Ok(CueRehearsal {
        hits: result,
        graph_revision,
        planned_outputs,
        unavailable_nodes,
        unconfirmed_native_media: has_native_tracks
            && (mounts.is_empty() || !all_mounts_mapped || !unbound.is_empty()),
    })
}

struct RunningGraph {
    runtime: GraphRuntime,
    bindings: Vec<Binding>,
    trace: VecDeque<RuntimeFrame>,
    applied: BTreeMap<String, Signal>,
    started: Instant,
    document: GraphDocument,
    compiled_document: GraphDocument,
    modules: Vec<ModuleDefinition>,
    instance_outputs: BTreeMap<String, BTreeMap<String, PortRef>>,
    outputs_blocked: bool,
    cue_nodes: BTreeMap<openkontrol_types::cue::Uuid, Vec<String>>,
    osc: StudioOsc,
    has_deck_osc: bool,
    has_deck_midi: bool,
    midi: StudioMidi,
    ltc: Option<StudioLtc>,
    epoch: Option<u64>,
}

impl RunningGraph {
    fn sync(
        &mut self,
        inputs: &DeckInputs,
        now: Instant,
        beat: Option<DeckPulse>,
        master: Option<u8>,
        show: &ShowGate,
    ) -> Result<(), String> {
        let (revoked, updates) =
            deck_updates(&self.bindings, &self.applied, inputs, now, beat, master);
        // Cancel source-driven deadlines before dispatching due frames on source loss.
        self.apply_updates(revoked, show, now)?;
        self.advance(now, show)?;
        self.apply_updates(updates, show, now)
    }

    fn apply_updates(
        &mut self,
        updates: Vec<InputUpdate>,
        show: &ShowGate,
        now: Instant,
    ) -> Result<(), String> {
        if let Some(frame) = apply_deck_updates(&mut self.runtime, &mut self.applied, updates)? {
            self.process(frame, show, now)?;
        }
        Ok(())
    }

    fn advance(&mut self, now: Instant, show: &ShowGate) -> Result<(), String> {
        let elapsed = now.saturating_duration_since(self.started).as_millis() as u64;
        for frame in self
            .runtime
            .advance_to(elapsed)
            .map_err(|error| error.to_string())?
        {
            self.process(frame, show, now)?;
        }
        Ok(())
    }

    fn reset(&mut self) -> Result<(), GraphError> {
        if let Some(ltc) = &self.ltc {
            ltc.clear();
        }
        let frame = self.runtime.reset()?;
        self.applied.clear();
        self.record(frame);
        Ok(())
    }

    fn process(
        &mut self,
        frame: RuntimeFrame,
        show: &ShowGate,
        now: Instant,
    ) -> Result<(), String> {
        if self.outputs_blocked {
            self.record(frame);
            return Ok(());
        }
        let result = self
            .osc
            .send(&frame, show, self.epoch, now)
            .and_then(|()| self.midi.send(&frame, show, self.epoch, now))
            .and_then(|()| {
                self.ltc
                    .as_ref()
                    .map_or(Ok(()), |ltc| ltc.publish(&frame, now, self.epoch))
            });
        self.record(frame);
        result
    }

    fn cycle(
        &mut self,
        inputs: &mut DeckInputs,
        now: Instant,
        beat: Option<DeckPulse>,
        master: Option<u8>,
        show: &ShowGate,
        subscription: &mut Subscription,
        cues: Vec<openkontrol_types::cue::Uuid>,
    ) -> Result<(), String> {
        let epoch = if self.osc.has_outputs()
            || self.has_deck_osc
            || self.has_deck_midi
            || self.midi.has_outputs()
            || self.ltc.is_some()
            || !self.cue_nodes.is_empty()
        {
            show.armed_epoch()
        } else {
            None
        };
        if epoch != self.epoch {
            self.epoch = epoch;
            if epoch.is_some() {
                subscription.discard_pending();
                inputs.reset_for_arming();
            }
            self.osc.clear_inputs()?;
            self.midi.clear_inputs()?;
            self.reset().map_err(|error| error.to_string())?;
            return self.sync(inputs, now, None, None, show);
        }
        self.sync(inputs, now, beat, master, show)?;
        for cue in cues {
            if let Some(nodes) = self.cue_nodes.get(&cue) {
                let updates: Vec<_> = nodes
                    .iter()
                    .map(|node| InputUpdate {
                        node: node.clone(),
                        signal: Some(Signal::Trigger),
                    })
                    .collect();
                let frame = self
                    .runtime
                    .apply_batch(&updates)
                    .map_err(|error| error.to_string())?;
                self.process(frame, show, now)?;
            }
        }
        let mut batches = self.osc.read()?;
        batches.extend(self.midi.read(now)?);
        for batch in batches {
            let frame = self
                .runtime
                .apply_batch(&batch)
                .map_err(|error| error.to_string())?;
            self.process(frame, show, now)?;
        }
        Ok(())
    }

    fn record(&mut self, frame: RuntimeFrame) {
        if frame.changes.is_empty() {
            return;
        }
        if self.trace.len() == TRACE_FRAMES {
            self.trace.pop_front();
        }
        self.trace.push_back(frame);
    }
}

use crate::deployment_store::{Deployment, DeploymentRecord, DeploymentStore};
use crate::master_router::{MasterDeck, MasterPolicy, MasterRouter};

#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallMode {
    Deploy,
    Restore,
    Rollback,
}

#[derive(Default)]
struct StudioState {
    generation: u64,
    graph: Option<RunningGraph>,
    inputs: DeckInputs,
    last_error: Option<String>,
    cues: CueEngine,
    cue_revision: u64,
    deployment: DeploymentRecord,
    master: MasterRouter,
    master_epoch: Option<u64>,
    restoring: bool,
    restore_error: Option<String>,
}

#[derive(serde::Serialize)]
struct CueCheck<'a> {
    id: Uuid,
    name: &'a str,
    deck: Option<u8>,
    ready: bool,
    detail: &'static str,
}

impl StudioState {
    fn analyses(&self) -> &[TrackAnalysis] {
        self.cues
            .project()
            .map_or(&[], |project| project.analyses.as_slice())
    }

    fn cue_checks(&self, now: Instant) -> Vec<CueCheck<'_>> {
        let Some(graph) = &self.graph else {
            return Vec::new();
        };
        let project = self.cues.project();
        graph
            .cue_nodes
            .keys()
            .map(|&id| {
                let cue = project.and_then(|project| project.cues.iter().find(|cue| cue.id == id));
                let deck = cue.and_then(|cue| cue.deck.or(self.master.selected));
                let detail = (|| {
                    if graph.outputs_blocked {
                        return Err("Recover the installed graph in Active routes");
                    }
                    let cue = cue.ok_or("Install a cue project containing this cue ID")?;
                    let deck = deck.ok_or("Waiting for a stable master deck")?;
                    let actual = match self.inputs.native.track(deck, now, self.analyses()) {
                        Ok(track) => {
                            if !project.is_some_and(|project| {
                                project.media.iter().any(|entry| entry.id == track.library)
                            }) {
                                return Err(
                                    "Install the confirmed media profile with this cue project",
                                );
                            }
                            if track.position.is_none() {
                                return Err("Waiting for a verified CDJ playhead");
                            }
                            if track.analysis_mismatch {
                                return Err(
                                    "The live track length differs from the imported analysis",
                                );
                            }
                            if track.grid_position && matches!(cue.point, CuePoint::Seconds(_)) {
                                return Err("Time cues need an absolute CDJ playhead");
                            }
                            track.id
                        }
                        Err(reason) => {
                            let (track, _, _) = self.inputs.track(deck, now).ok_or(reason)?;
                            self.inputs
                                .read(deck, DeckSignal::TeensyPosition, now)
                                .ok_or("Waiting for the simulator playhead")?;
                            track
                        }
                    };
                    if cue.track != actual {
                        return Err("Waiting for this cue’s track");
                    }
                    Ok("Track and playhead available")
                })();
                CueCheck {
                    id,
                    name: cue.map_or("Unassigned cue", |cue| cue.name.as_str()),
                    deck,
                    ready: detail.is_ok(),
                    detail: detail.unwrap_or_else(|reason| reason),
                }
            })
            .collect()
    }
}

pub(crate) struct GraphStudio {
    show: Arc<ShowGate>,
    state: Mutex<StudioState>,
    wake: tokio::sync::Notify,
    osc_api: Arc<OscApi>,
    osc_enabled: bool,
    midi_enabled: bool,
    midi_routing: Arc<openkontrol_midi_api::MidiRouting>,
    midi_status: Arc<Mutex<openkontrol_types::outputs::MidiRuntime>>,
    smpte: Option<Arc<SmpteApi>>,
    deployment_store: Option<DeploymentStore>,
}

impl GraphStudio {
    pub(crate) fn new(
        show: Arc<ShowGate>,
        osc_api: Arc<OscApi>,
        osc_enabled: bool,
        midi_enabled: bool,
        midi_routing: Arc<openkontrol_midi_api::MidiRouting>,
        midi_status: Arc<Mutex<openkontrol_types::outputs::MidiRuntime>>,
        smpte: Option<Arc<SmpteApi>>,
        deployment_store: Result<DeploymentStore, String>,
    ) -> Self {
        show.block_arming_for_restore();
        let mut state = StudioState::default();
        let deployment_store = match deployment_store {
            Ok(store) => {
                match store.load() {
                    Ok(Some(record)) => {
                        state.generation = record.revision;
                        if let Some(project) = record.cues.clone() {
                            if let Err(error) = state.cues.install(project) {
                                state.restore_error = Some(error.into());
                            }
                        }
                        state.master.policy = record.master;
                        state.deployment = record;
                    }
                    Ok(None) => {}
                    Err(error) => state.restore_error = Some(error),
                }
                Some(store)
            }
            Err(error) => {
                state.restore_error = Some(error);
                None
            }
        };
        state.restoring = state.restore_error.is_none();
        Self {
            show,
            state: Mutex::new(state),
            wake: tokio::sync::Notify::new(),
            osc_api,
            osc_enabled,
            midi_enabled,
            midi_routing,
            midi_status,
            smpte,
            deployment_store,
        }
    }

    fn store(&self) -> Result<&DeploymentStore, String> {
        self.deployment_store
            .as_ref()
            .ok_or("Deployment storage is unavailable")
            .map_err(str::to_owned)
    }

    pub(crate) fn bootstrap(&self, legacy: Result<Option<Deployment>, String>) {
        let (revision, plan, mode) = {
            let mut state = self.state.lock().unwrap();
            if !state.restoring {
                return;
            }
            let (plan, mode) = match &state.deployment.active {
                Some(saved) => (Some(saved.clone()), InstallMode::Restore),
                None if state.deployment.revision == 0 => match legacy {
                    Ok(plan) => (plan, InstallMode::Deploy),
                    Err(error) => {
                        state.restoring = false;
                        state.restore_error = Some(error);
                        return;
                    }
                },
                None => (None, InstallMode::Restore),
            };
            let Some(plan) = plan else {
                state.restoring = false;
                self.show.release_restore_block();
                return;
            };
            (state.generation, plan, mode)
        };
        if let Err(error) = self.install_plan(plan, Some(revision), mode) {
            let mut state = self.state.lock().unwrap();
            if state.restoring && state.generation == revision {
                tracing::warn!(%error, "Could not restore Graph Studio");
                state.restoring = false;
                state.restore_error = Some(error);
            }
        }
    }

    pub(crate) fn retry_restore(&self, generation: u64) -> Result<u64, String> {
        let saved = self
            .state
            .lock()
            .unwrap()
            .deployment
            .active
            .clone()
            .ok_or("There is no saved active graph")?;
        self.install_plan(saved, Some(generation), InstallMode::Restore)
    }

    pub(crate) fn rollback(&self, generation: u64) -> Result<u64, String> {
        let saved = self
            .state
            .lock()
            .unwrap()
            .deployment
            .previous
            .clone()
            .ok_or("There is no previous deployment")?;
        self.install_plan(saved, Some(generation), InstallMode::Rollback)
    }

    pub(crate) async fn run(&self, mut events: Subscription) {
        use tokio::sync::broadcast::error::RecvError;
        let mut expires = tokio::time::interval(Duration::from_millis(100));
        expires.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut osc_poll = tokio::time::interval(Duration::from_millis(4));
        osc_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let polls_inputs = self
                .state
                .lock()
                .unwrap()
                .graph
                .as_ref()
                .is_some_and(|graph| graph.osc.polls_inputs() || graph.midi.polls_inputs());
            let deadline = self.state.lock().unwrap().graph.as_ref().and_then(|graph| {
                graph
                    .runtime
                    .next_deadline()
                    .map(|ms| graph.started + Duration::from_millis(ms))
            });
            let wait = async {
                if let Some(deadline) = deadline {
                    tokio::time::sleep_until(deadline.into()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            let event = tokio::select! {
                biased;
                event = events.recv() => Some(event),
                _ = wait => None,
                _ = expires.tick() => None,
                _ = osc_poll.tick(), if polls_inputs => None,
                _ = self.wake.notified() => None,
            };
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            let lagged = matches!(event, Some(Err(_)));
            let beat = match &event {
                Some(Ok(event)) => state.inputs.observe(event, now),
                Some(Err(_)) => {
                    state.inputs = DeckInputs::default();
                    None
                }
                None => None,
            };
            let epoch = self.show.armed_epoch();
            if state.master_epoch != epoch || lagged {
                state.master_epoch = epoch;
                state.master.reset();
            }
            let observations = state.inputs.master_observations(now);
            let prior_master = state.master.selected;
            let master = state.master.reconcile(&observations, now);
            if prior_master != master {
                state.cues.invalidate_master();
                state.inputs.native.invalidate_grid_master();
            }
            let armed = epoch.is_some_and(|epoch| {
                state
                    .graph
                    .as_ref()
                    .is_some_and(|graph| graph.epoch == Some(epoch) && !graph.outputs_blocked)
            });
            let hits = match &event {
                Some(Ok(event)) => {
                    let StudioState { inputs, cues, .. } = &mut *state;
                    observe_cues(inputs, cues, event, now, master, armed)
                        .into_iter()
                        .map(|(id, _)| id)
                        .collect()
                }
                _ => Vec::new(),
            };
            if !armed || lagged {
                state.cues.reset_cursors();
            }
            let StudioState {
                graph,
                inputs,
                last_error,
                ..
            } = &mut *state;
            if let Some(graph) = graph {
                let prior_epoch = graph.epoch;
                let result = if lagged {
                    graph.outputs_blocked = true;
                    graph.osc.disable_output();
                    graph.midi.disable_output();
                    self.osc_api.suspend_studio_transport();
                    self.midi_routing.set_graph_epoch(None);
                    graph.reset().map_err(|error| error.to_string())
                } else {
                    graph
                        .cycle(inputs, now, beat, master, &self.show, &mut events, hits)
                        .and_then(|()| match (graph.epoch, &graph.ltc, &event) {
                            (Some(epoch), Some(ltc), Some(Ok(event)))
                                if Some(epoch) == prior_epoch && !graph.outputs_blocked =>
                            {
                                ltc.observe_deck(event, now, epoch)
                            }
                            _ => Ok(()),
                        })
                };
                if graph.has_deck_osc && !graph.outputs_blocked && !lagged && result.is_ok() {
                    self.osc_api.set_studio_epoch(graph.epoch);
                }
                if graph.has_deck_midi && !graph.outputs_blocked && !lagged && result.is_ok() {
                    self.midi_routing.set_graph_epoch(graph.epoch);
                }
                if let Err(error) = result {
                    *last_error = Some(error);
                    graph.outputs_blocked = true;
                    graph.osc.disable_output();
                    graph.midi.disable_output();
                    self.osc_api.suspend_studio_transport();
                    self.midi_routing.set_graph_epoch(None);
                    // A faulty graph must not continue with stale values or timers.
                    let _ = graph.reset();
                } else if lagged {
                    *last_error = Some(
                        "Event stream interrupted. Cleared graph inputs and pending timers.".into(),
                    );
                }
            }
            if matches!(event, Some(Err(RecvError::Closed))) {
                break;
            }
        }
    }

    pub(crate) fn install(
        &self,
        document: GraphDocument,
        modules: Vec<ModuleDefinition>,
        expected_generation: Option<u64>,
    ) -> Result<u64, String> {
        self.install_plan(
            Deployment { document, modules },
            expected_generation,
            InstallMode::Deploy,
        )
    }

    fn install_plan(
        &self,
        deployment: Deployment,
        expected_generation: Option<u64>,
        mode: InstallMode,
    ) -> Result<u64, String> {
        let store = self.store()?;
        let Deployment { document, modules } = deployment.clone();
        let expanded =
            expand_modules_with_ports(&document, &modules).map_err(|error| error.to_string())?;
        let compiled_document = expanded.document;
        let plan = Registry::builtin()
            .compile(&compiled_document)
            .map_err(|error| error.to_string())?;
        let bindings = deck_bindings(&compiled_document);
        let runtime = GraphRuntime::new(plan).map_err(|error| error.to_string())?;
        let _guard = self.show.begin_handover().map_err(str::to_owned)?;
        let mut state = self.state.lock().unwrap();
        if expected_generation.is_some_and(|expected| expected != state.generation) {
            return Err(
                "Running graph changed. Check Active routes and retry while disarmed.".into(),
            );
        }
        let osc = StudioOsc::prepare(
            &compiled_document,
            state.graph.as_ref().map(|graph| &graph.osc),
            self.osc_enabled,
        )?;
        let deck_midi = compiled_document
            .nodes
            .iter()
            .find_map(openkontrol_types::graph::deck_midi_binding)
            .map(|(port, deck)| openkontrol_midi_api::DeckMidiRoute {
                port: port.into(),
                deck,
            });
        if deck_midi.is_some() && !self.midi_enabled {
            return Err("MIDI is disabled in bridge settings".into());
        }
        self.midi_routing
            .validate_graph_route(deck_midi.as_ref())
            .map_err(str::to_owned)?;
        let midi_route = self.midi_routing.route();
        let reserved_ports: Vec<_> = [midi_route.as_ref(), deck_midi.as_ref()]
            .into_iter()
            .flatten()
            .map(|route| route.port.as_str())
            .collect();
        let midi = StudioMidi::prepare(
            &compiled_document,
            state.graph.as_ref().map(|graph| &graph.midi),
            self.midi_enabled,
            &reserved_ports,
        )?;
        let transport: Vec<_> = compiled_document
            .nodes
            .iter()
            .filter_map(openkontrol_types::graph::deck_osc_binding)
            .collect();
        if !self.osc_enabled && !transport.is_empty() {
            return Err("OSC is disabled in bridge settings".into());
        }
        let ltc = StudioLtc::prepare(
            &compiled_document,
            state.graph.as_ref().and_then(|graph| graph.ltc.as_ref()),
            self.smpte.as_ref(),
        )?;
        let cue_nodes = track_cue_bindings(&compiled_document);
        let mut candidate = RunningGraph {
            runtime,
            bindings,
            trace: VecDeque::new(),
            applied: BTreeMap::new(),
            started: Instant::now(),
            document,
            compiled_document,
            modules,
            instance_outputs: expanded.instance_outputs,
            outputs_blocked: false,
            cue_nodes,
            osc,
            has_deck_osc: !transport.is_empty(),
            has_deck_midi: deck_midi.is_some(),
            midi,
            ltc,
            epoch: None,
        };
        candidate.sync(
            &state.inputs,
            Instant::now(),
            None,
            state.master.selected,
            &self.show,
        )?;
        let record = match mode {
            InstallMode::Restore => state.deployment.clone(),
            InstallMode::Deploy => state.deployment.replace(Some(deployment))?,
            InstallMode::Rollback => state.deployment.roll_back()?,
        };
        self.osc_api
            .commit_studio_routes(candidate.osc.addresses(), transport, || {
                if mode != InstallMode::Restore {
                    store.save(&record).map_err(anyhow::Error::msg)?;
                }
                Ok(())
            })
            .map_err(|error| error.to_string())?;
        if let Some(ltc) = &candidate.ltc {
            ltc.clear();
        }
        self.midi_routing.install_graph_route(deck_midi);
        if mode == InstallMode::Rollback {
            match record.cues.clone() {
                Some(cues) => state
                    .cues
                    .install(cues)
                    .expect("validated rollback cue project"),
                None => state.cues.clear_project(),
            }
            state.cue_revision = state.cue_revision.wrapping_add(1);
            state.master.policy = record.master;
            state.master.reset();
        }
        state.generation = record.revision;
        state.deployment = record;
        state.graph = Some(candidate);
        state.last_error = None;
        state.restoring = false;
        state.restore_error = None;
        self.show.release_restore_block();
        self.wake.notify_one();
        Ok(state.generation)
    }

    pub(crate) fn stop(&self, generation: u64) -> Result<(), String> {
        let _guard = self.show.begin_handover().map_err(str::to_owned)?;
        let mut state = self.state.lock().unwrap();
        if state.generation != generation {
            return Err("Running graph changed".into());
        }
        let record = state.deployment.replace(None)?;
        self.osc_api
            .commit_studio_routes(Default::default(), Vec::new(), || {
                self.store()
                    .and_then(|store| store.save(&record))
                    .map_err(anyhow::Error::msg)
            })
            .map_err(|error| error.to_string())?;
        self.midi_routing.install_graph_route(None);
        state.graph = None;
        state.generation = record.revision;
        state.deployment = record;
        state.last_error = None;
        state.restoring = false;
        state.restore_error = None;
        self.show.release_restore_block();
        self.wake.notify_one();
        Ok(())
    }

    pub(crate) fn input(
        &self,
        generation: u64,
        node: String,
        signal: Signal,
    ) -> Result<(), String> {
        let _guard = self.show.begin_handover().map_err(str::to_owned)?;
        let mut state = self.state.lock().unwrap();
        if state.generation != generation {
            return Err("Running graph changed".into());
        }
        let graph = state.graph.as_mut().ok_or("No running graph")?;
        if !graph
            .compiled_document
            .nodes
            .iter()
            .any(|entry| entry.id == node && entry.kind.starts_with("input_"))
        {
            return Err("This socket is driven by an integration source".into());
        }
        graph.advance(Instant::now(), &self.show)?;
        let frame = graph
            .runtime
            .apply(&node, signal)
            .map_err(|error| error.to_string())?;
        graph.record(frame);
        self.wake.notify_one();
        Ok(())
    }

    pub(crate) fn rehearsal_context(&self) -> (MasterPolicy, Option<(u64, Deployment)>) {
        let state = self.state.lock().unwrap();
        let plan = state.graph.as_ref().map(|graph| {
            (
                state.generation,
                Deployment {
                    document: graph.document.clone(),
                    modules: graph.modules.clone(),
                },
            )
        });
        (state.master.policy, plan)
    }

    #[cfg(test)]
    pub(crate) fn master_policy(&self) -> MasterPolicy {
        self.state.lock().unwrap().master.policy
    }

    pub(crate) fn exchange_master_policy(
        &self,
        generation: u64,
        policy: MasterPolicy,
    ) -> Result<(), String> {
        policy.validate().map_err(str::to_owned)?;
        let _guard = self.show.begin_handover().map_err(str::to_owned)?;
        let mut state = self.state.lock().unwrap();
        if state.restoring || state.restore_error.is_some() || generation != state.generation {
            return Err("Deployment changed or is awaiting recovery".into());
        }
        let mut record = state.deployment.clone();
        record.master = policy;
        self.store()?.save(&record)?;
        state.deployment = record;
        state.master.policy = policy;
        state.master.reset();
        state.cues.reset_cursors();
        self.wake.notify_one();
        Ok(())
    }

    pub(crate) fn cue_project(&self, project: CueProject) -> Result<(), String> {
        let _guard = self.show.begin_handover().map_err(str::to_owned)?;
        let mut state = self.state.lock().unwrap();
        project.validate().map_err(str::to_owned)?;
        if state.restoring || state.restore_error.is_some() {
            return Err("Resolve the saved deployment before applying a cue project".into());
        }
        let mut record = state.deployment.clone();
        record.cues = Some(project.clone());
        self.store()?.save(&record)?;
        state.deployment = record;
        if let Some(graph) = state.graph.as_mut() {
            graph.reset().map_err(|error| error.to_string())?;
        }
        state.cues.install(project).map_err(str::to_owned)?;
        state.cue_revision = state.cue_revision.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn cue_installed_project(&self) -> Option<CueProject> {
        self.state.lock().unwrap().cues.project().cloned()
    }

    pub(crate) fn cue_track_analysis(&self, track: Uuid) -> Option<TrackAnalysis> {
        self.state.lock().unwrap().cues.analysis(track).cloned()
    }

    pub(crate) fn cue_live_tracks(&self) -> serde_json::Value {
        let state = self.state.lock().unwrap();
        let analyses = state.analyses();
        let now = Instant::now();
        let tracks: Vec<_> = (1..=6)
            .filter_map(|deck| state.inputs.native.track(deck, now, analyses).ok())
            .filter(|track| {
                !track.analysis_mismatch
                    && analyses.iter().any(|analysis| analysis.track == track.id)
            })
            .collect();
        serde_json::json!({ "revision": state.cue_revision, "tracks": tracks })
    }

    pub(crate) fn cue_state(&self) -> serde_json::Value {
        let state = self.state.lock().unwrap();
        let now = Instant::now();
        let tracks: Vec<_> = (1..=6).filter_map(|deck| {
                state.inputs.native.track(deck, now, state.analyses()).ok().map(|track| serde_json::json!(track)).or_else(|| {
                let (id, title, duration) = state.inputs.track(deck, now)?;
                Some(serde_json::json!({ "deck": deck, "id": id, "title": title, "duration": duration }))
            })
        }).collect();
        serde_json::json!({
            "tracks": tracks,
            "project": state.cues.project().map(|project| serde_json::json!({
                "version": project.version, "name": project.name, "cues": project.cues, "media": project.media,
            })),
            "revision": state.cue_revision,
            "mounts": state.inputs.native.mounts(now),
        })
    }

    pub(crate) fn bind_cue_media(
        &self,
        player: u8,
        slot: MediaSlot,
        mount: Uuid,
        profile: Option<CueMediaProfile>,
    ) -> Result<(), String> {
        let _guard = self.show.begin_handover().map_err(str::to_owned)?;
        let mut state = self.state.lock().unwrap();
        if state.restoring || state.restore_error.is_some() {
            return Err("Resolve the saved deployment before confirming media".into());
        }
        state
            .inputs
            .native
            .bind(player, slot, mount, profile, Instant::now())
            .map_err(str::to_owned)?;
        state.cues.reset_cursors();
        Ok(())
    }

    pub(crate) fn route_overview(&self) -> serde_json::Value {
        use openkontrol_types::graph::{
            deck_midi_binding, deck_osc_binding, ltc_binding, midi_binding, osc_binding,
            MidiBindingKind, OscBinding,
        };

        let state = self.state.lock().unwrap();
        let transport = self.osc_api.transport_routes();
        let smpte = self.smpte.as_ref().map(|service| service.status());
        let midi_status = self.midi_status.lock().unwrap();
        let midi_connected =
            |port: &str| midi_status.connected && midi_status.endpoint.as_deref() == Some(port);
        let mut routes = Vec::new();
        if let Some(graph) = &state.graph {
            for node in &graph.compiled_document.nodes {
                let mut reserve = None;
                let mut primary = None;
                let (protocol, target, ready, required): (&str, String, bool, &[&str]) =
                    if let Some(binding) = deck_osc_binding(node) {
                        let address = binding.primary.to_string();
                        let info = transport.iter().find(|route| route.primary == address);
                        primary = Some(address.clone());
                        reserve = binding.reserve.map(|target| target.to_string());
                        (
                            "Deck OSC",
                            info.and_then(|route| route.selected.clone())
                                .unwrap_or(address),
                            info.is_some_and(|route| route.ready),
                            &[],
                        )
                    } else if let Some(OscBinding::Output {
                        host,
                        port,
                        path,
                        signal_type,
                    }) = osc_binding(node)
                    {
                        let required: &[&str] =
                            if signal_type == openkontrol_types::graph::SignalType::Trigger {
                                &["in"]
                            } else {
                                &["in", "trigger"]
                            };
                        ("OSC", format!("{host}:{port}{path}"), true, required)
                    } else if let Some((port, deck)) = deck_midi_binding(node) {
                        (
                            "MIDI beat notes",
                            format!("{port} · Deck {deck}"),
                            midi_connected(port),
                            &[],
                        )
                    } else if let Some(binding) = midi_binding(node) {
                        let (protocol, detail, required): (&str, String, &[&str]) = match binding
                            .kind
                        {
                            MidiBindingKind::OutNote { note, .. } => (
                                "MIDI",
                                format!("channel {}, note {note}", binding.channel),
                                &["in"],
                            ),
                            MidiBindingKind::OutCc { controller } => (
                                "MIDI",
                                format!("channel {}, CC {controller}", binding.channel),
                                &["in", "trigger"],
                            ),
                            MidiBindingKind::OutClock => ("MIDI Clock", "24 PPQN".into(), &["in"]),
                            _ => continue,
                        };
                        (
                            protocol,
                            format!("{} · {detail}", binding.port),
                            true,
                            required,
                        )
                    } else if let Some(binding) = ltc_binding(node) {
                        let source = binding
                            .deck
                            .map(|(deck, native)| {
                                let origin = if native { "DJ Link" } else { "Teensy" };
                                format!(" · {origin} deck {deck}")
                            })
                            .unwrap_or_default();
                        (
                            "LTC",
                            format!("{} · {} fps{source}", binding.device, binding.frame_rate),
                            smpte
                                .as_ref()
                                .is_some_and(|status| status.studio && status.running),
                            if binding.deck.is_some() {
                                &[]
                            } else {
                                &["seconds", "playing"]
                            },
                        )
                    } else {
                        continue;
                    };
                let wired = required.iter().all(|socket| {
                    graph
                        .compiled_document
                        .edges
                        .iter()
                        .any(|edge| edge.to.node == node.id && edge.to.socket == *socket)
                });
                let status = if graph.outputs_blocked {
                    "Faulted"
                } else if !wired {
                    "Disconnected"
                } else if !ready {
                    "Unavailable"
                } else if graph.epoch.is_none() || graph.epoch != self.show.armed_epoch() {
                    "Disarmed"
                } else if protocol == "LTC"
                    && !smpte.as_ref().is_some_and(|status| status.signal_active)
                {
                    "Waiting for position"
                } else {
                    "Armed"
                };
                let detail = (protocol == "MIDI beat notes" && !ready).then(|| {
                    midi_status
                        .last_error
                        .as_deref()
                        .unwrap_or("Waiting for the MIDI port")
                });
                routes.push(serde_json::json!({
                    "node": node.id, "protocol": protocol, "target": target, "primary": primary,
                    "reserve": reserve, "status": status, "detail": detail,
                }));
            }
        }
        let legacy_midi = self.midi_routing.route().filter(|_| !self.midi_routing.graph_managed()).map(|route| {
            serde_json::json!({ "target": route.port, "deck": route.deck, "connected": midi_connected(&route.port),
                "error": midi_status.last_error })
        });
        serde_json::json!({
            "installed": state.graph.is_some(),
            "revision": state.generation,
            "restoring": state.restoring,
            "restore_error": state.restore_error,
            "can_retry_restore": state.restore_error.is_some() && state.deployment.active.is_some(),
            "can_rollback": state.deployment.previous.is_some(),
            "master": {
                "selected": state.master.selected,
                "candidate": state.master.pending_deck(),
                "policy": state.master.policy,
            },
            "legacy_midi": legacy_midi,
            "error": state.last_error,
            "routes": routes,
            "cue_checks": state.cue_checks(Instant::now()),
            "transport": transport.into_iter().filter(|route| !route.graph_managed).collect::<Vec<_>>(),
            "ltc_defaults": self.smpte.as_ref().map(|service| serde_json::json!({
                "device": service.default_device(), "rate": service.default_frame_rate()
            })),
            "legacy_ltc": smpte.filter(|status| !status.studio && (status.running || status.native_deck.is_some() || status.simulator_deck.is_some())),
        })
    }

    pub(crate) fn inspect(&self) -> serde_json::Value {
        let state = self.state.lock().unwrap();
        let graph = state.graph.as_ref();
        let values = graph.map(|graph| {
            let source = graph.runtime.snapshot();
            let mut visible = source.clone();
            for (instance, ports) in &graph.instance_outputs {
                let outputs = ports
                    .iter()
                    .filter_map(|(alias, port)| {
                        source
                            .get(&port.node)?
                            .get(&port.socket)
                            .map(|signal| (alias.clone(), signal.clone()))
                    })
                    .collect();
                visible.insert(instance.clone(), outputs);
            }
            visible
        });
        let generation = state.generation;
        let document = graph.map(|graph| graph.document.clone());
        let modules = graph.map(|graph| graph.modules.clone());
        let trace = graph.map(|graph| graph.trace.clone());
        let elapsed_ms = graph.map(|graph| graph.started.elapsed().as_millis() as u64);
        let outputs_blocked = graph.is_some_and(|graph| graph.outputs_blocked);
        let error = state.last_error.clone();
        let restoring = state.restoring;
        let restore_error = state.restore_error.clone();
        drop(state);
        serde_json::json!({ "generation": generation, "document": document,
            "values": values, "modules": modules, "trace": trace, "error": error,
            "elapsed_ms": elapsed_ms, "outputs_blocked": outputs_blocked,
            "restoring": restoring, "restore_error": restore_error,
        })
    }
}

#[cfg(test)]
mod input_node_tests {
    use super::*;
    use openkontrol_types::{deck::DeckState, PlayerId};

    #[test]
    fn installed_graph_restores_independently_and_rollback_respects_arming() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let directory = std::env::temp_dir().join(format!(
            "openkontrol-studio-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let reopen = || {
            let show = Arc::new(ShowGate::new(true));
            let osc = Arc::new(
                OscApi::new(openkontrol_event_bus::EventBus::default(), 0)
                    .with_show_gate(show.clone()),
            );
            let studio = GraphStudio::new(
                show.clone(),
                osc,
                false,
                false,
                Arc::new(openkontrol_midi_api::MidiRouting::new(None)),
                Arc::default(),
                None,
                DeploymentStore::open(&directory),
            );
            (studio, show)
        };
        let graph = |id: &str| GraphDocument {
            version: 2,
            id: id.into(),
            nodes: vec![],
            edges: vec![],
        };
        let (studio, show) = reopen();
        assert!(show.set_armed(true).is_err());
        studio.bootstrap(Ok(None));
        let project = |name: &str| CueProject {
            version: 1,
            name: name.into(),
            cues: vec![],
            media: vec![],
            analyses: vec![],
        };
        let policy = |deck| MasterPolicy {
            pinned_deck: Some(deck),
            ..MasterPolicy::default()
        };
        assert_eq!(studio.install(graph("first"), vec![], Some(0)).unwrap(), 1);
        studio.cue_project(project("first cues")).unwrap();
        studio.exchange_master_policy(1, policy(1)).unwrap();
        assert_eq!(studio.install(graph("second"), vec![], Some(1)).unwrap(), 2);
        studio.cue_project(project("second cues")).unwrap();
        studio.exchange_master_policy(2, policy(2)).unwrap();
        let mut invalid = graph("invalid");
        invalid.version = 0;
        assert!(studio.install(invalid, vec![], Some(2)).is_err());
        assert!(studio.install(graph("stale"), vec![], Some(1)).is_err());
        show.set_armed(true).unwrap();
        assert!(studio.rollback(2).is_err());
        drop(studio);

        let (studio, show) = reopen();
        assert!(show.set_armed(true).is_err());
        let legacy = || {
            Ok(Some(Deployment {
                document: graph("legacy"),
                modules: vec![],
            }))
        };
        studio.bootstrap(legacy());
        assert_eq!(studio.inspect()["document"]["id"], "second");
        assert_eq!(studio.inspect()["generation"], 2);
        assert!(!show.status().armed);
        assert_eq!(studio.cue_state()["project"]["name"], "second cues");
        assert_eq!(studio.master_policy().pinned_deck, Some(2));
        assert_eq!(studio.rollback(2).unwrap(), 3);
        assert_eq!(studio.inspect()["document"]["id"], "first");
        assert_eq!(studio.cue_state()["project"]["name"], "first cues");
        assert_eq!(studio.master_policy().pinned_deck, Some(1));
        studio.stop(3).unwrap();
        drop(studio);

        let (studio, show) = reopen();
        studio.bootstrap(legacy());
        assert_eq!(studio.inspect()["generation"], 4);
        assert!(studio.inspect()["document"].is_null());
        assert!(!show.status().armed);
        assert!(!show.status().restore_blocked);
        drop(studio);
        for file in ["deployed-graph.json", "deployed-graph.lock"] {
            std::fs::remove_file(directory.join(file)).unwrap();
        }
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn cue_rehearsal_reports_one_crossing_without_consuming_live_cues() {
        use openkontrol_recording::RecordedEvent;
        use openkontrol_types::cue::{CuePoint, TrackCue};
        use openkontrol_types::{
            device::{DeviceInfo, DeviceModel},
            Timestamp,
        };
        let time = Timestamp::now();
        let ip: std::net::Ipv4Addr = "192.0.2.1".parse().unwrap();
        let device = DeviceInfo {
            id: DeviceId::new(),
            ip,
            mac: [0; 6],
            model: DeviceModel::Cdj3000,
            player_number: Some(1),
            connected: true,
            device_name: "Fixture".into(),
            firmware_version: String::new(),
            first_seen: time.clone(),
            last_seen: time.clone(),
        };
        let event = |ms, event| RecordedEvent {
            timestamp: time.0 + Duration::from_millis(ms),
            event,
        };
        let project = CueProject {
            version: 1,
            name: "Rehearsal".into(),
            media: vec![],
            analyses: vec![],
            cues: vec![TrackCue {
                id: openkontrol_types::cue::Uuid::new_v4(),
                track: simulator_track_id("Track", "Artist", 180.0).unwrap(),
                name: "Cut".into(),
                deck: Some(1),
                point: CuePoint::Seconds(1.05),
            }],
        };
        let position = |seconds| SystemEvent::DeckPositionUpdate {
            player: 1,
            position_seconds: seconds,
            source: Some(ip.into()),
            native: false,
            details: None,
        };
        let play = SystemEvent::DeckPlay(DeckState {
            player: PlayerId(1),
            status_source: Some(ip.into()),
            playing: true,
            track_loaded: true,
            ..Default::default()
        });
        let events = [
            event(0, SystemEvent::DeviceConnected(device)),
            event(1, play),
            event(
                2,
                SystemEvent::DeckTrackObserved {
                    player: 1,
                    title: "Track".into(),
                    artist: "Artist".into(),
                    duration_seconds: 180.0,
                    source: ip.into(),
                },
            ),
            event(10, position(1.0)),
            event(110, position(1.1)),
            event(210, position(1.0)),
            event(310, position(1.1)),
        ];
        let project_id = project.cues[0].id;
        let document = serde_json::from_value(serde_json::json!({
            "version": 2, "id": "cue-preview",
            "nodes": [
                {"id": "cue", "kind": "track_cue", "params": {"cue_id": project_id}},
                {"id": "delay", "kind": "delay", "params": {"duration_ms": 20}},
                {"id": "out", "kind": "osc_out_trigger", "params": {"host": "127.0.0.1", "port": 9000, "path": "/preview"}}
            ],
            "edges": [
                {"id": "a", "from": {"node": "cue", "socket": "out"}, "to": {"node": "delay", "socket": "trigger"}},
                {"id": "b", "from": {"node": "delay", "socket": "out"}, "to": {"node": "out", "socket": "in"}}
            ]
        })).unwrap();
        let deployment = Deployment {
            document,
            modules: vec![],
        };
        for _ in 0..2 {
            let report = rehearse_cues(
                project.clone(),
                &events,
                MasterPolicy::default(),
                Some((7, deployment.clone())),
                BTreeMap::new(),
            )
            .unwrap();
            assert_eq!(report.hits.len(), 1);
            assert_eq!(report.hits[0].cue_id, project_id);
            assert_eq!(report.hits[0].recording_ms, 110);
            assert_eq!(report.graph_revision, Some(7));
            assert_eq!(report.planned_outputs[0].node, "out");
            assert_eq!(report.planned_outputs[0].count, 1);
            assert_eq!(report.planned_outputs[0].first_ms, Some(130));
        }
    }

    #[test]
    fn master_sources_fail_closed_on_overlap_and_stale_playhead() {
        let at = Instant::now();
        let mut inputs = DeckInputs::default();
        let first_ip = "192.0.2.1".parse().unwrap();
        let second_ip = "192.0.2.2".parse().unwrap();
        inputs.device(DeviceId::new(), Some((1, first_ip)));
        let second = DeviceId::new();
        inputs.device(second, Some((2, second_ip)));
        let playing = |player, ip, master| {
            SystemEvent::DeckPlay(DeckState {
                player: PlayerId(player),
                status_source: Some(ip),
                master,
                playing: true,
                bpm: 128.5,
                ..Default::default()
            })
        };
        inputs.observe(&playing(1, first_ip, true), at);
        assert_eq!(inputs.master(at), Some(1));
        assert_eq!(inputs.read(1, DeckSignal::Position, at), None);
        inputs.observe(
            &SystemEvent::DeckPositionUpdate {
                player: 1,
                position_seconds: 42.0,
                source: Some(first_ip),
                native: true,
                details: None,
            },
            at,
        );
        assert_eq!(
            inputs.read(1, DeckSignal::Position, at),
            Some(Signal::Number(42.0))
        );
        assert_eq!(inputs.read(1, DeckSignal::TeensyPosition, at), None);
        inputs.observe(&playing(2, second_ip, true), at);
        assert_eq!(inputs.master(at), None);
        inputs.observe(&playing(1, first_ip, false), at);
        assert_eq!(inputs.master(at), Some(2));
        assert_eq!(inputs.read(2, DeckSignal::Position, at), None);
        let expired_position = at + POSITION_AGE + Duration::from_millis(1);
        assert_eq!(inputs.read(1, DeckSignal::Position, expired_position), None);
        assert_eq!(
            inputs.master(at + STATUS_AGE + Duration::from_millis(1)),
            None
        );
        inputs.device(second, None);
        assert_eq!(inputs.master(at), None);
    }

    #[test]
    fn track_change_requires_a_confirmed_new_identity_and_ignores_repeats() {
        let at = Instant::now();
        let ip = "192.0.2.1".parse().unwrap();
        let mut inputs = DeckInputs::default();
        inputs.device(DeviceId::new(), Some((1, ip)));
        inputs.observe(
            &SystemEvent::DeckPause(DeckState {
                player: PlayerId(1),
                track_loaded: true,
                status_source: Some(ip),
                ..Default::default()
            }),
            at,
        );
        let observed = |title: &str, source| SystemEvent::DeckTrackObserved {
            player: 1,
            title: title.to_owned(),
            artist: "Artist".into(),
            duration_seconds: 240.0,
            source,
        };
        assert_eq!(inputs.observe(&observed("Initial", ip), at), None);
        assert_eq!(inputs.observe(&observed("Initial", ip), at), None);
        assert_eq!(
            inputs.observe(&observed("Wrong sender", "192.0.2.2".parse().unwrap()), at),
            None
        );
        assert_eq!(
            inputs.observe(&observed("Next", ip), at),
            Some(DeckPulse::TrackChange { player: 1 })
        );
        assert_eq!(inputs.observe(&observed("Next", ip), at), None);
    }
}

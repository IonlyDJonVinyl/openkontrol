//! A single simulated player plus its mixer channel strip.

use std::path::PathBuf;
use std::sync::mpsc;

use crate::net::Model;

pub const ANNOUNCE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1500);
pub const STATUS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
const WAVEFORM_BINS: usize = 1400;

pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub duration: f64,
    pub peaks: Vec<f32>,
}

/// Crossfader routing for a channel, as on a real mixer.
#[derive(Clone, Copy, PartialEq)]
pub enum CrossfaderAssign {
    A,
    Thru,
    B,
}

impl CrossfaderAssign {
    /// Gain contribution for a crossfader at `x` (0 = full A, 1 = full B).
    pub fn gain(&self, x: f32) -> f32 {
        match self {
            CrossfaderAssign::Thru => 1.0,
            CrossfaderAssign::A => (1.0 - x).clamp(0.0, 1.0),
            CrossfaderAssign::B => x.clamp(0.0, 1.0),
        }
    }
}

pub struct Deck {
    pub player: u8,
    pub device_name: String,
    pub model: Model,
    pub online: bool,

    pub track: Option<Track>,
    pub loading: Option<mpsc::Receiver<LoadedAudio>>,
    /// Original tempo of the loaded track (from analysis), before any tempo
    /// fader adjustment. The fader applies a pitch percentage to this, exactly
    /// like a real CDJ - the fader never sets BPM directly.
    pub base_bpm: f64,
    /// Tempo fader adjustment as a percentage (-range..+range, 0 = original).
    pub pitch: f64,
    /// Current effective tempo: `base_bpm * (1 + pitch/100)`. This is what the
    /// display, the beat math and the status packets all report.
    pub bpm: f64,
    /// Tempo fader range in percent - WIDE (±16%) or NARROW (±6%), as on real
    /// players. Not a per-track property, so it survives track loads.
    pub tempo_range: f64,
    pub key: String,
    pub playing: bool,
    pub position: f64,
    pub cue_point: f64,
    pub beats_elapsed: f64,
    /// 4 hot cue pads: empty until pressed once (which sets it to the current
    /// position); pressing a set pad jumps there, matching real CDJ pads.
    pub hot_cues: [Option<f64>; 4],

    // Mixer channel strip
    pub trim: f32,
    pub hi: f32,
    pub mid: f32,
    pub low: f32,
    pub colour: f32,
    pub fader: f32,
    pub cf_assign: CrossfaderAssign,
    pub cue_monitor: bool,

    pub sink: Option<rodio::Sink>,
    pub eq_params: std::sync::Arc<crate::eq::EqParams>,
}

pub struct LoadedAudio {
    pub duration: f64,
    pub peaks: Vec<f32>,
    pub detected_bpm: Option<f64>,
}

/// Bar/beat/phase from a running beat counter, shared by the UI (for the on-
/// screen readout) and the background broadcaster (for the status packets).
pub fn beat_bar_from_elapsed(beats_elapsed: f64) -> (u32, u32, f64) {
    let total = beats_elapsed.floor().max(0.0) as u64;
    (
        (total % 4) as u32 + 1,
        (total / 4) as u32 + 1,
        beats_elapsed.fract(),
    )
}

impl Deck {
    pub fn new(player: u8) -> Self {
        Self {
            player,
            device_name: format!("CDJ-SIM-{player}"),
            model: Model::Cdj3000,
            online: true,
            track: None,
            loading: None,
            base_bpm: 128.0,
            pitch: 0.0,
            bpm: 128.0,
            tempo_range: 16.0,
            key: "--".into(),
            playing: false,
            position: 0.0,
            cue_point: 0.0,
            beats_elapsed: 0.0,
            hot_cues: [None; 4],
            trim: 0.75,
            hi: 0.5,
            mid: 0.5,
            low: 0.5,
            colour: 0.5,
            fader: 0.85,
            cf_assign: CrossfaderAssign::Thru,
            cue_monitor: false,
            sink: None,
            eq_params: crate::eq::EqParams::new(),
        }
    }

    pub fn beat_bar(&self) -> (u32, u32, f64) {
        beat_bar_from_elapsed(self.beats_elapsed)
    }

    /// Kicks off loading. Decoding the whole file for the waveform happens on a
    /// worker thread so dropping a long track never freezes the panel.
    pub fn load(&mut self, path: PathBuf) {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        // "Artist - Title" is the usual DJ library convention; fall back to the
        // whole filename when it isn't present.
        let (artist, title) = match stem.split_once(" - ") {
            Some((a, t)) => (a.trim().to_string(), t.trim().to_string()),
            None => (String::new(), stem.clone()),
        };

        self.stop_audio();
        self.track = Some(Track {
            path: path.clone(),
            title,
            artist,
            duration: 0.0,
            peaks: Vec::new(),
        });
        self.position = 0.0;
        self.cue_point = 0.0;
        self.beats_elapsed = 0.0;
        self.hot_cues = [None; 4];
        self.playing = false;
        // Until analysis returns the new track's real tempo, keep the current
        // effective tempo as the base so the fader position stays meaningful;
        // `poll_loading` replaces it with the detected value.
        self.base_bpm = self.bpm;

        let (tx, rx) = mpsc::channel();
        self.loading = Some(rx);
        std::thread::spawn(move || {
            if let Some(loaded) = analyse(&path) {
                let _ = tx.send(loaded);
            }
        });
    }

    /// Folds in the worker result once decoding finishes. Must also clear
    /// `loading` when the channel disconnects (decode failed or the worker
    /// thread panicked) - otherwise the panel is stuck showing "analysing…"
    /// forever, since nothing else ever resets that flag.
    pub fn poll_loading(&mut self) {
        let Some(rx) = &self.loading else { return };
        match rx.try_recv() {
            Ok(loaded) => {
                if let Some(t) = &mut self.track {
                    t.duration = loaded.duration;
                    t.peaks = loaded.peaks;
                }
                if let Some(bpm) = loaded.detected_bpm {
                    self.base_bpm = bpm;
                    self.bpm = bpm * (1.0 + self.pitch / 100.0);
                }
                self.loading = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.loading = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub fn start_audio(
        &mut self,
        handle: Option<&rodio::OutputStreamHandle>,
        master: f32,
        crossfader: f32,
        enabled: bool,
    ) {
        if !enabled {
            return;
        }
        let (Some(track), Some(handle)) = (&self.track, handle) else {
            return;
        };
        let Ok(file) = std::fs::File::open(&track.path) else {
            return;
        };
        let Ok(decoder) = rodio::Decoder::new(std::io::BufReader::new(file)) else {
            return;
        };
        let eq = crate::eq::EqSource::new(decoder, self.eq_params.clone());
        if let Ok(sink) = rodio::Sink::try_new(handle) {
            sink.set_volume(self.output_gain(master, crossfader));
            sink.append(eq);
            sink.play();
            self.sink = Some(sink);
        }
    }

    pub fn stop_audio(&mut self) {
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }

    /// Channel gain: trim, channel fader, crossfader assignment and master.
    pub fn output_gain(&self, master: f32, crossfader: f32) -> f32 {
        self.trim * self.fader * self.cf_assign.gain(crossfader) * master
    }

    pub fn apply_gain(&self, master: f32, crossfader: f32) {
        if let Some(s) = &self.sink {
            s.set_volume(self.output_gain(master, crossfader));
        }
        // EQ knobs run on rodio's mixing thread via shared atomics rather than
        // rebuilding the audio graph - push whatever the UI thread just set.
        self.eq_params.set(self.low, self.mid, self.hi);
    }

    pub fn toggle_play(
        &mut self,
        handle: Option<&rodio::OutputStreamHandle>,
        master: f32,
        crossfader: f32,
        audio: bool,
    ) {
        if self.track.is_none() {
            return;
        }
        self.playing = !self.playing;
        if self.playing {
            if self.sink.is_some() {
                if let Some(s) = &self.sink {
                    s.play();
                }
            } else {
                self.start_audio(handle, master, crossfader, audio);
            }
        } else if let Some(s) = &self.sink {
            s.pause();
        }
    }

    /// Hot cue pad: pressing an empty pad sets it to the current position;
    /// pressing a set pad jumps there and stops. `rodio` 0.17 (pinned here)
    /// has no seek support, so jumping while playing can't continue audio
    /// from the new spot without decoding from the file's start again - that
    /// would desync what's heard from what the display claims, so this jumps
    /// and pauses (like CUE) rather than faking uninterrupted playback.
    pub fn hot_cue(&mut self, slot: usize) {
        if self.track.is_none() || slot >= self.hot_cues.len() {
            return;
        }
        match self.hot_cues[slot] {
            None => self.hot_cues[slot] = Some(self.position),
            Some(pos) => {
                self.playing = false;
                self.position = pos;
                self.beats_elapsed = pos * (self.bpm / 60.0);
                self.stop_audio();
            }
        }
    }

    /// CUE, matching real CDJ behavior: while playing, jump back to the saved
    /// cue point and stop (a "back to cue" action). While already paused,
    /// relocate the cue point to the current position instead - this is how
    /// you set a cue point on real hardware, not a separate button.
    pub fn cue(&mut self) {
        if self.playing {
            self.playing = false;
            self.position = self.cue_point;
            self.beats_elapsed = self.cue_point * (self.bpm / 60.0);
            self.stop_audio();
        } else {
            self.cue_point = self.position;
        }
    }

    pub fn tick(&mut self, dt: f64) {
        self.poll_loading();

        if self.playing {
            self.position += dt;
            self.beats_elapsed += dt * (self.bpm / 60.0);
            if let Some(t) = &self.track {
                if t.duration > 0.0 && self.position >= t.duration {
                    self.position = t.duration;
                    self.playing = false;
                    self.stop_audio();
                }
            }
        }
        // Packet sending no longer happens here - it lives in the background
        // broadcaster (broadcast.rs) so the stream survives a hidden window.
    }
}

/// Reduces the on-screen waveform's resolution for network transmission - the
/// display keeps its full 1400 bins locally, but sending all of them every
/// ~1.5s is unnecessary and risks IP fragmentation right at typical Ethernet
/// MTU, so OpenKontrol gets a coarser copy just for its own overview.
pub(crate) fn downsample_peaks(peaks: &[f32], bins: usize) -> Vec<f32> {
    if peaks.len() <= bins {
        return peaks.to_vec();
    }
    let per_bin = peaks.len() as f64 / bins as f64;
    (0..bins)
        .map(|i| {
            let start = (i as f64 * per_bin) as usize;
            let end = (((i + 1) as f64 * per_bin) as usize)
                .max(start + 1)
                .min(peaks.len());
            peaks[start..end].iter().cloned().fold(0.0f32, f32::max)
        })
        .collect()
}

/// Decodes the file twice to build the waveform overview and measure duration:
/// once just to count total frames, once to bin peaks now that the exact
/// count is known. Neither pass materializes the track into a `Vec<i16>` (a
/// full song is tens of millions of samples), so this stays cheap on memory;
/// two decode passes cost more CPU than one, but `total_duration()` is not
/// reliably available for every container/codec rodio decodes (confirmed:
/// some MP3s report `None`), and guessing bin width from a wrong or missing
/// duration silently collapses most of the track into the last bin - visibly
/// a near-flat waveform with everything piled at the end, not a decode hang.
fn analyse(path: &PathBuf) -> Option<LoadedAudio> {
    use rodio::Source;

    let count_file = std::fs::File::open(path).ok()?;
    let count_decoder = rodio::Decoder::new(std::io::BufReader::new(count_file)).ok()?;
    let channels = count_decoder.channels().max(1) as usize;
    let rate = count_decoder.sample_rate().max(1) as f64;
    let total_frames = (count_decoder.count() / channels) as u64;
    if total_frames == 0 {
        return None;
    }
    let samples_per_bin = (total_frames / WAVEFORM_BINS as u64).max(1);

    // A second, much finer envelope purely for tempo detection - see
    // `detect_bpm` below. 100 frames/sec keeps autocorrelation cheap (the
    // 60-200 BPM lag search is only ~100-200 candidate lags) while still
    // resolving tempo to a fraction of a BPM.
    const ENERGY_FPS: f64 = 100.0;
    let energy_samples_per_bin = (rate / ENERGY_FPS).max(1.0) as u64;
    let energy_bin_count = (total_frames / energy_samples_per_bin + 2) as usize;
    let mut energy = vec![0f32; energy_bin_count];
    let mut energy_sum = vec![0f64; energy_bin_count];
    let mut energy_count = vec![0u32; energy_bin_count];

    let file = std::fs::File::open(path).ok()?;
    let decoder = rodio::Decoder::new(std::io::BufReader::new(file)).ok()?;
    let duration = decoder
        .total_duration()
        .map(|d| d.as_secs_f64())
        .unwrap_or(total_frames as f64 / rate);

    let mut peaks = vec![0f32; WAVEFORM_BINS];
    let mut frame_index: u64 = 0;
    let mut channel_pos = 0usize;

    for sample in decoder {
        if channel_pos == 0 {
            let bin = ((frame_index / samples_per_bin) as usize).min(WAVEFORM_BINS - 1);
            let s = (sample as f32 / i16::MAX as f32).abs();
            if s > peaks[bin] {
                peaks[bin] = s;
            }

            let ebin = ((frame_index / energy_samples_per_bin) as usize).min(energy_bin_count - 1);
            let sf = sample as f64 / i16::MAX as f64;
            energy_sum[ebin] += sf * sf;
            energy_count[ebin] += 1;
        }
        channel_pos += 1;
        if channel_pos == channels {
            channel_pos = 0;
            frame_index += 1;
        }
    }

    let max = peaks.iter().cloned().fold(0.0f32, f32::max).max(0.0001);
    for p in &mut peaks {
        *p /= max;
    }

    for i in 0..energy_bin_count {
        if energy_count[i] > 0 {
            energy[i] = (energy_sum[i] / energy_count[i] as f64).sqrt() as f32;
        }
    }
    let detected_bpm = detect_bpm(&energy, ENERGY_FPS);

    Some(LoadedAudio {
        duration,
        peaks,
        detected_bpm,
    })
}

/// Estimates tempo via autocorrelation of the track's onset/energy envelope -
/// a standard, real (if simple) tempo-detection method: build a novelty curve
/// from energy increases (onsets tend to be sudden loudness jumps), then find
/// the lag - within a plausible 60-200 BPM range - whose autocorrelation peaks,
/// since that lag is the dominant periodic pulse in the track.
///
/// Like most lightweight tempo detectors this can lock onto a half/double-time
/// harmonic of the true tempo (e.g. 86 instead of 172 BPM) - there's no beat-
/// grid/genre model here to disambiguate that, so treat the result as a strong
/// starting estimate rather than a guaranteed-exact reading, the same caveat
/// that applies to rekordbox's own analysis before a DJ nudges it.
fn detect_bpm(energy: &[f32], fps: f64) -> Option<f64> {
    let n = energy.len();
    if n < (fps as usize) * 4 {
        return None; // need a handful of seconds to find a periodicity at all
    }

    let mut novelty = vec![0f32; n];
    for i in 1..n {
        novelty[i] = (energy[i] - energy[i - 1]).max(0.0);
    }
    let mean = novelty.iter().sum::<f32>() / n as f32;
    for v in &mut novelty {
        *v -= mean;
    }

    const MIN_BPM: f64 = 60.0;
    const MAX_BPM: f64 = 200.0;
    let min_lag = ((fps * 60.0 / MAX_BPM).round() as usize).max(1);
    let max_lag = ((fps * 60.0 / MIN_BPM).round() as usize).min(n - 1);
    if min_lag >= max_lag {
        return None;
    }

    let mut best_lag = min_lag;
    let mut best_score = f32::MIN;
    for lag in min_lag..=max_lag {
        let mut score = 0f32;
        for i in lag..n {
            score += novelty[i] * novelty[i - lag];
        }
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }

    Some(fps * 60.0 / best_lag as f64)
}

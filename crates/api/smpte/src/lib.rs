//! SMPTE LTC timecode generator, output over a real audio device (via `cpal`) so
//! it can feed a show-control system's timecode/genlock input - e.g. Resolume's
//! SMPTE sync source.
//!
//! Unlike the rest of the daemon's outputs, this one is never started implicitly:
//! it drives a live, audible signal on an actual audio device, so it only starts
//! when something explicitly calls `start()` (REST `POST /smpte/start`, or
//! `smpte.auto_start: true` in config if the operator really wants boot-time
//! start). `SmpteConfig::enabled` merely gates whether the crate/routes exist at
//! all - it does not start audio.

mod chase;
mod ltc;
mod studio;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, Context};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use serde::Serialize;
use tracing::{error, info};

pub use chase::ChaseSource;
pub use ltc::FrameRate;
use ltc::{build_frame_bits, Timecode};
use studio::StudioFrame;
pub use studio::StudioLtcSource;

#[derive(Clone)]
enum PositionSource {
    Deck(Arc<ChaseSource>),
    Studio(Arc<StudioLtcSource>),
}

impl PositionSource {
    fn has_signal(
        &self,
        now: Instant,
        rate: FrameRate,
        show: &openkontrol_types::show::ShowGate,
    ) -> bool {
        match self {
            Self::Deck(source) => source.frame_at(now, rate).is_some(),
            Self::Studio(source) => source.frame_at(now, rate, show.try_armed_epoch()).is_some(),
        }
    }
}

/// Generates the biphase-mark-coded LTC bitstream, sample by sample, at whatever
/// the output device's actual sample rate is. Lives entirely on the audio
/// callback thread - not shared, not `Send` across threads.
struct LtcOscillator {
    rate: FrameRate,
    tc: Timecode,
    frame_bits: [u8; 80],
    half_cell_idx: usize,   // 0..160 (2 half-cells per bit, 80 bits/frame)
    remaining: f64,         // samples left in current half-cell
    half_cell_samples: f64, // nominal half-cell length in samples (fractional)
    level: f32,
    amplitude: f32,
    edge_alpha: f32,
    filtered: f32,
    frame_counter: Arc<AtomicU64>,
    source: Option<PositionSource>,
    studio_frame: Option<StudioFrame>,
    signal: bool,
    show: Arc<openkontrol_types::show::ShowGate>,
}

impl LtcOscillator {
    fn new(
        rate: FrameRate,
        sample_rate: f64,
        amplitude: f32,
        frame_counter: Arc<AtomicU64>,
    ) -> Self {
        let half_cell_samples = sample_rate / (rate.real_fps() * 80.0 * 2.0);
        let tc = Timecode::default();
        Self {
            rate,
            tc,
            frame_bits: build_frame_bits(tc, rate),
            half_cell_idx: 0,
            remaining: half_cell_samples,
            half_cell_samples,
            level: 1.0,
            amplitude,
            edge_alpha: 1.0,
            filtered: 0.0,
            frame_counter,
            source: None,
            studio_frame: None,
            signal: true,
            show: Arc::default(),
        }
    }

    #[inline]
    fn current_bit(&self) -> u8 {
        self.frame_bits[self.half_cell_idx / 2]
    }

    #[inline]
    fn is_second_half(&self) -> bool {
        self.half_cell_idx % 2 == 1
    }

    fn advance_half_cell(&mut self, now: impl Fn() -> Instant) {
        self.half_cell_idx += 1;
        if self.half_cell_idx >= 160 {
            self.half_cell_idx = 0;
            if let Some(source) = &self.source {
                let now = now();
                let previous = self.frame_counter.load(Ordering::Relaxed);
                let (target, continuous) = match source {
                    PositionSource::Deck(source) => (source.frame_at(now, self.rate), self.signal),
                    PositionSource::Studio(source) => {
                        let epoch = self.show.try_armed_epoch();
                        let last = self
                            .studio_frame
                            .filter(|previous| source.frame_valid(*previous, now, epoch));
                        let current = source.frame_at(now, self.rate, epoch);
                        // A writer can briefly own the position lock. Keep a
                        // still-valid frame moving without waiting for it.
                        self.studio_frame = current.or(last);
                        let target = current
                            .map(|frame| frame.frame)
                            .or_else(|| last.map(|_| previous.saturating_add(1)));
                        (target, last.is_some())
                    }
                };
                if let Some(target) = target {
                    let next = previous.saturating_add(1);
                    let frame = if continuous && next.abs_diff(target) <= 2 {
                        next
                    } else {
                        target
                    };
                    self.tc = Timecode::from_frame_count(frame, self.rate);
                    self.frame_counter.store(frame, Ordering::Relaxed);
                }
                self.signal = target.is_some();
            } else {
                self.tc.advance(self.rate);
                self.frame_counter.fetch_add(1, Ordering::Relaxed);
            }
            self.frame_bits = build_frame_bits(self.tc, self.rate);
        }
        // Biphase mark: transition at the start of every bit cell (first half),
        // and additionally at the midpoint only when the bit is 1 (second half).
        let transitions = !self.is_second_half() || self.current_bit() == 1;
        if transitions {
            self.level = -self.level;
        }
        self.remaining += self.half_cell_samples;
    }

    #[inline]
    fn next_sample(&mut self) -> f32 {
        self.next_sample_at(Instant::now)
    }

    #[inline]
    fn next_sample_at(&mut self, now: impl Fn() -> Instant) -> f32 {
        if self.remaining <= 0.0 {
            self.advance_half_cell(&now);
        }
        self.remaining -= 1.0;
        let active = self.signal
            && match &self.source {
                Some(PositionSource::Studio(source)) => self.studio_frame.is_some_and(|frame| {
                    source.frame_valid(frame, now(), self.show.try_armed_epoch())
                }),
                _ => self.show.allows_output(),
            };
        if active {
            let target = self.level * self.amplitude;
            self.filtered += self.edge_alpha * (target - self.filtered);
            self.filtered
        } else {
            self.filtered = 0.0;
            0.0
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioDiagnostics {
    pub mode: &'static str,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub sample_format: String,
    pub buffer: &'static str,
    pub receiver_verified: bool,
}

impl AudioDiagnostics {
    fn for_stream(config: &cpal::StreamConfig, format: cpal::SampleFormat) -> Self {
        Self {
            mode: if cfg!(windows) {
                "WASAPI shared"
            } else {
                "System audio"
            },
            sample_rate_hz: config.sample_rate.0,
            channels: config.channels,
            sample_format: format!("{format:?}"),
            buffer: "system default",
            receiver_verified: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SmpteStatus {
    pub running: bool,
    pub timecode: Option<String>,
    pub frame_rate: Option<String>,
    pub device: Option<String>,
    pub simulator_deck: Option<u8>,
    pub native_deck: Option<u8>,
    pub signal_active: bool,
    pub studio: bool,
    pub audio: Option<AudioDiagnostics>,
}

struct RunningGenerator {
    stop_tx: std::sync::mpsc::Sender<()>,
    join_handle: Option<std::thread::JoinHandle<()>>,
    frame_counter: Arc<AtomicU64>,
    running_flag: Arc<AtomicBool>,
    rate: FrameRate,
    device_name: Option<String>,
    audio: AudioDiagnostics,
    source: Option<PositionSource>,
}

pub struct SmpteApi {
    config: openkontrol_config::SmpteConfig,
    inner: Mutex<Option<RunningGenerator>>,
    chase: Option<Result<Arc<ChaseSource>, &'static str>>,
    show: Arc<openkontrol_types::show::ShowGate>,
}

impl SmpteApi {
    pub fn new(config: openkontrol_config::SmpteConfig) -> Self {
        let chase = match (&config.simulator_graph, &config.native_graph) {
            (Some(_), Some(_)) => Some(Err("Choose exactly one LTC position source")),
            (Some(graph), None) => Some(
                graph
                    .compile_ltc()
                    .map(|deck| Arc::new(ChaseSource::new(deck, false))),
            ),
            (None, Some(graph)) => Some(
                graph
                    .compile_ltc()
                    .map(|deck| Arc::new(ChaseSource::new(deck, true))),
            ),
            (None, None) => None,
        };
        Self {
            config,
            chase,
            show: Arc::default(),
            inner: Mutex::new(None),
        }
    }

    pub fn with_show_gate(mut self, show: Arc<openkontrol_types::show::ShowGate>) -> Self {
        self.show = show;
        self
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn default_device(&self) -> Option<String> {
        self.config.device.clone()
    }

    pub fn default_frame_rate(&self) -> String {
        self.config.frame_rate.clone()
    }

    pub fn auto_start(&self) -> bool {
        self.config.auto_start && self.chase.is_none() && !self.show.status().required
    }

    pub fn subscribe_position(
        &self,
        bus: &openkontrol_event_bus::EventBus,
        runtime: &tokio::runtime::Handle,
    ) {
        if let Some(Ok(source)) = &self.chase {
            let source = source.clone();
            let events = bus.subscribe("*");
            runtime.spawn(async move { source.listen(events).await });
        }
    }

    /// Lists output device names the host reports. Best-effort - devices that
    /// fail to report a name are skipped rather than aborting the whole list.
    pub fn list_output_devices(&self) -> Vec<String> {
        let host = cpal::default_host();
        match host.output_devices() {
            Ok(devices) => devices.filter_map(|d| d.name().ok()).collect(),
            Err(e) => {
                error!("Failed to enumerate audio output devices: {e}");
                Vec::new()
            }
        }
    }

    pub fn status(&self) -> SmpteStatus {
        let guard = self.inner.lock();
        let studio = guard
            .as_ref()
            .is_some_and(|running| matches!(running.source, Some(PositionSource::Studio(_))));
        let chase = if studio {
            None
        } else {
            self.chase.as_ref().and_then(|route| route.as_ref().ok())
        };
        let simulator_deck = chase
            .filter(|source| !source.native)
            .map(|source| source.deck);
        let native_deck = chase
            .filter(|source| source.native)
            .map(|source| source.deck);
        match guard.as_ref() {
            Some(running) => {
                let frames_elapsed = running.frame_counter.load(Ordering::Relaxed);
                let tc = Timecode::from_frame_count(frames_elapsed, running.rate);
                let running_flag = running.running_flag.load(Ordering::Acquire);
                let has_signal = running.source.as_ref().is_none_or(|source| {
                    source.has_signal(Instant::now(), running.rate, &self.show)
                });
                SmpteStatus {
                    running: running_flag,
                    timecode: has_signal.then(|| tc.to_string_hhmmssff()),
                    simulator_deck,
                    native_deck,
                    studio,
                    signal_active: self.show.allows_output() && running_flag && has_signal,
                    frame_rate: Some(running.rate.label().to_string()),
                    device: running.device_name.clone(),
                    audio: Some(running.audio.clone()),
                }
            }
            None => SmpteStatus {
                running: false,
                studio: false,
                simulator_deck,
                native_deck,
                signal_active: false,
                timecode: None,
                frame_rate: None,
                device: None,
                audio: None,
            },
        }
    }

    /// Starts the LTC generator on a dedicated OS thread that owns the audio
    /// stream for its whole lifetime (cpal streams aren't safe to hand between
    /// threads on every backend, so we never try). No-op-with-error if already
    /// running - call `stop()` first to change device/rate.
    pub fn start(
        &self,
        device_name: Option<String>,
        frame_rate: Option<String>,
    ) -> Result<(), anyhow::Error> {
        let rate = parse_frame_rate(&frame_rate.unwrap_or_else(|| self.config.frame_rate.clone()))?;
        let device_name = device_name.or_else(|| self.config.device.clone());
        let chase = self
            .chase
            .as_ref()
            .map(|route| route.clone().map_err(|error| anyhow!(error)))
            .transpose()?;
        anyhow::ensure!(
            chase.is_none() || device_name.is_some(),
            "Deck-chasing LTC requires an explicit audio output"
        );
        self.start_stream(device_name, rate, chase.map(PositionSource::Deck))
    }

    /// Prepare an exact output on behalf of a deployed graph. The caller may
    /// start inside an existing show handover. Audio remains silent without a
    /// fresh position bearing the current explicit arming epoch.
    pub fn start_studio(
        &self,
        device_name: String,
        frame_rate: String,
        source: Arc<StudioLtcSource>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.enabled(), "SMPTE output is disabled");
        anyhow::ensure!(
            !device_name.trim().is_empty(),
            "Select an exact LTC audio output"
        );
        let status = self.show.status();
        anyhow::ensure!(
            status.required && !status.armed,
            "Disarm the show before preparing LTC"
        );
        let _handover = if status.handover {
            None
        } else {
            Some(self.show.begin_handover().map_err(|error| anyhow!(error))?)
        };
        self.start_stream(
            Some(device_name),
            parse_frame_rate(&frame_rate)?,
            Some(PositionSource::Studio(source)),
        )
    }

    /// Returns true only for the graph source that currently owns this stream.
    pub fn studio_ready(&self, source: &Arc<StudioLtcSource>) -> bool {
        self.inner.lock().as_ref().is_some_and(|running| {
            owns_studio(&running.source, source) && running.running_flag.load(Ordering::Acquire)
        })
    }

    fn start_stream(
        &self,
        device_name: Option<String>,
        rate: FrameRate,
        source: Option<PositionSource>,
    ) -> anyhow::Result<()> {
        let mut guard = self.inner.lock();
        if guard
            .as_ref()
            .is_some_and(|stream| stream.running_flag.load(Ordering::Acquire))
        {
            return Err(anyhow!(
                "SMPTE generator is already running - stop it first"
            ));
        }
        if let Some(RunningGenerator {
            source: Some(PositionSource::Studio(owner)),
            ..
        }) = guard.as_ref()
        {
            anyhow::ensure!(
                matches!(&source, Some(PositionSource::Studio(next)) if Arc::ptr_eq(owner, next)),
                "LTC stream belongs to a graph. Stop the graph first."
            );
        }
        if let Some(stopped) = guard.take() {
            stop_stream(stopped);
        }
        if let Some(PositionSource::Studio(source)) = &source {
            source.clear();
        }

        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) =
            std::sync::mpsc::channel::<Result<(String, AudioDiagnostics), String>>();
        let frame_counter = Arc::new(AtomicU64::new(0));
        let running_flag = Arc::new(AtomicBool::new(false));

        let thread_frame_counter = frame_counter.clone();
        let thread_running_flag = running_flag.clone();
        let thread_device_name = device_name.clone();
        let error_stop_tx = stop_tx.clone();
        let show = self.show.clone();
        let thread_source = source.clone();

        let join_handle = std::thread::spawn(move || {
            let result = run_audio_thread(
                thread_device_name,
                thread_source,
                show,
                rate,
                thread_frame_counter,
                thread_running_flag.clone(),
                stop_rx,
                error_stop_tx,
                ready_tx,
            );
            if let Err(e) = result {
                error!("SMPTE audio thread exited with error: {e:#}");
            }
            thread_running_flag.store(false, Ordering::Release);
        });

        // Wait for the audio thread to actually open the device before reporting
        // success, so a bad device name surfaces as an error from this call.
        let (resolved_device_name, audio) =
            match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Ok(name)) => name,
                Ok(Err(e)) => return Err(anyhow!(e)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let _ = stop_tx.send(());
                    return Err(anyhow!("Timed out waiting for SMPTE audio device to open"));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!(
                        "SMPTE audio worker exited before the device was ready"
                    ));
                }
            };

        info!(
            "SMPTE LTC generator started ({} fps, device: {})",
            rate.label(),
            resolved_device_name
        );

        *guard = Some(RunningGenerator {
            stop_tx,
            join_handle: Some(join_handle),
            frame_counter,
            running_flag,
            rate,
            device_name: Some(resolved_device_name),
            audio,
            source,
        });
        Ok(())
    }

    pub fn stop(&self) -> Result<(), anyhow::Error> {
        let mut guard = self.inner.lock();
        anyhow::ensure!(
            guard
                .as_ref()
                .is_none_or(|running| !matches!(running.source, Some(PositionSource::Studio(_)))),
            "LTC stream belongs to a graph. Stop the graph first."
        );
        let running = guard
            .take()
            .ok_or_else(|| anyhow!("SMPTE generator is not running"))?;
        stop_stream(running);
        Ok(())
    }

    pub fn stop_studio(&self, source: &Arc<StudioLtcSource>) -> anyhow::Result<()> {
        let mut guard = self.inner.lock();
        source.clear();
        let Some(running) = guard.as_ref() else {
            return Ok(());
        };
        anyhow::ensure!(
            owns_studio(&running.source, source),
            "LTC stream belongs to a different graph or the legacy output"
        );
        stop_stream(guard.take().expect("checked under the stream lock"));
        Ok(())
    }
}

fn owns_studio(running: &Option<PositionSource>, source: &Arc<StudioLtcSource>) -> bool {
    matches!(running, Some(PositionSource::Studio(owner)) if Arc::ptr_eq(owner, source))
}

fn parse_frame_rate(label: &str) -> anyhow::Result<FrameRate> {
    FrameRate::parse(label).ok_or_else(|| {
        anyhow!("Unknown frame rate '{label}' - expected 24, 25, 29.97, 29.97 DF, or 30")
    })
}

fn stop_stream(mut running: RunningGenerator) {
    let _ = running.stop_tx.send(());
    if let Some(handle) = running.join_handle.take() {
        let _ = handle.join();
    }
    info!("SMPTE LTC generator stopped");
}

fn unique_named_device<T>(
    devices: impl IntoIterator<Item = T>,
    name: &str,
    device_name: impl Fn(&T) -> Option<String>,
) -> anyhow::Result<T> {
    let mut candidates = devices
        .into_iter()
        .filter(|device| device_name(device).as_deref() == Some(name));
    let device = candidates
        .next()
        .ok_or_else(|| anyhow!("SMPTE output device not found: {name}"))?;
    anyhow::ensure!(
        candidates.next().is_none(),
        "Multiple audio outputs named {name}. Give the intended Windows output a unique name before starting LTC."
    );
    Ok(device)
}

fn output_oscillator(
    rate: FrameRate,
    sample_rate: f64,
    frame_counter: Arc<AtomicU64>,
) -> LtcOscillator {
    // Leave headroom for shared-mode conversion and avoid hard square-wave edges.
    let mut osc = LtcOscillator::new(rate, sample_rate, 0.125, frame_counter);
    osc.edge_alpha = (1.0 - (-1.0 / (sample_rate * 0.000_040)).exp()) as f32;
    osc
}

fn run_audio_thread(
    device_name: Option<String>,
    source: Option<PositionSource>,
    show: Arc<openkontrol_types::show::ShowGate>,
    rate: FrameRate,
    frame_counter: Arc<AtomicU64>,
    running_flag: Arc<AtomicBool>,
    stop_rx: std::sync::mpsc::Receiver<()>,
    error_stop_tx: std::sync::mpsc::Sender<()>,
    ready_tx: std::sync::mpsc::Sender<Result<(String, AudioDiagnostics), String>>,
) -> Result<(), anyhow::Error> {
    let host = cpal::default_host();

    let device = match &device_name {
        Some(name) => host
            .output_devices()
            .context("failed to enumerate output devices")
            .and_then(|devices| unique_named_device(devices, name, |device| device.name().ok())),
        None => host
            .default_output_device()
            .ok_or_else(|| anyhow!("No default SMPTE output device available")),
    };
    let device = match device {
        Ok(device) => device,
        Err(error) => {
            let _ = ready_tx.send(Err(format!("{error:#}")));
            return Err(error);
        }
    };
    let resolved_device_name = device
        .name()
        .unwrap_or_else(|_| "(unknown device)".to_string());

    let config = match device.default_output_config() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("failed to get default output config: {e}");
            let _ = ready_tx.send(Err(msg.clone()));
            return Err(anyhow!(msg));
        }
    };

    let sample_format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let sample_rate = stream_config.sample_rate.0 as f64;
    let channels = stream_config.channels as usize;
    let diagnostics = AudioDiagnostics::for_stream(&stream_config, sample_format);
    info!(?diagnostics, "LTC audio stream format");

    let mut osc = output_oscillator(rate, sample_rate, frame_counter);
    osc.signal = source.is_none();
    osc.source = source;
    osc.show = show;
    let callback_running = running_flag.clone();
    let err_fn = move |error| {
        error!("SMPTE audio stream error: {error}");
        callback_running.store(false, Ordering::Release);
        let _ = error_stop_tx.send(());
    };

    let stream_result = match sample_format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            &stream_config,
            move |data: &mut [f32], _| {
                for frame in data.chunks_mut(channels) {
                    let s = osc.next_sample();
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            &stream_config,
            move |data: &mut [i16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = (osc.next_sample() * i16::MAX as f32) as i16;
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            &stream_config,
            move |data: &mut [u16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = ((osc.next_sample() * 0.5 + 0.5) * u16::MAX as f32) as u16;
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            err_fn,
            None,
        ),
        other => {
            let msg = format!("unsupported audio sample format: {other:?}");
            let _ = ready_tx.send(Err(msg.clone()));
            return Err(anyhow!(msg));
        }
    };

    let stream = match stream_result {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("failed to build output stream: {e}");
            let _ = ready_tx.send(Err(msg.clone()));
            return Err(anyhow!(msg));
        }
    };

    if stop_rx.try_recv().is_ok() {
        return Ok(());
    }
    running_flag.store(true, Ordering::Release);
    if let Err(e) = stream.play() {
        let msg = format!("failed to start playback: {e}");
        let _ = ready_tx.send(Err(msg.clone()));
        return Err(anyhow!(msg));
    }

    if !running_flag.load(Ordering::Acquire) {
        let _ = ready_tx.send(Err("SMPTE audio stream failed during startup".into()));
        return Ok(());
    }
    if ready_tx
        .send(Ok((resolved_device_name, diagnostics)))
        .is_err()
    {
        return Ok(());
    }

    // Block this dedicated thread until told to stop; dropping `stream` here halts playback.
    let _ = stop_rx.recv();
    drop(stream);
    Ok(())
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[test]
    fn opening_audio_does_not_mark_the_receiver_verified() {
        let config = cpal::StreamConfig {
            channels: 2,
            sample_rate: cpal::SampleRate(48_000),
            buffer_size: cpal::BufferSize::Default,
        };
        let audio = AudioDiagnostics::for_stream(&config, cpal::SampleFormat::F32);
        assert_eq!(audio.sample_rate_hz, 48_000);
        assert_eq!(audio.channels, 2);
        assert!(!audio.receiver_verified);
    }

    #[test]
    #[ignore = "exports the production PCM for external decoder acceptance"]
    fn export_production_pcm_for_independent_decoder() {
        use std::io::Write;
        let path = std::env::var_os("OPENKONTROL_LTC_PCM").expect("Set the PCM output path");
        let file = std::fs::File::create(path).unwrap();
        let mut pcm = std::io::BufWriter::new(file);
        let mut osc = output_oscillator(FrameRate::Fps25, 48_000.0, Arc::default());
        for _ in 0..144_000 {
            pcm.write_all(&osc.next_sample().to_le_bytes()).unwrap();
        }
        pcm.flush().unwrap();
    }

    #[test]
    #[ignore = "requires offline JSON replay of a physical Teensy PCAP"]
    fn physical_teensy_capture_drives_ltc_pcm_and_mutes_after_source_loss() {
        use openkontrol_types::{deck::DeckState, events::SystemEvent, PlayerId};
        use std::io::BufRead;
        let replay = std::env::var_os("OPENKONTROL_TEENSY_REPLAY")
            .expect("Set path to captured replay JSONL");
        let file = std::fs::File::open(replay).unwrap();
        let source = Arc::new(ChaseSource::new(1, false));
        let mut found_position = false;
        for line in std::io::BufReader::new(file).lines() {
            let row: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
            let data = &row["decoded"];
            let origin = row["source"].as_str().unwrap().parse().unwrap();
            let now = std::time::Instant::now();
            match row["port"].as_u64() {
                Some(50000) if data["player_number"] == 1 => {
                    let device = serde_json::from_value(data.clone()).unwrap();
                    source.observe(SystemEvent::DeviceConnected(device), now);
                }
                Some(50002) if data["deck"] == 1 && data["playing"] == true => {
                    source.observe(
                        SystemEvent::DeckPlay(DeckState {
                            player: PlayerId(1),
                            playing: true,
                            status_source: Some(origin),
                            pitch: data["pitch"].as_f64().unwrap(),
                            ..DeckState::default()
                        }),
                        now,
                    );
                }
                Some(50005) if data["deck"] == 1 => {
                    source.observe(
                        SystemEvent::DeckPositionUpdate {
                            player: 1,
                            position_seconds: data["seconds"].as_f64().unwrap(),
                            source: Some(origin),
                            native: false,
                            details: None,
                        },
                        now,
                    );
                    if source.frame_at(now, FrameRate::Fps25).is_some() {
                        found_position = true;
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(found_position);
        let counter = Arc::new(AtomicU64::new(0));
        let mut osc = LtcOscillator::new(FrameRate::Fps25, 48_000.0, 0.5, counter.clone());
        osc.signal = false;
        osc.source = Some(PositionSource::Deck(source));
        let samples: Vec<_> = (0..3840).map(|_| osc.next_sample()).collect();
        assert!(samples[..1920].iter().all(|sample| *sample == 0.0));
        assert!(samples[1920..].windows(2).any(|pair| pair[0] != pair[1]));
        assert!(counter.load(Ordering::Relaxed) > 0);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!((0..3840)
            .map(|_| osc.next_sample())
            .skip(1920)
            .all(|sample| sample == 0.0));
    }

    #[test]
    fn disarming_mutes_the_audio_samples() {
        let gate = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let mut oscillator = LtcOscillator::new(FrameRate::Fps25, 48_000.0, 0.5, Arc::default());
        oscillator.show = gate.clone();
        assert_eq!(oscillator.next_sample(), 0.0);
        gate.set_armed(true).unwrap();
        assert_eq!(oscillator.next_sample().abs(), 0.5);
        gate.set_armed(false).unwrap();
        assert_eq!(oscillator.next_sample(), 0.0);
    }

    #[test]
    fn studio_pcm_mutes_at_disarm_clear_and_rearm_without_fresh_position() {
        let gate = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let source = Arc::new(StudioLtcSource::default());
        let counter = Arc::new(AtomicU64::new(0));
        let mut oscillator = output_oscillator(FrameRate::Fps25, 48_000.0, counter.clone());
        oscillator.source = Some(PositionSource::Studio(source.clone()));
        oscillator.signal = false;
        oscillator.show = gate.clone();

        let now = Instant::now();
        let mut sample = || oscillator.next_sample_at(|| now);
        assert!((0..3840).all(|_| sample() == 0.0));
        gate.set_armed(true).unwrap();
        source
            .publish(10.0, now, gate.armed_epoch().unwrap())
            .unwrap();
        assert!((0..3840).any(|_| sample() != 0.0));
        assert_eq!(counter.load(Ordering::Relaxed), 250);

        gate.set_armed(false).unwrap();
        assert_eq!(sample(), 0.0);
        gate.set_armed(true).unwrap();
        assert!((0..3840).all(|_| sample() == 0.0));
        source
            .publish(20.0, now, gate.armed_epoch().unwrap())
            .unwrap();
        assert!((0..3840).any(|_| sample() != 0.0));
        assert_eq!(counter.load(Ordering::Relaxed), 500);

        source.clear();
        assert_eq!(sample(), 0.0);
        assert!((0..3840).all(|_| sample() == 0.0));
    }

    #[test]
    fn studio_cannot_claim_a_legacy_stream_or_stop_another_source() {
        let gate = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let api =
            SmpteApi::new(openkontrol_config::SmpteConfig::default()).with_show_gate(gate.clone());
        let source = Arc::new(StudioLtcSource::default());
        let other = Arc::new(StudioLtcSource::default());
        let start =
            |name: &str, rate: &str| api.start_studio(name.into(), rate.into(), source.clone());
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        *api.inner.lock() = Some(RunningGenerator {
            stop_tx,
            join_handle: None,
            frame_counter: Arc::default(),
            running_flag: Arc::new(AtomicBool::new(true)),
            rate: FrameRate::Fps25,
            device_name: Some("Legacy".into()),
            audio: AudioDiagnostics {
                mode: "test",
                sample_rate_hz: 48_000,
                channels: 2,
                sample_format: "F32".into(),
                buffer: "test",
                receiver_verified: false,
            },
            source: None,
        });

        assert!(start("", "25").unwrap_err().to_string().contains("exact"));
        assert!(start("LTC", "26")
            .unwrap_err()
            .to_string()
            .contains("frame rate"));
        assert!(start("LTC", "25")
            .unwrap_err()
            .to_string()
            .contains("already running"));
        assert!(api.stop_studio(&source).is_err());
        assert!(stop_rx.try_recv().is_err());
        assert!(!api.status().studio);

        api.inner.lock().as_mut().unwrap().source = Some(PositionSource::Studio(source.clone()));
        assert!(api.status().studio);
        assert!(api.studio_ready(&source));
        assert!(!api.studio_ready(&other));
        assert!(api.stop_studio(&other).is_err());
        assert!(api.stop().is_err());
        assert!(stop_rx.try_recv().is_err());
        api.stop_studio(&source).unwrap();
        assert!(stop_rx.try_recv().is_ok());
        assert!(!api.studio_ready(&source));

        gate.set_armed(true).unwrap();
        assert!(start("LTC", "25")
            .unwrap_err()
            .to_string()
            .contains("Disarm"));
    }

    #[test]
    fn named_audio_output_requires_exactly_one_match() {
        let lookup = |name: &&str| Some((*name).to_owned());
        assert_eq!(
            unique_named_device(["Main", "LTC"], "LTC", lookup).unwrap(),
            "LTC"
        );
        assert!(unique_named_device(["Main"], "LTC", lookup).is_err());
        assert!(unique_named_device(["LTC", "LTC"], "LTC", lookup).is_err());
    }

    // At 48 kHz and 25 fps each LTC bit cell lasts exactly 24 samples.
    // Recover a bit from the polarity on either side of its midpoint.
    #[test]
    fn pcm_encodes_sync_and_increments_frame_address() {
        let counter = Arc::new(AtomicU64::new(0));
        let mut oscillator = LtcOscillator::new(FrameRate::Fps25, 48_000.0, 0.5, counter.clone());
        let samples: Vec<_> = (0..3_841).map(|_| oscillator.next_sample()).collect();
        for (frame, expected_units) in [(0, 0), (1, 1)] {
            let read_bit = |bit: usize| {
                let first = frame * 1_920 + bit * 24;
                u16::from(samples[first] != samples[first + 12])
            };
            for bit in 1..80 {
                let first = frame * 1_920 + bit * 24;
                assert_ne!(samples[first - 1], samples[first]);
            }
            let units = (0..4).map(|bit| read_bit(bit) << bit).sum::<u16>();
            let sync = (0..16).map(|bit| read_bit(64 + bit) << bit).sum::<u16>();
            assert_eq!(units, expected_units);
            assert_eq!(sync, 0xBFFC);
        }
        assert_eq!(counter.load(Ordering::Relaxed), 2);
    }
}

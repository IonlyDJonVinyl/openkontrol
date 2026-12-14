use std::sync::Arc;

use clap::Parser;
use dashmap::DashMap;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use openkontrol_config::AppConfig;
use openkontrol_event_bus::EventBus;
use openkontrol_types::deck::DeckState;
use openkontrol_types::device::DeviceInfo;
use openkontrol_types::link_health::LinkHealth;
use openkontrol_types::outputs::{OutputChannel, OutputsInfo};
use openkontrol_types::timing::TimingState;
use openkontrol_types::track::TrackInfoExt;

use openkontrol_beat_engine::BeatEngine;
use openkontrol_deck_state::DeckStateEngine;
use openkontrol_discovery::DiscoveryService;
use openkontrol_metadata_engine::MetadataEngine;
use openkontrol_midi_api::MidiApi;
use openkontrol_osc_api::OscApi;
use openkontrol_recording::RecordingService;
use openkontrol_rest_api::RestApi;
use openkontrol_smpte_api::SmpteApi;
use openkontrol_timing_engine::TimingEngine;
use openkontrol_waveform_engine::WaveformEngine;
use openkontrol_websocket_api::WebSocketApi;

#[derive(Parser)]
#[command(name = "openkontrol-daemon")]
#[command(
    about = "OpenKontrol daemon - bridge between Pioneer DJ hardware and show control systems"
)]
struct Cli {
    #[arg(short, long, default_value = "config.json")]
    config: String,
}

macro_rules! supervise_listener {
    ($name:literal, $start:expr) => {
        tokio::spawn(async move {
            let mut backoff = openkontrol_discovery::ListenerBackoff::default();
            loop {
                let started = std::time::Instant::now();
                let reason = match $start.await {
                    Ok(()) => "Listener stopped unexpectedly".to_owned(),
                    Err(error) => error.to_string(),
                };
                let delay = backoff.next_delay(started.elapsed());
                error!(service = $name, %reason, ?delay, "Listener unavailable; retrying");
                tokio::time::sleep(delay).await;
            }
        })
    };
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let config = AppConfig::load(&cli.config).unwrap_or_default();
    info!("OpenKontrol daemon starting");

    let event_bus = EventBus::default();
    let show = Arc::new(openkontrol_types::show::ShowGate::new(
        config.effective_show_arm(!cfg!(debug_assertions)),
    ));
    let devices: Arc<DashMap<String, DeviceInfo>> = Arc::new(DashMap::new());
    let decks: Arc<DashMap<u8, DeckState>> = Arc::new(DashMap::new());
    let timing: Arc<DashMap<u8, TimingState>> = Arc::new(DashMap::new());
    let track_info: Arc<DashMap<u8, TrackInfoExt>> = Arc::new(DashMap::new());

    // Initialize discovery service
    let mut discovery = DiscoveryService::new(event_bus.clone(), config.network.clone());
    let discovery_handle = supervise_listener!("Discovery", discovery.start());

    // Player status listener (BPM/beat/bar/playing) - without this the daemon
    // only ever knows a device exists, never anything about what it's doing.
    let link_health: Arc<DashMap<u8, LinkHealth>> = Arc::new(DashMap::new());
    let status_listener = openkontrol_discovery::link_status::StatusListener::new(
        event_bus.clone(),
        config.network.bind_address.clone(),
        link_health.clone(),
    );
    let status_handle = supervise_listener!("Player status", status_listener.start());

    let track_info_listener = openkontrol_discovery::track_info_ext::TrackInfoListener::new(
        config.network.bind_address.clone(),
        track_info.clone(),
        event_bus.clone(),
    );
    let track_info_handle = supervise_listener!("Track info", track_info_listener.start());

    let native_position = openkontrol_discovery::position_ext::PositionListener::new(
        event_bus.clone(),
        config.network.bind_address.clone(),
    )
    .native();
    let _native_handle = supervise_listener!("Native playhead", native_position.start());
    let position_listener = openkontrol_discovery::position_ext::PositionListener::new(
        event_bus.clone(),
        config.network.bind_address.clone(),
    );
    let position_handle = supervise_listener!("Playhead positions", position_listener.start());

    // Initialize deck state engine
    let deck_state = DeckStateEngine::new(event_bus.clone());
    deck_state.start().await;

    // Initialize beat engine
    let beat_engine = BeatEngine::new(event_bus.clone());
    beat_engine.start().await;

    // Initialize timing engine
    let timing_engine = TimingEngine::new(event_bus.clone());
    timing_engine.start().await;

    // Initialize metadata engine
    let metadata_engine = MetadataEngine::new(event_bus.clone());
    metadata_engine.start().await;

    // Initialize waveform engine
    let waveform_engine = WaveformEngine::new(event_bus.clone());
    waveform_engine.start().await;

    // Initialize recording service
    let recording = RecordingService::new(
        event_bus.clone(),
        std::path::PathBuf::from(&config.storage.recording_dir),
    );
    recording.start().await;

    // Initialize APIs

    // SMPTE LTC generator - created eagerly if enabled, but NEVER started here.
    // It only starts on an explicit REST POST /smpte/start (or if the operator
    // set smpte.auto_start: true in config), because unlike every other output
    // in this daemon it puts real, audible sound on a real audio device.
    let smpte_api: Option<Arc<SmpteApi>> = if config.smpte.enabled {
        let api = Arc::new(SmpteApi::new(config.smpte.clone()).with_show_gate(show.clone()));
        api.subscribe_position(&event_bus, &tokio::runtime::Handle::current());
        if api.auto_start() {
            if let Err(e) = api.start(api.default_device(), Some(api.default_frame_rate())) {
                error!("SMPTE auto_start failed: {}", e);
            }
        }
        Some(api)
    } else {
        None
    };

    let outputs = OutputsInfo {
        osc_runtime: None,
        osc: OutputChannel {
            configured: config.osc.enabled,
            active: false,
            endpoint: format!("udp/{}", config.osc.port),
        },
        midi_runtime: None,
        midi: OutputChannel {
            configured: config.midi.enabled,
            active: false,
            endpoint: config
                .midi
                .output_port_name
                .clone()
                .unwrap_or_else(|| "auto".to_string()),
        },
        websocket: OutputChannel {
            configured: true,
            active: false,
            endpoint: format!("ws/{}", config.api.websocket_port),
        },
    };

    let osc_api = OscApi::new(event_bus.clone(), config.osc.port).with_show_gate(show.clone());
    if config.osc.enabled {
        for route in &config.osc.destinations {
            let result = if route.graph.is_some() && route.source_deck.is_some() {
                Err(anyhow::anyhow!(
                    "Use either graph or source_deck for an OSC destination"
                ))
            } else {
                let direct = openkontrol_types::routing::RouteGraph::direct_osc(route.source_deck);
                let graph = route.graph.as_ref().unwrap_or(&direct);
                match &route.standby {
                    Some(reserve) => osc_api.add_standby_route(
                        (&route.host, route.port),
                        (&reserve.host, reserve.port),
                        graph,
                    ),
                    None => osc_api.add_graph(&route.host, route.port, graph),
                }
            };
            if let Err(error) = result {
                tracing::warn!(host = %route.host, port = route.port, %error, "Invalid OSC destination");
            }
        }
    }
    let midi_api = MidiApi::new(
        event_bus.clone(),
        config.midi.enabled,
        config.midi.output_port_name.clone(),
    )
    .with_source(config.midi.route_source())
    .with_show_gate(show.clone());
    let ws_api = WebSocketApi::new(
        config.api.websocket_port,
        config.api.bind_address.clone(),
        event_bus.clone(),
        devices.clone(),
        decks.clone(),
        timing.clone(),
        link_health.clone(),
        outputs.clone(),
    );
    let rest_api = RestApi::new(
        config.api.rest_port,
        config.api.bind_address.clone(),
        event_bus.clone(),
        devices.clone(),
        decks.clone(),
        timing.clone(),
        track_info.clone(),
        link_health.clone(),
        outputs.clone(),
        smpte_api.clone(),
    )
    .with_osc_runtime(osc_api.status_handle())
    .with_midi_runtime(midi_api.status_handle())
    .with_show_gate(show)
    .with_websocket_listener(ws_api.bound_handle());
    let rest_handle = tokio::spawn(async move {
        if let Err(e) = rest_api.start().await {
            error!("REST API error: {}", e);
        }
    });

    let ws_handle = tokio::spawn(async move {
        if let Err(e) = ws_api.start().await {
            error!("WebSocket API error: {}", e);
        }
    });

    let osc_enabled = config.osc.enabled;
    let osc_handle = tokio::spawn(async move {
        if !osc_enabled {
            return;
        }
        let mut backoff = openkontrol_discovery::ListenerBackoff::default();
        while let Err(error) = osc_api.start().await {
            let delay = backoff.next_delay(std::time::Duration::ZERO);
            error!(%error, ?delay, "OSC bind failed; retrying the configured source port");
            tokio::time::sleep(delay).await;
        }
    });

    let midi_handle = tokio::spawn(async move {
        if let Err(e) = midi_api.start().await {
            error!("MIDI API error: {}", e);
        }
    });

    info!("OpenKontrol daemon ready");
    info!("  REST API:     http://localhost:{}", config.api.rest_port);
    info!(
        "  WebSocket:    ws://localhost:{}",
        config.api.websocket_port
    );
    info!("  OSC Input:    port {}", config.osc.port);
    if let Some(smpte) = &smpte_api {
        if smpte.status().running {
            info!("  SMPTE LTC:    running (auto_start)");
        } else {
            info!("  SMPTE LTC:    enabled, not running (POST /smpte/start to begin)");
        }
    }

    // Each service above runs as its own tokio task independently of these
    // handles - exiting as soon as any *one* of them completes (the previous
    // behavior here) killed the whole daemon within milliseconds, since e.g.
    // discovery's start() returns once its socket is set up rather than
    // blocking forever. Just keep the process alive until asked to stop.
    let _ = (
        discovery_handle,
        status_handle,
        track_info_handle,
        position_handle,
        rest_handle,
        ws_handle,
        osc_handle,
        midi_handle,
    );
    tokio::signal::ctrl_c().await.ok();
    info!("OpenKontrol daemon shutting down");

    Ok(())
}

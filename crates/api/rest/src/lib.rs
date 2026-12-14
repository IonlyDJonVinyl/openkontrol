mod state_bridge;

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use dashmap::DashMap;
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tower_http::cors::{Any, CorsLayer};
use tracing::info;

use openkontrol_event_bus::EventBus;
use openkontrol_smpte_api::SmpteApi;
use openkontrol_types::{
    deck::DeckState,
    device::DeviceInfo,
    link_health::LinkHealth,
    outputs::{MidiRuntime, OscRuntime, OutputsInfo},
    timing::TimingState,
    track::TrackInfoExt,
};

#[derive(Clone)]
pub struct ApiState {
    pub event_bus: EventBus,
    pub devices: Arc<DashMap<String, DeviceInfo>>,
    pub decks: Arc<DashMap<u8, DeckState>>,
    pub timing: Arc<DashMap<u8, TimingState>>,
    /// Populated only by the CDJ Simulator's own extension packet (port
    /// 50004) - stays empty against real hardware, which has no equivalent.
    pub track_info: Arc<DashMap<u8, TrackInfoExt>>,
    /// Measured per-player packet timing, from the status listener.
    pub link_health: Arc<DashMap<u8, LinkHealth>>,
    /// Static snapshot of how the outbound integrations are configured.
    pub outputs: OutputsInfo,
    osc_runtime: Option<Arc<Mutex<OscRuntime>>>,
    midi_runtime: Option<Arc<Mutex<MidiRuntime>>>,
    show: Arc<openkontrol_types::show::ShowGate>,
    websocket_bound: Option<Arc<AtomicBool>>,
    /// None when `smpte.enabled` is false in config - the /smpte/* routes are
    /// dropped from the router entirely in that case, not just no-ops.
    pub smpte: Option<Arc<SmpteApi>>,
}

pub struct RestApi {
    port: u16,
    bind_address: String,
    state: ApiState,
}

impl RestApi {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        port: u16,
        bind_address: String,
        event_bus: EventBus,
        devices: Arc<DashMap<String, DeviceInfo>>,
        decks: Arc<DashMap<u8, DeckState>>,
        timing: Arc<DashMap<u8, TimingState>>,
        track_info: Arc<DashMap<u8, TrackInfoExt>>,
        link_health: Arc<DashMap<u8, LinkHealth>>,
        outputs: OutputsInfo,
        smpte: Option<Arc<SmpteApi>>,
    ) -> Self {
        Self {
            port,
            bind_address,
            state: ApiState {
                event_bus,
                devices,
                decks,
                timing,
                track_info,
                link_health,
                outputs,
                osc_runtime: None,
                midi_runtime: None,
                show: Arc::default(),
                websocket_bound: None,
                smpte,
            },
        }
    }

    pub fn with_osc_runtime(mut self, status: Arc<Mutex<OscRuntime>>) -> Self {
        self.state.osc_runtime = Some(status);
        self
    }

    pub fn with_midi_runtime(mut self, status: Arc<Mutex<MidiRuntime>>) -> Self {
        self.state.midi_runtime = Some(status);
        self
    }

    pub fn with_websocket_listener(mut self, bound: Arc<AtomicBool>) -> Self {
        self.state.websocket_bound = Some(bound);
        self
    }

    pub fn with_show_gate(mut self, show: Arc<openkontrol_types::show::ShowGate>) -> Self {
        self.state.show = show;
        self
    }

    pub async fn start(&self) -> Result<(), anyhow::Error> {
        // Without this the state maps below never fill in - the engines only
        // announce changes on the event bus.
        state_bridge::spawn(
            self.state.event_bus.clone(),
            self.state.devices.clone(),
            self.state.decks.clone(),
            self.state.timing.clone(),
            self.state.track_info.clone(),
            self.state.link_health.clone(),
        );

        let cors = CorsLayer::new()
            .allow_origin(Any)
            .allow_methods([Method::GET])
            .allow_headers(Any);

        let mut app = Router::new()
            .route("/status", get(status_handler))
            .route("/integrations", get(integrations_handler))
            .route("/devices", get(devices_handler))
            .route("/players", get(players_handler))
            .route("/players/:id", get(player_handler))
            .route("/track", get(track_handler))
            .route("/waveform/:player", get(waveform_handler))
            .route("/bpm", get(bpm_handler))
            .route("/beat", get(beat_handler))
            .route("/timing", get(timing_handler));

        if self.state.smpte.is_some() {
            app = app
                .route("/smpte/status", get(smpte_status_handler))
                .route("/smpte/devices", get(smpte_devices_handler))
                .merge(
                    Router::new()
                        .route("/smpte/start", post(smpte_start_handler))
                        .route("/smpte/stop", post(smpte_stop_handler))
                        .layer(DefaultBodyLimit::max(4096))
                        .route_layer(middleware::from_fn(local_control)),
                );
        }

        app = app.merge(
            Router::new()
                .route("/show/arm", post(show_arm_handler))
                .layer(DefaultBodyLimit::max(1024))
                .route_layer(middleware::from_fn(local_control)),
        );
        let app = app.layer(cors).with_state(self.state.clone());

        let addr = format!("{}:{}", self.bind_address, self.port);
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        info!("REST API listening on {}", listener.local_addr()?);
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await?;
        Ok(())
    }
}

fn local_control_allowed(peer: SocketAddr, headers: &axum::http::HeaderMap) -> bool {
    let local_peer = peer.ip().to_canonical().is_loopback();
    let local_host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .and_then(|host| host.parse::<axum::http::uri::Authority>().ok())
        .is_some_and(|host| matches!(host.host(), "localhost" | "127.0.0.1" | "[::1]"));
    local_peer
        && local_host
        && !headers.contains_key(header::ORIGIN)
        && !headers.contains_key("sec-fetch-site")
}

async fn local_control(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let allowed = local_control_allowed(peer, request.headers());
    tracing::info!(%peer, path = %request.uri().path(), allowed, "LTC REST control request");
    if !allowed {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn localhost_http_blocks_browser_writes_before_the_handler() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/smpte/start", post(|| async { StatusCode::NO_CONTENT }))
            .route_layer(middleware::from_fn(local_control));
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        for (headers, expected) in [
            (
                "Host: localhost\r\nOrigin: https://example.test\r\n",
                "HTTP/1.1 403",
            ),
            ("Host: example.test\r\n", "HTTP/1.1 403"),
            (
                "Host: localhost\r\nSec-Fetch-Site: same-origin\r\n",
                "HTTP/1.1 403",
            ),
            ("Host: 127.0.0.1\r\n", "HTTP/1.1 204"),
        ] {
            let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
            let request = format!(
                "POST /smpte/start HTTP/1.1\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            client.write_all(request.as_bytes()).await.unwrap();
            let mut response = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                client.read_to_string(&mut response),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(response.starts_with(expected), "{response}");
        }
        server.abort();
    }

    #[test]
    fn control_accepts_local_cli_and_rejects_remote_and_browser_requests() {
        let local = "127.0.0.1:52342".parse().unwrap();
        let remote = "192.0.2.10:52342".parse().unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(header::HOST, "localhost:8080".parse().unwrap());
        assert!(local_control_allowed(local, &headers));
        assert!(!local_control_allowed(remote, &headers));
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!local_control_allowed(local, &headers));
        headers.remove(header::ORIGIN);
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(!local_control_allowed(local, &headers));
        headers.remove("sec-fetch-site");
        headers.insert(header::HOST, "rebound.example:8080".parse().unwrap());
        assert!(!local_control_allowed(local, &headers));
    }
}

#[derive(serde::Deserialize)]
struct ArmRequest {
    armed: bool,
}

async fn show_arm_handler(
    State(state): State<ApiState>,
    Json(request): Json<ArmRequest>,
) -> Response {
    match state.show.set_armed(request.armed) {
        Ok(status) => {
            tracing::info!(armed = status.armed, "Show arming changed");
            Json(status).into_response()
        }
        Err(error) => (StatusCode::CONFLICT, error).into_response(),
    }
}

async fn integrations_handler() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "integrations": [
            {"name": "Generic OSC", "status": "CONFIGURATION REQUIRED", "receiver_verification": false},
            {"name": "Resolume", "status": "NOT IMPLEMENTED"},
            {"name": "TouchDesigner", "status": "NOT IMPLEMENTED"},
            {"name": "grandMA3", "status": "NOT IMPLEMENTED"},
            {"name": "QLC+", "status": "NOT IMPLEMENTED"},
        ]
    }))
}

async fn status_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    let mut outputs = state.outputs;
    if let Some(bound) = state.websocket_bound {
        outputs.websocket.active = bound.load(Ordering::Acquire);
    }
    if let Some(status) = state.midi_runtime {
        let status = status.lock().unwrap().clone();
        outputs.midi.active = state.show.allows_output()
            && status.connected
            && openkontrol_types::outputs::recently_sent(
                status.last_sent,
                std::time::Instant::now(),
            );
        outputs.midi_runtime = Some(status);
    }
    if let Some(status) = state.osc_runtime {
        let status = status.lock().unwrap().clone();
        outputs.osc.active = state.show.allows_output()
            && status.bound
            && status.destinations > 0
            && openkontrol_types::outputs::recently_sent(
                status.last_sent,
                std::time::Instant::now(),
            );
        outputs.osc_runtime = Some(status);
    }
    Json(serde_json::json!({
        "status": "running",
        "devices": state.devices.len(),
        "players": state.decks.len(),
        "version": "0.1.0",
        "outputs": outputs,
        "show": state.show.status(),
        "event_bus_skipped_deliveries": state.event_bus.skipped_deliveries(),
    }))
}

async fn devices_handler(State(state): State<ApiState>) -> Json<Vec<DeviceInfo>> {
    let devices: Vec<DeviceInfo> = state.devices.iter().map(|d| d.clone()).collect();
    Json(devices)
}

async fn players_handler(State(state): State<ApiState>) -> Json<Vec<serde_json::Value>> {
    let players: Vec<serde_json::Value> = state
        .decks
        .iter()
        .map(|d| {
            let deck = d.value();
            let health = state.link_health.get(&deck.player.0).map(|h| h.clone());
            serde_json::json!({
                "player": deck.player.0,
                "playing": deck.playing,
                "master": deck.master,
                "sync": deck.sync,
                "on_air": deck.on_air,
                "cue": deck.cue,
                "bpm": deck.bpm,
                "pitch": deck.pitch,
                "beat": deck.beat,
                "bar": deck.bar,
                "beat_phase": deck.beat_phase,
                "position": deck.position_seconds,
                "track_loaded": deck.track_loaded,
                // null rather than 0 when never measured - a real zero and "no
                // measurement yet" must not look identical on an ops display.
                "packets_per_sec": health.as_ref().map(|h| h.packets_per_sec),
                "jitter_ms": health.as_ref().map(|h| h.jitter_ms),
            })
        })
        .collect();
    Json(players)
}

async fn player_handler(
    State(state): State<ApiState>,
    axum::extract::Path(id): axum::extract::Path<u8>,
) -> Json<serde_json::Value> {
    if let Some(deck) = state.decks.get(&id) {
        Json(serde_json::json!({
            "player": deck.player.0,
            "playing": deck.playing,
            "bpm": deck.bpm,
            "beat": deck.beat,
            "bar": deck.bar,
            "position": deck.position_seconds,
        }))
    } else {
        Json(serde_json::json!({"error": "player not found"}))
    }
}

async fn track_handler() -> Json<serde_json::Value> {
    Json(serde_json::json!({"tracks": []}))
}

/// Real title/artist/waveform, when available. Only ever populated by the CDJ
/// Simulator's extension packet - against real hardware this always reports
/// `available: false`, which is the honest answer given no metadata protocol
/// is implemented for real Pro DJ Link devices yet.
async fn waveform_handler(
    State(state): State<ApiState>,
    axum::extract::Path(player): axum::extract::Path<u8>,
) -> Json<serde_json::Value> {
    match state.track_info.get(&player) {
        Some(info) => Json(serde_json::json!({
            "available": true,
            "title": info.title,
            "artist": info.artist,
            "duration_seconds": info.duration_seconds,
            "peaks": info.peaks,
            "cue_points": info.cue_points,
        })),
        None => Json(serde_json::json!({"available": false})),
    }
}

async fn bpm_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    let bpms: Vec<serde_json::Value> = state
        .decks
        .iter()
        .map(|d| {
            serde_json::json!({
                "player": d.player.0,
                "bpm": d.bpm,
            })
        })
        .collect();
    Json(serde_json::json!({"players": bpms}))
}

async fn beat_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    let beats: Vec<serde_json::Value> = state
        .decks
        .iter()
        .map(|d| {
            serde_json::json!({
                "player": d.player.0,
                "beat": d.beat,
                "bar": d.bar,
                "phase": d.beat_phase,
            })
        })
        .collect();
    Json(serde_json::json!({"players": beats}))
}

/// Prefer an active flagged master, then the lowest-numbered playing deck.
/// deck flagged `master`, falling back to the first player reporting a BPM so
/// the panel still shows something on a single-deck setup.
async fn timing_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    // Prefer an explicit master, then a playing deck, then any loaded deck with
    // a tempo. A loaded-but-paused deck is still the show clock's source.
    let master_deck = state
        .decks
        .iter()
        .filter(|d| d.bpm > 0.0 && d.track_loaded)
        .min_by_key(|d| (!d.master, !d.playing, d.player.0))
        .map(|d| d.clone());

    let timing_entry = master_deck
        .as_ref()
        .and_then(|d| state.timing.get(&d.player.0).map(|t| t.clone()));
    // Jitter and clock quality come from the master player's *measured* packet
    // timing. When nothing has been measured yet these stay null rather than
    // reporting a flattering 0.0 - see LinkHealth's note on why that matters.
    let master_health = master_deck
        .as_ref()
        .and_then(|d| state.link_health.get(&d.player.0).map(|h| h.clone()));

    // Thresholds reflect a real player's ~5 packets/sec cadence: a few ms of
    // spread is normal scheduling noise, tens of ms means the timing source is
    // no longer trustworthy for beat-accurate work.
    let clock_quality = master_health.as_ref().map(|h| {
        if h.jitter_ms < 8.0 {
            "good"
        } else if h.jitter_ms < 25.0 {
            "fair"
        } else {
            "poor"
        }
    });

    Json(serde_json::json!({
        "master_bpm": master_deck.as_ref().map(|d| d.bpm).unwrap_or(0.0),
        "current_beat": master_deck.as_ref().map(|d| d.beat).unwrap_or(0),
        "current_bar": master_deck.as_ref().map(|d| d.bar).unwrap_or(0),
        "current_phase": master_deck.as_ref().map(|d| d.beat_phase).unwrap_or(0.0),
        "jitter_ms": master_health.as_ref().map(|h| h.jitter_ms),
        "packets_per_sec": master_health.as_ref().map(|h| h.packets_per_sec),
        "clock_quality": clock_quality,
        "master_player": master_deck.as_ref().map(|d| d.player.0),
        "packet_smoothing_active": timing_entry.as_ref().map(|t| t.packet_smoothing_active).unwrap_or(false),
        "drift_correction_active": timing_entry.as_ref().map(|t| t.drift_correction_active).unwrap_or(false),
    }))
}

#[derive(serde::Deserialize, Default)]
struct SmpteStartRequest {
    device: Option<String>,
    frame_rate: Option<String>,
}

async fn smpte_status_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    match &state.smpte {
        Some(smpte) => Json(serde_json::to_value(smpte.status()).unwrap()),
        None => Json(serde_json::json!({"error": "SMPTE is disabled in config"})),
    }
}

async fn smpte_devices_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    match &state.smpte {
        Some(smpte) => Json(serde_json::json!({"devices": smpte.list_output_devices()})),
        None => Json(serde_json::json!({"error": "SMPTE is disabled in config"})),
    }
}

/// Explicit start endpoint - this is the only thing that puts audio on an output
/// device. Nothing else in the daemon calls `SmpteApi::start` unless
/// `smpte.auto_start` is set in config, so LTC never plays without someone (a
/// person, or a script acting on their behalf) hitting this route.
async fn smpte_start_handler(
    State(state): State<ApiState>,
    body: Option<Json<SmpteStartRequest>>,
) -> Json<serde_json::Value> {
    let Json(req) = body.unwrap_or_default();
    match &state.smpte {
        Some(smpte) => match smpte.start(req.device, req.frame_rate) {
            Ok(()) => Json(serde_json::to_value(smpte.status()).unwrap()),
            Err(e) => Json(serde_json::json!({"error": e.to_string()})),
        },
        None => Json(serde_json::json!({"error": "SMPTE is disabled in config"})),
    }
}

async fn smpte_stop_handler(State(state): State<ApiState>) -> Json<serde_json::Value> {
    match &state.smpte {
        Some(smpte) => match smpte.stop() {
            Ok(()) => Json(serde_json::json!({"stopped": true})),
            Err(e) => Json(serde_json::json!({"error": e.to_string()})),
        },
        None => Json(serde_json::json!({"error": "SMPTE is disabled in config"})),
    }
}

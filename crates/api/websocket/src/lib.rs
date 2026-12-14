use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    routing::get,
    Router,
};
use dashmap::DashMap;
use futures::{SinkExt, StreamExt};
use tracing::info;

use openkontrol_event_bus::EventBus;
use openkontrol_types::deck::DeckState;
use openkontrol_types::device::DeviceInfo;
use openkontrol_types::link_health::LinkHealth;
use openkontrol_types::outputs::OutputsInfo;
use openkontrol_types::timing::TimingState;

pub struct WebSocketApi {
    port: u16,
    bind_address: String,
    event_bus: EventBus,
    devices: Arc<DashMap<String, DeviceInfo>>,
    decks: Arc<DashMap<u8, DeckState>>,
    timing: Arc<DashMap<u8, TimingState>>,
    link_health: Arc<DashMap<u8, LinkHealth>>,
    outputs: OutputsInfo,
    bound: Arc<AtomicBool>,
}

impl WebSocketApi {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        port: u16,
        bind_address: String,
        event_bus: EventBus,
        devices: Arc<DashMap<String, DeviceInfo>>,
        decks: Arc<DashMap<u8, DeckState>>,
        timing: Arc<DashMap<u8, TimingState>>,
        link_health: Arc<DashMap<u8, LinkHealth>>,
        outputs: OutputsInfo,
    ) -> Self {
        Self {
            port,
            bind_address,
            event_bus,
            devices,
            decks,
            timing,
            link_health,
            outputs,
            bound: Arc::default(),
        }
    }

    pub fn bound_handle(&self) -> Arc<AtomicBool> {
        self.bound.clone()
    }

    pub async fn start(&self) -> Result<(), anyhow::Error> {
        let event_bus = self.event_bus.clone();
        let devices = self.devices.clone();
        let decks = self.decks.clone();
        let timing = self.timing.clone();
        let link_health = self.link_health.clone();
        let mut outputs = self.outputs.clone();
        outputs.websocket.active = true;

        let app = Router::new().route(
            "/ws",
            get(move |ws: WebSocketUpgrade| {
                let event_bus = event_bus.clone();
                let devices = devices.clone();
                let decks = decks.clone();
                let timing = timing.clone();
                let link_health = link_health.clone();
                let outputs = outputs.clone();
                async move {
                    ws.on_upgrade(move |socket| {
                        handle_socket(
                            socket,
                            event_bus,
                            devices,
                            decks,
                            timing,
                            link_health,
                            outputs,
                        )
                    })
                }
            }),
        );

        let addr = format!("{}:{}", self.bind_address, self.port);
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        info!("WebSocket API listening on ws://{}", listener.local_addr()?);
        self.bound.store(true, Ordering::Release);
        let _guard = BoundListener(&self.bound);
        axum::serve(listener, app).await?;
        Ok(())
    }
}

struct BoundListener<'a>(&'a AtomicBool);

impl Drop for BoundListener<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

const SEND_TIMEOUT: Duration = Duration::from_secs(2);

/// Full state at connect time. A new client can paint immediately instead of
/// waiting for the next status packet - which, on a paused deck, may never come.
fn snapshot(
    devices: &DashMap<String, DeviceInfo>,
    decks: &DashMap<u8, DeckState>,
    timing: &DashMap<u8, TimingState>,
    link_health: &DashMap<u8, LinkHealth>,
    outputs: &OutputsInfo,
) -> serde_json::Value {
    let devices: Vec<DeviceInfo> = devices.iter().map(|d| d.value().clone()).collect();
    let players: Vec<serde_json::Value> = decks
        .iter()
        .map(|entry| {
            let deck = entry.value();
            let health = link_health.get(&deck.player.0).map(|h| h.clone());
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
                "packets_per_sec": health.as_ref().map(|h| h.packets_per_sec),
                "jitter_ms": health.as_ref().map(|h| h.jitter_ms),
            })
        })
        .collect();
    let timing: Vec<TimingState> = timing.iter().map(|t| t.value().clone()).collect();

    serde_json::json!({
        "type": "Snapshot",
        "data": {
            "devices": devices,
            "players": players,
            "timing": timing,
            "outputs": outputs,
        }
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_socket(
    socket: WebSocket,
    event_bus: EventBus,
    devices: Arc<DashMap<String, DeviceInfo>>,
    decks: Arc<DashMap<u8, DeckState>>,
    timing: Arc<DashMap<u8, TimingState>>,
    link_health: Arc<DashMap<u8, LinkHealth>>,
    outputs: OutputsInfo,
) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = event_bus.subscribe("*");
    let client_id = uuid::Uuid::new_v4().to_string();
    info!("WebSocket client connected: {}", client_id);

    let initial = snapshot(&devices, &decks, &timing, &link_health, &outputs);
    if let Ok(text) = serde_json::to_string(&initial) {
        if !matches!(
            tokio::time::timeout(SEND_TIMEOUT, sender.send(Message::Text(text))).await,
            Ok(Ok(()))
        ) {
            return;
        }
    }

    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(event) => {
                        // SystemEvent already serializes as {"type": "<Variant>", "data": <payload>}
                        // via its own #[serde(tag, content)]. Send it as-is; wrapping it
                        // again used to produce a shape no client matched.
                        if let Ok(text) = serde_json::to_string(&event) {
                            if !matches!(tokio::time::timeout(SEND_TIMEOUT, sender.send(Message::Text(text))).await, Ok(Ok(()))) {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(%client_id, skipped, "Closing lagged WebSocket so the client can resync");
                        break;
                    }
                }
            }
            msg = receiver.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }

    info!("WebSocket client disconnected: {}", client_id);
}

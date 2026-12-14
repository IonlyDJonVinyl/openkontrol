pub mod studio;

use std::sync::{Arc, Mutex};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddrV4},
    time::{Duration, Instant},
};

use dashmap::DashMap;
use rosc::{OscMessage, OscPacket, OscType};
use tokio::net::UdpSocket;
use tracing::{info, warn};

use openkontrol_event_bus::EventBus;
use openkontrol_types::{
    events::SystemEvent,
    outputs::OscRuntime,
    routing::{OscRoute, RouteDecision, RouteGraph},
    DeviceId,
};

#[derive(Clone, Copy)]
struct ActivePlay {
    on_air_required: bool,
    source_confirmed: bool,
    epoch: Option<u64>,
}

type ActivePlays = DashMap<(SocketAddrV4, u8), ActivePlay>;

pub struct OscApi {
    event_bus: EventBus,
    port: u16,
    status: Arc<Mutex<OscRuntime>>,
    show: Arc<openkontrol_types::show::ShowGate>,
    destinations: Arc<DashMap<SocketAddrV4, OscRoute>>,
    standby_routes: Mutex<Vec<StandbyRoute>>,
    selected: Mutex<HashMap<SocketAddrV4, SocketAddrV4>>,
    dispatch: Arc<tokio::sync::Mutex<()>>,
    recovery_targets: Arc<DashMap<SocketAddrV4, ()>>,
    ready: std::sync::atomic::AtomicBool,
    active_plays: Arc<ActivePlays>,
    editor_routes: Mutex<std::collections::HashSet<SocketAddrV4>>,
    studio_reservations: Mutex<std::collections::HashSet<SocketAddrV4>>,
    studio_transport: Arc<Mutex<StudioTransport>>,
    graph_owned: bool,
}

#[derive(Default)]
struct StudioTransport {
    routes: Vec<openkontrol_types::graph::DeckOscBinding>,
    graph_owned: bool,
    suspended: bool,
    epoch: Option<u64>,
}

impl StudioTransport {
    fn manages(&self, target: SocketAddrV4) -> bool {
        self.routes
            .iter()
            .any(|route| route.primary == target || route.reserve == Some(target))
    }

    fn permits(&self, target: SocketAddrV4, epoch: Option<u64>) -> bool {
        if self.manages(target) {
            !self.suspended && epoch.is_some() && self.epoch == epoch
        } else {
            !self.graph_owned
        }
    }
}

#[derive(serde::Serialize)]
pub struct TransportRouteInfo {
    pub primary: String,
    pub reserve: Option<String>,
    pub selected: Option<String>,
    pub deck: Option<u8>,
    pub on_air: bool,
    pub graph_managed: bool,
    pub editor_managed: bool,
    pub ready: bool,
}

#[derive(Clone, Copy)]
struct StandbyRoute {
    primary: SocketAddrV4,
    reserve: SocketAddrV4,
    route: OscRoute,
}

impl StandbyRoute {
    fn includes(self, address: SocketAddrV4) -> bool {
        self.primary == address || self.reserve == address
    }
}

fn bindings_preserve_pair(
    previous: &[StandbyRoute],
    next: &[StandbyRoute],
    primary: SocketAddrV4,
    target: SocketAddrV4,
) -> bool {
    next.iter()
        .find(|pair| pair.primary == primary && pair.includes(target))
        .is_some_and(|new| {
            previous
                .iter()
                .any(|old| old.primary == primary && old.reserve == new.reserve)
        })
}

fn receiver_address(host: &str, port: u16) -> anyhow::Result<SocketAddrV4> {
    let address: SocketAddrV4 = format!("{host}:{port}").parse()?;
    anyhow::ensure!(
        port > 0
            && !address.ip().is_unspecified()
            && !address.ip().is_broadcast()
            && !address.ip().is_multicast(),
        "OSC destination must be a unicast IPv4 receiver with a nonzero port"
    );
    Ok(address)
}

impl OscApi {
    pub fn new(event_bus: EventBus, port: u16) -> Self {
        Self {
            event_bus,
            port,
            status: Arc::default(),
            show: Arc::default(),
            destinations: Arc::new(DashMap::new()),
            standby_routes: Mutex::default(),
            selected: Mutex::default(),
            dispatch: Arc::default(),
            recovery_targets: Arc::default(),
            ready: std::sync::atomic::AtomicBool::new(false),
            active_plays: Arc::default(),
            editor_routes: Mutex::default(),
            studio_reservations: Mutex::default(),
            studio_transport: Arc::default(),
            graph_owned: false,
        }
    }

    pub fn with_show_gate(mut self, show: Arc<openkontrol_types::show::ShowGate>) -> Self {
        self.show = show;
        self
    }

    pub fn with_graph_owned_transport(mut self) -> Self {
        self.graph_owned = true;
        self.studio_transport.lock().unwrap().graph_owned = true;
        self
    }

    pub fn transport_ready(&self) -> bool {
        self.ready.load(std::sync::atomic::Ordering::Acquire) && self.status.lock().unwrap().bound
    }

    pub fn status_handle(&self) -> Arc<Mutex<OscRuntime>> {
        self.status.clone()
    }

    pub fn add_destination(&self, host: &str, port: u16) -> Result<(), anyhow::Error> {
        self.add_route(host, port, None)
    }

    pub fn add_route(&self, host: &str, port: u16, source_deck: Option<u8>) -> anyhow::Result<()> {
        self.add_graph(host, port, &RouteGraph::direct_osc(source_deck))
    }

    pub fn add_graph(&self, host: &str, port: u16, graph: &RouteGraph) -> anyhow::Result<()> {
        let route = graph
            .compile_osc()
            .map_err(|reason| anyhow::anyhow!(reason))?;
        let addr = receiver_address(host, port)?;
        let reserved = self.standby_routes.lock().unwrap();
        anyhow::ensure!(
            !reserved.iter().any(|pair| pair.includes(addr)),
            "OSC destination overlaps a standby route: {addr}"
        );
        let studio = self.studio_reservations.lock().unwrap();
        anyhow::ensure!(
            !studio.contains(&addr),
            "OSC destination belongs to the running Graph Studio plan: {addr}"
        );
        match self.destinations.entry(addr) {
            dashmap::mapref::entry::Entry::Vacant(entry) => {
                entry.insert(route);
            }
            dashmap::mapref::entry::Entry::Occupied(_) => {
                anyhow::bail!("Duplicate OSC destination: {addr}")
            }
        }
        self.status.lock().unwrap().destinations = self.destinations.len();
        info!("OSC destination added: {}:{}", host, port);
        Ok(())
    }

    pub fn add_standby_route(
        &self,
        primary: (&str, u16),
        reserve: (&str, u16),
        graph: &RouteGraph,
    ) -> anyhow::Result<()> {
        let primary = receiver_address(primary.0, primary.1)?;
        let reserve = receiver_address(reserve.0, reserve.1)?;
        let route = graph
            .compile_osc()
            .map_err(|reason| anyhow::anyhow!(reason))?;
        let mut configured = self.standby_routes.lock().unwrap();
        let studio = self.studio_reservations.lock().unwrap();
        anyhow::ensure!(
            !studio.contains(&primary) && !studio.contains(&reserve),
            "OSC endpoint belongs to Graph Studio"
        );
        anyhow::ensure!(
            primary != reserve,
            "OSC primary and reserve must be distinct"
        );
        anyhow::ensure!(
            !self.destinations.contains_key(&primary)
                && !self.destinations.contains_key(&reserve)
                && !configured
                    .iter()
                    .any(|pair| pair.includes(primary) || pair.includes(reserve)),
            "OSC primary or reserve overlaps another destination"
        );
        configured.push(StandbyRoute {
            primary,
            reserve,
            route,
        });
        Ok(())
    }

    async fn select_startup_destinations(&self) {
        let pairs = self.standby_routes.lock().unwrap().clone();
        let mut observations = Vec::new();
        for pair in pairs {
            // Selection happens before subscribing to show events. Never replay
            // a command to a different receiver after an ambiguous UDP send.
            let (target, description) = match verify_receiver(pair.primary).await {
                Ok(_) => (
                    Some(pair.primary),
                    format!("Primary {} acknowledged startup probe", pair.primary),
                ),
                Err(primary_error) => {
                    let stopped = [OscType::String("stopped".into())];
                    match exchange(
                        pair.primary,
                        "/openkontrol/status",
                        "/openkontrol/state",
                        &stopped,
                    )
                    .await
                    {
                        Ok(()) => match verify_receiver(pair.reserve).await {
                            Ok(_) => match exchange(
                                pair.reserve,
                                "/openkontrol/status",
                                "/openkontrol/state",
                                &stopped,
                            )
                            .await
                            {
                                Ok(()) => (
                                    Some(pair.reserve),
                                    format!(
                                        "Primary {} is stopped; verified idle reserve {} selected",
                                        pair.primary, pair.reserve
                                    ),
                                ),
                                Err(error) => (
                                    None,
                                    format!(
                                        "Route blocked: reserve idle state unverified ({error})"
                                    ),
                                ),
                            },
                            Err(error) => (
                                None,
                                format!("Route blocked: reserve probe failed ({error})"),
                            ),
                        },
                        Err(error) => (
                            None,
                            format!(
                                "Route blocked: primary probe failed ({primary_error}); stopped state unverified ({error})"
                            ),
                        ),
                    }
                }
            };
            if let Some(target) = target {
                self.destinations.insert(target, pair.route);
                self.selected.lock().unwrap().insert(pair.primary, target);
            }
            info!("{description}");
            observations.push(description);
        }
        let mut status = self.status.lock().unwrap();
        status.destinations = self.destinations.len();
        status.startup_failover = observations;
    }

    /// Select the primary for an installed pair only after both receivers report idle.
    pub async fn verify_pair_primary(&self, primary: SocketAddrV4) -> anyhow::Result<SocketAddrV4> {
        anyhow::ensure!(
            self.graph_owned && self.transport_ready(),
            "The graph OSC sender is not ready"
        );
        let _handover = self.show.begin_handover().map_err(anyhow::Error::msg)?;
        let pair = self
            .standby_routes
            .lock()
            .unwrap()
            .iter()
            .find(|pair| pair.primary == primary)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("No installed primary/reserve pair at {primary}"))?;
        drop(self.dispatch.lock().await);
        for target in [pair.primary, pair.reserve] {
            exchange(
                target,
                "/openkontrol/status",
                "/openkontrol/state",
                &[OscType::String("stopped".into())],
            )
            .await
            .map_err(|error| anyhow::anyhow!("Cannot confirm {target} is idle: {error}"))?;
        }
        let _dispatch = self.dispatch.lock().await;
        self.destinations.remove(&pair.reserve);
        self.destinations.insert(primary, pair.route);
        self.recovery_targets.insert(primary, ());
        self.selected.lock().unwrap().insert(primary, primary);
        self.status.lock().unwrap().destinations = self.destinations.len();
        Ok(primary)
    }

    /// Cooperating receivers implement idempotent stop and fresh state replies.
    /// This operation never sends a play action or arms the show.
    pub async fn switch_to_reserve(&self, primary: SocketAddrV4) -> anyhow::Result<SocketAddrV4> {
        anyhow::ensure!(
            self.ready.load(std::sync::atomic::Ordering::Acquire),
            "OSC sender is not ready"
        );
        anyhow::ensure!(self.status.lock().unwrap().bound, "OSC sender is offline");
        let handover = self
            .show
            .begin_handover()
            .map_err(|error| anyhow::anyhow!(error))?;
        let pair = self
            .standby_routes
            .lock()
            .unwrap()
            .iter()
            .find(|pair| pair.primary == primary)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("No approved reserve for {primary}"))?;
        let selected = self.selected.lock().unwrap().get(&primary).copied();
        if selected == Some(pair.reserve) && self.destinations.contains_key(&pair.reserve) {
            return Ok(pair.reserve);
        }
        anyhow::ensure!(
            self.graph_owned || selected == Some(pair.primary) && self.destinations.contains_key(&pair.primary),
            "Primary route is inactive. Verify both destinations and restart with the show disarmed."
        );
        // No in-flight dispatch can race past the stop. The show gate stays closed
        // throughout network I/O, so the worker can keep consuming new events.
        drop(self.dispatch.lock().await);
        verify_receiver(pair.reserve)
            .await
            .map_err(|error| anyhow::anyhow!("Reserve unavailable: {error}"))?;
        exchange(pair.primary, "/openkontrol/stop", "/openkontrol/stopped", &[]).await
            .map_err(|error| anyhow::anyhow!("Primary did not confirm stop. Reserve stays closed. Stop the primary at the receiver and retry: {error}"))?;
        exchange(pair.primary, "/openkontrol/status", "/openkontrol/state", &[OscType::String("stopped".into())]).await
            .map_err(|error| anyhow::anyhow!("Primary stopped state is unverified. Reserve stays closed. Check the receiver and retry: {error}"))?;
        exchange(
            pair.reserve,
            "/openkontrol/status",
            "/openkontrol/state",
            &[OscType::String("stopped".into())],
        )
        .await
        .map_err(|error| {
            anyhow::anyhow!("Reserve is not confirmed idle. Show remains disarmed: {error}")
        })?;
        let _dispatch = self.dispatch.lock().await;
        self.destinations.remove(&pair.primary);
        let policy = self
            .studio_transport
            .lock()
            .unwrap()
            .routes
            .iter()
            .find(|route| route.primary == primary)
            .map_or(pair.route, |route| route.route);
        self.destinations.insert(pair.reserve, policy);
        self.recovery_targets.insert(pair.reserve, ());
        self.selected.lock().unwrap().insert(primary, pair.reserve);
        let mut status = self.status.lock().unwrap();
        status.destinations = self.destinations.len();
        status.startup_failover.push(format!(
            "Primary {primary} confirmed stopped; reserve {} selected while disarmed",
            pair.reserve
        ));
        drop(handover);
        Ok(pair.reserve)
    }

    /// Replace generic destination reservations and transport bindings atomically
    /// while disarmed. An existing route may be adopted only with the same policy.
    pub fn install_studio_routes(
        &self,
        targets: std::collections::HashSet<SocketAddrV4>,
        routes: Vec<openkontrol_types::graph::DeckOscBinding>,
    ) -> anyhow::Result<()> {
        self.commit_studio_routes(targets, routes, || Ok(()))
    }

    /// Run the durable commit after validating ownership and before publishing
    /// the new bindings. Failure leaves the old adapter plan in place.
    pub fn commit_studio_routes(
        &self,
        targets: std::collections::HashSet<SocketAddrV4>,
        routes: Vec<openkontrol_types::graph::DeckOscBinding>,
        commit: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.show.status().handover,
            "OSC route changes require a show handover"
        );
        let mut transport = self.studio_transport.lock().unwrap();
        // The worker takes dispatch before inspecting transport. Drop this guard
        // before attempting that lock; the show handover serializes installs.
        let changes_transport = !routes.is_empty() || !transport.routes.is_empty();
        drop(transport);
        let _dispatch = if changes_transport {
            Some(self.dispatch.try_lock().map_err(|_| {
                anyhow::anyhow!("OSC transport is busy. Keep the show disarmed and retry.")
            })?)
        } else {
            None
        };
        let mut pairs = self.standby_routes.lock().unwrap();
        let mut studio = self.studio_reservations.lock().unwrap();
        transport = self.studio_transport.lock().unwrap();
        for &address in &targets {
            anyhow::ensure!(
                (!self.destinations.contains_key(&address) || transport.manages(address))
                    && (self.graph_owned || !pairs.iter().any(|pair| pair.includes(address))),
                "Graph Studio destination overlaps an existing show route: {address}"
            );
        }
        if !changes_transport {
            commit()?;
            *studio = targets;
            return Ok(());
        }
        anyhow::ensure!(
            routes.is_empty()
                || self.ready.load(std::sync::atomic::Ordering::Acquire)
                    && self.status.lock().unwrap().bound,
            "The OpenKontrol OSC transport is unavailable"
        );
        let mut candidates = targets.clone();
        let mut affected = candidates.clone();
        let mut selected = self.selected.lock().unwrap();
        let mut bindings = Vec::new();
        let mut next_pairs = Vec::new();
        for binding in &routes {
            let primary = binding.primary;
            anyhow::ensure!(
                candidates.insert(primary),
                "Duplicate OSC receiver: {primary}"
            );
            affected.insert(primary);
            let target = if let Some(reserve) = binding.reserve {
                anyhow::ensure!(
                    candidates.insert(reserve),
                    "Duplicate OSC receiver: {reserve}"
                );
                affected.insert(reserve);
                anyhow::ensure!(
                    self.graph_owned
                        || pairs.iter().any(|pair| pair.primary == primary
                            && pair.reserve == reserve
                            && (pair.route == binding.route || transport.manages(primary))),
                    "Reserve configuration for {primary} differs from the approved pair"
                );
                let unchanged = pairs
                    .iter()
                    .any(|pair| pair.primary == primary && pair.reserve == reserve);
                next_pairs.push(StandbyRoute {
                    primary,
                    reserve,
                    route: binding.route,
                });
                if !self.graph_owned || unchanged {
                    selected.get(&primary).copied()
                } else {
                    None
                }
            } else {
                anyhow::ensure!(
                    self.graph_owned || !pairs.iter().any(|pair| pair.includes(primary)),
                    "{primary} belongs to an approved primary/reserve pair"
                );
                let existing = self.destinations.get(&primary);
                anyhow::ensure!(
                    existing
                        .is_none_or(|route| transport.manages(primary) || *route == binding.route),
                    "Existing route for {primary} has different deck or on-air settings"
                );
                Some(primary)
            };
            if let Some(target) = target {
                bindings.push((target, binding.route));
            }
        }
        for previous in &transport.routes {
            affected.insert(previous.primary);
            affected.extend(previous.reserve);
        }
        anyhow::ensure!(
            !self
                .active_plays
                .iter()
                .any(|entry| affected.contains(&entry.key().0)),
            "OSC transport stop is pending. Keep the show disarmed and retry."
        );

        commit()?;
        let mut editor = self.editor_routes.lock().unwrap();
        for previous in &transport.routes {
            self.destinations.remove(&previous.primary);
            if let Some(reserve) = previous.reserve {
                self.destinations.remove(&reserve);
            }
        }
        for (target, route) in bindings {
            self.destinations.insert(target, route);
            editor.remove(&target);
        }
        if self.graph_owned {
            selected.retain(|primary, target| {
                bindings_preserve_pair(&pairs, &next_pairs, *primary, *target)
            });
            *pairs = next_pairs;
            self.recovery_targets
                .retain(|address, _| selected.values().any(|target| target == address));
        }
        transport.routes = routes;
        transport.suspended = false;
        transport.epoch = None;
        *studio = targets;
        self.status.lock().unwrap().destinations = self.destinations.len();
        Ok(())
    }

    pub fn set_studio_epoch(&self, epoch: Option<u64>) {
        self.studio_transport.lock().unwrap().epoch = epoch;
    }

    pub fn suspend_studio_transport(&self) {
        self.studio_transport.lock().unwrap().suspended = true;
    }

    pub fn transport_routes(&self) -> Vec<TransportRouteInfo> {
        let pairs = self.standby_routes.lock().unwrap();
        let studio = self.studio_transport.lock().unwrap();
        let selected = self.selected.lock().unwrap();
        let editor = self.editor_routes.lock().unwrap();
        let bound = self.ready.load(std::sync::atomic::Ordering::Acquire)
            && self.status.lock().unwrap().bound;
        let describe = |primary: SocketAddrV4,
                        reserve: Option<SocketAddrV4>,
                        current: Option<SocketAddrV4>,
                        route: OscRoute| {
            let graph_managed = studio.manages(primary);
            let selected = current.filter(|target| self.destinations.contains_key(target));
            TransportRouteInfo {
                primary: primary.to_string(),
                reserve: reserve.map(|target: SocketAddrV4| target.to_string()),
                selected: selected.map(|target| target.to_string()),
                deck: route.source_deck(),
                on_air: route.requires_on_air(),
                graph_managed,
                editor_managed: editor.contains(&primary),
                ready: bound && selected.is_some() && !(graph_managed && studio.suspended),
            }
        };
        let mut routes: Vec<_> = pairs
            .iter()
            .map(|pair| {
                describe(
                    pair.primary,
                    Some(pair.reserve),
                    selected.get(&pair.primary).copied(),
                    pair.route,
                )
            })
            .collect();
        routes.extend(self.destinations.iter().filter_map(|entry| {
            let &address = entry.key();
            (!pairs.iter().any(|pair| pair.includes(address)))
                .then(|| describe(address, None, Some(address), *entry.value()))
        }));
        routes.sort_unstable_by(|a, b| a.primary.cmp(&b.primary));
        routes
    }

    pub fn editor_destinations(&self) -> Vec<SocketAddrV4> {
        let mut destinations: Vec<_> = self.editor_routes.lock().unwrap().iter().copied().collect();
        destinations.sort_unstable();
        destinations
    }

    pub async fn activate_editor_route(
        &self,
        host: &str,
        port: u16,
        graph: &RouteGraph,
    ) -> anyhow::Result<()> {
        let address = receiver_address(host, port)?;
        let _handover = self.show.begin_handover().map_err(anyhow::Error::msg)?;
        let _dispatch = self.dispatch.lock().await;
        anyhow::ensure!(
            self.ready.load(std::sync::atomic::Ordering::Acquire)
                && self.status.lock().unwrap().bound,
            "OSC sender is unavailable"
        );
        self.add_graph(host, port, graph)?;
        self.editor_routes.lock().unwrap().insert(address);
        Ok(())
    }

    pub async fn deactivate_editor_route(&self, host: &str, port: u16) -> anyhow::Result<()> {
        let address = receiver_address(host, port)?;
        let _handover = self.show.begin_handover().map_err(anyhow::Error::msg)?;
        let _dispatch = self.dispatch.lock().await;
        let mut routes = self.editor_routes.lock().unwrap();
        anyhow::ensure!(
            routes.contains(&address),
            "This endpoint is not an active editor route"
        );
        anyhow::ensure!(
            !self
                .active_plays
                .iter()
                .any(|entry| entry.key().0 == address),
            "Transport stop is pending. Keep the show disarmed and retry."
        );
        self.remove_destination(host, port);
        routes.remove(&address);
        Ok(())
    }

    pub fn remove_destination(&self, host: &str, port: u16) {
        if let Ok(addr) = format!("{host}:{port}").parse::<SocketAddrV4>() {
            self.destinations.remove(&addr);
        }
        self.status.lock().unwrap().destinations = self.destinations.len();
    }

    pub async fn start(&self) -> Result<(), anyhow::Error> {
        let port = if self.port == 0 {
            0
        } else {
            self.port
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("OSC source port overflow"))?
        };
        let bind_addr = format!("0.0.0.0:{}", port);
        let socket = match UdpSocket::bind(&bind_addr).await {
            Ok(socket) => socket,
            Err(error) => {
                self.status.lock().unwrap().last_error = Some(error.to_string());
                return Err(error.into());
            }
        };
        {
            let mut status = self.status.lock().unwrap();
            status.bound = true;
            status.last_error = None;
        }
        if !self.graph_owned {
            self.select_startup_destinations().await;
        }
        let status = self.status.clone();
        info!("OSC sender bound to {}", socket.local_addr()?);

        let destinations = self.destinations.clone();
        let event_bus = self.event_bus.clone();
        let mut rx = event_bus.subscribe("*");

        let osc_tx = socket;
        let show = self.show.clone();
        let dispatch = self.dispatch.clone();
        let recovery_targets = self.recovery_targets.clone();
        let pairs = self.standby_routes.lock().unwrap().clone();
        let active_plays = self.active_plays.clone();
        let studio_transport = self.studio_transport.clone();
        tokio::spawn(async move {
            let mut on_air = OnAirSources::default();
            let mut transport = HashMap::new();
            let arming_required = show.status().required;
            let mut expires = tokio::time::interval(Duration::from_millis(250));
            expires.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let event = tokio::select! {
                    _ = expires.tick() => None,
                    received = rx.recv() => match received {
                        Ok(event) => {
                            on_air.update(&event, Instant::now());
                            Some(event)
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            on_air = OnAirSources::default();
                            transport.clear();
                            None
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                };
                let _guard = dispatch.lock().await;
                let now = Instant::now();
                let epoch = show.armed_epoch();
                let revoked: Vec<_> = {
                    let studio = studio_transport.lock().unwrap();
                    active_plays
                        .iter()
                        .filter_map(|entry| {
                            let &(target, player) = entry.key();
                            let transport = entry.value();
                            (!show.allows_output()
                                || transport.epoch != epoch
                                || !studio.permits(target, epoch)
                                || (transport.on_air_required
                                    && on_air.confirmed(player, now) != Some(true))
                                || (transport.source_confirmed
                                    && on_air.confirmed(player, now).is_none()))
                            .then_some((target, player))
                        })
                        .collect()
                };
                for (target, player) in revoked {
                    if destinations.contains_key(&target) {
                        if let Some(bytes) = encode(&play_packet(player, false)) {
                            if send(&osc_tx, &status, target, &bytes).await {
                                active_plays.remove(&(target, player));
                            }
                        }
                    } else {
                        active_plays.remove(&(target, player));
                    }
                }

                let Some(event) = event else { continue };
                let fresh_play = match &event {
                    SystemEvent::DeckPlay(state) => {
                        transport.insert(state.player.0, true) == Some(false)
                    }
                    SystemEvent::DeckPause(state) | SystemEvent::DeckCue(state) => {
                        transport.insert(state.player.0, false);
                        false
                    }
                    _ => false,
                };
                let Some((player, packet)) = event_to_osc(&event) else {
                    continue;
                };
                let Some(bytes) = encode(&packet) else {
                    continue;
                };
                let transport_source = match &event {
                    SystemEvent::DeckPlay(state) | SystemEvent::DeckPause(state) => {
                        state.status_source
                    }
                    _ => None,
                };
                let confirmed =
                    transport_source.and_then(|source| on_air.confirmed_at(player, source, now));
                let targets: Vec<_> = destinations
                    .iter()
                    .filter(|route| {
                        route.value().decide(player, confirmed, false) == RouteDecision::Deliver
                    })
                    .map(|route| (*route.key(), route.value().requires_on_air()))
                    .collect();
                for (target, guarded) in targets {
                    if !show.allows_output() {
                        break;
                    }
                    let key = (target, player);
                    let playing = match event {
                        SystemEvent::DeckPlay(_) => Some(true),
                        SystemEvent::DeckPause(_) => Some(false),
                        _ => None,
                    };
                    if playing == Some(true)
                        && recovery_targets.contains_key(&target)
                        && !fresh_play
                    {
                        continue;
                    }
                    if (guarded && playing.is_none())
                        || ((guarded
                            || arming_required
                            || pairs.iter().any(|pair| pair.includes(target)))
                            && playing
                                .is_some_and(|playing| active_plays.contains_key(&key) == playing))
                    {
                        continue;
                    }
                    let sent = if arming_required {
                        if let Some(epoch) = epoch {
                            let ready = osc_tx.writable().await;
                            let result = show
                                .with_armed_epoch(epoch, || {
                                    let transport = studio_transport.lock().unwrap();
                                    transport.permits(target, Some(epoch)).then(|| {
                                        ready.and_then(|()| {
                                            osc_tx.try_send_to(&bytes, target.into())
                                        })
                                    })
                                })
                                .flatten();
                            result.is_some_and(|result| record_send(&status, target, result))
                        } else {
                            false
                        }
                    } else {
                        send(&osc_tx, &status, target, &bytes).await
                    };
                    if sent && (guarded || arming_required) {
                        match playing {
                            Some(true) => {
                                active_plays.insert(
                                    key,
                                    ActivePlay {
                                        on_air_required: guarded,
                                        source_confirmed: arming_required && confirmed.is_some(),
                                        epoch,
                                    },
                                );
                            }
                            Some(false) => {
                                active_plays.remove(&key);
                            }
                            None => {}
                        }
                    }
                }
            }
            status.lock().unwrap().bound = false;
        });

        self.ready.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

#[derive(Default)]
struct OnAirSources {
    devices: HashMap<DeviceId, (u8, IpAddr)>,
    status: HashMap<u8, (bool, Instant, IpAddr)>,
}

impl OnAirSources {
    fn update(&mut self, event: &SystemEvent, now: Instant) {
        match event {
            SystemEvent::DeviceConnected(device) | SystemEvent::DeviceUpdated(device) => {
                let previous = self.devices.get(&device.id).copied();
                let current = device
                    .player_number
                    .filter(|_| device.connected)
                    .map(|player| (player, IpAddr::V4(device.ip)));
                if previous != current {
                    if let Some((player, _)) = previous {
                        self.status.remove(&player);
                    }
                    if let Some(identity) = current {
                        self.devices.insert(device.id, identity);
                        self.status.remove(&identity.0);
                    } else {
                        self.devices.remove(&device.id);
                    }
                }
            }
            SystemEvent::DeviceDisconnected(id) => {
                if let Some((player, _)) = self.devices.remove(id) {
                    self.status.remove(&player);
                }
            }
            SystemEvent::DeckOnAirObserved {
                player,
                on_air,
                source,
            } => {
                self.status.insert(*player, (*on_air, now, *source));
            }
            SystemEvent::DeckPlay(state) | SystemEvent::DeckPause(state) => {
                if let Some(source) = state.status_source {
                    self.status
                        .insert(state.player.0, (state.on_air, now, source));
                }
            }
            _ => {}
        }
    }

    fn confirmed_at(&self, player: u8, origin: IpAddr, now: Instant) -> Option<bool> {
        let (_, _, source) = self.status.get(&player)?;
        (origin == *source)
            .then(|| self.confirmed(player, now))
            .flatten()
    }

    fn confirmed(&self, player: u8, now: Instant) -> Option<bool> {
        let (flag, observed, source) = self.status.get(&player)?;
        let mut identities = self
            .devices
            .values()
            .filter(|identity| identity.0 == player);
        let (_, ip) = identities.next()?;
        (identities.next().is_none()
            && source == ip
            && now.duration_since(*observed) <= Duration::from_secs(2))
        .then_some(*flag)
    }
}

#[derive(serde::Serialize)]
pub struct ReceiverVerification {
    pub endpoint: String,
    pub round_trip_ms: u64,
}

/// A compatible receiver must echo the nonce in /openkontrol/ack from its receiving port.
pub async fn verify_receiver(target: SocketAddrV4) -> anyhow::Result<ReceiverVerification> {
    anyhow::ensure!(
        target.port() > 0
            && !target.ip().is_unspecified()
            && !target.ip().is_broadcast()
            && !target.ip().is_multicast(),
        "Choose a unicast IPv4 receiver and a nonzero port"
    );
    let started = Instant::now();
    exchange(target, "/openkontrol/probe", "/openkontrol/ack", &[]).await?;
    Ok(ReceiverVerification {
        endpoint: target.to_string(),
        round_trip_ms: started.elapsed().as_millis() as u64,
    })
}

async fn exchange(
    target: SocketAddrV4,
    command: &str,
    expected: &str,
    state: &[OscType],
) -> anyhow::Result<()> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.connect(target).await?;
    let nonce = OscType::String(uuid::Uuid::new_v4().to_string());
    let packet = OscPacket::Message(OscMessage {
        addr: command.into(),
        args: vec![nonce.clone()],
    });
    let bytes = encode(&packet).ok_or_else(|| anyhow::anyhow!("Cannot encode OSC request"))?;
    socket.send(&bytes).await?;
    let mut expected_args = vec![nonce];
    expected_args.extend_from_slice(state);
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut buffer = [0; 1024];
        loop {
            let count = socket.recv(&mut buffer).await?;
            if let Ok(OscPacket::Message(message)) = rosc::decoder::decode(&buffer[..count]) {
                if message.addr == expected && message.args == expected_args {
                    break;
                }
            }
        }
        Ok::<_, std::io::Error>(())
    })
    .await
    .map_err(|_| anyhow::anyhow!("No matching {expected} reply from {target}"))??;
    Ok(())
}

fn encode(packet: &OscPacket) -> Option<Vec<u8>> {
    match rosc::encoder::encode(packet) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            warn!(?error, "OSC encoding failed");
            None
        }
    }
}

async fn send(
    socket: &UdpSocket,
    status: &Mutex<OscRuntime>,
    target: SocketAddrV4,
    bytes: &[u8],
) -> bool {
    record_send(status, target, socket.send_to(bytes, target).await)
}

fn record_send(
    status: &Mutex<OscRuntime>,
    target: SocketAddrV4,
    result: std::io::Result<usize>,
) -> bool {
    let mut status = status.lock().unwrap();
    match result {
        Ok(_) => {
            status.datagrams_sent += 1;
            status.last_sent = Some(Instant::now());
            true
        }
        Err(error) => {
            status.send_errors += 1;
            status.last_error = Some(format!("{target}: {error}"));
            warn!(%target, %error, "OSC send failed");
            false
        }
    }
}

fn play_packet(player: u8, playing: bool) -> OscPacket {
    OscPacket::Message(OscMessage {
        addr: format!("/cdj/{player}/play"),
        args: vec![OscType::Int(i32::from(playing))],
    })
}

fn event_to_osc(event: &SystemEvent) -> Option<(u8, OscPacket)> {
    match event {
        SystemEvent::DeckPlay(state) => Some((state.player.0, play_packet(state.player.0, true))),
        SystemEvent::DeckPause(state) => Some((state.player.0, play_packet(state.player.0, false))),
        SystemEvent::TimingUpdate(timing) => {
            let msg = OscMessage {
                addr: format!("/cdj/{}/bpm", timing.player),
                args: vec![OscType::Float(timing.current_bpm as f32)],
            };
            Some((timing.player, OscPacket::Message(msg)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openkontrol_types::deck::DeckState;

    async fn cooperating_receiver(
        reports_stopped: bool,
    ) -> (
        SocketAddrV4,
        tokio::sync::mpsc::UnboundedReceiver<OscMessage>,
        tokio::task::JoinHandle<()>,
    ) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let std::net::SocketAddr::V4(address) = socket.local_addr().unwrap() else {
            unreachable!()
        };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let worker = tokio::spawn(async move {
            let mut buffer = [0; 1024];
            while let Ok((count, sender)) = socket.recv_from(&mut buffer).await {
                let Ok(OscPacket::Message(message)) = rosc::decoder::decode(&buffer[..count])
                else {
                    continue;
                };
                let reply_address = match message.addr.as_str() {
                    "/openkontrol/probe" => "/openkontrol/ack",
                    "/openkontrol/stop" => "/openkontrol/stopped",
                    "/openkontrol/status" => "/openkontrol/state",
                    _ => {
                        let _ = tx.send(message);
                        continue;
                    }
                };
                let status_request = message.addr == "/openkontrol/status";
                let mut args = message.args;
                if status_request {
                    args.push(OscType::String(
                        if reports_stopped {
                            "stopped"
                        } else {
                            "playing"
                        }
                        .into(),
                    ));
                }
                let reply = encode(&OscPacket::Message(OscMessage {
                    addr: reply_address.into(),
                    args,
                }))
                .unwrap();
                socket.send_to(&reply, sender).await.unwrap();
            }
        });
        (address, rx, worker)
    }

    #[tokio::test]
    async fn explicit_route_stops_on_source_loss_despite_master_churn() {
        use openkontrol_types::{
            deck::DeckState,
            device::{DeviceInfo, DeviceModel},
            PlayerId, Timestamp,
        };

        let bus = EventBus::default();
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let osc = OscApi::new(bus.clone(), 0).with_show_gate(show.clone());
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        osc.add_route("127.0.0.1", receiver.local_addr().unwrap().port(), Some(1))
            .unwrap();
        osc.start().await.unwrap();
        show.set_armed(true).unwrap();
        let id = DeviceId::new();
        let device = DeviceInfo {
            id,
            model: DeviceModel::Cdj3000,
            ip: "192.0.2.2".parse().unwrap(),
            mac: [2, 1, 2, 3, 4, 5],
            player_number: Some(1),
            device_name: "Stress deck".into(),
            firmware_version: String::new(),
            connected: true,
            last_seen: Timestamp::now(),
            first_seen: Timestamp::now(),
        };
        let origin = IpAddr::V4(device.ip);
        let mut bytes = [0; 256];
        for _ in 0..8 {
            bus.publish(SystemEvent::DeviceConnected(device.clone()));
            bus.publish(SystemEvent::DeckOnAirObserved {
                player: 1,
                on_air: false,
                source: origin,
            });
            for index in 0..100 {
                for deck in 1..=4 {
                    bus.publish(SystemEvent::DeckPlay(DeckState {
                        player: PlayerId(deck),
                        playing: true,
                        master: deck == index % 4 + 1,
                        status_source: (deck == 1).then_some(origin),
                        ..DeckState::default()
                    }));
                }
            }
            bus.publish(SystemEvent::DeviceDisconnected(id));
            for playing in [true, false] {
                let count = tokio::time::timeout(Duration::from_secs(1), receiver.recv(&mut bytes))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    rosc::decoder::decode(&bytes[..count]).unwrap(),
                    play_packet(1, playing)
                );
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(100), receiver.recv(&mut bytes))
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    #[ignore = "requires offline JSON replay of a physical Teensy PCAP"]
    async fn captured_playing_status_triggers_exactly_once_until_disarm() {
        use std::io::BufRead;
        let path = std::env::var_os("OPENKONTROL_TEENSY_REPLAY")
            .expect("Set path to captured replay JSONL");
        let file = std::fs::File::open(path).unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bus = EventBus::default();
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let osc = OscApi::new(bus.clone(), 0).with_show_gate(show.clone());
        let port = receiver.local_addr().unwrap().port();
        let graph: RouteGraph = serde_json::from_value(serde_json::json!({
            "version": 1,
            "nodes": [{"id": 21, "kind": "deck_input", "deck": 1}, {"id": 80, "kind": "osc_output"}],
            "edges": [{"from": 21, "to": 80}]
        })).unwrap();
        osc.start().await.unwrap();
        show.set_armed(true).unwrap();
        assert!(osc
            .activate_editor_route("127.0.0.1", port, &graph)
            .await
            .is_err());
        show.set_armed(false).unwrap();
        osc.activate_editor_route("127.0.0.1", port, &graph)
            .await
            .unwrap();
        assert_eq!(osc.editor_destinations().len(), 1);
        assert!(osc
            .activate_editor_route("127.0.0.1", port, &graph)
            .await
            .is_err());
        show.set_armed(true).unwrap();
        assert!(osc
            .deactivate_editor_route("127.0.0.1", port)
            .await
            .is_err());

        let mut statuses = 0;
        for line in std::io::BufReader::new(file).lines() {
            let capture: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
            let data = &capture["decoded"];
            if capture["port"] != 50002 || data["deck"] != 1 || data["playing"] != true {
                continue;
            }
            statuses += 1;
            bus.publish(SystemEvent::DeckPlay(openkontrol_types::deck::DeckState {
                playing: true,
                bpm: data["bpm"].as_f64().unwrap(),
                master: data["master"].as_bool().unwrap(),
                status_source: Some(capture["source"].as_str().unwrap().parse().unwrap()),
                ..Default::default()
            }));
        }
        assert!(statuses > 1);
        let mut bytes = [0; 1024];
        let count = tokio::time::timeout(Duration::from_secs(1), receiver.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            rosc::decoder::decode(&bytes[..count]).unwrap(),
            play_packet(1, true)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(150), receiver.recv(&mut bytes))
                .await
                .is_err()
        );
        show.set_armed(false).unwrap();
        let count = tokio::time::timeout(Duration::from_secs(1), receiver.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            rosc::decoder::decode(&bytes[..count]).unwrap(),
            play_packet(1, false)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(150), receiver.recv(&mut bytes))
                .await
                .is_err()
        );
        osc.deactivate_editor_route("127.0.0.1", port)
            .await
            .unwrap();
        assert!(osc.editor_destinations().is_empty());
        show.set_armed(true).unwrap();
        bus.publish(SystemEvent::DeckPlay(Default::default()));
        assert!(
            tokio::time::timeout(Duration::from_millis(150), receiver.recv(&mut bytes))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn editor_cannot_remove_configured_routes_or_skip_pending_stop() {
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let osc = OscApi::new(EventBus::default(), 0).with_show_gate(show);
        let graph = RouteGraph::direct_osc(Some(1));
        let configured = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let configured_port = configured.local_addr().unwrap().port();
        osc.add_graph("127.0.0.1", configured_port, &graph).unwrap();
        osc.start().await.unwrap();
        assert!(osc
            .deactivate_editor_route("127.0.0.1", configured_port)
            .await
            .is_err());
        assert!(osc
            .activate_editor_route("127.0.0.1", configured_port, &graph)
            .await
            .is_err());
        let editor = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = receiver_address("127.0.0.1", editor.local_addr().unwrap().port()).unwrap();
        osc.activate_editor_route("127.0.0.1", address.port(), &graph)
            .await
            .unwrap();
        let (_gate, guard) = (
            osc.show.begin_handover().unwrap(),
            osc.dispatch.lock().await,
        );
        osc.active_plays.insert(
            (address, 1),
            ActivePlay {
                on_air_required: false,
                source_confirmed: true,
                epoch: None,
            },
        );
        drop(_gate);
        let removal = osc.deactivate_editor_route("127.0.0.1", address.port());
        tokio::pin!(removal);
        assert!(tokio::time::timeout(Duration::ZERO, &mut removal)
            .await
            .is_err());
        drop(guard);
        // The mutation races the already queued stop. In either order the
        // receiver must get its stop before the route can disappear.
        let result = removal.await;
        let mut bytes = [0; 1024];
        let count = tokio::time::timeout(Duration::from_secs(1), editor.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            rosc::decoder::decode(&bytes[..count]).unwrap(),
            play_packet(1, false)
        );
        if result.is_err() {
            osc.deactivate_editor_route("127.0.0.1", address.port())
                .await
                .unwrap();
        }
        assert!(osc.editor_destinations().is_empty());
    }

    #[tokio::test]
    async fn graph_owned_pair_cannot_send_until_verified_and_failed_commit_keeps_old_owner() {
        use openkontrol_types::graph::DeckOscBinding;
        let (primary, mut primary_events, primary_worker) = cooperating_receiver(true).await;
        let (reserve, mut reserve_events, reserve_worker) = cooperating_receiver(true).await;
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0)
            .with_show_gate(show.clone())
            .with_graph_owned_transport();
        osc.start().await.unwrap();
        let binding = DeckOscBinding {
            primary,
            reserve: Some(reserve),
            route: OscRoute::new(Some(1), false).unwrap(),
        };
        {
            let _handover = show.begin_handover().unwrap();
            assert!(osc
                .commit_studio_routes(Default::default(), vec![binding], || anyhow::bail!(
                    "write failed"
                ))
                .is_err());
            assert!(osc.transport_routes().is_empty());
            osc.install_studio_routes(Default::default(), vec![binding])
                .unwrap();
        }
        assert!(osc.transport_routes()[0].selected.is_none());
        let play = || SystemEvent::DeckPlay(openkontrol_types::deck::DeckState::default());
        let pause = || SystemEvent::DeckPause(openkontrol_types::deck::DeckState::default());
        show.set_armed(true).unwrap();
        osc.set_studio_epoch(show.armed_epoch());
        bus.publish(pause());
        bus.publish(play());
        assert!(
            tokio::time::timeout(Duration::from_millis(80), primary_events.recv())
                .await
                .is_err()
        );
        assert!(reserve_events.try_recv().is_err());

        show.set_armed(false).unwrap();
        assert_eq!(osc.verify_pair_primary(primary).await.unwrap(), primary);
        show.set_armed(true).unwrap();
        osc.set_studio_epoch(show.armed_epoch());
        bus.publish(pause());
        bus.publish(play());
        let message = tokio::time::timeout(Duration::from_secs(1), primary_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(message.args, vec![OscType::Int(1)]);
        assert!(reserve_events.try_recv().is_err());

        show.set_armed(false).unwrap();
        assert_eq!(osc.switch_to_reserve(primary).await.unwrap(), reserve);
        show.set_armed(true).unwrap();
        osc.set_studio_epoch(show.armed_epoch());
        bus.publish(pause());
        bus.publish(play());
        let message = tokio::time::timeout(Duration::from_secs(1), reserve_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(message.args, vec![OscType::Int(1)]);
        while let Ok(message) = primary_events.try_recv() {
            assert_eq!(message.args, vec![OscType::Int(0)]);
        }
        primary_worker.abort();
        reserve_worker.abort();
    }

    #[tokio::test]
    async fn graph_adoption_keeps_approved_reserve_and_single_transport_owner() {
        use openkontrol_types::graph::DeckOscBinding;
        let (primary, mut primary_events, primary_worker) = cooperating_receiver(true).await;
        let (reserve, mut reserve_events, reserve_worker) = cooperating_receiver(true).await;
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0).with_show_gate(show.clone());
        let graph = RouteGraph::direct_osc(Some(1));
        osc.add_standby_route(
            ("127.0.0.1", primary.port()),
            ("127.0.0.1", reserve.port()),
            &graph,
        )
        .unwrap();
        osc.start().await.unwrap();
        let binding = DeckOscBinding {
            primary,
            reserve: Some(reserve),
            route: graph.compile_osc().unwrap(),
        };

        {
            let _handover = show.begin_handover().unwrap();
            let mismatch = DeckOscBinding {
                route: OscRoute::new(Some(2), false).unwrap(),
                ..binding
            };
            assert!(osc
                .install_studio_routes(Default::default(), vec![mismatch])
                .is_err());
            assert!(!osc.transport_routes()[0].graph_managed);
            osc.install_studio_routes(Default::default(), vec![binding])
                .unwrap();
        }
        let route = &osc.transport_routes()[0];
        assert_eq!(
            route.selected.as_deref(),
            Some(primary.to_string().as_str())
        );
        assert!(route.graph_managed);
        assert_eq!(osc.switch_to_reserve(primary).await.unwrap(), reserve);
        show.set_armed(true).unwrap();
        let play = || SystemEvent::DeckPlay(openkontrol_types::deck::DeckState::default());
        let pause = || SystemEvent::DeckPause(openkontrol_types::deck::DeckState::default());
        bus.publish(pause());
        bus.publish(play());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), reserve_events.recv())
                .await
                .is_err()
        );
        osc.set_studio_epoch(show.armed_epoch());
        bus.publish(pause());
        bus.publish(play());
        let message = tokio::time::timeout(Duration::from_secs(1), reserve_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(message.args, vec![OscType::Int(1)]);
        assert!(primary_events.try_recv().is_err());

        osc.suspend_studio_transport();
        let stopped = tokio::time::timeout(Duration::from_secs(1), reserve_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.args, vec![OscType::Int(0)]);
        bus.publish(pause());
        bus.publish(play());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), reserve_events.recv())
                .await
                .is_err()
        );
        show.set_armed(false).unwrap();
        {
            let _handover = show.begin_handover().unwrap();
            osc.install_studio_routes(Default::default(), Vec::new())
                .unwrap();
        }
        assert!(osc.transport_routes()[0].selected.is_none());
        assert!(osc.switch_to_reserve(primary).await.is_err());
        primary_worker.abort();
        reserve_worker.abort();
    }

    #[tokio::test]
    async fn cutover_requires_disarm_and_never_sends_play_to_both() {
        let (primary, mut primary_events, primary_worker) = cooperating_receiver(true).await;
        let (reserve, mut reserve_events, reserve_worker) = cooperating_receiver(true).await;
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0).with_show_gate(show.clone());
        osc.add_standby_route(
            ("127.0.0.1", primary.port()),
            ("127.0.0.1", reserve.port()),
            &RouteGraph::direct_osc(Some(1)),
        )
        .unwrap();
        osc.start().await.unwrap();
        show.set_armed(true).unwrap();
        assert!(osc.switch_to_reserve(primary).await.is_err());
        bus.publish(SystemEvent::DeckPlay(
            openkontrol_types::deck::DeckState::default(),
        ));
        let initial = tokio::time::timeout(Duration::from_secs(1), primary_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(initial.args, vec![OscType::Int(1)]);
        show.set_armed(false).unwrap();
        assert_eq!(osc.switch_to_reserve(primary).await.unwrap(), reserve);
        assert_eq!(osc.switch_to_reserve(primary).await.unwrap(), reserve);
        assert!(!show.status().armed);
        assert!(reserve_events.try_recv().is_err());

        show.set_armed(true).unwrap();
        bus.publish(SystemEvent::DeckPlay(
            openkontrol_types::deck::DeckState::default(),
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), reserve_events.recv())
                .await
                .is_err()
        );
        bus.publish(SystemEvent::DeckPause(
            openkontrol_types::deck::DeckState::default(),
        ));
        for _ in 0..2 {
            bus.publish(SystemEvent::DeckPlay(
                openkontrol_types::deck::DeckState::default(),
            ));
        }
        let message = tokio::time::timeout(Duration::from_secs(1), reserve_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (message.addr.as_str(), message.args),
            ("/cdj/1/play", vec![OscType::Int(1)])
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), reserve_events.recv())
                .await
                .is_err()
        );
        while let Ok(message) = primary_events.try_recv() {
            assert_eq!(message.args, vec![OscType::Int(0)]);
        }
        primary_worker.abort();
        reserve_worker.abort();
    }

    #[tokio::test]
    async fn stop_ack_with_playing_state_does_not_cut_over() {
        let (primary, _, primary_worker) = cooperating_receiver(false).await;
        let (reserve, mut reserve_events, reserve_worker) = cooperating_receiver(true).await;
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let osc = OscApi::new(EventBus::default(), 0).with_show_gate(show.clone());
        osc.add_standby_route(
            ("127.0.0.1", primary.port()),
            ("127.0.0.1", reserve.port()),
            &RouteGraph::direct_osc(None),
        )
        .unwrap();
        osc.start().await.unwrap();
        let error = osc.switch_to_reserve(primary).await.unwrap_err();
        assert!(error.to_string().contains("stopped state is unverified"));
        assert!(osc.destinations.contains_key(&primary));
        assert!(!osc.destinations.contains_key(&reserve));
        assert!(reserve_events.try_recv().is_err());
        assert!(!show.allows_output());
        primary_worker.abort();
        reserve_worker.abort();
    }

    #[tokio::test]
    async fn verified_primary_keeps_the_reserve_idle() {
        let primary = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let reserve = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer = primary.clone();
        let acknowledge = tokio::spawn(async move {
            let mut buffer = [0; 1024];
            let (count, sender) = peer.recv_from(&mut buffer).await.unwrap();
            let OscPacket::Message(probe) = rosc::decoder::decode(&buffer[..count]).unwrap() else {
                panic!("missing probe")
            };
            let reply = encode(&OscPacket::Message(OscMessage {
                addr: "/openkontrol/ack".into(),
                args: probe.args,
            }))
            .unwrap();
            peer.send_to(&reply, sender).await.unwrap();
        });
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0);
        osc.add_standby_route(
            ("127.0.0.1", primary.local_addr().unwrap().port()),
            ("127.0.0.1", reserve.local_addr().unwrap().port()),
            &RouteGraph::direct_osc(Some(1)),
        )
        .unwrap();
        osc.start().await.unwrap();
        acknowledge.await.unwrap();
        bus.publish(SystemEvent::DeckPlay(
            openkontrol_types::deck::DeckState::default(),
        ));
        let mut buffer = [0; 1024];
        let count = tokio::time::timeout(Duration::from_secs(1), primary.recv(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            rosc::decoder::decode(&buffer[..count]).unwrap(),
            play_packet(1, true)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), reserve.recv(&mut buffer))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn unreachable_primary_keeps_even_an_acknowledging_reserve_closed() {
        let primary = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (reserve, mut reserve_events, reserve_worker) = cooperating_receiver(true).await;
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0);
        osc.add_standby_route(
            ("127.0.0.1", primary.local_addr().unwrap().port()),
            ("127.0.0.1", reserve.port()),
            &RouteGraph::direct_osc(None),
        )
        .unwrap();
        osc.start().await.unwrap();
        bus.publish(SystemEvent::DeckPlay(
            openkontrol_types::deck::DeckState::default(),
        ));
        let handle = osc.status_handle();
        {
            let status = handle.lock().unwrap();
            assert_eq!(status.destinations, 0);
            assert!(status.startup_failover[0].contains("stopped state unverified"));
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), reserve_events.recv())
                .await
                .is_err()
        );
        reserve_worker.abort();
    }

    #[tokio::test]
    async fn startup_selects_reserve_only_after_primary_reports_stopped() {
        let primary = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let primary_port = primary.local_addr().unwrap().port();
        let (reserve, mut reserve_events, reserve_worker) = cooperating_receiver(true).await;
        let (tx, mut primary_events) = tokio::sync::mpsc::unbounded_channel();
        let primary_worker = tokio::spawn(async move {
            let mut buffer = [0; 1024];
            while let Ok((count, sender)) = primary.recv_from(&mut buffer).await {
                let Ok(OscPacket::Message(message)) = rosc::decoder::decode(&buffer[..count])
                else {
                    continue;
                };
                if message.addr == "/openkontrol/status" {
                    let mut args = message.args;
                    args.push(OscType::String("stopped".into()));
                    let bytes = encode(&OscPacket::Message(OscMessage {
                        addr: "/openkontrol/state".into(),
                        args,
                    }))
                    .unwrap();
                    primary.send_to(&bytes, sender).await.unwrap();
                } else if message.addr != "/openkontrol/probe" {
                    let _ = tx.send(message);
                }
            }
        });
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0);
        let graph = RouteGraph::direct_osc(Some(1));
        osc.add_standby_route(
            ("127.0.0.1", primary_port),
            ("127.0.0.1", reserve.port()),
            &graph,
        )
        .unwrap();
        assert!(osc.add_destination("127.0.0.1", reserve.port()).is_err());
        osc.start().await.unwrap();
        assert_eq!(osc.status_handle().lock().unwrap().destinations, 1);
        bus.publish(SystemEvent::DeckPlay(
            openkontrol_types::deck::DeckState::default(),
        ));
        let message = tokio::time::timeout(Duration::from_secs(1), reserve_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (message.addr.as_str(), message.args),
            ("/cdj/1/play", vec![OscType::Int(1)])
        );
        assert!(primary_events.try_recv().is_err());
        primary_worker.abort();
        reserve_worker.abort();
    }

    #[tokio::test]
    async fn sender_recovers_bind_conflict_without_replacing_destination() {
        let blocker = UdpSocket::bind("0.0.0.0:0").await.unwrap();
        let source_port = blocker.local_addr().unwrap().port();
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), source_port - 1);
        osc.add_destination("127.0.0.1", receiver.local_addr().unwrap().port())
            .unwrap();

        assert!(osc.start().await.is_err());
        assert!(osc.status_handle().lock().unwrap().last_error.is_some());
        drop(blocker);
        osc.start().await.unwrap();
        assert!(osc.status_handle().lock().unwrap().last_error.is_none());
        bus.publish(SystemEvent::DeckPlay(
            openkontrol_types::deck::DeckState::default(),
        ));
        let mut bytes = [0; 256];
        let (_, sender) =
            tokio::time::timeout(Duration::from_secs(1), receiver.recv_from(&mut bytes))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(sender.port(), source_port);
    }

    #[tokio::test]
    async fn required_show_gate_blocks_osc_until_explicitly_armed() {
        use openkontrol_types::deck::DeckState;

        let target = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bus = EventBus::default();
        let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
        let osc = OscApi::new(bus.clone(), 0).with_show_gate(show.clone());
        osc.add_destination("127.0.0.1", target.local_addr().unwrap().port())
            .unwrap();
        osc.start().await.unwrap();
        let publish = || bus.publish(SystemEvent::DeckPlay(DeckState::default()));
        let mut bytes = [0; 256];

        publish();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), target.recv(&mut bytes))
                .await
                .is_err()
        );
        show.set_armed(true).unwrap();
        publish();
        tokio::time::timeout(Duration::from_secs(1), target.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        show.set_armed(false).unwrap();
        let len = tokio::time::timeout(Duration::from_secs(1), target.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            rosc::decoder::decode(&bytes[..len]).unwrap(),
            play_packet(1, false)
        );
        publish();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), target.recv(&mut bytes))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn receiver_verification_requires_matching_nonce_and_endpoint() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let std::net::SocketAddr::V4(target) = receiver.local_addr().unwrap() else {
            unreachable!()
        };
        let peer = tokio::spawn(async move {
            let mut buffer = [0; 1024];
            let (count, sender) = receiver.recv_from(&mut buffer).await.unwrap();
            let OscPacket::Message(probe) = rosc::decoder::decode(&buffer[..count]).unwrap() else {
                panic!("probe must be a message");
            };
            assert_eq!(probe.addr, "/openkontrol/probe");
            let ack = |args| {
                encode(&OscPacket::Message(OscMessage {
                    addr: "/openkontrol/ack".into(),
                    args,
                }))
                .unwrap()
            };
            receiver
                .send_to(&ack(vec![OscType::String("wrong".into())]), sender)
                .await
                .unwrap();
            let wrong_source = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let expected = ack(probe.args);
            wrong_source.send_to(&expected, sender).await.unwrap();
            tokio::time::sleep(Duration::from_millis(35)).await;
            receiver.send_to(&expected, sender).await.unwrap();
        });
        let result = verify_receiver(target).await.unwrap();
        assert_eq!(result.endpoint, target.to_string());
        assert!(result.round_trip_ms >= 30);
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn on_air_route_only_delivers_fresh_matching_source() {
        use openkontrol_types::{
            device::{DeviceInfo, DeviceModel},
            routing::{RouteEdge, RouteNode, RouteNodeKind},
            Timestamp,
        };

        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0);
        let mut graph = RouteGraph::direct_osc(Some(1));
        graph.nodes.push(RouteNode {
            id: 3,
            kind: RouteNodeKind::RequireOnAir,
        });
        graph.edges = vec![RouteEdge { from: 1, to: 3 }, RouteEdge { from: 3, to: 2 }];
        osc.add_graph("127.0.0.1", receiver.local_addr().unwrap().port(), &graph)
            .unwrap();
        osc.start().await.unwrap();

        let id = DeviceId::new();
        bus.publish(SystemEvent::DeviceConnected(DeviceInfo {
            id,
            ip: "192.0.2.2".parse().unwrap(),
            mac: [0; 6],
            model: DeviceModel::Cdj3000,
            player_number: Some(1),
            connected: true,
            device_name: "Test deck".into(),
            firmware_version: String::new(),
            last_seen: Timestamp::now(),
            first_seen: Timestamp::now(),
        }));
        let publish = |source: &str, on_air| {
            let source = source.parse().unwrap();
            bus.publish(SystemEvent::DeckOnAirObserved {
                player: 1,
                on_air,
                source,
            });
            bus.publish(SystemEvent::DeckPlay(DeckState {
                on_air,
                status_source: Some(source),
                ..DeckState::default()
            }));
        };
        publish("192.0.2.3", true);
        publish("192.0.2.2", false);
        publish("192.0.2.2", true);
        publish("192.0.2.2", true);
        bus.publish(SystemEvent::DeviceDisconnected(id));
        publish("192.0.2.2", true);

        let mut bytes = [0; 256];
        for playing in [true, false] {
            let len = tokio::time::timeout(Duration::from_secs(2), receiver.recv(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                rosc::decoder::decode(&bytes[..len]).unwrap(),
                play_packet(1, playing)
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), receiver.recv(&mut bytes))
                .await
                .is_err()
        );
        assert_eq!(osc.status_handle().lock().unwrap().datagrams_sent, 2);
    }

    #[tokio::test]
    async fn explicit_source_filters_other_decks_on_udp() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0);
        let port = receiver.local_addr().unwrap().port();
        assert!(osc.add_route("127.0.0.1", port, Some(0)).is_err());
        osc.add_route("127.0.0.1", port, Some(2)).unwrap();
        osc.start().await.unwrap();

        bus.publish(SystemEvent::DeckPlay(DeckState::default()));
        bus.publish(SystemEvent::DeckPlay(DeckState {
            player: openkontrol_types::PlayerId(2),
            ..DeckState::default()
        }));
        let mut bytes = [0; 256];
        let len =
            tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv(&mut bytes))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            rosc::decoder::decode(&bytes[..len]).unwrap(),
            OscPacket::Message(OscMessage {
                addr: "/cdj/2/play".into(),
                args: vec![OscType::Int(1)],
            })
        );
    }

    #[tokio::test]
    async fn configured_receiver_gets_encoded_play_message() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bus = EventBus::default();
        let osc = OscApi::new(bus.clone(), 0);
        assert!(osc.add_destination("127.0.0.1", 0).is_err());
        osc.add_destination("127.0.0.1", receiver.local_addr().unwrap().port())
            .unwrap();
        osc.start().await.unwrap();
        bus.publish(SystemEvent::DeckPlay(DeckState::default()));
        let mut bytes = [0; 256];
        let len =
            tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv(&mut bytes))
                .await
                .unwrap()
                .unwrap();
        let packet = rosc::decoder::decode(&bytes[..len]).unwrap();
        let status = osc.status_handle();
        assert!(status.lock().unwrap().bound);
        assert_eq!(status.lock().unwrap().destinations, 1);
        assert_eq!(
            packet,
            OscPacket::Message(OscMessage {
                addr: "/cdj/1/play".into(),
                args: vec![OscType::Int(1)],
            })
        );
    }
}

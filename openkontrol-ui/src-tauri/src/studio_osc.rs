use std::{
    collections::{BTreeMap, HashSet},
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};

use openkontrol_osc_api::studio::{self, GraphDatagram};
use openkontrol_types::{
    graph::{
        osc_binding, GraphDocument, InputUpdate, OscBinding, RuntimeFrame, Signal, SignalType,
    },
    show::ShowGate,
};

const MAX_PORTS: usize = 16;
const MAX_SINKS: usize = 32;
const MIN_SEND_INTERVAL: Duration = Duration::from_millis(12);

struct Source {
    node: String,
    kind: SignalType,
    allowed_sender: Option<Ipv4Addr>,
}

struct Listener {
    socket: UdpSocket,
    paths: BTreeMap<String, Vec<Source>>,
}

struct Sink {
    address: SocketAddrV4,
    path: String,
    kind: SignalType,
    integer: bool,
    last_sent: Option<Instant>,
}

pub(crate) struct StudioOsc {
    listeners: BTreeMap<SocketAddrV4, Listener>,
    sinks: BTreeMap<String, Sink>,
    socket: Option<UdpSocket>,
    fault: bool,
}

impl StudioOsc {
    pub(crate) fn prepare(
        document: &GraphDocument,
        previous: Option<&Self>,
        allowed: bool,
    ) -> Result<Self, String> {
        let mut listeners = BTreeMap::<SocketAddrV4, Listener>::new();
        let mut sinks = BTreeMap::new();
        for node in &document.nodes {
            if let Some(OscBinding::Input {
                port,
                listen_host,
                sender_host,
                path,
                signal_type: kind,
            }) = osc_binding(node)
            {
                if !allowed {
                    return Err("OSC is disabled in bridge settings".into());
                }
                let address = SocketAddrV4::new(listen_host, port);
                if !listeners.contains_key(&address) {
                    if listeners.len() >= MAX_PORTS {
                        return Err("Too many OSC input ports".into());
                    }
                    let socket = if let Some(listener) =
                        previous.and_then(|plan| plan.listeners.get(&address))
                    {
                        listener.socket.try_clone()
                    } else {
                        studio::bind_input(address)
                    }
                    .map_err(|error| format!("Cannot open OSC input {address}: {error}"))?;
                    listeners.insert(
                        address,
                        Listener {
                            socket,
                            paths: BTreeMap::new(),
                        },
                    );
                }
                listeners
                    .get_mut(&address)
                    .unwrap()
                    .paths
                    .entry(path.into())
                    .or_default()
                    .push(Source {
                        node: node.id.clone(),
                        kind,
                        allowed_sender: sender_host,
                    });
            }
            if let Some(OscBinding::Output {
                host,
                port,
                path,
                signal_type: kind,
            }) = osc_binding(node)
            {
                if !allowed {
                    return Err("OSC is disabled in bridge settings".into());
                }
                if sinks.len() >= MAX_SINKS {
                    return Err("Too many OSC output nodes".into());
                }
                let address = SocketAddrV4::new(host, port);
                sinks.insert(
                    node.id.clone(),
                    Sink {
                        address,
                        path: path.into(),
                        kind,
                        integer: node.kind == "osc_out_int",
                        last_sent: None,
                    },
                );
            }
        }
        if sinks.values().any(|sink| {
            listeners.keys().any(|input| {
                input.port() == sink.address.port()
                    && (input.ip() == sink.address.ip()
                        || (input.ip().is_loopback() && sink.address.ip().is_loopback()))
            })
        }) {
            return Err("An OSC output cannot target any input port in this graph".into());
        }
        let socket = if sinks.is_empty() {
            None
        } else {
            Some(
                studio::bind_output()
                    .map_err(|error| format!("Cannot open OSC output: {error}"))?,
            )
        };
        Ok(Self {
            listeners,
            sinks,
            socket,
            fault: false,
        })
    }

    pub(crate) fn addresses(&self) -> HashSet<SocketAddrV4> {
        self.sinks.values().map(|sink| sink.address).collect()
    }

    pub(crate) fn disable_output(&mut self) {
        self.fault = true;
    }

    pub(crate) fn polls_inputs(&self) -> bool {
        !self.listeners.is_empty()
    }

    pub(crate) fn has_outputs(&self) -> bool {
        !self.sinks.is_empty()
    }

    pub(crate) fn clear_inputs(&mut self) -> Result<(), String> {
        for listener in self.listeners.values() {
            for index in 0..1024 {
                match studio::receive(&listener.socket) {
                    Ok(GraphDatagram::Empty) => break,
                    Ok(_) if index < 1023 => {}
                    Ok(_) => {
                        self.fault = true;
                        return Err("OSC input queue could not be cleared at arming. Output disabled until reinstall.".into());
                    }
                    Err(error) => {
                        self.fault = true;
                        return Err(format!("Could not clear OSC input at arming: {error}"));
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn read(&self) -> Result<Vec<Vec<InputUpdate>>, String> {
        let mut messages = Vec::new();
        for listener in self.listeners.values() {
            for _ in 0..16 {
                match studio::receive(&listener.socket).map_err(|error| error.to_string())? {
                    GraphDatagram::Empty => break,
                    GraphDatagram::Ignored => {}
                    GraphDatagram::Message {
                        source: sender,
                        path,
                        signal,
                    } => {
                        if let Some(sources) = listener.paths.get(&path) {
                            let batch: Vec<_> = sources
                                .iter()
                                .filter(|source| {
                                    source.kind == signal.signal_type()
                                        && source.allowed_sender.map_or_else(
                                            || sender.is_loopback(),
                                            |allowed| allowed == sender,
                                        )
                                })
                                .map(|source| InputUpdate {
                                    node: source.node.clone(),
                                    signal: Some(signal.clone()),
                                })
                                .collect();
                            if !batch.is_empty() {
                                messages.push(batch);
                            }
                        }
                    }
                }
            }
        }
        Ok(messages)
    }

    pub(crate) fn send(
        &mut self,
        frame: &RuntimeFrame,
        show: &ShowGate,
        epoch: Option<u64>,
        now: Instant,
    ) -> Result<(), String> {
        let (Some(epoch), Some(socket)) = (epoch, &self.socket) else {
            return Ok(());
        };
        if self.fault {
            return Ok(());
        }
        for (id, outputs) in &frame.pulsed {
            let Some(sink) = self.sinks.get_mut(id) else {
                continue;
            };
            if sink.kind != SignalType::Trigger && outputs.get("send") != Some(&Signal::Trigger) {
                continue;
            }
            let Some(signal) = outputs.get("out") else {
                continue;
            };
            if sink
                .last_sent
                .is_some_and(|last| now.saturating_duration_since(last) < MIN_SEND_INTERVAL)
            {
                self.fault = true;
                return Err(format!(
                    "OSC rate limit exceeded at {id}. Output disabled until reinstall."
                ));
            }
            let sent = show.with_armed_epoch(epoch, || {
                if sink.integer {
                    studio::transmit_integer(socket, sink.address, &sink.path, signal)
                } else {
                    studio::transmit(socket, sink.address, &sink.path, signal)
                }
            });
            match sent {
                Some(Ok(())) => sink.last_sent = Some(now),
                Some(Err(error)) => {
                    self.fault = true;
                    return Err(format!(
                        "OSC send to {} failed. Output disabled until reinstall. {error}",
                        sink.address
                    ));
                }
                None => break,
            }
        }
        Ok(())
    }
}

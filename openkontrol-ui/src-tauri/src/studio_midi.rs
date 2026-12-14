#[cfg(windows)]
mod windows {
    use std::{
        collections::BTreeMap,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc::{sync_channel, Receiver, TryRecvError},
            Arc, Mutex,
        },
        time::{Duration, Instant},
    };

    use openkontrol_midi_api::studio::{MidiMessage, StudioMidiInput, StudioMidiOutput};
    use openkontrol_types::{
        graph::{
            midi_binding, midi_cc_value, GraphDocument, InputUpdate, MidiBinding, MidiBindingKind,
            RuntimeFrame, Signal,
        },
        show::ShowGate,
    };

    const VERIFY_INTERVAL: Duration = Duration::from_secs(1);
    const MIN_SEND_INTERVAL: Duration = Duration::from_millis(12);
    const MAX_PORTS: usize = 16;

    struct InputPort {
        connection: StudioMidiInput,
        rx: Receiver<MidiMessage>,
        overflow: Arc<AtomicBool>,
    }

    struct InputNode {
        node: String,
        channel: u8,
        kind: MidiBindingKind,
    }

    struct Sink {
        port: String,
        channel: u8,
        kind: MidiBindingKind,
        last_sent: Option<Instant>,
    }

    pub(crate) struct StudioMidi {
        inputs: BTreeMap<String, Arc<Mutex<InputPort>>>,
        outputs: BTreeMap<String, Arc<Mutex<StudioMidiOutput>>>,
        sources: BTreeMap<String, Vec<InputNode>>,
        sinks: BTreeMap<String, Sink>,
        next_verify: Instant,
        fault: bool,
    }

    fn open_input(name: &str) -> anyhow::Result<InputPort> {
        let (tx, rx) = sync_channel(128);
        let overflow = Arc::new(AtomicBool::new(false));
        let driver_overflow = overflow.clone();
        let connection = StudioMidiInput::connect(name, move |message| {
            if tx.try_send(message).is_err() {
                driver_overflow.store(true, Ordering::Release);
            }
        })?;
        Ok(InputPort {
            connection,
            rx,
            overflow,
        })
    }

    fn signal(source: &InputNode, message: MidiMessage) -> Option<Signal> {
        match (source.kind, message) {
            (
                MidiBindingKind::InNoteOn { note },
                MidiMessage::NoteOn {
                    channel,
                    note: seen,
                    ..
                },
            )
            | (
                MidiBindingKind::InNoteOff { note },
                MidiMessage::NoteOff {
                    channel,
                    note: seen,
                    ..
                },
            ) if source.channel == channel && note == seen => Some(Signal::Trigger),
            (
                MidiBindingKind::InCc { controller },
                MidiMessage::ControlChange {
                    channel,
                    controller: seen,
                    value,
                },
            ) if source.channel == channel && controller == seen => {
                Some(Signal::Number(f64::from(value)))
            }
            (
                MidiBindingKind::InCcTrigger { controller },
                MidiMessage::ControlChange {
                    channel,
                    controller: seen,
                    ..
                },
            ) if source.channel == channel && controller == seen => Some(Signal::Trigger),
            _ => None,
        }
    }

    impl StudioMidi {
        pub(crate) fn prepare(
            document: &GraphDocument,
            previous: Option<&Self>,
            enabled: bool,
            reserved_ports: &[&str],
        ) -> Result<Self, String> {
            let mut plan = Self {
                inputs: BTreeMap::new(),
                outputs: BTreeMap::new(),
                sources: BTreeMap::new(),
                sinks: BTreeMap::new(),
                next_verify: Instant::now(),
                fault: false,
            };
            for node in &document.nodes {
                let Some(MidiBinding {
                    port,
                    channel,
                    kind,
                }) = midi_binding(node)
                else {
                    continue;
                };
                if !enabled {
                    return Err("MIDI is disabled in bridge settings".into());
                }
                match kind {
                    MidiBindingKind::OutNote { .. }
                    | MidiBindingKind::OutCc { .. }
                    | MidiBindingKind::OutClock => {
                        if reserved_ports.contains(&port) {
                            return Err(format!(
                                "MIDI port {port} is reserved by the deck beat-note transport"
                            ));
                        }
                        if !plan.outputs.contains_key(port) {
                            if plan.outputs.len() >= MAX_PORTS {
                                return Err("Too many MIDI output ports".into());
                            }
                            let connection = if let Some(connection) =
                                previous.and_then(|plan| plan.outputs.get(port))
                            {
                                connection
                                    .lock()
                                    .unwrap()
                                    .verify()
                                    .map_err(|error| error.to_string())?;
                                connection.clone()
                            } else {
                                Arc::new(Mutex::new(
                                    StudioMidiOutput::connect(port)
                                        .map_err(|error| error.to_string())?,
                                ))
                            };
                            plan.outputs.insert(port.to_owned(), connection);
                        }
                        plan.sinks.insert(
                            node.id.clone(),
                            Sink {
                                port: port.into(),
                                channel,
                                kind,
                                last_sent: None,
                            },
                        );
                    }
                    _ => {
                        if !plan.inputs.contains_key(port) {
                            if plan.inputs.len() >= MAX_PORTS {
                                return Err("Too many MIDI input ports".into());
                            }
                            let connection = if let Some(connection) =
                                previous.and_then(|plan| plan.inputs.get(port))
                            {
                                connection
                                    .lock()
                                    .unwrap()
                                    .connection
                                    .verify()
                                    .map_err(|error| error.to_string())?;
                                connection.clone()
                            } else {
                                Arc::new(Mutex::new(
                                    open_input(port).map_err(|error| error.to_string())?,
                                ))
                            };
                            plan.inputs.insert(port.into(), connection);
                        }
                        plan.sources
                            .entry(port.into())
                            .or_default()
                            .push(InputNode {
                                node: node.id.clone(),
                                channel,
                                kind,
                            });
                    }
                }
            }
            Ok(plan)
        }

        pub(crate) fn has_outputs(&self) -> bool {
            !self.outputs.is_empty()
        }
        pub(crate) fn polls_inputs(&self) -> bool {
            !self.inputs.is_empty()
        }
        pub(crate) fn disable_output(&mut self) {
            self.fault = true;
        }

        pub(crate) fn clear_inputs(&mut self) -> Result<(), String> {
            for connection in self.inputs.values() {
                let input = connection.lock().unwrap();
                for index in 0..256 {
                    match input.rx.try_recv() {
                        Ok(_) if index < 255 => {}
                        Err(TryRecvError::Empty) => break,
                        _ => {
                            return Err(
                                "MIDI input queue could not be cleared during arming".into()
                            );
                        }
                    }
                }
                input.overflow.store(false, Ordering::Release);
            }
            Ok(())
        }

        pub(crate) fn read(&mut self, now: Instant) -> Result<Vec<Vec<InputUpdate>>, String> {
            if now >= self.next_verify && (!self.inputs.is_empty() || !self.outputs.is_empty()) {
                self.next_verify = now + VERIFY_INTERVAL;
                for input in self.inputs.values() {
                    input
                        .lock()
                        .unwrap()
                        .connection
                        .verify()
                        .map_err(|error| error.to_string())?;
                }
                for output in self.outputs.values() {
                    output
                        .lock()
                        .unwrap()
                        .verify()
                        .map_err(|error| error.to_string())?;
                }
            }
            let mut batches = Vec::new();
            for (name, port) in &self.inputs {
                let input = port.lock().unwrap();
                if input.overflow.swap(false, Ordering::AcqRel) {
                    return Err(format!("MIDI input queue overflow: {name}"));
                }
                for _ in 0..16 {
                    let message = match input.rx.try_recv() {
                        Ok(message) => message,
                        Err(TryRecvError::Empty) => break,
                        Err(_) => return Err(format!("MIDI input disconnected: {name}")),
                    };
                    let batch: Vec<_> = self.sources[name]
                        .iter()
                        .filter_map(|source| {
                            signal(source, message).map(|signal| InputUpdate {
                                node: source.node.clone(),
                                signal: Some(signal),
                            })
                        })
                        .collect();
                    if !batch.is_empty() {
                        batches.push(batch);
                    }
                }
            }
            Ok(batches)
        }

        pub(crate) fn send(
            &mut self,
            frame: &RuntimeFrame,
            show: &ShowGate,
            epoch: Option<u64>,
            now: Instant,
        ) -> Result<(), String> {
            let Some(epoch) = epoch.filter(|_| !self.fault) else {
                return Ok(());
            };
            for (id, values) in &frame.pulsed {
                let Some(sink) = self.sinks.get_mut(id) else {
                    continue;
                };
                let minimum = if sink.kind == MidiBindingKind::OutClock {
                    Duration::from_millis(4)
                } else {
                    MIN_SEND_INTERVAL
                };
                if sink
                    .last_sent
                    .is_some_and(|last| now.saturating_duration_since(last) < minimum)
                {
                    return Err(format!(
                        "MIDI output rate exceeded at {id}; reinstall while disarmed"
                    ));
                }
                let mut port = self.outputs[&sink.port].lock().unwrap();
                let result = show.with_armed_epoch(epoch, || match sink.kind {
                    MidiBindingKind::OutNote { note, velocity } => {
                        port.note_pulse(sink.channel, note, velocity)
                    }
                    MidiBindingKind::OutClock => port.timing_clock(),
                    MidiBindingKind::OutCc { controller } => {
                        let value = values
                            .get("out")
                            .and_then(midi_cc_value)
                            .ok_or_else(|| anyhow::anyhow!("Missing MIDI CC value"))?;
                        port.send(MidiMessage::ControlChange {
                            channel: sink.channel,
                            controller,
                            value,
                        })
                    }
                    _ => unreachable!("not an output node"),
                });
                match result {
                    Some(Ok(())) => sink.last_sent = Some(now),
                    Some(Err(error)) => {
                        return Err(format!("MIDI send to {} failed: {error}", sink.port));
                    }
                    None => break,
                }
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
pub(crate) use windows::StudioMidi;

#[cfg(not(windows))]
mod unavailable {
    use openkontrol_types::{
        graph::{midi_binding, GraphDocument, InputUpdate, RuntimeFrame},
        show::ShowGate,
    };
    use std::time::Instant;

    pub(crate) struct StudioMidi;
    impl StudioMidi {
        pub(crate) fn prepare(
            document: &GraphDocument,
            _: Option<&Self>,
            _: bool,
            _: &[&str],
        ) -> Result<Self, String> {
            if document
                .nodes
                .iter()
                .any(|node| midi_binding(node).is_some())
            {
                return Err("Graph MIDI requires Windows".into());
            }
            Ok(Self)
        }
        pub(crate) fn has_outputs(&self) -> bool {
            false
        }
        pub(crate) fn polls_inputs(&self) -> bool {
            false
        }
        pub(crate) fn disable_output(&mut self) {}
        pub(crate) fn clear_inputs(&mut self) -> Result<(), String> {
            Ok(())
        }
        pub(crate) fn read(&mut self, _: Instant) -> Result<Vec<Vec<InputUpdate>>, String> {
            Ok(Vec::new())
        }
        pub(crate) fn send(
            &mut self,
            _: &RuntimeFrame,
            _: &ShowGate,
            _: Option<u64>,
            _: Instant,
        ) -> Result<(), String> {
            Ok(())
        }
    }
}
#[cfg(not(windows))]
pub(crate) use unavailable::StudioMidi;

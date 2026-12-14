use std::{collections::BTreeMap, sync::Mutex, time::Duration};

use super::MidiRouting;

use midir::{MidiOutput, MidiOutputPort};
use openkontrol_event_bus::EventBus;
use openkontrol_types::{beat::BeatEvent, events::SystemEvent, outputs::MidiRuntime};
use tokio::sync::broadcast::error::RecvError;

fn named_ports(output: &MidiOutput) -> Vec<(MidiOutputPort, String)> {
    output
        .ports()
        .into_iter()
        .filter_map(|port| output.port_name(&port).ok().map(|name| (port, name)))
        .collect()
}

pub(crate) fn list_output_ports() -> anyhow::Result<Vec<String>> {
    let output = MidiOutput::new("OpenKontrol")?;
    Ok(named_ports(&output)
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

fn resolve_port(
    name: &str,
    status: &Mutex<MidiRuntime>,
) -> anyhow::Result<(MidiOutput, MidiOutputPort)> {
    let output = MidiOutput::new("OpenKontrol")?;
    let named = named_ports(&output);
    status.lock().unwrap().ports = named.iter().map(|(_, name)| name.clone()).collect();
    let mut matches = named.into_iter().filter(|(_, candidate)| candidate == name);
    let (port, _) = matches
        .next()
        .ok_or_else(|| anyhow::anyhow!("MIDI port not found: {name}"))?;
    anyhow::ensure!(matches.next().is_none(), "Multiple MIDI ports named {name}");
    Ok((output, port))
}

fn check_port_identity(expected: Option<&str>, current: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        expected.is_none_or(|identity| identity == current),
        "MIDI port identity changed. Confirm the intended port and restart the bridge before sending."
    );
    Ok(())
}

fn beat_note(event: SystemEvent, deck: u8) -> Option<u8> {
    match event {
        SystemEvent::BeatEvent(BeatEvent::Tick { player, beat, .. }) if player == deck => {
            match beat {
                1 => Some(48),
                2 => Some(50),
                3 => Some(52),
                4 => Some(53),
                _ => None,
            }
        }
        _ => None,
    }
}

pub async fn run(
    bus: &EventBus,
    routing: &MidiRouting,
    status: &Mutex<MidiRuntime>,
    show: &openkontrol_types::show::ShowGate,
) -> anyhow::Result<()> {
    let mut identities = BTreeMap::<String, String>::new();
    let mut requests = routing.wanted.subscribe();
    let arming_required = show.status().required;
    'route: loop {
        let wanted = requests.borrow_and_update().clone();
        let Some(route) = wanted else {
            if requests.changed().await.is_err() {
                return Ok(());
            }
            continue;
        };
        let port = &route.port;
        let connect = resolve_port(port, status).and_then(|(output, selected)| {
            let current = selected.id();
            check_port_identity(identities.get(port).map(String::as_str), &current)?;
            let connection = output
                .connect(&selected, "OpenKontrol")
                .map_err(|error| anyhow::anyhow!("{error}"))?;
            identities.insert(port.clone(), current);
            Ok(connection)
        });
        match connect {
            Ok(mut connection) => {
                let mut rx = bus.subscribe("beat.tick");
                {
                    let mut state = status.lock().unwrap();
                    state.connected = true;
                    state.endpoint = Some(port.clone());
                    state.last_sent = None;
                    state.last_error = None;
                }
                let mut epoch_seen = show.armed_epoch();
                let mut hotplug = tokio::time::interval(Duration::from_secs(1));
                hotplug.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    let received = tokio::select! {
                        biased;
                        _ = requests.changed() => {
                            status.lock().unwrap().connected = false;
                            continue 'route;
                        }
                        _ = hotplug.tick() => {
                            let available = resolve_port(port, status).and_then(|(_, selected)| {
                                check_port_identity(identities.get(port).map(String::as_str), &selected.id())
                            });
                            if let Err(error) = available {
                                let mut state = status.lock().unwrap();
                                state.connected = false;
                                state.last_error = Some(error.to_string());
                                break;
                            }
                            continue;
                        }
                        event = rx.recv() => event,
                    };
                    match received {
                        Ok(event) => {
                            let epoch = show.armed_epoch();
                            if epoch != epoch_seen {
                                epoch_seen = epoch;
                                if routing.graph_managed() {
                                    rx.discard_pending();
                                    continue;
                                }
                            }
                            if !routing.allows(&route, epoch) {
                                continue;
                            }
                            let Some(note) = beat_note(event, route.deck) else {
                                continue;
                            };
                            let mut send = || {
                                if !routing.allows(&route, epoch) {
                                    return Ok(());
                                }
                                let start = connection.send(&[0x90, note, 100]);
                                let release = connection.send(&[0x80, note, 0]);
                                let mut state = status.lock().unwrap();
                                for result in [&start, &release] {
                                    if result.is_ok() {
                                        state.messages_sent += 1;
                                        state.last_sent = Some(std::time::Instant::now());
                                    }
                                }
                                start.and(release)
                            };
                            let output = if arming_required {
                                epoch.and_then(|epoch| show.with_armed_epoch(epoch, &mut send))
                            } else {
                                Some(send())
                            };
                            if let Some(Err(error)) = output {
                                let mut state = status.lock().unwrap();
                                state.connected = false;
                                state.last_error = Some(error.to_string());
                                break;
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            rx.discard_pending();
                        }
                        Err(RecvError::Closed) => {
                            status.lock().unwrap().connected = false;
                            return Ok(());
                        }
                    }
                }
            }
            Err(error) => status.lock().unwrap().last_error = Some(error.to_string()),
        }
        tokio::select! {
            _ = requests.changed() => {},
            _ = tokio::time::sleep(Duration::from_secs(2)) => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_rejects_a_replacement_identity() {
        assert!(check_port_identity(None, "initial-port").is_ok());
        assert!(check_port_identity(Some("original"), "original").is_ok());
        assert!(check_port_identity(Some("original"), "replacement").is_err());
    }

    #[test]
    fn routes_only_valid_ticks_from_the_explicit_deck() {
        let tick = |player, beat| {
            SystemEvent::BeatEvent(BeatEvent::Tick {
                player,
                beat,
                bar: 1,
            })
        };
        assert_eq!(beat_note(tick(2, 4), 2), Some(53));
        assert_eq!(beat_note(tick(1, 1), 2), None);
        assert_eq!(beat_note(tick(2, 0), 2), None);
    }
}

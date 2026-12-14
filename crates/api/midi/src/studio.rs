pub const TIMING_CLOCK: [u8; 1] = [0xf8];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiMessage {
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
}

impl MidiMessage {
    /// Decode complete MIDI 1.0 channel messages received from the driver.
    /// Note-on with zero velocity is a note-off. Other message families are ignored.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let &[status, first, second] = bytes else {
            return None;
        };
        if first > 127 || second > 127 {
            return None;
        }
        let channel = (status & 0x0f) + 1;
        match (status & 0xf0, second) {
            (0x80, _) | (0x90, 0) => Some(Self::NoteOff {
                channel,
                note: first,
                velocity: second,
            }),
            (0x90, _) => Some(Self::NoteOn {
                channel,
                note: first,
                velocity: second,
            }),
            (0xb0, _) => Some(Self::ControlChange {
                channel,
                controller: first,
                value: second,
            }),
            _ => None,
        }
    }

    pub fn encode(self) -> anyhow::Result<[u8; 3]> {
        let (status, channel, first, second) = match self {
            Self::NoteOn {
                channel,
                note,
                velocity,
            } => {
                anyhow::ensure!(velocity > 0, "MIDI note-on requires nonzero velocity");
                (0x90, channel, note, velocity)
            }
            Self::NoteOff {
                channel,
                note,
                velocity,
            } => (0x80, channel, note, velocity),
            Self::ControlChange {
                channel,
                controller,
                value,
            } => (0xb0, channel, controller, value),
        };
        anyhow::ensure!(
            (1..=16).contains(&channel) && first <= 127 && second <= 127,
            "MIDI channel or data value out of range"
        );
        Ok([status | (channel - 1), first, second])
    }
}

#[cfg(windows)]
pub use windows::{StudioMidiInput, StudioMidiOutput};

#[cfg(windows)]
mod windows {
    use midir::{
        Ignore, MidiInput, MidiInputConnection, MidiInputPort, MidiOutput, MidiOutputConnection,
        MidiOutputPort,
    };

    use super::MidiMessage;

    const CLIENT: &str = "OpenKontrol Graph Studio";

    fn unique_port<T>(
        ports: impl IntoIterator<Item = T>,
        name: &str,
        name_of: impl Fn(&T) -> Option<String>,
    ) -> anyhow::Result<T> {
        let mut hits = ports
            .into_iter()
            .filter(|port| name_of(port).as_deref() == Some(name));
        let found = hits
            .next()
            .ok_or_else(|| anyhow::anyhow!("MIDI port not found: {name}"))?;
        anyhow::ensure!(hits.next().is_none(), "Multiple MIDI ports named {name}");
        Ok(found)
    }

    fn verify_identity(name: &str, selected: &str, expected: Option<&str>) -> anyhow::Result<()> {
        anyhow::ensure!(
            !selected.is_empty(),
            "MIDI port does not expose an identifier: {name}"
        );
        anyhow::ensure!(
            expected.is_none_or(|id| id == selected),
            "MIDI port identity changed: {name}. Confirm and install the intended port again."
        );
        Ok(())
    }

    fn select_input(name: &str) -> anyhow::Result<(MidiInput, MidiInputPort)> {
        let input = MidiInput::new(CLIENT)?;
        let selected = unique_port(input.ports(), name, |port| input.port_name(port).ok())?;
        Ok((input, selected))
    }

    fn select_output(name: &str) -> anyhow::Result<(MidiOutput, MidiOutputPort)> {
        let output = MidiOutput::new(CLIENT)?;
        let selected = unique_port(output.ports(), name, |port| output.port_name(port).ok())?;
        Ok((output, selected))
    }

    /// Keeps the exact WinMM device connection open. The receiver runs on a driver
    /// thread and must not block; hand messages to a bounded host queue.
    pub struct StudioMidiInput {
        name: String,
        id: String,
        _connection: MidiInputConnection<()>,
    }

    impl StudioMidiInput {
        pub fn list_ports() -> anyhow::Result<Vec<String>> {
            let input = MidiInput::new(CLIENT)?;
            Ok(input
                .ports()
                .iter()
                .filter_map(|port| input.port_name(port).ok())
                .collect())
        }

        pub fn connect(
            name: &str,
            receive: impl FnMut(MidiMessage) + Send + 'static,
        ) -> anyhow::Result<Self> {
            Self::connect_matching(name, None, receive)
        }

        pub fn connect_matching(
            name: &str,
            expected_id: Option<&str>,
            mut receive: impl FnMut(MidiMessage) + Send + 'static,
        ) -> anyhow::Result<Self> {
            let (mut input, port) = select_input(name)?;
            let id = port.id();
            verify_identity(name, &id, expected_id)?;
            input.ignore(Ignore::All);
            let connection = input
                .connect(
                    &port,
                    CLIENT,
                    move |_, bytes, _| {
                        if let Some(message) = MidiMessage::decode(bytes) {
                            receive(message);
                        }
                    },
                    (),
                )
                .map_err(|error| anyhow::anyhow!("Cannot open MIDI input {name}: {error}"))?;
            let device = Self {
                name: name.into(),
                id,
                _connection: connection,
            };
            device.verify()?;
            Ok(device)
        }

        pub fn id(&self) -> &str {
            &self.id
        }

        pub fn verify(&self) -> anyhow::Result<()> {
            let (_, port) = select_input(&self.name)?;
            verify_identity(&self.name, &port.id(), Some(&self.id))
        }
    }

    pub struct StudioMidiOutput {
        name: String,
        id: String,
        connection: MidiOutputConnection,
    }

    impl StudioMidiOutput {
        pub fn list_ports() -> anyhow::Result<Vec<String>> {
            let output = MidiOutput::new(CLIENT)?;
            Ok(output
                .ports()
                .iter()
                .filter_map(|port| output.port_name(port).ok())
                .collect())
        }

        pub fn connect(name: &str) -> anyhow::Result<Self> {
            Self::connect_matching(name, None)
        }

        pub fn connect_matching(name: &str, expected_id: Option<&str>) -> anyhow::Result<Self> {
            let (output, port) = select_output(name)?;
            let id = port.id();
            verify_identity(name, &id, expected_id)?;
            let connection = output
                .connect(&port, CLIENT)
                .map_err(|error| anyhow::anyhow!("Cannot open MIDI output {name}: {error}"))?;
            let device = Self {
                name: name.into(),
                id,
                connection,
            };
            device.verify()?;
            Ok(device)
        }

        pub fn id(&self) -> &str {
            &self.id
        }

        pub fn verify(&self) -> anyhow::Result<()> {
            let (_, port) = select_output(&self.name)?;
            verify_identity(&self.name, &port.id(), Some(&self.id))
        }

        pub fn send(&mut self, message: MidiMessage) -> anyhow::Result<()> {
            self.send_bytes(&message.encode()?)
        }

        /// Output a transport-independent note pulse. Always attempt the release
        /// even when note-on returns an error, because delivery may be uncertain.
        pub fn note_pulse(&mut self, channel: u8, note: u8, velocity: u8) -> anyhow::Result<()> {
            let on = MidiMessage::NoteOn {
                channel,
                note,
                velocity,
            }
            .encode()?;
            let off = MidiMessage::NoteOff {
                channel,
                note,
                velocity: 0,
            }
            .encode()?;
            let started = self.send_bytes(&on);
            let released = self.send_bytes(&off);
            started.and(released)
        }

        pub fn timing_clock(&mut self) -> anyhow::Result<()> {
            self.send_bytes(&super::TIMING_CLOCK)
        }

        fn send_bytes(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
            self.connection
                .send(bytes)
                .map_err(|error| anyhow::anyhow!("MIDI send to {} failed: {error}", self.name))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn exact_selection_and_identity_checks_fail_closed() {
            let names = ["Deck", "Deck MIDI", "Deck"];
            let select = |name| unique_port(names, name, |port| Some((*port).into()));
            assert!(select("Deck").is_err());
            assert!(select("DECK").is_err());
            assert_eq!(select("Deck MIDI").unwrap(), "Deck MIDI");
            assert!(verify_identity("Deck", "interface-2", Some("interface-1")).is_err());
            assert!(verify_identity("Deck", "", None).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_codec_checks_channels_lengths_and_release_semantics() {
        use MidiMessage::*;
        for message in [
            NoteOn {
                channel: 16,
                note: 127,
                velocity: 1,
            },
            NoteOff {
                channel: 1,
                note: 0,
                velocity: 0,
            },
            ControlChange {
                channel: 7,
                controller: 127,
                value: 126,
            },
        ] {
            assert_eq!(
                MidiMessage::decode(&message.encode().unwrap()),
                Some(message)
            );
        }
        assert_eq!(
            MidiMessage::decode(&[0x9f, 42, 0]),
            Some(NoteOff {
                channel: 16,
                note: 42,
                velocity: 0
            })
        );
        assert_eq!(MidiMessage::decode(&[0x90, 42]), None);
        assert_eq!(MidiMessage::decode(&[0x90, 42, 0, 0]), None);
        assert_eq!(MidiMessage::decode(&[0x90, 128, 40]), None);
        assert_eq!(MidiMessage::decode(&[0xf2, 0, 0]), None);
        assert!(NoteOn {
            channel: 1,
            note: 42,
            velocity: 0
        }
        .encode()
        .is_err());
        assert!(ControlChange {
            channel: 0,
            controller: 42,
            value: 40
        }
        .encode()
        .is_err());
        assert!(ControlChange {
            channel: 2,
            controller: 128,
            value: 40
        }
        .encode()
        .is_err());
    }
}

//! Live MIDI input from every connected keyboard and controller (ALSA sequencer).
//!
//! Justice opens one sequencer input port, "Justice: MIDI In", and connects every MIDI
//! source to it: those present at start and any plugged in later (the sequencer announces
//! new ports). USB keyboards appear there through the kernel, and under PipeWire too. A
//! thread blocks on the port and forwards messages over a channel; the UI awaits it, so a
//! note reaches the engine as soon as it arrives, not on the next frame.

use crate::{MidiDeviceInfo, MidiEventKind, MidiInputError};
use async_channel::{Receiver, Sender};
use std::time::Instant;

/// What the input thread reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MidiMessage {
    /// A channel message from a source.
    Event {
        /// The source's name.
        source: String,
        /// The message.
        kind: MidiEventKind,
        /// When the input thread received it: live notes keep this timing, however long the
        /// UI takes to pass them on.
        at: Instant,
    },
    /// A source was connected (at start, or plugged in).
    Connected(String),
    /// A source went away.
    Disconnected(String),
}

/// The running MIDI input: its messages, until the receiver is dropped.
pub struct LiveMidi {
    /// Messages from every connected source.
    pub messages: Receiver<MidiMessage>,
}

impl LiveMidi {
    /// Opens the input port and connects every source.
    ///
    /// # Errors
    /// When the platform has no MIDI system or the port cannot be created.
    pub fn start() -> Result<Self, MidiInputError> {
        let (sender, messages) = async_channel::unbounded();
        imp::start(sender)?;
        Ok(Self { messages })
    }
}

/// The MIDI sources Justice would connect.
///
/// # Errors
/// When the platform has no MIDI system.
pub fn sources() -> Result<Vec<MidiDeviceInfo>, MidiInputError> {
    imp::sources()
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{MidiMessage, Sender};
    use crate::{MidiDeviceInfo, MidiEventKind, MidiInputError};
    use alsa::seq::{
        Addr, ClientIter, EvCtrl, EvNote, EventType, PortCap, PortInfo, PortIter, PortSubscribe,
        PortType, Seq,
    };
    use std::collections::HashMap;
    use std::ffi::CString;

    const CLIENT_NAME: &str = "Justice";

    fn unavailable(error: alsa::Error) -> MidiInputError {
        MidiInputError::Unavailable(error.to_string())
    }

    fn open(direction: alsa::Direction) -> Result<Seq, MidiInputError> {
        let seq = Seq::open(None, Some(direction), false).map_err(unavailable)?;
        let name = CString::new(CLIENT_NAME).expect("no nul");
        seq.set_client_name(&name).map_err(unavailable)?;
        Ok(seq)
    }

    /// A port's name for people: the device, and the port when a device has several.
    fn port_name(seq: &Seq, port: &PortInfo) -> String {
        let client = seq
            .get_any_client_info(port.get_client())
            .ok()
            .and_then(|info| info.get_name().ok().map(str::to_owned))
            .unwrap_or_default();
        let name = port.get_name().unwrap_or_default().to_owned();
        if name.is_empty() || name.starts_with(&client) {
            if name.is_empty() { client } else { name }
        } else {
            format!("{client}: {name}")
        }
    }

    /// Whether a port is a MIDI source worth connecting: readable by subscription, not
    /// Justice itself, not the system's or the "Midi Through" loop, not a PipeWire bridge.
    fn is_source(seq: &Seq, port: &PortInfo, own: i32) -> bool {
        let caps = port.get_capability();
        let client = port.get_client();
        if client == own || client == 0 || !caps.contains(PortCap::READ | PortCap::SUBS_READ) {
            return false;
        }
        if caps.contains(PortCap::NO_EXPORT) {
            return false;
        }
        let client_name = seq
            .get_any_client_info(client)
            .ok()
            .and_then(|info| info.get_name().ok().map(str::to_owned))
            .unwrap_or_default();
        !(client_name == "Midi Through"
            || client_name.starts_with("PipeWire")
            || client_name == CLIENT_NAME)
    }

    fn all_sources(seq: &Seq, own: i32) -> Vec<(Addr, String)> {
        ClientIter::new(seq)
            .flat_map(|client| PortIter::new(seq, client.get_client()).collect::<Vec<_>>())
            .filter(|port| is_source(seq, port, own))
            .map(|port| {
                let addr = Addr {
                    client: port.get_client(),
                    port: port.get_port(),
                };
                (addr, port_name(seq, &port))
            })
            .collect()
    }

    pub(super) fn sources() -> Result<Vec<MidiDeviceInfo>, MidiInputError> {
        let seq = open(alsa::Direction::Capture)?;
        let own = seq.client_id().map_err(unavailable)?;
        Ok(all_sources(&seq, own)
            .into_iter()
            .map(|(addr, name)| MidiDeviceInfo {
                id: format!("{}:{}", addr.client, addr.port),
                name,
            })
            .collect())
    }

    fn connect(seq: &Seq, from: Addr, to: Addr) -> bool {
        let Ok(subscription) = PortSubscribe::empty() else {
            return false;
        };
        subscription.set_sender(from);
        subscription.set_dest(to);
        seq.subscribe_port(&subscription).is_ok()
    }

    pub(super) fn start(sender: Sender<MidiMessage>) -> Result<(), MidiInputError> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("justice-midi".into())
            .spawn(move || {
                let setup = (|| {
                    let seq = open(alsa::Direction::Capture)?;
                    let own = seq.client_id().map_err(unavailable)?;
                    let port_name = CString::new("MIDI In").expect("no nul");
                    let port = seq
                        .create_simple_port(
                            &port_name,
                            PortCap::WRITE | PortCap::SUBS_WRITE,
                            PortType::MIDI_GENERIC | PortType::APPLICATION,
                        )
                        .map_err(unavailable)?;
                    Ok::<_, MidiInputError>((seq, own, port))
                })();
                let (seq, own, port) = match setup {
                    Ok(ok) => {
                        let _ = ready_tx.send(Ok(()));
                        ok
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                let input = Addr { client: own, port };
                // New and departing ports are announced by the system client.
                connect(&seq, Addr::system_announce(), input);
                let mut connected: HashMap<Addr, String> = HashMap::new();
                for (addr, name) in all_sources(&seq, own) {
                    if connect(&seq, addr, input) {
                        let _ = sender.send_blocking(MidiMessage::Connected(name.clone()));
                        connected.insert(addr, name);
                    }
                }
                run(&seq, own, input, &mut connected, &sender);
            })
            .map_err(|error| MidiInputError::Unavailable(error.to_string()))?;
        ready_rx
            .recv()
            .map_err(|error| MidiInputError::Unavailable(error.to_string()))?
    }

    /// Forwards messages until the receiver is dropped.
    fn run(
        seq: &Seq,
        own: i32,
        input: Addr,
        connected: &mut HashMap<Addr, String>,
        sender: &Sender<MidiMessage>,
    ) {
        let mut events = seq.input();
        loop {
            let Ok(event) = events.event_input() else {
                // An overrun drops events but the port stays usable.
                continue;
            };
            let source = event.get_source();
            let message = match event.get_type() {
                EventType::PortStart => {
                    let Some(addr) = event.get_data::<Addr>() else {
                        continue;
                    };
                    let Ok(info) = seq.get_any_port_info(addr) else {
                        continue;
                    };
                    if !is_source(seq, &info, own) || !connect(seq, addr, input) {
                        continue;
                    }
                    let name = port_name(seq, &info);
                    connected.insert(addr, name.clone());
                    MidiMessage::Connected(name)
                }
                EventType::PortExit => {
                    let Some(addr) = event.get_data::<Addr>() else {
                        continue;
                    };
                    let Some(name) = connected.remove(&addr) else {
                        continue;
                    };
                    MidiMessage::Disconnected(name)
                }
                kind => {
                    let Some(kind) = channel_message(kind, &event) else {
                        continue;
                    };
                    let source = connected.get(&source).cloned().unwrap_or_default();
                    MidiMessage::Event {
                        source,
                        kind,
                        at: std::time::Instant::now(),
                    }
                }
            };
            if sender.send_blocking(message).is_err() {
                return;
            }
        }
    }

    fn channel_message(kind: EventType, event: &alsa::seq::Event<'_>) -> Option<MidiEventKind> {
        Some(match kind {
            EventType::Noteon => {
                let note: EvNote = event.get_data()?;
                // A note-on at velocity 0 is a note-off.
                if note.velocity == 0 {
                    MidiEventKind::NoteOff {
                        channel: note.channel,
                        note: note.note,
                        velocity: 0,
                    }
                } else {
                    MidiEventKind::NoteOn {
                        channel: note.channel,
                        note: note.note,
                        velocity: note.velocity,
                    }
                }
            }
            EventType::Noteoff => {
                let note: EvNote = event.get_data()?;
                MidiEventKind::NoteOff {
                    channel: note.channel,
                    note: note.note,
                    velocity: note.off_velocity,
                }
            }
            EventType::Controller => {
                let control: EvCtrl = event.get_data()?;
                MidiEventKind::ControlChange {
                    channel: control.channel,
                    controller: u8::try_from(control.param).ok()?,
                    value: u8::try_from(control.value.clamp(0, 127)).ok()?,
                }
            }
            EventType::Pitchbend => {
                let control: EvCtrl = event.get_data()?;
                MidiEventKind::PitchBend {
                    channel: control.channel,
                    value: control.value.clamp(-8_192, 8_191) as i16,
                }
            }
            _ => return None,
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{MidiMessage, Sender};
    use crate::{MidiDeviceInfo, MidiInputError};

    pub(super) fn start(_: Sender<MidiMessage>) -> Result<(), MidiInputError> {
        Err(MidiInputError::Unavailable(
            "MIDI input is only available on Linux".into(),
        ))
    }

    pub(super) fn sources() -> Result<Vec<MidiDeviceInfo>, MidiInputError> {
        Ok(Vec::new())
    }
}

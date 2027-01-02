//! A CLAP plugin's audio side, as the engine's [`PluginProcessor`].

use crate::handlers::JusticeHost;
use clack_host::events::event_types::{
    MidiEvent, NoteExpressionEvent, NoteExpressionType, NoteOffEvent, NoteOnEvent, ParamValueEvent,
    TransportEvent, TransportFlags,
};
use clack_host::events::{Match, io::EventBuffer};
use clack_host::prelude::*;
use justice_core::controls::Control;
use justice_engine::{INTERNAL_BLOCK_FRAMES, PluginEvent, PluginProcessor, Transport};

/// Channel counts of a plugin's audio ports, and which is the main one.
#[derive(Clone, Debug, Default)]
pub struct PortLayout {
    /// Channels per port.
    pub channels: Vec<u32>,
    /// The main port's index, if there are ports.
    pub main: Option<usize>,
}

impl PortLayout {
    /// The first input beside the main one: where a sidechain goes.
    pub fn sidechain(&self) -> Option<usize> {
        let main = self.main?;
        (0..self.channels.len()).find(|port| *port != main && self.channels[*port] > 0)
    }
}

/// How a plugin wants its notes.
#[derive(Clone, Copy, Debug)]
pub struct NotePort {
    /// The note port's index.
    pub index: u16,
    /// MIDI 1.0 messages rather than CLAP note events.
    pub midi: bool,
    /// Whether it takes MIDI messages too, which the wheels and pedals are sent as.
    pub wheels: bool,
}

struct Ports {
    layout: PortLayout,
    ports: AudioPorts,
    /// One buffer per port: its channels, each [`INTERNAL_BLOCK_FRAMES`] long, back to back.
    buffers: Vec<Vec<f32>>,
}

impl Ports {
    fn new(layout: PortLayout) -> Self {
        let total = layout.channels.iter().map(|c| *c as usize).sum();
        Self {
            ports: AudioPorts::with_capacity(total, layout.channels.len()),
            buffers: layout
                .channels
                .iter()
                .map(|c| vec![0.0; *c as usize * INTERNAL_BLOCK_FRAMES])
                .collect(),
            layout,
        }
    }

    fn channel(&mut self, port: usize, channel: usize, frames: usize) -> Option<&mut [f32]> {
        let count = *self.layout.channels.get(port)? as usize;
        (channel < count).then(|| {
            let start = channel * INTERNAL_BLOCK_FRAMES;
            &mut self.buffers[port][start..start + frames]
        })
    }
}

/// The audio side of a running CLAP plugin.
pub struct ClapProcessor {
    processor: Option<PluginAudioProcessor<JusticeHost>>,
    inputs: Ports,
    outputs: Ports,
    note_port: Option<NotePort>,
    events_in: EventBuffer,
    events_out: EventBuffer,
    /// Parameter changes from the host: (id, value).
    params_in: rtrb::Consumer<(u32, f64)>,
    /// Parameter changes the plugin made (its own editor, automation): (id, value).
    params_out: rtrb::Producer<(u32, f64)>,
    /// Each parameter's (id, min, max), by id: automation comes normalized.
    ranges: Vec<(u32, f64, f64)>,
    /// How far the notes of a plugin without MIDI messages are bent, semitones.
    bend: f64,
    steady_time: u64,
    /// The sidechain input's sound.
    key: crate::key::Key,
}

impl ClapProcessor {
    /// Wraps an activated plugin (call on the main thread; allocates).
    pub fn new(
        processor: StoppedPluginAudioProcessor<JusticeHost>,
        inputs: PortLayout,
        outputs: PortLayout,
        note_port: Option<NotePort>,
        params_in: rtrb::Consumer<(u32, f64)>,
        params_out: rtrb::Producer<(u32, f64)>,
        ranges: Vec<(u32, f64, f64)>,
    ) -> Self {
        Self {
            processor: Some(processor.into()),
            inputs: Ports::new(inputs),
            outputs: Ports::new(outputs),
            note_port,
            events_in: EventBuffer::with_capacity(2_048),
            events_out: EventBuffer::with_capacity(2_048),
            params_in,
            params_out,
            ranges,
            bend: 0.0,
            steady_time: 0,
            key: crate::key::Key::new(),
        }
    }

    fn queue_events(&mut self, events: &[PluginEvent]) {
        self.events_in.clear();
        while let Ok((id, value)) = self.params_in.pop() {
            if let Some(id) = ClapId::from_raw(id) {
                self.events_in
                    .push(&ParamValueEvent::new(0, id, Pckn::match_all(), value));
            }
        }
        for event in events {
            if let PluginEvent::Param { frame, id, value } = *event
                && let Ok(index) = self.ranges.binary_search_by_key(&id, |(id, _, _)| *id)
                && let Some(clap_id) = ClapId::from_raw(id)
            {
                let (_, min, max) = self.ranges[index];
                let plain = min + value.clamp(0.0, 1.0) * (max - min);
                self.events_in.push(&ParamValueEvent::new(
                    frame,
                    clap_id,
                    Pckn::match_all(),
                    plain,
                ));
            }
        }
        let Some(port) = self.note_port else {
            return;
        };
        let bend = |frame, semitones| {
            NoteExpressionEvent::new(
                frame,
                Pckn::new(port.index, Match::All, Match::All, Match::All),
                NoteExpressionType::Tuning,
                semitones,
            )
        };
        for event in events {
            match (*event, port.midi) {
                (PluginEvent::Param { .. }, _) => {}
                (
                    PluginEvent::Control {
                        frame,
                        control,
                        value,
                    },
                    _,
                ) => {
                    if port.wheels {
                        let message = crate::midi_message(control, value);
                        self.events_in
                            .push(&MidiEvent::new(frame, port.index, message));
                    } else if control == Control::PitchBend {
                        self.bend = f64::from(value) * 2.0;
                        self.events_in.push(&bend(frame, self.bend));
                    }
                }
                (
                    PluginEvent::NoteOn {
                        frame,
                        pitch,
                        velocity,
                    },
                    false,
                ) => {
                    self.events_in.push(&NoteOnEvent::new(
                        frame,
                        Pckn::new(port.index, 0u16, u16::from(pitch), Match::All),
                        f64::from(velocity) / 127.0,
                    ));
                    // An expression reaches only the notes that sound.
                    if self.bend != 0.0 {
                        self.events_in.push(&bend(frame, self.bend));
                    }
                }
                (PluginEvent::NoteOff { frame, pitch }, false) => {
                    self.events_in.push(&NoteOffEvent::new(
                        frame,
                        Pckn::new(port.index, 0u16, u16::from(pitch), Match::All),
                        0.0,
                    ));
                }
                (PluginEvent::AllNotesOff, false) => self.events_in.push(&NoteOffEvent::new(
                    0,
                    Pckn::new(port.index, Match::All, Match::All, Match::All),
                    0.0,
                )),
                (
                    PluginEvent::NoteOn {
                        frame,
                        pitch,
                        velocity,
                    },
                    true,
                ) => self.events_in.push(&MidiEvent::new(
                    frame,
                    port.index,
                    [0x90, pitch & 0x7f, velocity & 0x7f],
                )),
                (PluginEvent::NoteOff { frame, pitch }, true) => self
                    .events_in
                    .push(&MidiEvent::new(frame, port.index, [0x80, pitch & 0x7f, 0])),
                (PluginEvent::AllNotesOff, true) => {
                    self.events_in
                        .push(&MidiEvent::new(0, port.index, [0xb0, 123, 0]))
                }
            }
        }
    }
}

/// The CLAP transport event for `transport`.
fn clap_transport(transport: &Transport) -> TransportEvent {
    use clack_host::utils::{BeatTime, SecondsTime};
    let mut flags = TransportFlags::HAS_TEMPO
        | TransportFlags::HAS_BEATS_TIMELINE
        | TransportFlags::HAS_SECONDS_TIMELINE
        | TransportFlags::HAS_TIME_SIGNATURE;
    if transport.is_playing() {
        flags |= TransportFlags::IS_PLAYING;
    }
    if transport.is_looping() {
        flags |= TransportFlags::IS_LOOP_ACTIVE;
    }
    TransportEvent {
        header: EventHeader::new_core(0, clack_host::events::EventFlags::empty()),
        flags,
        song_pos_beats: BeatTime::from_float(transport.beats()),
        song_pos_seconds: SecondsTime::from_float(transport.seconds()),
        tempo: transport.tempo,
        tempo_inc: 0.0,
        loop_start_beats: BeatTime::from_float(transport.beats_at(transport.loop_start)),
        loop_end_beats: BeatTime::from_float(transport.beats_at(transport.loop_end)),
        loop_start_seconds: SecondsTime::from_float(transport.seconds_at(transport.loop_start)),
        loop_end_seconds: SecondsTime::from_float(transport.seconds_at(transport.loop_end)),
        bar_start: BeatTime::from_float(transport.bar_start()),
        bar_number: transport
            .bar()
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        time_signature_numerator: transport.numerator.min(u32::from(u16::MAX)) as u16,
        time_signature_denominator: transport.denominator.min(u32::from(u16::MAX)) as u16,
    }
}

impl PluginProcessor for ClapProcessor {
    fn key(&mut self, sound: [&[f32]; 2]) {
        self.key.set(sound);
    }

    fn process(&mut self, transport: &Transport, events: &[PluginEvent], io: [&mut [f32]; 2]) {
        let _no_denormals = crate::denormals::NoDenormals::new();
        let [left, right] = io;
        let frames = left.len().min(right.len()).min(INTERNAL_BLOCK_FRAMES);
        if self.processor.is_none() || frames == 0 {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        self.queue_events(events);

        // The main input gets the track's signal (mixed down for a mono port), the sidechain
        // another track's if one is chosen; other inputs are silent.
        for buffer in &mut self.inputs.buffers {
            buffer.fill(0.0);
        }
        if let Some(main) = self.inputs.layout.main {
            match self.inputs.layout.channels[main] {
                0 => {}
                1 => {
                    if let Some(channel) = self.inputs.channel(main, 0, frames) {
                        for ((out, l), r) in channel.iter_mut().zip(left.iter()).zip(right.iter()) {
                            *out = 0.5 * (l + r);
                        }
                    }
                }
                _ => {
                    if let Some(channel) = self.inputs.channel(main, 0, frames) {
                        channel.copy_from_slice(&left[..frames]);
                    }
                    if let Some(channel) = self.inputs.channel(main, 1, frames) {
                        channel.copy_from_slice(&right[..frames]);
                    }
                }
            }
        }
        if let Some(side) = self.inputs.layout.sidechain() {
            self.key.write(&mut self.inputs.buffers[side], frames);
        }
        for buffer in &mut self.outputs.buffers {
            buffer.fill(0.0);
        }

        let Self {
            processor,
            inputs,
            outputs,
            events_in,
            events_out,
            steady_time,
            ..
        } = self;
        let Some(processor) = processor.as_mut() else {
            return;
        };
        let input_audio = inputs
            .ports
            .with_input_buffers(inputs.buffers.iter_mut().map(|port| {
                AudioPortBuffer {
                    latency: 0,
                    channels: AudioPortBufferType::f32_input_only(
                        port.chunks_exact_mut(INTERNAL_BLOCK_FRAMES)
                            .map(|channel| InputChannel {
                                buffer: &mut channel[..frames],
                                is_constant: false,
                            }),
                    ),
                }
            }));
        let mut output_audio = outputs
            .ports
            .with_output_buffers(outputs.buffers.iter_mut().map(|port| {
                AudioPortBuffer {
                    latency: 0,
                    channels: AudioPortBufferType::f32_output_only(
                        port.chunks_exact_mut(INTERNAL_BLOCK_FRAMES)
                            .map(|channel| &mut channel[..frames]),
                    ),
                }
            }));
        events_out.clear();
        let transport = clap_transport(transport);
        let processed = match processor.ensure_processing_started() {
            Ok(started) => started
                .process(
                    &input_audio,
                    &mut output_audio,
                    &InputEvents::from_buffer(events_in),
                    &mut OutputEvents::from_buffer(events_out),
                    Some(*steady_time),
                    Some(&transport),
                )
                .is_ok(),
            Err(_) => false,
        };
        *steady_time += frames as u64;

        let main = outputs.layout.main;
        let channels = main.map_or(0, |main| outputs.layout.channels[main]);
        match (processed, main, channels) {
            (true, Some(main), 1) => {
                let mono = &outputs.buffers[main][..frames];
                left[..frames].copy_from_slice(mono);
                right[..frames].copy_from_slice(mono);
            }
            (true, Some(main), 2..) => {
                let buffer = &outputs.buffers[main];
                left[..frames].copy_from_slice(&buffer[..frames]);
                right[..frames].copy_from_slice(
                    &buffer[INTERNAL_BLOCK_FRAMES..INTERNAL_BLOCK_FRAMES + frames],
                );
            }
            _ => {
                left.fill(0.0);
                right.fill(0.0);
            }
        }

        for event in self.events_out.iter() {
            if let Some(change) = event.as_event::<ParamValueEvent>()
                && let Some(id) = change.param_id()
            {
                let _ = self.params_out.push((id.get(), change.value()));
            }
        }
    }

    fn retire(&mut self) {
        if let Some(mut processor) = self.processor.take() {
            processor.ensure_processing_stopped();
        }
    }
}

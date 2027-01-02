//! Plug-ins in helper processes (`docs/audio-quality.md` item 10).
//!
//! Each running plug-in lives in its own process: Justice's binary started again as
//! `justice plugin-host`. A plug-in that crashes or hangs takes only its helper down; its
//! device goes silent and can be reloaded, and Justice keeps running.
//!
//! Two links join Justice and a helper:
//!
//! - **Audio**: a shared memory block (a memfd, mapped by both). For each engine block the
//!   audio thread writes the events and input, bumps `request` and wakes the helper with a
//!   futex; the helper's audio thread runs the plug-in in place and bumps `response`. Justice
//!   waits for the answer until a deadline (two blocks' time when live, no deadline offline):
//!   a late helper costs that plug-in's block, which is silent, not the whole mix. While the
//!   helper is still busy with a late block, later blocks are silent at once.
//! - **Control**: a Unix socket with length-prefixed JSON messages: start, state, parameters,
//!   the editor; and, from the helper, what its main-thread work saw, keys typed in its editor
//!   and its state after each change (kept to restore the plug-in after a crash).
//!
//! The helper's ends are file descriptors 3 (control) and 4 (shared memory).

use crate::window::ForwardedKey;
use crate::{Instance, InstanceTick, Libraries, ParamView, PluginError, PluginInfo};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use justice_core::controls::Control;
use justice_engine::{
    INTERNAL_BLOCK_FRAMES, PluginEvent, PluginProcessor, PluginSlot, Start, Transport,
};
use justice_i18n::tr_format;
use serde::{Deserialize, Serialize};
use std::io::{BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// The helper's end of the control socket.
const CONTROL_FD: RawFd = 3;
/// The shared memory block, in the helper.
const SHARED_FD: RawFd = 4;
/// Events per block that cross over; the engine's blocks carry far fewer.
const MAX_EVENTS: usize = 512;
/// How long the audio thread spins before it sleeps on the futex.
const SPIN: Duration = Duration::from_micros(30);
/// How long loading may take (some plug-ins build wavetables or check licences).
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How long any other request may take before the helper counts as hung.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// How often the helper sends its state while it keeps changing.
const STATE_EVERY: Duration = Duration::from_secs(1);
/// The longest an offline block waits for a helper.
const OFFLINE_LIMIT: Duration = Duration::from_secs(20);

const EVENT_NOTE_ON: u32 = 1;
const EVENT_NOTE_OFF: u32 = 2;
const EVENT_ALL_OFF: u32 = 3;
const EVENT_PARAM: u32 = 4;
const EVENT_CONTROL: u32 = 5;
/// The pitch wheel, among the controllers' numbers (as VST3 has it).
const PITCH_WHEEL: u32 = 129;

#[repr(C)]
#[derive(Clone, Copy)]
struct RawEvent {
    kind: u32,
    frame: u32,
    /// A note's pitch, or a parameter's id.
    pitch: u32,
    velocity: u32,
    /// A parameter's value.
    value: f64,
}

/// The shared block, as both processes map it. Plain fields are written by one side at a
/// time: Justice before it bumps `request`, the helper before it bumps `response`, and
/// Justice never writes while a request is unanswered.
#[repr(C)]
struct Block {
    /// The last block Justice asked for.
    request: AtomicU32,
    /// The last block the helper finished.
    response: AtomicU32,
    /// The plug-in is being stopped: the helper's audio thread ends.
    quit: AtomicU32,
    /// The helper is gone: Justice sends no more blocks.
    dead: AtomicU32,
    /// The plug-in's latency in frames, as it last reported it.
    latency: AtomicU32,
    frames: u32,
    count: u32,
    /// Where the song is at the block's first frame.
    transport: Transport,
    events: [RawEvent; MAX_EVENTS],
    io: [[f32; INTERNAL_BLOCK_FRAMES]; 2],
    key: KeyField,
}

/// The sidechain input's sound, when there is one for this block.
#[repr(C)]
struct KeyField {
    given: u32,
    sound: [[f32; INTERNAL_BLOCK_FRAMES]; 2],
}

/// A block's frame count, event count, events and audio.
type Fields<'a> = (
    &'a mut u32,
    &'a mut u32,
    &'a mut [RawEvent; MAX_EVENTS],
    &'a mut [[f32; INTERNAL_BLOCK_FRAMES]; 2],
);

/// A mapping of the shared block.
struct Shared {
    block: *mut Block,
    _fd: OwnedFd,
}

// SAFETY: the block lives in a shared mapping that outlives every user (the mapping is
// released on drop, after the last `Arc`); its plain fields are only touched in the phases
// the request/response protocol gives each side.
#[allow(unsafe_code)]
unsafe impl Send for Shared {}
// SAFETY: as above; the atomics are the synchronisation.
#[allow(unsafe_code)]
unsafe impl Sync for Shared {}

impl Shared {
    /// A new zeroed block, in a memfd.
    #[allow(unsafe_code)]
    fn create() -> std::io::Result<Self> {
        // SAFETY: a valid C string; memfd_create has no other preconditions.
        let fd = unsafe { libc::memfd_create(c"justice-plugin".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and is owned by nobody else.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: `fd` is a valid memfd; a new file of this size reads as zeros.
        if unsafe { libc::ftruncate(fd.as_raw_fd(), size_of::<Block>() as libc::off_t) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Self::map(fd)
    }

    #[allow(unsafe_code)]
    fn map(fd: OwnedFd) -> std::io::Result<Self> {
        // SAFETY: maps the whole file, which is at least one `Block` long, shared and
        // read-write; the result is checked.
        let pointer = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size_of::<Block>(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if pointer == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            block: pointer.cast(),
            _fd: fd,
        })
    }

    fn block(&self) -> &Block {
        // SAFETY: the mapping is valid and aligned (page-aligned) for as long as `self`.
        #[allow(unsafe_code)]
        unsafe {
            &*self.block
        }
    }

    /// The plain fields, for the side whose turn it is.
    #[allow(unsafe_code, clippy::mut_from_ref)]
    fn fields(&self) -> Fields<'_> {
        let block = self.block;
        // SAFETY: the protocol gives one side at a time these fields (see `Block`); the
        // pointers come from the live mapping and do not overlap.
        unsafe {
            (
                &mut (*block).frames,
                &mut (*block).count,
                &mut (*block).events,
                &mut (*block).io,
            )
        }
    }

    /// The block's sidechain sound, for the side whose turn it is.
    #[allow(unsafe_code, clippy::mut_from_ref)]
    fn key(&self) -> &mut KeyField {
        // SAFETY: as `fields`; the key does not overlap them.
        unsafe { &mut (*self.block).key }
    }

    /// The block's transport, for the side whose turn it is.
    #[allow(unsafe_code, clippy::mut_from_ref)]
    fn transport(&self) -> &mut Transport {
        // SAFETY: as `fields`; the transport does not overlap them.
        unsafe { &mut (*self.block).transport }
    }
}

impl Drop for Shared {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: unmaps exactly what `map` mapped, once.
        unsafe {
            libc::munmap(self.block.cast(), size_of::<Block>());
        }
    }
}

/// Sleeps while `word` still holds `expected`, at most `timeout`. Works across processes.
#[allow(unsafe_code)]
fn futex_wait(word: &AtomicU32, expected: u32, timeout: Duration) {
    let time = libc::timespec {
        tv_sec: timeout.as_secs() as libc::time_t,
        tv_nsec: libc::c_long::from(timeout.subsec_nanos() as i32),
    };
    // SAFETY: `word` is a valid, aligned u32 in memory that stays mapped across the call.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            word.as_ptr(),
            libc::FUTEX_WAIT,
            expected,
            &raw const time,
            std::ptr::null::<u32>(),
            0,
        );
    }
}

/// Wakes whoever sleeps on `word`.
#[allow(unsafe_code)]
fn futex_wake(word: &AtomicU32) {
    // SAFETY: as in `futex_wait`.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            word.as_ptr(),
            libc::FUTEX_WAKE,
            i32::MAX,
            std::ptr::null::<libc::timespec>(),
            std::ptr::null::<u32>(),
            0,
        );
    }
}

/// Justice to a helper.
#[derive(Debug, Serialize, Deserialize)]
enum Request {
    Start {
        info: PluginInfo,
        rate: f64,
        state: Option<String>,
    },
    SaveState,
    Params,
    /// The values of only these parameters.
    ParamValues(Vec<u32>),
    /// Read the plug-in's latency again into the shared block.
    Latency,
    /// Whether a track plays into the sidechain input.
    Sidechain(bool),
    SetParam {
        id: u32,
        value: f64,
    },
    OpenEditor {
        title: String,
    },
    CloseEditor,
    HideEditor,
    Quit,
}

/// A helper's answer to a request.
#[derive(Debug, Serialize, Deserialize)]
enum Reply {
    Started {
        has_editor: bool,
        has_sidechain: bool,
    },
    Failed(String),
    State(Option<String>),
    Params(Vec<ParamView>),
    ParamValues(Vec<(u32, f64)>),
    Done,
}

/// What a helper says on its own.
#[derive(Debug, Serialize, Deserialize)]
enum Event {
    Tick(InstanceTick),
    Key(ForwardedKey),
    State(String),
}

#[derive(Debug, Serialize, Deserialize)]
enum ToHost {
    Reply(Reply),
    Event(Event),
}

fn send<T: Serialize>(stream: &mut UnixStream, message: &T) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(message).map_err(std::io::Error::other)?;
    let length = u32::try_from(bytes.len()).map_err(std::io::Error::other)?;
    stream.write_all(&length.to_le_bytes())?;
    stream.write_all(&bytes)
}

fn receive<T: for<'de> Deserialize<'de>>(stream: &mut impl Read) -> std::io::Result<T> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length)?;
    let mut bytes = vec![0u8; u32::from_le_bytes(length) as usize];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(std::io::Error::other)
}

/// Reads messages on a thread of its own until the stream ends.
fn reader<T: for<'de> Deserialize<'de> + Send + 'static>(
    stream: UnixStream,
    name: &str,
) -> std::io::Result<mpsc::Receiver<T>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let mut stream = BufReader::new(stream);
            while let Ok(message) = receive::<T>(&mut stream) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        })?;
    Ok(receiver)
}

/// The engine's side of a helper's audio.
struct RemoteProcessor {
    shared: Arc<Shared>,
    sequence: u32,
    deadline: Option<Duration>,
    /// The helper's process id, to notice offline that it died (live, the host notices).
    pid: i32,
    /// The next block has sound for the sidechain input.
    keyed: bool,
}

/// Blocks a helper answered too late, since start (they were silent).
static LATE_BLOCKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many plug-in blocks came back too late and were dropped (silent), since start.
#[must_use]
pub fn late_blocks() -> u64 {
    LATE_BLOCKS.load(Ordering::Relaxed)
}

/// How long an offline block waits between checks that the helper still runs.
const ALIVE_CHECK: Duration = Duration::from_millis(50);

/// Whether the process has exited (left for `wait` to reap).
#[allow(unsafe_code)]
fn has_exited(pid: i32) -> bool {
    // SAFETY: `info` is a valid siginfo to write into; WNOWAIT leaves the process to be
    // reaped by its `Child`.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let result = libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &raw mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        result == 0 && info.si_pid() == pid
    }
}

impl RemoteProcessor {
    /// Whether the helper can take a block: alive and done with the last one.
    fn ready(&self) -> bool {
        let block = self.shared.block();
        block.dead.load(Ordering::Acquire) == 0
            && block.response.load(Ordering::Acquire) == self.sequence
    }

    /// Writes the events and asks the helper for a block of `frames` frames, whose input is
    /// already in the shared buffers.
    fn send(&mut self, transport: &Transport, events: &[PluginEvent], frames: usize) {
        *self.shared.transport() = *transport;
        let block = self.shared.block();
        let (shared_frames, count, slots, _) = self.shared.fields();
        *shared_frames = frames as u32;
        let mut written = 0;
        for event in events.iter().take(MAX_EVENTS) {
            slots[written] = match *event {
                PluginEvent::NoteOn {
                    frame,
                    pitch,
                    velocity,
                } => RawEvent {
                    kind: EVENT_NOTE_ON,
                    frame,
                    pitch: u32::from(pitch),
                    velocity: u32::from(velocity),
                    value: 0.0,
                },
                PluginEvent::NoteOff { frame, pitch } => RawEvent {
                    kind: EVENT_NOTE_OFF,
                    frame,
                    pitch: u32::from(pitch),
                    velocity: 0,
                    value: 0.0,
                },
                PluginEvent::AllNotesOff => RawEvent {
                    kind: EVENT_ALL_OFF,
                    frame: 0,
                    pitch: 0,
                    velocity: 0,
                    value: 0.0,
                },
                PluginEvent::Param { frame, id, value } => RawEvent {
                    kind: EVENT_PARAM,
                    frame,
                    pitch: id,
                    velocity: 0,
                    value,
                },
                PluginEvent::Control {
                    frame,
                    control,
                    value,
                } => RawEvent {
                    kind: EVENT_CONTROL,
                    frame,
                    pitch: match control {
                        Control::PitchBend => PITCH_WHEEL,
                        Control::Cc(number) => u32::from(number),
                    },
                    velocity: 0,
                    value: f64::from(value),
                },
            };
            written += 1;
        }
        *count = written as u32;
        self.shared.key().given = u32::from(std::mem::take(&mut self.keyed));
        self.sequence = self.sequence.wrapping_add(1);
        block.request.store(self.sequence, Ordering::Release);
        futex_wake(&block.request);
    }

    /// Waits for the block asked for and copies its output out; silence if it is late.
    fn collect(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len()).min(INTERNAL_BLOCK_FRAMES);
        let block = self.shared.block();
        let start = Instant::now();
        let limit = self.deadline.unwrap_or(OFFLINE_LIMIT);
        let mut checked = start;
        loop {
            let response = block.response.load(Ordering::Acquire);
            if response == self.sequence {
                let (_, _, _, shared_io) = self.shared.fields();
                left[..frames].copy_from_slice(&shared_io[0][..frames]);
                right[..frames].copy_from_slice(&shared_io[1][..frames]);
                return;
            }
            let elapsed = start.elapsed();
            if block.dead.load(Ordering::Acquire) != 0 {
                break;
            }
            if elapsed >= limit {
                LATE_BLOCKS.fetch_add(1, Ordering::Relaxed);
                break;
            }
            if elapsed < SPIN {
                std::hint::spin_loop();
                continue;
            }
            // Offline there is no deadline: notice a helper that died instead.
            if self.deadline.is_none() && checked.elapsed() >= ALIVE_CHECK {
                checked = Instant::now();
                if has_exited(self.pid) {
                    block.dead.store(1, Ordering::Release);
                    break;
                }
            }
            let wait = (limit - elapsed).min(ALIVE_CHECK);
            futex_wait(&block.response, response, wait);
        }
        left.fill(0.0);
        right.fill(0.0);
    }
}

impl PluginProcessor for RemoteProcessor {
    fn key(&mut self, sound: [&[f32]; 2]) {
        // Not ready: the block is silent, its key with it.
        self.keyed = self.ready();
        if self.keyed {
            for (kept, given) in self.shared.key().sound.iter_mut().zip(sound) {
                let frames = given.len().min(INTERNAL_BLOCK_FRAMES);
                kept[..frames].copy_from_slice(&given[..frames]);
            }
        }
    }

    fn process(&mut self, transport: &Transport, events: &[PluginEvent], io: [&mut [f32]; 2]) {
        let [left, right] = io;
        let frames = left.len().min(right.len()).min(INTERNAL_BLOCK_FRAMES);
        // Gone, or still on a late block: silence, without waiting.
        if !self.ready() {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        {
            let (_, _, _, shared_io) = self.shared.fields();
            shared_io[0][..frames].copy_from_slice(&left[..frames]);
            shared_io[1][..frames].copy_from_slice(&right[..frames]);
        }
        self.send(transport, events, frames);
        self.collect(&mut left[..frames], &mut right[..frames]);
    }

    fn start(&mut self, transport: &Transport, events: &[PluginEvent], frames: usize) -> Start {
        let frames = frames.min(INTERNAL_BLOCK_FRAMES);
        if self.shared.block().dead.load(Ordering::Acquire) != 0 {
            // Gone: silent from now on (`process`), its notes with it.
            return Start::Unsupported;
        }
        if !self.ready() {
            return Start::Busy;
        }
        {
            // An instrument: silence in.
            let (_, _, _, shared_io) = self.shared.fields();
            shared_io[0][..frames].fill(0.0);
            shared_io[1][..frames].fill(0.0);
        }
        self.send(transport, events, frames);
        Start::Started
    }

    fn finish(&mut self, io: [&mut [f32]; 2]) {
        let [left, right] = io;
        self.collect(left, right);
    }

    fn retire(&mut self) {
        let block = self.shared.block();
        block.dead.store(1, Ordering::Release);
    }
}

/// A plug-in running in a helper, as the host sees it.
pub(crate) struct RemoteInstance {
    name: String,
    child: Option<Child>,
    control: UnixStream,
    incoming: mpsc::Receiver<ToHost>,
    shared: Arc<Shared>,
    slot: PluginSlot,
    has_editor: bool,
    has_sidechain: bool,
    /// The plug-in's format: a VST3 one looks at its own state for changes.
    info_format: crate::PluginFormat,
    editor_open: bool,
    /// The state the helper last sent, for a reload after a crash.
    last_state: Option<Vec<u8>>,
    /// Why the helper is gone, once it is.
    gone: Option<String>,
}

impl RemoteInstance {
    /// Starts `program plugin-host` and loads the plug-in in it. `realtime`: live playback,
    /// with a deadline per block; otherwise (offline renders) every block is waited for.
    #[allow(unsafe_code)]
    pub(crate) fn start(
        program: &Path,
        info: &PluginInfo,
        rate: f64,
        state: Option<&[u8]>,
        realtime: bool,
    ) -> Result<Self, PluginError> {
        let failed = |error: std::io::Error| {
            PluginError::Start(tr_format!(
                "its helper did not start: {error}",
                error = error
            ))
        };
        let shared = Arc::new(Shared::create().map_err(failed)?);
        let (control, theirs) = UnixStream::pair().map_err(failed)?;
        let shared_fd = shared._fd.as_raw_fd();
        let control_fd = theirs.as_raw_fd();
        let mut command = Command::new(program);
        command
            .arg("plugin-host")
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        // SAFETY: only async-signal-safe calls (fcntl, dup2, close, prctl) between fork and
        // exec.
        unsafe {
            command.pre_exec(move || {
                // Out of the way first, so placing one cannot close the other.
                let control = libc::fcntl(control_fd, libc::F_DUPFD, 10);
                let shared = libc::fcntl(shared_fd, libc::F_DUPFD, 10);
                if control < 0
                    || shared < 0
                    || libc::dup2(control, CONTROL_FD) < 0
                    || libc::dup2(shared, SHARED_FD) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(control);
                libc::close(shared);
                libc::fcntl(CONTROL_FD, libc::F_SETFD, 0);
                libc::fcntl(SHARED_FD, libc::F_SETFD, 0);
                // The helper ends with Justice, however Justice ends.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let child = command.spawn().map_err(failed)?;
        let pid = child.id() as i32;
        drop(theirs);
        let incoming =
            reader(control.try_clone().map_err(failed)?, "justice:plugin-link").map_err(failed)?;
        let deadline = realtime.then(|| {
            Duration::from_secs_f64((2.0 * INTERNAL_BLOCK_FRAMES as f64 / rate).max(0.002))
        });
        let slot = PluginSlot::new(Box::new(RemoteProcessor {
            shared: Arc::clone(&shared),
            sequence: 0,
            deadline,
            pid,
            keyed: false,
        }));
        let mut instance = Self {
            name: info.name.clone(),
            info_format: info.format,
            child: Some(child),
            control,
            incoming,
            shared,
            slot,
            has_editor: false,
            has_sidechain: false,
            editor_open: false,
            last_state: state.map(<[u8]>::to_vec),
            gone: None,
        };
        let request = Request::Start {
            info: info.clone(),
            rate,
            state: state.map(|state| BASE64.encode(state)),
        };
        match instance.request(&request, START_TIMEOUT) {
            Some(Reply::Started {
                has_editor,
                has_sidechain,
            }) => {
                instance.has_editor = has_editor;
                instance.has_sidechain = has_sidechain;
                Ok(instance)
            }
            Some(Reply::Failed(error)) => {
                instance.retire();
                Err(PluginError::Start(error))
            }
            _ => {
                let reason = instance
                    .gone
                    .clone()
                    .unwrap_or_else(|| "loading".to_owned());
                instance.retire();
                Err(PluginError::Start(crate::stopped(
                    &info.name, &reason, false,
                )))
            }
        }
    }

    /// Sends a request and waits for its answer; `None` if the helper is gone or hung (and
    /// then it is stopped).
    fn request(&mut self, request: &Request, timeout: Duration) -> Option<Reply> {
        if self.gone.is_some() {
            return None;
        }
        if send(&mut self.control, request).is_err() {
            self.lost("crashed");
            return None;
        }
        let until = Instant::now() + timeout;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.incoming.recv_timeout(left) {
                Ok(ToHost::Reply(reply)) => return Some(reply),
                Ok(ToHost::Event(event)) => self.take_event(event, &mut InstanceTick::default()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.lost("stopped responding");
                    return None;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.lost("crashed");
                    return None;
                }
            }
        }
    }

    /// Sends a request that has no answer.
    fn tell(&mut self, request: &Request) {
        if self.gone.is_none() && send(&mut self.control, request).is_err() {
            self.lost("crashed");
        }
    }

    fn take_event(&mut self, event: Event, tick: &mut InstanceTick) {
        match event {
            Event::Tick(seen) => {
                tick.params_changed |= seen.params_changed;
                tick.dirty |= seen.dirty;
                tick.editor_closed |= seen.editor_closed;
                if seen.editor_closed {
                    self.editor_open = false;
                }
            }
            Event::Key(key) => crate::window::push_forwarded(key),
            Event::State(state) => {
                if let Ok(bytes) = BASE64.decode(state) {
                    self.last_state = Some(bytes);
                }
            }
        }
    }

    /// The helper is gone: no more blocks, and it is stopped for good.
    fn lost(&mut self, reason: &str) {
        if self.gone.is_none() {
            self.gone = Some(reason.to_owned());
        }
        self.shared.block().dead.store(1, Ordering::Release);
        futex_wake(&self.shared.block().response);
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.editor_open = false;
    }
}

impl Instance for RemoteInstance {
    fn slot(&self) -> PluginSlot {
        self.slot.clone()
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        match self.request(&Request::SaveState, REQUEST_TIMEOUT) {
            Some(Reply::State(Some(state))) => {
                let bytes = BASE64.decode(state).ok()?;
                self.last_state = Some(bytes.clone());
                Some(bytes)
            }
            // A helper that is gone still has the state it last sent.
            None => self.last_state.clone(),
            _ => None,
        }
    }

    fn params(&mut self) -> Vec<ParamView> {
        match self.request(&Request::Params, REQUEST_TIMEOUT) {
            Some(Reply::Params(params)) => params,
            _ => Vec::new(),
        }
    }

    fn needs_value_poll(&self) -> bool {
        self.info_format != crate::PluginFormat::Vst3
    }

    fn param_values(&mut self, ids: &[u32]) -> Vec<(u32, f64)> {
        match self.request(&Request::ParamValues(ids.to_vec()), REQUEST_TIMEOUT) {
            Some(Reply::ParamValues(values)) => values,
            _ => Vec::new(),
        }
    }

    fn set_param(&mut self, id: u32, value: f64) {
        self.tell(&Request::SetParam { id, value });
    }

    fn has_sidechain(&self) -> bool {
        self.has_sidechain
    }

    fn set_sidechain(&mut self, on: bool) {
        if self.has_sidechain {
            // Waited for: its latency is read next.
            let _ = self.request(&Request::Sidechain(on), Duration::from_secs(8));
        }
    }

    fn has_editor(&mut self) -> bool {
        self.has_editor && self.gone.is_none()
    }

    fn is_editor_open(&self) -> bool {
        self.editor_open
    }

    fn open_editor(&mut self, title: &str) -> Result<(), PluginError> {
        let request = Request::OpenEditor {
            title: title.to_owned(),
        };
        match self.request(&request, REQUEST_TIMEOUT) {
            Some(Reply::Done) => {
                self.editor_open = true;
                Ok(())
            }
            Some(Reply::Failed(error)) => Err(PluginError::Editor(error)),
            _ => Err(PluginError::Editor(crate::stopped(
                &self.name, "crashed", false,
            ))),
        }
    }

    fn close_editor(&mut self) {
        self.tell(&Request::CloseEditor);
        self.editor_open = false;
    }

    fn hide_editor(&mut self) {
        if self.editor_open {
            self.tell(&Request::HideEditor);
        }
    }

    fn tick(&mut self, _now: Instant) -> InstanceTick {
        let mut tick = InstanceTick::default();
        loop {
            match self.incoming.try_recv() {
                Ok(ToHost::Event(event)) => self.take_event(event, &mut tick),
                Ok(ToHost::Reply(_)) => {}
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.gone.is_none() {
                        self.lost("crashed");
                        tick.editor_closed = true;
                    }
                    break;
                }
            }
        }
        if self.gone.is_none()
            && let Some(child) = &mut self.child
            && let Ok(Some(_)) = child.try_wait()
        {
            self.lost("crashed");
            tick.editor_closed = true;
        }
        tick
    }

    fn crashed(&self) -> Option<&str> {
        self.gone.as_deref()
    }

    fn last_state(&self) -> Option<Vec<u8>> {
        self.last_state.clone()
    }

    fn latency(&self) -> u32 {
        self.shared.block().latency.load(Ordering::Relaxed)
    }

    fn refresh_latency(&mut self) {
        let _ = self.request(&Request::Latency, Duration::from_secs(8));
    }

    fn retire(&mut self) {
        self.slot.with(|processor| processor.retire());
        let block = self.shared.block();
        block.quit.store(1, Ordering::Release);
        block.dead.store(1, Ordering::Release);
        futex_wake(&block.request);
        futex_wake(&block.response);
        self.tell(&Request::Quit);
        if self.gone.is_none() {
            self.gone = Some("stopped".to_owned());
        }
        // Give it a moment to close its editor and unload, then make sure it is gone; off
        // this thread, so the UI does not wait.
        if let Some(mut child) = self.child.take() {
            let _ = std::thread::Builder::new()
                .name("justice:plugin-reaper".to_owned())
                .spawn(move || {
                    let until = Instant::now() + Duration::from_secs(3);
                    while Instant::now() < until {
                        if let Ok(Some(_)) = child.try_wait() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                });
        }
    }
}

impl Drop for RemoteInstance {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.retire();
        }
    }
}

/// The helper: `justice plugin-host`, started by [`RemoteInstance::start`]. Runs one
/// plug-in until Justice tells it to stop or goes away. `on_audio_thread` runs first on the
/// audio thread with the sample rate (real-time priority). Returns the exit code.
#[allow(unsafe_code)]
pub fn serve(on_audio_thread: fn(u32)) -> i32 {
    // SAFETY: prctl with these arguments has no memory effects.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
    }
    // SAFETY: Justice passes these descriptors open, and nothing else in this process owns
    // them.
    let (control, shared) = unsafe {
        (
            UnixStream::from_raw_fd(CONTROL_FD),
            OwnedFd::from_raw_fd(SHARED_FD),
        )
    };
    let Ok(shared) = Shared::map(shared).map(Arc::new) else {
        return 2;
    };
    let Ok(clone) = control.try_clone() else {
        return 2;
    };
    let Ok(requests) = reader::<Request>(clone, "justice:plugin-requests") else {
        return 2;
    };
    let mut helper = Helper {
        control,
        shared,
        libraries: Libraries::default(),
        instance: None,
        info: None,
        rate: 48_000.0,
        keyed: false,
        slot: Arc::new(Mutex::new(PluginSlot::silent())),
        audio: None,
        state_due: None,
        state_sent: None,
    };
    loop {
        match requests.recv_timeout(Duration::from_millis(16)) {
            Ok(Request::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(request) => helper.handle(request, on_audio_thread),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        helper.tick();
    }
    helper.stop();
    0
}

/// The helper's side.
struct Helper {
    control: UnixStream,
    shared: Arc<Shared>,
    libraries: Libraries,
    instance: Option<Box<dyn Instance>>,
    info: Option<PluginInfo>,
    rate: f64,
    /// A track plays into the sidechain input.
    keyed: bool,
    /// The plug-in's audio side, swapped when it restarts.
    slot: Arc<Mutex<PluginSlot>>,
    audio: Option<std::thread::JoinHandle<()>>,
    /// The state changed and should be sent (not before this time).
    state_due: Option<Instant>,
    state_sent: Option<Instant>,
}

impl Helper {
    fn reply(&mut self, reply: Reply) {
        let _ = send(&mut self.control, &ToHost::Reply(reply));
    }

    fn event(&mut self, event: Event) {
        let _ = send(&mut self.control, &ToHost::Event(event));
    }

    fn handle(&mut self, request: Request, on_audio_thread: fn(u32)) {
        match request {
            Request::Start { info, rate, state } => {
                let state = state.and_then(|state| BASE64.decode(state).ok());
                match crate::start_local(&mut self.libraries, &info, rate, state.as_deref()) {
                    Ok(mut instance) => {
                        let has_editor = instance.has_editor();
                        let has_sidechain = instance.has_sidechain();
                        self.set_instance(instance, &info);
                        self.rate = rate;
                        self.info = Some(info);
                        self.start_audio(on_audio_thread);
                        self.reply(Reply::Started {
                            has_editor,
                            has_sidechain,
                        });
                    }
                    Err(error) => self.reply(Reply::Failed(error.to_string())),
                }
            }
            Request::Latency => {
                if let Some(instance) = self.instance.as_mut() {
                    instance.refresh_latency();
                    self.shared
                        .block()
                        .latency
                        .store(instance.latency(), Ordering::Relaxed);
                }
                self.reply(Reply::Done);
            }
            Request::Sidechain(on) => {
                self.keyed = on;
                if let Some(instance) = self.instance.as_mut() {
                    instance.set_sidechain(on);
                    self.shared
                        .block()
                        .latency
                        .store(instance.latency(), Ordering::Relaxed);
                }
                self.reply(Reply::Done);
            }
            Request::SaveState => {
                let state = self
                    .instance
                    .as_mut()
                    .and_then(|instance| instance.save_state())
                    .map(|state| BASE64.encode(state));
                self.reply(Reply::State(state));
            }
            Request::Params => {
                let params = self
                    .instance
                    .as_mut()
                    .map(|instance| instance.params())
                    .unwrap_or_default();
                self.reply(Reply::Params(params));
            }
            Request::ParamValues(ids) => {
                let values = self
                    .instance
                    .as_mut()
                    .map(|instance| instance.param_values(&ids))
                    .unwrap_or_default();
                self.reply(Reply::ParamValues(values));
            }
            Request::SetParam { id, value } => {
                if let Some(instance) = &mut self.instance {
                    instance.set_param(id, value);
                }
            }
            Request::OpenEditor { title } => {
                let result = match &mut self.instance {
                    Some(instance) => instance.open_editor(&title),
                    None => Err(PluginError::Editor("the plug-in is not running".into())),
                };
                match result {
                    Ok(()) => self.reply(Reply::Done),
                    Err(error) => self.reply(Reply::Failed(error.to_string())),
                }
            }
            Request::CloseEditor => {
                if let Some(instance) = &mut self.instance {
                    instance.close_editor();
                }
            }
            Request::HideEditor => {
                if let Some(instance) = &mut self.instance {
                    instance.hide_editor();
                }
            }
            Request::Quit => {}
        }
    }

    fn set_instance(&mut self, mut instance: Box<dyn Instance>, _info: &PluginInfo) {
        if self.keyed {
            instance.set_sidechain(true);
        }
        let slot = instance.slot();
        self.shared
            .block()
            .latency
            .store(instance.latency(), Ordering::Relaxed);
        if let Ok(mut current) = self.slot.lock() {
            *current = slot;
        }
        self.instance = Some(instance);
    }

    /// The audio thread: answers Justice's blocks until told to stop.
    fn start_audio(&mut self, on_audio_thread: fn(u32)) {
        if self.audio.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let slot = Arc::clone(&self.slot);
        let rate = self.rate as u32;
        self.audio = std::thread::Builder::new()
            .name("justice:plugin-audio".to_owned())
            .spawn(move || {
                on_audio_thread(rate);
                let block = shared.block();
                let mut events: Vec<PluginEvent> = Vec::with_capacity(MAX_EVENTS);
                // Where Justice's sequence starts; it may already have asked for a block.
                let mut handled = block.response.load(Ordering::Acquire);
                loop {
                    if block.quit.load(Ordering::Acquire) != 0 {
                        break;
                    }
                    let request = block.request.load(Ordering::Acquire);
                    if request == handled {
                        futex_wait(&block.request, handled, Duration::from_millis(200));
                        continue;
                    }
                    let (frames, count, slots, io) = shared.fields();
                    let frames = (*frames as usize).min(INTERNAL_BLOCK_FRAMES);
                    events.clear();
                    for event in &slots[..(*count as usize).min(MAX_EVENTS)] {
                        let pitch = event.pitch.min(127) as u8;
                        events.push(match event.kind {
                            EVENT_NOTE_ON => PluginEvent::NoteOn {
                                frame: event.frame,
                                pitch,
                                velocity: event.velocity.min(127) as u8,
                            },
                            EVENT_NOTE_OFF => PluginEvent::NoteOff {
                                frame: event.frame,
                                pitch,
                            },
                            EVENT_PARAM => PluginEvent::Param {
                                frame: event.frame,
                                id: event.pitch,
                                value: event.value,
                            },
                            EVENT_CONTROL => PluginEvent::Control {
                                frame: event.frame,
                                control: if event.pitch == PITCH_WHEEL {
                                    Control::PitchBend
                                } else {
                                    Control::Cc(pitch)
                                },
                                value: event.value as f32,
                            },
                            _ => PluginEvent::AllNotesOff,
                        });
                    }
                    let transport = *shared.transport();
                    let [left, right] = io;
                    match slot.try_lock() {
                        Ok(slot) => {
                            let io = [&mut left[..frames], &mut right[..frames]];
                            let key = shared.key();
                            if key.given == 0 {
                                slot.process(&transport, &events, io);
                            } else {
                                let [key_l, key_r] = &key.sound;
                                let key = [&key_l[..frames], &key_r[..frames]];
                                slot.process_keyed(&transport, &events, io, key);
                            }
                        }
                        Err(_) => {
                            left.fill(0.0);
                            right.fill(0.0);
                        }
                    }
                    handled = request;
                    block.response.store(request, Ordering::Release);
                    futex_wake(&block.response);
                }
            })
            .ok();
    }

    /// The plug-in's main-thread work, and what Justice should hear of it.
    fn tick(&mut self) {
        let Some(instance) = &mut self.instance else {
            return;
        };
        let seen = instance.tick(Instant::now());
        // Justice reads it from here: a new value moves the other tracks.
        self.shared
            .block()
            .latency
            .store(instance.latency(), Ordering::Relaxed);
        if seen.restart {
            // Its ports or latency changed: start it again here, with its state; Justice's
            // link stays as it is.
            let state = instance.save_state();
            instance.retire();
            self.instance = None;
            if let Some(info) = self.info.clone()
                && let Ok(instance) =
                    crate::start_local(&mut self.libraries, &info, self.rate, state.as_deref())
            {
                self.set_instance(instance, &info);
            }
        }
        let report = InstanceTick {
            restart: false,
            ..seen
        };
        if report != InstanceTick::default() {
            self.event(Event::Tick(report));
        }
        for key in crate::window::take_forwarded_keys() {
            self.event(Event::Key(key));
        }
        let now = Instant::now();
        if seen.dirty || seen.params_changed {
            // Sent at most once a second while it keeps changing.
            let earliest = self.state_sent.map_or(now, |sent| sent + STATE_EVERY);
            self.state_due.get_or_insert(earliest.max(now));
        }
        if self.state_due.is_some_and(|due| now >= due) {
            self.state_due = None;
            self.state_sent = Some(now);
            if let Some(state) = self.instance.as_mut().and_then(|i| i.save_state()) {
                self.event(Event::State(BASE64.encode(state)));
            }
        }
    }

    fn stop(&mut self) {
        let block = self.shared.block();
        block.quit.store(1, Ordering::Release);
        futex_wake(&block.request);
        if let Some(audio) = self.audio.take() {
            let _ = audio.join();
        }
        if let Some(mut instance) = self.instance.take() {
            instance.retire();
        }
    }
}

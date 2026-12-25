//! The objects a VST3 plugin calls back into: the host application, the component handler
//! (edits from the plugin's own editor), memory streams for state, the editor's frame with
//! its run loop, and the event and parameter lists of a block.

use std::cell::{Cell, RefCell, UnsafeCell};
use std::ffi::c_void;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};
use vst3::Steinberg::Linux::{
    FileDescriptor, IEventHandler, IEventHandlerTrait, IRunLoop, IRunLoopTrait, ITimerHandler,
    ITimerHandlerTrait, TimerInterval,
};
use vst3::Steinberg::Vst::{
    Event, IComponentHandler, IComponentHandlerTrait, IEventList, IEventListTrait,
    IHostApplication, IHostApplicationTrait, IParamValueQueue, IParamValueQueueTrait,
    IParameterChanges, IParameterChangesTrait, ParamID, ParamValue, String128,
};
use vst3::Steinberg::{
    IBStream, IBStreamTrait, IPlugFrame, IPlugFrameTrait, IPlugView, TUID, ViewRect, int32, int64,
    kInvalidArgument, kNotImplemented, kResultFalse, kResultOk, tresult,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper};

/// Copies `text` into a VST3 string (UTF-16, zero-terminated, cut to fit).
pub(super) fn write_string128(text: &str, out: &mut String128) {
    let mut units = text
        .encode_utf16()
        .take(out.len() - 1)
        .collect::<Vec<u16>>();
    units.push(0);
    out[..units.len()].copy_from_slice(&units);
}

/// Reads a VST3 string.
pub(super) fn read_string128(text: &String128) -> String {
    let end = text
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end]).trim().to_owned()
}

/// Justice, as the plugin sees its host.
pub(super) struct HostApplication;

impl Class for HostApplication {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApplication {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes a writable String128.
        write_string128("Justice", unsafe { &mut *name });
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        _cid: *mut TUID,
        _iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        // Messages between a plugin's halves (IMessage) are not offered yet: plugins that
        // need them fall back to their own channel, or do without.
        if !obj.is_null() {
            // SAFETY: `obj` is the plugin's out pointer.
            unsafe { *obj = std::ptr::null_mut() };
        }
        kNotImplemented
    }
}

/// What the plugin's controller reported since the last tick.
#[derive(Default)]
pub(super) struct Edits {
    /// Values the plugin's editor set: (id, normalized value).
    pub values: Mutex<Vec<(ParamID, ParamValue)>>,
    /// `restartComponent` flags, or-ed together.
    pub restart: AtomicI32,
    /// Something changed that the project should save.
    pub dirty: AtomicBool,
}

/// Receives edits from the plugin's own editor.
pub(super) struct ComponentHandler {
    pub edits: std::sync::Arc<Edits>,
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if let Ok(mut values) = self.edits.values.lock() {
            values.push((id, value));
        }
        self.edits.dirty.store(true, Ordering::Relaxed);
        kResultOk
    }

    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.edits.restart.fetch_or(flags, Ordering::Relaxed);
        kResultOk
    }
}

/// A stream over bytes in memory, for saving and restoring state.
pub(super) struct MemoryStream {
    data: RefCell<Cursor<Vec<u8>>>,
}

impl Class for MemoryStream {
    type Interfaces = (IBStream,);
}

impl MemoryStream {
    pub fn new(bytes: Vec<u8>) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            data: RefCell::new(Cursor::new(bytes)),
        })
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.data.borrow().get_ref().clone()
    }
}

impl IBStreamTrait for MemoryStream {
    unsafe fn read(&self, buffer: *mut c_void, count: int32, read: *mut int32) -> tresult {
        if buffer.is_null() || count < 0 {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes a buffer of `count` bytes.
        let out = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), count as usize) };
        let done = self.data.borrow_mut().read(out).unwrap_or(0);
        if !read.is_null() {
            // SAFETY: the plugin's out pointer.
            unsafe { *read = done as int32 };
        }
        kResultOk
    }

    unsafe fn write(&self, buffer: *mut c_void, count: int32, written: *mut int32) -> tresult {
        if buffer.is_null() || count < 0 {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes `count` bytes.
        let data = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), count as usize) };
        let done = self.data.borrow_mut().write(data).unwrap_or(0);
        if !written.is_null() {
            // SAFETY: the plugin's out pointer.
            unsafe { *written = done as int32 };
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let to = match mode {
            0 => SeekFrom::Start(pos.max(0) as u64),
            1 => SeekFrom::Current(pos),
            2 => SeekFrom::End(pos),
            _ => return kInvalidArgument,
        };
        let Ok(at) = self.data.borrow_mut().seek(to) else {
            return kResultFalse;
        };
        if !result.is_null() {
            // SAFETY: the plugin's out pointer.
            unsafe { *result = at as int64 };
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin's out pointer.
        unsafe { *pos = self.data.borrow().position() as int64 };
        kResultOk
    }
}

struct Timer {
    handler: ComPtr<ITimerHandler>,
    every: Duration,
    due: Instant,
}

/// The editor's frame: takes the plugin's resize requests, and is its run loop (Linux
/// plugins register their X11 connection and timers here, and Justice calls them back from
/// its UI tick).
pub(super) struct PlugFrame {
    /// A size the plugin asked for, not applied yet.
    pub resize: Cell<Option<(i32, i32)>>,
    /// Each handler, its descriptor, and whether that is a connection to the X server
    /// (decided once, on registering).
    handlers: RefCell<Vec<(ComPtr<IEventHandler>, FileDescriptor, bool)>>,
    timers: RefCell<Vec<Timer>>,
}

impl Class for PlugFrame {
    type Interfaces = (IPlugFrame, IRunLoop);
}

impl PlugFrame {
    pub fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            resize: Cell::new(None),
            handlers: RefCell::new(Vec::new()),
            timers: RefCell::new(Vec::new()),
        })
    }

    /// Calls the handlers whose descriptors are ready or are X connections, and the
    /// timers that are due. Runs only while the editor is open: the view registers its
    /// handlers and they are cleared when it closes.
    pub fn run(&self, now: Instant) {
        // An X connection's handler is called on every run, readable or not. A plug-in
        // reading X through Xlib (JUCE, so Vital) may already hold a click in Xlib's own
        // queue, pulled in during another call, and then the socket stays quiet until some
        // unrelated event arrives: with the pointer still, a preset click in Vital waited
        // up to more than 8 s (median 815 ms); called every run, it lands at the load's
        // length plus about 50 ms, at no measurable CPU cost. Any other descriptor (a pipe
        // or eventfd of the plug-in's own) only when ready: its handler may block reading.
        let handlers: Vec<(ComPtr<IEventHandler>, FileDescriptor, bool)> =
            self.handlers.borrow().clone();
        let watched: Vec<(i32, bool, bool)> = handlers
            .iter()
            .map(|(_, fd, _)| (*fd, true, false))
            .collect();
        let ready: Vec<i32> = crate::ready_fds(&watched).iter().map(|r| r.fd).collect();
        for (handler, fd, x) in &handlers {
            if !*x && !ready.contains(fd) {
                continue;
            }
            // An earlier handler in this run may have unregistered this one.
            let still = self
                .handlers
                .borrow()
                .iter()
                .any(|(registered, ..)| registered.as_ptr() == handler.as_ptr());
            if still {
                // SAFETY: a handler the plugin registered and has not unregistered.
                unsafe { handler.onFDIsSet(*fd) };
            }
        }
        let due: Vec<ComPtr<ITimerHandler>> = {
            let mut timers = self.timers.borrow_mut();
            timers
                .iter_mut()
                .filter(|timer| timer.due <= now)
                .map(|timer| {
                    timer.due = now + timer.every;
                    timer.handler.clone()
                })
                .collect()
        };
        for handler in due {
            // SAFETY: as above.
            unsafe { handler.onTimer() };
        }
    }

    /// Forgets every handler and timer (the editor closed).
    pub fn clear(&self) {
        self.handlers.borrow_mut().clear();
        self.timers.borrow_mut().clear();
    }
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, _view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        if size.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes its new size.
        let rect = unsafe { *size };
        self.resize
            .set(Some((rect.right - rect.left, rect.bottom - rect.top)));
        kResultOk
    }
}

impl IRunLoopTrait for PlugFrame {
    unsafe fn registerEventHandler(
        &self,
        handler: *mut IEventHandler,
        fd: FileDescriptor,
    ) -> tresult {
        // SAFETY: a live handler from the plugin; `from_raw` would take its reference, so
        // take one of our own.
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else {
            return kInvalidArgument;
        };
        let x = is_x_connection(fd);
        if crate::param_log() {
            eprintln!("param-log vst3: event handler on fd {fd}, X connection {x}");
        }
        self.handlers
            .borrow_mut()
            .push((handler.to_com_ptr(), fd, x));
        kResultOk
    }

    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        self.handlers
            .borrow_mut()
            .retain(|(registered, ..)| registered.as_ptr() != handler);
        kResultOk
    }

    unsafe fn registerTimer(&self, handler: *mut ITimerHandler, every: TimerInterval) -> tresult {
        // SAFETY: as in `registerEventHandler`.
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else {
            return kInvalidArgument;
        };
        let every = Duration::from_millis(every.max(1));
        self.timers.borrow_mut().push(Timer {
            handler: handler.to_com_ptr(),
            every,
            due: Instant::now() + every,
        });
        kResultOk
    }

    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        self.timers
            .borrow_mut()
            .retain(|timer| timer.handler.as_ptr() != handler);
        kResultOk
    }
}

/// Whether `fd` is a socket connected to a local X server: its peer is a Unix socket
/// whose path (or abstract name) contains ".X11-unix/X". A TCP display is not counted.
fn is_x_connection(fd: i32) -> bool {
    // SAFETY: a zeroed sockaddr_un is valid; getpeername writes at most `len` bytes.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    // SAFETY: as above; a descriptor that is not a socket just fails.
    let got = unsafe { libc::getpeername(fd, std::ptr::addr_of_mut!(addr).cast(), &raw mut len) };
    if got != 0 || i32::from(addr.sun_family) != libc::AF_UNIX {
        return false;
    }
    let offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
    let used = (len as usize)
        .saturating_sub(offset)
        .min(addr.sun_path.len());
    let path: Vec<u8> = addr.sun_path[..used].iter().map(|c| *c as u8).collect();
    path.windows(11).any(|w| w == b".X11-unix/X")
}

/// Most events in one block.
const MAX_EVENTS: usize = 1_024;

/// A block's note events. Lives with the audio side and is only touched by the thread
/// processing the block.
pub(super) struct EventList {
    events: UnsafeCell<Vec<Event>>,
}

// SAFETY: the list belongs to one processor; only the thread running it reads or writes it
// (the plugin, during `process`, on that same thread).
unsafe impl Send for EventList {}
// SAFETY: as above.
unsafe impl Sync for EventList {}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl EventList {
    pub fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            events: UnsafeCell::new(Vec::with_capacity(MAX_EVENTS)),
        })
    }

    /// The events, to fill before a block. Not while the plugin reads them.
    #[allow(clippy::mut_from_ref)]
    pub fn events(&self) -> &mut Vec<Event> {
        // SAFETY: see the type's docs: one thread, and not during `process`.
        unsafe { &mut *self.events.get() }
    }
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        // SAFETY: see the type's docs.
        unsafe { (*self.events.get()).len() as int32 }
    }

    unsafe fn getEvent(&self, index: int32, out: *mut Event) -> tresult {
        // SAFETY: see the type's docs.
        let events = unsafe { &*self.events.get() };
        match (
            usize::try_from(index).ok().and_then(|i| events.get(i)),
            out.is_null(),
        ) {
            (Some(event), false) => {
                // SAFETY: the plugin's out pointer.
                unsafe { *out = *event };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addEvent(&self, event: *mut Event) -> tresult {
        // Events a plugin sends out (MIDI out) are not used: drop them.
        let _ = event;
        kResultOk
    }
}

/// Most points per parameter per block.
const MAX_POINTS: usize = 64;

/// One parameter's changes in a block.
pub(super) struct ParamQueue {
    id: Cell<ParamID>,
    points: UnsafeCell<Vec<(int32, ParamValue)>>,
}

// SAFETY: as for `EventList`.
unsafe impl Send for ParamQueue {}
// SAFETY: as for `EventList`.
unsafe impl Sync for ParamQueue {}

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }

    unsafe fn getPointCount(&self) -> int32 {
        // SAFETY: see `EventList`.
        unsafe { (*self.points.get()).len() as int32 }
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        // SAFETY: see `EventList`.
        let points = unsafe { &*self.points.get() };
        let Some((at, point)) = usize::try_from(index).ok().and_then(|i| points.get(i)) else {
            return kInvalidArgument;
        };
        // SAFETY: the plugin's out pointers.
        unsafe {
            if !offset.is_null() {
                *offset = *at;
            }
            if !value.is_null() {
                *value = *point;
            }
        }
        kResultOk
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        // SAFETY: see `EventList`.
        let points = unsafe { &mut *self.points.get() };
        if points.len() >= MAX_POINTS {
            return kResultFalse;
        }
        points.push((offset, value));
        if !index.is_null() {
            // SAFETY: the plugin's out pointer.
            unsafe { *index = points.len() as int32 - 1 };
        }
        kResultOk
    }
}

/// Most parameters changed in one block.
const MAX_QUEUES: usize = 128;

/// A block's parameter changes: to the plugin, or from it.
pub(super) struct ParamChanges {
    queues: Vec<ComWrapper<ParamQueue>>,
    used: Cell<usize>,
}

// SAFETY: as for `EventList`.
unsafe impl Send for ParamChanges {}
// SAFETY: as for `EventList`.
unsafe impl Sync for ParamChanges {}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl ParamChanges {
    pub fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            queues: (0..MAX_QUEUES)
                .map(|_| {
                    ComWrapper::new(ParamQueue {
                        id: Cell::new(0),
                        points: UnsafeCell::new(Vec::with_capacity(MAX_POINTS)),
                    })
                })
                .collect(),
            used: Cell::new(0),
        })
    }

    /// Empties it, before a block.
    pub fn clear(&self) {
        for queue in &self.queues[..self.used.get()] {
            // SAFETY: see `EventList`.
            unsafe { (*queue.points.get()).clear() };
        }
        self.used.set(0);
    }

    /// Adds a change at the block's start.
    pub fn add(&self, id: ParamID, value: ParamValue) {
        if let Some(queue) = self.queue(id) {
            // SAFETY: see `EventList`.
            let points = unsafe { &mut *queue.points.get() };
            points.clear();
            points.push((0, value));
        }
    }

    /// Adds a change at `offset` frames into the block, after those already added.
    pub fn add_at(&self, id: ParamID, offset: int32, value: ParamValue) {
        if let Some(queue) = self.queue(id) {
            // SAFETY: see `EventList`.
            let points = unsafe { &mut *queue.points.get() };
            let later = points.last().is_some_and(|last| last.0 < offset);
            if (points.is_empty() || later) && points.len() < MAX_POINTS {
                points.push((offset, value));
            } else if let Some(last) = points.last_mut() {
                *last = (offset, value);
            }
        }
    }

    /// Every change's last value: (id, value).
    pub fn last_values(&self) -> impl Iterator<Item = (ParamID, ParamValue)> + '_ {
        self.queues[..self.used.get()].iter().filter_map(|queue| {
            // SAFETY: see `EventList`.
            let points = unsafe { &*queue.points.get() };
            points.last().map(|(_, value)| (queue.id.get(), *value))
        })
    }

    fn queue(&self, id: ParamID) -> Option<&ComWrapper<ParamQueue>> {
        let used = self.used.get();
        if let Some(index) = self.queues[..used].iter().position(|q| q.id.get() == id) {
            return Some(&self.queues[index]);
        }
        let queue = self.queues.get(used)?;
        queue.id.set(id);
        self.used.set(used + 1);
        Some(queue)
    }

    fn queue_ptr(queue: &ComWrapper<ParamQueue>) -> *mut IParamValueQueue {
        queue
            .as_com_ref::<IParamValueQueue>()
            .map_or(std::ptr::null_mut(), |queue| queue.as_ptr())
    }
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.get() as int32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        usize::try_from(index)
            .ok()
            .filter(|index| *index < self.used.get())
            .map_or(std::ptr::null_mut(), |index| {
                Self::queue_ptr(&self.queues[index])
            })
    }

    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if id.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: the plugin passes the id.
        let id = unsafe { *id };
        let Some(queue) = self.queue(id) else {
            return std::ptr::null_mut();
        };
        if !index.is_null() {
            let position = self.queues[..self.used.get()]
                .iter()
                .position(|q| q.id.get() == id)
                .unwrap_or(0);
            // SAFETY: the plugin's out pointer.
            unsafe { *index = position as int32 };
        }
        Self::queue_ptr(queue)
    }
}

#[cfg(test)]
mod x_tests {
    use super::is_x_connection;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    #[test]
    fn only_a_socket_to_an_x_server_path_counts() {
        let mut fds = [0; 2];
        // SAFETY: two descriptors written into `fds`.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        assert!(!is_x_connection(fds[0]));
        // SAFETY: a plain eventfd.
        let event = unsafe { libc::eventfd(0, 0) };
        assert!(!is_x_connection(event));
        let (a, _b) = UnixStream::pair().expect("socketpair");
        assert!(!is_x_connection(a.as_raw_fd()));
        let dir = std::env::temp_dir().join(format!("justice-x-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".X11-unix")).expect("dir");
        let path = dir.join(".X11-unix/X99");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind");
        let x = UnixStream::connect(&path).expect("connect");
        assert!(is_x_connection(x.as_raw_fd()));
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
        // SAFETY: closing what was opened above.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
            libc::close(event);
        }
    }
}

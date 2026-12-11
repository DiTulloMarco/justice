//! Justice's side of the CLAP host interface: what a plugin can ask its host for.
//!
//! Requests from any thread (a main-thread callback, a resize, a closed editor) set flags in
//! [`Signals`], which the host's main-thread tick reads. Timers and file descriptors are
//! registered on the main thread and served by the same tick.

use clack_extensions::audio_ports::{AudioPortRescanFlags, HostAudioPorts, HostAudioPortsImpl};
use clack_extensions::gui::{GuiSize, HostGui, HostGuiImpl, PluginGui};
use clack_extensions::latency::{HostLatency, HostLatencyImpl};
use clack_extensions::log::{HostLog, HostLogImpl, LogSeverity};
use clack_extensions::note_ports::{
    HostNotePorts, HostNotePortsImpl, NoteDialects, NotePortRescanFlags,
};
use clack_extensions::params::{
    HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags, ParamRescanFlags,
};
use clack_extensions::posix_fd::{FdFlags, HostPosixFd, HostPosixFdImpl, PluginPosixFd};
use clack_extensions::state::{HostState, HostStateImpl};
use clack_extensions::timer::{HostTimer, HostTimerImpl, PluginTimer, TimerId};
use clack_host::prelude::*;
use std::cell::{Cell, RefCell};
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The host type plugins are instantiated with.
pub struct JusticeHost;

impl HostHandlers for JusticeHost {
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;
    type AudioProcessor<'a> = ();

    fn declare_extensions(builder: &mut HostExtensions<'_, Self>, _shared: &Self::Shared<'_>) {
        builder
            .register::<HostLog>()
            .register::<HostGui>()
            .register::<HostTimer>()
            .register::<HostPosixFd>()
            .register::<HostParams>()
            .register::<HostState>()
            .register::<HostLatency>()
            .register::<HostAudioPorts>()
            .register::<HostNotePorts>();
    }
}

/// What a plugin asked for, from any thread, for the main-thread tick to act on.
#[derive(Debug, Default)]
pub struct Signals {
    /// `request_callback`: call the plugin's `on_main_thread`.
    pub callback: AtomicBool,
    /// The plugin's own window closed (floating editors).
    pub gui_closed: AtomicBool,
    /// The plugin asked for its editor to be shown.
    pub gui_show: AtomicBool,
    /// The editor's size the plugin asked for.
    pub gui_resize: Mutex<Option<GuiSize>>,
    /// Its state changed: the project has unsaved changes.
    pub dirty: AtomicBool,
    /// It asked to be restarted (deactivated and activated again).
    pub restart: AtomicBool,
    /// Its parameters changed shape or value outside of processing.
    pub params_changed: AtomicBool,
}

impl Signals {
    /// Takes a flag: whether it was set.
    pub fn take(flag: &AtomicBool) -> bool {
        flag.swap(false, Ordering::AcqRel)
    }
}

/// Data shared by every thread of one plugin instance.
pub struct Shared {
    /// Requests for the main thread.
    pub signals: Arc<Signals>,
    /// The plugin's name, for log lines.
    pub name: String,
}

impl SharedHandler<'_> for Shared {
    fn request_restart(&self) {
        self.signals.restart.store(true, Ordering::Release);
    }

    fn request_process(&self) {
        // Justice processes every plugin continuously.
    }

    fn request_callback(&self) {
        self.signals.callback.store(true, Ordering::Release);
    }
}

/// A timer a plugin registered.
#[derive(Debug)]
pub struct Timer {
    /// Its id.
    pub id: TimerId,
    /// How often it fires.
    pub period: Duration,
    /// When it last fired.
    pub last: Option<Instant>,
}

/// Data only the main thread touches.
pub struct MainThread<'a> {
    _shared: &'a Shared,
    /// Timers, served by [`MainThread::due_timers`].
    pub timers: RefCell<Vec<Timer>>,
    next_timer: Cell<u32>,
    /// File descriptors to watch, with what to watch for.
    pub fds: RefCell<Vec<(RawFd, FdFlags)>>,
    /// The plugin's timer, file-descriptor and editor extensions, once it is initialized.
    pub timer_ext: Cell<Option<PluginTimer>>,
    /// See [`MainThread::timer_ext`].
    pub fd_ext: Cell<Option<PluginPosixFd>>,
    /// See [`MainThread::timer_ext`].
    pub gui_ext: Cell<Option<PluginGui>>,
}

impl<'a> MainThread<'a> {
    /// Main-thread data for a new instance.
    pub fn new(shared: &'a Shared) -> Self {
        Self {
            _shared: shared,
            timers: RefCell::new(Vec::new()),
            next_timer: Cell::new(0),
            fds: RefCell::new(Vec::new()),
            timer_ext: Cell::new(None),
            fd_ext: Cell::new(None),
            gui_ext: Cell::new(None),
        }
    }

    /// The timers due now; marks them fired.
    pub fn due_timers(&self, now: Instant) -> Vec<TimerId> {
        let mut timers = self.timers.borrow_mut();
        timers
            .iter_mut()
            .filter(|timer| {
                timer
                    .last
                    .is_none_or(|last| now.duration_since(last) >= timer.period)
            })
            .map(|timer| {
                timer.last = Some(now);
                timer.id
            })
            .collect()
    }
}

impl<'a> MainThreadHandler<'a> for MainThread<'a> {
    fn initialized(&self, instance: InitializedPluginHandle<'a>) {
        self.timer_ext.set(instance.get_extension());
        self.fd_ext.set(instance.get_extension());
        self.gui_ext.set(instance.get_extension());
    }
}

impl HostLogImpl for Shared {
    fn log(&self, severity: LogSeverity, message: &str) {
        // Plugins log from the audio thread too; only problems are worth the cost.
        if severity >= LogSeverity::Warning {
            eprintln!("[{}] {severity}: {message}", self.name);
        }
    }
}

impl HostGuiImpl for Shared {
    fn resize_hints_changed(&self) {}

    fn request_resize(&self, new_size: GuiSize) -> Result<(), HostError> {
        if let Ok(mut resize) = self.signals.gui_resize.lock() {
            *resize = Some(new_size);
        }
        Ok(())
    }

    fn request_show(&self) -> Result<(), HostError> {
        self.signals.gui_show.store(true, Ordering::Release);
        Ok(())
    }

    fn request_hide(&self) -> Result<(), HostError> {
        Ok(())
    }

    fn closed(&self, _was_destroyed: bool) {
        self.signals.gui_closed.store(true, Ordering::Release);
    }
}

impl HostTimerImpl for MainThread<'_> {
    fn register_timer(&self, period_ms: u32) -> Result<TimerId, HostError> {
        let id = TimerId(self.next_timer.get());
        self.next_timer.set(id.0.wrapping_add(1));
        self.timers.borrow_mut().push(Timer {
            id,
            // Served from a ~60 Hz tick: faster timers cannot be honoured anyway.
            period: Duration::from_millis(u64::from(period_ms.max(10))),
            last: None,
        });
        Ok(id)
    }

    fn unregister_timer(&self, timer_id: TimerId) -> Result<(), HostError> {
        self.timers
            .borrow_mut()
            .retain(|timer| timer.id != timer_id);
        Ok(())
    }
}

impl HostPosixFdImpl for MainThread<'_> {
    fn register_fd(&self, fd: RawFd, flags: FdFlags) -> Result<(), HostError> {
        let mut fds = self.fds.borrow_mut();
        fds.retain(|(existing, _)| *existing != fd);
        fds.push((fd, flags));
        Ok(())
    }

    fn modify_fd(&self, fd: RawFd, flags: FdFlags) -> Result<(), HostError> {
        for (existing, existing_flags) in self.fds.borrow_mut().iter_mut() {
            if *existing == fd {
                *existing_flags = flags;
            }
        }
        Ok(())
    }

    fn unregister_fd(&self, fd: RawFd) -> Result<(), HostError> {
        self.fds
            .borrow_mut()
            .retain(|(existing, _)| *existing != fd);
        Ok(())
    }
}

impl HostParamsImplMainThread for MainThread<'_> {
    fn rescan(&self, _flags: ParamRescanFlags) {
        self._shared
            .signals
            .params_changed
            .store(true, Ordering::Release);
    }

    fn clear(&self, _param_id: ClapId, _flags: ParamClearFlags) {}
}

impl HostParamsImplShared for Shared {
    fn request_flush(&self) {
        // Every plugin is processed continuously, which flushes its parameters.
    }
}

impl HostStateImpl for MainThread<'_> {
    fn mark_dirty(&self) {
        self._shared.signals.dirty.store(true, Ordering::Release);
    }
}

impl HostLatencyImpl for MainThread<'_> {
    fn changed(&self) {
        // Latency compensation is not done yet; restarting picks the new value up.
    }
}

impl HostAudioPortsImpl for MainThread<'_> {
    fn is_rescan_flag_supported(&self, _flag: AudioPortRescanFlags) -> bool {
        false
    }

    fn rescan(&self, _flags: AudioPortRescanFlags) {}
}

impl HostNotePortsImpl for MainThread<'_> {
    fn supported_dialects(&self) -> NoteDialects {
        NoteDialects::CLAP | NoteDialects::MIDI
    }

    fn rescan(&self, _flags: NotePortRescanFlags) {}
}

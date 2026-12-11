//! Keeps one slow audio callback from killing the process.
//!
//! The backend runs the audio thread at real-time priority through rtkit, which requires a
//! limit on real-time CPU time without sleeping (`RLIMIT_RTTIME`). The soft limit is set to one
//! buffer's length, and crossing it sends `SIGXCPU`, whose default action ends the process. So a
//! plug-in that runs long once, rebuilding its engine after a preset loads for example, would
//! take Justice down instead of causing one dropout.
//!
//! This guard handles `SIGXCPU` by dropping the audio thread to normal priority, which stops
//! the clock and lets the slow callback finish. A background thread raises the soft limit to
//! half of rtkit's ceiling, so ordinary long buffers never reach it, and gives the audio thread
//! real-time priority back once it has been demoted.

use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The audio thread's kernel id, or 0 before the first callback.
static AUDIO_TID: AtomicI32 = AtomicI32::new(0);
/// Set by the signal handler, cleared once priority is back.
static DEMOTED: AtomicBool = AtomicBool::new(false);
/// How many times a callback ran long enough to be demoted.
static DEMOTIONS: AtomicUsize = AtomicUsize::new(0);
/// The stream's buffer length and rate, for asking rtkit again.
static FRAMES: AtomicU32 = AtomicU32::new(0);
static RATE: AtomicU32 = AtomicU32::new(0);
/// The audio thread, as rtkit needs it to promote it again.
static THREAD: Mutex<Option<audio_thread_priority::RtPriorityThreadInfo>> = Mutex::new(None);

/// How often the guard checks the limit and whether priority must come back.
const CHECK_EVERY: Duration = Duration::from_millis(250);
/// How long a demoted thread runs at normal priority before it is promoted again.
const COOL_DOWN: Duration = Duration::from_secs(1);

thread_local! {
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Installs the handler and starts the guard, once per process. `frames` and `rate` describe
/// the stream about to start.
#[allow(unsafe_code)]
pub(crate) fn install(frames: u32, rate: u32) {
    FRAMES.store(frames, Ordering::Relaxed);
    RATE.store(rate, Ordering::Relaxed);
    static START: Once = Once::new();
    START.call_once(|| {
        // SAFETY: the handler only makes async-signal-safe calls (atomics and one syscall).
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_sigxcpu as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&raw mut action.sa_mask);
            libc::sigaction(libc::SIGXCPU, &raw const action, std::ptr::null_mut());
        }
        let _ = std::thread::Builder::new()
            .name("justice:rt-guard".to_owned())
            .spawn(guard);
    });
}

/// Called at the start of every callback: remembers the audio thread. A new stream may run on a
/// new thread, so this runs once per thread, not once per process.
#[allow(unsafe_code)]
pub(crate) fn enter() {
    if REGISTERED.with(std::cell::Cell::get) {
        return;
    }
    REGISTERED.with(|registered| registered.set(true));
    // SAFETY: gettid has no preconditions.
    AUDIO_TID.store(unsafe { libc::gettid() }, Ordering::Relaxed);
    if let Ok(info) = audio_thread_priority::get_current_thread_info()
        && let Ok(mut thread) = THREAD.try_lock()
    {
        *thread = Some(info);
    }
}

/// How many callbacks have been demoted since start.
pub fn demotions() -> usize {
    DEMOTIONS.load(Ordering::Relaxed)
}

#[allow(unsafe_code)]
extern "C" fn on_sigxcpu(_signal: libc::c_int) {
    let tid = AUDIO_TID.load(Ordering::Relaxed);
    if tid > 0 {
        let param = libc::sched_param { sched_priority: 0 };
        // rtkit sets SCHED_RESET_ON_FORK, and an unprivileged thread may not clear it: the
        // switch to normal priority fails with EPERM unless it keeps the flag.
        // SAFETY: sched_setscheduler is async-signal-safe; `param` lives across the call.
        unsafe {
            libc::sched_setscheduler(
                tid,
                libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK,
                &raw const param,
            );
        }
        DEMOTED.store(true, Ordering::Relaxed);
        DEMOTIONS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Raises the soft limit when rtkit has just lowered it, and restores priority after a demotion.
fn guard() {
    loop {
        std::thread::sleep(CHECK_EVERY);
        raise_soft_limit();
        if DEMOTED.load(Ordering::Relaxed) {
            std::thread::sleep(COOL_DOWN);
            DEMOTED.store(false, Ordering::Relaxed);
            let info = *THREAD.lock().unwrap_or_else(PoisonError::into_inner);
            let (frames, rate) = (FRAMES.load(Ordering::Relaxed), RATE.load(Ordering::Relaxed));
            if let Some(info) = info
                && let Err(error) =
                    audio_thread_priority::promote_thread_to_real_time(info, frames, rate)
            {
                eprintln!("justice: could not restore audio priority: {error}");
            }
            raise_soft_limit();
        }
    }
}

/// Half of the hard limit, so a long callback is demoted well before the kernel's `SIGKILL`.
#[allow(unsafe_code)]
fn raise_soft_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit to write into.
    if unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &raw mut limit) } != 0
        || limit.rlim_max == libc::RLIM_INFINITY
    {
        return;
    }
    let target = limit.rlim_max / 2;
    if limit.rlim_cur < target {
        limit.rlim_cur = target;
        // SAFETY: as above; the soft limit stays under the hard one.
        unsafe {
            libc::setrlimit(libc::RLIMIT_RTTIME, &raw const limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread that spins at real-time priority past the soft limit gets `SIGXCPU`; with the
    /// guard the process lives and the thread ends up demoted. Skipped where rtkit is missing.
    #[test]
    #[allow(unsafe_code)]
    fn a_long_real_time_spin_is_demoted_not_fatal() {
        install(64, 48_000);
        let spun = std::thread::spawn(|| {
            enter();
            if audio_thread_priority::promote_current_thread_to_real_time(64, 48_000).is_err() {
                return None;
            }
            let start = std::time::Instant::now();
            // Spin past the soft limit, 1.3 ms as promotion sets it or 100 ms once the guard has
            // raised it, and short of the 200 ms hard limit, without sleeping.
            while start.elapsed() < Duration::from_millis(150) {
                std::hint::spin_loop();
            }
            // SAFETY: sched_getscheduler on the calling thread.
            Some(unsafe { libc::sched_getscheduler(0) })
        })
        .join()
        .expect("spinning thread");
        let Some(policy) = spun else {
            eprintln!("rtkit unavailable: skipped");
            return;
        };
        assert!(demotions() >= 1, "the long spin was not caught");
        assert_eq!(
            policy & !libc::SCHED_RESET_ON_FORK,
            libc::SCHED_OTHER,
            "the thread was not demoted"
        );
    }
}

//! Unified async-signal-safe signal disposition and self-pipe wakeup coordinator.
//!
//! All interactive shell signal defaults (`SIGINT`, `SIGQUIT`, `SIGTERM`, and
//! job-control `SIGTSTP`/`SIGTTIN`/`SIGTTOU`), user signal functions (`Trap` vs
//! empty-body `Ignore`), local-tail byte pipelines (`PipelineScope`), and
//! interruptible waits (`WaitScope`) reconcile through a single table so nested
//! scopes and redefinitions never clobber one another's `sigaction` state.

use std::collections::HashMap;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, IntoRawFd, RawFd};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignalAction {
    Default,
    Ignore,
    Trap,
}

static INTERACTIVE_ACTIVE: AtomicBool = AtomicBool::new(false);
static INTERACTIVE_JOB_CONTROL: AtomicBool = AtomicBool::new(false);
static INTERACTIVE_INT: AtomicBool = AtomicBool::new(false);
static SIGINT_TRAPPED: AtomicBool = AtomicBool::new(false);
static USER_IGNORED: AtomicUsize = AtomicUsize::new(0);
static PRE_SHELL_IGNORED: AtomicUsize = AtomicUsize::new(0);
static PIPELINE_DEPTH: AtomicUsize = AtomicUsize::new(0);
static PIPELINE_SIGNAL: AtomicI32 = AtomicI32::new(0);
static PENDING_TRAPS: AtomicUsize = AtomicUsize::new(0);
static WAKE_READ: AtomicI32 = AtomicI32::new(-1);
static WAKE_WRITE: AtomicI32 = AtomicI32::new(-1);

#[derive(Default)]
struct Coordinator {
    original_actions: HashMap<i32, libc::sigaction>,
    user_signals: HashMap<i32, SignalAction>,
    interactive_refs: usize,
    interactive_job_control_refs: usize,
    pipeline_refs: usize,
    sigchld_refs: usize,
    wakeup_refs: usize,
}

static COORDINATOR: Mutex<Option<Coordinator>> = Mutex::new(None);

const MANAGED_SIGNALS: &[i32] = &[
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGALRM,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
    libc::SIGCHLD,
];

const INTERACTIVE_DEFAULT_IGNORES: &[i32] = &[
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
];

pub(super) fn signal_bit(signal: i32) -> usize {
    if signal >= 0 && (signal as u32) < usize::BITS {
        1usize << signal
    } else {
        0
    }
}

fn with_coordinator<T>(f: impl FnOnce(&mut Coordinator) -> T) -> T {
    let mut guard = COORDINATOR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let state = guard.get_or_insert_with(Coordinator::default);
    f(state)
}

extern "C" fn unified_signal_handler(signal: i32) {
    if signal == libc::SIGINT {
        if SIGINT_TRAPPED.load(Ordering::Relaxed) {
            PENDING_TRAPS.fetch_or(signal_bit(libc::SIGINT), Ordering::Relaxed);
        } else {
            if PIPELINE_DEPTH.load(Ordering::Relaxed) > 0 {
                PIPELINE_SIGNAL.store(libc::SIGINT, Ordering::Relaxed);
            }
            if INTERACTIVE_ACTIVE.load(Ordering::Relaxed) {
                INTERACTIVE_INT.store(true, Ordering::Relaxed);
            }
        }
    } else if signal == libc::SIGTSTP {
        if PIPELINE_DEPTH.load(Ordering::Relaxed) > 0 {
            PIPELINE_SIGNAL.store(libc::SIGTSTP, Ordering::Relaxed);
        }
    } else if signal != libc::SIGCHLD {
        PENDING_TRAPS.fetch_or(signal_bit(signal), Ordering::Relaxed);
    }

    let fd = WAKE_WRITE.load(Ordering::Relaxed);
    if fd >= 0 {
        let errno = errno_location();
        let previous = unsafe { *errno };
        unsafe {
            libc::write(fd, b"x".as_ptr().cast(), 1);
            *errno = previous;
        }
    }
}

fn errno_location() -> *mut libc::c_int {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::__error()
    }
    #[cfg(not(target_os = "macos"))]
    unsafe {
        libc::__errno_location()
    }
}

fn sys(result: i32) -> io::Result<i32> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn install_sigaction(signal: i32, handler: libc::sighandler_t) -> io::Result<()> {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler;
    sys(unsafe { libc::sigemptyset(&mut action.sa_mask) })?;
    sys(unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) })?;
    Ok(())
}

fn restore_sigaction(signal: i32, action: &libc::sigaction) -> io::Result<()> {
    sys(unsafe { libc::sigaction(signal, action, std::ptr::null_mut()) })?;
    Ok(())
}

impl Coordinator {
    fn ensure_original(&mut self, signal: i32) -> io::Result<()> {
        if self.original_actions.contains_key(&signal) {
            return Ok(());
        }
        let mut previous = MaybeUninit::uninit();
        sys(unsafe { libc::sigaction(signal, std::ptr::null(), previous.as_mut_ptr()) })?;
        let previous = unsafe { previous.assume_init() };
        if previous.sa_sigaction == libc::SIG_IGN {
            PRE_SHELL_IGNORED.fetch_or(signal_bit(signal), Ordering::Relaxed);
        }
        self.original_actions.insert(signal, previous);
        Ok(())
    }

    fn acquire_wakeup(&mut self) -> io::Result<()> {
        if self.wakeup_refs == 0 {
            let (read, write) = crate::unix::pipe_cloexec()?;
            crate::unix::set_nonblocking(read.as_raw_fd())?;
            crate::unix::set_nonblocking(write.as_raw_fd())?;
            WAKE_READ.store(read.into_raw_fd(), Ordering::Relaxed);
            WAKE_WRITE.store(write.into_raw_fd(), Ordering::Relaxed);
        }
        self.wakeup_refs += 1;
        Ok(())
    }

    fn release_wakeup(&mut self) {
        self.wakeup_refs = self.wakeup_refs.saturating_sub(1);
        if self.wakeup_refs == 0 {
            close_wakeup_fds();
        }
    }

    fn reconcile_signal(&mut self, signal: i32) -> io::Result<()> {
        let interactive = self.interactive_refs > 0;
        let job_control = interactive && self.interactive_job_control_refs > 0;
        let in_pipeline = self.pipeline_refs > 0;

        let desired = match self.user_signals.get(&signal).copied() {
            Some(SignalAction::Ignore) => Some(libc::SIG_IGN),
            Some(SignalAction::Trap) => Some(unified_signal_handler as *const () as usize),
            Some(SignalAction::Default) | None => match signal {
                libc::SIGINT if interactive || in_pipeline => {
                    Some(unified_signal_handler as *const () as usize)
                }
                libc::SIGQUIT | libc::SIGTERM if interactive => Some(libc::SIG_IGN),
                libc::SIGTSTP if in_pipeline => Some(unified_signal_handler as *const () as usize),
                libc::SIGTSTP | libc::SIGTTIN | libc::SIGTTOU if job_control => Some(libc::SIG_IGN),
                libc::SIGCHLD if in_pipeline || self.sigchld_refs > 0 => {
                    Some(unified_signal_handler as *const () as usize)
                }
                _ => None,
            },
        };

        if let Some(handler) = desired {
            self.ensure_original(signal)?;
            install_sigaction(signal, handler)
        } else if let Some(original) = self.original_actions.get(&signal) {
            restore_sigaction(signal, original)
        } else {
            Ok(())
        }
    }

    fn sync_mode_atomics(&self) {
        let interactive = self.interactive_refs > 0;
        INTERACTIVE_ACTIVE.store(interactive, Ordering::Relaxed);
        INTERACTIVE_JOB_CONTROL.store(
            interactive && self.interactive_job_control_refs > 0,
            Ordering::Relaxed,
        );
        PIPELINE_DEPTH.store(self.pipeline_refs, Ordering::Relaxed);
        let sigint_trapped = self.user_signals.get(&libc::SIGINT) == Some(&SignalAction::Trap);
        SIGINT_TRAPPED.store(sigint_trapped, Ordering::Relaxed);
        let mut ignored = 0usize;
        for (&sig, &action) in &self.user_signals {
            if action == SignalAction::Ignore {
                ignored |= signal_bit(sig);
            }
        }
        USER_IGNORED.store(ignored, Ordering::Relaxed);
    }
}

fn close_wakeup_fds() {
    for descriptor in [&WAKE_READ, &WAKE_WRITE] {
        let fd = descriptor.swap(-1, Ordering::Relaxed);
        if fd >= 0 {
            crate::unix::close_fd(fd);
        }
    }
}

/// Active interactive shell signal guard (`SIGINT` unwind + POSIX interactive
/// defaults for `SIGQUIT`, `SIGTERM`, and job-control stop signals).
pub struct InteractiveGuard {
    active: bool,
    job_control: bool,
}

impl InteractiveGuard {
    pub fn install(job_control: bool) -> io::Result<Self> {
        with_coordinator(|coord| {
            coord.acquire_wakeup()?;
            coord.interactive_refs += 1;
            if job_control {
                coord.interactive_job_control_refs += 1;
            }
            coord.sync_mode_atomics();
            let result = (|| {
                for &sig in &[
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTERM,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                ] {
                    coord.reconcile_signal(sig)?;
                }
                Ok(())
            })();
            if let Err(err) = result {
                coord.interactive_refs -= 1;
                if job_control {
                    coord.interactive_job_control_refs -= 1;
                }
                coord.sync_mode_atomics();
                for &sig in &[
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTERM,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                ] {
                    let _ = coord.reconcile_signal(sig);
                }
                coord.release_wakeup();
                return Err(err);
            }
            Ok(Self {
                active: true,
                job_control,
            })
        })
    }

    /// Disarm this guard in a forked child without touching parent dispositions.
    pub fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for InteractiveGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        with_coordinator(|coord| {
            coord.interactive_refs = coord.interactive_refs.saturating_sub(1);
            if self.job_control {
                coord.interactive_job_control_refs =
                    coord.interactive_job_control_refs.saturating_sub(1);
            }
            coord.sync_mode_atomics();
            if coord.interactive_refs == 0 {
                INTERACTIVE_INT.store(false, Ordering::Relaxed);
            }
            for &sig in &[
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGTERM,
                libc::SIGTSTP,
                libc::SIGTTIN,
                libc::SIGTTOU,
            ] {
                let _ = coord.reconcile_signal(sig);
            }
            coord.release_wakeup();
        });
    }
}

/// Active local-tail byte pipeline signal scope (`SIGINT`/`SIGTSTP`/`SIGCHLD`).
pub struct PipelineScope {
    active: bool,
}

impl PipelineScope {
    pub fn install() -> io::Result<Self> {
        with_coordinator(|coord| {
            coord.acquire_wakeup()?;
            if coord.pipeline_refs == 0 {
                PIPELINE_SIGNAL.store(0, Ordering::Relaxed);
            }
            coord.pipeline_refs += 1;
            coord.sync_mode_atomics();
            let result = (|| {
                for &sig in &[libc::SIGINT, libc::SIGTSTP, libc::SIGCHLD] {
                    coord.reconcile_signal(sig)?;
                }
                Ok(())
            })();
            if let Err(err) = result {
                coord.pipeline_refs -= 1;
                coord.sync_mode_atomics();
                for &sig in &[libc::SIGINT, libc::SIGTSTP, libc::SIGCHLD] {
                    let _ = coord.reconcile_signal(sig);
                }
                coord.release_wakeup();
                return Err(err);
            }
            Ok(Self { active: true })
        })
    }
}

impl Drop for PipelineScope {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        with_coordinator(|coord| {
            coord.pipeline_refs = coord.pipeline_refs.saturating_sub(1);
            coord.sync_mode_atomics();
            if coord.pipeline_refs == 0 {
                PIPELINE_SIGNAL.store(0, Ordering::Relaxed);
            }
            for &sig in &[libc::SIGINT, libc::SIGTSTP, libc::SIGCHLD] {
                let _ = coord.reconcile_signal(sig);
            }
            coord.release_wakeup();
        });
    }
}

/// Active interruptible wait scope ensuring `SIGCHLD` wakes the self-pipe.
pub struct WaitScope {
    active: bool,
}

impl WaitScope {
    pub fn install() -> io::Result<Self> {
        with_coordinator(|coord| {
            coord.acquire_wakeup()?;
            coord.sigchld_refs += 1;
            if let Err(err) = coord.reconcile_signal(libc::SIGCHLD) {
                coord.sigchld_refs -= 1;
                let _ = coord.reconcile_signal(libc::SIGCHLD);
                coord.release_wakeup();
                return Err(err);
            }
            Ok(Self { active: true })
        })
    }
}

impl Drop for WaitScope {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        with_coordinator(|coord| {
            coord.sigchld_refs = coord.sigchld_refs.saturating_sub(1);
            let _ = coord.reconcile_signal(libc::SIGCHLD);
            coord.release_wakeup();
        });
    }
}

pub fn set_user_signal(signal: i32, action: SignalAction) -> io::Result<()> {
    with_coordinator(|coord| {
        match action {
            SignalAction::Default => {
                coord.user_signals.remove(&signal);
            }
            SignalAction::Ignore => {
                coord.user_signals.insert(signal, SignalAction::Ignore);
                PENDING_TRAPS.fetch_and(!signal_bit(signal), Ordering::Relaxed);
                if signal == libc::SIGINT {
                    INTERACTIVE_INT.store(false, Ordering::Relaxed);
                }
            }
            SignalAction::Trap => {
                coord.user_signals.insert(signal, SignalAction::Trap);
                if signal == libc::SIGINT {
                    INTERACTIVE_INT.store(false, Ordering::Relaxed);
                }
            }
        }
        coord.sync_mode_atomics();
        coord.reconcile_signal(signal)
    })
}

pub fn restore_user_signals() {
    with_coordinator(|coord| {
        let signals: Vec<i32> = coord.user_signals.keys().copied().collect();
        coord.user_signals.clear();
        coord.sync_mode_atomics();
        for sig in signals {
            let _ = coord.reconcile_signal(sig);
        }
    });
}

pub fn is_user_ignored(signal: i32) -> bool {
    (USER_IGNORED.load(Ordering::Relaxed) & signal_bit(signal)) != 0
}

pub fn is_sigint_trapped() -> bool {
    SIGINT_TRAPPED.load(Ordering::Relaxed)
}

pub fn child_preserve_ignore_mask() -> usize {
    USER_IGNORED.load(Ordering::Relaxed) | PRE_SHELL_IGNORED.load(Ordering::Relaxed)
}

/// Async-signal-safe signal reset for `CommandExt::pre_exec` when spawning an
/// external command without `Launch::in_child` (e.g. non-editing interactive
/// mode). Resets interactive default ignores and `SIGPIPE` to `SIG_DFL` while
/// preserving user-ignored (`fn sig... {}`) and pre-shell `SIG_IGN` signals.
pub fn reset_exec_signals_in_child(preserve_ignore: usize) {
    for &signal in &[
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTERM,
        libc::SIGTSTP,
        libc::SIGTTIN,
        libc::SIGTTOU,
        libc::SIGPIPE,
    ] {
        if signal != libc::SIGPIPE && (preserve_ignore & signal_bit(signal)) != 0 {
            continue;
        }
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
}

pub fn take_interactive_interrupt() -> bool {
    INTERACTIVE_INT.swap(false, Ordering::Relaxed)
}

pub fn peek_interactive_interrupt() -> bool {
    INTERACTIVE_INT.load(Ordering::Relaxed)
}

pub fn clear_interactive_interrupt() {
    INTERACTIVE_INT.store(false, Ordering::Relaxed);
}

pub fn pipeline_interrupt() -> Option<i32> {
    let signal = PIPELINE_SIGNAL.load(Ordering::Relaxed);
    (signal != 0).then_some(signal)
}

pub fn queue_trap_signal(signal: i32) {
    PENDING_TRAPS.fetch_or(signal_bit(signal), Ordering::Relaxed);
    let fd = WAKE_WRITE.load(Ordering::Relaxed);
    if fd >= 0 {
        let _ = unsafe { libc::write(fd, b"x".as_ptr().cast(), 1) };
    }
}

pub fn has_pending_traps() -> bool {
    PENDING_TRAPS.load(Ordering::Relaxed) != 0
}

pub fn peek_pending_trap() -> Option<i32> {
    let pending = PENDING_TRAPS.load(Ordering::Relaxed);
    (pending != 0).then_some(pending.trailing_zeros() as i32)
}

pub fn take_pending_traps() -> usize {
    PENDING_TRAPS.swap(0, Ordering::Relaxed)
}

pub fn should_interrupt_wait() -> bool {
    pipeline_interrupt().is_some() || peek_interactive_interrupt() || has_pending_traps()
}

pub fn reserve_interrupt_descriptors(fds: &[RawFd], minimum: RawFd) -> io::Result<()> {
    for descriptor in [&WAKE_READ, &WAKE_WRITE] {
        let fd = descriptor.load(Ordering::Relaxed);
        if fd >= 0 && fds.contains(&fd) {
            let copy = crate::unix::dup_above_cloexec(fd, minimum)?
                .ok_or_else(|| io::Error::other("interrupt descriptor became invalid"))?;
            descriptor.store(copy.into_raw_fd(), Ordering::Relaxed);
            crate::unix::close_fd(fd);
        }
    }
    Ok(())
}

fn poll_interrupt_event(input: RawFd, wake_on_traps: bool) -> io::Result<bool> {
    let should_abort = || {
        pipeline_interrupt().is_some()
            || peek_interactive_interrupt()
            || (wake_on_traps && has_pending_traps())
    };
    let wakeup = WAKE_READ.load(Ordering::Relaxed);
    if should_abort() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if wakeup < 0 {
        return Ok(true);
    }
    let mut fds = [
        libc::pollfd {
            fd: wakeup,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: input,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let count = if input >= 0 { 2 } else { 1 };
    match sys(unsafe { libc::poll(fds.as_mut_ptr(), count, -1) }) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
            if should_abort() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            return Ok(false);
        }
        result => {
            result?;
        }
    }
    if fds[0].revents != 0 {
        let mut buffer = [0_u8; 128];
        while unsafe { libc::read(wakeup, buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
    }
    if should_abort() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(input < 0 || fds[1].revents != 0)
}

pub fn wait_for_interruptible_input(fd: RawFd) -> io::Result<()> {
    if WAKE_READ.load(Ordering::Relaxed) >= 0 {
        while !poll_interrupt_event(fd, true)? {}
    } else if should_interrupt_wait() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

pub fn wait_for_interrupt_event() -> io::Result<()> {
    if should_interrupt_wait() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let _ = poll_interrupt_event(-1, true)?;
    if should_interrupt_wait() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

pub(super) fn wait_pipeline_member(pid: i32) -> io::Result<Option<(i32, i32)>> {
    if WAKE_READ.load(Ordering::Relaxed) < 0 {
        return crate::unix::waitpid_once(pid, libc::WUNTRACED);
    }
    if let Some(status) = crate::unix::waitpid_once(pid, libc::WUNTRACED | libc::WNOHANG)? {
        return Ok(Some(status));
    }
    let _ = poll_interrupt_event(-1, false)?;
    Ok(None)
}

/// Reset all shell-owned signal handlers, wakeup pipe descriptors, and atomic
/// state in a freshly forked child process. Preserves explicitly user-ignored
/// (`fn sig... {}`) and pre-shell `SIG_IGN` signals per POSIX XCU 2.11.
pub fn reset_interrupt_in_child() {
    let preserve = child_preserve_ignore_mask();
    INTERACTIVE_ACTIVE.store(false, Ordering::Relaxed);
    INTERACTIVE_JOB_CONTROL.store(false, Ordering::Relaxed);
    INTERACTIVE_INT.store(false, Ordering::Relaxed);
    SIGINT_TRAPPED.store(false, Ordering::Relaxed);
    USER_IGNORED.store(0, Ordering::Relaxed);
    PRE_SHELL_IGNORED.store(0, Ordering::Relaxed);
    PIPELINE_DEPTH.store(0, Ordering::Relaxed);
    PIPELINE_SIGNAL.store(0, Ordering::Relaxed);
    PENDING_TRAPS.store(0, Ordering::Relaxed);
    close_wakeup_fds();

    if let Ok(mut guard) = COORDINATOR.try_lock() {
        *guard = None;
    }

    let handler_addr = unified_signal_handler as *const () as usize;
    for &signal in MANAGED_SIGNALS {
        let mut action = MaybeUninit::uninit();
        if unsafe { libc::sigaction(signal, std::ptr::null(), action.as_mut_ptr()) } == 0 {
            let current = unsafe { action.assume_init() }.sa_sigaction;
            if current == handler_addr
                || (current == libc::SIG_IGN
                    && INTERACTIVE_DEFAULT_IGNORES.contains(&signal)
                    && (preserve & signal_bit(signal)) == 0)
            {
                unsafe { libc::signal(signal, libc::SIG_DFL) };
            }
        }
    }
}

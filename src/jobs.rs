//! Track children and transfer the controlling terminal between foreground jobs.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitOutcome {
    Exited(i32),
    Signaled {
        signal: i32,
        pid: i32,
        core_dump: bool,
    },
    Stopped(i32),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Started {
    Foreground(Vec<WaitOutcome>),
    Background { id: u32, pid: i32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Running,
    Stopped,
    Done,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Stopped => "Stopped",
            Self::Done => "Done",
        }
    }
}

struct Member {
    pid: i32,
    outcome: Option<WaitOutcome>,
}

struct Job {
    pgid: Option<i32>,
    command: String,
    members: Vec<Member>,
    terminal_modes: Option<libc::termios>,
    notified: State,
}

impl Job {
    fn state(&self) -> State {
        if self.members.iter().any(|member| member.outcome.is_none()) {
            return State::Running;
        }
        if self
            .members
            .iter()
            .any(|member| matches!(member.outcome, Some(WaitOutcome::Stopped(_))))
        {
            State::Stopped
        } else {
            State::Done
        }
    }

    fn outcomes(&self) -> Vec<WaitOutcome> {
        self.members
            .iter()
            .filter_map(|member| member.outcome)
            .collect()
    }

    fn display(&self, id: u32) -> String {
        format!("[{id}] {:<7} {}", self.state().label(), self.command)
    }

    fn resume(&mut self) -> io::Result<()> {
        self.signal(libc::SIGCONT)?;
        for member in &mut self.members {
            if matches!(member.outcome, Some(WaitOutcome::Stopped(_))) {
                member.outcome = None;
            }
        }
        self.notified = State::Running;
        Ok(())
    }

    fn signal(&self, signal: i32) -> io::Result<()> {
        if let Some(pgid) = self.pgid {
            return crate::unix::kill_process_group(pgid, signal);
        }
        for member in &self.members {
            if member.outcome.is_none() || matches!(member.outcome, Some(WaitOutcome::Stopped(_))) {
                crate::unix::kill_process(member.pid, signal)?;
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, target: i32, flags: i32) -> io::Result<bool> {
        Ok(self.dispatch_event(crate::unix::waitpid_retry(target, flags)?))
    }

    fn dispatch_event(&mut self, event: Option<(i32, i32)>) -> bool {
        let Some((pid, status)) = event else {
            return false;
        };
        if let Some(member) = self.members.iter_mut().find(|member| member.pid == pid) {
            if libc::WIFEXITED(status) {
                member.outcome = Some(WaitOutcome::Exited(libc::WEXITSTATUS(status)));
            } else if libc::WIFSIGNALED(status) {
                member.outcome = Some(WaitOutcome::Signaled {
                    signal: libc::WTERMSIG(status),
                    pid,
                    core_dump: libc::WCOREDUMP(status),
                });
            } else if libc::WIFSTOPPED(status) {
                member.outcome = Some(WaitOutcome::Stopped(libc::WSTOPSIG(status)));
            } else if libc::WIFCONTINUED(status)
                && matches!(member.outcome, Some(WaitOutcome::Stopped(_)))
            {
                member.outcome = None;
            }
        }
        true
    }

    fn refresh(&mut self) -> io::Result<()> {
        let pids: Vec<_> = self
            .members
            .iter()
            .filter(|member| {
                member.outcome.is_none() || matches!(member.outcome, Some(WaitOutcome::Stopped(_)))
            })
            .map(|member| member.pid)
            .collect();
        for pid in pids {
            self.dispatch(pid, libc::WNOHANG | libc::WUNTRACED | libc::WCONTINUED)?;
        }
        Ok(())
    }

    fn wait_until_stopped_or_done(&mut self) -> io::Result<()> {
        while self.state() == State::Running {
            let target = self.pgid.map_or_else(
                || {
                    self.members
                        .iter()
                        .find(|member| member.outcome.is_none())
                        .unwrap()
                        .pid
                },
                |pgid| -pgid,
            );
            self.dispatch(target, libc::WUNTRACED | libc::WCONTINUED)?;
        }
        Ok(())
    }
}

/// A launch owns its forked children until it is published in the job table.
/// With job control active, children wait on a pipe until every process has
/// joined the group and the parent has assigned foreground terminal ownership.
pub struct Launch {
    grouping: bool,
    pgid: Option<i32>,
    members: Vec<Member>,
    gate_read: Option<OwnedFd>,
    gate_write: Option<OwnedFd>,
}

impl Launch {
    pub fn in_child(&mut self) -> io::Result<()> {
        self.members.clear();
        drop(self.gate_write.take());
        if !self.grouping {
            return Ok(());
        }

        crate::unix::set_process_group(0, self.pgid.unwrap_or(0))?;
        for signal in [
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGTSTP,
            libc::SIGTTIN,
            libc::SIGTTOU,
            libc::SIGPIPE,
        ] {
            if unsafe { libc::signal(signal, libc::SIG_DFL) } == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        if let Some(read) = self.gate_read.take() {
            let mut byte = 0_u8;
            loop {
                let result =
                    unsafe { libc::read(read.as_raw_fd(), (&mut byte as *mut u8).cast(), 1) };
                if result >= 0 {
                    break;
                }
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    pub fn add_child(&mut self, pid: i32) -> io::Result<()> {
        self.members.push(Member { pid, outcome: None });
        if self.grouping {
            let pgid = *self.pgid.get_or_insert(pid);
            crate::unix::set_process_group(pid, pgid)?;
        }
        Ok(())
    }

    fn release(&mut self, command: String) -> Job {
        drop(self.gate_read.take());
        drop(self.gate_write.take());
        Job {
            pgid: self.pgid,
            command,
            members: std::mem::take(&mut self.members),
            terminal_modes: None,
            notified: State::Running,
        }
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        for member in &self.members {
            // The child has not been reaped and the PID still denotes it.
            let _ = crate::unix::kill_process(member.pid, libc::SIGKILL);
        }
        for member in &self.members {
            crate::unix::reap_blocking(member.pid);
        }
    }
}

#[derive(Clone)]
struct Terminal(Rc<RefCell<OwnedFd>>);

impl Terminal {
    fn give_to(&self, pgid: i32) -> io::Result<()> {
        without_sigttou(|| {
            sys(unsafe { libc::tcsetpgrp(self.0.borrow().as_raw_fd(), pgid) }).map(drop)
        })
    }

    fn modes(&self) -> io::Result<libc::termios> {
        let mut modes = MaybeUninit::uninit();
        sys(unsafe { libc::tcgetattr(self.0.borrow().as_raw_fd(), modes.as_mut_ptr()) })?;
        Ok(unsafe { modes.assume_init() })
    }

    fn set_modes(&self, modes: &libc::termios) -> io::Result<()> {
        without_sigttou(|| {
            sys(unsafe { libc::tcsetattr(self.0.borrow().as_raw_fd(), libc::TCSANOW, modes) })
                .map(drop)
        })
    }
}

struct Foreground {
    terminal: Terminal,
    shell_modes: libc::termios,
    previous_group: i32,
    restoring: bool,
}

impl Foreground {
    fn new(terminal: Terminal, pgid: i32) -> io::Result<Self> {
        let shell_modes = terminal.modes()?;
        let previous_group = sys(unsafe { libc::tcgetpgrp(terminal.0.borrow().as_raw_fd()) })?;
        terminal.give_to(pgid)?;
        Ok(Self {
            terminal,
            shell_modes,
            previous_group,
            restoring: true,
        })
    }

    fn restore(mut self) -> io::Result<()> {
        let result = self.restore_terminal();
        if result.is_ok() {
            self.restoring = false;
        }
        result
    }

    fn restore_terminal(&self) -> io::Result<()> {
        self.terminal.give_to(self.previous_group)?;
        self.terminal.set_modes(&self.shell_modes)
    }
}

impl Drop for Foreground {
    fn drop(&mut self) {
        if self.restoring {
            let _ = self.restore_terminal();
        }
    }
}

pub struct Jobs {
    terminal: Option<Terminal>,
    next_id: u32,
    jobs: BTreeMap<u32, Job>,
    current: Option<u32>,
    warned_stopped: bool,
}

impl Jobs {
    pub fn new(tty: Option<RawFd>) -> io::Result<Self> {
        let mut terminal = None;
        if let Some(fd) = tty {
            let foreground_group = unsafe { libc::tcgetpgrp(fd) };
            let shell_group = unsafe { libc::getpgrp() };
            if foreground_group == shell_group {
                let dup = crate::unix::dup_above_cloexec(fd, 3)?
                    .ok_or_else(|| io::Error::other("terminal descriptor became invalid"))?;
                terminal = Some(Terminal(Rc::new(RefCell::new(dup))));
            } else if foreground_group < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ENOTTY) {
                    return Err(error);
                }
            }
        }
        Ok(Self {
            terminal,
            next_id: 1,
            jobs: BTreeMap::new(),
            current: None,
            warned_stopped: false,
        })
    }

    pub fn has_terminal(&self) -> bool {
        self.terminal.is_some()
    }

    pub fn reserve_terminal(&self, fds: &[RawFd], minimum: RawFd) -> io::Result<()> {
        if let Some(terminal) = &self.terminal {
            let mut fd = terminal.0.borrow_mut();
            if fds.contains(&fd.as_raw_fd()) {
                *fd = crate::unix::dup_above_cloexec(fd.as_raw_fd(), minimum)?
                    .ok_or_else(|| io::Error::other("terminal descriptor became invalid"))?;
            }
        }
        Ok(())
    }

    pub fn prepare_launch(&self) -> io::Result<Launch> {
        self.prepare_group_launch(None)
    }

    fn prepare_group_launch(&self, pgid: Option<i32>) -> io::Result<Launch> {
        let (gate_read, gate_write) = if self.terminal.is_some() {
            let (read, write) = crate::unix::pipe_cloexec()?;
            (Some(read), Some(write))
        } else {
            (None, None)
        };
        Ok(Launch {
            grouping: self.terminal.is_some(),
            pgid,
            members: Vec::new(),
            gate_read,
            gate_write,
        })
    }

    pub fn prepare_pipeline(&self) -> io::Result<(Launch, Option<PipelineRelay>)> {
        let relay = self.has_terminal().then(PipelineRelay::start).transpose()?;
        let launch = self.prepare_group_launch(relay.as_ref().map(|relay| relay.pid))?;
        Ok((launch, relay))
    }

    pub fn start_pipeline(
        &self,
        mut launch: Launch,
        relay: Option<PipelineRelay>,
        command: String,
    ) -> io::Result<ForegroundPipeline> {
        let foreground = self.acquire_foreground(launch.pgid)?;
        let upstream = launch.members.len();
        Ok(ForegroundPipeline {
            job: Some(launch.release(command)),
            upstream,
            foreground,
            relay,
        })
    }

    pub fn finish_pipeline(
        &mut self,
        mut pipeline: ForegroundPipeline,
        signal: Option<i32>,
    ) -> io::Result<Vec<WaitOutcome>> {
        if signal == Some(libc::SIGINT) {
            // The parent stage cannot resume. Kill producers that ignored
            // the interrupt before releasing ownership of the pipeline.
            pipeline.terminate();
            return Ok(Vec::new());
        }
        let job = pipeline.job.as_mut().unwrap();
        if signal.is_some() && job.state() == State::Running {
            // The evaluator has unwound, but forked stages can resume via fg.
            let _ = job.signal(libc::SIGSTOP);
        }
        let mut stopping = signal.is_some();
        while let Some(member) = job.members.iter().find(|member| member.outcome.is_none()) {
            match pipeline_interrupt() {
                Some(libc::SIGINT) => {
                    pipeline.terminate();
                    return Ok(Vec::new());
                }
                Some(libc::SIGTSTP) if !stopping => {
                    let _ = job.signal(libc::SIGSTOP);
                    stopping = true;
                }
                _ => {}
            }
            let event = if stopping {
                crate::unix::waitpid_retry(member.pid, libc::WUNTRACED)
            } else {
                wait_pipeline_member(member.pid)
            };
            match event {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => {
                    job.dispatch_event(result?);
                }
            }
        }
        if let Some(foreground) = pipeline.foreground.take() {
            if job.state() == State::Stopped {
                job.terminal_modes = Some(foreground.terminal.modes()?);
            }
            foreground.restore()?;
        }
        let outcomes = job.members[..pipeline.upstream]
            .iter()
            .filter_map(|member| member.outcome)
            .collect();
        let job = pipeline.job.take().unwrap();
        if job.state() == State::Stopped {
            self.insert(job);
        }
        Ok(outcomes)
    }

    pub fn start(
        &mut self,
        mut launch: Launch,
        command: String,
        background: bool,
    ) -> io::Result<Started> {
        let pid = launch
            .members
            .last()
            .ok_or_else(|| io::Error::other("job has no children"))?
            .pid;
        if background {
            let id = self.insert(launch.release(command));
            return Ok(Started::Background { id, pid });
        }

        let foreground = self.acquire_foreground(launch.pgid)?;
        let mut job = launch.release(command);
        let result = Self::finish_foreground(foreground, &mut job);
        if job.state() != State::Done {
            self.insert(job);
        }
        result.map(Started::Foreground)
    }

    fn insert(&mut self, job: Job) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.jobs.insert(id, job);
        self.current = Some(id);
        id
    }

    fn acquire_foreground(&self, pgid: Option<i32>) -> io::Result<Option<Foreground>> {
        self.terminal
            .clone()
            .zip(pgid)
            .map(|(terminal, pgid)| Foreground::new(terminal, pgid))
            .transpose()
    }

    fn finish_foreground(
        foreground: Option<Foreground>,
        job: &mut Job,
    ) -> io::Result<Vec<WaitOutcome>> {
        job.wait_until_stopped_or_done()?;
        if let Some(foreground) = foreground {
            if job.state() == State::Stopped {
                job.terminal_modes = Some(foreground.terminal.modes()?);
            }
            foreground.restore()?;
        }
        Ok(job.outcomes())
    }

    pub fn foreground(&mut self, id: Option<u32>) -> io::Result<Vec<WaitOutcome>> {
        self.refresh()?;
        let id = self.select(id)?;
        let foreground = self.acquire_foreground(self.jobs[&id].pgid)?;
        let job = self.jobs.get_mut(&id).unwrap();
        if job.state() == State::Stopped {
            if let (Some(guard), Some(modes)) = (&foreground, &job.terminal_modes) {
                guard.terminal.set_modes(modes)?;
            }
            job.resume()?;
        }
        if job.state() == State::Running {
            self.current = Some(id);
        }
        let result = Self::finish_foreground(foreground, job);
        if job.state() == State::Done {
            self.jobs.remove(&id);
        }
        result
    }

    pub fn background(&mut self, id: Option<u32>) -> io::Result<String> {
        self.refresh()?;
        let id = self.select(id)?;
        let job = self.jobs.get_mut(&id).unwrap();
        if job.state() == State::Stopped {
            job.resume()?;
        }
        self.current = Some(id);
        Ok(job.display(id))
    }

    fn select(&self, id: Option<u32>) -> io::Result<u32> {
        let is_active = |id: &u32| {
            self.jobs
                .get(id)
                .is_some_and(|job| job.state() != State::Done)
        };
        if let Some(id) = id {
            return is_active(&id)
                .then_some(id)
                .ok_or_else(|| io::Error::other(format!("no active job {id}")));
        }
        self.current
            .filter(is_active)
            .or_else(|| self.jobs.keys().rev().copied().find(is_active))
            .ok_or_else(|| io::Error::other("no active jobs"))
    }

    fn refresh(&mut self) -> io::Result<()> {
        for job in self.jobs.values_mut() {
            job.refresh()?;
        }
        Ok(())
    }

    pub fn poll(&mut self) -> io::Result<Vec<String>> {
        self.refresh()?;
        let mut notifications = Vec::new();
        for (id, job) in &mut self.jobs {
            let state = job.state();
            if state != job.notified {
                job.notified = state;
                if state != State::Running {
                    notifications.push(job.display(*id));
                }
            }
        }
        Ok(notifications)
    }

    pub fn list(&mut self) -> io::Result<Vec<String>> {
        self.refresh()?;
        Ok(self
            .jobs
            .iter()
            .filter(|(_, job)| job.state() != State::Done)
            .map(|(id, job)| job.display(*id))
            .collect())
    }

    pub fn active_count(&self) -> usize {
        self.jobs
            .values()
            .filter(|job| job.state() != State::Done)
            .count()
    }

    pub fn stopped_count(&self) -> usize {
        self.jobs
            .values()
            .filter(|job| job.state() == State::Stopped)
            .count()
    }

    pub fn wait(&mut self, pid: Option<i32>) -> io::Result<Vec<WaitOutcome>> {
        let ids: Vec<_> = if let Some(pid) = pid {
            vec![
                self.jobs
                    .iter()
                    .find(|(_, job)| job.members.iter().any(|member| member.pid == pid))
                    .map(|(id, _)| *id)
                    .ok_or_else(|| io::Error::other(format!("no child process {pid}")))?,
            ]
        } else {
            self.jobs.keys().copied().collect()
        };
        let mut outcomes = Vec::new();
        for id in ids {
            let job = self.jobs.get_mut(&id).unwrap();
            job.wait_until_stopped_or_done()?;
            outcomes.extend(job.outcomes());
            if job.state() == State::Done {
                self.jobs.remove(&id);
            }
        }
        Ok(outcomes)
    }

    pub fn can_exit(&mut self) -> bool {
        // A child can stop after the editor last polled for notifications.
        // Hang-up reports wait errors when the shell commits to exiting.
        let _ = self.refresh();
        if self.warned_stopped || !self.jobs.values().any(|job| job.state() == State::Stopped) {
            return true;
        }
        self.warned_stopped = true;
        false
    }

    pub fn hang_up(&mut self) -> io::Result<()> {
        self.refresh()?;
        let mut first_error = None;
        for job in self
            .jobs
            .values_mut()
            .filter(|job| job.state() == State::Stopped)
        {
            for signal in [libc::SIGHUP, libc::SIGCONT] {
                if let Err(error) = job.signal(signal)
                    && error.raw_os_error() != Some(libc::ESRCH)
                    && first_error.is_none()
                {
                    first_error = Some(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

pub struct ForegroundPipeline {
    job: Option<Job>,
    upstream: usize,
    foreground: Option<Foreground>,
    relay: Option<PipelineRelay>,
}

impl ForegroundPipeline {
    pub fn reserve_descriptors(&self, fds: &[RawFd], minimum: RawFd) -> io::Result<()> {
        self.relay
            .as_ref()
            .map_or(Ok(()), |relay| relay.reserve_descriptors(fds, minimum))
    }

    pub fn prepare_stage(&self, jobs: &Jobs) -> io::Result<Launch> {
        jobs.prepare_group_launch(self.job.as_ref().unwrap().pgid)
    }

    pub fn wait_stage(&mut self, mut launch: Launch) -> io::Result<Option<WaitOutcome>> {
        let job = self.job.as_mut().unwrap();
        job.members
            .append(&mut launch.release(String::new()).members);
        let child = job.members.last().unwrap().pid;
        loop {
            if let Some(outcome) = job.members.last().unwrap().outcome {
                if !matches!(outcome, WaitOutcome::Stopped(_)) {
                    job.members.pop();
                }
                return Ok(Some(outcome));
            }
            if pipeline_interrupt().is_some() {
                return Ok(None);
            }
            match wait_pipeline_member(child) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => {
                    job.dispatch_event(result?);
                }
            }
        }
    }

    fn terminate(&mut self) {
        if let Some(job) = self.job.take() {
            if job.state() != State::Done {
                let _ = job.signal(libc::SIGKILL);
            }
            for member in job
                .members
                .into_iter()
                .filter(|member| matches!(member.outcome, None | Some(WaitOutcome::Stopped(_))))
            {
                crate::unix::reap_blocking(member.pid);
            }
        }
    }

    /// The inherited copy in a fork does not own the job or terminal.
    pub fn disown_in_child(mut self) {
        self.job.take();
        if let Some(mut foreground) = self.foreground.take() {
            foreground.restoring = false;
        }
        if let Some(mut relay) = self.relay.take() {
            relay.pid = 0;
        }
    }
}

impl Drop for ForegroundPipeline {
    fn drop(&mut self) {
        self.terminate();
        drop(self.foreground.take());
    }
}

// A process in the foreground group keeps it alive even if every producer
// exits before a final external stage joins. It also relays terminal input
// signals to the evaluator while the shell is outside that group.
pub struct PipelineRelay {
    pid: i32,
    lifetime: RefCell<OwnedFd>,
}

static RELAY_PARENT: AtomicI32 = AtomicI32::new(0);
static PIPELINE_SIGNAL: AtomicI32 = AtomicI32::new(0);
static WAKE_READ: AtomicI32 = AtomicI32::new(-1);
static WAKE_WRITE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn relay_signal(signal: i32) {
    unsafe { libc::kill(RELAY_PARENT.load(Ordering::Relaxed), signal) };
}

extern "C" fn interrupt_pipeline(signal: i32) {
    if signal != libc::SIGCHLD {
        PIPELINE_SIGNAL.store(signal, Ordering::Relaxed);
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

fn close_pipeline_wakeup() {
    for descriptor in [&WAKE_READ, &WAKE_WRITE] {
        let fd = descriptor.swap(-1, Ordering::Relaxed);
        if fd >= 0 {
            unsafe { libc::close(fd) };
        }
    }
}

pub fn reserve_interrupt_descriptors(fds: &[RawFd], minimum: RawFd) -> io::Result<()> {
    for descriptor in [&WAKE_READ, &WAKE_WRITE] {
        let fd = descriptor.load(Ordering::Relaxed);
        if fds.contains(&fd) {
            let copy = crate::unix::dup_above_cloexec(fd, minimum)?
                .ok_or_else(|| io::Error::other("interrupt descriptor became invalid"))?;
            descriptor.store(copy.into_raw_fd(), Ordering::Relaxed);
            unsafe { libc::close(fd) };
        }
    }
    Ok(())
}

pub fn wait_for_pipeline_input(fd: RawFd) -> io::Result<()> {
    if WAKE_READ.load(Ordering::Relaxed) >= 0 {
        while !wait_for_pipeline_event(fd)? {}
    }
    Ok(())
}

fn wait_for_pipeline_event(input: RawFd) -> io::Result<bool> {
    let wakeup = WAKE_READ.load(Ordering::Relaxed);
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
    if pipeline_interrupt().is_some() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    match sys(unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) }) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(false),
        result => {
            result?;
        }
    }
    if fds[0].revents != 0 {
        let mut buffer = [0_u8; 128];
        unsafe { libc::read(wakeup, buffer.as_mut_ptr().cast(), buffer.len()) };
    }
    Ok(fds[1].revents != 0)
}

fn wait_pipeline_member(pid: i32) -> io::Result<Option<(i32, i32)>> {
    if WAKE_READ.load(Ordering::Relaxed) < 0 {
        return crate::unix::waitpid_once(pid, libc::WUNTRACED);
    }
    if let Some(status) = crate::unix::waitpid_once(pid, libc::WUNTRACED | libc::WNOHANG)? {
        return Ok(Some(status));
    }
    wait_for_pipeline_event(-1)?;
    Ok(None)
}

pub fn pipeline_interrupt() -> Option<i32> {
    let signal = PIPELINE_SIGNAL.load(Ordering::Relaxed);
    (signal != 0).then_some(signal)
}

pub fn reset_pipeline_interrupt_in_child() {
    PIPELINE_SIGNAL.store(0, Ordering::Relaxed);
    close_pipeline_wakeup();
    // A surrounding pipeline's local-evaluator handler is shell-only.
    for signal in [libc::SIGINT, libc::SIGTSTP, libc::SIGCHLD] {
        let mut action = MaybeUninit::uninit();
        if unsafe { libc::sigaction(signal, std::ptr::null(), action.as_mut_ptr()) } == 0
            && unsafe { action.assume_init() }.sa_sigaction
                == interrupt_pipeline as *const () as usize
        {
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

pub struct PipelineInterrupt {
    actions: Vec<(i32, libc::sigaction)>,
}

impl PipelineInterrupt {
    pub fn install(trap_int: bool) -> io::Result<Self> {
        PIPELINE_SIGNAL.store(0, Ordering::Relaxed);
        let mut guard = Self {
            actions: Vec::new(),
        };
        let (read, write) = crate::unix::pipe_cloexec()?;
        for fd in [&read, &write] {
            crate::unix::set_nonblocking(fd.as_raw_fd())?;
        }
        WAKE_READ.store(read.into_raw_fd(), Ordering::Relaxed);
        WAKE_WRITE.store(write.into_raw_fd(), Ordering::Relaxed);
        for signal in [libc::SIGINT, libc::SIGTSTP, libc::SIGCHLD] {
            if signal != libc::SIGINT || !trap_int {
                let action = handle_signal(signal, interrupt_pipeline)?;
                guard.actions.push((signal, action));
            }
        }
        Ok(guard)
    }
}

impl Drop for PipelineInterrupt {
    fn drop(&mut self) {
        for (signal, action) in &self.actions {
            unsafe { libc::sigaction(*signal, action, std::ptr::null_mut()) };
        }
        close_pipeline_wakeup();
        PIPELINE_SIGNAL.store(0, Ordering::Relaxed);
    }
}

impl PipelineRelay {
    pub fn reserve_descriptors(&self, fds: &[RawFd], minimum: RawFd) -> io::Result<()> {
        let mut fd = self.lifetime.borrow_mut();
        if fds.contains(&fd.as_raw_fd()) {
            *fd = crate::unix::dup_above_cloexec(fd.as_raw_fd(), minimum)?
                .ok_or_else(|| io::Error::other("pipeline relay descriptor became invalid"))?;
        }
        Ok(())
    }

    pub fn disown_in_child(mut self) {
        self.pid = 0;
    }

    fn start() -> io::Result<Self> {
        let parent = unsafe { libc::getpid() };
        let (ready, notify) = crate::unix::pipe_cloexec()?;
        let (lifetime, keepalive) = crate::unix::pipe_cloexec()?;
        // SAFETY: `rcrs` runs shell evaluation strictly single-threaded in the
        // standalone CLI (with `--lsp` separated before any `Shell` exists),
        // and the relay child runs only async-signal-safe setup and exits via
        // `crate::unix::run_in_child`.
        let pid = match unsafe { crate::unix::fork_single_threaded() }? {
            crate::unix::ForkResult::Child => crate::unix::run_in_child(|| {
                drop(ready);
                drop(keepalive);
                reset_pipeline_interrupt_in_child();
                RELAY_PARENT.store(parent, Ordering::Relaxed);
                if crate::unix::set_process_group(0, 0).is_err()
                    || handle_signal(libc::SIGINT, relay_signal).is_err()
                    || handle_signal(libc::SIGTSTP, relay_signal).is_err()
                    || unsafe { libc::write(notify.as_raw_fd(), b"x".as_ptr().cast(), 1) } != 1
                {
                    return 125;
                }
                drop(notify);
                let mut byte = 0_u8;
                loop {
                    let result = unsafe {
                        libc::read(lifetime.as_raw_fd(), (&mut byte as *mut u8).cast(), 1)
                    };
                    if result >= 0
                        || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                    {
                        return 0;
                    }
                }
            }),
            crate::unix::ForkResult::Parent(pid) => pid,
        };
        drop(lifetime);
        let relay = Self {
            pid,
            lifetime: RefCell::new(keepalive),
        };
        drop(notify);
        let mut byte = 0_u8;
        loop {
            let count = unsafe { libc::read(ready.as_raw_fd(), (&mut byte as *mut u8).cast(), 1) };
            if count == 1 {
                return Ok(relay);
            }
            if count == 0 {
                return Err(io::Error::other("pipeline signal relay failed to start"));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

impl Drop for PipelineRelay {
    fn drop(&mut self) {
        if self.pid != 0 {
            let _ = crate::unix::kill_process(self.pid, libc::SIGKILL);
            crate::unix::reap_blocking(self.pid);
        }
    }
}

fn handle_signal(signal: i32, handler: extern "C" fn(i32)) -> io::Result<libc::sigaction> {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    let mut previous = MaybeUninit::uninit();
    action.sa_sigaction = handler as *const () as _;
    sys(unsafe { libc::sigemptyset(&mut action.sa_mask) })?;
    sys(unsafe { libc::sigaction(signal, &action, previous.as_mut_ptr()) })?;
    Ok(unsafe { previous.assume_init() })
}

fn without_sigttou<T>(operation: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mut block = MaybeUninit::uninit();
    let mut original = MaybeUninit::uninit();
    let block = unsafe {
        sys(libc::sigemptyset(block.as_mut_ptr()))?;
        sys(libc::sigaddset(block.as_mut_ptr(), libc::SIGTTOU))?;
        block.assume_init()
    };
    // pthread_sigmask reports errors directly, unlike most libc calls.
    let error = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &block, original.as_mut_ptr()) };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error));
    }
    let result = operation();
    let error = unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, original.as_ptr(), std::ptr::null_mut())
    };
    result.and_then(|value| {
        if error == 0 {
            Ok(value)
        } else {
            Err(io::Error::from_raw_os_error(error))
        }
    })
}

fn sys(result: i32) -> io::Result<i32> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

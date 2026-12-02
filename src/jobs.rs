//! Track children and transfer the controlling terminal between foreground jobs.
use std::collections::BTreeMap;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitOutcome {
    Exited(i32),
    Signaled(i32),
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
            return sys(unsafe { libc::kill(-pgid, signal) }).map(drop);
        }
        for member in &self.members {
            if member.outcome.is_none() || matches!(member.outcome, Some(WaitOutcome::Stopped(_))) {
                sys(unsafe { libc::kill(member.pid, signal) })?;
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, target: i32, flags: i32) -> io::Result<bool> {
        let Some((pid, status)) = wait_event(target, flags)? else {
            return Ok(false);
        };
        if let Some(member) = self.members.iter_mut().find(|member| member.pid == pid) {
            if libc::WIFEXITED(status) {
                member.outcome = Some(WaitOutcome::Exited(libc::WEXITSTATUS(status)));
            } else if libc::WIFSIGNALED(status) {
                member.outcome = Some(WaitOutcome::Signaled(libc::WTERMSIG(status)));
            } else if libc::WIFSTOPPED(status) {
                member.outcome = Some(WaitOutcome::Stopped(libc::WSTOPSIG(status)));
            } else if libc::WIFCONTINUED(status)
                && matches!(member.outcome, Some(WaitOutcome::Stopped(_)))
            {
                member.outcome = None;
            }
        }
        Ok(true)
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

        sys(unsafe { libc::setpgid(0, self.pgid.unwrap_or(0)) })?;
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
            sys(unsafe { libc::setpgid(pid, pgid) })?;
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
            unsafe { libc::kill(member.pid, libc::SIGKILL) };
        }
        for member in &self.members {
            let _ = wait_event(member.pid, 0);
        }
    }
}

#[derive(Clone, Copy)]
struct Terminal {
    fd: RawFd,
    shell_group: i32,
}

impl Terminal {
    fn give_to(self, pgid: i32) -> io::Result<()> {
        without_sigttou(|| sys(unsafe { libc::tcsetpgrp(self.fd, pgid) }).map(drop))
    }

    fn modes(self) -> io::Result<libc::termios> {
        let mut modes = MaybeUninit::uninit();
        sys(unsafe { libc::tcgetattr(self.fd, modes.as_mut_ptr()) })?;
        Ok(unsafe { modes.assume_init() })
    }

    fn set_modes(self, modes: &libc::termios) -> io::Result<()> {
        without_sigttou(|| sys(unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, modes) }).map(drop))
    }
}

struct Foreground {
    terminal: Terminal,
    shell_modes: libc::termios,
    restoring: bool,
}

impl Foreground {
    fn new(terminal: Terminal, pgid: i32) -> io::Result<Self> {
        let shell_modes = terminal.modes()?;
        terminal.give_to(pgid)?;
        Ok(Self {
            terminal,
            shell_modes,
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
        self.terminal.give_to(self.terminal.shell_group)?;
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
                terminal = Some(Terminal { fd, shell_group });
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

    pub fn prepare_launch(&self) -> io::Result<Launch> {
        let (gate_read, gate_write) = if self.terminal.is_some() {
            let mut fds = [0; 2];
            sys(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
            let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
            let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
            for fd in [&read, &write] {
                sys(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })?;
            }
            (Some(read), Some(write))
        } else {
            (None, None)
        };
        Ok(Launch {
            grouping: self.terminal.is_some(),
            pgid: None,
            members: Vec::new(),
            gate_read,
            gate_write,
        })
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

fn wait_event(target: i32, flags: i32) -> io::Result<Option<(i32, i32)>> {
    loop {
        let mut status = 0;
        let pid = unsafe { libc::waitpid(target, &mut status, flags) };
        match pid {
            0 => return Ok(None),
            positive if positive > 0 => return Ok(Some((pid, status))),
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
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

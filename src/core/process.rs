use std::io;
use std::os::fd::RawFd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Exit(i32),
    Signal {
        signal: i32,
        pid: Option<i32>,
        core_dump: bool,
    },
}

impl Outcome {
    pub fn signal(signal: i32) -> Self {
        Self::Signal {
            signal,
            pid: None,
            core_dump: false,
        }
    }

    pub fn code(self) -> i32 {
        match self {
            Self::Exit(code) => code,
            Self::Signal { signal, .. } => 128 + signal,
        }
    }
}

pub(super) fn wait(pid: i32, nonblocking: bool) -> io::Result<Option<Outcome>> {
    let flags = if nonblocking { libc::WNOHANG } else { 0 };
    loop {
        match crate::unix::waitpid_retry(pid, flags)? {
            None => return Ok(None),
            Some((_, status)) if libc::WIFEXITED(status) => {
                return Ok(Some(Outcome::Exit(libc::WEXITSTATUS(status))));
            }
            Some((_, status)) if libc::WIFSIGNALED(status) => {
                return Ok(Some(Outcome::Signal {
                    signal: libc::WTERMSIG(status),
                    pid: Some(pid),
                    core_dump: libc::WCOREDUMP(status),
                }));
            }
            Some(_) => continue,
        }
    }
}

pub(super) fn wait_interruptible(pid: i32) -> io::Result<Outcome> {
    let _wait = crate::jobs::WaitScope::install()?;
    loop {
        match crate::unix::waitpid_once(pid, libc::WNOHANG) {
            Ok(Some((_, status))) if libc::WIFEXITED(status) => {
                return Ok(Outcome::Exit(libc::WEXITSTATUS(status)));
            }
            Ok(Some((_, status))) if libc::WIFSIGNALED(status) => {
                return Ok(Outcome::Signal {
                    signal: libc::WTERMSIG(status),
                    pid: Some(pid),
                    core_dump: libc::WCOREDUMP(status),
                });
            }
            Ok(Some(_)) => continue,
            Ok(None) => {
                crate::jobs::wait_for_interrupt_event()?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if crate::jobs::should_interrupt_wait() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
            Err(error) => return Err(error),
        }
    }
}

#[derive(Default)]
pub(super) struct Children(std::collections::VecDeque<i32>);

impl Children {
    pub fn add(&mut self, pid: i32) {
        self.0.push_back(pid);
    }

    pub fn wait(mut self) -> io::Result<Vec<Outcome>> {
        let mut outcomes = Vec::with_capacity(self.0.len());
        while let Some(&pid) = self.0.front() {
            outcomes.push(wait(pid, false)?.expect("blocking wait returns an outcome"));
            self.0.pop_front();
        }
        Ok(outcomes)
    }

    pub fn wait_interruptible(&mut self) -> io::Result<Vec<Outcome>> {
        let mut outcomes = Vec::with_capacity(self.0.len());
        while let Some(&pid) = self.0.front() {
            outcomes.push(wait_interruptible(pid)?);
            self.0.pop_front();
        }
        Ok(outcomes)
    }
}

impl Drop for Children {
    fn drop(&mut self) {
        for &pid in &self.0 {
            // Unreaped children keep their PIDs reserved.
            let _ = crate::unix::kill_process(pid, libc::SIGKILL);
        }
        for &pid in &self.0 {
            crate::unix::reap_blocking(pid);
        }
    }
}

pub(crate) fn read_pipeline_input(
    mut reader: impl io::Read,
    fd: RawFd,
    output: &mut Vec<u8>,
    limit: usize,
) -> io::Result<()> {
    let mut buffer = [0; 8192];
    while output.len() < limit {
        let count = buffer.len().min(limit - output.len());
        crate::jobs::wait_for_interruptible_input(fd)?;
        match reader.read(&mut buffer[..count]) {
            Ok(0) => return Ok(()),
            Ok(count) => output.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if crate::jobs::should_interrupt_wait() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

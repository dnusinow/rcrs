use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

fn result(value: i32) -> io::Result<i32> {
    if value < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

pub(super) fn spawn() -> io::Result<i32> {
    result(unsafe { libc::fork() })
}

pub(super) fn channel() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    result(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
    let pair = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    result(unsafe { libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC) })?;
    result(unsafe { libc::fcntl(fds[1], libc::F_SETFD, libc::FD_CLOEXEC) })?;
    Ok(pair)
}

pub(super) fn channel_above(minimum: RawFd) -> io::Result<(OwnedFd, OwnedFd)> {
    let (read, write) = channel()?;
    let relocate = |fd: OwnedFd| {
        if fd.as_raw_fd() < minimum {
            duplicate_above(fd.as_raw_fd(), minimum)?
                .ok_or_else(|| io::Error::other("pipe descriptor became invalid"))
        } else {
            Ok(fd)
        }
    };
    Ok((relocate(read)?, relocate(write)?))
}

pub(super) fn replace(old: RawFd, new: RawFd) -> io::Result<()> {
    if old == new {
        return make_inheritable(new);
    }
    result(unsafe { libc::dup2(old, new) }).map(|_| ())
}

pub(super) fn close_fd(fd: RawFd) {
    unsafe { libc::close(fd) };
}

pub(super) fn make_inheritable(fd: RawFd) -> io::Result<()> {
    set_descriptor_flags(fd, 0)
}

pub(super) fn descriptor_flags(fd: RawFd) -> io::Result<Option<i32>> {
    match result(unsafe { libc::fcntl(fd, libc::F_GETFD) }) {
        Ok(flags) => Ok(Some(flags)),
        Err(err) if err.raw_os_error() == Some(libc::EBADF) => Ok(None),
        Err(err) => Err(err),
    }
}

pub(super) fn set_descriptor_flags(fd: RawFd, flags: i32) -> io::Result<()> {
    result(unsafe { libc::fcntl(fd, libc::F_SETFD, flags) }).map(|_| ())
}

pub(super) fn duplicate_above(fd: RawFd, minimum: RawFd) -> io::Result<Option<OwnedFd>> {
    match result(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, minimum) }) {
        Ok(dup) => Ok(Some(unsafe { OwnedFd::from_raw_fd(dup) })),
        Err(err) if err.raw_os_error() == Some(libc::EBADF) => Ok(None),
        Err(err) => Err(err),
    }
}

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
    loop {
        let mut status = 0;
        match result(unsafe {
            libc::waitpid(
                pid,
                &mut status,
                if nonblocking { libc::WNOHANG } else { 0 },
            )
        }) {
            Ok(0) => return Ok(None),
            Ok(_) if libc::WIFEXITED(status) => {
                return Ok(Some(Outcome::Exit(libc::WEXITSTATUS(status))));
            }
            Ok(_) if libc::WIFSIGNALED(status) => {
                return Ok(Some(Outcome::Signal {
                    signal: libc::WTERMSIG(status),
                    pid: Some(pid),
                    core_dump: libc::WCOREDUMP(status),
                }));
            }
            Ok(_) => continue,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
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
}

impl Drop for Children {
    fn drop(&mut self) {
        for &pid in &self.0 {
            // Unreaped children keep their PIDs reserved.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        for &pid in &self.0 {
            let _ = wait(pid, false);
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
        crate::jobs::wait_for_pipeline_input(fd)?;
        match reader.read(&mut buffer[..count]) {
            Ok(0) => return Ok(()),
            Ok(count) => output.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(super) fn child_exit(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}

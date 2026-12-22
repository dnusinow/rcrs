use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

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
    Signal(i32),
}

impl Outcome {
    pub fn code(self) -> i32 {
        match self {
            Self::Exit(code) => code,
            Self::Signal(signal) => 128 + signal,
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
                return Ok(Some(Outcome::Signal(libc::WTERMSIG(status))));
            }
            Ok(_) => continue,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

pub(super) fn child_exit(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: usize = 128 * 1024;

pub(super) struct Capture {
    pub(super) status: ExitStatus,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
}

struct Running(Child, bool);

impl Drop for Running {
    fn drop(&mut self) {
        if !self.1 {
            // The unreaped group leader keeps the process ID from being reused.
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }
}

fn nonblocking(fd: RawFd) -> io::Result<()> {
    // The caller holds the pipe endpoint while its status flags are updated.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn drain<R: Read>(pipe: &mut Option<R>, buffer: &mut Vec<u8>) -> io::Result<()> {
    if let Some(stream) = pipe {
        let mut chunk = [0; 8192];
        match stream.read(&mut chunk) {
            Ok(0) => *pipe = None,
            Ok(size) if buffer.len() + size <= OUTPUT_LIMIT => {
                buffer.extend_from_slice(&chunk[..size])
            }
            Ok(_) => {
                return Err(io::Error::other(
                    "process output exceeded the tutorial limit",
                ));
            }
            Err(error) if would_wait(&error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn would_wait(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

pub(super) fn run_process(
    command: &mut Command,
    input: &[u8],
    timeout: Duration,
) -> Result<Capture, String> {
    capture(command, input, timeout).map_err(|error| error.to_string())
}

fn capture(command: &mut Command, mut input: &[u8], timeout: Duration) -> io::Result<Capture> {
    let deadline = Instant::now() + timeout;
    let mut running = Running(
        command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
        false,
    );
    let mut stdin = running.0.stdin.take().filter(|_| !input.is_empty());
    let mut stdout = running.0.stdout.take();
    let mut stderr = running.0.stderr.take();
    for fd in [
        stdin.as_ref().map(AsRawFd::as_raw_fd),
        stdout.as_ref().map(AsRawFd::as_raw_fd),
        stderr.as_ref().map(AsRawFd::as_raw_fd),
    ]
    .into_iter()
    .flatten()
    {
        nonblocking(fd)?;
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "process timed out"));
        }
        if let Some(pipe) = &mut stdin {
            match pipe.write(input) {
                Ok(size) => input = &input[size..],
                Err(error) if would_wait(&error) => {}
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => input = &[],
                Err(error) => return Err(error),
            }
            if input.is_empty() {
                stdin = None;
            }
        }

        drain(&mut stdout, &mut out)?;
        drain(&mut stderr, &mut err)?;
        if stdout.is_none()
            && stderr.is_none()
            && let Some(status) = running.0.try_wait()?
        {
            running.1 = true;
            return Ok(Capture {
                status,
                stdout: out,
                stderr: err,
            });
        }

        let mut descriptors = [
            pollfd(stdin.as_ref(), libc::POLLOUT),
            pollfd(stdout.as_ref(), libc::POLLIN),
            pollfd(stderr.as_ref(), libc::POLLIN),
        ];
        // Descriptors come from live nonblocking endpoints or are marked unused.
        let result = unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, 25) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if !would_wait(&error) {
                return Err(error);
            }
        }
    }
}

fn pollfd(pipe: Option<&impl AsRawFd>, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: pipe.map_or(-1, AsRawFd::as_raw_fd),
        events,
        revents: 0,
    }
}

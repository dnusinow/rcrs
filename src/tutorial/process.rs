use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: usize = 128 * 1024;

pub(super) struct Capture {
    pub(super) status: ExitStatus,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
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
    let mut child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut guard = rcrs::unix::ProcessGroupGuard::new(child.id() as rcrs::unix::Pid);
    let mut stdin = child.stdin.take().filter(|_| !input.is_empty());
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    for fd in [
        stdin.as_ref().map(AsRawFd::as_raw_fd),
        stdout.as_ref().map(AsRawFd::as_raw_fd),
        stderr.as_ref().map(AsRawFd::as_raw_fd),
    ]
    .into_iter()
    .flatten()
    {
        rcrs::unix::set_nonblocking(fd)?;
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
            && let Some(status) = child.try_wait()?
        {
            guard.disarm();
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

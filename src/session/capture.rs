mod wire;

use rcrs::core::{Argument, PinnedFunction, Shell};
use rcrs::data::Value;
use rcrs::themes::FunctionRequest;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

pub fn run_foreground(shell: &mut Shell, name: &str, context: Value) -> io::Result<Option<Value>> {
    let Some(file) = shell.run_foreground_callback(name.into(), |shell, output| {
        let result = shell
            .run_function_value(name.as_bytes(), vec![Argument::Value(context)])
            .map_err(|error| error.to_string());
        wire::write_reply(output, result)
    })?
    else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take((wire::OUTPUT_LIMIT + 5) as u64)
        .read_to_end(&mut bytes)?;
    wire::decode_reply(&bytes).map(Some)
}

const DEADLINE: Duration = Duration::from_millis(500);

pub struct Capture {
    worker: Option<libc::pid_t>,
    read: File,
    output: Vec<u8>,
    deadline: Instant,
    eof: bool,
    framed: bool,
}

impl Capture {
    pub fn start(
        shell: &mut Shell,
        request: &FunctionRequest,
        status: i32,
        status_words: &[OsString],
    ) -> io::Result<Self> {
        Self::spawn(shell, status, status_words, false, |shell, write| {
            drop(write);
            let code = shell
                .run_function(request.name.as_bytes(), &request.args)
                .ok()
                .flatten()
                .unwrap_or(1);
            let _ = io::stdout().flush();
            code
        })
    }

    pub fn start_command(
        shell: &mut Shell,
        mut command: Command,
        status: i32,
        status_words: &[OsString],
    ) -> io::Result<Self> {
        Self::spawn(shell, status, status_words, false, |_, write| {
            drop(write);
            let _ = command.exec();
            127
        })
    }

    pub fn start_prompt(
        shell: &mut Shell,
        request: &FunctionRequest,
        status: i32,
        status_words: &[OsString],
        context: Value,
    ) -> io::Result<Self> {
        Self::spawn(shell, status, status_words, true, |shell, write| {
            let mut args: Vec<_> = request.args.iter().cloned().map(Argument::Word).collect();
            args.push(Argument::Value(context));
            let result = shell
                .run_function_value(request.name.as_bytes(), args)
                .map_err(|error| error.to_string());
            i32::from(wire::write_reply(File::from(write), result).is_err())
        })
    }

    pub fn start_menu(
        shell: &mut Shell,
        function: &PinnedFunction,
        name: &str,
        status_words: &[OsString],
        context: Value,
    ) -> io::Result<Self> {
        let mut capture =
            Self::spawn(shell, shell.status(), status_words, true, |shell, write| {
                let result = shell
                    .run_pinned_function(function, name.as_bytes(), vec![Argument::Value(context)])
                    .map_err(|error| error.to_string());
                i32::from(wire::write_reply(File::from(write), result).is_err())
            })?;
        capture.deadline = Instant::now() + Duration::from_millis(100);
        Ok(capture)
    }

    pub fn poll_prompt(&mut self) -> Option<io::Result<Value>> {
        self.poll().map(|reply| wire::decode_reply(&reply?))
    }

    fn spawn(
        shell: &mut Shell,
        status: i32,
        status_words: &[OsString],
        framed: bool,
        evaluate: impl FnOnce(&mut Shell, OwnedFd) -> i32,
    ) -> io::Result<Self> {
        let mut fds = [-1; 2];
        syscall(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
        // pipe() returned two independent descriptors owned by this process.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let read = private_descriptor(read)?;
        let write = private_descriptor(write)?;
        syscall(unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;
        // The shell evaluates callbacks in a forked copy of its evaluator. The
        // interactive event loop and providers keep I/O on the main thread.
        let pid = syscall(unsafe { libc::fork() })?;
        if pid == 0 {
            drop(read);
            if configure_child(&write, framed).is_err() {
                unsafe { libc::_exit(1) };
            }
            shell.detach_interactive();
            shell.restore_status(status, status_words.to_vec());
            let code = evaluate(shell, write);
            unsafe { libc::_exit(code) };
        }
        drop(write);
        // Both sides attempt group creation so cancellation can start as soon
        // as the parent returns, even if the worker was not scheduled first.
        unsafe { libc::setpgid(pid, pid) };
        Ok(Self {
            worker: Some(pid),
            read: File::from(read),
            output: Vec::new(),
            deadline: Instant::now() + DEADLINE,
            eof: false,
            framed,
        })
    }

    pub fn poll(&mut self) -> Option<io::Result<Vec<u8>>> {
        let Some(worker) = self.worker else {
            return Some(Err(io::Error::other("prompt function already completed")));
        };
        if Instant::now() >= self.deadline {
            self.cancel();
            return Some(Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "prompt function timed out",
            )));
        }
        while !self.eof {
            let mut buffer = [0; 8192];
            match self.read.read(&mut buffer) {
                Ok(0) => self.eof = true,
                Ok(count) => {
                    if let Err(error) = self.append_output(&buffer[..count]) {
                        self.cancel();
                        return Some(Err(error));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.cancel();
                    return Some(Err(error));
                }
            }
        }

        let mut status = 0;
        match syscall(unsafe { libc::waitpid(worker, &mut status, libc::WNOHANG) }) {
            Ok(0) => None,
            Ok(_) => {
                self.worker = None;
                if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
                    Some(Ok(std::mem::take(&mut self.output)))
                } else {
                    Some(Err(io::Error::other("prompt function failed")))
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => None,
            Err(error) => {
                self.worker = None;
                Some(Err(error))
            }
        }
    }

    fn append_output(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.framed {
            wire::validate_length(&self.output, bytes)?;
        } else if self.output.len() + bytes.len() > wire::OUTPUT_LIMIT {
            return Err(wire::output_limit_error());
        }
        self.output.extend_from_slice(bytes);
        Ok(())
    }

    fn cancel(&mut self) {
        if let Some(worker) = self.worker.take() {
            unsafe {
                libc::kill(-worker, libc::SIGKILL);
                while libc::waitpid(worker, std::ptr::null_mut(), 0) < 0
                    && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                {
                }
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn private_descriptor(fd: OwnedFd) -> io::Result<OwnedFd> {
    if fd.as_raw_fd() <= libc::STDERR_FILENO {
        let duplicated = syscall(unsafe {
            libc::fcntl(
                fd.as_raw_fd(),
                libc::F_DUPFD_CLOEXEC,
                libc::STDERR_FILENO + 1,
            )
        })?;
        // F_DUPFD_CLOEXEC returned a fresh descriptor above the standard streams.
        Ok(unsafe { OwnedFd::from_raw_fd(duplicated) })
    } else {
        syscall(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })?;
        Ok(fd)
    }
}

fn configure_child(write: &OwnedFd, framed: bool) -> io::Result<()> {
    syscall(unsafe { libc::setpgid(0, 0) })?;
    let null = private_descriptor(OpenOptions::new().write(true).open("/dev/null")?.into())?;
    let stdout = if framed { &null } else { write };
    syscall(unsafe { libc::dup2(stdout.as_raw_fd(), libc::STDOUT_FILENO) })?;
    syscall(unsafe { libc::dup2(null.as_raw_fd(), libc::STDERR_FILENO) })?;
    unsafe { libc::close(libc::STDIN_FILENO) };
    Ok(())
}

fn syscall(result: i32) -> io::Result<i32> {
    if result >= 0 {
        Ok(result)
    } else {
        Err(io::Error::last_os_error())
    }
}

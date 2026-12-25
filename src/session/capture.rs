mod wire;

use rcrs::core::{Argument, PinnedFunction, Shell};
use rcrs::data::Value;
use rcrs::themes::FunctionRequest;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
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
    worker: rcrs::unix::ProcessGroupGuard,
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
        Self::spawn(shell, shell.status(), status_words, true, |shell, write| {
            let result = shell
                .run_pinned_function(function, name.as_bytes(), vec![Argument::Value(context)])
                .map_err(|error| error.to_string());
            i32::from(wire::write_reply(File::from(write), result).is_err())
        })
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
        let (read, write) = rcrs::unix::pipe_above(libc::STDERR_FILENO + 1)?;
        rcrs::unix::set_nonblocking(read.as_raw_fd())?;
        // The shell evaluates callbacks in a forked copy of its evaluator. The
        // interactive event loop and providers keep I/O on the main thread.
        // SAFETY: `rcrs` runs shell evaluation strictly single-threaded in the
        // standalone CLI (with `--lsp` separated before any `Shell` exists),
        // and the child exits via `rcrs::unix::run_in_child` without unwinding
        // into parent stack frames.
        let pid = match unsafe { rcrs::unix::fork_single_threaded() }? {
            rcrs::unix::ForkResult::Child => rcrs::unix::run_in_child(|| {
                drop(read);
                if configure_child(&write, framed).is_err() {
                    return 1;
                }
                shell.detach_interactive();
                shell.restore_status(status, status_words.to_vec());
                evaluate(shell, write)
            }),
            rcrs::unix::ForkResult::Parent(pid) => pid,
        };
        drop(write);
        // Both sides attempt group creation so cancellation can start as soon
        // as the parent returns, even if the worker was not scheduled first.
        // Ignore EACCES/ESRCH when the child already exec'd or exited.
        let _ = rcrs::unix::set_process_group(pid, pid);
        Ok(Self {
            worker: rcrs::unix::ProcessGroupGuard::new(pid),
            read: File::from(read),
            output: Vec::new(),
            deadline: Instant::now() + DEADLINE,
            eof: false,
            framed,
        })
    }

    pub fn poll(&mut self) -> Option<io::Result<Vec<u8>>> {
        let Some(worker) = self.worker.pid() else {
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

        match rcrs::unix::waitpid_once(worker, libc::WNOHANG) {
            Ok(None) => None,
            Ok(Some((_, status))) => {
                self.worker.disarm();
                if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
                    Some(Ok(std::mem::take(&mut self.output)))
                } else {
                    Some(Err(io::Error::other("prompt function failed")))
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => None,
            Err(error) => {
                self.worker.disarm();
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
        self.worker.kill_and_reap();
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn configure_child(write: &OwnedFd, framed: bool) -> io::Result<()> {
    rcrs::unix::set_process_group(0, 0)?;
    let null = rcrs::unix::relocate_above_cloexec(
        OpenOptions::new().write(true).open("/dev/null")?.into(),
        libc::STDERR_FILENO + 1,
    )?;
    let stdout = if framed { &null } else { write };
    rcrs::unix::replace_fd(stdout.as_raw_fd(), libc::STDOUT_FILENO)?;
    rcrs::unix::replace_fd(null.as_raw_fd(), libc::STDERR_FILENO)?;
    rcrs::unix::close_fd(libc::STDIN_FILENO);
    Ok(())
}

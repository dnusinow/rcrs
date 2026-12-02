use rcrs::core::Shell;
use rcrs::themes::FunctionRequest;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_millis(500);

pub struct Capture {
    worker: Option<libc::pid_t>,
    read: File,
    output: Vec<u8>,
    deadline: Instant,
    eof: bool,
}

impl Capture {
    pub fn start(
        shell: &mut Shell,
        request: &FunctionRequest,
        status: i32,
        status_words: &[std::ffi::OsString],
    ) -> io::Result<Self> {
        let mut fds = [-1; 2];
        syscall(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
        // pipe() returned two independent descriptors owned by this process.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [&read, &write] {
            syscall(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })?;
        }
        syscall(unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;
        // The shell evaluates callbacks in a forked copy of its evaluator. The
        // interactive event loop and providers keep I/O on the main thread.
        let pid = syscall(unsafe { libc::fork() })?;
        if pid == 0 {
            drop(read);
            let setup = unsafe {
                let group = libc::setpgid(0, 0);
                libc::close(libc::STDIN_FILENO);
                let error = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                let output = libc::dup2(write.as_raw_fd(), libc::STDOUT_FILENO);
                let diagnostic = if error >= 0 {
                    if error == libc::STDERR_FILENO {
                        error
                    } else {
                        let result = libc::dup2(error, libc::STDERR_FILENO);
                        libc::close(error);
                        result
                    }
                } else {
                    -1
                };
                group >= 0 && output >= 0 && diagnostic >= 0
            };
            drop(write);
            if !setup {
                unsafe { libc::_exit(1) };
            }
            shell.detach_interactive();
            shell.restore_status(status, status_words.to_vec());
            let code = shell
                .run_function(request.name.as_bytes(), &request.args)
                .ok()
                .flatten()
                .unwrap_or(1);
            let _ = io::stdout().flush();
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
                Ok(count) if self.output.len() + count <= OUTPUT_LIMIT => {
                    self.output.extend_from_slice(&buffer[..count]);
                }
                Ok(_) => {
                    self.cancel();
                    return Some(Err(io::Error::other(
                        "prompt function exceeded its output limit",
                    )));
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

fn syscall(result: i32) -> io::Result<i32> {
    if result >= 0 {
        Ok(result)
    } else {
        Err(io::Error::last_os_error())
    }
}

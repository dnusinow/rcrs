//! Poll completion children from the editor loop without introducing threads
//! into the shell's fork-based evaluator.
use rcrs::completion::cancellable;
use rcrs::editor::CategorizedCompletion;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_millis(500);
// Allow the worker to run its provider cleanup even after a scheduler stall.
// This grace period exceeds the provider exchange's 125 ms deadline.
const REAP_GRACE: Duration = Duration::from_millis(250);
const REPLY_LIMIT: usize = 1024 * 1024;
const MAX_RETIRED: usize = 8;

#[derive(Default)]
pub struct CompletionWorker {
    active: Option<Request>,
    retired: Vec<(libc::pid_t, Instant)>,
}

struct Request {
    pid: libc::pid_t,
    socket: UnixStream,
    reply: Vec<u8>,
    deadline: Instant,
}

impl CompletionWorker {
    pub fn start(
        &mut self,
        complete: impl FnOnce() -> Option<CategorizedCompletion>,
    ) -> io::Result<()> {
        self.cancel();
        self.reap();
        if self.retired.len() >= MAX_RETIRED {
            return Err(io::Error::other("completion workers are still stopping"));
        }

        let (reader, mut writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        // The session runs on one thread. The child never writes to an
        // inherited terminal lock and exits without running shell destructors.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            drop(reader);
            if unsafe { libc::setpgid(0, 0) } < 0 {
                unsafe { libc::_exit(1) };
            }
            let result = cancellable(writer.as_fd(), complete);
            if let Ok(reply) = serde_json::to_vec(&result)
                && reply.len() <= REPLY_LIMIT
            {
                let _ = writer.write_all(&reply);
            }
            unsafe { libc::_exit(0) };
        }
        drop(writer);
        // Isolate the worker from prompt and foreground job signals.
        unsafe { libc::setpgid(pid, pid) };
        self.active = Some(Request {
            pid,
            socket: reader,
            reply: Vec::new(),
            deadline: Instant::now() + TIME_LIMIT,
        });
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Option<CategorizedCompletion>> {
        self.reap();
        let request = self.active.as_mut()?;
        let mut buffer = [0; 8192];
        let completion = loop {
            match request.socket.read(&mut buffer) {
                Ok(0) => break serde_json::from_slice(&request.reply).ok().flatten(),
                Ok(size) if request.reply.len() + size <= REPLY_LIMIT => {
                    request.reply.extend_from_slice(&buffer[..size]);
                }
                Ok(_) => break None,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= request.deadline {
                        break None;
                    }
                    return None;
                }
                Err(_) => break None,
            }
        };
        self.cancel();
        Some(completion)
    }

    pub fn cancel(&mut self) {
        if let Some(request) = self.active.take() {
            // shutdown affects forked duplicates too. The provider wakes up,
            // kills its own subprocess group, and exits through normal cleanup.
            let _ = request.socket.shutdown(Shutdown::Both);
            self.retired
                .push((request.pid, Instant::now() + REAP_GRACE));
        }
    }

    fn reap(&mut self) {
        self.retired.retain(|&(pid, deadline)| {
            if wait(pid, libc::WNOHANG) {
                return false;
            }
            if Instant::now() >= deadline {
                // Cooperative cancellation is normally immediate. Bound the
                // lifetime even if the worker is stuck on a filesystem read.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            true
        });
    }
}

impl Drop for CompletionWorker {
    fn drop(&mut self) {
        self.cancel();
        for &(pid, deadline) in &self.retired {
            while !wait(pid, libc::WNOHANG) {
                if Instant::now() >= deadline {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    wait(pid, 0);
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn wait(pid: libc::pid_t, flags: libc::c_int) -> bool {
    loop {
        // The recorded PID remains reserved until this waiter reaps it.
        let waited = unsafe { libc::waitpid(pid, std::ptr::null_mut(), flags) };
        if waited >= 0 {
            return waited != 0;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_reply_survives_a_late_editor_poll() {
        let mut worker = CompletionWorker::default();
        worker
            .start(|| {
                Some(
                    rcrs::editor::Completion {
                        replace: 0..0,
                        choices: Vec::new(),
                        common: None,
                    }
                    .into(),
                )
            })
            .unwrap();
        let request = worker.active.as_mut().unwrap();
        let mut event = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
        assert_eq!(
            unsafe {
                libc::waitid(
                    libc::P_PID,
                    request.pid as _,
                    event.as_mut_ptr(),
                    libc::WEXITED | libc::WNOWAIT,
                )
            },
            0
        );
        request.deadline = Instant::now() - Duration::from_millis(1);
        assert!(matches!(worker.poll(), Some(Some(_))));
    }
}

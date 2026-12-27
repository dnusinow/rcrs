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
    retired: Vec<(rcrs::unix::Pid, Instant)>,
}

struct Request {
    pid: rcrs::unix::Pid,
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
        // SAFETY: the session runs shell evaluation on a single thread (with
        // `--lsp` separated before any `Shell` exists). The child never writes
        // to an inherited terminal lock and exits via `rcrs::unix::run_in_child`
        // without unwinding into parent stack frames or running shell destructors.
        let pid = match unsafe { rcrs::unix::fork_single_threaded() }? {
            rcrs::unix::ForkResult::Child => rcrs::unix::run_in_child(|| {
                drop(reader);
                rcrs::jobs::reset_interrupt_in_child();
                if rcrs::unix::set_process_group(0, 0).is_err() {
                    return 1;
                }
                let result = cancellable(writer.as_fd(), complete);
                if let Ok(reply) = serde_json::to_vec(&result)
                    && reply.len() <= REPLY_LIMIT
                {
                    let _ = writer.write_all(&reply);
                }
                0
            }),
            rcrs::unix::ForkResult::Parent(pid) => pid,
        };
        drop(writer);
        // Isolate the worker from prompt and foreground job signals.
        let _ = rcrs::unix::set_process_group(pid, pid);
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
            if rcrs::unix::reap_nonblocking(pid) {
                return false;
            }
            if Instant::now() >= deadline {
                // Cooperative cancellation is normally immediate. Bound the
                // lifetime even if the worker is stuck on a filesystem read.
                // Forced escalation terminates the worker and all same-PGID
                // descendants (such as rc subshells/substitutions), while
                // external helpers spawned by `completion/provider.rs` use
                // separate process groups and rely on cooperative
                // `Shutdown::Both` + `ProcessGroupGuard::drop()`.
                let _ = rcrs::unix::kill_process_group(pid, libc::SIGKILL);
            }
            true
        });
    }
}

impl Drop for CompletionWorker {
    fn drop(&mut self) {
        self.cancel();
        for &(pid, deadline) in &self.retired {
            while !rcrs::unix::reap_nonblocking(pid) {
                if Instant::now() >= deadline {
                    // See `reap`: kill the worker's process group (including
                    // same-PGID subshells/substitutions); separate-PGID helpers
                    // in `completion/provider.rs` rely on cooperative shutdown.
                    let _ = rcrs::unix::kill_process_group(pid, libc::SIGKILL);
                    rcrs::unix::reap_blocking(pid);
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::process::{Command, Stdio};

    fn run_isolated(test_name: &str, body: impl FnOnce()) {
        if std::env::var_os("RCRS_ISOLATED_WORKER_TEST").is_none() {
            let full_name = format!("session::completion_worker::tests::{test_name}");
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &full_name, "--test-threads=1", "--nocapture"])
                .env("RCRS_ISOLATED_WORKER_TEST", "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "isolated test {full_name} failed ({:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
            return;
        }
        body();
    }

    #[test]
    fn completed_reply_survives_a_late_editor_poll() {
        run_isolated("completed_reply_survives_a_late_editor_poll", || {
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
        });
    }

    #[test]
    fn forced_escalation_kills_same_group_descendants() {
        run_isolated("forced_escalation_kills_same_group_descendants", || {
            struct KillOnDrop(Option<rcrs::unix::Pid>);
            impl Drop for KillOnDrop {
                fn drop(&mut self) {
                    if let Some(pid) = self.0.take() {
                        let _ = rcrs::unix::kill_process(pid, libc::SIGKILL);
                    }
                }
            }

            let (read_fd, write_fd) = rcrs::unix::pipe_cloexec().unwrap();
            let mut worker = CompletionWorker::default();
            worker
                .start(move || {
                    let mut write = File::from(write_fd);
                    // Spawn without .process_group(0) so the child stays in the
                    // worker's process group, matching an rc subshell/substitution.
                    let grandchild = Command::new("/bin/sh")
                        .args(["-c", "exec sleep 30"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .expect("spawn same-group descendant");
                    let _ = writeln!(write, "{}", grandchild.id());
                    drop(write);
                    loop {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                })
                .unwrap();

            let worker_pid = worker.active.as_ref().unwrap().pid;
            let mut pid_text = String::new();
            File::from(read_fd).read_to_string(&mut pid_text).unwrap();
            let grandchild_pid: rcrs::unix::Pid = pid_text.trim().parse().unwrap();
            let mut cleanup = KillOnDrop(Some(grandchild_pid));

            assert_eq!(unsafe { libc::kill(grandchild_pid, 0) }, 0);

            worker.cancel();
            worker.retired[0].1 = Instant::now() - Duration::from_millis(1);
            worker.reap();
            drop(worker);

            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let worker_dead = unsafe { libc::kill(worker_pid, 0) } == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
                let grandchild_dead = unsafe { libc::kill(grandchild_pid, 0) } == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
                if worker_dead && grandchild_dead {
                    cleanup.0 = None;
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "expected worker ({worker_pid}, dead={worker_dead}) and same-group descendant ({grandchild_pid}, dead={grandchild_dead}) to be dead and reaped"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }
}

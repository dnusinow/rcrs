use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_millis(200);
const OUTPUT_LIMIT: u64 = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitRequest {
    pub cwd: PathBuf,
    pub theme_generation: u64,
    pub prompt_generation: u64,
}

#[derive(Debug)]
pub enum GitPoll {
    Idle,
    Pending,
    Ready(GitRequest, Option<Vec<u8>>),
}

struct Active {
    request: GitRequest,
    child: Child,
    deadline: Instant,
    output: Vec<u8>,
    stdout: Option<ChildStdout>,
}

#[derive(Default)]
pub struct GitWorker {
    active: Option<Active>,
    missing: Option<GitRequest>,
}

impl GitWorker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self, request: GitRequest) {
        self.cancel();
        let deadline = Instant::now() + DEADLINE;
        let child = Command::new("git")
            .args([
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v2",
                "--branch",
                "--untracked-files=no",
                "--ignore-submodules=dirty",
            ])
            .current_dir(&request.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        let Ok(mut child) = child else {
            self.missing = Some(request);
            return;
        };
        let stdout = child.stdout.take().expect("piped stdout");
        let fd = stdout.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        let mut active = Active {
            request,
            child,
            deadline,
            output: Vec::new(),
            stdout: Some(stdout),
        };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            stop(&mut active);
            self.missing = Some(active.request);
            return;
        }
        self.active = Some(active);
    }

    pub fn cancel(&mut self) {
        self.missing = None;
        if let Some(mut active) = self.active.take() {
            stop(&mut active);
        }
    }

    pub fn poll(&mut self) -> GitPoll {
        if let Some(request) = self.missing.take() {
            return GitPoll::Ready(request, None);
        }
        let Some(active) = self.active.as_mut() else {
            return GitPoll::Idle;
        };
        let output = result(active);
        match output {
            Ok(Some(output)) => {
                let active = self.active.take().expect("active result");
                GitPoll::Ready(active.request, output)
            }
            Ok(None) => GitPoll::Pending,
            Err(()) => {
                let mut active = self.active.take().expect("active error");
                stop(&mut active);
                GitPoll::Ready(active.request, None)
            }
        }
    }
}

impl Drop for GitWorker {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn stop(active: &mut Active) {
    let group = active.child.id() as i32;
    // process_group(0) puts the child in a new group with its own PID.
    unsafe {
        libc::kill(-group, libc::SIGKILL);
    }
    let _ = active.child.wait();
}

fn result(active: &mut Active) -> Result<Option<Option<Vec<u8>>>, ()> {
    if Instant::now() >= active.deadline {
        return Err(());
    }
    if let Some(stdout) = &mut active.stdout {
        let mut buffer = [0; 8192];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => {
                    active.stdout = None;
                    break;
                }
                Ok(count) if (active.output.len() + count) as u64 <= OUTPUT_LIMIT => {
                    active.output.extend_from_slice(&buffer[..count]);
                }
                Ok(_) => return Err(()),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(()),
            }
        }
    }
    // Reap only after the pipe closes so cancellation can still signal the group.
    if let Some(status) = active.child.try_wait().map_err(|_| ())? {
        return Ok(Some(if status.success() {
            branch(&active.output)
        } else {
            None
        }));
    }
    Ok(None)
}

fn branch(status: &[u8]) -> Option<Vec<u8>> {
    let mut name = None;
    let mut oid = None;
    let mut dirty = false;
    for line in status.split(|byte| *byte == b'\n') {
        if let Some(value) = line.strip_prefix(b"# branch.head ") {
            name = Some(value);
        } else if let Some(value) = line.strip_prefix(b"# branch.oid ") {
            oid = Some(value);
        } else if matches!(line.first(), Some(b'1' | b'2' | b'u')) {
            dirty = true;
        }
    }
    let name = match name? {
        b"(detached)" => oid?.get(..8)?,
        b"" => return None,
        name => name,
    };
    let mut segment = name.to_vec();
    if dirty {
        segment.push(b'*');
    }
    Some(segment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_branch_and_changes() {
        let cases = [
            (
                b"# branch.oid (initial)\n# branch.head main\n".as_slice(),
                Some(b"main".as_slice()),
            ),
            (
                b"# branch.head main\n1 .M N... 100644 100644 100644 111111 111111 file\n",
                Some(b"main*".as_slice()),
            ),
            (
                b"# branch.oid abcd1234abcd\n# branch.head (detached)\n",
                Some(b"abcd1234".as_slice()),
            ),
            (b"", None),
        ];
        for (input, expected) in cases {
            assert_eq!(branch(input).as_deref(), expected);
        }
    }
}

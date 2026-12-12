use super::{Candidate, Context, Environment, Suffix};
use std::cell::Cell;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_millis(125);

thread_local! {
    static WORKER_PEER: Cell<Option<RawFd>> = const { Cell::new(None) };
}

/// While the worker owns this socket, cancellation closes its peer.
pub fn cancellable<T>(peer: BorrowedFd<'_>, complete: impl FnOnce() -> T) -> T {
    struct RestorePeer<'a> {
        active: &'a Cell<Option<RawFd>>,
        previous: Option<RawFd>,
    }

    impl Drop for RestorePeer<'_> {
        fn drop(&mut self) {
            self.active.set(self.previous);
        }
    }

    WORKER_PEER.with(|active| {
        let _restore = RestorePeer {
            active,
            previous: active.replace(Some(peer.as_raw_fd())),
        };
        complete()
    })
}

pub fn check_cancellation() -> io::Result<()> {
    let closed = WORKER_PEER.with(|active| {
        active.get().is_some_and(|fd| {
            let mut byte = 0u8;
            // No data is sent to the worker. EOF means the editor abandoned
            // this request, even if another fork retained the parent socket.
            unsafe { libc::recv(fd, (&mut byte as *mut u8).cast(), 1, libc::MSG_DONTWAIT) == 0 }
        })
    });
    if closed {
        Err(io::Error::other("completion request canceled"))
    } else {
        Ok(())
    }
}

/// A registered provider is trusted to execute using the user's privileges.
#[derive(Clone, Debug)]
pub enum Provider {
    Executable {
        program: PathBuf,
        arguments: Vec<OsString>,
    },
    Bash {
        shell: PathBuf,
        script: PathBuf,
        function: String,
    },
    Zsh {
        shell: PathBuf,
        script: PathBuf,
        function: String,
    },
}

impl Provider {
    pub fn candidates(
        &self,
        source: &str,
        context: &Context,
        env: &Environment,
    ) -> io::Result<Vec<Candidate>> {
        let words = context
            .command
            .iter()
            .chain(context.arguments.iter())
            .chain(std::iter::once(&context.prefix));
        let (mut command, input) = match self {
            Self::Executable { program, arguments } => {
                let mut command = Command::new(program);
                command.args(arguments);
                let mut fields = vec![
                    "rcrs-completion-v1".to_owned(),
                    source.to_owned(),
                    context.cursor.to_string(),
                    context.replace.start.to_string(),
                    context.replace.end.to_string(),
                    match env.dialect {
                        super::Dialect::Plan9Port => "plan9port",
                        super::Dialect::Rakitzis => "rakitzis",
                    }
                    .to_owned(),
                    context.prefix.clone(),
                ];
                fields.extend(words.cloned());
                let mut input = Vec::new();
                for field in fields {
                    if field.contains('\0') {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "NUL in request",
                        ));
                    }
                    input.extend_from_slice(field.as_bytes());
                    input.push(0);
                }
                (command, input)
            }
            Self::Bash {
                shell,
                script,
                function,
            }
            | Self::Zsh {
                shell,
                script,
                function,
            } => {
                let mut command = Command::new(shell);
                match self {
                    Self::Bash { .. } => {
                        command
                            .args(["--noprofile", "--norc"])
                            .env_remove("BASH_ENV");
                    }
                    _ => {
                        command.arg("-f");
                    }
                }
                let bridge = if matches!(self, Self::Bash { .. }) {
                    BASH
                } else {
                    ZSH
                };
                command
                    .args(["-c", bridge, "rcrs-completion"])
                    .arg(script)
                    .arg(function)
                    .arg(source)
                    .arg(context.cursor.to_string())
                    .args(words);
                (command, Vec::new())
            }
        };
        if input.len() > LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "completion request too large",
            ));
        }
        let output = exchange(&mut command, &input, env)?;
        decode(&output)
    }
}

const BASH: &str = r#"
script=$1 function=$2 COMP_LINE=$3 COMP_POINT=$4
shift 4
COMP_WORDS=("$@")
COMP_CWORD=$((${#COMP_WORDS[@]} - 1))
COMP_TYPE=9 COMP_KEY=9
command=${COMP_WORDS[0]}
current=${COMP_WORDS[$COMP_CWORD]}
previous=
if (( COMP_CWORD > 0 )); then previous=${COMP_WORDS[$((COMP_CWORD - 1))]}; fi
source "$script" >&2 || exit
registered=$(complete -p -- "$command" 2>/dev/null)
rcrs_nospace=0 rcrs_filenames=0
case " $registered " in *' -o nospace '*) rcrs_nospace=1;; esac
case " $registered " in *' -o filenames '*) rcrs_filenames=1;; esac
compopt() {
    local option enabled
    while (( $# >= 2 )); do
        option=$2
        case "$1" in
            -o) enabled=1;;
            +o) enabled=0;;
            *) return 2;;
        esac
        case "$option" in
            nospace) rcrs_nospace=$enabled;;
            filenames) rcrs_filenames=$enabled;;
        esac
        shift 2
    done
    (( $# == 0 ))
}
COMPREPLY=()
"$function" "$command" "$current" "$previous" >&2
for item in "${COMPREPLY[@]}"; do
    suffix=space
    if (( rcrs_nospace )); then
        suffix=none
        if [[ $item == *' ' ]] && (( ! rcrs_filenames )); then
            # Some nospace functions (including Git) attach the chosen word
            # separator themselves. Keep it separate from the rc argument.
            item=${item% }
            suffix=space
        fi
    fi
    [[ $item == */ ]] && suffix=none
    printf '%s\0\0\0%s\0' "$item" "$suffix"
done
"#;

// A compatibility prototype for functions using the plain compadd subset.
// zle widgets and autoloaded helper suites require a real widget context.
const ZSH: &str = r#"
script=$1 function=$2
shift 4
words=("$@")
CURRENT=$#words
PREFIX=${words[CURRENT]}
SUFFIX=''
source "$script" >&2 || exit
typeset -a rcrs_matches rcrs_groups
function compadd {
    local group='' candidate
    while (( $# )); do
        case $1 in
            -J|-V) (( $# >= 2 )) || return 2; group=$2; shift 2 ;;
            --) shift; break ;;
            -*) return 2 ;;
            *) break ;;
        esac
    done
    for candidate in "$@"; do
        rcrs_matches+=("$candidate")
        rcrs_groups+=("$group")
    done
}
"$function" >&2
for (( i=1; i <= $#rcrs_matches; ++i )); do
    printf '%s\0\0%s\0space\0' "${rcrs_matches[i]}" "${rcrs_groups[i]}"
done
"#;

fn decode(output: &[u8]) -> io::Result<Vec<Candidate>> {
    let malformed = || io::Error::new(io::ErrorKind::InvalidData, "malformed completion reply");
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let output = output.strip_suffix(&[0]).ok_or_else(malformed)?;
    let words = std::str::from_utf8(output)
        .map_err(|_| malformed())?
        .split('\0')
        .collect::<Vec<_>>();
    let (records, remainder) = words.as_chunks::<4>();
    if !remainder.is_empty() {
        return Err(malformed());
    }
    records
        .iter()
        .map(|fields| {
            let suffix = match fields[3] {
                "space" => Suffix::Space,
                "slash" => Suffix::Slash,
                "none" => Suffix::None,
                _ => return Err(malformed()),
            };
            Ok(Candidate {
                value: fields[0].into(),
                display: None,
                description: (!fields[1].is_empty()).then(|| fields[1].into()),
                group: (!fields[2].is_empty()).then(|| fields[2].into()),
                suffix,
            })
        })
        .collect()
}

struct Process {
    child: Child,
    reaped: bool,
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.reaped {
            let pid = self.child.id() as libc::pid_t;
            // An unreaped leader keeps its PID reserved while the group is canceled.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }
}

fn nonblocking(fd: RawFd) -> io::Result<()> {
    // fcntl reads and updates the flags of a live pipe endpoint.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) fn exchange(
    command: &mut Command,
    input: &[u8],
    env: &Environment,
) -> io::Result<Vec<u8>> {
    check_cancellation()?;
    let deadline = Instant::now() + env.provider_timeout.unwrap_or(DEADLINE);
    let child = command
        .current_dir(&env.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let mut process = Process {
        child,
        reaped: false,
    };
    let mut stdout = process.child.stdout.take().expect("piped stdout");
    let mut stdin = process.child.stdin.take();
    nonblocking(stdout.as_raw_fd())?;
    if let Some(stdin) = &stdin {
        nonblocking(stdin.as_raw_fd())?;
    }
    let mut sent = 0;
    let mut output = Vec::new();
    loop {
        check_cancellation()?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "completion provider timed out",
            ));
        }
        if let Some(pipe) = &mut stdin {
            if sent < input.len() {
                match pipe.write(&input[sent..]) {
                    Ok(bytes) => sent += bytes,
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(error),
                }
            }
            if sent == input.len() {
                stdin = None;
            }
        }
        let mut bytes = [0; 8192];
        let eof = match stdout.read(&mut bytes) {
            Ok(0) => true,
            Ok(count) if output.len() + count <= LIMIT => {
                output.extend_from_slice(&bytes[..count]);
                false
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "completion reply too large",
                ));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                false
            }
            Err(error) => return Err(error),
        };
        if eof && let Some(status) = process.child.try_wait()? {
            process.reaped = true;
            return if status.success() {
                Ok(output)
            } else {
                Err(io::Error::other("completion provider failed"))
            };
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

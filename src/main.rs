mod config;
mod formatter_cli;
mod help;
mod lsp;
mod session;
mod tutorial;

use rcrs::core::{self, Dialect, Shell};
use rcrs::history::{History, HistoryConfig};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str =
    "Usage: rcrs [--dialect=plan9port|rakitzis] [--rc-compat] [--clean] [-eIilnpsvx] [-c COMMAND | SCRIPT] [ARG ...]
       rcrs [--dialect=plan9port|rakitzis] [--rc-compat] --check FILE
       rcrs [--dialect=plan9port|rakitzis] [--rc-compat] --format [--check | --diff | --write] [--] FILE ...
       rcrs [--dialect=plan9port|rakitzis] [--rc-compat] --analyze FILE
       rcrs [--dialect=plan9port|rakitzis] [--rc-compat] --lsp
       rcrs --tutorial [beginner | experienced]
       rcrs --init
       rcrs [--dialect=plan9port|rakitzis] --migrate-profile FILE
       rcrs --import-zsh-history FILE
       rcrs --help | --version";

fn main() -> ExitCode {
    let mut args = env::args_os();
    let executable = args.next().unwrap_or_else(|| "rcrs".into());
    let args: Vec<_> = args.collect();
    if args == ["--version"] {
        println!("rcrs {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args == ["--help"] || args == ["-h"] {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(executable, &args) {
        Ok(code) => ExitCode::from(code as u8),
        Err((status, message)) => {
            if message.starts_with("rc:") {
                eprintln!("{message}");
            } else {
                eprintln!("rcrs: {message}");
            }
            ExitCode::from(status)
        }
    }
}

#[derive(Default)]
struct Options {
    dialect: Option<OsString>,
    check: bool,
    format: bool,
    migrate_profile: bool,
    analyze: bool,
    lsp: bool,
    structured_data: Option<bool>,
    clean: bool,
    interactive: Option<bool>,
    command: Option<OsString>,
    flags: Vec<u8>,
}

fn options<'a>(
    args: &'a [OsString],
    inherited: Option<&OsStr>,
) -> Result<(Options, &'a [OsString]), String> {
    let mut opts = Options::default();
    let mut rest = args;
    while let [arg, tail @ ..] = rest {
        if arg == "--" {
            return Ok((opts, tail));
        }
        if arg == "-" || !arg.as_bytes().starts_with(b"-") {
            break;
        }
        rest = tail;
        if arg == "--dialect" {
            let [name, tail @ ..] = rest else {
                return Err("--dialect requires a name".into());
            };
            opts.dialect = Some(name.clone());
            rest = tail;
        } else if let Some(name) = arg.as_bytes().strip_prefix(b"--dialect=") {
            opts.dialect = Some(OsStr::from_bytes(name).into());
        } else if arg == "--structured-data" {
            opts.structured_data = Some(true);
        } else if arg == "--rc-compat" {
            opts.structured_data = Some(false);
        } else if arg == "--clean" {
            opts.clean = true;
        } else if arg == "--lsp" {
            opts.lsp = true;
        } else if arg == "--format" {
            opts.format = true;
            return Ok((opts, rest));
        } else if arg == "--analyze" {
            let [file] = rest else {
                return Err("--analyze requires one file".into());
            };
            opts.analyze = true;
            return Ok((opts, std::slice::from_ref(file)));
        } else if arg == "--migrate-profile" {
            let [file] = rest else {
                return Err("--migrate-profile requires one file".into());
            };
            opts.migrate_profile = true;
            return Ok((opts, std::slice::from_ref(file)));
        } else if arg == "--check" {
            let [name] = rest else {
                return Err("--check requires one file".into());
            };
            opts.check = true;
            return Ok((opts, std::slice::from_ref(name)));
        } else {
            let rakitzis = opts.dialect.as_deref().or(inherited) == Some(OsStr::new("rakitzis"));
            let flags = &arg.as_bytes()[1..];
            for (index, flag) in flags.iter().enumerate() {
                match flag {
                    b'i' => opts.interactive = Some(true),
                    b'I' => opts.interactive = Some(false),
                    b'd' | b'e' | b'l' | b'o' | b'p' | b's' | b'v' | b'x' => opts.flags.push(*flag),
                    b'n' => opts.check = true,
                    b'c' => {
                        let attached = &flags[index + 1..];
                        if !attached.is_empty() {
                            opts.command = Some(OsStr::from_bytes(attached).into());
                            return Ok((opts, rest));
                        }
                        let [command, tail @ ..] = rest else {
                            let message = if rakitzis {
                                "rc: option requires an argument -- c"
                            } else {
                                "-c requires a command"
                            };
                            return Err(message.into());
                        };
                        opts.command = Some(command.clone());
                        return Ok((opts, tail));
                    }
                    _ if rakitzis => return Err(format!("rc: bad option: -{}", char::from(*flag))),
                    _ => return Err(format!("unknown option {}", arg.to_string_lossy())),
                }
            }
        }
    }
    Ok((opts, rest))
}

fn run(executable: OsString, args: &[OsString]) -> Result<i32, (u8, String)> {
    if let [command, arguments @ ..] = args
        && command == "--tutorial"
    {
        return tutorial::stdio(arguments, None)
            .map(|()| 0)
            .map_err(|error| (1, error));
    }
    if args.first().is_some_and(|arg| arg == "--init") {
        if args.len() != 1 {
            return Err((2, "--init takes no arguments".into()));
        }
        let path = config::path().ok_or_else(|| {
            (
                1,
                "set HOME or XDG_CONFIG_HOME to locate the rc file".into(),
            )
        })?;
        let created =
            config::init(&path).map_err(|error| (1, format!("{}: {error}", path.display())))?;
        if created {
            println!("Created {}", path.display());
        } else {
            println!("Using existing configuration at {}", path.display());
        }
        return Ok(0);
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--import-zsh-history")
    {
        let [_, file] = args else {
            return Err((2, "--import-zsh-history requires one file".into()));
        };
        let configuration = HistoryConfig::from_env();
        let mut history = History::new(configuration.clone());
        history
            .configure(
                configuration.capacity,
                HistoryConfig::startup_retention(),
                configuration.path,
            )
            .map_err(|error| (1, format!("history import: {error}")))?;
        let count = history
            .import_zsh(Path::new(file))
            .map_err(|error| (1, format!("history import: {error}")))?;
        let noun = if count == 1 { "entry" } else { "entries" };
        println!("Imported {count} Zsh history {noun}.");
        return Ok(0);
    }
    let inherited = env::var_os("RCRS_DIALECT");
    let (opts, operands) = options(args, inherited.as_deref()).map_err(|message| (2, message))?;
    let dialect = match opts.dialect.as_deref().or(inherited.as_deref()) {
        None => Dialect::Plan9Port,
        Some(name) if name == "plan9port" => Dialect::Plan9Port,
        Some(name) if name == "rakitzis" => Dialect::Rakitzis,
        Some(name) => return Err((2, format!("unknown dialect {}", name.to_string_lossy()))),
    };

    if opts.migrate_profile {
        if opts.check
            || opts.analyze
            || opts.lsp
            || opts.clean
            || opts.structured_data.is_some()
            || opts.interactive.is_some()
            || opts.command.is_some()
            || !opts.flags.is_empty()
        {
            return Err((
                2,
                "--migrate-profile accepts only the dialect option".into(),
            ));
        }
        let path = Path::new(&operands[0]);
        let source = config::read_source(path)
            .map_err(|error| (1, format!("{}: {error}", path.display())))?
            .ok_or_else(|| (1, format!("{}: profile does not exist", path.display())))?;
        let converted = config::migrate_profile(&source, dialect)
            .map_err(|error| (1, format!("{}: {error}", path.display())))?;
        io::stdout()
            .lock()
            .write_all(&converted)
            .map_err(|error| (1, error.to_string()))?;
        return Ok(0);
    }

    let structured_data = opts
        .structured_data
        .unwrap_or_else(|| env::var_os("RCRS_COMPAT").as_deref() != Some(OsStr::new("1")));
    if opts.format {
        if opts.check
            || opts.lsp
            || opts.clean
            || opts.interactive.is_some()
            || !opts.flags.is_empty()
        {
            return Err((
                2,
                "--format accepts only dialect and compatibility options before the flag".into(),
            ));
        }
        return formatter_cli::run(operands, dialect, structured_data)
            .map_err(|message| (2, message));
    }
    if opts.analyze || opts.lsp {
        if opts.check
            || opts.interactive.is_some()
            || opts.command.is_some()
            || !opts.flags.is_empty()
            || (opts.lsp && (opts.analyze || !operands.is_empty()))
        {
            return Err((
                2,
                "analysis mode accepts only dialect and compatibility options".into(),
            ));
        }
        let options = rcrs::analysis::Options {
            dialect,
            rc_compat: !structured_data,
        };
        if opts.lsp {
            return lsp::serve(BufReader::new(io::stdin()), io::stdout().lock(), options)
                .map_err(|error| (1, error.to_string()));
        }
        let file = &operands[0];
        let source = if file == "-" {
            stdin_source()
        } else {
            fs::read(file)
        }
        .map_err(|error| (2, format!("{}: {error}", file.to_string_lossy())))?;
        let result = rcrs::analysis::analyze(&source, options, rcrs::analysis::Input::File);
        let mut output = io::stdout().lock();
        serde_json::to_writer(&mut output, &result).map_err(|error| (2, error.to_string()))?;
        writeln!(&mut output).map_err(|error| (2, error.to_string()))?;
        return Ok(i32::from(
            result
                .diagnostics
                .iter()
                .any(|entry| entry.severity == "error"),
        ));
    }
    let terminal = io::stdin().is_terminal();
    let stdin_flag = dialect == Dialect::Rakitzis && opts.flags.contains(&b's');
    let interactive = !opts.check
        && opts.command.is_none()
        && opts
            .interactive
            .unwrap_or(terminal && (operands.is_empty() || stdin_flag));
    if interactive {
        let file = if stdin_flag { None } else { operands.first() };
        let argv0 = file.cloned().unwrap_or(executable);
        let positional = if file.is_some() {
            &operands[1..]
        } else {
            operands
        };
        let editing = terminal && file.is_none();
        let mut shell = new_shell(
            dialect,
            argv0,
            positional.to_vec(),
            &opts.flags,
            structured_data,
            opts.clean,
        )?;
        if let Ok(path) = env::current_exe() {
            shell.set_shell_path(&path);
        }
        if editing {
            shell
                .set_terminal(Some(libc::STDIN_FILENO))
                .map_err(|error| (1, error.to_string()))?;
        }
        shell
            .set_interactive(true)
            .map_err(|error| (1, error.to_string()))?;
        let session = session::Session::new(&mut shell, editing);
        if !opts.clean && !opts.flags.contains(&b'p') {
            session.load_bundled_ai(&mut shell);
        }
        if editing && !opts.clean && !opts.flags.contains(&b'p') {
            session.startup(&mut shell);
        }
        if shell.exited() {
            return shell
                .finish()
                .map_err(|error| shell_error(&shell, error, true));
        }
        let result = if editing {
            session.edit(&mut shell)
        } else if let Some(path) = file.filter(|path| *path != "-") {
            let file = fs::File::open(path)
                .map_err(|error| (1, format!("{}: {error}", path.to_string_lossy())))?;
            session.read(&mut shell, BufReader::new(file))
        } else {
            session.read(
                &mut shell,
                BufReader::with_capacity(
                    1,
                    ScriptStdin {
                        interruptible: true,
                    },
                ),
            )
        };
        let status = result.map_err(|error| (1, error.to_string()))?;
        if status != shell.status() {
            shell.set_status(status);
        }
        return shell
            .finish()
            .map_err(|error| shell_error(&shell, error, true));
    }

    if !opts.check
        && opts.command.is_none()
        && (stdin_flag || operands.is_empty() || operands.first().is_some_and(|arg| arg == "-"))
    {
        let positional = if stdin_flag || operands.is_empty() {
            operands
        } else {
            &operands[1..]
        };
        let mut shell = new_shell(
            dialect,
            executable,
            positional.to_vec(),
            &opts.flags,
            structured_data,
            opts.clean,
        )?;
        let run_result = run_stdin(&mut shell, opts.flags.contains(&b'v'));
        return finish_with_result(&mut shell, run_result, false);
    }

    let command_mode = opts.command.is_some();
    let (argv0, positional, source) = if let Some(command) = opts.command {
        (executable, operands, command.as_bytes().to_vec())
    } else if stdin_flag {
        let source = stdin_source().map_err(|error| (1, error.to_string()))?;
        (executable, operands, source)
    } else if let Some((file, positional)) = operands.split_first() {
        let source = if file == "-" {
            stdin_source().map_err(|error| (1, error.to_string()))?
        } else {
            fs::read(file).map_err(|error| (1, format!("{}: {error}", file.to_string_lossy())))?
        };
        (file.clone(), positional, source)
    } else {
        let source = stdin_source().map_err(|error| (1, error.to_string()))?;
        (executable, operands, source)
    };

    if opts.check {
        let source = if config::path().is_some_and(|path| {
            Path::new(&argv0) == path
                || std::fs::canonicalize(&argv0)
                    .ok()
                    .zip(std::fs::canonicalize(path).ok())
                    .is_some_and(|(a, b)| a == b)
        }) {
            config::parse_profile(&source, dialect)
                .map_err(|error| (1, error))?
                .source
        } else {
            source
        };
        core::syntax::check_with_data(&source, dialect, structured_data)
            .map_err(|error| (1, error.to_string()))?;
        Ok(0)
    } else {
        let mut shell = new_shell(
            dialect,
            argv0,
            positional.to_vec(),
            &opts.flags,
            structured_data,
            opts.clean,
        )?;
        shell.set_flag(b'c', command_mode);
        if opts.flags.contains(&b'v') {
            let _ = io::stderr().write_all(&source);
        }
        let run_result = shell
            .run(&source)
            .map_err(|error| shell_error(&shell, error, opts.interactive == Some(true)));
        finish_with_result(&mut shell, run_result, false)
    }
}

fn finish_with_result(
    shell: &mut Shell,
    result: Result<i32, (u8, String)>,
    interactive: bool,
) -> Result<i32, (u8, String)> {
    match result {
        Ok(_) => shell
            .finish()
            .map_err(|error| shell_error(shell, error, interactive)),
        Err((code, message)) => {
            if !shell.structured_data() {
                return Err((code, message));
            }
            if message.starts_with("rc:") {
                eprintln!("{message}");
            } else {
                eprintln!("rcrs: {message}");
            }
            shell.set_status(i32::from(code));
            shell
                .finish()
                .map_err(|error| shell_error(shell, error, interactive))
        }
    }
}

fn new_shell(
    dialect: Dialect,
    argv0: OsString,
    positional: Vec<OsString>,
    flags: &[u8],
    structured_data: bool,
    clean: bool,
) -> Result<Shell, (u8, String)> {
    let mut shell = Shell::from_environment(dialect, argv0, positional, structured_data, !clean)
        .map_err(|error| (1, error.to_string()))?;
    if !structured_data {
        shell.set_structured_data(false);
    }
    session::commands::install_batch(&mut shell);
    for flag in flags {
        shell.set_flag(*flag, true);
    }
    Ok(shell)
}

fn shell_error(shell: &Shell, error: core::Error, interactive: bool) -> (u8, String) {
    if shell.dialect() == Dialect::Rakitzis && !shell.structured_data() {
        (1, format!("rc: {}", error.rakitzis_message(interactive)))
    } else {
        (1, error.to_string())
    }
}

fn run_stdin(shell: &mut Shell, verbose: bool) -> Result<i32, (u8, String)> {
    let mut input = BufReader::with_capacity(
        1,
        ScriptStdin {
            interruptible: false,
        },
    );
    let mut source = Vec::new();
    let mut status = shell.status();
    loop {
        let prev_len = source.len();
        let consumed = input
            .read_until(b'\n', &mut source)
            .map_err(|error| (1, error.to_string()))?;
        if consumed == 0 && source.is_empty() {
            return Ok(status);
        }
        if verbose {
            let _ = io::stderr().write_all(&source[prev_len..]);
        }
        match core::syntax::check_with_data(&source, shell.dialect(), shell.structured_data()) {
            Err(error) if error.is_incomplete() && consumed > 0 => continue,
            Err(error) => return Err(shell_error(shell, error.into(), false)),
            Ok(()) => {}
        }
        status = shell
            .run(&source)
            .map_err(|error| shell_error(shell, error, false))?;
        if shell.exited() || consumed == 0 {
            return Ok(status);
        }
        source.clear();
    }
}

struct ScriptStdin {
    interruptible: bool,
}

impl Read for ScriptStdin {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.interruptible {
                rcrs::jobs::wait_for_interruptible_input(libc::STDIN_FILENO)?;
            }
            let read =
                unsafe { libc::read(libc::STDIN_FILENO, buffer.as_mut_ptr().cast(), buffer.len()) };
            if read >= 0 {
                return Ok(read as usize);
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => {
                    if self.interruptible
                        && (rcrs::jobs::peek_interactive_interrupt()
                            || rcrs::jobs::has_pending_traps())
                    {
                        return Err(error);
                    }
                    continue;
                }
                io::ErrorKind::WouldBlock => {
                    if self.interruptible {
                        rcrs::jobs::wait_for_interruptible_input(libc::STDIN_FILENO)?;
                        continue;
                    }
                    let mut fd = libc::pollfd {
                        fd: libc::STDIN_FILENO,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    if unsafe { libc::poll(&mut fd, 1, -1) } < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::Interrupted {
                            return Err(error);
                        }
                    }
                }
                _ => return Err(error),
            }
        }
    }
}

fn stdin_source() -> io::Result<Vec<u8>> {
    let mut source = Vec::new();
    io::stdin().read_to_end(&mut source)?;
    Ok(source)
}

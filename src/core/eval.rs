use super::process::{self, Outcome};
use super::syntax::{self, Command, Op, Redirect, RedirectKind, Scalar, Word, WordKind};
use super::{Dialect, Error, RuntimeFailure};
mod directories;
mod inheritance;
mod namespaces;
mod structured;
use super::{environment, format};
use crate::data::Value;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};
use structured::Structured;
pub use structured::{Argument, PinnedFunction};

use crate::jobs::{
    self, ForegroundPipeline, InteractiveGuard, Jobs, PipelineScope, SignalAction, Started,
    WaitOutcome,
};

type Bytes = Vec<u8>;
type Values = Vec<Bytes>;
type BuiltinHandler = Rc<dyn Fn(&mut Shell, &[Argument]) -> Option<i32>>;
type SourceFilter = Box<dyn Fn(&Path, Vec<u8>, Dialect) -> Result<Vec<u8>, String>>;
type Redirections = Vec<(Redirect, Option<Word>)>;

#[derive(Clone)]
struct Field {
    bytes: Bytes,
    wild: Vec<bool>,
    value: Option<Value>,
    explicit_sequence: bool,
}

impl Field {
    fn new(bytes: Bytes, pattern: bool) -> Self {
        let wild = bytes
            .iter()
            .map(|b| pattern && b"*?[".contains(b))
            .collect();
        Self {
            bytes,
            wild,
            value: None,
            explicit_sequence: false,
        }
    }

    fn typed(value: Value) -> Self {
        Self {
            bytes: Vec::new(),
            wild: Vec::new(),
            value: Some(value),
            explicit_sequence: false,
        }
    }

    fn check_word(&self) -> Result<(), Error> {
        if self.value.is_some() {
            return Err(Error::runtime(
                "structured value requires explicit word projection",
            ));
        }
        Ok(())
    }

    fn concat(mut self, other: Self) -> Self {
        self.bytes.extend(other.bytes);
        self.wild.extend(other.wild);
        self
    }
}

#[derive(Clone, Copy)]
enum Flow {
    Normal,
    Exit,
    Errexit,
    Interrupted(i32),
    Return,
    Break,
    Continue,
}

const DEFAULT_IFS: &[u8] = b" \t\n\r";
const SEPARATORS: &[(&[u8], &[u8])] = &[
    (b"space", b" "),
    (b"tab", b"\t"),
    (b"nl", b"\n"),
    (b"cr", b"\r"),
    (b"nul", b"\0"),
    (b"defaultifs", DEFAULT_IFS),
];

pub struct Shell {
    dialect: Dialect,
    vars: HashMap<Bytes, Values>,
    functions: HashMap<Bytes, Command>,
    invalid_functions: HashSet<Bytes>,
    external_commands_allowed: bool,
    flags: HashSet<u8>,
    inherited_ifs: bool,
    legacy_substitution: bool,
    last_substitution_failure: Option<Outcome>,
    last_runtime_error: Option<Error>,
    flow: Flow,
    hook: Option<BuiltinHandler>,
    source_filter: Option<SourceFilter>,
    handler_names: HashSet<Bytes>,
    children: Vec<(i32, Option<Outcome>)>,
    substitutions: Vec<(i32, OwnedFd)>,
    saved_fds: Vec<Weak<RefCell<OwnedFd>>>,
    parent_pipeline_stage: bool,
    test_depth: usize,
    function_depth: usize,
    temporary_assignment_depth: usize,
    callback_depth: usize,
    loop_depth: usize,
    in_child: bool,
    jobs: Option<Jobs>,
    foreground_pipeline: Option<ForegroundPipeline>,
    inherited_job_counts: (usize, usize),
    current_source: String,
    conditional: Option<bool>,
    interactive: bool,
    interactive_guard: Option<InteractiveGuard>,
    utility_depth: usize,
    signal_functions: HashSet<i32>,
    structured: Option<Structured>,
    entry_depth: usize,
    standalone_command: bool,
    data_pipe_stage: bool,
    result_consumers: usize,
    projected_launch: Option<String>,
    directory_stack: Vec<PathBuf>,
    directory_trail: Option<directories::DirectoryTrail>,
    hook_directory: Option<PathBuf>,
}

impl Shell {
    pub fn new(dialect: Dialect, argv0: OsString, args: Vec<OsString>) -> Self {
        Self::from_environment(dialect, argv0, args, false, true)
            .expect("classic environment import is infallible")
    }

    /// Import data variables but ignore encoded function definitions.
    pub fn without_imported_functions(
        dialect: Dialect,
        argv0: OsString,
        args: Vec<OsString>,
    ) -> Self {
        Self::from_environment(dialect, argv0, args, false, false)
            .expect("classic environment import is infallible")
    }

    /// Initialize a shell with its selected grammar before importing child state.
    pub fn from_environment(
        dialect: Dialect,
        argv0: OsString,
        args: Vec<OsString>,
        structured_data: bool,
        import_functions: bool,
    ) -> Result<Self, Error> {
        let mut vars = HashMap::new();
        let mut functions = HashMap::new();
        let mut invalid_functions = HashSet::new();
        let mut native_child = HashMap::new();
        for (key, value) in std::env::vars_os() {
            if structured_data && environment::child_record(key.as_bytes()) {
                native_child.insert(key, value);
                continue;
            }
            if structured_data
                && let Some(raw) = environment::escaped_child_word(key.as_bytes(), dialect)
            {
                let name = environment::decode_name(raw, dialect);
                vars.insert(name, environment::decode_words(value.as_bytes(), dialect));
                continue;
            }
            if !import_functions
                && [Dialect::Plan9Port, Dialect::Rakitzis]
                    .iter()
                    .any(|dialect| {
                        environment::decode_name(key.as_bytes(), *dialect)
                            .starts_with(environment::function_prefix(*dialect))
                    })
            {
                continue;
            }
            let name = environment::decode_name(key.as_bytes(), dialect);
            if let Some(name) = name.strip_prefix(environment::function_prefix(dialect)) {
                let raw = [b"fn _imported ".as_slice(), value.as_bytes()].concat();
                match syntax::parse(&raw, dialect) {
                    Ok(Command::List(commands))
                        if matches!(commands.as_slice(), [Command::Function(_, Some(_), _)]) =>
                    {
                        let Command::Function(_, Some(body), _) =
                            commands.into_iter().next().unwrap()
                        else {
                            unreachable!()
                        };
                        functions.insert(name.to_vec(), *body);
                    }
                    _ => {
                        invalid_functions.insert(name.to_vec());
                    }
                }
            } else {
                vars.insert(name, environment::decode_words(value.as_bytes(), dialect));
            }
        }
        if let Some(path) = vars.get(b"PATH".as_slice()).cloned() {
            vars.entry(b"path".to_vec()).or_insert_with(|| {
                path.clone()
                    .concat()
                    .split(|&b| b == b':')
                    .map(<[u8]>::to_vec)
                    .collect()
            });
        }
        if let Some(home) = vars.get(b"HOME".as_slice()).cloned() {
            vars.entry(b"home".to_vec()).or_insert(home);
        }
        vars.entry(b"path".to_vec())
            .or_insert_with(|| vec![b"/bin".to_vec(), b"/usr/bin".to_vec()]);
        let inherited_ifs = vars.contains_key(b"ifs".as_slice());
        vars.entry(b"ifs".to_vec())
            .or_insert_with(|| vec![b" \t\n".to_vec()]);
        vars.entry(b"prompt".to_vec()).or_insert_with(|| {
            if dialect == Dialect::Plan9Port {
                vec![b"% ".to_vec(), b" ".to_vec()]
            } else {
                vec![b"; ".to_vec(), Vec::new()]
            }
        });
        vars.insert(
            b"pid".to_vec(),
            vec![std::process::id().to_string().into_bytes()],
        );
        vars.insert(b"0".to_vec(), vec![argv0.into_vec()]);
        vars.insert(
            b"*".to_vec(),
            args.into_iter().map(OsStringExt::into_vec).collect(),
        );
        vars.insert(
            b"RCRS_DIALECT".to_vec(),
            vec![if dialect == Dialect::Plan9Port {
                b"plan9port".to_vec()
            } else {
                b"rakitzis".to_vec()
            }],
        );
        vars.insert(
            b"version".to_vec(),
            vec![env!("CARGO_PKG_VERSION").as_bytes().to_vec()],
        );
        let mut shell = Self {
            dialect,
            vars,
            functions,
            invalid_functions,
            external_commands_allowed: true,
            flags: HashSet::new(),
            inherited_ifs,
            legacy_substitution: false,
            last_substitution_failure: None,
            last_runtime_error: None,
            flow: Flow::Normal,
            hook: None,
            source_filter: None,
            handler_names: HashSet::new(),
            children: Vec::new(),
            substitutions: Vec::new(),
            saved_fds: Vec::new(),
            parent_pipeline_stage: false,
            test_depth: 0,
            function_depth: 0,
            temporary_assignment_depth: 0,
            callback_depth: 0,
            loop_depth: 0,
            in_child: false,
            jobs: None,
            foreground_pipeline: None,
            inherited_job_counts: (0, 0),
            current_source: String::new(),
            conditional: None,
            interactive: false,
            interactive_guard: None,
            utility_depth: 0,
            signal_functions: HashSet::new(),
            structured: None,
            entry_depth: 0,
            standalone_command: false,
            data_pipe_stage: false,
            result_consumers: 0,
            projected_launch: None,
            directory_stack: Vec::new(),
            directory_trail: None,
            hook_directory: None,
        };
        if structured_data {
            shell.set_structured_data(true);
            if let Some(state) = environment::join_native_child(native_child)
                .map_err(|reason| Error::runtime(format!("native child environment: {reason}")))?
            {
                shell.import_native_child(state.as_bytes(), import_functions)?;
            }
        }
        shell.update_status(vec![Outcome::Exit(0)]);
        Ok(shell)
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Allow the interactive runtime to recognize its profile declaration
    /// when explicitly sourcing the active configuration file.
    pub fn set_source_filter(
        &mut self,
        filter: impl Fn(&Path, Vec<u8>, Dialect) -> Result<Vec<u8>, String> + 'static,
    ) {
        self.source_filter = Some(Box::new(filter));
    }

    /// Keep a host-owned evaluator on its registered builtin execution path.
    pub(crate) fn deny_external_commands(&mut self) {
        self.external_commands_allowed = false;
    }

    pub(crate) fn set_words(&mut self, name: &[u8], values: Vec<OsString>) {
        self.assign(
            name.to_vec(),
            values.into_iter().map(OsStringExt::into_vec).collect(),
        );
    }

    /// Set the executable path exported as SHELL for an interactive session.
    pub fn set_shell_path(&mut self, executable: &Path) {
        self.set_words(b"SHELL", vec![executable.as_os_str().to_owned()]);
    }

    pub fn variable(&self, name: &[u8]) -> Option<Vec<OsString>> {
        if let Some(slots) = self.lookup_slots(name) {
            return structured::byte_arguments(&slots)
                .ok()
                .map(|words| words.into_iter().map(OsString::from_vec).collect());
        }
        self.lookup(name)
            .map(|values| values.into_iter().map(OsString::from_vec).collect())
    }

    /// Capture a variable's original arguments, retaining empty and unset
    /// bindings and their ordinary or structured representation.
    pub fn variable_arguments(&self, name: &[u8]) -> Option<Vec<Argument>> {
        self.lookup_slots(name).or_else(|| {
            self.variable(name)
                .map(|words| words.into_iter().map(Argument::Word).collect())
        })
    }

    /// Restore or update a managed variable via the ordinary assignment path.
    pub fn set_variable_arguments(&mut self, name: &[u8], arguments: Option<Vec<Argument>>) {
        match arguments {
            Some(arguments) => self.assign_slots(name.to_vec(), arguments),
            None => self.restore_binding(name.to_vec(), (None, None)),
        }
    }

    /// Restore both command search bindings from a captured baseline. They
    /// may have been inherited independently, including an absent PATH.
    pub fn restore_path_arguments(
        &mut self,
        path: Option<Vec<Argument>>,
        exported: Option<Vec<Argument>>,
    ) {
        self.set_variable_arguments(b"path", path);
        let path = self.binding(b"path");
        self.set_variable_arguments(b"PATH", exported);
        self.restore_binding(b"path".to_vec(), path);
    }

    pub fn autocd_enabled(&self) -> bool {
        self.lookup(b"rcrs_autocd")
            .is_some_and(|value| value == [b"1"])
    }

    /// The live home-directory value used by native home path expansion.
    pub fn home_path(&self) -> Result<Option<OsString>, Error> {
        let home_error = || Error::runtime("HOME must contain a single pathname");
        let words = match self.lookup_slots(b"HOME") {
            Some(slots) => structured::byte_arguments(&slots).map_err(|_| home_error())?,
            None => self.lookup(b"HOME").unwrap_or_default(),
        };
        let home = match words.as_slice() {
            [] => None,
            [word] if word.is_empty() => None,
            [word] => Some(word.clone()),
            _ => return Err(home_error()),
        };
        Ok(home
            .or_else(|| self.lookup(b"home")?.into_iter().next())
            .filter(|word| !word.is_empty())
            .map(OsString::from_vec))
    }

    pub fn status(&self) -> i32 {
        let words = self.status_words();
        match self.dialect {
            Dialect::Plan9Port => plan9_status_code(words.first().map_or(b"", Vec::as_slice)),
            Dialect::Rakitzis => match words {
                [] => 0,
                [word] if self.structured_data() => {
                    parse_number(word).map_or(1, |code| code as i32)
                }
                [word] => classic_rakitzis_exit_code(word),
                _ => i32::from(!self.status_success()),
            },
        }
    }

    fn status_words(&self) -> &[Bytes] {
        self.vars
            .get(b"status".as_slice())
            .map_or(&[], Vec::as_slice)
    }

    // Classic Rakitzis tests the full raw wait status (including bits that
    // are lost when displaying or returning the eight-bit process exit code).
    // Native Rakitzis preserves the supplied number in both projections.
    fn status_success(&self) -> bool {
        match self.dialect {
            Dialect::Plan9Port => self.status() == 0,
            Dialect::Rakitzis => self.status_words().iter().all(|word| word == b"0"),
        }
    }

    // A temporary status is ordinary scoped state except when return, yield,
    // exit or errexit has selected the outcome which must leave this scope.
    fn restore_temporary_status(&self, name: &[u8]) -> bool {
        name != b"status"
            || !matches!(
                self.flow,
                Flow::Return | Flow::Exit | Flow::Errexit | Flow::Interrupted(_)
            )
    }

    /// Restore the dialect's original status binding. The numeric argument is
    /// retained for callers that captured both representations.
    pub fn restore_status(&mut self, _code: i32, value: Vec<OsString>) {
        self.assign(
            b"status".to_vec(),
            value.into_iter().map(OsStringExt::into_vec).collect(),
        );
    }

    pub fn set_terminal(&mut self, tty: Option<i32>) -> io::Result<()> {
        self.jobs = Some(Jobs::new(tty)?);
        if self.interactive {
            let job_control = self.jobs.as_ref().is_some_and(Jobs::has_terminal);
            self.interactive_guard = None;
            self.interactive_guard = Some(InteractiveGuard::install(job_control)?);
        }
        Ok(())
    }

    pub fn set_interactive(&mut self, enabled: bool) -> io::Result<()> {
        if enabled {
            let job_control = self.jobs.as_ref().is_some_and(Jobs::has_terminal);
            self.interactive_guard = None;
            self.interactive_guard = Some(InteractiveGuard::install(job_control)?);
            self.interactive = true;
        } else {
            self.interactive = false;
            self.interactive_guard = None;
        }
        Ok(())
    }

    pub fn clear_interactive_interrupt(&mut self) {
        jobs::clear_interactive_interrupt();
    }

    pub fn dispatch_pending_traps(&mut self) -> Result<(), Error> {
        self.dispatch_signal_traps()
    }

    pub fn detach_interactive(&mut self) {
        self.enter_subshell(false);
    }

    fn enter_subshell(&mut self, inherit_builtins: bool) {
        self.inherited_job_counts = (self.job_count(), self.stopped_job_count());
        if let Some(pipeline) = self.foreground_pipeline.take() {
            pipeline.disown_in_child();
        }
        if let Some(mut guard) = self.interactive_guard.take() {
            guard.disarm();
        }
        self.interactive = false;
        self.parent_pipeline_stage = false;
        self.result_consumers = 0;
        self.jobs = None;
        if !inherit_builtins {
            self.hook = None;
        }
        self.in_child = true;
        self.directory_trail = None;
        self.children.clear();
        self.reset_subshell_data();
        jobs::reset_interrupt_in_child();
    }

    /// Whether this evaluator is running in a forked child of the shell.
    pub fn is_subshell(&self) -> bool {
        self.in_child
    }

    /// Whether the evaluator's current bindings belong to an isolated or
    /// temporary context instead of the persistent parent shell.
    pub fn has_isolated_bindings(&self) -> bool {
        self.in_child || self.temporary_assignment_depth != 0 || self.callback_depth != 0
    }

    pub fn job_count(&self) -> usize {
        self.jobs
            .as_ref()
            .map_or(self.inherited_job_counts.0, Jobs::active_count)
    }

    pub fn stopped_job_count(&self) -> usize {
        self.jobs
            .as_ref()
            .map_or(self.inherited_job_counts.1, Jobs::stopped_count)
    }

    pub fn poll_jobs(&mut self) -> io::Result<Vec<String>> {
        self.jobs
            .as_mut()
            .map_or_else(|| Ok(Vec::new()), Jobs::poll)
    }

    pub fn can_exit(&mut self) -> bool {
        self.jobs.as_mut().is_none_or(Jobs::can_exit)
    }

    pub fn hang_up_jobs(&mut self) -> io::Result<()> {
        self.jobs.as_mut().map_or(Ok(()), Jobs::hang_up)
    }

    pub fn functions(&self) -> impl Iterator<Item = &[u8]> {
        let legacy = self.functions.keys().filter(|_| !self.structured_data());
        let typed = self
            .structured
            .iter()
            .flat_map(|state| state.named_functions.keys());
        legacy
            .chain(typed)
            .map(Vec::as_slice)
            .chain(self.visible_aliases(true))
    }

    /// Describe a function using the same source representation as `whatis`.
    pub fn function_definition(&self, name: &[u8]) -> Option<OsString> {
        let (name, body) = self.active_function_definition(name)?;
        let mut source = Vec::new();
        write_function(&mut source, name, body, self.dialect).expect("writing to Vec");
        source.pop();
        Some(OsString::from_vec(source))
    }

    /// Enumerate executable files in command search order without starting them.
    pub fn command_paths(&self, name: &[u8]) -> impl Iterator<Item = PathBuf> {
        Self::executable_paths(self.paths(name))
    }

    /// Check command availability against a proposed search path, without
    /// modifying the shell's current bindings.
    pub fn command_paths_with_search_path(
        &self,
        name: &[u8],
        path: &[OsString],
    ) -> impl Iterator<Item = PathBuf> {
        Self::executable_paths(self.paths_in(
            name,
            path.iter().map(|word| word.as_bytes().to_vec()).collect(),
        ))
    }

    fn executable_paths(paths: Vec<PathBuf>) -> impl Iterator<Item = PathBuf> {
        paths.into_iter().filter(|path| {
            if !path.is_file() {
                return false;
            }
            let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
                return false;
            };
            // `path` is NUL terminated and lives through the access check.
            unsafe {
                libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0
            }
        })
    }

    pub fn variables(&self) -> impl Iterator<Item = &[u8]> {
        let typed = self
            .structured
            .iter()
            .flat_map(|state| state.bindings.keys());
        self.vars
            .keys()
            .chain(typed.filter(|name| !self.vars.contains_key(*name)))
            .filter(|name| !name.starts_with(namespaces::CAPTURE_PREFIX))
            .map(Vec::as_slice)
            .chain(self.visible_aliases(false))
    }

    /// Register a reentrant host builtin handler receiving raw `Argument`s.
    pub fn set_builtin_handler(
        &mut self,
        handler: impl Fn(&mut Shell, &[Argument]) -> Option<i32> + 'static,
    ) {
        self.hook = Some(Rc::new(handler));
    }

    /// Describe host-provided builtins to `whatis` using the host's inventory.
    pub fn set_builtin_handler_names(&mut self, names: Vec<OsString>) {
        self.handler_names = names.into_iter().map(OsStringExt::into_vec).collect();
    }

    pub fn flag(&self, flag: u8) -> bool {
        self.flags.contains(&flag)
    }

    pub fn set_flag(&mut self, flag: u8, enabled: bool) {
        if enabled {
            self.flags.insert(flag);
        } else {
            self.flags.remove(&flag);
        }
    }

    pub fn exited(&self) -> bool {
        matches!(self.flow, Flow::Exit | Flow::Errexit)
    }

    pub fn finish(&mut self) -> Result<i32, Error> {
        if !self.in_child && self.has_function(b"sigexit") {
            let saved_status = self.status();
            let saved_words = self.variable(b"status").unwrap_or_default();
            self.flow = Flow::Normal;
            let result = self.run_function(b"sigexit", &[]);
            self.take_data_result();
            self.remove_callable(b"sigexit");
            self.functions.remove(b"sigexit".as_slice());
            result?;
            if self.structured_data() && !matches!(self.flow, Flow::Exit | Flow::Errexit) {
                self.restore_status(saved_status, saved_words);
            }
        }
        if self.dialect == Dialect::Plan9Port
            && self.lookup(b"status").is_some_and(|words| words.len() > 1)
        {
            eprintln!("Usage: exit [status]\nExiting anyway");
        }
        Ok(self.status())
    }

    fn run_entry<T>(
        &mut self,
        operation: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.entry_depth += 1;
        let result = operation(self);
        self.entry_depth -= 1;
        // Only an outer entry can prove no temporary function arguments or
        // closure snapshots are suspended in the evaluator's call stack.
        if self.entry_depth == 0
            && let Some(state) = &mut self.structured
        {
            state.collect_functions();
        }
        result
    }

    pub fn run(&mut self, source: &[u8]) -> Result<i32, Error> {
        self.run_input(|shell| shell.run_source(source))
    }

    /// True for an unredirected simple command entered by itself.
    pub fn is_standalone_command(&self) -> bool {
        self.standalone_command
            && !self.in_child
            && self.function_depth == 0
            && self.entry_depth == 1
    }

    pub fn in_data_pipe(&self) -> bool {
        self.data_pipe_stage
    }

    /// Run an already expanded command, preserving its original argument boundaries.
    pub fn run_words(&mut self, args: &[OsString]) -> Result<i32, Error> {
        let words = args
            .iter()
            .map(|arg| Word {
                span: 0..0,
                kind: WordKind::Literal(arg.as_bytes().to_vec(), true),
            })
            .collect();
        let label = args
            .iter()
            .map(|arg| format::quote_word(arg.as_bytes()))
            .collect::<Vec<_>>()
            .join(&b' ');
        self.run_input(|shell| {
            shell.reap();
            shell.conditional = None;
            let previous = std::mem::replace(
                &mut shell.current_source,
                String::from_utf8_lossy(&label).into_owned(),
            );
            let result = shell.eval_list(&[Command::Simple(words, Vec::new())], &mut None);
            shell.current_source = previous;
            result
        })
    }

    /// Run an editor utility with foreground job control and preserve the shell status.
    pub fn run_foreground_utility(&mut self, args: &[OsString]) -> Result<i32, Error> {
        let words = self.vars.get(b"status".as_slice()).cloned();
        self.test_depth += 1;
        self.utility_depth += 1;
        let result = self.run_words(args);
        self.utility_depth -= 1;
        self.test_depth -= 1;
        self.restore(b"status".to_vec(), words);
        result
    }

    /// Run an isolated evaluator as one foreground job, with a private result file.
    pub fn run_foreground_callback(
        &mut self,
        command: String,
        evaluate: impl FnOnce(&mut Shell, &mut File) -> io::Result<()>,
    ) -> io::Result<Option<File>> {
        // SAFETY: `tmpfile()` takes no pointers and returns either null or a valid `FILE*`.
        let temporary = unsafe { libc::tmpfile() };
        if temporary.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `temporary` is non-null and stays open until `fclose` below.
        let duplicated = crate::unix::dup_above_cloexec(unsafe { libc::fileno(temporary) }, 3);
        // SAFETY: `temporary` was created by `tmpfile()` and is closed exactly once here.
        unsafe { libc::fclose(temporary) };
        let fd =
            duplicated?.ok_or_else(|| io::Error::other("temporary file descriptor invalid"))?;
        let mut output = File::from(fd);
        let jobs = self
            .jobs
            .as_ref()
            .ok_or_else(|| io::Error::other("foreground job control unavailable"))?;
        let mut launch = jobs.prepare_launch()?;
        // SAFETY: `rcrs` runs shell evaluation strictly single-threaded in the
        // standalone CLI (with `--lsp` separated before any `Shell` exists),
        // and the child exits immediately via `crate::unix::run_in_child`.
        let pid = match unsafe { crate::unix::fork_single_threaded() }? {
            crate::unix::ForkResult::Child => crate::unix::run_in_child(|| {
                let ok = launch
                    .in_child()
                    .and_then(|()| {
                        self.detach_interactive();
                        evaluate(self, &mut output)
                    })
                    .is_ok();
                let _ = io::stdout().flush();
                let _ = io::stderr().flush();
                i32::from(!ok)
            }),
            crate::unix::ForkResult::Parent(pid) => pid,
        };
        launch.add_child(pid)?;
        let result = self.jobs.as_mut().unwrap().start(launch, command, false)?;
        if !matches!(result, Started::Foreground(outcomes) if outcomes == [WaitOutcome::Exited(0)])
        {
            return Ok(None);
        }
        output.rewind()?;
        Ok(Some(output))
    }

    fn run_input(
        &mut self,
        operation: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<i32, Error> {
        self.run_entry(|shell| {
            shell.take_data_result();
            let result = operation(shell);
            if shell.entry_depth == 1 && matches!(shell.flow, Flow::Interrupted(_)) {
                shell.flow = Flow::Normal;
            }
            if let Err(error) = result {
                shell.take_data_result();
                if shell.structured_data() {
                    shell.set_status(1);
                }
                return Err(error);
            }
            if !shell.status_success() {
                shell.take_data_result();
            }
            shell.discard_script_result();
            Ok(shell.status())
        })
    }

    fn run_source(&mut self, source: &[u8]) -> Result<(), Error> {
        let source = if self.dialect == Dialect::Rakitzis && source.contains(&0) {
            let mut line = 1;
            let mut previous_warning = 0;
            Cow::Owned(
                source
                    .iter()
                    .filter_map(|byte| match *byte {
                        0 => {
                            if line != previous_warning {
                                eprintln!("rc: line {line}: warning: null character ignored");
                                previous_warning = line;
                            }
                            None
                        }
                        b'\n' => {
                            line += 1;
                            Some(*byte)
                        }
                        _ => Some(*byte),
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            Cow::Borrowed(source)
        };
        let command = syntax::parse_with_data(&source, self.dialect, self.structured_data())?;
        self.reap();
        let previous_source = std::mem::replace(
            &mut self.current_source,
            String::from_utf8_lossy(&source).trim().to_owned(),
        );
        let standalone = previous_source.is_empty()
            && match &command {
                Command::List(commands) => {
                    matches!(commands.as_slice(), [Command::Simple(_, redirects)] if redirects.is_empty())
                }
                Command::Simple(_, redirects) => redirects.is_empty(),
                _ => false,
            };
        let previous_standalone = std::mem::replace(&mut self.standalone_command, standalone);
        let result = if let Command::List(commands) = &command {
            let mut conditional = self.conditional.take();
            let result = self.eval_list(commands, &mut conditional);
            self.conditional = conditional;
            result
        } else {
            self.eval(&command)
        };
        self.current_source = previous_source;
        self.standalone_command = previous_standalone;
        result
    }

    pub fn run_function(&mut self, name: &[u8], args: &[OsString]) -> Result<Option<i32>, Error> {
        if self.structured_data() {
            return self.run_entry(|shell| {
                let args = args.iter().cloned().map(Argument::Word).collect();
                let called = shell.call_data_name(name, args)?;
                Ok(called.then_some(shell.status()))
            });
        }
        if !self.has_function(name) {
            return Ok(None);
        }
        self.call_function(
            name,
            args.iter().map(|arg| arg.as_bytes().to_vec()).collect(),
        )?;
        Ok(Some(self.status()))
    }

    pub fn capture_function(
        &mut self,
        name: &[u8],
        args: &[OsString],
    ) -> Result<Option<Vec<u8>>, Error> {
        if self.structured_data() {
            if !self.has_function(name) {
                return Ok(None);
            }
            let words = std::iter::once(name)
                .chain(args.iter().map(|word| word.as_bytes()))
                .map(|bytes| Word {
                    span: 0..0,
                    kind: WordKind::Literal(bytes.to_vec(), true),
                })
                .collect();
            let (mut output, status) = self.capture(&Command::Simple(words, Vec::new()))?;
            if status.code() != 0 {
                return Ok(None);
            }
            if output.last() == Some(&b'\n') {
                output.pop();
            }
            return Ok(Some(output));
        }
        let Some(body) = self.functions.get(name).cloned() else {
            return Ok(None);
        };
        let args = args.iter().map(|arg| arg.as_bytes().to_vec()).collect();
        let previous = self.vars.insert(b"*".to_vec(), args);
        let result = self.capture(&body);
        self.restore(b"*".to_vec(), previous);
        let (mut output, status) = result?;
        if status.code() != 0 {
            return Ok(None);
        }
        if output.last() == Some(&b'\n') {
            output.pop();
        }
        Ok(Some(output))
    }

    fn lookup(&self, name: &[u8]) -> Option<Values> {
        let (resolved, _) = self.resolve_name(name, false);
        let name = resolved.as_slice();
        if name != b"0"
            && let Ok(number) = std::str::from_utf8(name).unwrap_or("").parse::<usize>()
        {
            return Some(
                self.vars
                    .get(b"*".as_slice())
                    .and_then(|args| args.get(number.saturating_sub(1)))
                    .cloned()
                    .into_iter()
                    .collect(),
            );
        }
        // The canonical classic Rakitzis binding retains the raw truth of
        // explicit statuses. Only the variable expansion projects its display.
        if name == b"status" && self.dialect == Dialect::Rakitzis && !self.structured_data() {
            return self.vars.get(name).map(|words| {
                words
                    .iter()
                    .map(|word| classic_rakitzis_status_word(word))
                    .collect()
            });
        }
        self.vars.get(name).cloned()
    }

    fn restore(&mut self, name: Bytes, previous: Option<Values>) {
        if let Some(value) = previous {
            self.vars.insert(name, value);
        } else {
            self.vars.remove(&name);
        }
    }

    fn assign(&mut self, name: Bytes, values: Values) {
        if let Some(state) = &mut self.structured {
            state.bindings.remove(&name);
            if name == b"path" {
                state.bindings.remove(b"PATH".as_slice());
            } else if name == b"PATH" {
                state.bindings.remove(b"path".as_slice());
            }
        }
        if name == b"path" {
            self.vars.insert(b"PATH".to_vec(), vec![values.join(&b':')]);
        } else if name == b"PATH" {
            self.vars.insert(
                b"path".to_vec(),
                values
                    .join(&b':')
                    .split(|&c| c == b':')
                    .map(<[u8]>::to_vec)
                    .collect(),
            );
        }
        self.vars.insert(name, values);
    }

    fn update_status(&mut self, outcomes: Vec<Outcome>) {
        self.last_substitution_failure = None;
        self.last_runtime_error = None;
        let values = outcomes
            .into_iter()
            .map(|outcome| self.report_outcome(outcome))
            .collect();
        self.assign_pipeline_status(values);
    }

    fn report_outcome(&self, outcome: Outcome) -> Bytes {
        match outcome {
            Outcome::Exit(0) if self.dialect == Dialect::Plan9Port => Vec::new(),
            Outcome::Exit(code) => code.to_string().into_bytes(),
            Outcome::Signal {
                signal,
                pid,
                core_dump,
            } => match self.dialect {
                Dialect::Plan9Port => {
                    let mut status = plan9_signal_status(signal);
                    if core_dump {
                        status.push_str(" (core dumped)");
                    }
                    if !self.structured_data()
                        && let Some(pid) = pid
                    {
                        eprintln!("{pid}: {status}");
                    }
                    status.into_bytes()
                }
                Dialect::Rakitzis => {
                    if !self.structured_data()
                        && pid.is_some()
                        && (core_dump || !matches!(signal, libc::SIGINT | libc::SIGPIPE))
                    {
                        let message = rakitzis_signal_message(signal);
                        let suffix = if core_dump { "--core dumped" } else { "" };
                        eprintln!("{message}{suffix}");
                    }
                    let mut status = known_signal_name(signal)
                        .map_or_else(|| format!("-{signal}"), str::to_owned);
                    if core_dump {
                        status.push_str("+core");
                    }
                    status.into_bytes()
                }
            },
        }
    }

    fn assign_pipeline_status(&mut self, values: Values) {
        let values = if self.dialect == Dialect::Plan9Port {
            vec![values.join(&b'|')]
        } else {
            values
        };
        self.assign(b"status".to_vec(), values);
    }

    pub fn set_status(&mut self, code: i32) {
        self.update_status(vec![Outcome::Exit(code)])
    }

    fn explicit_status(&mut self, args: &[Bytes]) {
        match self.dialect {
            Dialect::Plan9Port => {
                if args.len() > 1 {
                    eprintln!("Usage: exit [status]\nExiting anyway");
                }
                self.assign(b"status".to_vec(), vec![args[0].clone()]);
                self.last_substitution_failure = None;
                self.last_runtime_error = None;
            }
            Dialect::Rakitzis => {
                match parse_status(args.iter().map(Vec::as_slice), self.structured_data()) {
                    Ok(words) => {
                        self.assign(b"status".to_vec(), words);
                        self.last_substitution_failure = None;
                        self.last_runtime_error = None;
                    }
                    Err(error) => {
                        eprintln!("{}", error.message);
                        self.set_status(1);
                    }
                }
            }
        }
    }

    fn errexit(&mut self) {
        if self.flags.contains(&b'e')
            && !self.status_success()
            && self.test_depth == 0
            && matches!(self.flow, Flow::Normal)
        {
            self.flow = Flow::Errexit;
        }
    }

    fn eval(&mut self, command: &Command) -> Result<(), Error> {
        self.eval_mode(command, false)
    }

    fn eval_mode(&mut self, command: &Command, bind_result: bool) -> Result<(), Error> {
        self.eval_output(command, bind_result, None)
    }

    fn eval_output(
        &mut self,
        command: &Command,
        bind_result: bool,
        output: Option<&ByteOutputBoundary>,
    ) -> Result<(), Error> {
        self.take_data_result();
        self.last_substitution_failure = None;
        self.last_runtime_error = None;
        if self.check_interrupt() {
            return Ok(());
        }
        let resource_base = self.substitutions.len();
        self.result_consumers += usize::from(bind_result);
        let result = self
            .eval_inner(command, bind_result, output)
            .and_then(|()| match (command, output) {
                (
                    Command::List(..)
                    | Command::Simple(..)
                    | Command::Redirect(..)
                    | Command::DataPipe(..),
                    _,
                )
                | (_, None) => Ok(()),
                (_, Some(output)) => self.apply_byte_result(output),
            });
        self.result_consumers -= usize::from(bind_result);
        let interrupted = self.check_interrupt();
        for (pid, descriptor) in self.substitutions.drain(resource_base..) {
            drop(descriptor);
            if interrupted {
                let _ = crate::unix::kill_process_group(pid, libc::SIGKILL);
                let _ = crate::unix::kill_process(pid, libc::SIGKILL);
                crate::unix::reap_blocking(pid);
            } else {
                self.children.push((pid, None));
            }
        }
        let result = self.finish_runtime_failure(result);
        if bind_result {
            return result;
        }
        self.finish_expansion(result)
    }

    pub(super) fn check_interrupt(&mut self) -> bool {
        if matches!(self.flow, Flow::Interrupted(_)) {
            return true;
        }
        if self.parent_pipeline_stage
            && let Some(signal) = jobs::pipeline_interrupt()
        {
            self.trigger_interrupt(signal);
            return true;
        }
        if self.interactive && jobs::take_interactive_interrupt() {
            self.trigger_interrupt(libc::SIGINT);
            return true;
        }
        false
    }

    fn trigger_interrupt(&mut self, signal: i32) {
        self.flow = Flow::Interrupted(signal);
        self.update_status(vec![Outcome::signal(signal)]);
        self.take_data_result();
    }

    pub(super) fn has_pending_trap(&self) -> bool {
        jobs::has_pending_traps()
    }

    pub(super) fn handle_read_interrupt(&mut self) -> Result<bool, Error> {
        if self.check_interrupt() {
            return Ok(true);
        }
        if let Some(sig) = jobs::peek_pending_trap() {
            self.update_status(vec![Outcome::signal(sig)]);
            self.dispatch_signal_traps()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn finish_runtime_failure(&mut self, result: Result<(), Error>) -> Result<(), Error> {
        if self.check_interrupt() {
            return Ok(());
        }
        if let Err(error) = &result {
            self.take_data_result();
            if self.structured_data()
                && let Some(failure) = error.runtime_failure
            {
                if failure == RuntimeFailure::Generic {
                    eprintln!("rcrs: {error}");
                    self.set_status(1);
                    self.last_runtime_error = Some(error.clone());
                }
                self.errexit();
                return Ok(());
            }
        } else if !self.status_success() {
            self.take_data_result();
        }
        result
    }

    fn finish_expansion(&mut self, result: Result<(), Error>) -> Result<(), Error> {
        if let Err(error) = &result
            && let Some(outcome) = error.substitution_failure
        {
            if !error.message.is_empty() {
                eprintln!("rcrs: {error}");
            }
            self.take_data_result();
            self.update_status(vec![outcome]);
            self.last_substitution_failure = Some(outcome);
            self.errexit();
            return Ok(());
        }
        result
    }

    fn check_writable(&self, name: &[u8]) -> Result<(), Error> {
        if self.structured_data() && SEPARATORS.iter().any(|(key, _)| *key == name) {
            return Err(Error::runtime(format!(
                "{} is read-only",
                String::from_utf8_lossy(name)
            )));
        }
        Ok(())
    }

    fn check_function_name(&self, name: &[u8]) -> Result<(), Error> {
        if self.structured_data() && namespaces::is_library_name(name) {
            return Err(Error::runtime(format!(
                "{} belongs to the native library",
                super::display_text(name)
            )));
        }
        Ok(())
    }

    fn eval_inner(
        &mut self,
        command: &Command,
        bind_result: bool,
        output: Option<&ByteOutputBoundary>,
    ) -> Result<(), Error> {
        match command {
            Command::List(commands) => self.eval_list_output(commands, &mut None, output)?,
            Command::Simple(words, redirects) => {
                self.eval_simple(words, redirects, false, bind_result, output)?
            }
            Command::DataPipe(..) => self.eval_data_pipe(command, output)?,
            Command::Namespace(name, body) => self.namespace_group(name, body, bind_result)?,
            Command::Assign(name, value, body) => {
                if !self.structured_data() && self.expand(name)?.is_empty() {
                    return Err(Error::runtime("null variable name"));
                }
                let name = self.name(name)?;
                let name = self.definition_name(name, false);
                self.check_writable(&name)?;
                if self.structured_data() {
                    return self.data_assignment(name, value, body.as_deref());
                }
                let values = self.arguments(std::slice::from_ref(value))?;
                if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                    return Ok(());
                }
                if self.dialect == Dialect::Rakitzis && name == b"status" {
                    // Classic Rakitzis computes $status from its process status list.
                    // An assignment cannot shadow that special binding.
                    if let Some(body) = body {
                        self.eval(body)?;
                    }
                    return Ok(());
                }
                if let Some(body) = body
                    && !only_assignments(body)
                {
                    let old = self.vars.get(&name).cloned();
                    let other_key = match name.as_slice() {
                        b"path" => Some(b"PATH".to_vec()),
                        b"PATH" => Some(b"path".to_vec()),
                        _ => None,
                    };
                    let other = other_key.map(|key| {
                        let value = self.vars.get(&key).cloned();
                        (key, value)
                    });
                    self.assign(name.clone(), values);
                    let result = self.eval(body);
                    if self.restore_temporary_status(&name) {
                        self.restore(name, old);
                    }
                    if let Some((key, value)) = other {
                        self.restore(key, value);
                    }
                    result?;
                } else {
                    if self.flags.contains(&b'x') {
                        let _ = write_variable(&mut io::stderr().lock(), &name, &values);
                    }
                    self.assign(name, values);
                    if let Some(body) = body {
                        self.eval(body)?;
                    }
                    self.errexit();
                }
            }
            Command::Redirect(body, redirects) => {
                let saved = self.redirect(redirects)?;
                if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                    drop(saved);
                    return Ok(());
                }
                let output = self.redirected_output(redirects, output);
                let result = if self.redirect_runs_in_child(bind_result) {
                    self.eval_redirected_child(body, output.is_some())
                } else {
                    self.eval_output(body, bind_result, output)
                };
                drop(saved);
                result?;
            }
            Command::If(test, yes, no) => {
                let truth = self.test(test)?;
                if !matches!(self.flow, Flow::Normal) {
                    return Ok(());
                }
                if truth {
                    self.eval(yes)?;
                } else if let Some(no) = no {
                    self.eval(no)?;
                }
            }
            Command::IfNot(_) => return Err(Error::eval("if not without preceding if")),
            Command::For(name, values, body) => {
                let name = self.name(name)?;
                let name = self.definition_name(name, false);
                self.check_writable(&name)?;
                let values = match values {
                    Some(words) => self.iteration_arguments(words)?,
                    None => self.lookup_slots(b"*").unwrap_or_else(|| {
                        self.vars[b"*".as_slice()]
                            .iter()
                            .cloned()
                            .map(|word| Argument::Word(OsString::from_vec(word)))
                            .collect()
                    }),
                };
                self.loop_depth += 1;
                let result = (|| {
                    for value in values {
                        if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                            break;
                        }
                        self.dispatch_signal_traps()?;
                        if self.end_iteration() {
                            break;
                        }
                        if self.structured_data() {
                            self.validate_status_slots(&name, std::slice::from_ref(&value))?;
                            self.assign_slots(name.clone(), vec![value]);
                        } else if self.dialect != Dialect::Rakitzis || name != b"status" {
                            self.assign(name.clone(), vec![value.bytes()?.to_vec()]);
                        }
                        self.eval(body)?;
                        self.dispatch_signal_traps()?;
                        if self.end_iteration() {
                            break;
                        }
                    }
                    Ok::<_, Error>(())
                })();
                self.loop_depth -= 1;
                result?;
            }
            Command::While(test, body) => {
                self.loop_depth += 1;
                let result = (|| {
                    loop {
                        if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                            break;
                        }
                        self.dispatch_signal_traps()?;
                        if self.end_iteration() {
                            break;
                        }
                        let truth = self.test(test)?;
                        self.dispatch_signal_traps()?;
                        if self.end_iteration() {
                            break;
                        }
                        if !truth || !matches!(self.flow, Flow::Normal) {
                            break;
                        }
                        self.eval(body)?;
                        self.dispatch_signal_traps()?;
                        if self.end_iteration() {
                            break;
                        }
                    }
                    Ok::<_, Error>(())
                })();
                self.loop_depth -= 1;
                result?;
            }
            Command::Switch(subject, commands) => {
                let values = self.byte_fields(subject)?;
                if self.check_interrupt() {
                    return Ok(());
                }
                for (index, command) in commands.iter().enumerate() {
                    if self.check_interrupt() {
                        break;
                    }
                    let Some(words) = case_patterns(command) else {
                        continue;
                    };
                    let patterns = self.word_fields(words)?;
                    if self.check_interrupt() {
                        break;
                    }
                    if values.iter().any(|value| {
                        patterns
                            .iter()
                            .any(|pattern| matches_pattern(&value.bytes, pattern))
                    }) {
                        let body = &commands[index + 1..];
                        let end = body
                            .iter()
                            .position(|command| case_patterns(command).is_some())
                            .unwrap_or(body.len());
                        self.eval_list(&body[..end], &mut None)?;
                        break;
                    }
                }
            }
            Command::Function(names, body, _) => {
                let names = self.arguments(names)?;
                if names.is_empty() || names.iter().any(Vec::is_empty) {
                    return Err(Error::runtime("null function name"));
                }
                let names: Vec<_> = names
                    .into_iter()
                    .map(|name| self.definition_name(name, true))
                    .collect();
                for name in &names {
                    self.check_function_name(name)?;
                }
                for name in names {
                    self.invalid_functions.remove(&name);
                    if let Some(body) = body {
                        let action = if matches!(body.as_ref(), Command::List(cmds) if cmds.is_empty())
                        {
                            SignalAction::Ignore
                        } else {
                            SignalAction::Trap
                        };
                        self.set_signal_handler(&name, action)?;
                        if self.structured_data() {
                            self.define_callable(name, (**body).clone());
                        } else {
                            self.functions.insert(name, (**body).clone());
                        }
                    } else {
                        self.set_signal_handler(&name, SignalAction::Default)?;
                        self.remove_callable(&name);
                        self.functions.remove(&name);
                    }
                }
                if self.dialect == Dialect::Rakitzis {
                    self.set_status(0);
                }
            }
            Command::NameFunction(name, value, _) => {
                let name = self.name(name)?;
                if name.is_empty() {
                    return Err(Error::runtime("null function name"));
                }
                let name = self.definition_name(name, true);
                self.check_function_name(&name)?;
                self.name_callable(name, value)?;
            }
            Command::Match(subject, patterns) => {
                let values = self.arguments(std::slice::from_ref(subject))?;
                if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                    return Ok(());
                }
                let patterns = self.word_fields(patterns)?;
                if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                    return Ok(());
                }
                let matched = if values.is_empty() {
                    patterns.is_empty()
                        || patterns.iter().any(|pattern| {
                            !pattern.bytes.is_empty()
                                && pattern.bytes.iter().all(|byte| *byte == b'*')
                                && pattern.wild.iter().all(|bit| *bit)
                        })
                } else {
                    values.iter().any(|value| {
                        patterns
                            .iter()
                            .any(|pattern| matches_pattern(value, pattern))
                    })
                };
                if self.dialect == Dialect::Plan9Port && !matched {
                    self.restore_status(1, vec!["no match".into()]);
                } else {
                    self.set_status(i32::from(!matched));
                }
                self.errexit();
            }
            Command::And(a, b) => {
                if self.test_status(a)? && matches!(self.flow, Flow::Normal) {
                    self.eval(b)?;
                }
            }
            Command::Or(a, b) => {
                if !self.test_status(a)? && matches!(self.flow, Flow::Normal) {
                    self.eval(b)?;
                }
            }
            Command::Not(body) => {
                let truth = self.test(body)?;
                if !matches!(self.flow, Flow::Normal) {
                    return Ok(());
                }
                if self.dialect == Dialect::Plan9Port && truth {
                    self.restore_status(1, vec!["false".into()]);
                } else {
                    self.set_status(i32::from(truth));
                }
            }
            Command::Subshell(body) => {
                if self.jobs.is_some() {
                    self.run_job(body, false)?;
                } else {
                    let child = self.fork_eval(body, || Ok(()))?;
                    self.wait_child_and_record(child)?;
                }
                self.errexit();
            }
            Command::Background(body) => {
                if self.jobs.is_some() {
                    self.run_job(body, true)?;
                } else {
                    let child = self.fork_eval(body, || {
                        // POSIX XCU 2.11: non-job-control asynchronous commands ignore SIGINT/SIGQUIT.
                        unsafe {
                            libc::signal(libc::SIGINT, libc::SIG_IGN);
                            libc::signal(libc::SIGQUIT, libc::SIG_IGN);
                        }
                        Ok(())
                    })?;
                    self.children.push((child, None));
                    self.assign(b"apid".to_vec(), vec![child.to_string().into_bytes()]);
                    let pids = self
                        .children
                        .iter()
                        .map(|entry| entry.0.to_string().into_bytes())
                        .collect();
                    self.assign(b"apids".to_vec(), pids);
                }
            }
            Command::Pipe(..) => {
                self.pipeline(command, bind_result)?;
                if self.structured_data() || self.dialect == Dialect::Rakitzis {
                    self.errexit();
                }
            }
        }
        Ok(())
    }

    fn redirect_runs_in_child(&self, bind_result: bool) -> bool {
        self.dialect == Dialect::Rakitzis
            && !self.in_child
            && !self.parent_pipeline_stage
            && (self.result_consumers == 0 || self.data_pipe_stage)
            && !bind_result
    }

    fn eval_redirected_child(
        &mut self,
        command: &Command,
        apply_output: bool,
    ) -> Result<(), Error> {
        self.eval_redirected_child_with(apply_output, |shell, output| {
            shell.eval_child_command(command, output)
        })
    }

    fn eval_redirected_child_with(
        &mut self,
        apply_output: bool,
        run: impl FnOnce(&mut Self, Option<&ByteOutputBoundary>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.jobs.is_some() {
            self.run_job_output_with(false, apply_output, run)
        } else if apply_output {
            let child = self.fork_run_output(|_| Ok(Some(ByteOutputBoundary::Redirect)), run)?;
            self.wait_child_and_record(child)
        } else {
            let child = self.fork_run_output(|_| Ok(None), run)?;
            self.wait_child_and_record(child)
        }
    }

    fn eval_simple(
        &mut self,
        words: &[Word],
        redirects: &Redirections,
        tail: bool,
        bind_result: bool,
        output: Option<&ByteOutputBoundary>,
    ) -> Result<(), Error> {
        if self.structured_data() {
            let args = self.typed_arguments(words)?;
            if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                return Ok(());
            }
            let mut saved = self.redirect(redirects)?;
            if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                drop(saved);
                return Ok(());
            }
            let output = self.redirected_output(redirects, output);
            if matches!(args.as_slice(), [Argument::Word(command)] if command == "exec") {
                saved.commit();
            } else if !redirects.is_empty() && self.redirect_runs_in_child(bind_result) {
                self.eval_redirected_child_with(output.is_some(), |shell, output| {
                    let result = shell.execute_data(&args, output.is_none());
                    let result = shell.finish_runtime_failure(result);
                    let result = result.and_then(|()| {
                        if let Some(output) = output {
                            let result = shell.apply_byte_result(output);
                            shell.finish_runtime_failure(result)?;
                        }
                        shell.errexit();
                        Ok(())
                    });
                    shell.finish_expansion(result)
                })?;
            } else {
                let result = self.execute_data(&args, tail && output.is_none());
                self.finish_runtime_failure(result)?;
                if let Some(output) = output {
                    let result = self.apply_byte_result(output);
                    self.finish_runtime_failure(result)?;
                }
            }
            drop(saved);
            self.errexit();
            return Ok(());
        }
        let args = self.arguments(words)?;
        if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
            return Ok(());
        }
        let mut saved = self.redirect(redirects)?;
        if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
            drop(saved);
            return Ok(());
        }
        let result = if args.as_slice() == [b"exec"] {
            saved.commit();
            Ok(())
        } else if !redirects.is_empty() && self.redirect_runs_in_child(bind_result) {
            self.eval_redirected_child_with(false, |shell, _| {
                let result = shell.execute(&args, true);
                let result = shell.finish_runtime_failure(result);
                let result = shell.finish_expansion(result);
                if result.is_ok() {
                    shell.errexit();
                }
                result
            })
        } else {
            self.execute(&args, tail)
        };
        drop(saved);
        result?;
        self.errexit();
        Ok(())
    }

    pub(super) fn set_signal_handler(
        &mut self,
        name: &[u8],
        action: SignalAction,
    ) -> Result<(), Error> {
        let Some(signal) = [
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGALRM,
            libc::SIGTERM,
            libc::SIGUSR1,
            libc::SIGUSR2,
        ]
        .into_iter()
        .find(|signal| signal_name(*signal).as_bytes() == name) else {
            return Ok(());
        };
        jobs::set_user_signal(signal, action)?;
        match action {
            SignalAction::Default => {
                self.signal_functions.remove(&signal);
            }
            SignalAction::Ignore | SignalAction::Trap => {
                self.signal_functions.insert(signal);
            }
        }
        Ok(())
    }

    pub(super) fn dispatch_signal_traps(&mut self) -> Result<(), Error> {
        let mut pending = jobs::take_pending_traps();
        if pending == 0 {
            return Ok(());
        }
        let previous_status = self.binding(b"status");
        let previous_data = self.take_data_result_with_display();
        let previous_sub_failure = self.last_substitution_failure;
        let previous_runtime_error = self.last_runtime_error.clone();
        while pending != 0 {
            let signal = pending.trailing_zeros();
            pending &= pending - 1;
            let name = signal_name(signal as i32);
            if self.has_function(name.as_bytes()) {
                let result = self.run_function(name.as_bytes(), &[]);
                self.take_data_result();
                result?;
                if !matches!(self.flow, Flow::Normal) {
                    break;
                }
            }
        }
        if !matches!(self.flow, Flow::Exit | Flow::Errexit) {
            self.restore_binding(b"status".to_vec(), previous_status);
            self.last_substitution_failure = previous_sub_failure;
            self.last_runtime_error = previous_runtime_error;
        }
        if matches!(self.flow, Flow::Normal)
            && let Some((value, display)) = previous_data
        {
            self.set_data_result_with_display(value, display);
        }
        Ok(())
    }

    fn eval_list(
        &mut self,
        commands: &[Command],
        conditional: &mut Option<bool>,
    ) -> Result<(), Error> {
        self.eval_list_output(commands, conditional, None)
    }

    fn eval_list_output(
        &mut self,
        commands: &[Command],
        conditional: &mut Option<bool>,
        output: Option<&ByteOutputBoundary>,
    ) -> Result<(), Error> {
        for (index, command) in commands.iter().enumerate() {
            let output = output.filter(|_| index + 1 == commands.len());
            if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                break;
            }
            // A skipped if-not branch is part of the preceding conditional.
            if matches!(command, Command::IfNot(_)) && *conditional == Some(true) {
                *conditional = None;
                continue;
            }
            self.take_data_result();
            match command {
                Command::If(test, yes, no) => {
                    let truth = self.test(test)?;
                    if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                        break;
                    }
                    *conditional = no.is_none().then_some(truth);
                    if truth {
                        self.eval_output(yes, false, output)?;
                    } else if let Some(no) = no {
                        self.eval_output(no, false, output)?;
                    }
                }
                Command::IfNot(body) => {
                    if conditional
                        .take()
                        .ok_or_else(|| Error::eval("if not without preceding if"))?
                    {
                        continue;
                    }
                    self.eval_output(body, false, output)?;
                }
                _ => {
                    *conditional = None;
                    self.eval_output(command, false, output)?;
                }
            }
            self.dispatch_signal_traps()?;
            if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                break;
            }
        }
        Ok(())
    }

    fn end_iteration(&mut self) -> bool {
        match self.flow {
            Flow::Continue => {
                self.flow = Flow::Normal;
                false
            }
            Flow::Break => {
                self.flow = Flow::Normal;
                true
            }
            Flow::Normal => false,
            _ => true,
        }
    }

    fn test(&mut self, command: &Command) -> Result<bool, Error> {
        let truth = self.test_status(command)?;
        if matches!(self.flow, Flow::Normal) {
            self.take_data_result();
        }
        Ok(truth)
    }

    fn test_status(&mut self, command: &Command) -> Result<bool, Error> {
        self.test_depth += 1;
        let result = self.eval(command);
        self.test_depth -= 1;
        result?;
        Ok(self.status_success())
    }

    fn name(&mut self, word: &Word) -> Result<Bytes, Error> {
        let mut fields = self.strict_byte_fields(word)?;
        if fields.len() != 1 {
            let message = if fields.is_empty() {
                "null variable name"
            } else {
                "variable name must be one word"
            };
            return Err(Error::runtime_at(word.span.clone(), message));
        }
        let field = fields.remove(0);
        field.check_word()?;
        Ok(field.bytes)
    }

    fn fields(&mut self, words: &[Word]) -> Result<Vec<Field>, Error> {
        let mut fields = Vec::new();
        for word in words {
            if self.check_interrupt() {
                break;
            }
            fields.extend(self.expand(word)?);
        }
        Ok(fields)
    }

    fn word_fields(&mut self, words: &[Word]) -> Result<Vec<Field>, Error> {
        let mut fields = Vec::new();
        for word in words {
            if self.check_interrupt() {
                break;
            }
            fields.extend(self.byte_fields(word)?);
        }
        Ok(fields)
    }

    // Concatenation and computed names do not acquire automatic recursive
    // projection merely because their components use the rc word machinery.
    fn strict_byte_fields(&mut self, word: &Word) -> Result<Vec<Field>, Error> {
        let mut fields = Vec::new();
        for field in self.expand(word)? {
            if let Some(Value::Vector(items)) = field.value {
                for item in items {
                    let bytes = match item {
                        Value::String(text) => text.into_bytes(),
                        Value::Bytes(bytes) => bytes,
                        _ => {
                            return Err(Error::runtime(
                                "structured value requires explicit word projection",
                            ));
                        }
                    };
                    fields.push(Field::new(bytes, false));
                }
            } else {
                field.check_word()?;
                fields.push(field);
            }
        }
        Ok(fields)
    }

    fn byte_fields(&mut self, word: &Word) -> Result<Vec<Field>, Error> {
        let mut fields = Vec::new();
        for field in self.expand(word)? {
            if let Some(value) = field.value {
                fields.extend(
                    crate::data::operations::project(&value)
                        .map_err(Error::runtime)?
                        .into_iter()
                        .map(|word| Field::new(word, false)),
                );
            } else {
                field.check_word()?;
                fields.push(field);
            }
        }
        Ok(fields)
    }

    fn arguments(&mut self, words: &[Word]) -> Result<Values, Error> {
        let dotfiles = self.dialect == Dialect::Plan9Port;
        Ok(self
            .word_fields(words)?
            .into_iter()
            .flat_map(|field| glob(field, dotfiles))
            .collect())
    }

    fn expand(&mut self, word: &Word) -> Result<Vec<Field>, Error> {
        let mut fields = match &word.kind {
            WordKind::ResultGroup(_) => return Err(Error::eval("result group outside assignment")),
            WordKind::Literal(text, quoted) => vec![Field::new(text.clone(), !quoted)],
            WordKind::Home(suffix) => {
                let prefix = self
                    .home_path()?
                    .map_or_else(|| b"~".to_vec(), OsStringExt::into_vec);
                vec![Field::new(prefix, false).concat(Field::new(suffix.clone(), true))]
            }
            WordKind::List(words) => self.fields(words)?,
            WordKind::Vector(words) => {
                let arguments = self.typed_arguments(words)?;
                vec![Field::typed(structured::list_value(arguments))]
            }
            WordKind::Dict(pairs) => vec![Field::typed(self.dictionary(pairs)?)],
            WordKind::Scalar(scalar) => vec![Field::typed(scalar_to_value(scalar))],
            WordKind::Lambda(body) => vec![Field::typed(self.lambda(body))],
            WordKind::Unpack(mode, operand) => self.unpack(*mode, operand)?,
            WordKind::Concat(left, right) => {
                let mut left = self.strict_byte_fields(left)?;
                let mut right = self.strict_byte_fields(right)?;
                if left.is_empty() || right.is_empty() {
                    if self.dialect == Dialect::Plan9Port && left.len() != right.len() {
                        return Err(Error::runtime("null list in concatenation"));
                    }
                    return Ok(Vec::new());
                }
                if left.len() == 1 {
                    left.resize(right.len(), left[0].clone());
                }
                if right.len() == 1 {
                    right.resize(left.len(), right[0].clone());
                }
                if left.len() != right.len() {
                    return Err(Error::runtime_at(
                        word.span.clone(),
                        "mismatched list lengths in concatenation",
                    ));
                }
                left.into_iter()
                    .zip(right)
                    .map(|(a, b)| a.concat(b))
                    .collect()
            }
            WordKind::Variable(operator, name, index) => {
                let name = self.name(name)?;
                if self.structured_data() {
                    if self.missing_alias(&name, false) {
                        return Err(Error::runtime(format!(
                            "missing imported variable member {:?}",
                            OsStr::from_bytes(&name)
                        )));
                    }
                    return self.expand_slots(
                        self.lookup_slots(&name).unwrap_or_default(),
                        *operator,
                        index.as_deref(),
                        name == b"*",
                        self.is_explicit_sequence(&name),
                    );
                }
                let mut values = self.lookup(&name).unwrap_or_default();
                if let Some(index) = index {
                    let mut selected = Vec::new();
                    for index in self.arguments(index[0].words())? {
                        select(&index, &values, &mut selected)?;
                    }
                    values = selected;
                }
                match operator {
                    Op::Count => values = vec![values.len().to_string().into_bytes()],
                    Op::Join => values = vec![values.join(&b' ')],
                    _ => {}
                }
                values
                    .into_iter()
                    .map(|bytes| Field::new(bytes, false))
                    .collect()
            }
            WordKind::Substitute(separator, body) => {
                let separator = match separator {
                    Some(_) if self.structured_data() => {
                        return Err(Error::substitution_failure(
                            Outcome::Exit(2),
                            "double backquotes are only supported in --rc-compat; bind ifs in a scoped block such as ifs=$nl { ... }",
                        ));
                    }
                    Some(word) => self.arguments(std::slice::from_ref(word))?.concat(),
                    None => self.lookup(b"ifs").unwrap_or_default().concat(),
                };
                let (mut output, status) = self.capture(body)?;
                if matches!(self.flow, Flow::Interrupted(_)) || !matches!(self.flow, Flow::Normal) {
                    return Ok(Vec::new());
                }
                let previous = self.vars.get(b"status".as_slice()).cloned();
                self.update_status(vec![status]);
                if let Some(status) = self.lookup(b"status") {
                    self.assign(b"bqstatus".to_vec(), status);
                }
                if self.structured_data() {
                    if !self.legacy_substitution && status.code() != 0 {
                        return Err(Error::substitution_failure(status, ""));
                    }
                    if !separator.contains(&0) && output.contains(&0) {
                        return Err(Error::substitution_failure(
                            Outcome::Exit(2),
                            "NUL in substitution output: bind ifs=$nul in a scoped block such as ifs=$nul { ... }",
                        ));
                    }
                } else {
                    output.retain(|&byte| byte != 0);
                }
                if self.dialect == Dialect::Rakitzis
                    && !self.flags.contains(&b'e')
                    && (!self.structured_data() || self.legacy_substitution)
                {
                    self.restore(b"status".to_vec(), previous);
                }
                if separator.is_empty() {
                    if output.is_empty() {
                        Vec::new()
                    } else {
                        vec![Field::new(output, false)]
                    }
                } else {
                    output
                        .split(|byte| separator.contains(byte))
                        .filter(|word| !word.is_empty())
                        .map(|word| Field::new(word.to_vec(), false))
                        .collect()
                }
            }
            WordKind::ProcessSubstitute(kind, body) => {
                let (read, write) = crate::unix::pipe_above(3)?;
                let (child_end, parent_end, fd) = if *kind == RedirectKind::Read {
                    (write, read, 1)
                } else {
                    (read, write, 0)
                };
                let mut parent_end = Some(parent_end);
                let mut child_end = Some(child_end);
                let child = self.fork_eval(body, || {
                    drop(parent_end.take());
                    let _ = crate::unix::set_process_group(0, 0);
                    crate::unix::install_fd(child_end.take().unwrap(), fd)
                })?;
                let _ = crate::unix::set_process_group(child, child);
                let parent_end = parent_end.take().unwrap();
                drop(child_end);
                crate::unix::make_inheritable(parent_end.as_raw_fd())?;
                let path = format!("/dev/fd/{}", parent_end.as_raw_fd()).into_bytes();
                self.substitutions.push((child, parent_end));
                vec![Field::new(path, false)]
            }
        };
        if matches!(word.kind, WordKind::List(_) | WordKind::Unpack(..)) {
            for field in &mut fields {
                field.explicit_sequence = true;
            }
        }
        Ok(fields)
    }

    fn reserve_descriptors(&mut self, fds: &[i32]) -> io::Result<i32> {
        let minimum = private_descriptor_minimum(fds.iter().copied())?;
        if let Some(jobs) = &self.jobs {
            jobs.reserve_terminal(fds, minimum)?;
        }
        if let Some(pipeline) = &self.foreground_pipeline {
            pipeline.reserve_descriptors(fds, minimum)?;
        }
        jobs::reserve_interrupt_descriptors(fds, minimum)?;
        self.saved_fds.retain(|saved| saved.strong_count() != 0);
        for saved in self.saved_fds.iter().filter_map(Weak::upgrade) {
            let mut saved = saved.borrow_mut();
            if fds.contains(&saved.as_raw_fd()) {
                *saved = crate::unix::dup_above_cloexec(saved.as_raw_fd(), minimum)?
                    .ok_or_else(|| io::Error::other("saved descriptor disappeared"))?;
            }
        }
        Ok(minimum)
    }

    fn save_descriptor(
        &mut self,
        restore: &mut RestoreFds,
        fd: i32,
        minimum: i32,
    ) -> io::Result<()> {
        restore.0.push((fd, self.snapshot_descriptor(fd, minimum)?));
        Ok(())
    }

    fn snapshot_descriptor(
        &mut self,
        fd: i32,
        minimum: i32,
    ) -> io::Result<Option<SavedDescriptor>> {
        let Some(flags) = crate::unix::descriptor_flags(fd)? else {
            return Ok(None);
        };
        let copy = crate::unix::dup_above_cloexec(fd, minimum)?
            .ok_or_else(|| io::Error::other("redirection descriptor disappeared"))?;
        let copy = Rc::new(RefCell::new(copy));
        self.saved_fds.push(Rc::downgrade(&copy));
        Ok(Some((copy, flags)))
    }

    fn redirected_output<'a>(
        &self,
        redirects: &Redirections,
        output: Option<&'a ByteOutputBoundary>,
    ) -> Option<&'a ByteOutputBoundary> {
        if !self.structured_data() || self.result_consumers != 0 {
            return None;
        }
        let stdout = redirects
            .iter()
            .rev()
            .find(|(redirect, _)| redirect.fd == 1);
        match stdout.map(|(redirect, _)| redirect.kind) {
            Some(
                RedirectKind::Write
                | RedirectKind::Append
                | RedirectKind::ReadWrite
                | RedirectKind::Dup,
            ) => Some(&ByteOutputBoundary::Redirect),
            Some(_) => None,
            None => output,
        }
    }

    fn data_producer_stdout(
        &mut self,
        output: Option<&ByteOutputBoundary>,
    ) -> Result<RestoreFds, Error> {
        let mut saved = RestoreFds(Vec::new());
        if let Some(ByteOutputBoundary::Pipe(caller)) = output {
            let minimum = self.reserve_descriptors(&[1])?;
            self.save_descriptor(&mut saved, 1, minimum)?;
            if let Some((fd, _)) = caller {
                crate::unix::replace_fd(fd.borrow().as_raw_fd(), 1)?;
            } else {
                crate::unix::close_fd(1);
            }
        }
        Ok(saved)
    }

    fn redirect(&mut self, redirects: &Redirections) -> Result<RestoreFds, Error> {
        let fds: Vec<_> = redirects
            .iter()
            .flat_map(|(redirect, _)| [redirect.fd, redirect.source.unwrap_or(0)])
            .collect();
        let minimum = self.reserve_descriptors(&fds)?;
        let mut saved = RestoreFds(Vec::new());
        for (redirect, word) in redirects {
            self.save_descriptor(&mut saved, redirect.fd, minimum)?;
            match redirect.kind {
                RedirectKind::Close => crate::unix::close_fd(redirect.fd),
                RedirectKind::Dup => {
                    crate::unix::replace_fd(redirect.source.unwrap(), redirect.fd)?
                }
                kind => {
                    let file = if let Some((source, quoted)) = &redirect.here {
                        let source = if *quoted {
                            source.clone()
                        } else {
                            self.expand_here(source)?
                        };
                        temp_content(&source)?
                    } else {
                        let values =
                            self.arguments(std::slice::from_ref(word.as_ref().unwrap()))?;
                        if self.check_interrupt() || !matches!(self.flow, Flow::Normal) {
                            return Ok(saved);
                        }
                        let path = match values.as_slice() {
                            [path] if kind != RedirectKind::HereString && path.contains(&0) => {
                                return Err(Error::runtime("NUL in redirection pathname"));
                            }
                            [path] => Path::new(OsStr::from_bytes(path)),
                            [] => return Err(Error::runtime("null filename in redirection")),
                            _ => return Err(Error::runtime("multi-word filename in redirection")),
                        };
                        if kind == RedirectKind::HereString {
                            temp_content(path.as_os_str().as_bytes())?
                        } else {
                            let mut options = OpenOptions::new();
                            match kind {
                                RedirectKind::Read => {
                                    options.read(true);
                                }
                                RedirectKind::Write => {
                                    options.write(true).create(true).truncate(true);
                                }
                                RedirectKind::Append => {
                                    options.append(true).create(true);
                                }
                                RedirectKind::ReadWrite => {
                                    options.read(true).write(true).create(true);
                                }
                                _ => unreachable!(),
                            }
                            options.open(path).map_err(|error| {
                                if self.dialect == Dialect::Plan9Port {
                                    let diagnostic = error.to_string();
                                    let reason = diagnostic
                                        .split(" (os error ")
                                        .next()
                                        .unwrap_or(&diagnostic);
                                    Error::runtime(format!(
                                        "{}: can't open: {reason}",
                                        super::display_text(path.as_os_str().as_bytes())
                                    ))
                                } else {
                                    Error::runtime(error.to_string())
                                }
                            })?
                        }
                    };
                    crate::unix::install_fd(file.into(), redirect.fd)?;
                }
            }
        }
        Ok(saved)
    }

    fn expand_here(&self, bytes: &[u8]) -> Result<Vec<u8>, Error> {
        let mut result = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let byte = bytes[i];
            i += 1;
            if byte != b'$' || bytes.get(i) == Some(&b'$') {
                result.push(byte);
                if byte == b'$' {
                    i += 1;
                }
                continue;
            }
            let start = i;
            while bytes
                .get(i)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b"_*".contains(b) || *b >= 128)
            {
                i += 1;
            }
            let name = &bytes[start..i];
            if self.structured_data() {
                if let Some(slots) = self.lookup_slots(name) {
                    result.extend(structured::byte_arguments(&slots)?.join(&b' '));
                }
            } else if let Some(values) = self.lookup(name) {
                result.extend(values.join(&b' '));
            }
            if bytes.get(i) == Some(&b'^') {
                i += 1;
            }
        }
        Ok(result)
    }

    fn run_job(&mut self, body: &Command, background: bool) -> Result<(), Error> {
        self.run_job_output(body, background, false)
    }

    fn run_job_output(
        &mut self,
        body: &Command,
        background: bool,
        apply_output: bool,
    ) -> Result<(), Error> {
        self.run_job_output_with(background, apply_output, |shell, output| {
            shell.eval_child_command(body, output)
        })
    }

    fn handle_foreground_sigint(&mut self, outcomes: &[WaitOutcome]) {
        if !(self.interactive || self.parent_pipeline_stage)
            || !self.jobs.as_ref().is_some_and(Jobs::has_terminal)
        {
            return;
        }
        let saw_sigint = outcomes.iter().any(|outcome| {
            matches!(
                outcome,
                WaitOutcome::Signaled {
                    signal: libc::SIGINT,
                    ..
                }
            )
        });
        if !saw_sigint {
            return;
        }
        self.apply_interactive_sigint_outcome();
    }

    fn apply_interactive_sigint_outcome(&mut self) {
        if jobs::is_user_ignored(libc::SIGINT) {
            return;
        }
        if jobs::is_sigint_trapped() {
            if self.utility_depth == 0 {
                jobs::queue_trap_signal(libc::SIGINT);
            }
        } else {
            self.trigger_interrupt(libc::SIGINT);
        }
    }

    fn wait_children_interruptible(
        &mut self,
        mut children: process::Children,
    ) -> Result<Vec<Outcome>, Error> {
        if !self.interactive && !self.parent_pipeline_stage {
            return Ok(children.wait()?);
        }
        let mut outcomes = Vec::new();
        loop {
            match children.wait_interruptible() {
                Ok(mut more) => {
                    outcomes.append(&mut more);
                    return Ok(outcomes);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if self.check_interrupt() {
                        drop(children);
                        return Ok(Vec::new());
                    }
                    if self.has_pending_trap() {
                        self.dispatch_signal_traps()?;
                        if !matches!(self.flow, Flow::Normal) {
                            drop(children);
                            return Ok(Vec::new());
                        }
                        continue;
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn wait_child_and_record(&mut self, pid: i32) -> Result<(), Error> {
        if !self.interactive && !self.parent_pipeline_stage {
            let outcome = process::wait(pid, false)?.unwrap();
            self.update_status(vec![outcome]);
            return Ok(());
        }
        let mut children = process::Children::default();
        children.add(pid);
        let outcome = loop {
            match children.wait_interruptible() {
                Ok(mut outcomes) => break outcomes.remove(0),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if self.check_interrupt() {
                        drop(children);
                        return Ok(());
                    }
                    if self.has_pending_trap() {
                        self.dispatch_signal_traps()?;
                        if !matches!(self.flow, Flow::Normal) {
                            drop(children);
                            return Ok(());
                        }
                        continue;
                    }
                }
                Err(error) => return Err(error.into()),
            }
        };
        self.update_status(vec![outcome]);
        if matches!(
            outcome,
            Outcome::Signal {
                signal: libc::SIGINT,
                ..
            }
        ) {
            self.apply_interactive_sigint_outcome();
        }
        Ok(())
    }

    fn run_job_output_with(
        &mut self,
        background: bool,
        apply_output: bool,
        run: impl FnOnce(&mut Self, Option<&ByteOutputBoundary>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let jobs = self.jobs.as_ref().unwrap();
        let mut launch = match &self.foreground_pipeline {
            Some(pipeline) if !background => pipeline.prepare_stage(jobs)?,
            _ => jobs.prepare_launch()?,
        };
        let child = self.fork_run_output(
            |_| {
                launch.in_child()?;
                Ok(apply_output.then_some(ByteOutputBoundary::Redirect))
            },
            run,
        )?;
        launch.add_child(child)?;
        if let Some(pipeline) = self.foreground_pipeline.as_mut().filter(|_| !background) {
            match pipeline.wait_stage(launch)? {
                Some(WaitOutcome::Stopped(signal)) => self.trigger_interrupt(signal),
                Some(outcome) => {
                    self.update_status(job_outcomes(vec![outcome]));
                    self.handle_foreground_sigint(&[outcome]);
                }
                None => {
                    self.check_interrupt();
                }
            }
            return Ok(());
        }
        let started =
            self.jobs
                .as_mut()
                .unwrap()
                .start(launch, self.current_source.clone(), background)?;
        match started {
            Started::Foreground(statuses) => {
                self.update_status(job_outcomes(statuses.clone()));
                self.handle_foreground_sigint(&statuses);
            }
            Started::Background { pid, .. } => {
                self.assign(b"apid".to_vec(), vec![pid.to_string().into_bytes()]);
            }
        }
        Ok(())
    }

    fn fork_eval(
        &mut self,
        body: &Command,
        setup: impl FnOnce() -> io::Result<()>,
    ) -> Result<i32, Error> {
        self.fork_eval_output(body, |_| {
            setup()?;
            Ok(None)
        })
    }

    fn eval_child_command(
        &mut self,
        body: &Command,
        output: Option<&ByteOutputBoundary>,
    ) -> Result<(), Error> {
        match body {
            Command::Simple(words, redirects) => {
                let result = self.eval_simple(words, redirects, true, false, output);
                let result = self.finish_runtime_failure(result);
                self.finish_expansion(result)
            }
            _ => self.eval_output(body, false, output),
        }
    }

    fn fork_eval_output(
        &mut self,
        body: &Command,
        setup: impl FnOnce(&mut Self) -> Result<Option<ByteOutputBoundary>, Error>,
    ) -> Result<i32, Error> {
        self.fork_run_output(setup, |shell, output| {
            shell.eval_child_command(body, output)
        })
    }

    fn fork_run_output(
        &mut self,
        setup: impl FnOnce(&mut Self) -> Result<Option<ByteOutputBoundary>, Error>,
        run: impl FnOnce(&mut Self, Option<&ByteOutputBoundary>) -> Result<(), Error>,
    ) -> Result<i32, Error> {
        io::stdout().flush()?;
        io::stderr().flush()?;
        // SAFETY: `rcrs` runs shell evaluation strictly single-threaded in the
        // standalone CLI (with `--lsp` separated before any `Shell` exists),
        // and the child exits immediately via `crate::unix::run_in_child`.
        match unsafe { crate::unix::fork_single_threaded() }? {
            crate::unix::ForkResult::Child => crate::unix::run_in_child(|| {
                self.enter_subshell(true);
                self.function_depth = 0;
                self.loop_depth = 0;
                self.flow = Flow::Normal;
                let evaluation = setup(self).and_then(|output| run(self, output.as_ref()));
                let code = match evaluation {
                    Ok(()) => self.status(),
                    Err(error) => {
                        if self.dialect == Dialect::Rakitzis && !self.structured_data() {
                            eprintln!("rc: {}", error.message);
                        } else {
                            eprintln!("rcrs: {error}");
                        }
                        1
                    }
                };
                let _ = io::stdout().flush();
                let _ = io::stderr().flush();
                code
            }),
            crate::unix::ForkResult::Parent(pid) => Ok(pid),
        }
    }

    fn capture(&mut self, body: &Command) -> Result<(Vec<u8>, Outcome), Error> {
        let (read, write) = crate::unix::pipe_above(3)?;
        let mut read = Some(read);
        let mut write = Some(write);
        let child = self.fork_eval(body, || {
            drop(read.take());
            crate::unix::install_fd(write.take().unwrap(), 1)
        })?;
        let read = read.take().unwrap();
        drop(write);
        let mut output = Vec::new();
        let mut children = process::Children::default();
        children.add(child);
        let fd = read.as_raw_fd();
        let mut file = File::from(read);
        loop {
            match process::read_pipeline_input(&mut file, fd, &mut output, usize::MAX) {
                Ok(()) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if self.check_interrupt() {
                        drop(children);
                        return Ok((Vec::new(), Outcome::signal(libc::SIGINT)));
                    }
                    if self.has_pending_trap() {
                        self.dispatch_signal_traps()?;
                        if !matches!(self.flow, Flow::Normal) {
                            drop(children);
                            return Ok((Vec::new(), Outcome::Exit(self.status())));
                        }
                        continue;
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        let outcome = loop {
            match children.wait_interruptible() {
                Ok(mut outcomes) => break outcomes.remove(0),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if self.check_interrupt() {
                        drop(children);
                        return Ok((Vec::new(), Outcome::signal(libc::SIGINT)));
                    }
                    if self.has_pending_trap() {
                        self.dispatch_signal_traps()?;
                        if !matches!(self.flow, Flow::Normal) {
                            drop(children);
                            return Ok((Vec::new(), Outcome::Exit(self.status())));
                        }
                        continue;
                    }
                }
                Err(error) => return Err(error.into()),
            }
        };
        Ok((output, outcome))
    }

    fn pipeline(&mut self, command: &Command, bind_result: bool) -> Result<(), Error> {
        fn flatten<'a>(
            command: &'a Command,
            stages: &mut Vec<&'a Command>,
            connections: &mut Vec<(i32, i32)>,
        ) {
            if let Command::Pipe(left, from, to, right) = command {
                flatten(left, stages, connections);
                connections.push((*from, *to));
                flatten(right, stages, connections);
            } else {
                stages.push(command);
            }
        }

        let local_tail = self.structured_data() || self.dialect == Dialect::Plan9Port;
        let mut stages = Vec::new();
        let mut connections = Vec::new();
        if local_tail && !self.structured_data() {
            // Classic Plan9Port waits for the left subtree as one process.
            let Command::Pipe(left, from, to, right) = command else {
                unreachable!()
            };
            stages.extend([left.as_ref(), right.as_ref()]);
            connections.push((*from, *to));
        } else {
            flatten(command, &mut stages, &mut connections);
        }
        let fds: Vec<_> = connections
            .iter()
            .flat_map(|&(from, to)| [from, to])
            .collect();
        let _interrupt = if local_tail
            && !self.parent_pipeline_stage
            && self.jobs.as_ref().is_some_and(Jobs::has_terminal)
        {
            Some(PipelineScope::install()?)
        } else {
            None
        };
        let minimum = self.reserve_descriptors(&fds)?;
        let (mut launch, mut relay) = match &self.jobs {
            Some(jobs) if local_tail => {
                let (launch, relay) = jobs.prepare_pipeline()?;
                (Some(launch), relay)
            }
            Some(jobs) => (Some(jobs.prepare_launch()?), None),
            None => (None, None),
        };
        if let Some(relay) = &relay {
            relay.reserve_descriptors(&fds, minimum)?;
        }
        let pipes = (0..connections.len())
            .map(|_| crate::unix::pipe_above(minimum))
            .collect::<io::Result<Vec<_>>>()?;
        let mut children = process::Children::default();
        let forked_count = stages.len() - usize::from(local_tail);
        for (i, stage) in stages[..forked_count].iter().enumerate() {
            let pid = self.fork_eval_output(stage, |shell| {
                if let Some(relay) = relay.take() {
                    relay.disown_in_child();
                }
                if let Some(launch) = &mut launch {
                    launch.in_child()?;
                } else {
                    // Rust ignores SIGPIPE in the shell process.
                    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
                }
                if i > 0 {
                    crate::unix::replace_fd(pipes[i - 1].0.as_raw_fd(), connections[i - 1].1)?;
                }
                let output = if let Some(&(from, _)) = connections.get(i) {
                    let boundary = if from == 1 && shell.structured_data() {
                        Some(ByteOutputBoundary::Pipe(
                            shell.snapshot_descriptor(1, minimum)?,
                        ))
                    } else {
                        None
                    };
                    crate::unix::replace_fd(pipes[i].1.as_raw_fd(), from)?;
                    boundary
                } else {
                    None
                };
                // `run_in_child` prevents unwinding into the parent's `pipes`
                // before `_exit`, so closing raw descriptors here cannot
                // double-close an `OwnedFd` in the child or parent.
                for (read, write) in &pipes {
                    crate::unix::close_fd(read.as_raw_fd());
                    crate::unix::close_fd(write.as_raw_fd());
                }
                Ok(output)
            })?;
            if let Some(launch) = &mut launch {
                launch.add_child(pid)?;
            } else {
                children.add(pid);
            }
        }

        if local_tail {
            let fd = connections.last().unwrap().1;
            let mut saved = RestoreFds(Vec::new());
            self.save_descriptor(&mut saved, fd, minimum)?;
            crate::unix::replace_fd(pipes.last().unwrap().0.as_raw_fd(), fd)?;
            drop(pipes);
            let pipeline = launch
                .map(|launch| {
                    self.jobs.as_ref().unwrap().start_pipeline(
                        launch,
                        relay,
                        self.current_source.clone(),
                    )
                })
                .transpose()?;
            let surrounding = std::mem::replace(&mut self.foreground_pipeline, pipeline);
            let previous_stage = std::mem::replace(&mut self.parent_pipeline_stage, true);
            let evaluation = self.eval_mode(stages.last().unwrap(), bind_result);
            self.check_interrupt();
            self.parent_pipeline_stage = previous_stage;
            let pipeline = std::mem::replace(&mut self.foreground_pipeline, surrounding);
            drop(saved);
            evaluation?;

            if matches!(self.flow, Flow::Exit) {
                return Ok(());
            }
            let signal = match self.flow {
                Flow::Interrupted(signal) => Some(signal),
                _ => None,
            };
            let outcomes = if let Some(pipeline) = pipeline {
                job_outcomes(
                    self.jobs
                        .as_mut()
                        .unwrap()
                        .finish_pipeline(pipeline, signal)?,
                )
            } else if signal == Some(libc::SIGINT) {
                drop(children);
                Vec::new()
            } else {
                self.wait_children_interruptible(children)?
            };
            if let Some(signal) = jobs::pipeline_interrupt().or(signal) {
                self.trigger_interrupt(signal);
            } else if self.check_interrupt() {
                // Interactive SIGINT arrived while finishing upstream stages.
            } else {
                self.finish_local_pipeline(outcomes);
            }
        } else {
            drop(pipes);
            if let Some(launch) = launch {
                let Started::Foreground(statuses) = self.jobs.as_mut().unwrap().start(
                    launch,
                    self.current_source.clone(),
                    false,
                )?
                else {
                    unreachable!()
                };
                self.update_status(job_outcomes(statuses.clone()));
                self.handle_foreground_sigint(&statuses);
            } else {
                let outcomes = self.wait_children_interruptible(children)?;
                if !self.check_interrupt() && matches!(self.flow, Flow::Normal) {
                    let saw_sigint = outcomes.iter().any(|outcome| {
                        matches!(
                            outcome,
                            Outcome::Signal {
                                signal: libc::SIGINT,
                                ..
                            }
                        )
                    });
                    self.update_status(outcomes);
                    if saw_sigint && (self.interactive || self.parent_pipeline_stage) {
                        self.apply_interactive_sigint_outcome();
                    }
                }
            }
        }
        Ok(())
    }

    fn finish_local_pipeline(&mut self, outcomes: Vec<Outcome>) {
        let mut status: Values = outcomes
            .into_iter()
            .map(|outcome| self.report_outcome(outcome))
            .collect();
        if self.dialect == Dialect::Plan9Port {
            status.push(self.status_words().first().cloned().unwrap_or_default());
        } else {
            status.extend_from_slice(self.status_words());
        }
        self.assign_pipeline_status(status);
        if !self.status_success() {
            self.take_data_result();
        }
    }

    fn reap(&mut self) {
        for (pid, outcome) in &mut self.children {
            if outcome.is_none() {
                *outcome = process::wait(*pid, true).ok().flatten();
            }
        }
    }

    fn call_function(&mut self, name: &[u8], args: Values) -> Result<(), Error> {
        let body = self.functions[name].clone();
        let old_args = self.vars.insert(b"*".to_vec(), args);
        let old_zero = (self.dialect == Dialect::Rakitzis)
            .then(|| self.vars.insert(b"0".to_vec(), vec![name.to_vec()]))
            .flatten();
        self.function_depth += 1;
        let result = self.eval(&body);
        self.function_depth -= 1;
        self.restore(b"*".to_vec(), old_args);
        if self.dialect == Dialect::Rakitzis {
            self.restore(b"0".to_vec(), old_zero);
        }
        if matches!(self.flow, Flow::Return) {
            self.flow = Flow::Normal;
        }
        result
    }

    fn execute(&mut self, args: &[Bytes], replace_external: bool) -> Result<(), Error> {
        self.execute_projected(args, replace_external, None)
    }

    fn execute_projected(
        &mut self,
        args: &[Bytes],
        replace_external: bool,
        projection: Option<&str>,
    ) -> Result<(), Error> {
        let Some((command, args)) = args.split_first() else {
            return Ok(());
        };
        if self.structured_data() && command.contains(&0) {
            return Err(Error::runtime("NUL in command name"));
        }
        if self.flags.contains(&b'x') {
            eprintln!(
                "{}",
                String::from_utf8_lossy(&[&[command.clone()][..], args].concat().join(&b' '))
            );
        }
        if !self.structured_data() && self.functions.contains_key(command) {
            return self.call_function(command, args.to_vec());
        }
        if self.invalid_functions.contains(command) {
            return Err(Error::eval("line 1: syntax error near eof"));
        }
        if self.invoke_builtin_handler(command, args) {
            return Ok(());
        }
        match self.builtin(command, args) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error)
                if self.dialect == Dialect::Rakitzis
                    && !self.structured_data()
                    && !error.message.contains(" outside of ") =>
            {
                if error.message == "bad status" || error.message.starts_with("usage: ") {
                    eprintln!("{}", error.message);
                } else {
                    eprintln!("rc: {}", error.rakitzis_message(false));
                }
                self.set_status(1);
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        if args.is_empty() && self.autocd_directory(command) {
            return self.cd(std::slice::from_ref(command));
        }
        // Check external arguments before allocating a foreground job or
        // spawning a process. Word-oriented shell builtins may consume NUL.
        if self.structured_data() && args.iter().any(|arg| arg.contains(&0)) {
            return Err(Error::runtime("NUL in external argument"));
        }
        if self.jobs.is_some() {
            self.validate_structured_exports()?;
            let words = std::iter::once(command)
                .chain(args)
                .map(|word| Word {
                    span: 0..0,
                    kind: WordKind::Literal(word.clone(), true),
                })
                .collect();
            let previous =
                std::mem::replace(&mut self.projected_launch, projection.map(str::to_owned));
            let result = self.run_job(&Command::Simple(words, Vec::new()), false);
            self.projected_launch = previous;
            return result;
        }
        let inherited = self.projected_launch.take();
        self.external(
            command,
            args,
            replace_external,
            projection.or(inherited.as_deref()),
        )
    }

    fn external(
        &mut self,
        command: &[u8],
        args: &[Bytes],
        replace: bool,
        projection: Option<&str>,
    ) -> Result<(), Error> {
        if !self.external_commands_allowed {
            return Err(Error::eval(
                "external commands are unavailable in this evaluator",
            ));
        }
        if self.structured_data()
            && (command.contains(&0) || args.iter().any(|arg| arg.contains(&0)))
        {
            return Err(Error::runtime("NUL in external argument"));
        }
        let native_child = self.native_child_environment()?;
        let paths = self.paths(command);
        for path in paths {
            let mut child = std::process::Command::new(&path);
            child
                .arg0(OsStr::from_bytes(command))
                .args(args.iter().map(|word| OsStr::from_bytes(word)))
                .env_clear();
            let capture = self.root_capture_prefix();
            for (key, value) in &self.vars {
                let key = if key.starts_with(namespaces::CAPTURE_PREFIX) {
                    let Some(captured) = capture.and_then(|prefix| key.strip_prefix(prefix)) else {
                        continue;
                    };
                    if namespaces::split(captured).is_some() {
                        continue;
                    }
                    captured
                } else {
                    if capture.is_some()
                        && namespaces::split(key).is_none()
                        && !namespaces::special(key)
                    {
                        continue;
                    }
                    key
                };
                if !value.is_empty()
                    && !(self.structured_data()
                        && (SEPARATORS.iter().any(|(name, _)| *name == key)
                            || value.iter().any(|word| word.contains(&0))))
                    && !inheritance::unexportable_variable(key)
                    && (!self.structured_data()
                        || !key.is_empty() && !key.iter().any(|byte| b"=\0".contains(byte)))
                {
                    let key = if self.structured_data() {
                        environment::encode_child_word(key, self.dialect)
                    } else {
                        environment::encode_name(key, self.dialect)
                    };
                    let value = environment::encode_words(value, self.dialect);
                    child.env(OsString::from_vec(key), OsString::from_vec(value));
                }
            }
            if let Some(state) = &native_child {
                environment::attach_native_child(&mut child, state.as_bytes());
            }
            if !self.structured_data() {
                for (name, body) in &self.functions {
                    if name == b"sigexit"
                        || self
                            .signal_functions
                            .iter()
                            .any(|signal| signal_name(*signal).as_bytes() == name)
                    {
                        continue;
                    }
                    let key = [
                        environment::function_prefix(self.dialect),
                        &environment::encode_name(name, self.dialect),
                    ]
                    .concat();
                    child.env(
                        OsString::from_vec(key),
                        OsString::from_vec(format::function_body(body, self.dialect)),
                    );
                }
            }
            let result = if replace {
                Err(child.exec())
            } else {
                if self.interactive {
                    let preserve_ignore = jobs::child_preserve_ignore_mask();
                    // SAFETY: `reset_exec_signals_in_child` invokes only
                    // async-signal-safe `libc::signal`.
                    unsafe {
                        child.pre_exec(move || {
                            jobs::reset_exec_signals_in_child(preserve_ignore);
                            Ok(())
                        });
                    }
                }
                child.spawn()
            };
            match result {
                Ok(child) => {
                    self.wait_child_and_record(child.id() as i32)?;
                    return Ok(());
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(projection) = projection {
            eprintln!("{projection}: command not found");
            self.set_status(if self.dialect == Dialect::Plan9Port {
                1
            } else {
                127
            });
            return Ok(());
        }
        let command = super::display_text(command);
        if self.dialect == Dialect::Plan9Port {
            eprintln!("{command}: No such file or directory");
            self.set_status(1);
        } else {
            eprintln!("rc: cannot find `{command}'");
            self.set_status(127);
        }
        Ok(())
    }

    fn paths(&self, command: &[u8]) -> Vec<PathBuf> {
        self.paths_in(command, self.lookup(b"path").unwrap_or_default())
    }

    fn paths_in(&self, command: &[u8], path: Values) -> Vec<PathBuf> {
        let word = Path::new(OsStr::from_bytes(command));
        let use_direct = match self.dialect {
            Dialect::Rakitzis => command.contains(&b'/'),
            Dialect::Plan9Port => {
                command.starts_with(b"/")
                    || command.starts_with(b"./")
                    || command.starts_with(b"../")
                    || path.is_empty()
            }
        };
        if use_direct {
            return vec![if command.contains(&b'/') {
                word.to_path_buf()
            } else {
                Path::new(".").join(word)
            }];
        }
        path.into_iter()
            .map(|path| Path::new(OsStr::from_bytes(&path)).join(word))
            .collect()
    }

    fn is_core_builtin(&self, name: &[u8]) -> bool {
        matches!(
            name,
            b"cd"
                | b"eval"
                | b"exec"
                | b"exit"
                | b"flag"
                | b"wait"
                | b"shift"
                | b"whatis"
                | b"."
                | b"builtin"
                | b"true"
                | b"false"
        ) || self.dialect == Dialect::Plan9Port && name == b"rfork"
            || self.dialect == Dialect::Rakitzis && name == b"echo"
            || (self.structured_data() || self.dialect == Dialect::Rakitzis)
                && matches!(name, b"break" | b"continue" | b"return" | b"umask")
            || self.jobs.is_some() && matches!(name, b"jobs" | b"fg" | b"bg")
            || self.structured_data()
                && (matches!(
                    name,
                    b"yield"
                        | b"namespace"
                        | b"import"
                        | b"export"
                        | b"pushd"
                        | b"popd"
                        | b"dirs"
                        | b"set"
                ) || self.is_library_command(name))
    }

    fn whatis(&mut self, args: &[Bytes]) -> Result<(), Error> {
        let mut flags: HashSet<u8> = HashSet::new();
        let mut names = args;
        if self.dialect == Dialect::Rakitzis {
            while let [flag, rest @ ..] = names {
                if flag == b"--" {
                    names = rest;
                    break;
                }
                if !flag.starts_with(b"-") || flag.len() < 2 {
                    break;
                }
                if flag[1..].iter().any(|byte| !b"sfvpb".contains(byte)) {
                    eprintln!("whatis: bad option: {}", super::display_text(flag));
                    self.set_status(1);
                    return Ok(());
                }
                flags.extend(flag[1..].iter().copied());
                names = rest;
            }
        }
        let show = |flag| flags.is_empty() || flags.contains(&flag);
        let mut status = 0;
        let mut output = io::stdout().lock();
        if names.is_empty() {
            if show(b'v') {
                let mut names: Vec<_> = self.variables().collect();
                names.sort();
                for name in names {
                    if !self.describe_typed_binding(&mut output, name)?
                        && let Some(values) = self.lookup(name)
                    {
                        write_variable(&mut output, name, &values)?;
                    }
                }
            }
            if show(b'f') || flags.contains(&b's') {
                let mut names: Vec<_> = self.functions().collect();
                names.sort();
                let mut written = HashSet::new();
                for name in names {
                    if (show(b'f') || name.starts_with(b"sig"))
                        && let Some((definition, body)) = self.active_function_definition(name)
                        && written.insert(definition)
                    {
                        write_function(&mut output, definition, body, self.dialect)?;
                    }
                }
            }
        }
        for name in names {
            let mut found = false;
            if show(b'v') {
                found = self.describe_typed_binding(&mut output, name)?;
                if !found && let Some(values) = self.lookup(name) {
                    write_variable(&mut output, name, &values)?;
                    found = true;
                }
            }
            if (show(b'f') || flags.contains(&b's') && name.starts_with(b"sig"))
                && let Some((definition, body)) = self.active_function_definition(name)
            {
                write_function(&mut output, definition, body, self.dialect)?;
                found = true;
            } else if show(b'b')
                && (self.hook.is_some() && self.handler_names.contains(name)
                    || self.is_core_builtin(name))
            {
                output.write_all(b"builtin ")?;
                output.write_all(&format::quote_word(name))?;
                output.write_all(b"\n")?;
                found = true;
            } else if show(b'p')
                && let Some(path) = self.paths(name).into_iter().find(|path| path.is_file())
            {
                writeln!(output, "{}", path.display())?;
                found = true;
            }
            if !found {
                eprintln!("{} not found", super::display_text(name));
                status = 1;
            }
        }
        output.flush()?;
        self.set_status(status);
        Ok(())
    }

    fn run_interactive_source(&mut self, source: &[u8]) -> Result<(), Error> {
        let mut pending = Vec::new();
        for line in source.split_inclusive(|&byte| byte == b'\n') {
            self.write_source_prompt(pending.is_empty())?;
            pending.extend_from_slice(line);
            if syntax::check_with_data(&pending, self.dialect, self.structured_data())
                .is_err_and(|err| err.is_incomplete())
            {
                continue;
            }
            self.run(&pending)?;
            pending.clear();
            if self.exited() {
                return Ok(());
            }
        }
        self.write_source_prompt(pending.is_empty())?;
        if !pending.is_empty() {
            self.run(&pending)?;
        }
        Ok(())
    }

    fn write_source_prompt(&mut self, primary: bool) -> Result<(), Error> {
        if primary {
            self.run_prompt_hook()?;
        }
        if let Some(prompt) = self
            .lookup(b"prompt")
            .and_then(|values| values.into_iter().nth(usize::from(!primary)))
        {
            io::stderr().write_all(&prompt)?;
        }
        Ok(())
    }

    pub fn run_prompt_hook(&mut self) -> Result<(), Error> {
        if !self.structured_data() && self.dialect == Dialect::Rakitzis {
            self.run_function(b"prompt", &[])?;
        }
        Ok(())
    }

    pub(super) fn invoke_argument_builtin_handler(&mut self, arguments: &[Argument]) -> bool {
        let Some(hook) = self.hook.clone() else {
            return false;
        };
        let result = hook(self, arguments);
        if let Some(status) = result {
            self.set_status(status);
        }
        result.is_some()
    }

    fn invoke_builtin_handler(&mut self, name: &[u8], args: &[Bytes]) -> bool {
        if self.hook.is_none() {
            return false;
        }
        let arguments: Vec<_> = std::iter::once(name)
            .chain(args.iter().map(Vec::as_slice))
            .map(|bytes| Argument::Word(OsStr::from_bytes(bytes).to_owned()))
            .collect();
        self.invoke_argument_builtin_handler(&arguments)
    }

    fn builtin(&mut self, name: &[u8], args: &[Bytes]) -> Result<bool, Error> {
        match name {
            b"rfork" if self.dialect == Dialect::Plan9Port => {
                if args.len() > 1
                    || args
                        .first()
                        .is_some_and(|flags| flags.iter().any(|flag| !b"nNeEsfF".contains(flag)))
                {
                    eprintln!("Usage: rfork [nNeEsfF]");
                    self.restore_status(1, vec!["rfork usage".into()]);
                } else if let [flags] = args
                    && flags.iter().all(|flag| b"ne".contains(flag))
                {
                    self.set_status(0);
                } else {
                    eprintln!("rc: rfork failed");
                    self.restore_status(1, vec!["rfork failed".into()]);
                }
            }
            b"export" if self.structured_data() => self.export_command(args)?,
            b"true" => self.set_status(0),
            b"false" => self.set_status(1),
            b"echo" if self.dialect == Dialect::Rakitzis => {
                let no_newline = args.first().is_some_and(|arg| arg == b"-n");
                let skip_option = no_newline
                    || self.dialect == Dialect::Rakitzis
                        && args.first().is_some_and(|arg| arg == b"--");
                let mut output = io::stdout().lock();
                output.write_all(&args[usize::from(skip_option)..].join(&b' '))?;
                if !no_newline {
                    output.write_all(b"\n")?;
                }
                output.flush()?;
                self.set_status(0);
            }
            b"cd" => self.cd(args)?,
            b"pushd" | b"popd" | b"dirs" if self.structured_data() => {
                self.directory_stack_command(name, args)?;
            }
            b"exit" => {
                if !self.can_exit() {
                    eprintln!("rcrs: there are stopped jobs");
                    return Ok(true);
                }
                self.hang_up_jobs()?;
                if !args.is_empty() {
                    self.explicit_status(args);
                }
                self.flow = Flow::Exit;
            }
            b"return" if self.structured_data() || self.dialect == Dialect::Rakitzis => {
                if self.function_depth == 0 {
                    return Err(Error::eval("return outside of function"));
                }
                if !args.is_empty() {
                    self.explicit_status(args);
                }
                self.take_data_result();
                self.flow = Flow::Return;
            }
            b"break" | b"continue"
                if self.structured_data() || self.dialect == Dialect::Rakitzis =>
            {
                let name = String::from_utf8_lossy(name);
                if !args.is_empty() {
                    return Err(Error::runtime(format!("too many arguments to {name}")));
                }
                if self.loop_depth == 0 {
                    return Err(Error::eval(format!("{name} outside of loop")));
                }
                self.flow = if name == "break" {
                    Flow::Break
                } else {
                    Flow::Continue
                };
            }
            b"umask" if self.structured_data() || self.dialect == Dialect::Rakitzis => {
                match args {
                    [] => {
                        let mask = unsafe { libc::umask(0) };
                        unsafe { libc::umask(mask) };
                        println!("{mask:03o}");
                    }
                    [value] => {
                        let Some(mask) = std::str::from_utf8(value)
                            .ok()
                            .and_then(|v| u16::from_str_radix(v, 8).ok())
                            .filter(|mask| *mask <= 0o777)
                        else {
                            eprintln!("bad umask");
                            self.set_status(1);
                            return Ok(true);
                        };
                        unsafe { libc::umask(mask as libc::mode_t) };
                    }
                    _ => {
                        eprintln!("rc: too many arguments to umask");
                        self.set_status(1);
                        return Ok(true);
                    }
                }
                self.set_status(0);
            }
            b"shift" => {
                if args.len() > 1 {
                    return Err(Error::runtime("too many arguments to shift"));
                }
                let count = args
                    .first()
                    .map(|word| parse_number(word))
                    .transpose()?
                    .unwrap_or(1);
                if self.shift_data(count)? {
                    return Ok(true);
                }
                let positional = self.vars.get_mut(b"*".as_slice()).unwrap();
                if count > positional.len() {
                    return Err(Error::runtime("cannot shift"));
                }
                positional.drain(..count);
                self.set_status(0);
            }
            b"eval" => {
                self.run_source(&args.join(&b' '))?;
            }
            b"." => {
                let interactive = args.first().is_some_and(|arg| arg == b"-i");
                let args = &args[usize::from(interactive)..];
                let Some((file, args)) = args.split_first() else {
                    return Ok(true);
                };
                if self.structured_data() && file.contains(&0) {
                    return Err(Error::runtime("NUL in sourced pathname"));
                }
                let paths = if self.dialect == Dialect::Rakitzis {
                    vec![PathBuf::from(OsStr::from_bytes(file))]
                } else {
                    self.paths(file)
                };
                let (path, source) = paths
                    .iter()
                    .find_map(|path| std::fs::read(path).ok().map(|source| (path, source)))
                    .ok_or_else(|| Error::runtime("cannot open sourced file"))?;
                let source = match &self.source_filter {
                    Some(filter) => filter(path, source, self.dialect).map_err(Error::eval)?,
                    None => source,
                };
                let previous = self.binding(b"*");
                self.assign(b"*".to_vec(), args.to_vec());
                let zero = (self.dialect == Dialect::Rakitzis).then(|| {
                    let previous = self.binding(b"0");
                    self.assign(b"0".to_vec(), vec![file.clone()]);
                    previous
                });
                let result = if interactive {
                    self.run_interactive_source(&source)
                } else {
                    self.run_source(&source)
                };
                self.restore_binding(b"*".to_vec(), previous);
                if let Some(zero) = zero {
                    self.restore_binding(b"0".to_vec(), zero);
                }
                result?;
            }
            b"exec" => {
                if let Some((name, args)) = args.split_first() {
                    self.external(name, args, true, None)?;
                }
            }
            b"builtin" => {
                let Some((name, args)) = args.split_first() else {
                    return Err(Error::runtime("missing builtin name"));
                };
                if self.structured_data() && name.contains(&0) {
                    return Err(Error::runtime("NUL in command name"));
                }
                if !self.invoke_builtin_handler(name, args) && !self.builtin(name, args)? {
                    self.external(name, args, false, None)?;
                }
            }
            b"set" if self.structured_data() => match args {
                [mode, name]
                    if name == b"rc-substitution" && matches!(mode.as_slice(), b"-o" | b"+o") =>
                {
                    self.legacy_substitution = mode == b"-o";
                    self.set_status(0);
                }
                _ => {
                    eprintln!("usage: set [-o | +o] rc-substitution");
                    self.set_status(2);
                }
            },
            b"flag" => match args {
                [] => return Err(Error::runtime("not enough arguments to flag")),
                [flag] if flag.len() == 1 => {
                    self.set_status(i32::from(!self.flags.contains(&flag[0])))
                }
                [flag, mode] if flag.len() == 1 && matches!(mode.as_slice(), b"+" | b"-") => {
                    self.set_flag(flag[0], mode == b"+");
                    self.set_status(0);
                }
                _ => return Err(Error::runtime("usage: flag f [ + | - ]")),
            },
            b"jobs" if self.jobs.is_some() => {
                for row in self.jobs.as_mut().unwrap().list()? {
                    println!("{row}");
                }
                self.set_status(0);
            }
            b"fg" if self.jobs.is_some() => {
                let selection = job_selection(args)?;
                let outcomes = self.jobs.as_mut().unwrap().foreground(selection)?;
                self.update_status(job_outcomes(outcomes.clone()));
                self.handle_foreground_sigint(&outcomes);
            }
            b"bg" if self.jobs.is_some() => {
                let selection = job_selection(args)?;
                let output = self.jobs.as_mut().unwrap().background(selection)?;
                println!("{output}");
                self.set_status(0);
            }
            b"wait" => {
                if let Some(jobs) = self.jobs.as_mut() {
                    let result = if args.is_empty() {
                        jobs.wait(None)
                    } else {
                        let mut outcomes = Vec::new();
                        let mut err = None;
                        for pid in args {
                            match jobs.wait(Some(parse_number(pid)? as i32)) {
                                Ok(more) => outcomes.extend(more),
                                Err(error) => {
                                    err = Some(error);
                                    break;
                                }
                            }
                        }
                        match err {
                            Some(error) => Err(error),
                            None => Ok(outcomes),
                        }
                    };
                    match result {
                        Ok(outcomes) => self.update_status(job_outcomes(outcomes)),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            if self.check_interrupt() {
                                return Ok(true);
                            }
                            if let Some(sig) = jobs::peek_pending_trap() {
                                self.update_status(vec![Outcome::signal(sig)]);
                                self.dispatch_signal_traps()?;
                                return Ok(true);
                            }
                            return Err(error.into());
                        }
                        Err(error) => return Err(error.into()),
                    }
                    return Ok(true);
                }
                let pids = if args.is_empty() {
                    self.children.iter().map(|entry| entry.0).collect()
                } else {
                    args.iter()
                        .map(|item| parse_number(item).map(|pid| pid as i32))
                        .collect::<Result<Vec<_>, _>>()?
                };
                let mut statuses = Vec::new();
                for pid in pids {
                    if let Some(index) = self.children.iter().position(|entry| entry.0 == pid) {
                        let outcome = match self.children[index].1 {
                            Some(outcome) => {
                                self.children.remove(index);
                                outcome
                            }
                            None => match process::wait_interruptible(pid) {
                                Ok(outcome) => {
                                    self.children.remove(index);
                                    outcome
                                }
                                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                                    if self.check_interrupt() {
                                        return Ok(true);
                                    }
                                    if let Some(sig) = jobs::peek_pending_trap() {
                                        self.update_status(vec![Outcome::signal(sig)]);
                                        self.dispatch_signal_traps()?;
                                        return Ok(true);
                                    }
                                    return Err(error.into());
                                }
                                Err(error) => return Err(error.into()),
                            },
                        };
                        statuses.push(outcome);
                    } else {
                        return Err(Error::runtime(format!("`{pid}' is not a child")));
                    }
                }
                self.update_status(statuses);
            }
            b"whatis" => self.whatis(args)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn case_patterns(command: &Command) -> Option<&[Word]> {
    if let Command::Simple(words, _) = command
        && let [first, rest @ ..] = words.as_slice()
        && matches!(&first.kind, WordKind::Literal(word, false) if word == b"case")
    {
        Some(rest)
    } else {
        None
    }
}

fn only_assignments(command: &Command) -> bool {
    match command {
        Command::Assign(_, _, body) => body.as_deref().is_none_or(only_assignments),
        _ => false,
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        if !self.in_child {
            self.interactive_guard.take();
            if !self.signal_functions.is_empty() {
                jobs::restore_user_signals();
            }
        }
    }
}

fn write_variable(stream: &mut impl Write, name: &[u8], values: &Values) -> io::Result<()> {
    let value: Vec<_> = values.iter().map(|word| format::quote_word(word)).collect();
    stream.write_all(&format::quote_word(name))?;
    stream.write_all(b"=")?;
    if values.len() == 1 {
        stream.write_all(&value[0])?;
    } else {
        stream.write_all(b"(")?;
        stream.write_all(&value.join(&b' '))?;
        stream.write_all(b")")?;
    }
    stream.write_all(b"\n")
}

fn write_function(
    stream: &mut impl Write,
    name: &[u8],
    body: &Command,
    dialect: Dialect,
) -> io::Result<()> {
    stream.write_all(b"fn ")?;
    stream.write_all(&format::quote_word(name))?;
    stream.write_all(b" ")?;
    stream.write_all(&format::function_body(body, dialect))?;
    stream.write_all(b"\n")
}

fn job_selection(args: &[Bytes]) -> Result<Option<u32>, Error> {
    match args {
        [] => Ok(None),
        [id] => Ok(Some(
            parse_number(id.strip_prefix(b"%").unwrap_or(id))? as u32
        )),
        _ => Err(Error::runtime("expected one job ID")),
    }
}

fn job_outcomes(outcomes: Vec<WaitOutcome>) -> Vec<Outcome> {
    outcomes
        .into_iter()
        .map(|outcome| match outcome {
            WaitOutcome::Exited(code) => Outcome::Exit(code),
            WaitOutcome::Signaled {
                signal,
                pid,
                core_dump,
            } => Outcome::Signal {
                signal,
                pid: Some(pid),
                core_dump,
            },
            WaitOutcome::Stopped(signal) => Outcome::signal(signal),
        })
        .collect()
}

fn temp_content(bytes: &[u8]) -> io::Result<File> {
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    loop {
        let name = format!(
            ".rcrs-here-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                std::fs::remove_file(path)?;
                file.write_all(bytes)?;
                file.rewind()?;
                return Ok(file);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn private_descriptor_minimum(fds: impl Iterator<Item = i32>) -> io::Result<i32> {
    fds.max()
        .unwrap_or(2)
        .max(2)
        .checked_add(1)
        .ok_or_else(|| io::Error::other("descriptor too large"))
}

type SavedDescriptor = (Rc<RefCell<OwnedFd>>, i32);

enum ByteOutputBoundary {
    Pipe(Option<SavedDescriptor>),
    Redirect,
}

struct RestoreFds(Vec<(i32, Option<SavedDescriptor>)>);

impl RestoreFds {
    fn commit(&mut self) {
        self.0.clear();
    }
}

impl Drop for RestoreFds {
    fn drop(&mut self) {
        for (fd, saved) in self.0.drain(..).rev() {
            if let Some((saved, flags)) = saved {
                if crate::unix::replace_fd(saved.borrow().as_raw_fd(), fd).is_ok() {
                    let _ = crate::unix::set_descriptor_flags(fd, flags);
                }
            } else {
                crate::unix::close_fd(fd);
            }
        }
    }
}

fn parse_number(word: &[u8]) -> Result<usize, Error> {
    std::str::from_utf8(word)
        .unwrap_or("")
        .parse()
        .map_err(|_| {
            Error::runtime(format!(
                "`{}' is a bad number",
                String::from_utf8_lossy(word)
            ))
        })
}

// Plan9Port uses the first word as a status string. Its success alphabet
// includes both the zero and pipe characters. Exit converts the leading
// decimal integer (if present), with a fallback code of one for failure.
fn plan9_status_code(word: &[u8]) -> i32 {
    if word.iter().all(|byte| matches!(byte, b'0' | b'|')) {
        return 0;
    }
    let word = word.trim_ascii_start();
    let (sign, digits) = match word.first() {
        Some(b'-') => (-1i32, &word[1..]),
        Some(b'+') => (1i32, &word[1..]),
        _ => (1, word),
    };
    let code = digits
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .fold(0i32, |code, digit| {
            code.wrapping_mul(10).wrapping_add(i32::from(digit - b'0'))
        })
        .wrapping_mul(sign);
    if code == 0 { 1 } else { code }
}

fn plan9_signal_status(signal: i32) -> String {
    let message = match signal {
        libc::SIGHUP => "hangup",
        libc::SIGINT => "interrupt",
        libc::SIGQUIT => "quit",
        libc::SIGTERM => "kill",
        libc::SIGILL => "sys: illegal instruction",
        libc::SIGTRAP => "sys: breakpoint",
        libc::SIGABRT => "sys: abort",
        libc::SIGFPE => "sys: fp: trap",
        libc::SIGKILL => "sys: kill",
        libc::SIGBUS => "sys: bus error",
        libc::SIGSEGV => "sys: segmentation violation",
        libc::SIGPIPE => "sys: write on closed pipe",
        libc::SIGALRM => "alarm",
        libc::SIGUSR1 => "sys: usr1",
        libc::SIGUSR2 => "sys: usr2",
        libc::SIGURG => "sys: urgent condition on socket",
        libc::SIGSTOP => "sys: stop",
        libc::SIGTSTP => "sys: tstp",
        libc::SIGCONT => "sys: cont",
        libc::SIGCHLD => "sys: child",
        libc::SIGTTIN => "sys: ttin",
        libc::SIGTTOU => "sys: ttou",
        libc::SIGIO => "sys: i/o possible on fd",
        libc::SIGVTALRM => "sys: virtual time alarm",
        libc::SIGPROF => "sys: profiling timer alarm",
        libc::SIGWINCH => "sys: window size change",
        #[cfg(target_os = "macos")]
        libc::SIGEMT => "sys: emulate instruction executed",
        #[cfg(target_os = "macos")]
        libc::SIGINFO => "sys: status request",
        libc::SIGXCPU => "sys: cpu time limit exceeded",
        libc::SIGXFSZ => "sys: file size limit exceeded",
        _ => return format!("signal: sys: signal {signal}"),
    };
    format!("signal: {message}")
}

fn rakitzis_signal_message(signal: i32) -> Cow<'static, str> {
    let message = match signal {
        libc::SIGHUP => "hangup",
        libc::SIGINT => "interrupt",
        libc::SIGQUIT => "quit",
        libc::SIGILL => "illegal instruction",
        libc::SIGTRAP => "trace trap",
        libc::SIGABRT => "abort",
        libc::SIGFPE => "floating point error",
        libc::SIGKILL => "killed",
        libc::SIGBUS => "bus error",
        libc::SIGSEGV => "segmentation violation",
        libc::SIGSYS => "invalid argument to system call",
        libc::SIGPIPE => "broken pipe",
        libc::SIGALRM => "alarm clock",
        libc::SIGTERM => "terminated",
        libc::SIGURG => "urgent condition on i/o channel",
        libc::SIGSTOP => "stopped by program",
        libc::SIGTSTP => "stopped",
        libc::SIGCONT => "continue",
        libc::SIGCHLD => "child stop or exit",
        libc::SIGTTIN => "background tty read",
        libc::SIGTTOU => "background tty write",
        libc::SIGIO => "socket i/o possible",
        libc::SIGXCPU => "exceeded cpu time limit",
        libc::SIGXFSZ => "exceeded file size limit",
        libc::SIGVTALRM => "virtual timer alarm",
        libc::SIGPROF => "profiling timer alarm",
        libc::SIGWINCH => "window size change",
        libc::SIGUSR1 => "user defined signal 1",
        libc::SIGUSR2 => "user defined signal 2",
        #[cfg(target_os = "macos")]
        libc::SIGEMT => "emt instruction",
        #[cfg(target_os = "macos")]
        libc::SIGINFO => "information request",
        _ => return Cow::Owned(format!("unknown signal {signal}")),
    };
    Cow::Borrowed(message)
}

// Classic Rakitzis converts ASCII digits with wrapping 32-bit unsigned
// arithmetic, rejects the negative signed conversion, and shifts the accepted
// value into the high bits of the raw wait status. The canonical word keeps
// all 24 significant exit-status bits until variable or process projection.
fn classic_rakitzis_number(value: &[u8]) -> Option<u32> {
    if !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = value.iter().fold(0u32, |number, digit| {
        number
            .wrapping_mul(10)
            .wrapping_add(u32::from(digit - b'0'))
    });
    (number <= i32::MAX as u32).then_some(number & 0x00ff_ffff)
}

fn classic_rakitzis_exit_code(word: &[u8]) -> i32 {
    if word == b"+core" {
        return 0;
    }
    parse_number(word).map_or(1, |code| (code & 255) as i32)
}

fn classic_rakitzis_status_word(word: &[u8]) -> Bytes {
    if word == b"+core" || word.iter().all(u8::is_ascii_digit) {
        return classic_rakitzis_exit_code(word).to_string().into_bytes();
    }
    word.to_vec()
}

fn parse_status<'a>(
    values: impl IntoIterator<Item = &'a [u8]>,
    native: bool,
) -> Result<Values, Error> {
    values
        .into_iter()
        .map(|value| {
            let number = if native {
                if value.is_empty() {
                    Some(0)
                } else if value.iter().all(u8::is_ascii_digit) {
                    std::str::from_utf8(value)
                        .ok()
                        .and_then(|word| word.parse::<i32>().ok())
                        .map(|code| code as u32)
                } else {
                    None
                }
            } else {
                classic_rakitzis_number(value)
            };
            if let Some(number) = number {
                return Ok(number.to_string().into_bytes());
            }
            let signal = value.strip_suffix(b"+core").unwrap_or(value);
            if SIGNAL_NAMES
                .iter()
                .any(|(_, name)| name.as_bytes() == signal)
                || (!native && value == b"+core")
            {
                return Ok(value.to_vec());
            }
            Err(Error::eval("bad status"))
        })
        .collect()
}

fn select<T: Clone>(index: &[u8], values: &[T], out: &mut Vec<T>) -> Result<(), Error> {
    let mut bounds = index.splitn(2, |&byte| byte == b'-');
    let first = parse_number(bounds.next().unwrap())?;
    let past = match bounds.next() {
        Some([]) => values.len(),
        Some(n) => parse_number(n)?.min(values.len()),
        None => first.min(values.len()),
    };
    if first > 0 && first <= past {
        out.extend_from_slice(&values[first - 1..past]);
    }
    Ok(())
}

const SIGNAL_NAMES: &[(i32, &str)] = &[
    (libc::SIGHUP, "sighup"),
    (libc::SIGINT, "sigint"),
    (libc::SIGQUIT, "sigquit"),
    (libc::SIGILL, "sigill"),
    (libc::SIGTRAP, "sigtrap"),
    (libc::SIGABRT, "sigabrt"),
    (libc::SIGFPE, "sigfpe"),
    (libc::SIGKILL, "sigkill"),
    (libc::SIGBUS, "sigbus"),
    (libc::SIGSEGV, "sigsegv"),
    (libc::SIGSYS, "sigsys"),
    (libc::SIGPIPE, "sigpipe"),
    (libc::SIGALRM, "sigalrm"),
    (libc::SIGTERM, "sigterm"),
    (libc::SIGURG, "sigurg"),
    (libc::SIGSTOP, "sigstop"),
    (libc::SIGTSTP, "sigtstp"),
    (libc::SIGCONT, "sigcont"),
    (libc::SIGCHLD, "sigchld"),
    (libc::SIGTTIN, "sigttin"),
    (libc::SIGTTOU, "sigttou"),
    (libc::SIGIO, "sigio"),
    (libc::SIGXCPU, "sigxcpu"),
    (libc::SIGXFSZ, "sigxfsz"),
    (libc::SIGVTALRM, "sigvtalrm"),
    (libc::SIGPROF, "sigprof"),
    (libc::SIGWINCH, "sigwinch"),
    (libc::SIGUSR1, "sigusr1"),
    (libc::SIGUSR2, "sigusr2"),
    #[cfg(target_os = "macos")]
    (libc::SIGEMT, "sigemt"),
    #[cfg(target_os = "macos")]
    (libc::SIGINFO, "siginfo"),
];

fn known_signal_name(signal: i32) -> Option<&'static str> {
    SIGNAL_NAMES
        .iter()
        .find_map(|&(number, name)| (number == signal).then_some(name))
}

fn signal_name(signal: i32) -> String {
    known_signal_name(signal).map_or_else(|| format!("sig{signal}"), str::to_owned)
}

fn scalar_to_value(scalar: &Scalar) -> Value {
    match scalar {
        Scalar::Null => Value::Null,
        Scalar::Bool(value) => Value::Bool(*value),
        Scalar::Number(number) => Value::Number(number.clone()),
    }
}

fn matches_pattern(text: &[u8], pattern: &Field) -> bool {
    if !pattern.wild.contains(&true) {
        return text == pattern.bytes;
    }

    fn character(bytes: &[u8], wildcard: bool, value: u8) -> (bool, usize) {
        let literal = (bytes[0] == value, 1);
        if !wildcard {
            return literal;
        }
        if bytes[0] == b'?' {
            return (true, 1);
        }
        if bytes[0] != b'[' {
            return literal;
        }
        let invert = bytes.get(1) == Some(&b'~');
        let start = 1 + usize::from(invert);
        let closing = start + usize::from(bytes.get(start) == Some(&b']'));
        let Some(end) = bytes
            .get(closing..)
            .and_then(|tail| tail.iter().position(|&b| b == b']'))
            .map(|i| i + closing)
        else {
            return literal;
        };
        let mut class = &bytes[start..end];
        let mut hit = false;
        while !class.is_empty() {
            if class.len() >= 3 && class[1] == b'-' {
                hit |= (class[0]..=class[2]).contains(&value);
                class = &class[3..];
            } else {
                hit |= class[0] == value;
                class = &class[1..];
            }
        }
        (hit != invert, end + 1)
    }

    let mut i = 0;
    let mut j = 0;
    let mut star = None;
    let is_star = |offset: usize| pattern.bytes.get(offset) == Some(&b'*') && pattern.wild[offset];
    while i < text.len() {
        if is_star(j) {
            j += 1;
            star = Some((i, j));
        } else if j < pattern.bytes.len()
            && let (true, width) = character(&pattern.bytes[j..], pattern.wild[j], text[i])
        {
            i += 1;
            j += width;
        } else if let Some((consumed, after)) = star {
            i = consumed + 1;
            j = after;
            star = Some((i, j));
        } else {
            return false;
        }
    }
    while is_star(j) {
        j += 1;
    }
    j == pattern.bytes.len()
}

fn glob(field: Field, dotfiles: bool) -> Values {
    if !field.wild.contains(&true) {
        return vec![field.bytes];
    }
    let mut paths = vec![Vec::new()];
    let mut start = 0;
    for part in field.bytes.split(|&byte| byte == b'/') {
        let end = start + part.len();
        let pattern = Field {
            bytes: part.to_vec(),
            wild: field.wild[start..end].to_vec(),
            value: None,
            explicit_sequence: false,
        };
        start = end + 1;
        if pattern.wild.contains(&true) {
            let mut next = Vec::new();
            for prefix in &paths {
                let directory = if prefix.is_empty() {
                    b".".as_slice()
                } else {
                    prefix.as_slice()
                };
                if let Ok(entries) = std::fs::read_dir(OsStr::from_bytes(directory)) {
                    for entry in entries.flatten() {
                        let name = entry.file_name();
                        let name = name.as_bytes();
                        if (dotfiles || !name.starts_with(b".") || part.starts_with(b"."))
                            && matches_pattern(name, &pattern)
                        {
                            next.push([prefix, name].concat());
                        }
                    }
                }
            }
            paths = next;
        } else {
            for path in &mut paths {
                path.extend_from_slice(part);
            }
        }
        if end < field.bytes.len() {
            for path in &mut paths {
                path.push(b'/');
            }
        }
    }
    paths.retain(|path| std::fs::symlink_metadata(OsStr::from_bytes(path)).is_ok());
    if paths.is_empty() {
        return vec![field.bytes];
    }
    paths.sort();
    paths
}

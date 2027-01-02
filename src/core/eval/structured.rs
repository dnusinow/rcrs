use super::namespaces::{self, Namespaces};
use super::{Bytes, Field, Shell, Values, Word, glob, only_assignments, select};
use crate::core::syntax::{Command, Op, Subscript, UnpackMode, UnpackOperand};
use crate::core::{Dialect, Error};
use crate::data::{Value, operations};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub enum Argument {
    Word(OsString),
    Value(Value),
}

impl Argument {
    pub fn to_value(&self) -> Value {
        match self {
            Self::Value(value) => value.clone(),
            Self::Word(word) => match word.to_str() {
                Some(text) => Value::String(text.into()),
                None => Value::Bytes(word.as_bytes().to_vec()),
            },
        }
    }

    pub(super) fn bytes(&self) -> Result<&[u8], Error> {
        match self {
            Self::Word(word) => Ok(word.as_bytes()),
            Self::Value(value) => word_bytes(value).ok_or_else(|| {
                Error::runtime("structured value requires explicit word projection")
            }),
        }
    }
}

type Slots = Vec<Argument>;

fn word_bytes(value: &Value) -> Option<&[u8]> {
    match value {
        Value::String(word) => Some(word.as_bytes()),
        Value::Bytes(word) => Some(word),
        _ => None,
    }
}

fn value_argument(value: Value) -> Argument {
    match value {
        Value::String(word) => Argument::Word(word.into()),
        Value::Bytes(word) => Argument::Word(OsString::from_vec(word)),
        value => Argument::Value(value),
    }
}

pub(super) fn byte_arguments(slots: &[Argument]) -> Result<Values, Error> {
    let mut words = Vec::new();
    for slot in slots {
        match slot {
            Argument::Word(word) => words.push(word.as_bytes().to_vec()),
            Argument::Value(value) => {
                words.extend(operations::project(value).map_err(Error::runtime)?)
            }
        }
    }
    Ok(words)
}

// Separators are an explicitly word-only internal input. Retain their
// existing scalar string / flat string list contract.
pub(super) fn strict_word_arguments(slots: &[Argument]) -> Result<Values, Error> {
    let mut words = Vec::new();
    for slot in slots {
        match slot {
            Argument::Value(Value::Vector(items)) => {
                for item in items {
                    words.push(
                        word_bytes(item)
                            .ok_or_else(|| {
                                Error::runtime("structured value requires explicit word projection")
                            })?
                            .to_vec(),
                    );
                }
            }
            argument => words.push(argument.bytes()?.to_vec()),
        }
    }
    Ok(words)
}

fn into_value(argument: Argument) -> Value {
    match argument {
        Argument::Word(word) => match word.into_string() {
            Ok(text) => Value::String(text),
            Err(word) => Value::Bytes(word.into_vec()),
        },
        Argument::Value(value) => value,
    }
}

pub(super) fn list_value(slots: Slots) -> Value {
    Value::Vector(slots.into_iter().map(into_value).collect())
}

fn unpack_collection(value: Value) -> Result<Slots, Error> {
    match value {
        Value::Vector(items) => Ok(items.into_iter().map(value_argument).collect()),
        Value::Dict(entries) => Ok(entries
            .into_iter()
            .map(|(key, _)| Argument::Word(key.into()))
            .collect()),
        _ => Err(Error::runtime(
            "one-level unpack requires a structured collection",
        )),
    }
}

fn slot_field(slot: Argument) -> Field {
    match slot {
        Argument::Word(word) => Field::new(word.into_vec(), false),
        Argument::Value(value) => match word_bytes(&value) {
            Some(bytes) => Field::new(bytes.to_vec(), false),
            None => Field::typed(value),
        },
    }
}

#[derive(Clone)]
pub(super) struct Binding {
    pub(super) slots: Slots,
    explicit_sequence: bool,
}

#[derive(Default)]
pub(super) struct Structured {
    pub(super) bindings: HashMap<Bytes, Binding>,
    pub(super) namespaces: Namespaces,
    next_capture: u64,
    functions: HashMap<u64, Rc<Callable>>,
    next_function: u64,
    pub(super) named_functions: HashMap<Bytes, u64>,
    pub(super) exported_bindings: HashSet<Bytes>,
    interactive: bool,
    result: Option<(Value, Option<String>)>,
}

#[derive(Clone)]
struct Snapshot {
    words: HashMap<Bytes, Values>,
    bindings: HashMap<Bytes, Binding>,
}

#[derive(Clone)]
pub struct PinnedFunction {
    id: u64,
    function: Rc<Callable>,
}

struct Callable {
    body: Command,
    captured: Option<Snapshot>,
    name: Option<Bytes>,
    namespace: Bytes,
    builtin: Option<Bytes>,
}

impl Structured {
    pub(super) fn callable_name(&self, name: &[u8]) -> Option<u64> {
        self.named_functions.get(name).copied()
    }

    fn store(
        &mut self,
        body: Command,
        captured: Option<Snapshot>,
        name: Option<Bytes>,
        namespace: Bytes,
        builtin: Option<Bytes>,
    ) -> u64 {
        let id = self.next_function;
        self.next_function += 1;
        self.functions.insert(
            id,
            Rc::new(Callable {
                body,
                captured,
                name,
                namespace,
                builtin,
            }),
        );
        id
    }

    fn function(&self, id: u64) -> Result<Rc<Callable>, Error> {
        self.functions
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::eval("unknown function value"))
    }

    pub(super) fn collect_functions(&mut self) {
        fn add_value(value: &Value, pending: &mut Vec<u64>) {
            match value {
                Value::Function(id) => pending.push(*id),
                Value::Vector(values) => {
                    for value in values {
                        add_value(value, pending);
                    }
                }
                Value::Dict(values) => {
                    for (_, value) in values {
                        add_value(value, pending);
                    }
                }
                _ => {}
            }
        }
        fn add_bindings(bindings: &HashMap<Bytes, Binding>, pending: &mut Vec<u64>) {
            for slot in bindings.values().flat_map(|binding| &binding.slots) {
                if let Argument::Value(value) = slot {
                    add_value(value, pending);
                }
            }
        }

        let mut pending = Vec::new();
        add_bindings(&self.bindings, &mut pending);
        pending.extend(self.named_functions.values().copied());
        pending.extend(
            self.functions
                .iter()
                .filter_map(|(&id, function)| (Rc::strong_count(function) > 1).then_some(id)),
        );
        if let Some((value, _)) = &self.result {
            add_value(value, &mut pending);
        }
        let mut live = HashSet::new();
        while let Some(id) = pending.pop() {
            if live.insert(id)
                && let Some(capture) = self.functions.get(&id).and_then(|f| f.captured.as_ref())
            {
                add_bindings(&capture.bindings, &mut pending);
            }
        }
        self.functions.retain(|id, _| live.contains(id));
    }

    pub(super) fn named_definitions(
        &self,
    ) -> impl Iterator<Item = (&Bytes, &Command, &[u8], Option<&[u8]>)> {
        self.named_functions.iter().filter_map(|(name, id)| {
            let function = self.functions.get(id)?;
            Some((
                name,
                &function.body,
                function.namespace.as_slice(),
                function.builtin.as_deref(),
            ))
        })
    }
}

impl Shell {
    pub fn set_structured_data(&mut self, enabled: bool) {
        if enabled {
            self.vars.remove(b"RCRS_COMPAT".as_slice());
        } else {
            self.vars
                .insert(b"RCRS_COMPAT".to_vec(), vec![b"1".to_vec()]);
        }
        if enabled && self.structured.is_none() {
            let functions = self
                .functions
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Vec<_>>();
            self.structured = Some(Structured::default());
            if !self.inherited_ifs {
                self.vars
                    .insert(b"ifs".to_vec(), vec![super::DEFAULT_IFS.to_vec()]);
            }
            for &(name, value) in super::SEPARATORS {
                self.vars.insert(name.to_vec(), vec![value.to_vec()]);
            }
            self.initialize_namespace_library();
            self.sync_initial_pwd();
            for (name, body) in functions {
                let name = self.definition_name(name, true);
                if !namespaces::is_library_name(&name) {
                    self.define_callable(name, body);
                }
            }
        } else if !enabled {
            self.structured = None;
        }
    }

    pub fn structured_data(&self) -> bool {
        self.structured.is_some()
    }

    pub fn set_interactive_data(&mut self, interactive: bool) {
        if let Some(state) = &mut self.structured {
            state.interactive = interactive;
        }
    }

    pub fn take_data_result(&mut self) -> Option<Value> {
        self.take_data_result_with_display().map(|(value, _)| value)
    }

    /// Take the result and its optional presentation for the interactive prompt.
    pub fn take_data_result_with_display(&mut self) -> Option<(Value, Option<String>)> {
        let state = self.structured.as_mut()?;
        state.result.take()
    }

    /// Publish a structured result from a builtin or builtin handler.
    pub fn set_data_result(&mut self, value: Value) {
        self.set_data_result_with_display(value, None);
    }

    /// Publish a value with alternate text used only when it reaches the prompt.
    pub fn set_data_result_with_display(&mut self, value: Value, display: Option<String>) {
        if let Some(state) = &mut self.structured {
            state.result = Some((value, display));
        }
    }

    pub(super) fn reset_subshell_data(&mut self) {
        if let Some(state) = &mut self.structured {
            state.interactive = false;
            state.result = None;
        }
    }

    pub(super) fn discard_script_result(&mut self) {
        if self
            .structured
            .as_ref()
            .is_some_and(|state| !state.interactive)
        {
            self.take_data_result();
        }
    }

    pub(super) fn has_function(&self, name: &[u8]) -> bool {
        match &self.structured {
            Some(_) => self.selected_callable(name).is_some(),
            None => self.functions.contains_key(name),
        }
    }

    pub(super) fn active_function_definition(&self, name: &[u8]) -> Option<(&[u8], &Command)> {
        match &self.structured {
            Some(state) => {
                let function = state.functions.get(&self.selected_callable(name)?)?;
                function
                    .builtin
                    .is_none()
                    .then_some((function.name.as_deref()?, &function.body))
            }
            None => self
                .functions
                .get_key_value(name)
                .map(|(name, body)| (name.as_slice(), body)),
        }
    }

    pub(super) fn describe_typed_binding(
        &self,
        output: &mut impl Write,
        name: &[u8],
    ) -> io::Result<bool> {
        let Some(state) = &self.structured else {
            return Ok(false);
        };
        let (resolved, _) = self.resolve_name(name, false);
        let Some(arguments) = state.bindings.get(&resolved) else {
            return Ok(false);
        };
        output.write_all(&super::format::quote_word(name))?;
        output.write_all(b"=")?;
        if arguments.explicit_sequence {
            output.write_all(b"(")?;
        }
        for (index, argument) in arguments.slots.iter().enumerate() {
            if index > 0 {
                output.write_all(b" ")?;
            }
            match argument {
                Argument::Word(word) => {
                    output.write_all(&super::format::quote_word(word.as_bytes()))?
                }
                Argument::Value(value) => {
                    let rendered =
                        crate::data::encode("rcrs", value).unwrap_or_else(|_| format!("{value:?}"));
                    output.write_all(rendered.as_bytes())?;
                }
            }
        }
        if arguments.explicit_sequence {
            output.write_all(b")")?;
        }
        output.write_all(b"\n")?;
        Ok(true)
    }

    pub(super) fn define_callable(&mut self, name: Bytes, body: Command) {
        let namespace = namespaces::split(&name)
            .map(|(ns, _)| ns.to_vec())
            .unwrap_or_default();
        self.install_named_callable(name, body, namespace, None);
    }

    pub(super) fn install_named_callable(
        &mut self,
        name: Bytes,
        body: Command,
        namespace: Bytes,
        builtin: Option<Bytes>,
    ) {
        let state = self.structured.as_mut().expect("structured mode");
        let id = state.store(body, None, Some(name.clone()), namespace, builtin);
        state.named_functions.insert(name, id);
    }

    pub(super) fn define_library_callable(&mut self, name: Bytes, builtin: Bytes) {
        self.install_named_callable(
            name,
            Command::List(Vec::new()),
            b"rcrs".to_vec(),
            Some(builtin),
        );
    }

    pub(super) fn remove_callable(&mut self, name: &[u8]) {
        if let Some(state) = &mut self.structured {
            state.named_functions.remove(name);
        }
    }

    pub(super) fn name_callable(&mut self, name: Bytes, value: &Word) -> Result<(), Error> {
        let Some((slots, _)) = self.assignment_slots(value)? else {
            return Ok(());
        };
        let [Argument::Value(Value::Function(id))] = slots.as_slice() else {
            return Err(Error::runtime(
                "fn assignment requires exactly one callable",
            ));
        };
        let function = self.structured.as_ref().unwrap().function(*id)?;
        let action = if function.builtin.is_none()
            && matches!(&function.body, Command::List(commands) if commands.is_empty())
        {
            crate::jobs::SignalAction::Ignore
        } else {
            crate::jobs::SignalAction::Trap
        };
        self.set_signal_handler(&name, action)?;
        self.invalid_functions.remove(&name);
        if let Some(builtin) = &function.builtin {
            self.define_library_callable(name, builtin.clone());
        } else {
            self.define_callable(name, function.body.clone());
        }
        if self.dialect == Dialect::Rakitzis {
            self.set_status(0);
        }
        Ok(())
    }

    pub(super) fn lambda(&mut self, body: &Command) -> Value {
        let namespace = self.namespace_active();
        let mut captured = Snapshot {
            words: HashMap::new(),
            bindings: HashMap::new(),
        };
        for (name, key) in self.variable_capture_keys() {
            let (words, binding) = self.binding(&key);
            if let Some(words) = words {
                captured.words.insert(name.clone(), words);
            }
            if let Some(binding) = binding {
                captured.bindings.insert(name, binding);
            }
        }
        let state = self.structured.as_mut().unwrap();
        Value::Function(state.store(body.clone(), Some(captured), None, namespace, None))
    }

    fn selected_callable(&self, name: &[u8]) -> Option<u64> {
        let (name, _) = self.resolve_name(name, true);
        self.structured.as_ref()?.callable_name(&name)
    }

    pub(crate) fn is_library_command(&self, name: &[u8]) -> bool {
        self.selected_callable(name)
            .and_then(|id| self.structured.as_ref()?.functions.get(&id))
            .is_some_and(|function| function.builtin.is_some())
    }

    fn escaped_library_callable(&self, name: &[u8]) -> Option<u64> {
        let state = self.structured.as_ref()?;
        if namespaces::is_library_name(name) {
            return self.selected_callable(name);
        }
        let target = self.imported_function_key(name)?;
        let id = state.callable_name(target)?;
        state.functions.get(&id)?.builtin.as_ref()?;
        Some(id)
    }

    pub(super) fn call_data_name(&mut self, name: &[u8], args: Slots) -> Result<bool, Error> {
        let Some(id) = self.selected_callable(name) else {
            if self.missing_alias(name, true) {
                return Err(Error::runtime(format!(
                    "missing imported function member {:?}",
                    OsStr::from_bytes(name)
                )));
            }
            return Ok(false);
        };
        self.call_value(id, Some(name), args)?;
        Ok(true)
    }

    pub fn pin_function(&self, name: &[u8]) -> Option<PinnedFunction> {
        let id = self.selected_callable(name)?;
        let function = self.structured.as_ref()?.functions.get(&id)?.clone();
        Some(PinnedFunction { id, function })
    }

    pub fn run_pinned_function(
        &mut self,
        function: &PinnedFunction,
        name: &[u8],
        args: Vec<Argument>,
    ) -> Result<Value, Error> {
        self.run_entry(|shell| {
            shell.take_data_result();
            if !shell
                .structured
                .as_ref()
                .and_then(|state| state.functions.get(&function.id))
                .is_some_and(|current| Rc::ptr_eq(current, &function.function))
            {
                return Err(Error::eval("unknown pinned function"));
            }
            if let Err(error) = shell.call_value(function.id, Some(name), args) {
                shell.take_data_result();
                return Err(error);
            }
            let value = shell.require_result()?;
            shell.set_data_result(value);
            Ok(())
        })?;
        Ok(self.take_data_result().expect("successful function result"))
    }

    /// Invoke a callable value (`Value::Function` or string function name) with
    /// typed arguments, returning any structured result yielded by the callee.
    pub fn call_callable(
        &mut self,
        callable: &Value,
        args: Vec<Argument>,
    ) -> Result<Option<Value>, Error> {
        let callable = callable.clone();
        self.run_entry(|shell| {
            shell.take_data_result();
            match &callable {
                Value::Function(id) => shell.call_value(*id, None, args),
                Value::String(name) => {
                    if shell.call_data_name(name.as_bytes(), args)? {
                        Ok(())
                    } else {
                        Err(Error::eval(format!(
                            "unknown function {:?}",
                            OsStr::from_bytes(name.as_bytes())
                        )))
                    }
                }
                _ => Err(Error::runtime("expected a callable function or name")),
            }
            .inspect_err(|_| {
                shell.take_data_result();
            })
        })?;
        Ok(self.take_data_result())
    }

    /// Invoke a named shell callable with typed arguments and take its result.
    pub fn run_function_value(&mut self, name: &[u8], args: Vec<Argument>) -> Result<Value, Error> {
        self.run_entry(|shell| {
            shell.take_data_result();
            let called = shell.call_data_name(name, args);
            match called {
                Ok(true) => {
                    let value = shell.require_result()?;
                    shell.set_data_result(value);
                    Ok(())
                }
                Ok(false) => Err(Error::eval(format!(
                    "unknown function {:?}",
                    OsStr::from_bytes(name)
                ))),
                Err(error) => {
                    shell.take_data_result();
                    Err(error)
                }
            }
        })?;
        Ok(self.take_data_result().expect("successful function result"))
    }

    fn call_value(&mut self, id: u64, name: Option<&[u8]>, args: Slots) -> Result<(), Error> {
        self.take_data_result();
        let function = self
            .structured
            .as_ref()
            .expect("structured mode")
            .function(id)?;
        if let Some(builtin) = &function.builtin {
            return self.structured_builtin(builtin, &args).map(|_| ());
        }
        let previous_namespace = self.enter_namespace(function.namespace.clone());
        let frame = function.captured.clone().map(|captured| {
            let state = self.structured.as_mut().unwrap();
            let id = state.next_capture;
            state.next_capture += 1;
            let prefix = [namespaces::CAPTURE_PREFIX, id.to_string().as_bytes(), b"-"].concat();
            let previous = state
                .namespaces
                .capture
                .replace((function.namespace.clone(), prefix.clone()));
            for (name, words) in captured.words {
                self.vars.insert([prefix.as_slice(), &name].concat(), words);
            }
            for (name, binding) in captured.bindings {
                state
                    .bindings
                    .insert([prefix.as_slice(), &name].concat(), binding);
            }
            (prefix, previous)
        });
        let old_args = self.binding(b"*");
        self.assign_slots(b"*".to_vec(), args);
        let old_zero = (self.dialect == Dialect::Rakitzis).then(|| self.binding(b"0"));
        if self.dialect == Dialect::Rakitzis {
            let name = name.or(function.name.as_deref()).unwrap_or(b"lam");
            self.assign(b"0".to_vec(), vec![name.to_vec()]);
        }
        self.function_depth += 1;
        self.callback_depth += usize::from(frame.is_some());
        let evaluation = self.eval(&function.body);
        self.callback_depth -= usize::from(frame.is_some());
        self.function_depth -= 1;
        self.restore_binding(b"*".to_vec(), old_args);
        if let Some(old) = old_zero {
            self.restore_binding(b"0".to_vec(), old);
        }
        if let Some((prefix, previous)) = frame {
            self.vars.retain(|key, _| !key.starts_with(&prefix));
            let state = self.structured.as_mut().unwrap();
            state.bindings.retain(|key, _| !key.starts_with(&prefix));
            state.namespaces.capture = previous;
        }
        self.enter_namespace(previous_namespace);
        if matches!(self.flow, super::Flow::Return) {
            self.flow = super::Flow::Normal;
        }
        evaluation
    }

    fn callback(&mut self, id: u64, args: Vec<Value>) -> Result<Value, Error> {
        if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
            return Err(Error::failed_command());
        }
        self.dispatch_signal_traps()?;
        if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
            return Err(Error::failed_command());
        }
        self.callback_depth += 1;
        let result = self.call_value(id, None, args.into_iter().map(Argument::Value).collect());
        self.callback_depth -= 1;
        result?;
        self.dispatch_signal_traps()?;
        if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
            return Err(Error::failed_command());
        }
        self.require_result()
    }

    pub(super) fn lookup_slots(&self, name: &[u8]) -> Option<Slots> {
        let state = self.structured.as_ref()?;
        if name != b"0"
            && let Ok(number) = std::str::from_utf8(name).unwrap_or("").parse::<usize>()
            && let Some(args) = state.bindings.get(b"*".as_slice())
        {
            return Some(
                args.slots
                    .get(number.saturating_sub(1))
                    .cloned()
                    .into_iter()
                    .collect(),
            );
        }
        let (resolved, _) = self.resolve_name(name, false);
        state
            .bindings
            .get(&resolved)
            .map(|binding| binding.slots.clone())
            .or_else(|| {
                self.lookup(name).map(|values| {
                    values
                        .into_iter()
                        .map(|bytes| Argument::Word(OsString::from_vec(bytes)))
                        .collect()
                })
            })
    }

    pub(super) fn binding(&self, name: &[u8]) -> (Option<Values>, Option<Binding>) {
        (
            self.vars.get(name).cloned(),
            self.structured
                .as_ref()
                .and_then(|state| state.bindings.get(name).cloned()),
        )
    }

    pub(super) fn restore_binding(&mut self, name: Bytes, old: (Option<Values>, Option<Binding>)) {
        self.restore(name.clone(), old.0);
        if let Some(state) = &mut self.structured {
            if let Some(values) = old.1 {
                state.bindings.insert(name, values);
            } else {
                state.bindings.remove(&name);
            }
        }
    }

    pub(super) fn validate_status_slots(
        &self,
        name: &[u8],
        values: &[Argument],
    ) -> Result<(), Error> {
        if name == b"status" {
            self.status_slots(values)?;
        }
        Ok(())
    }

    fn status_slots(&self, values: &[Argument]) -> Result<Values, Error> {
        let words = strict_word_arguments(values)?;
        if self.dialect == Dialect::Rakitzis {
            super::parse_status(words.iter().map(Vec::as_slice), true)
                .map_err(|error| Error::runtime(error.message))
        } else {
            Ok(words)
        }
    }

    pub(super) fn assign_slots(&mut self, name: Bytes, values: Slots) {
        self.assign_slots_with_origin(name, values, false);
    }

    fn assign_slots_with_origin(&mut self, name: Bytes, values: Slots, explicit_sequence: bool) {
        if name == b"status" {
            match self.status_slots(&values) {
                Ok(words) => self.assign(name, words),
                Err(_) => self.set_status(1),
            }
            return;
        }
        if values
            .iter()
            .any(|value| matches!(value, Argument::Value(_)))
        {
            self.vars.remove(&name);
            let pair: &[u8] = match name.as_slice() {
                b"path" => b"PATH",
                b"PATH" => b"path",
                _ => b"",
            };
            if !pair.is_empty() {
                self.vars.remove(pair);
                self.structured.as_mut().unwrap().bindings.remove(pair);
            }
            self.structured
                .as_mut()
                .expect("structured mode")
                .bindings
                .insert(
                    name,
                    Binding {
                        slots: values,
                        explicit_sequence,
                    },
                );
        } else {
            self.assign(
                name,
                values
                    .into_iter()
                    .map(|value| match value {
                        Argument::Word(word) => word.into_vec(),
                        Argument::Value(_) => unreachable!("checked byte-only list"),
                    })
                    .collect(),
            );
        }
    }

    pub(super) fn data_assignment(
        &mut self,
        name: Bytes,
        value: &Word,
        body: Option<&Command>,
    ) -> Result<(), Error> {
        let Some((slots, explicit_sequence)) = self.assignment_slots(value)? else {
            return Ok(());
        };
        self.validate_status_slots(&name, &slots)?;
        if let Some(body) = body.filter(|body| !only_assignments(body)) {
            let previous = self.binding(&name);
            let paired = match name.as_slice() {
                b"path" => Some(b"PATH".to_vec()),
                b"PATH" => Some(b"path".to_vec()),
                _ => None,
            }
            .map(|name| {
                let old = self.binding(&name);
                (name, old)
            });
            self.assign_slots_with_origin(name.clone(), slots, explicit_sequence);
            self.temporary_assignment_depth += 1;
            let result = self.eval(body);
            self.temporary_assignment_depth -= 1;
            if self.restore_temporary_status(&name) {
                self.restore_binding(name, previous);
            }
            if let Some((key, old)) = paired {
                self.restore_binding(key, old);
            }
            result?;
        } else {
            self.assign_slots_with_origin(name, slots, explicit_sequence);
            if let Some(body) = body {
                self.eval(body)?;
            }
            self.errexit();
        }
        Ok(())
    }

    fn assignment_slots(&mut self, value: &Word) -> Result<Option<(Slots, bool)>, Error> {
        let expanded = if let super::WordKind::ResultGroup(command) = &value.kind {
            self.eval_mode(command, true)?;
            // A direct return, yield, break, continue, or exit belongs to
            // the surrounding scope. It is not a producer returning here.
            if !matches!(self.flow, super::Flow::Normal) {
                return Ok(None);
            }
            if let Some(outcome) = self.last_substitution_failure {
                return Err(Error::substitution_failure(outcome, ""));
            }
            (vec![value_argument(self.require_result()?)], false)
        } else {
            let expanded = self.arguments_with_origin(std::slice::from_ref(value))?;
            if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
                return Ok(None);
            }
            expanded
        };
        Ok(Some(expanded))
    }

    fn require_result(&mut self) -> Result<Value, Error> {
        let value = self.take_data_result();
        if !self.status_success() {
            if let Some(mut error) = self.last_runtime_error.clone() {
                error.runtime_failure = Some(crate::core::RuntimeFailure::Propagate);
                return Err(error);
            }
            return Err(Error::failed_command());
        }
        value.ok_or_else(|| Error::runtime("command returned no structured value"))
    }

    pub(super) fn unpack(
        &mut self,
        mode: UnpackMode,
        operand: &UnpackOperand,
    ) -> Result<Vec<Field>, Error> {
        let value = match operand {
            UnpackOperand::Value(word) => {
                let mut slots = self.typed_arguments(std::slice::from_ref(word))?;
                if slots.len() != 1 {
                    return Err(Error::runtime("unpack requires exactly one value"));
                }
                into_value(slots.pop().unwrap())
            }
            UnpackOperand::Call(command) => {
                self.eval_mode(command, true)?;
                if let Some(outcome) = self.last_substitution_failure {
                    return Err(Error::substitution_failure(outcome, ""));
                }
                self.require_result()?
            }
        };
        match mode {
            UnpackMode::OneLevel => Ok(unpack_collection(value)?
                .into_iter()
                .map(slot_field)
                .collect()),
            UnpackMode::Recursive => Ok(operations::project(&value)
                .map_err(Error::runtime)?
                .into_iter()
                .map(|word| Field::new(word, false))
                .collect()),
        }
    }

    pub(super) fn expand_slots(
        &mut self,
        mut values: Slots,
        operator: Op,
        indices: Option<&[Subscript]>,
        positional_list: bool,
        mut explicit_sequence: bool,
    ) -> Result<Vec<Field>, Error> {
        let mut selected_count = None;
        let mut select_positional_slots = positional_list || explicit_sequence;
        let mut structured_traversal = false;
        for group in indices.into_iter().flatten() {
            let args = match group {
                Subscript::Path(words) => {
                    vec![Argument::Value(list_value(self.typed_arguments(words)?))]
                }
                Subscript::Positions(words) => self.typed_arguments(words)?,
            };
            let has_path = args
                .iter()
                .any(|arg| matches!(arg, Argument::Value(Value::Vector(_))));
            // A true rc sequence uses classic positional subscripts even
            // when a single slot happens to contain a structured value.
            // Once a structured lookup has begun, subsequent groups must
            // traverse its result as data, including a selected scalar.
            let select_collection = !select_positional_slots
                && matches!(values.as_slice(), [slot] if structured_traversal || has_path || matches!(slot, Argument::Value(Value::Vector(_) | Value::Dict(_) | Value::Namespace(_))));
            if select_collection {
                let collection = into_value(values.pop().unwrap());
                let (value, count) = self.select_collection(&collection, args)?;
                values = vec![value_argument(value)];
                explicit_sequence = false;
                structured_traversal = true;
                selected_count = Some(count);
            } else {
                if matches!(group, Subscript::Path(_)) {
                    return Err(Error::runtime("structured lookup requires a collection"));
                }
                let mut selected = Vec::new();
                let positions = byte_arguments(&args)?;
                let single_position = positions.len() == 1 && !positions[0].contains(&b'-');
                for index in &positions {
                    select(index, &values, &mut selected)
                        .map_err(|error| Error::runtime(error.message))?;
                }
                selected_count = Some(selected.len());
                // Keep the rc sequence provenance for iteration. Chaining a
                // single positional lookup still traverses the intact slot.
                explicit_sequence = true;
                select_positional_slots = !single_position || selected.len() != 1;
                values = selected;
            }
        }
        if operator == Op::Count {
            let count = selected_count.unwrap_or({
                if !positional_list && !explicit_sequence {
                    match values.as_slice() {
                        [Argument::Value(Value::Vector(items))] => items.len(),
                        [Argument::Value(Value::Dict(entries))] => entries.len(),
                        _ => values.len(),
                    }
                } else {
                    values.len()
                }
            });
            return Ok(vec![Field::new(count.to_string().into_bytes(), false)]);
        }
        if operator == Op::Join {
            return Ok(vec![Field::new(
                byte_arguments(&values)?.join(&b' '),
                false,
            )]);
        }
        Ok(values
            .into_iter()
            .map(|slot| {
                let mut field = slot_field(slot);
                field.explicit_sequence = explicit_sequence;
                field
            })
            .collect())
    }

    fn select_collection(&self, value: &Value, args: Slots) -> Result<(Value, usize), Error> {
        let mut multiple = args.len() != 1;
        let mut selected = Vec::new();
        for arg in args {
            let selector = into_value(arg);
            if let Value::Vector(items) = value
                && let Some(bytes) = word_bytes(&selector)
                && bytes.contains(&b'-')
            {
                select(bytes, items, &mut selected)
                    .map_err(|error| Error::runtime(error.message))?;
                multiple = true;
                continue;
            }
            let result = operations::select_path_with(value, &selector, None, |id, parts| {
                self.select_namespace_path(id, parts)
            })
            .map_err(Error::runtime)?;
            if operations::multiple_paths(&selector) {
                let Value::Vector(items) = result else {
                    unreachable!()
                };
                selected.extend(items);
                multiple = true;
            } else {
                selected.push(result);
            }
        }
        let count = selected.len();
        let result = if multiple {
            Value::Vector(selected)
        } else {
            selected.pop().unwrap()
        };
        Ok((result, count))
    }

    pub(super) fn dictionary(&mut self, pairs: &[(Word, Word)]) -> Result<Value, Error> {
        let mut entries = Vec::with_capacity(pairs.len());
        let mut keys = HashSet::with_capacity(pairs.len());
        for (key, value) in pairs {
            let key_args = self.typed_arguments(std::slice::from_ref(key))?;
            let [Argument::Word(key_arg)] = key_args.as_slice() else {
                return Err(Error::runtime_at(
                    key.span.clone(),
                    "dictionary key must be one string",
                ));
            };
            let key_text = key_arg.to_str().ok_or_else(|| {
                Error::runtime_at(key.span.clone(), "dictionary key must be UTF-8")
            })?;
            if !keys.insert(key_text.to_owned()) {
                return Err(Error::runtime_at(
                    key.span.clone(),
                    format!("duplicate dictionary key {key_text:?}"),
                ));
            }
            let mut values = self.typed_arguments(std::slice::from_ref(value))?;
            if values.len() != 1 {
                return Err(Error::runtime_at(
                    value.span.clone(),
                    "dictionary value must produce exactly one argument",
                ));
            }
            entries.push((key_text.to_owned(), into_value(values.pop().unwrap())));
        }
        Ok(Value::Dict(entries))
    }

    pub(super) fn is_explicit_sequence(&self, name: &[u8]) -> bool {
        let (resolved, _) = self.resolve_name(name, false);
        let name = resolved.as_slice();
        name == b"*"
            || self
                .structured
                .as_ref()
                .and_then(|state| state.bindings.get(name))
                .is_some_and(|binding| binding.explicit_sequence)
    }

    pub(super) fn iteration_arguments(&mut self, words: &[Word]) -> Result<Slots, Error> {
        let (mut arguments, explicit_sequence) = self.arguments_with_origin(words)?;
        if !explicit_sequence
            && matches!(
                arguments.as_slice(),
                [Argument::Value(Value::Vector(_) | Value::Dict(_))]
            )
        {
            return unpack_collection(into_value(arguments.pop().unwrap()));
        }
        Ok(arguments)
    }

    pub(super) fn shift_data(&mut self, count: usize) -> Result<bool, Error> {
        let Some(args) = self
            .structured
            .as_mut()
            .and_then(|state| state.bindings.get_mut(b"*".as_slice()))
        else {
            return Ok(false);
        };
        if count > args.slots.len() {
            return Err(Error::runtime("cannot shift"));
        }
        args.slots.drain(..count);
        self.set_status(0);
        Ok(true)
    }

    pub(super) fn typed_arguments(&mut self, words: &[Word]) -> Result<Slots, Error> {
        Ok(self.arguments_with_origin(words)?.0)
    }

    fn arguments_with_origin(&mut self, words: &[Word]) -> Result<(Slots, bool), Error> {
        let dotfiles = self.dialect == Dialect::Plan9Port;
        let mut arguments = Vec::new();
        let mut explicit_sequence = words.len() != 1;
        for field in self.fields(words)? {
            explicit_sequence |= field.explicit_sequence;
            if let Some(value) = field.value {
                arguments.push(Argument::Value(value));
            } else {
                arguments.extend(
                    glob(field, dotfiles)
                        .into_iter()
                        .map(|word| Argument::Word(OsString::from_vec(word))),
                );
            }
        }
        explicit_sequence |= arguments.len() > 1;
        Ok((arguments, explicit_sequence))
    }

    pub(super) fn execute_data(&mut self, arguments: &[Argument], tail: bool) -> Result<(), Error> {
        self.dispatch_data(arguments, tail, None)
    }

    fn dispatch_data(
        &mut self,
        arguments: &[Argument],
        tail: bool,
        projection: Option<&str>,
    ) -> Result<(), Error> {
        let Some((command, args)) = arguments.split_first() else {
            return Ok(());
        };
        let command = match command {
            Argument::Value(Value::Function(id)) => {
                return self.call_value(*id, None, args.to_vec());
            }
            Argument::Value(value) if args.is_empty() => {
                self.set_data_result(value.clone());
                self.set_status(0);
                return Ok(());
            }
            Argument::Value(_) => {
                return Err(Error::runtime(
                    "a non-callable structured value in command position cannot take arguments",
                ));
            }
            Argument::Word(word) => word.as_bytes(),
        };
        if !command.contains(&b'/') {
            if self.call_data_name(command, args.to_vec())? {
                return Ok(());
            }
            if namespaces::split(command).is_some() {
                return Err(Error::runtime(format!(
                    "unknown namespace function {:?}",
                    OsStr::from_bytes(command)
                )));
            }
        }
        if command == b"builtin"
            && let Some((Argument::Word(name), rest)) = args.split_first()
        {
            if let Some(id) = self.escaped_library_callable(name.as_bytes()) {
                return self.call_value(id, None, rest.to_vec());
            }
            match name.as_bytes() {
                b"yield" => {
                    self.structured_builtin(b"yield", rest)?;
                    return Ok(());
                }
                b"namespace" => return self.namespace_command(rest),
                b"import" => return self.import_namespace(rest),
                _ => {}
            }
            if rest.iter().any(|arg| matches!(arg, Argument::Value(_)))
                && self.invoke_argument_builtin_handler(args)
            {
                return Ok(());
            }
        }
        match command {
            b"yield" => {
                self.structured_builtin(command, args)?;
                return Ok(());
            }
            b"namespace" => return self.namespace_command(args),
            b"import" => return self.import_namespace(args),
            _ => {}
        }
        if command != b"builtin"
            && arguments
                .iter()
                .any(|arg| matches!(arg, Argument::Value(_)))
            && self.invoke_argument_builtin_handler(arguments)
        {
            return Ok(());
        }
        let words = byte_arguments(arguments)?;
        self.execute_projected(&words, tail, projection)
    }

    pub(super) fn apply_byte_result(
        &mut self,
        boundary: &super::ByteOutputBoundary,
    ) -> Result<(), Error> {
        if self.result_consumers != 0 {
            return Ok(());
        }
        while !self.check_interrupt()
            && matches!(self.flow, super::Flow::Normal)
            && self.status_success()
        {
            let Some(value) = self.take_data_result() else {
                break;
            };
            let words = operations::project(&value).map_err(Error::runtime)?;
            if words.is_empty() {
                break;
            }
            let preview = projected_arguments(boundary, &words);
            let arguments = words
                .into_iter()
                .map(|word| Argument::Word(OsString::from_vec(word)))
                .collect::<Vec<_>>();
            self.dispatch_data(&arguments, false, Some(&preview))
                .map_err(|mut error| {
                    error.message = format!("{preview}: {}", error.message);
                    error
                })?;
            self.dispatch_signal_traps()?;
        }
        Ok(())
    }

    pub(super) fn eval_data_pipe(
        &mut self,
        command: &Command,
        output: Option<&super::ByteOutputBoundary>,
    ) -> Result<(), Error> {
        fn stages<'a>(command: &'a Command, out: &mut Vec<&'a Command>) {
            if let Command::DataPipe(left, right) = command {
                stages(left, out);
                stages(right, out);
            } else {
                out.push(command);
            }
        }
        let mut commands = Vec::new();
        stages(command, &mut commands);
        let mut incoming = None;
        let last = commands.len() - 1;
        for (index, stage) in commands.into_iter().enumerate() {
            if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
                break;
            }
            self.take_data_result();
            self.last_runtime_error = None;
            self.last_substitution_failure = None;
            let Command::Simple(words, redirections) = stage else {
                return Err(Error::eval("data pipe requires simple commands"));
            };
            let caller = if index != last {
                self.data_producer_stdout(output)?
            } else {
                super::RestoreFds(Vec::new())
            };
            let mut arguments = self.typed_arguments(words)?;
            if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
                break;
            }
            if arguments.is_empty() {
                return Err(Error::runtime("data pipe stage has no command"));
            }
            if let Some(value) = incoming.take() {
                arguments.push(value_argument(value));
            }
            let saved = self.redirect(redirections)?;
            let previous = std::mem::replace(&mut self.data_pipe_stage, true);
            self.result_consumers += usize::from(index != last);
            let result = self.execute_data(&arguments, false);
            self.result_consumers -= usize::from(index != last);
            self.data_pipe_stage = previous;
            self.finish_runtime_failure(result)?;
            if index == last
                && let Some(boundary) = self.redirected_output(redirections, output)
            {
                let result = self.apply_byte_result(boundary);
                self.finish_runtime_failure(result)?;
            }
            self.errexit();
            self.dispatch_signal_traps()?;
            if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
                break;
            }
            if index != last {
                if !self.status_success() {
                    self.take_data_result();
                    break;
                }
                match self.require_result() {
                    Ok(value) => incoming = Some(value),
                    Err(error) => {
                        self.finish_runtime_failure(Err(error))?;
                        break;
                    }
                }
            }
            drop(saved);
            drop(caller);
        }
        Ok(())
    }

    fn structured_builtin(&mut self, command: &[u8], args: &[Argument]) -> Result<bool, Error> {
        match command {
            b"yield" => {
                if self.function_depth == 0 {
                    return Err(Error::eval("yield outside a function"));
                }
                let [argument] = args else {
                    return Err(Error::runtime("yield requires one value"));
                };
                let value = argument.to_value();
                self.set_data_result(value);
                self.set_status(0);
                self.flow = super::Flow::Return;
            }
            b"ref" => {
                let [Argument::Word(name)] = args else {
                    return Err(Error::runtime("usage: ref NAME"));
                };
                let id = self
                    .selected_callable(name.as_bytes())
                    .ok_or_else(|| Error::runtime(format!("unknown function {:?}", name)))?;
                self.set_data_result(Value::Function(id));
                self.set_status(0);
            }
            b"to" => match args {
                [Argument::Word(format), value] => {
                    self.write_document(utf8(format)?, false, value)?;
                }
                [Argument::Word(option), Argument::Word(format), value]
                    if option == "--pretty" && format == "rcrs" =>
                {
                    self.write_document("rcrs", true, value)?;
                }
                _ => {
                    return Err(Error::runtime(
                        "usage: to FORMAT VALUE | to --pretty rcrs VALUE",
                    ));
                }
            },
            b"get" => {
                let values = arguments_to_values(args);
                let [path, default @ .., value] = values.as_slice() else {
                    return Err(Error::runtime("usage: get PATH [DEFAULT] VALUE"));
                };
                if default.len() > 1 {
                    return Err(Error::runtime("usage: get PATH [DEFAULT] VALUE"));
                }
                let result =
                    operations::select_path_with(value, path, default.first(), |id, parts| {
                        self.select_namespace_path(id, parts)
                    })
                    .map_err(Error::runtime)?;
                self.set_data_result(result);
                self.set_status(0);
            }
            b"has?" if let [path, value] = args => {
                let (path, value) = (into_value(path.clone()), into_value(value.clone()));
                let result = operations::has_with(&value, &path, |id, parts| {
                    self.select_namespace_path(id, parts)
                })
                .map_err(Error::runtime)?;
                self.set_data_result(Value::Bool(result));
                self.set_status(0);
            }
            _ if operations::is_operation(command) => {
                if command == b"read" {
                    match read_document_interruptible(args) {
                        Ok(value) => {
                            self.set_data_result(value);
                            self.set_status(0);
                        }
                        Err(ReadError::Interrupted) => {
                            if self.handle_read_interrupt()? {
                                return Ok(true);
                            }
                            return Err(Error::runtime("read interrupted"));
                        }
                        Err(ReadError::Message(message)) => {
                            return Err(Error::runtime(message));
                        }
                    }
                    return Ok(true);
                }
                let mut callback_error = None;
                let mut unwound = false;
                let values = arguments_to_values(args);
                let result = operations::operate(command, values, |id, args| {
                    match self.callback(id, args) {
                        Ok(value) => Ok(value),
                        Err(error) => {
                            if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
                                unwound = true;
                                return Err(String::new());
                            }
                            let message = error.to_string();
                            callback_error = Some(error);
                            Err(message)
                        }
                    }
                });
                if unwound || self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) {
                    return Ok(true);
                }
                if let Some(error) = callback_error {
                    return Err(error);
                }
                self.set_data_result(result.map_err(Error::runtime)?);
                self.set_status(0);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn write_document(
        &mut self,
        format: &str,
        pretty: bool,
        argument: &Argument,
    ) -> Result<(), Error> {
        let value = argument.to_value();
        let document = if pretty {
            crate::data::encode_pretty_document(&value)
        } else {
            crate::data::encode_document(format, &value)
        }
        .map_err(Error::runtime)?;
        let output_error = |error: io::Error| Error::runtime(format!("to: {error}"));
        // Write through an owned duplicate of the active stdout descriptor.
        // Rust's global stdout stream silently accepts writes to a closed fd.
        let descriptor = crate::unix::dup_above_cloexec(libc::STDOUT_FILENO, 3)
            .map_err(output_error)?
            .ok_or_else(|| Error::runtime("to: stdout is closed"))?;
        let mut stdout = std::fs::File::from(descriptor);
        stdout
            .write_all(document.strip_suffix('\n').unwrap_or(&document).as_bytes())
            .map_err(output_error)?;
        stdout.write_all(b"\n").map_err(output_error)?;
        self.take_data_result();
        self.set_status(0);
        Ok(())
    }
}

fn utf8(word: &OsStr) -> Result<&str, Error> {
    word.to_str()
        .ok_or_else(|| Error::runtime("format must be UTF-8"))
}

fn arguments_to_values(args: &[Argument]) -> Vec<Value> {
    args.iter().map(Argument::to_value).collect()
}

enum ReadError {
    Interrupted,
    Message(String),
}

fn read_document_interruptible(args: &[Argument]) -> Result<Value, ReadError> {
    use std::os::fd::AsRawFd;

    let [format, path] = args else {
        return Err(ReadError::Message("invalid arguments to read".into()));
    };
    let format_value = format.to_value();
    let format = operations::string(&format_value).map_err(ReadError::Message)?;
    let path_value = path.to_value();
    let path_bytes = operations::string_bytes(&path_value).map_err(ReadError::Message)?;
    let path = std::path::Path::new(OsStr::from_bytes(path_bytes));
    let mut input = Vec::new();
    let read_result = if path_bytes == b"-" {
        crate::core::process::read_pipeline_input(
            io::stdin(),
            libc::STDIN_FILENO,
            &mut input,
            crate::data::MAX_INPUT_BYTES + 1,
        )
    } else {
        std::fs::File::open(path).and_then(|file| {
            let fd = file.as_raw_fd();
            crate::core::process::read_pipeline_input(
                file,
                fd,
                &mut input,
                crate::data::MAX_INPUT_BYTES + 1,
            )
        })
    };
    if let Err(error) = read_result {
        if error.kind() == io::ErrorKind::Interrupted {
            return Err(ReadError::Interrupted);
        }
        return Err(ReadError::Message(format!("{}: {error}", path.display())));
    }
    crate::data::parse_document(format, &input)
        .map_err(|error| ReadError::Message(format!("{}: {error}", path.display())))
}

#[cfg(test)]
fn read_document(args: &[Argument]) -> Result<Value, String> {
    read_document_interruptible(args).map_err(|error| match error {
        ReadError::Interrupted => "read interrupted".into(),
        ReadError::Message(message) => message,
    })
}

fn projected_arguments(boundary: &super::ByteOutputBoundary, words: &[Bytes]) -> String {
    fn preview(word: &[u8]) -> String {
        let (prefix, suffix) = if word.len() > 64 {
            (&word[..64], "…")
        } else {
            (word, "")
        };
        format!(
            "'{}{suffix}'",
            super::super::display_text(prefix).replace("'", "''")
        )
    }

    let mut arguments = words
        .iter()
        .take(4)
        .map(|word| preview(word))
        .collect::<Vec<_>>();
    if words.len() > 4 {
        arguments.push("…".into());
    }
    let place = match boundary {
        super::ByteOutputBoundary::Pipe(_) => "stdout pipe",
        super::ByteOutputBoundary::Redirect => "stdout redirection",
    };
    format!(
        "{place} projected a structured value and tried to execute {} with argv ({}). Use :to json or printf to send data",
        arguments[0],
        arguments.join(" ")
    )
}

// Conventional function environment entries are parsed by a legacy rc reader.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_typed_callback_accepts_context_and_requires_a_structured_result() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let mut shell = Shell::new(dialect, "rcrs".into(), Vec::new());
            shell.set_structured_data(true);
            shell.run(b"fn prompt-value { yield {{$1, $2}} }; fn final-value { :get cwd $1 }; fn no-value { true }").unwrap();
            let path = Value::Bytes(b"/tmp/path \xff".to_vec());
            let context = Value::Dict(vec![("cwd".into(), path.clone())]);
            assert_eq!(
                shell
                    .run_function_value(
                        b"prompt-value",
                        vec![Argument::Word("".into()), Argument::Value(context.clone())]
                    )
                    .unwrap(),
                Value::Vector(vec![Value::String(String::new()), context.clone()])
            );
            assert_eq!(
                shell
                    .run_function_value(b"final-value", vec![Argument::Value(context)])
                    .unwrap(),
                path
            );
            assert!(shell.run_function_value(b"no-value", Vec::new()).is_err());
            assert!(shell.run_function_value(b"missing", Vec::new()).is_err());
        }
    }

    #[test]
    fn reclaims_unreachable_functions_but_keeps_nested_captures() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        shell
            .run(b"f=lam{ yield kept }; outer=lam{ yield lam{ value=$f; yield $value } }; fn keep { alias=$1 }; $outer |> keep")
            .unwrap();
        let library_count = namespaces::library_members().count();
        assert_eq!(
            shell.structured.as_ref().unwrap().functions.len(),
            library_count + 4
        );
        shell.run(b"outer=(); f=(); fn keep").unwrap();
        assert_eq!(
            shell.structured.as_ref().unwrap().functions.len(),
            library_count + 2
        );
        shell.run(b"alias=()").unwrap();
        assert_eq!(
            shell.structured.as_ref().unwrap().functions.len(),
            library_count
        );
    }

    #[test]
    fn pinned_callback_survives_redefinition() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        shell.run(b"fn render { yield old }").unwrap();
        let callback = shell.pin_function(b"render").unwrap();
        shell.run(b"fn render { yield new }").unwrap();
        assert_eq!(
            shell
                .run_pinned_function(&callback, b"render", Vec::new())
                .unwrap(),
            Value::String("old".into())
        );
        assert_eq!(
            shell.run_function_value(b"render", Vec::new()).unwrap(),
            Value::String("new".into())
        );
    }

    #[test]
    fn read_document_preserves_utf8_bytes_format_and_dictionary_type_error() {
        let valid_bytes_format = read_document(&[
            Argument::Value(Value::Bytes(b"json".to_vec())),
            Argument::Word(OsString::from("/rcrs-nonexistent-bytes-format-check")),
        ])
        .unwrap_err();
        assert!(
            valid_bytes_format.contains("/rcrs-nonexistent-bytes-format-check"),
            "valid UTF-8 Value::Bytes format should proceed to open path, got: {valid_bytes_format}"
        );

        let invalid_utf8_format = read_document(&[
            Argument::Value(Value::Bytes(vec![0xff])),
            Argument::Word(OsString::from("-")),
        ]);
        assert_eq!(
            invalid_utf8_format,
            Err("expected a valid UTF-8 string".into())
        );

        let dict_path = read_document(&[
            Argument::Word(OsString::from("json")),
            Argument::Value(Value::Dict(Vec::new())),
        ]);
        assert_eq!(dict_path, Err("expected string, got dictionary".into()));
    }
}

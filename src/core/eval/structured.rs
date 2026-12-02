use super::{Bytes, Field, Shell, Values, Word, glob, only_assignments, select};
use crate::core::syntax::{BindSource, Command, Op};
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
    pub(super) fn bytes(&self) -> Result<&[u8], Error> {
        match self {
            Self::Word(word) => Ok(word.as_bytes()),
            Self::Value(_) => Err(Error::eval(
                "structured value requires explicit word projection",
            )),
        }
    }
}

type Slots = Vec<Argument>;
type TypedHandler = Box<dyn FnMut(&mut Shell, &[Argument]) -> Option<i32>>;

#[derive(Default)]
pub(super) struct Structured {
    pub(super) bindings: HashMap<Bytes, Slots>,
    functions: HashMap<u64, Rc<Callable>>,
    next_function: u64,
    command_globals: Vec<HashMap<Bytes, u64>>,
    interactive: bool,
    pub(super) result: Option<Value>,
    hook: Option<TypedHandler>,
}

#[derive(Clone)]
struct Snapshot {
    words: HashMap<Bytes, Values>,
    bindings: HashMap<Bytes, Slots>,
}

struct Callable {
    body: Command,
    captured: Option<Snapshot>,
    name: Option<Bytes>,
}

impl Structured {
    pub(super) fn callable_name(&self, name: &[u8]) -> Option<u64> {
        match self.bindings.get(name)?.as_slice() {
            [Argument::Value(Value::Function(id))] => Some(*id),
            _ => None,
        }
    }

    fn store(&mut self, body: Command, captured: Option<Snapshot>, name: Option<Bytes>) -> Value {
        let id = self.next_function;
        self.next_function += 1;
        self.functions.insert(
            id,
            Rc::new(Callable {
                body,
                captured,
                name,
            }),
        );
        Value::Function(id)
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
        fn add_bindings(bindings: &HashMap<Bytes, Slots>, pending: &mut Vec<u64>) {
            for slot in bindings.values().flatten() {
                if let Argument::Value(value) = slot {
                    add_value(value, pending);
                }
            }
        }

        let mut pending = Vec::new();
        add_bindings(&self.bindings, &mut pending);
        if let Some(value) = &self.result {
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

    pub(super) fn named_definitions(&self) -> impl Iterator<Item = (&Bytes, &Command)> {
        self.bindings.iter().filter_map(|(name, arguments)| {
            let [Argument::Value(Value::Function(id))] = arguments.as_slice() else {
                return None;
            };
            let function = self.functions.get(id)?;
            (function.captured.is_none()
                && function.name.as_ref() == Some(name)
                && !uses_structured(&function.body))
            .then_some((name, &function.body))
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
            for (name, body) in functions {
                self.define_callable(name, body);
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
        self.structured.as_mut()?.result.take()
    }

    pub(crate) fn set_data_result(&mut self, value: Value) {
        if let Some(state) = &mut self.structured {
            state.result = Some(value);
        }
    }

    pub fn set_data_builtin_handler(
        &mut self,
        handler: impl FnMut(&mut Shell, &[Argument]) -> Option<i32> + 'static,
    ) {
        if let Some(state) = &mut self.structured {
            state.hook = Some(Box::new(handler));
        }
    }

    pub(super) fn detached_data(&mut self) {
        if let Some(state) = &mut self.structured {
            state.interactive = false;
            state.result = None;
            state.hook = None;
        }
    }

    pub(super) fn ensure_consumed(&mut self) -> Result<(), Error> {
        if self.take_data_result().is_some() {
            return Err(Error::eval(
                "unconsumed structured value: bind with :=, emit it, or use data discard",
            ));
        }
        Ok(())
    }

    pub(super) fn retain_top_level_value(&mut self) -> Result<(), Error> {
        if self
            .structured
            .as_ref()
            .is_some_and(|state| !state.interactive)
        {
            self.ensure_consumed()?;
        }
        Ok(())
    }

    pub(super) fn has_function(&self, name: &[u8]) -> bool {
        match &self.structured {
            Some(state) => state.callable_name(name).is_some(),
            None => self.functions.contains_key(name),
        }
    }

    pub(super) fn active_function_body(&self, name: &[u8]) -> Option<&Command> {
        match &self.structured {
            Some(state) => Some(&state.functions.get(&state.callable_name(name)?)?.body),
            None => self.functions.get(name),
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
        let Some(arguments) = state.bindings.get(name) else {
            return Ok(false);
        };
        if state.callable_name(name).is_some() {
            return Ok(false);
        }
        output.write_all(&super::format::quote_word(name))?;
        output.write_all(b" = ")?;
        for (index, argument) in arguments.iter().enumerate() {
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
        output.write_all(b"\n")?;
        Ok(true)
    }

    pub(super) fn define_callable(&mut self, name: Bytes, body: Command) {
        let state = self.structured.as_mut().expect("structured mode");
        let function = state.store(body, None, Some(name.clone()));
        self.assign_slots(name, vec![Argument::Value(function)]);
    }

    pub(super) fn remove_callable(&mut self, name: &[u8]) {
        if let Some(state) = &mut self.structured
            && state.callable_name(name).is_some()
        {
            state.bindings.remove(name);
        }
    }

    pub(super) fn lambda(&mut self, body: &Command) -> Value {
        let state = self.structured.as_mut().expect("structured mode");
        let captured = Snapshot {
            words: self.vars.clone(),
            bindings: state.bindings.clone(),
        };
        state.store(body.clone(), Some(captured), None)
    }

    fn selected_callable(&self, name: &[u8]) -> Option<u64> {
        let state = self.structured.as_ref()?;
        if state.bindings.contains_key(name) || self.vars.contains_key(name) {
            return state.callable_name(name);
        }
        state
            .command_globals
            .iter()
            .rev()
            .find_map(|frame| frame.get(name).copied())
    }

    pub(super) fn call_data_name(&mut self, name: &[u8], args: Slots) -> Result<bool, Error> {
        let Some(id) = self.selected_callable(name) else {
            return Ok(false);
        };
        self.call_value(id, Some(name), args)?;
        Ok(true)
    }

    fn call_value(&mut self, id: u64, name: Option<&[u8]>, args: Slots) -> Result<(), Error> {
        let function = self
            .structured
            .as_ref()
            .expect("structured mode")
            .function(id)?;
        let snapshot = function.captured.clone().map(|captured| {
            let words = std::mem::replace(&mut self.vars, captured.words);
            let state = self.structured.as_mut().expect("structured mode");
            let bindings = std::mem::replace(&mut state.bindings, captured.bindings);
            // Bare command lookup can reach newly introduced global callables,
            // while $name continues to read the lambda's captured bindings.
            let globals = bindings
                .iter()
                .filter_map(|(name, value)| match value.as_slice() {
                    [Argument::Value(Value::Function(id))] => Some((name.clone(), *id)),
                    _ => None,
                })
                .collect();
            state.command_globals.push(globals);
            self.restore(b"status".to_vec(), words.get(b"status".as_slice()).cloned());
            Snapshot { words, bindings }
        });
        let old_args = self.binding(b"*");
        self.assign_slots(b"*".to_vec(), args);
        let old_zero = (self.dialect == Dialect::Rakitzis).then(|| self.binding(b"0"));
        if self.dialect == Dialect::Rakitzis {
            let name = name.or(function.name.as_deref()).unwrap_or(b":fn");
            self.assign(b"0".to_vec(), vec![name.to_vec()]);
        }
        self.function_depth += 1;
        let evaluation = self.eval(&function.body);
        self.function_depth -= 1;
        self.restore_binding(b"*".to_vec(), old_args);
        if let Some(old) = old_zero {
            self.restore_binding(b"0".to_vec(), old);
        }
        if let Some(snapshot) = snapshot {
            let status = self.vars.get(b"status".as_slice()).cloned();
            self.vars = snapshot.words;
            let state = self.structured.as_mut().expect("structured mode");
            state.bindings = snapshot.bindings;
            state.command_globals.pop();
            self.restore(b"status".to_vec(), status);
        }
        if matches!(self.flow, super::Flow::Return) {
            self.flow = super::Flow::Normal;
        }
        evaluation
    }

    fn callback(&mut self, id: u64, args: Vec<Value>) -> Result<Value, String> {
        self.call_value(id, None, args.into_iter().map(Argument::Value).collect())
            .map_err(|err| err.to_string())?;
        self.require_result().map_err(|err| err.to_string())
    }

    pub(super) fn lookup_slots(&self, name: &[u8]) -> Option<Slots> {
        let state = self.structured.as_ref()?;
        if name != b"0"
            && let Ok(number) = std::str::from_utf8(name).unwrap_or("").parse::<usize>()
            && let Some(args) = state.bindings.get(b"*".as_slice())
        {
            return Some(
                args.get(number.saturating_sub(1))
                    .cloned()
                    .into_iter()
                    .collect(),
            );
        }
        state.bindings.get(name).cloned().or_else(|| {
            self.lookup(name).map(|values| {
                values
                    .into_iter()
                    .map(|bytes| Argument::Word(OsString::from_vec(bytes)))
                    .collect()
            })
        })
    }

    fn binding(&self, name: &[u8]) -> (Option<Values>, Option<Slots>) {
        (
            self.vars.get(name).cloned(),
            self.structured
                .as_ref()
                .and_then(|state| state.bindings.get(name).cloned()),
        )
    }

    fn restore_binding(&mut self, name: Bytes, old: (Option<Values>, Option<Slots>)) {
        self.restore(name.clone(), old.0);
        let bindings = &mut self.structured.as_mut().expect("structured mode").bindings;
        if let Some(values) = old.1 {
            bindings.insert(name, values);
        } else {
            bindings.remove(&name);
        }
    }

    pub(super) fn assign_slots(&mut self, name: Bytes, values: Slots) {
        if values
            .iter()
            .any(|value| matches!(value, Argument::Value(_)))
        {
            self.vars.remove(&name);
            self.structured
                .as_mut()
                .expect("structured mode")
                .bindings
                .insert(name, values);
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
        let slots = self.typed_arguments(std::slice::from_ref(value))?;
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
            self.assign_slots(name.clone(), slots);
            let result = self.eval(body);
            self.restore_binding(name, previous);
            if let Some((key, old)) = paired {
                self.restore_binding(key, old);
            }
            result?;
        } else {
            self.assign_slots(name, slots);
            if let Some(body) = body {
                self.eval(body)?;
            }
            self.errexit();
        }
        Ok(())
    }

    pub(super) fn bind_value(&mut self, name: &[u8], source: &BindSource) -> Result<(), Error> {
        let result = match source {
            BindSource::Literal(word) => {
                let arguments = self.typed_arguments(std::slice::from_ref(word))?;
                match arguments.as_slice() {
                    [Argument::Value(value)] => Ok(value.clone()),
                    _ => Err(Error::eval("binding requires one structured value")),
                }
            }
            BindSource::Call(command) => self
                .eval_mode(command, true)
                .and_then(|()| self.require_result()),
        };
        match result {
            Ok(value) => {
                self.assign_slots(name.to_vec(), vec![Argument::Value(value)]);
                self.set_status(0);
            }
            Err(error) => {
                self.take_data_result();
                eprintln!("rcrs: {error}");
                if self.status == 0 {
                    self.set_status(1);
                }
            }
        }
        self.errexit();
        Ok(())
    }

    fn require_result(&mut self) -> Result<Value, Error> {
        let value = self.take_data_result();
        if self.status != 0 {
            return Err(Error::eval("data call failed"));
        }
        value.ok_or_else(|| Error::eval("command returned no structured value"))
    }

    pub(super) fn project_command(&mut self, command: &Command) -> Result<Vec<Field>, Error> {
        self.eval_mode(command, true)?;
        operations::project(&self.require_result()?)
            .map(|words| {
                words
                    .into_iter()
                    .map(|word| Field::new(word, false))
                    .collect()
            })
            .map_err(Error::eval)
    }

    pub(super) fn expand_slots(
        &mut self,
        mut values: Slots,
        operator: Op,
        index: Option<&[Word]>,
    ) -> Result<Vec<Field>, Error> {
        if let Some(indices) = index {
            let mut selected = Vec::new();
            for index in self.arguments(indices)? {
                select(&index, &values, &mut selected)?;
            }
            values = selected;
        }
        if operator == Op::Count {
            return Ok(vec![Field::new(
                values.len().to_string().into_bytes(),
                false,
            )]);
        }
        if operator == Op::Join {
            let bytes = values
                .iter()
                .map(Argument::bytes)
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(vec![Field::new(bytes.join(&b' '), false)]);
        }
        Ok(values
            .into_iter()
            .map(|slot| match slot {
                Argument::Word(word) => Field::new(word.into_vec(), false),
                Argument::Value(value) => Field::typed(value),
            })
            .collect())
    }

    pub(super) fn shift_data(&mut self, count: usize) -> Result<bool, Error> {
        let Some(args) = self
            .structured
            .as_mut()
            .and_then(|state| state.bindings.get_mut(b"*".as_slice()))
        else {
            return Ok(false);
        };
        if count > args.len() {
            return Err(Error::eval("cannot shift"));
        }
        args.drain(..count);
        self.set_status(0);
        Ok(true)
    }

    pub(super) fn typed_arguments(&mut self, words: &[Word]) -> Result<Slots, Error> {
        let dotfiles = self.dialect == Dialect::Plan9Port;
        let mut arguments = Vec::new();
        for field in self.fields(words)? {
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
        Ok(arguments)
    }

    pub(super) fn execute_data(&mut self, arguments: &[Argument], tail: bool) -> Result<(), Error> {
        let Some((command, args)) = arguments.split_first() else {
            return Ok(());
        };
        let command = match command {
            Argument::Value(Value::Function(id)) => {
                return self.call_value(*id, None, args.to_vec());
            }
            Argument::Value(_) => {
                return Err(Error::eval("value in command position must be a function"));
            }
            Argument::Word(word) => word.as_bytes(),
        };
        if self.call_data_name(command, args.to_vec())? {
            return Ok(());
        }
        if let Some(mut hook) = self.structured.as_mut().and_then(|state| state.hook.take()) {
            let outcome = hook(self, arguments);
            if let Some(state) = &mut self.structured {
                state.hook = Some(hook);
            }
            if let Some(status) = outcome {
                self.set_status(status);
                return Ok(());
            }
        }
        if command == b"builtin"
            && let Some((Argument::Word(name), args)) = args.split_first()
            && self.structured_builtin(name.as_bytes(), args)?
        {
            return Ok(());
        }
        if self.structured_builtin(command, args)? {
            return Ok(());
        }
        let words = arguments
            .iter()
            .map(|arg| arg.bytes().map(<[u8]>::to_vec))
            .collect::<Result<Vec<_>, _>>()?;
        self.execute(&words, tail)
    }

    fn structured_builtin(&mut self, command: &[u8], args: &[Argument]) -> Result<bool, Error> {
        match command {
            b"yield" => {
                if self.function_depth == 0 {
                    return Err(Error::eval("yield outside a function"));
                }
                let [argument] = args else {
                    return Err(Error::eval("yield requires one value"));
                };
                let value = operations::as_value(argument).map_err(Error::eval)?;
                self.structured.as_mut().expect("structured mode").result = Some(value);
                self.set_status(0);
                self.flow = super::Flow::Return;
            }
            b"data" => self.data_command(args)?,
            b"emit" => match args {
                [value] => self.emit_document("rcrs", value)?,
                [Argument::Word(format), value] => self.emit_document(utf8(format)?, value)?,
                _ => return Err(Error::eval("usage: emit [FORMAT] VALUE")),
            },
            _ if operations::is_operation(command) => {
                let result = if command == b"read" {
                    operations::evaluate(command, args).expect("read operation registered")
                } else {
                    let values = arguments_to_values(args)?;
                    operations::operate(command, values, |id, args| self.callback(id, args))
                }
                .map_err(Error::eval)?;
                self.structured.as_mut().expect("structured mode").result = Some(result);
                self.set_status(0);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn emit_document(&mut self, format: &str, argument: &Argument) -> Result<(), Error> {
        let value = operations::as_value(argument).map_err(Error::eval)?;
        let document = crate::data::encode(format, &value).map_err(Error::eval)?;
        let mut stdout = io::stdout().lock();
        stdout.write_all(document.strip_suffix('\n').unwrap_or(&document).as_bytes())?;
        stdout.write_all(b"\n")?;
        stdout.flush()?;
        self.set_status(0);
        Ok(())
    }

    fn data_command(&mut self, args: &[Argument]) -> Result<(), Error> {
        match args {
            [Argument::Word(operation), Argument::Word(format), value] if operation == "emit" => {
                self.emit_document(utf8(format)?, value)?;
            }
            [Argument::Word(operation), call @ ..]
                if operation == "discard" && !call.is_empty() =>
            {
                let result = self.execute_data(call, false);
                self.take_data_result();
                result?;
            }
            [Argument::Word(operation), call @ ..] if operation == "test" && !call.is_empty() => {
                let result = self
                    .execute_data(call, false)
                    .and_then(|()| self.require_result());
                match result {
                    Ok(Value::Bool(value)) => self.set_status(i32::from(!value)),
                    Ok(_) => {
                        eprintln!("rcrs: data test requires a boolean result");
                        self.set_status(2);
                    }
                    Err(error) => {
                        eprintln!("rcrs: {error}");
                        self.set_status(2);
                    }
                }
            }
            _ => {
                return Err(Error::eval(
                    "usage: data emit FORMAT VALUE | data test COMMAND ... | data discard COMMAND ...",
                ));
            }
        }
        Ok(())
    }
}

fn utf8(word: &OsStr) -> Result<&str, Error> {
    word.to_str()
        .ok_or_else(|| Error::eval("format must be UTF-8"))
}

fn arguments_to_values(args: &[Argument]) -> Result<Vec<Value>, Error> {
    args.iter()
        .map(|arg| operations::as_value(arg).map_err(Error::eval))
        .collect()
}

// Conventional function environment entries are parsed by a legacy rc reader.
fn uses_structured(command: &Command) -> bool {
    fn word_depends_on_data(word: &Word) -> bool {
        use super::WordKind::*;
        match &word.kind {
            Data(_) | Lambda(_) | Words(_) => true,
            Literal(..) => false,
            List(words) => words.iter().any(word_depends_on_data),
            Concat(left, right) => word_depends_on_data(left) || word_depends_on_data(right),
            Variable(_, name, indices) => {
                word_depends_on_data(name) || indices.iter().flatten().any(word_depends_on_data)
            }
            Substitute(separator, body) => {
                separator.as_deref().is_some_and(word_depends_on_data) || uses_structured(body)
            }
            ProcessSubstitute(_, body) => uses_structured(body),
        }
    }

    let words = |words: &[Word]| words.iter().any(word_depends_on_data);
    let redirects = |redirects: &super::Redirections| {
        redirects
            .iter()
            .filter_map(|(_, target)| target.as_ref())
            .any(word_depends_on_data)
    };
    let optional_command =
        |body: &Option<Box<Command>>| body.as_deref().is_some_and(uses_structured);
    match command {
        Command::Bind(..) => true,
        Command::Simple(args, redirs) => {
            let typed_builtin = |word: &Word| {
                matches!(&word.kind, super::WordKind::Literal(name, _) if
                    matches!(name.as_slice(), b"data" | b"emit" | b"yield") || operations::is_operation(name))
            };
            args.first().is_some_and(typed_builtin)
                || matches!(args.as_slice(), [first, second, ..] if
                    matches!(&first.kind, super::WordKind::Literal(name, _) if name == b"builtin")
                    && typed_builtin(second))
                || words(args)
                || redirects(redirs)
        }
        Command::List(commands) => commands.iter().any(uses_structured),
        Command::Assign(name, value, body) => {
            word_depends_on_data(name) || word_depends_on_data(value) || optional_command(body)
        }
        Command::Redirect(body, redirs) => uses_structured(body) || redirects(redirs),
        Command::If(test, yes, no) => {
            uses_structured(test) || uses_structured(yes) || optional_command(no)
        }
        Command::For(name, args, body) => {
            word_depends_on_data(name)
                || args.as_deref().is_some_and(words)
                || uses_structured(body)
        }
        Command::Switch(subject, cases) => {
            word_depends_on_data(subject) || cases.iter().any(uses_structured)
        }
        Command::Function(names, body) => words(names) || optional_command(body),
        Command::Match(subject, patterns) => word_depends_on_data(subject) || words(patterns),
        Command::And(left, right)
        | Command::Or(left, right)
        | Command::While(left, right)
        | Command::Pipe(left, _, _, right) => uses_structured(left) || uses_structured(right),
        Command::IfNot(body)
        | Command::Not(body)
        | Command::Subshell(body)
        | Command::Background(body) => uses_structured(body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reclaims_unreachable_functions_but_keeps_nested_captures() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        shell
            .run(b"f := :fn { yield kept }; outer := :fn { yield :fn { value := $f; yield $value } }; alias := outer")
            .unwrap();
        assert_eq!(shell.structured.as_ref().unwrap().functions.len(), 3);
        shell.run(b"outer=(); f=(); result := $alias").unwrap();
        assert_eq!(shell.structured.as_ref().unwrap().functions.len(), 2);
        shell.run(b"alias=()").unwrap();
        assert!(shell.structured.as_ref().unwrap().functions.is_empty());
    }
}

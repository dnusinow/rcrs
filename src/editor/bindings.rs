use super::{EditorAction, Mode, input::Event};
use crate::data::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, Instant};

pub const DEFAULT_CHORD_TIMEOUT: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BindingMap {
    Emacs,
    ViInsert,
    ViNormal,
    Completion,
    HistorySearch,
    ThemeBrowser,
    HelpBrowser,
    PreferencesBrowser,
}

impl BindingMap {
    pub const ALL: [Self; 8] = [
        Self::Emacs,
        Self::ViInsert,
        Self::ViNormal,
        Self::Completion,
        Self::HistorySearch,
        Self::ThemeBrowser,
        Self::HelpBrowser,
        Self::PreferencesBrowser,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Emacs => "emacs",
            Self::ViInsert => "vi-insert",
            Self::ViNormal => "vi-normal",
            Self::Completion => "completion",
            Self::HistorySearch => "history-search",
            Self::ThemeBrowser => "theme-browser",
            Self::HelpBrowser => "help-browser",
            Self::PreferencesBrowser => "preferences-browser",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Emacs => "Emacs-style line editing",
            Self::ViInsert => "vi insert mode",
            Self::ViNormal => "vi normal mode",
            Self::Completion => "Completion menu",
            Self::HistorySearch => "History search",
            Self::ThemeBrowser => "Theme browser",
            Self::HelpBrowser => "Help browser",
            Self::PreferencesBrowser => "Preferences browser",
        }
    }

    pub fn parse(name: &OsStr) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|map| name == map.name())
            .ok_or_else(|| format!("unknown keymap {name:?}"))
    }

    pub fn is_base(self) -> bool {
        matches!(self, Self::Emacs | Self::ViInsert | Self::ViNormal)
    }

    fn inserts_unbound_text(self) -> bool {
        matches!(self, Self::Emacs | Self::ViInsert | Self::HistorySearch)
    }
}

impl From<Mode> for BindingMap {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Emacs => Self::Emacs,
            Mode::ViInsert => Self::ViInsert,
            Mode::ViNormal => Self::ViNormal,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Binding {
    command: Vec<OsString>,
    chord: bool,
}

struct BindingEntry {
    sequence: Vec<Event>,
    command: Vec<OsString>,
    source: &'static str,
    timeout: Option<Duration>,
}

#[derive(Clone)]
pub struct Bindings {
    legacy: HashMap<(BindingMap, Event), OsString>,
    user: HashMap<(BindingMap, Vec<Event>), Binding>,
    chord_timeout: Duration,
    base_map: BindingMap,
    generation: u64,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            legacy: HashMap::new(),
            user: HashMap::new(),
            chord_timeout: DEFAULT_CHORD_TIMEOUT,
            base_map: BindingMap::Emacs,
            generation: 0,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum BindingMatch {
    Command(Vec<OsString>),
    Action(EditorAction),
    Prefix,
    ChordPrefix,
    Unbound,
}

impl Bindings {
    pub(super) fn parse(words: &[OsString]) -> Result<Self, String> {
        let mut bindings = Self::default();
        bindings.set_legacy(words)?;
        Ok(bindings)
    }

    pub fn set_legacy(&mut self, words: &[OsString]) -> Result<(), String> {
        let (records, remainder) = words.as_chunks::<3>();
        if !remainder.is_empty() {
            return Err("bindings require MODE KEY ACTION triples".into());
        }
        let mut legacy = HashMap::new();
        for record in records {
            let map = BindingMap::parse(&record[0])?;
            if !map.is_base() {
                return Err(format!("unknown editing mode {:?}", record[0]));
            }
            let key = record[1]
                .to_str()
                .and_then(parse_key)
                .ok_or_else(|| format!("unsupported editing key {:?}", record[1]))?;
            if record[2].to_str().and_then(parse_action).is_none() {
                return Err(format!("unknown editing action {:?}", record[2]));
            }
            if self.user.iter().any(|((bound_map, sequence), binding)| {
                *bound_map == map
                    && !binding.chord
                    && sequence.len() > 1
                    && sequence.starts_with(std::slice::from_ref(&key))
            }) {
                return Err(format!(
                    "legacy binding {:?} conflicts with a prefix",
                    record[1]
                ));
            }
            legacy.insert((map, key), record[2].clone());
        }
        if self.legacy != legacy {
            self.legacy = legacy;
            self.generation = self.generation.wrapping_add(1);
        }
        Ok(())
    }

    pub fn set_chord_timeout(&mut self, timeout: Duration) {
        self.chord_timeout = timeout;
    }

    pub fn set_base_map(&mut self, map: BindingMap) {
        if map.is_base() {
            self.base_map = map;
        }
    }

    /// Changes to legacy or explicit bindings advance this counter.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Normalize key aliases and whitespace using the bind command's parser.
    pub fn canonical_keys(keys: &str) -> Result<String, String> {
        parse_keys(OsStr::new(keys)).map(|sequence| key_sequence(&sequence))
    }

    /// List the distinct named binding sequences in each map.
    pub fn binding_keys(&self) -> Vec<(BindingMap, String)> {
        BindingMap::ALL
            .into_iter()
            .flat_map(|map| {
                let mut keys = BTreeSet::new();
                keys.extend(presets(map).into_iter().map(|(keys, _)| {
                    let sequence = parse_keys(OsStr::new(keys)).expect("valid preset key");
                    key_sequence(&sequence)
                }));
                keys.extend(
                    self.legacy
                        .keys()
                        .filter(|(bound_map, _)| *bound_map == map)
                        .map(|(_, key)| key_name(key)),
                );
                keys.extend(
                    self.user
                        .iter()
                        .filter(|((bound_map, _), binding)| {
                            *bound_map == map && binding.command[0] != "\0menu"
                        })
                        .map(|((_, sequence), _)| key_sequence(sequence)),
                );
                keys.into_iter().map(move |keys| (map, keys))
            })
            .collect()
    }

    /// Read the exact user override, if present, including its chord flag.
    pub fn explicit_binding(
        &self,
        map: BindingMap,
        keys: &str,
    ) -> Result<Option<(Vec<OsString>, bool)>, String> {
        let sequence = parse_keys(OsStr::new(keys))?;
        Ok(self
            .user
            .get(&(map, sequence))
            .filter(|binding| binding.command[0] != "\0menu")
            .map(|binding| (binding.command.clone(), binding.chord)))
    }

    /// Install a user override or remove it to reveal the inherited binding.
    pub fn set_explicit_binding(
        &mut self,
        map: BindingMap,
        keys: &str,
        binding: Option<(&[OsString], bool)>,
    ) -> Result<(), String> {
        let sequence = parse_keys(OsStr::new(keys))?;
        if let Some((command, chord)) = binding {
            self.set(map, sequence, command, chord)?;
        } else {
            self.remove_explicit(map, sequence);
        }
        Ok(())
    }

    fn remove_explicit(&mut self, map: BindingMap, sequence: Vec<Event>) {
        if self.user.remove(&(map, sequence)).is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    #[cfg(test)]
    fn apply(&self, mode: Mode, key: Event) -> (Event, bool) {
        let entry = (mode.into(), key);
        match self
            .legacy
            .get(&entry)
            .and_then(|action| action.to_str())
            .and_then(parse_action)
        {
            Some(action) => (action, true),
            None => (entry.1, false),
        }
    }

    /// Run the binding configuration or inspection command without changing the active map.
    pub fn command(
        &mut self,
        args: &[OsString],
        current: BindingMap,
    ) -> Result<Option<Value>, String> {
        let Some((first, arguments)) = args.split_first() else {
            return Ok(Some(self.list(&[current])));
        };
        match (first.to_str(), arguments) {
            (Some("maps"), []) => Ok(Some(Value::Vector(
                BindingMap::ALL
                    .into_iter()
                    .map(|map| {
                        record([
                            ("name", string(map.name())),
                            ("description", string(map.description())),
                            ("active", Value::Bool(map == current)),
                        ])
                    })
                    .collect(),
            ))),
            (Some("list"), []) => Ok(Some(self.list(&[current]))),
            (Some("list"), [all]) if all == "all" => Ok(Some(self.list(&BindingMap::ALL))),
            (Some("list"), [map]) => Ok(Some(self.list(&[BindingMap::parse(map)?]))),
            (Some("show"), [keys]) => self.describe(current, keys).map(Some),
            (Some("show"), [map, keys]) => self.describe(BindingMap::parse(map)?, keys).map(Some),
            (Some("where-is"), command) if !command.is_empty() => {
                Ok(Some(self.where_is(current, command)))
            }
            (Some("reset"), [map, keys]) => {
                self.remove_explicit(BindingMap::parse(map)?, parse_keys(keys)?);
                Ok(None)
            }
            (Some("chord"), [map, keys, command @ ..]) if !command.is_empty() => {
                self.set(BindingMap::parse(map)?, parse_keys(keys)?, command, true)?;
                Ok(None)
            }
            (Some("maps" | "list" | "show" | "where-is" | "reset" | "chord"), _) => Err(format!(
                "invalid arguments to bind {}",
                first.to_string_lossy()
            )),
            (_, [keys, command @ ..]) if !command.is_empty() => {
                self.set(BindingMap::parse(first)?, parse_keys(keys)?, command, false)?;
                Ok(None)
            }
            _ => Err("usage: bind MAP KEYS COMMAND [ARG ...]".into()),
        }
    }

    pub fn describe(&self, map: BindingMap, keys: &OsStr) -> Result<Value, String> {
        let sequence = match keys.as_bytes() {
            b"ctrl-c" => vec![Event::Interrupt],
            b"ctrl-z" => vec![Event::Ctrl(b'z')],
            _ => parse_keys(keys)?,
        };
        self.show(map, &sequence)
    }

    fn where_is(&self, map: BindingMap, command: &[OsString]) -> Value {
        let matches = self
            .bindings_with_fallback(map)
            .into_values()
            .filter(|entry| entry.command == command)
            .filter_map(|entry| self.show(map, &entry.sequence).ok())
            .collect();
        Value::Vector(matches)
    }

    fn bindings_with_fallback(&self, map: BindingMap) -> BTreeMap<String, BindingEntry> {
        let mut entries = self.effective_bindings(map);
        if map == BindingMap::Completion {
            let fallback = self
                .effective_bindings(self.base_map)
                .into_iter()
                .filter(|(_, entry)| {
                    !entries
                        .values()
                        .any(|local| local.sequence.starts_with(&entry.sequence[..1]))
                })
                .collect::<Vec<_>>();
            entries.extend(fallback);
        }
        entries
    }

    pub(super) fn with_menu_bindings(&self, bindings: &BTreeMap<String, Vec<String>>) -> Self {
        let mut effective = self.clone();
        for (keys, operation) in bindings {
            let Ok(sequence) = parse_keys(OsStr::new(keys)) else {
                continue;
            };
            if self
                .user
                .contains_key(&(BindingMap::Completion, sequence.clone()))
            {
                continue;
            }
            let mut command = vec![OsString::from("\0menu")];
            command.extend(operation.iter().map(OsString::from));
            let _ = effective.set(BindingMap::Completion, sequence, &command, false);
        }
        effective.generation = self.generation;
        effective
    }

    pub(super) fn set(
        &mut self,
        map: BindingMap,
        sequence: Vec<Event>,
        command: &[OsString],
        chord: bool,
    ) -> Result<(), String> {
        if command.first().is_none_or(|name| name.is_empty()) {
            return Err("binding command cannot be empty".into());
        }
        if chord && sequence.len() != 2 {
            return Err("a chord needs exactly two keys".into());
        }
        if (chord && sequence.contains(&Event::Escape))
            || (sequence.len() > 1 && sequence[1..].contains(&Event::Escape))
        {
            return Err("escape cancels a pending key sequence".into());
        }
        let canonical = key_sequence(&sequence);
        for ((bound_map, bound_sequence), binding) in &self.user {
            if *bound_map != map || bound_sequence == &sequence {
                continue;
            }
            let kind_conflict = chord != binding.chord
                && bound_sequence[0] == sequence[0]
                && (if chord {
                    bound_sequence.len()
                } else {
                    sequence.len()
                }) > 1;
            let regular_prefix_conflict = !chord
                && !binding.chord
                && (bound_sequence.starts_with(&sequence) || sequence.starts_with(bound_sequence));
            if kind_conflict || regular_prefix_conflict {
                return Err(format!(
                    "key sequence {canonical:?} conflicts with {:?}",
                    key_sequence(bound_sequence)
                ));
            }
        }
        for (preset, _) in presets(map) {
            let preset = parse_keys(OsStr::new(preset)).expect("valid preset key");
            if sequence == preset {
                if chord && sequence.len() > 1 {
                    return Err(format!(
                        "chord {canonical:?} conflicts with an existing prefix"
                    ));
                }
                continue;
            }
            let conflict = if chord {
                preset.len() > 1 && preset[0] == sequence[0]
            } else {
                preset.starts_with(&sequence) || sequence.starts_with(&preset)
            };
            if conflict {
                return Err(format!(
                    "key sequence {canonical:?} conflicts with preset {:?}",
                    key_sequence(&preset)
                ));
            }
        }
        if !chord && sequence.len() > 1 && self.legacy.contains_key(&(map, sequence[0].clone())) {
            return Err(format!(
                "key sequence {canonical:?} conflicts with a legacy binding"
            ));
        }
        let key = (map, sequence);
        let binding = Binding {
            command: command.to_vec(),
            chord,
        };
        if self.user.get(&key) != Some(&binding) {
            self.user.insert(key, binding);
            self.generation = self.generation.wrapping_add(1);
        }
        Ok(())
    }

    pub(super) fn lookup(&self, map: BindingMap, sequence: &[Event]) -> BindingMatch {
        let short = sequence.len() == 1;
        let mut exact = None;
        let mut prefix = BindingMatch::Unbound;
        for ((bound_map, keys), binding) in &self.user {
            if *bound_map != map || !keys.starts_with(sequence) {
                continue;
            }
            if keys == sequence {
                exact = Some(&binding.command);
            } else if binding.chord && short {
                prefix = BindingMatch::ChordPrefix;
            } else if !binding.chord {
                prefix = BindingMatch::Prefix;
            }
        }
        match prefix {
            BindingMatch::Unbound => exact
                .cloned()
                .or_else(|| self.legacy_command(map, sequence))
                .map(BindingMatch::Command)
                .or_else(|| builtin_shortcut(map, sequence).map(BindingMatch::Action))
                .unwrap_or(BindingMatch::Unbound),
            prefix => prefix,
        }
    }

    fn legacy_command(&self, map: BindingMap, sequence: &[Event]) -> Option<Vec<OsString>> {
        let [key] = sequence else {
            return None;
        };
        self.legacy
            .get(&(map, key.clone()))
            .map(|action| vec!["editor".into(), action.clone()])
    }

    fn ordinary(&self, map: BindingMap, key: Event) -> Dispatch {
        let sequence = [key];
        match self
            .user
            .get(&(map, sequence.to_vec()))
            .map(|entry| entry.command.clone())
            .or_else(|| self.legacy_command(map, &sequence))
            .map(Dispatch::Command)
            .or_else(|| builtin_shortcut(map, &sequence).map(Dispatch::Action))
        {
            Some(dispatch) => dispatch,
            None => Dispatch::Key(sequence.into_iter().next().unwrap()),
        }
    }

    fn list(&self, maps: &[BindingMap]) -> Value {
        Value::Vector(
            maps.iter()
                .flat_map(|&map| self.entries(map).into_values())
                .collect(),
        )
    }

    pub(super) fn show(&self, map: BindingMap, sequence: &[Event]) -> Result<Value, String> {
        self.show_sequence(map, sequence, true)
    }

    pub(super) fn show_ordinary(&self, map: BindingMap, key: &Event) -> Result<Value, String> {
        self.show_sequence(map, std::slice::from_ref(key), false)
    }

    fn show_sequence(
        &self,
        map: BindingMap,
        sequence: &[Event],
        include_prefix: bool,
    ) -> Result<Value, String> {
        let canonical = key_sequence(sequence);
        let entries = self.effective_bindings(map);
        if let Some(entry) = entries.get(&canonical) {
            return Ok(binding_value(
                map,
                sequence,
                &entry.command,
                entry.source,
                entry.timeout,
            ));
        }
        if include_prefix
            && entries
                .values()
                .any(|entry| entry.sequence.starts_with(sequence))
        {
            return Ok(record([
                ("map", string(map.name())),
                ("keys", string(&canonical)),
                ("kind", string("prefix")),
                ("command", Value::Null),
            ]));
        }
        let key_fallback = matches!(sequence, [Event::Text(_)]) && map.inserts_unbound_text();
        if key_fallback {
            return Ok(record([
                ("map", string(map.name())),
                ("keys", string(&canonical)),
                ("kind", string("self-insert")),
                ("source", string("preset")),
                ("command", Value::Null),
            ]));
        }
        if let Some(action) = match sequence {
            [Event::Interrupt] => Some("interrupt"),
            [Event::Ctrl(b'z')] => Some("suspend"),
            [Event::Ctrl(b'g')] if map.is_base() => Some("clear-selection"),
            _ => None,
        } {
            return Ok(record([
                ("map", string(map.name())),
                ("keys", string(&canonical)),
                ("kind", string(action)),
                ("source", string("preset")),
                ("command", Value::Null),
            ]));
        }
        if map == BindingMap::Completion
            && !entries
                .values()
                .any(|entry| entry.sequence.starts_with(&sequence[..1]))
            && let Ok(binding) = self.show_fallback(sequence, include_prefix)
        {
            return Ok(binding);
        }
        Err(format!("no binding for {canonical:?} in {}", map.name()))
    }

    pub(super) fn show_fallback(
        &self,
        sequence: &[Event],
        include_prefix: bool,
    ) -> Result<Value, String> {
        let mut result = self.show_sequence(self.base_map, sequence, include_prefix)?;
        if let Value::Dict(binding) = &mut result {
            binding.push(("fallback_for".into(), string(BindingMap::Completion.name())));
        }
        Ok(result)
    }

    pub(super) fn base_map(&self) -> BindingMap {
        self.base_map
    }

    pub(super) fn continuations(&self, map: BindingMap, prefix: &[Event]) -> Vec<String> {
        self.effective_bindings(map)
            .into_values()
            .filter(|entry| {
                entry.timeout.is_none()
                    && entry.sequence.len() > prefix.len().max(1)
                    && entry.sequence.starts_with(prefix)
            })
            .map(|entry| {
                let command = entry
                    .command
                    .iter()
                    .map(|word| word.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" ");
                format!(
                    "{} → {command}",
                    key_sequence(&entry.sequence[prefix.len()..])
                )
            })
            .collect()
    }

    pub(super) fn prefix_hint(&self, map: BindingMap, prefix: &[Event]) -> Vec<String> {
        let keys = key_sequence(prefix);
        self.continuations(map, prefix)
            .into_iter()
            .map(|continuation| format!("{keys}  {continuation}"))
            .collect()
    }

    fn entries(&self, map: BindingMap) -> BTreeMap<String, Value> {
        self.effective_bindings(map)
            .into_iter()
            .map(|(keys, entry)| {
                let value = binding_value(
                    map,
                    &entry.sequence,
                    &entry.command,
                    entry.source,
                    entry.timeout,
                );
                (keys, value)
            })
            .collect()
    }

    pub fn action_keys(
        &self,
        map: BindingMap,
        resolve: impl Fn(&[OsString]) -> Option<EditorAction>,
    ) -> HashMap<EditorAction, Vec<String>> {
        let mut result: HashMap<_, Vec<_>> = HashMap::new();
        for (keys, entry) in self.bindings_with_fallback(map) {
            let action = if entry.source == "preset" {
                EditorAction::parse(&entry.command[1])
            } else {
                resolve(&entry.command)
            };
            if let Some(action) = action {
                result.entry(action).or_default().push(keys);
            }
        }
        result
    }

    fn effective_bindings(&self, map: BindingMap) -> BTreeMap<String, BindingEntry> {
        let mut result = BTreeMap::new();
        for (sequence, action) in presets(map) {
            let sequence = parse_keys(OsStr::new(sequence)).expect("valid preset key");
            result.insert(
                key_sequence(&sequence),
                BindingEntry {
                    sequence,
                    command: editor_command(action),
                    source: "preset",
                    timeout: None,
                },
            );
        }
        for ((bound_map, key), action) in &self.legacy {
            if *bound_map != map {
                continue;
            }
            let sequence = std::slice::from_ref(key);
            result.insert(
                key_sequence(sequence),
                BindingEntry {
                    sequence: sequence.to_vec(),
                    command: vec!["editor".into(), action.clone()],
                    source: "legacy",
                    timeout: None,
                },
            );
        }
        for ((bound_map, sequence), binding) in &self.user {
            if *bound_map != map {
                continue;
            }
            let (command, source) = match binding.command.split_first() {
                Some((name, operation)) if name == "\0menu" => {
                    let words = [OsString::from("menu")]
                        .into_iter()
                        .chain(operation.iter().cloned())
                        .collect();
                    (words, "frontend")
                }
                _ => (binding.command.clone(), "user"),
            };
            result.insert(
                key_sequence(sequence),
                BindingEntry {
                    sequence: sequence.clone(),
                    command,
                    source,
                    timeout: binding.chord.then_some(self.chord_timeout),
                },
            );
        }
        result
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Dispatch {
    Command(Vec<OsString>),
    Action(EditorAction),
    Key(Event),
    /// Resolve with the current map after running the preceding action.
    Retry(Event),
}

#[derive(Default)]
pub(super) struct ChordState(Option<Pending>);

struct Pending {
    map: BindingMap,
    keys: Vec<Event>,
    deadline: Option<Instant>,
    started: Instant,
}

impl ChordState {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.0.as_ref()?.deadline
    }

    pub(super) fn prefix_hint(
        &self,
        bindings: &Bindings,
        map: BindingMap,
        now: Instant,
    ) -> Option<Vec<String>> {
        let pending = self.0.as_ref()?;
        (pending.map == map
            && pending.deadline.is_none()
            && now.duration_since(pending.started) >= PREFIX_HINT_DELAY)
            .then(|| bindings.prefix_hint(pending.map, &pending.keys))
    }

    pub(super) fn discard(&mut self) {
        self.0 = None;
    }

    pub(super) fn flush(&mut self, bindings: &Bindings) -> Option<Dispatch> {
        let pending = self.0.take()?;
        pending.deadline?;
        Some(bindings.ordinary(pending.map, pending.keys.into_iter().next().unwrap()))
    }

    pub(super) fn expire(&mut self, bindings: &Bindings, now: Instant) -> Option<Dispatch> {
        if now >= self.deadline()? {
            self.flush(bindings)
        } else {
            None
        }
    }

    pub(super) fn feed(
        &mut self,
        bindings: &Bindings,
        map: BindingMap,
        key: Event,
        now: Instant,
        timeout: Duration,
    ) -> Vec<Dispatch> {
        if key == Event::Tick {
            return self.expire(bindings, now).into_iter().collect();
        }
        if key == Event::Interrupt {
            self.discard();
            return vec![Dispatch::Key(key)];
        }
        if let Some(fallback) = self.expire(bindings, now) {
            return vec![fallback, Dispatch::Retry(key)];
        }
        if self.0.as_ref().is_some_and(|pending| pending.map != map) {
            return self
                .flush(bindings)
                .into_iter()
                .chain([Dispatch::Retry(key)])
                .collect();
        }
        if self.0.is_some()
            && matches!(
                key,
                Event::Escape | Event::Paste(_) | Event::End | Event::Ctrl(b'z')
            )
        {
            let fallback = self.flush(bindings);
            if key == Event::Escape && fallback.is_none() {
                return Vec::new();
            }
            return fallback.into_iter().chain([Dispatch::Retry(key)]).collect();
        }
        let pending = self.0.take();
        let had_pending = pending.is_some();
        let deadline = pending.as_ref().and_then(|pending| pending.deadline);
        let mut keys = pending.map_or_else(Vec::new, |pending| pending.keys);
        keys.push(key);
        match bindings.lookup(map, &keys) {
            BindingMatch::Command(command) => vec![Dispatch::Command(command)],
            BindingMatch::Action(action) => vec![Dispatch::Action(action)],
            kind @ (BindingMatch::ChordPrefix | BindingMatch::Prefix) => {
                let deadline = matches!(kind, BindingMatch::ChordPrefix).then(|| {
                    now.checked_add(timeout)
                        .unwrap_or_else(|| now + DEFAULT_CHORD_TIMEOUT)
                });
                self.0 = Some(Pending {
                    map,
                    keys,
                    deadline,
                    started: now,
                });
                Vec::new()
            }
            BindingMatch::Unbound => {
                if had_pending
                    && deadline.is_none()
                    && presets(map).iter().any(|(sequence, _)| {
                        parse_keys(OsStr::new(sequence)).is_ok_and(|preset| preset == keys)
                    })
                {
                    // A custom sequence can extend a preset prefix without
                    // changing any of the other sequences under that prefix.
                    return keys.into_iter().map(Dispatch::Key).collect();
                }
                let key = keys.pop().unwrap();
                if !had_pending {
                    vec![Dispatch::Key(key)]
                } else if deadline.is_some() {
                    vec![bindings.ordinary(map, keys.remove(0)), Dispatch::Retry(key)]
                } else {
                    vec![Dispatch::Retry(key)]
                }
            }
        }
    }
}

pub(super) const PREFIX_HINT_DELAY: Duration = Duration::from_millis(500);

fn editor_command(action: &str) -> Vec<OsString> {
    vec!["editor".into(), action.into()]
}

fn string(value: &str) -> Value {
    Value::String(value.into())
}

fn record<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Dict(
        fields
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

fn aliases(key: &Event) -> &'static [&'static str] {
    match key {
        Event::Enter => &["ctrl-j", "ctrl-m"],
        Event::Escape => &["ctrl-["],
        Event::Backspace => &["ctrl-h"],
        Event::Tab => &["ctrl-i"],
        _ => &[],
    }
}

fn key_name(key: &Event) -> String {
    match key {
        Event::Enter => "enter",
        Event::Escape => "escape",
        Event::Backspace => "backspace",
        Event::Delete => "delete",
        Event::Left => "left",
        Event::Right => "right",
        Event::AltLeft => "alt-left",
        Event::AltRight => "alt-right",
        Event::Up => "up",
        Event::Down => "down",
        Event::Home => "home",
        Event::LineEnd => "end",
        Event::Tab => "tab",
        Event::BackTab => "back-tab",
        Event::Text(text) if text == " " => "space",
        Event::Text(text) => return text.clone(),
        Event::Ctrl(key) => return format!("ctrl-{}", char::from(*key)),
        Event::Alt(127) => "alt-backspace",
        Event::Alt(b' ') => "alt-space",
        Event::Alt(key) => return format!("alt-{}", char::from(*key)),
        Event::Interrupt => "ctrl-c",
        _ => unreachable!("only bindable keys are named"),
    }
    .into()
}

pub(super) fn key_sequence(sequence: &[Event]) -> String {
    sequence.iter().map(key_name).collect::<Vec<_>>().join(" ")
}

/// Name only events that can be entered into the binding parser losslessly.
pub(super) fn capture_key_name(event: &Event) -> Option<String> {
    if matches!(event, Event::Tick | Event::End | Event::Paste(_)) {
        return None;
    }
    let name = key_name(event);
    let sequence = parse_keys(OsStr::new(&name)).ok()?;
    (sequence.as_slice() == std::slice::from_ref(event)).then_some(name)
}

pub(super) fn parse_keys(keys: &OsStr) -> Result<Vec<Event>, String> {
    let keys = keys
        .to_str()
        .ok_or_else(|| format!("invalid key sequence {keys:?}"))?;
    let sequence: Vec<_> = keys
        .split_whitespace()
        .map(|key| parse_key(key).ok_or_else(|| format!("unsupported key {key:?}")))
        .collect::<Result<_, _>>()?;
    if sequence.is_empty() {
        Err("key sequence cannot be empty".into())
    } else {
        Ok(sequence)
    }
}

fn binding_value(
    map: BindingMap,
    sequence: &[Event],
    command: &[OsString],
    source: &str,
    timeout: Option<Duration>,
) -> Value {
    record([
        ("map", string(map.name())),
        ("keys", string(&key_sequence(sequence))),
        (
            "aliases",
            Value::Vector(
                sequence
                    .iter()
                    .map(|key| {
                        Value::Vector(aliases(key).iter().map(|alias| string(alias)).collect())
                    })
                    .collect(),
            ),
        ),
        (
            "command",
            Value::Vector(
                command
                    .iter()
                    .map(|word| {
                        word.to_str()
                            .map_or_else(|| Value::Bytes(word.as_bytes().to_vec()), string)
                    })
                    .collect(),
            ),
        ),
        (
            "kind",
            string(if timeout.is_some() {
                "chord"
            } else {
                "binding"
            }),
        ),
        ("source", string(source)),
        (
            "timeout_ms",
            timeout.map_or(Value::Null, |d| Value::Number(d.as_millis().to_string())),
        ),
    ])
}

fn builtin_shortcut(map: BindingMap, sequence: &[Event]) -> Option<EditorAction> {
    if map == BindingMap::PreferencesBrowser {
        return presets(map)
            .into_iter()
            .find(|(keys, _)| parse_keys(OsStr::new(keys)).is_ok_and(|keys| keys == sequence))
            .and_then(|(_, action)| EditorAction::parse(OsStr::new(action)));
    }
    if !map.is_base() {
        return None;
    }
    let action = match sequence {
        [Event::Alt(b'x')] if map == BindingMap::Emacs => {
            return Some(EditorAction::BrowseEditorActions);
        }
        [Event::Text(text)] if map == BindingMap::ViNormal && text == ":" => {
            return Some(EditorAction::BrowseEditorActions);
        }
        [Event::Alt(b'.')] => "insert-last-word",
        [Event::Alt(b'q')] => "push-line",
        [Event::AltLeft] => "directory-back",
        [Event::AltRight] => "directory-forward",
        [Event::Alt(b'e')] => "edit-buffer",
        [Event::Alt(b'i')] => "inspect-through-cursor",
        [Event::Alt(b'h')] => "help-at-cursor",
        [Event::Alt(b'/')] => "delete-path-component",
        [Event::Alt(b'y')] => "yank-pop",
        [Event::Alt(b'm')] => "set-mark",
        [Event::Alt(b' ')] if map.inserts_unbound_text() => "insert-literal-space",
        [Event::Alt(b'"')] => "quote-region",
        [Event::Ctrl(b't')] if map == BindingMap::Emacs => "transpose-chars",
        [Event::Alt(b't')] if map == BindingMap::Emacs => "transpose-arguments",
        _ => return None,
    };
    EditorAction::parse(OsStr::new(action))
}

fn presets(map: BindingMap) -> Vec<(&'static str, &'static str)> {
    let common: &[(&str, &str)] = &[
        ("enter", "submit"),
        ("ctrl-d", "eof-or-delete"),
        ("up", "history-previous"),
        ("ctrl-p", "history-previous"),
        ("down", "history-next"),
        ("ctrl-n", "history-next"),
        ("ctrl-r", "history-search"),
        ("alt-.", "insert-last-word"),
        ("alt-q", "push-line"),
        ("alt-left", "directory-back"),
        ("alt-right", "directory-forward"),
        ("alt-e", "edit-buffer"),
        ("alt-i", "inspect-through-cursor"),
        ("alt-h", "help-at-cursor"),
        ("alt-/", "delete-path-component"),
        ("alt-y", "yank-pop"),
        ("alt-m", "set-mark"),
        ("alt-\"", "quote-region"),
        ("left", "backward-char"),
        ("ctrl-b", "backward-char"),
        ("home", "beginning-of-line"),
        ("ctrl-a", "beginning-of-line"),
        ("end", "end-of-line"),
        ("ctrl-e", "end-of-line"),
        ("alt-b", "backward-word"),
        ("backspace", "backward-delete"),
        ("delete", "forward-delete"),
        ("ctrl-k", "kill-line"),
        ("ctrl-u", "backward-kill-line"),
        ("ctrl-w", "backward-kill-word"),
        ("alt-backspace", "backward-kill-word"),
        ("alt-d", "kill-word"),
        ("ctrl-y", "yank"),
        ("ctrl-_", "undo"),
    ];
    let inserts: &[(&str, &str)] = &[
        ("alt-space", "insert-literal-space"),
        ("tab", "complete"),
        ("right", "forward-char-or-suggestion"),
        ("ctrl-f", "forward-char-or-suggestion"),
        ("alt-f", "forward-word-or-suggestion"),
    ];
    let normal: &[(&str, &str)] = &[
        ("right", "forward-char"),
        ("ctrl-f", "forward-char"),
        ("alt-f", "forward-word"),
        ("escape", "vi-cancel-motion"),
        (":", "browse-editor-actions"),
        ("h", "backward-char"),
        ("l", "forward-char"),
        ("0", "beginning-of-line"),
        ("$", "end-of-line"),
        ("b", "backward-word"),
        ("w", "vi-next-word"),
        ("i", "vi-insert"),
        ("a", "vi-append"),
        ("I", "vi-insert-at-beginning"),
        ("A", "vi-append-at-end"),
        ("d d", "vi-delete-entire-line"),
        ("d w", "vi-kill-word"),
        ("d b", "backward-kill-word"),
        ("d $", "vi-delete-line"),
        ("D", "vi-delete-line"),
        ("x", "forward-delete"),
        ("u", "undo"),
        ("p", "vi-yank-after"),
    ];
    match map {
        BindingMap::Emacs => [
            common,
            inserts,
            &[
                ("ctrl-t", "transpose-chars"),
                ("alt-t", "transpose-arguments"),
                ("alt-x", "browse-editor-actions"),
            ],
        ]
        .concat(),
        BindingMap::ViInsert => [common, inserts, &[("escape", "vi-normal")]].concat(),
        BindingMap::ViNormal => [common, normal].concat(),
        BindingMap::Completion => vec![
            ("tab", "completion-next"),
            ("down", "completion-next"),
            ("back-tab", "completion-previous"),
            ("up", "completion-previous"),
            ("enter", "completion-accept"),
            ("escape", "cancel"),
            ("ctrl-g", "cancel"),
            ("ctrl-f", "completion-filter"),
            ("backspace", "search-backward-delete"),
        ],
        BindingMap::HistorySearch => vec![
            ("escape", "cancel"),
            ("ctrl-g", "cancel"),
            ("enter", "history-accept"),
            ("left", "history-accept"),
            ("right", "history-accept"),
            ("down", "history-next"),
            ("ctrl-n", "history-next"),
            ("ctrl-r", "history-next"),
            ("up", "history-previous"),
            ("ctrl-p", "history-previous"),
            ("backspace", "search-backward-delete"),
        ],
        BindingMap::ThemeBrowser | BindingMap::HelpBrowser => vec![
            ("up", "browser-previous"),
            ("ctrl-p", "browser-previous"),
            ("k", "browser-previous"),
            ("down", "browser-next"),
            ("ctrl-n", "browser-next"),
            ("j", "browser-next"),
            ("home", "browser-first"),
            ("end", "browser-last"),
            ("enter", "browser-accept"),
            ("/", "browser-search"),
            ("escape", "cancel"),
            ("ctrl-d", "cancel"),
            ("q", "cancel"),
            ("backspace", "search-backward-delete"),
        ],
        BindingMap::PreferencesBrowser => vec![
            ("up", "browser-previous"),
            ("ctrl-p", "browser-previous"),
            ("k", "browser-previous"),
            ("down", "browser-next"),
            ("ctrl-n", "browser-next"),
            ("j", "browser-next"),
            ("home", "browser-first"),
            ("end", "browser-last"),
            ("enter", "browser-accept"),
            ("/", "browser-search"),
            ("escape", "cancel"),
            ("q", "preferences-close"),
            ("backspace", "search-backward-delete"),
            ("a", "preferences-actions"),
            ("n", "preferences-add"),
            ("ctrl-t", "preferences-preview"),
            ("tab", "preferences-next-pane"),
            ("back-tab", "preferences-previous-pane"),
            ("space", "preferences-toggle"),
            ("?", "preferences-help"),
        ],
    }
}

fn parse_key(name: &str) -> Option<Event> {
    if let Some(key) = name.strip_prefix("ctrl-") {
        let [key] = key.as_bytes() else {
            return None;
        };
        return match key.to_ascii_lowercase() {
            b'h' => Some(Event::Backspace),
            b'i' => Some(Event::Tab),
            b'j' | b'm' => Some(Event::Enter),
            b'[' => Some(Event::Escape),
            b'c' | b'z' => None,
            b'a'..=b'y' | b'\\' | b']' | b'^' | b'_' => Some(Event::Ctrl(key.to_ascii_lowercase())),
            _ => None,
        };
    }
    if name == "alt-space" {
        return Some(Event::Alt(b' '));
    }
    if name == "alt-backspace" {
        return Some(Event::Alt(127));
    }
    if let Some(key) = name.strip_prefix("alt-") {
        return match key.as_bytes() {
            b"left" => Some(Event::AltLeft),
            b"right" => Some(Event::AltRight),
            [key @ (b' '..=b'~')] if !matches!(key, b'[' | b'O') => Some(Event::Alt(*key)),
            _ => None,
        };
    }
    Some(match name {
        "enter" => Event::Enter,
        "space" => Event::Text(" ".into()),
        "escape" => Event::Escape,
        "tab" => Event::Tab,
        "back-tab" => Event::BackTab,
        "backspace" => Event::Backspace,
        "delete" => Event::Delete,
        "left" => Event::Left,
        "right" => Event::Right,
        "up" => Event::Up,
        "down" => Event::Down,
        "home" => Event::Home,
        "end" => Event::LineEnd,
        key if key.chars().count() == 1 && !key.starts_with(char::is_control) => {
            Event::Text(key.into())
        }
        _ => return None,
    })
}

fn parse_action(name: &str) -> Option<Event> {
    Some(match name {
        "submit" => Event::Enter,
        "backward-char" => Event::Left,
        "forward-char" => Event::Right,
        "backward-word" => Event::Alt(b'b'),
        "forward-word" => Event::Alt(b'f'),
        "beginning-of-line" => Event::Home,
        "end-of-line" => Event::LineEnd,
        "backward-delete" => Event::Backspace,
        "forward-delete" => Event::Delete,
        "kill-line" => Event::Ctrl(b'k'),
        "backward-kill-line" => Event::Ctrl(b'u'),
        "kill-word" => Event::Alt(b'd'),
        "backward-kill-word" => Event::Ctrl(b'w'),
        "yank" => Event::Ctrl(b'y'),
        "undo" => Event::Ctrl(b'_'),
        "history-previous" => Event::Up,
        "history-next" => Event::Down,
        "history-search" => Event::Ctrl(b'r'),
        "complete" => Event::Tab,
        "ignore" => Event::Tick,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_are_mode_specific_and_later_records_win() {
        let words = [
            "emacs",
            "ctrl-o",
            "forward-char",
            "vi-insert",
            "ctrl-o",
            "backward-char",
            "emacs",
            "ctrl-o",
            "submit",
        ]
        .map(OsString::from);
        let bindings = Bindings::parse(&words).unwrap();
        assert_eq!(
            bindings.apply(Mode::Emacs, Event::Ctrl(b'o')),
            (Event::Enter, true)
        );
        assert_eq!(
            bindings.apply(Mode::ViInsert, Event::Ctrl(b'o')),
            (Event::Left, true)
        );
        assert_eq!(
            bindings.apply(Mode::ViNormal, Event::Ctrl(b'o')),
            (Event::Ctrl(b'o'), false)
        );
    }

    #[test]
    fn ordered_chords_dispatch_before_deadline_and_replay_after_it() {
        let map = BindingMap::ViInsert;
        let args = ["chord", "vi-insert", "k j", "editor", "vi-normal"].map(OsString::from);
        let mut bindings = Bindings::default();
        bindings.command(&args, map).unwrap();
        let mut pending = ChordState::default();
        let k = Event::Text("k".into());
        let j = Event::Text("j".into());
        let now = Instant::now();
        let timeout = Duration::from_millis(120);
        assert!(
            pending
                .feed(&bindings, map, k.clone(), now, timeout)
                .is_empty()
        );
        assert_eq!(pending.deadline(), Some(now + timeout));
        assert_eq!(
            pending.feed(
                &bindings,
                map,
                j.clone(),
                now + Duration::from_millis(119),
                timeout
            ),
            [Dispatch::Command(
                ["editor", "vi-normal"].map(OsString::from).to_vec()
            )]
        );
        assert!(
            pending
                .feed(&bindings, map, k.clone(), now, timeout)
                .is_empty()
        );
        assert_eq!(
            pending.feed(&bindings, map, j.clone(), now + timeout, timeout),
            [Dispatch::Key(k), Dispatch::Retry(j)]
        );
    }

    #[test]
    fn explicit_overrides_report_aliases_and_reset_to_legacy() {
        let map = BindingMap::Emacs;
        let mut bindings =
            Bindings::parse(&["emacs", "tab", "submit"].map(OsString::from)).unwrap();
        let bind = |bindings: &mut Bindings, args: &[&str]| {
            bindings
                .command(&args.iter().map(OsString::from).collect::<Vec<_>>(), map)
                .unwrap()
        };
        bind(
            &mut bindings,
            &["emacs", "ctrl-i", "open-editor", "argument with spaces"],
        );
        let report = bind(&mut bindings, &["show", "ctrl-i"]).unwrap();
        let report = crate::data::encode("json", &report).unwrap();
        assert!(report.contains("ctrl-i") && report.contains("argument with spaces"));
        bind(&mut bindings, &["reset", "emacs", "ctrl-i"]);
        assert_eq!(
            bindings.lookup(map, &[Event::Tab]),
            BindingMatch::Command(["editor", "submit"].map(OsString::from).to_vec())
        );
    }

    #[test]
    fn explicit_binding_api_distinguishes_inherited_and_local_entries() {
        let mut bindings =
            Bindings::parse(&["emacs", "ctrl-o", "submit"].map(OsString::from)).unwrap();
        let map = BindingMap::Emacs;
        assert_eq!(bindings.explicit_binding(map, "tab").unwrap(), None);
        assert_eq!(bindings.explicit_binding(map, "ctrl-o").unwrap(), None);

        let command = ["echo", "one argument"].map(OsString::from);
        bindings
            .set_explicit_binding(map, "ctrl-i", Some((&command, false)))
            .unwrap();
        assert_eq!(
            bindings.explicit_binding(map, "tab").unwrap(),
            Some((command.to_vec(), false))
        );
        assert_eq!(
            bindings
                .explicit_binding(BindingMap::Completion, "tab")
                .unwrap(),
            None
        );
        bindings
            .set_explicit_binding(BindingMap::ViInsert, "k j", Some((&command, true)))
            .unwrap();
        let keys = bindings.binding_keys();
        assert!(keys.contains(&(map, "tab".into())));
        assert!(keys.contains(&(map, "ctrl-o".into())));
        assert!(keys.contains(&(BindingMap::ViInsert, "k j".into())));
        assert!(!keys.contains(&(BindingMap::Completion, "ctrl-o".into())));
        assert_eq!(
            bindings
                .explicit_binding(BindingMap::ViInsert, "k j")
                .unwrap(),
            Some((command.to_vec(), true))
        );
        bindings.set_explicit_binding(map, "tab", None).unwrap();
        assert_eq!(bindings.explicit_binding(map, "ctrl-i").unwrap(), None);
        assert!(bindings.binding_keys().contains(&(map, "tab".into())));

        let overlay = bindings.with_menu_bindings(&BTreeMap::from([
            ("tab".into(), vec!["next".into()]),
            ("ctrl-o".into(), vec!["accept".into()]),
        ]));
        assert_eq!(overlay.binding_keys(), bindings.binding_keys());
        assert_eq!(overlay.generation(), bindings.generation());
        assert_eq!(
            overlay
                .explicit_binding(BindingMap::Completion, "ctrl-o")
                .unwrap(),
            None
        );
    }

    #[test]
    fn generation_advances_only_for_changed_binding_entries() {
        let map = BindingMap::Emacs;
        let mut bindings = Bindings::default();
        assert_eq!(bindings.generation(), 0);
        bindings.set_base_map(BindingMap::ViInsert);
        bindings.set_chord_timeout(Duration::from_millis(50));
        assert_eq!(bindings.generation(), 0);

        let legacy = ["emacs", "ctrl-o", "submit"].map(OsString::from);
        bindings.set_legacy(&legacy).unwrap();
        bindings.set_legacy(&legacy).unwrap();
        assert_eq!(bindings.generation(), 1);

        let bind = ["emacs", "ctrl-o", "echo"].map(OsString::from);
        bindings.command(&bind, map).unwrap();
        bindings.command(&bind, map).unwrap();
        assert_eq!(bindings.generation(), 2);
        let command = ["echo", "another argument"].map(OsString::from);
        bindings
            .set_explicit_binding(map, "ctrl-o", Some((&command, false)))
            .unwrap();
        assert_eq!(bindings.generation(), 3);
        bindings
            .set_explicit_binding(map, "k j", Some((&command, true)))
            .unwrap();
        assert_eq!(bindings.generation(), 4);
        bindings
            .set_explicit_binding(map, "k j", Some((&command, false)))
            .unwrap();
        assert_eq!(bindings.generation(), 5);
        let reset = ["reset", "emacs", "ctrl-o"].map(OsString::from);
        bindings.command(&reset, map).unwrap();
        bindings.command(&reset, map).unwrap();
        assert_eq!(bindings.generation(), 6);
        bindings.set_legacy(&[]).unwrap();
        assert_eq!(bindings.generation(), 7);

        let mut clone = bindings.clone();
        clone.set_explicit_binding(map, "k j", None).unwrap();
        assert_eq!(clone.generation(), 8);
        assert_eq!(bindings.generation(), 7);
    }

    #[test]
    fn binding_api_validates_keys_commands_and_chords_without_mutating() {
        let map = BindingMap::Emacs;
        let mut bindings = Bindings::default();
        let command = [OsString::from("echo")];
        assert_eq!(
            Bindings::canonical_keys(" ctrl-I   ctrl-M ").unwrap(),
            "tab enter"
        );
        for keys in ["", "ctrl-c", "ctrl-Z", "k ctrl-c", "unsupported"] {
            assert!(Bindings::canonical_keys(keys).is_err());
            assert!(bindings.explicit_binding(map, keys).is_err());
            assert!(
                bindings
                    .set_explicit_binding(map, keys, Some((&command, false)))
                    .is_err()
            );
            assert!(bindings.set_explicit_binding(map, keys, None).is_err());
        }
        assert!(
            bindings
                .set_explicit_binding(map, "k", Some((&[], false)))
                .is_err()
        );
        assert!(
            bindings
                .set_explicit_binding(map, "k", Some((&[OsString::new()], false)))
                .is_err()
        );
        assert!(
            bindings
                .set_explicit_binding(map, "k", Some((&command, true)))
                .is_err()
        );
        assert!(
            bindings
                .set_explicit_binding(map, "k escape", Some((&command, false)))
                .is_err()
        );
        assert!(
            bindings
                .set_explicit_binding(map, "escape k", Some((&command, true)))
                .is_err()
        );
        assert_eq!(bindings.generation(), 0);
    }

    #[test]
    fn capture_only_accepts_events_that_round_trip_as_single_bindable_keys() {
        for (event, key) in [
            (Event::Enter, "enter"),
            (Event::Escape, "escape"),
            (Event::Text(" ".into()), "space"),
            (Event::Text("é".into()), "é"),
            (Event::AltLeft, "alt-left"),
            (Event::Ctrl(b'g'), "ctrl-g"),
        ] {
            assert_eq!(capture_key_name(&event).as_deref(), Some(key));
        }
        for event in [
            Event::Interrupt,
            Event::End,
            Event::Tick,
            Event::Paste("k".into()),
            Event::Text("k j".into()),
            Event::Text("\u{a0}".into()),
            Event::Ctrl(b'z'),
            Event::Alt(b'['),
        ] {
            assert_eq!(capture_key_name(&event), None);
        }
    }

    #[test]
    fn chord_mismatches_replay_the_ordinary_binding_and_retry_the_last_key() {
        let map = BindingMap::ViInsert;
        let mut bindings = Bindings::default();
        for command in [
            &["vi-insert", "k", "echo", "fallback"][..],
            &["chord", "vi-insert", "k j", "editor", "vi-normal"],
            &["chord", "vi-insert", "j j", "editor", "vi-normal"],
        ] {
            bindings
                .command(&command.iter().map(OsString::from).collect::<Vec<_>>(), map)
                .unwrap();
        }
        let mut state = ChordState::default();
        let now = Instant::now();
        let k = Event::Text("k".into());
        let j = Event::Text("j".into());
        let fallback = Dispatch::Command(["echo", "fallback"].map(OsString::from).to_vec());
        let mut feed = |key| state.feed(&bindings, map, key, now, DEFAULT_CHORD_TIMEOUT);
        assert!(feed(j.clone()).is_empty());
        assert_eq!(
            feed(k.clone()),
            [Dispatch::Key(j.clone()), Dispatch::Retry(k.clone())]
        );
        assert!(feed(k.clone()).is_empty());
        assert_eq!(
            feed(Event::Enter),
            [fallback, Dispatch::Retry(Event::Enter)]
        );
        assert!(feed(j.clone()).is_empty());
        assert_eq!(feed(j), [Dispatch::Command(editor_command("vi-normal"))]);
        assert!(feed(k).is_empty());
        assert_eq!(feed(Event::Interrupt), [Dispatch::Key(Event::Interrupt)]);
        assert!(state.flush(&bindings).is_none());
    }

    #[test]
    fn ordinary_prefixes_conflict_with_chords_and_escape_cancels_a_prefix() {
        let map = BindingMap::Emacs;
        let mut bindings = Bindings::default();
        bindings
            .command(
                &["emacs", "ctrl-x ctrl-r", "editor", "history-search"].map(OsString::from),
                map,
            )
            .unwrap();
        assert!(
            bindings
                .command(
                    &["chord", "emacs", "ctrl-x k", "echo"].map(OsString::from),
                    map
                )
                .is_err()
        );
        assert!(
            bindings
                .set_legacy(&["emacs", "ctrl-x", "submit"].map(OsString::from))
                .is_err()
        );
        let mut state = ChordState::default();
        let now = Instant::now();
        assert!(
            state
                .feed(
                    &bindings,
                    map,
                    Event::Ctrl(b'x'),
                    now,
                    DEFAULT_CHORD_TIMEOUT
                )
                .is_empty()
        );
        assert_eq!(state.deadline(), None);
        assert!(
            state
                .feed(&bindings, map, Event::Escape, now, DEFAULT_CHORD_TIMEOUT)
                .is_empty()
        );
        assert_eq!(
            state.feed(
                &bindings,
                map,
                Event::Ctrl(b'r'),
                now,
                DEFAULT_CHORD_TIMEOUT
            ),
            [Dispatch::Key(Event::Ctrl(b'r'))]
        );
    }

    #[test]
    fn extending_a_vi_prefix_keeps_its_other_preset_sequences() {
        let map = BindingMap::ViNormal;
        let mut bindings = Bindings::default();
        bindings
            .command(
                &["vi-normal", "d j", "editor", "undo"].map(OsString::from),
                map,
            )
            .unwrap();
        let mut state = ChordState::default();
        let now = Instant::now();
        let d = Event::Text("d".into());
        let j = Event::Text("j".into());
        assert!(
            state
                .feed(&bindings, map, d.clone(), now, DEFAULT_CHORD_TIMEOUT)
                .is_empty()
        );
        assert_eq!(
            state.feed(&bindings, map, d.clone(), now, DEFAULT_CHORD_TIMEOUT),
            [Dispatch::Key(d.clone()), Dispatch::Key(d.clone())]
        );
        assert!(
            state
                .feed(&bindings, map, d, now, DEFAULT_CHORD_TIMEOUT)
                .is_empty()
        );
        assert_eq!(
            state.feed(&bindings, map, j, now, DEFAULT_CHORD_TIMEOUT),
            [Dispatch::Command(editor_command("undo"))]
        );
    }
}
#[test]
fn reverse_lookup_matches_command_words_and_effective_overlay_bindings() {
    let mut bindings = Bindings::default();
    let map = BindingMap::Completion;
    for args in [
        ["emacs", "ctrl-y", "demo", "one"],
        ["emacs", "ctrl-o", "demo", "two"],
        ["completion", "ctrl-o", "demo", "one"],
    ] {
        bindings.command(&args.map(OsString::from), map).unwrap();
    }

    let query = ["where-is", "demo", "one"].map(OsString::from);
    let expected = Value::Vector(vec![
        bindings.describe(map, OsStr::new("ctrl-o")).unwrap(),
        bindings.describe(map, OsStr::new("ctrl-y")).unwrap(),
    ]);
    assert_eq!(bindings.command(&query, map).unwrap(), Some(expected));

    let query = ["where-is", "demo", "two"].map(OsString::from);
    assert_eq!(
        bindings.command(&query, map).unwrap(),
        Some(Value::Vector(vec![]))
    );
}

#[test]
fn prefix_hint_suggests_live_continuations_without_waiting_on_chords() {
    let mut bindings = Bindings::default();
    let map = BindingMap::Emacs;
    for args in [
        &["emacs", "ctrl-x ctrl-g", "editor", "cancel"][..],
        &["emacs", "ctrl-x ctrl-e", "editor", "edit-buffer"][..],
        &["chord", "emacs", "k j", "editor", "cancel"][..],
    ] {
        let args: Vec<_> = args.iter().map(OsString::from).collect();
        bindings.command(&args, map).unwrap();
    }
    let mut state = ChordState::default();
    let start = Instant::now();
    state.feed(
        &bindings,
        map,
        Event::Ctrl(b'x'),
        start,
        DEFAULT_CHORD_TIMEOUT,
    );
    assert_eq!(state.prefix_hint(&bindings, map, start), None);
    let later = start + PREFIX_HINT_DELAY;
    let hint = state.prefix_hint(&bindings, map, later).unwrap();
    assert_eq!(
        hint,
        [
            "ctrl-x  ctrl-e → editor edit-buffer",
            "ctrl-x  ctrl-g → editor cancel"
        ]
    );
    state.feed(
        &bindings,
        map,
        Event::Ctrl(b'e'),
        later,
        DEFAULT_CHORD_TIMEOUT,
    );
    assert_eq!(state.prefix_hint(&bindings, map, later), None);
    state.feed(
        &bindings,
        map,
        Event::Text("k".into()),
        later,
        DEFAULT_CHORD_TIMEOUT,
    );
    assert_eq!(state.deadline(), Some(later + DEFAULT_CHORD_TIMEOUT));
    assert_eq!(
        state.prefix_hint(&bindings, map, later + PREFIX_HINT_DELAY),
        None
    );
}

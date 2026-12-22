use rcrs::core::{Dialect, syntax};
use rcrs::data::{self, NativeEntry, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const STARTER: &str = include_str!("../examples/rcrc");

pub(crate) fn path() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|home| Path::new(home).is_absolute())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .map(|dir| dir.join("rcrs/rc"))
}

#[derive(Debug)]
pub(crate) struct Profile {
    /// The executable rc source with the declaration masked in place.
    pub source: Vec<u8>,
    /// Executable source without the declaration's text or standalone lines.
    pub executable: Vec<u8>,
    pub values: BTreeMap<String, Value>,
    pub block: Option<(usize, usize)>,
}

struct Declaration {
    command: Range<usize>,
    dictionary: Range<usize>,
    entries: Vec<NativeEntry>,
}

#[cfg(test)]
fn read_profile(path: &Path, dialect: Dialect) -> Result<Profile, String> {
    let (profile, diagnostic) = read_startup_profile(path, dialect)?;
    match diagnostic {
        Some(error) => Err(error),
        None => Ok(profile),
    }
}

pub(crate) fn read_startup_profile(
    path: &Path,
    dialect: Dialect,
) -> Result<(Profile, Option<String>), String> {
    let source = read_source(path).map_err(|error| format!("{}: {error}", path.display()))?;
    parse_startup_profile(source.as_deref().unwrap_or_default(), dialect)
}

fn declaration(source: &[u8], dialect: Dialect) -> Result<Option<Declaration>, String> {
    // The declaration is native even when ordinary rc uses classic syntax.
    // Try native first, then the classic parser for existing compatibility rc.
    let spans = syntax::profile_declaration(source, dialect, true)
        .or_else(|native| syntax::profile_declaration(source, dialect, false).map_err(|_| native))
        .map_err(|error| error.to_string())?;
    let Some((command, dictionary)) = spans else {
        return Ok(None);
    };
    let (entries, _) = data::native_dictionary_prefix(&source[dictionary.clone()])?;
    Ok(Some(Declaration {
        command,
        dictionary,
        entries,
    }))
}

pub(crate) fn parse_profile(source: &[u8], dialect: Dialect) -> Result<Profile, String> {
    let (profile, diagnostic) = parse_startup_profile(source, dialect)?;
    match diagnostic {
        Some(error) => Err(error),
        None => Ok(profile),
    }
}

fn parse_startup_profile(
    source: &[u8],
    dialect: Dialect,
) -> Result<(Profile, Option<String>), String> {
    let declaration = declaration(source, dialect)?;
    let mut profile = Profile {
        source: source.to_vec(),
        executable: source.to_vec(),
        values: BTreeMap::new(),
        block: None,
    };
    let mut diagnostic = None;
    if let Some(Declaration {
        command,
        dictionary,
        entries,
    }) = declaration
    {
        let before = &source[..command.start];
        let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
        let column = before
            .iter()
            .rev()
            .take_while(|byte| **byte != b'\n')
            .count()
            + 1;
        profile.block = Some((line, column));
        for byte in &mut profile.source[command.clone()] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
        let line_start = before
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |position| position + 1);
        let line_end = source[command.end..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(source.len(), |position| command.end + position);
        let standalone_line = source[line_start..command.start]
            .iter()
            .all(u8::is_ascii_whitespace)
            && source[command.end..line_end]
                .iter()
                .all(u8::is_ascii_whitespace);
        if standalone_line {
            profile
                .executable
                .drain(line_start..(line_end + 1).min(source.len()));
        } else {
            profile.executable.drain(command);
        }
        if let Some(version) = entries.iter().find(|entry| entry.key == "version")
            && version.value != Value::Number("1".into())
        {
            diagnostic = Some(format!(
                "byte {}: unsupported preferences version",
                dictionary.start + version.value_span.start + 1
            ));
        } else {
            profile.values = entries
                .into_iter()
                .filter(|entry| entry.key != "version")
                .map(|entry| (entry.key, entry.value))
                .collect();
        }
    }
    Ok((profile, diagnostic))
}

pub(crate) fn read_source(path: &Path) -> io::Result<Option<Vec<u8>>> {
    // Verify the opened file so an external replacement with a FIFO cannot
    // block an interactive preference refresh, even while opening it.
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected an rc file",
        ));
    }
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected an owned rc file protected from group and other writes",
        ));
    }
    let mut source = Vec::new();
    file.read_to_end(&mut source)?;
    Ok(Some(source))
}

// Resolve dotfile symlinks before choosing the lock and publication directory.
// Refuse a dangling link instead of replacing it or creating an unintended file.
fn target_path(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(_) => fs::canonicalize(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let directory = path
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let name = path.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "expected an rc file")
            })?;
            Ok(fs::canonicalize(directory)?.join(name))
        }
        Err(error) => Err(error),
    }
}

fn adjacent_file(target: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(target.file_name().expect("rc target name"));
    name.push(suffix);
    target.with_file_name(name)
}

fn lock_target(target: &Path, operation: libc::c_int) -> io::Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(adjacent_file(target, ".preferences.lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a preferences lock file",
        ));
    }
    loop {
        if unsafe { libc::flock(lock.as_raw_fd(), operation) } == 0 {
            return Ok(lock);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Hold the same lock used by preference saves while applying the shared
/// journal retention policy to a history append.
pub(crate) fn lock_active_profile(path: &Path) -> io::Result<File> {
    if let Some(directory) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(directory)?;
    }
    let target = target_path(path)?;
    let lock = lock_target(&target, libc::LOCK_SH)?;
    if target_path(path)? != target {
        return Err(io::Error::other("configuration path changed while locking"));
    }
    Ok(lock)
}

fn replace_spelling(source: &mut Vec<u8>, span: Range<usize>, spelling: &[u8]) {
    let needs_separator = |byte: &u8| !byte.is_ascii_whitespace() && !b",(){}#".contains(byte);
    let left = span
        .start
        .checked_sub(1)
        .and_then(|offset| source.get(offset))
        .is_some_and(needs_separator);
    let right = source.get(span.end).is_some_and(needs_separator);
    if spelling.is_empty() {
        source.splice(span, (left && right).then_some(b' '));
    } else {
        let replacement = left
            .then_some(b' ')
            .into_iter()
            .chain(spelling.iter().copied())
            .chain(right.then_some(b' '));
        source.splice(span, replacement);
    }
}

fn update_source(
    source: &[u8],
    dialect: Dialect,
    key: &str,
    value: Option<&Value>,
) -> Result<Vec<u8>, String> {
    let encoded = value.map(|value| data::encode("rcrs", value)).transpose()?;
    let newline = if source
        .iter()
        .position(|byte| *byte == b'\n')
        .and_then(|position| position.checked_sub(1))
        .is_some_and(|position| source[position] == b'\r')
    {
        "\r\n"
    } else {
        "\n"
    };
    let declaration = declaration(source, dialect)?;
    let mut result = source.to_vec();
    if let Some(Declaration {
        dictionary,
        entries,
        ..
    }) = declaration
    {
        if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
            let value_span =
                dictionary.start + entry.value_span.start..dictionary.start + entry.value_span.end;
            if let Some(encoded) = encoded {
                replace_spelling(&mut result, value_span, encoded.as_bytes());
            } else {
                // Remove only the key and value spellings, retaining any
                // comments, delimiters and whitespace around or between them.
                replace_spelling(&mut result, value_span, b"");
                replace_spelling(
                    &mut result,
                    dictionary.start + entry.key_span.start..dictionary.start + entry.key_span.end,
                    b"",
                );
            }
        } else if let Some(encoded) = encoded {
            let quoted = data::encode("rcrs", &Value::String(key.into()))?;
            let close = dictionary.end - 2;
            let line_start = source[..close]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |position| position + 1);
            if source[line_start..close]
                .iter()
                .all(|byte| matches!(byte, b' ' | b'\t'))
            {
                let line = format!("    {quoted} {encoded}{newline}");
                result.splice(line_start..line_start, line.bytes());
            } else {
                let line = format!("{newline}    {quoted} {encoded}{newline}");
                result.splice(close..close, line.bytes());
            }
        }
    } else if let Some(encoded) = encoded {
        if !source.is_empty() && !source.ends_with(b"\n") {
            result.extend_from_slice(newline.as_bytes());
        }
        let quoted = data::encode("rcrs", &Value::String(key.into()))?;
        let block = format!(
            "config preferences {{{{{newline}    version 1{newline}    {quoted} {encoded}{newline}}}}}{newline}"
        );
        result.extend_from_slice(block.as_bytes());
    }
    Ok(result)
}

fn publish_profile(
    profile: &Path,
    target: &Path,
    original: Option<&[u8]>,
    updated: &[u8],
) -> io::Result<()> {
    let mode = match fs::metadata(target) {
        Ok(metadata) => metadata.permissions().mode() & 0o777,
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0o600,
        Err(error) => return Err(error),
    };
    let mut attempt = 0;
    let (temporary, mut file) = loop {
        let temporary = adjacent_file(
            target,
            &format!(".preferences-{}-{attempt}", std::process::id()),
        );
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(updated)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        if target_path(profile)? != target || read_source(target)?.as_deref() != original {
            return Err(io::Error::other(
                "rc changed while saving preferences; refresh and try again",
            ));
        }
        fs::rename(&temporary, target)
    })();
    let _ = fs::remove_file(&temporary);
    result
}

#[cfg(test)]
fn save_preference(
    path: &Path,
    dialect: Dialect,
    key: &str,
    value: Option<&Value>,
    expected: Option<&Value>,
) -> Result<Profile, String> {
    save_preference_checked(path, dialect, key, value, expected, |_| Ok(()))
}

#[cfg(test)]
pub(crate) fn save_preference_checked(
    path: &Path,
    dialect: Dialect,
    key: &str,
    value: Option<&Value>,
    expected: Option<&Value>,
    validate: impl Fn(&Profile) -> Result<(), String>,
) -> Result<Profile, String> {
    save_preferences_checked(
        path,
        dialect,
        &[PreferenceChange {
            key,
            value,
            expected,
        }],
        validate,
    )
}

pub(crate) struct PreferenceChange<'a> {
    pub key: &'a str,
    pub value: Option<&'a Value>,
    pub expected: Option<&'a Value>,
}

pub(crate) fn save_preferences_checked(
    path: &Path,
    dialect: Dialect,
    changes: &[PreferenceChange<'_>],
    validate: impl Fn(&Profile) -> Result<(), String>,
) -> Result<Profile, String> {
    let mut keys = BTreeSet::new();
    for change in changes {
        if change.key == "version" {
            return Err("version is reserved for the preferences format".into());
        }
        if !keys.insert(change.key) {
            return Err(format!("duplicate preference {}", change.key));
        }
    }
    let file_error = |error: io::Error| format!("{}: {error}", path.display());
    if changes.is_empty() {
        let original = read_source(path).map_err(file_error)?;
        let current = parse_profile(original.as_deref().unwrap_or_default(), dialect)?;
        validate(&current)?;
        return Ok(current);
    }
    if let Some(directory) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(directory).map_err(file_error)?;
    }
    let target = target_path(path).map_err(file_error)?;
    let _lock = lock_target(&target, libc::LOCK_EX).map_err(file_error)?;
    if target_path(path).map_err(file_error)? != target {
        return Err("rc path changed while saving preferences; refresh and try again".into());
    }
    let original = read_source(&target).map_err(file_error)?;
    let source = original.as_deref().unwrap_or_default();
    let current = parse_profile(source, dialect)?;
    validate(&current)?;
    for change in changes {
        let previous = current.values.get(change.key);
        if previous != change.expected {
            return Err(format!(
                "preference {} has changed since it was read (current value: {}); refresh and try again",
                change.key,
                previous
                    .map(|value| data::encode("rcrs", value))
                    .transpose()?
                    .unwrap_or_else(|| "unset".into())
            ));
        }
    }
    if changes.iter().all(|change| change.expected == change.value) {
        return Ok(current);
    }

    // Each edit uses fresh source spans. Only publish once the complete patch
    // has been applied and its resulting profile has been validated.
    let mut updated = source.to_vec();
    let mut expected_values = current.values;
    for change in changes {
        if change.expected == change.value {
            continue;
        }
        updated = update_source(&updated, dialect, change.key, change.value)?;
        match change.value {
            Some(value) => expected_values.insert(change.key.to_owned(), value.clone()),
            None => expected_values.remove(change.key),
        };
    }
    let profile = parse_profile(&updated, dialect)?;
    if expected_values != profile.values {
        return Err("could not update preference without changing other entries".into());
    }
    validate(&profile)?;
    publish_profile(path, &target, original.as_deref(), &updated).map_err(file_error)?;
    Ok(profile)
}

pub(crate) fn init(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() || metadata.is_symlink() => return Ok(false),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "expected an rc file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let dir = path.parent().expect("rc file has a parent directory");
    fs::create_dir_all(dir)?;

    // Publish the complete file in one step. A hard link fails if another
    // initializer or editor has already created the destination.
    let mut attempt = 0;
    let (temporary, mut file) = loop {
        let temporary = dir.join(format!(".rc-init-{}-{attempt}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(STARTER.as_bytes())?;
        file.sync_all()?;
        match fs::hard_link(&temporary, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    })();
    let _ = fs::remove_file(temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const DIALECT: Dialect = Dialect::Plan9Port;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = env::temp_dir().join(format!(
                "rcrs-profile-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_literal_data_and_masks_only_the_standalone_declaration() {
        let before = b"# config preferences {{ bogus 1 }}\nfn test-profile { echo 'config preferences {{ bogus 2 }}' }\nfn other { config preferences {{ ignored 3 }} }\ncat <<END\nconfig preferences {{ bogus 4 }}\nEND\n";
        let declaration = b"config preferences {{\n version 1\n 'unknown.list' ($word a|b {{ nested '>literal' chosen true }})\n 'editor.keymap' 'vi'\n}}";
        let after = b"\n# executable bytes below\nvar='\xff'\n";
        let source = [before.as_slice(), declaration, after].concat();
        let profile = parse_profile(&source, DIALECT).unwrap();
        assert_eq!(profile.block, Some((7, 1)));
        assert_eq!(profile.source.len(), source.len());
        assert_eq!(&profile.source[..before.len()], before);
        assert_eq!(&profile.source[before.len() + declaration.len()..], after);
        assert!(
            profile.source[before.len()..before.len() + declaration.len()]
                .iter()
                .zip(declaration)
                .all(|(masked, original)| *masked == if *original == b'\n' { b'\n' } else { b' ' })
        );
        assert_eq!(profile.values["editor.keymap"], Value::String("vi".into()));
        assert_eq!(
            profile.values["unknown.list"],
            Value::Vector(vec![
                Value::String("$word".into()),
                Value::String("a|b".into()),
                Value::Dict(vec![
                    ("nested".into(), Value::String(">literal".into())),
                    ("chosen".into(), Value::Bool(true)),
                ]),
            ])
        );
        assert!(!profile.values.contains_key("version"));
        assert_eq!(
            profile.executable,
            [before.as_slice(), &after[1..]].concat()
        );
        syntax::check_with_data(&profile.source, DIALECT, true).unwrap();
    }

    #[test]
    fn rejects_malformed_duplicate_or_compound_declarations() {
        for source in [
            b"config preferences {{ x 1 }".as_slice(),
            b"config preferences {{ x 1 x 2 }}",
            b"config preferences {{ version 2 }}",
            b"config preferences {{}}\nconfig preferences {{}}",
            b"config preferences {{}} >file",
            b"config preferences {{}} && echo extra",
            b"if (true)\nconfig preferences {{}}",
        ] {
            let error = parse_profile(source, DIALECT).unwrap_err();
            assert!(error.contains("byte"), "{source:?}: {error}");
        }
    }

    #[test]
    fn profile_declaration_works_in_classic_shell_syntax() {
        let profile = parse_profile(
            b"cat <<< 'classic syntax'\nconfig preferences {{ editor.keymap vi }}\n",
            Dialect::Rakitzis,
        )
        .unwrap();
        assert_eq!(profile.values["editor.keymap"], Value::String("vi".into()));
        syntax::check_with_data(&profile.source, Dialect::Rakitzis, false).unwrap();
    }

    #[test]
    fn unsupported_version_can_be_skipped_at_startup() {
        let source = b"echo startup\nconfig preferences {{ version 2 unknown true }}\necho finish";
        let (profile, diagnostic) = parse_startup_profile(source, DIALECT).unwrap();
        assert!(
            diagnostic
                .unwrap()
                .contains("unsupported preferences version")
        );
        assert!(profile.values.is_empty());
        assert_eq!(profile.executable, b"echo startup\necho finish");
        syntax::check_with_data(&profile.source, DIALECT, true).unwrap();
        assert!(parse_profile(source, DIALECT).is_err());
    }

    #[test]
    fn saves_preserve_source_comments_and_other_entries() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        let original = b"x='\xff'\r\nconfig preferences {{\r\n    version 1\r\n    'editor.keymap' # keep this\r\n        'emacs' # and this\r\n    'unknown' (1 2)\r\n}}\r\necho done";
        fs::write(&path, original).unwrap();
        let emacs = Value::String("emacs".into());
        let vi = Value::String("vi".into());
        save_preference(&path, DIALECT, "editor.keymap", Some(&vi), Some(&emacs)).unwrap();
        let updated = fs::read(&path).unwrap();
        let expected = [b"x='\xff'\r\nconfig preferences {{\r\n    version 1\r\n    'editor.keymap' # keep this\r\n        ".as_slice(), b"'vi'", b" # and this\r\n    'unknown' (1 2)\r\n}}\r\necho done"].concat();
        assert_eq!(updated, expected);
        save_preference(&path, DIALECT, "editor.keymap", None, Some(&vi)).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"x='\xff'\r\nconfig preferences {{\r\n    version 1\r\n     # keep this\r\n         # and this\r\n    'unknown' (1 2)\r\n}}\r\necho done"
        );
        save_preference(
            &path,
            DIALECT,
            "history.private",
            Some(&Value::Bool(true)),
            None,
        )
        .unwrap();
        assert!(
            fs::read(&path)
                .unwrap()
                .windows(b"    'history.private' true\r\n}}".len())
                .any(|bytes| bytes == b"    'history.private' true\r\n}}")
        );
    }

    #[test]
    fn patch_updates_multiple_entries_and_preserves_unrelated_source() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        let original = b"x='\xff'\r\nconfig preferences {{\r\n    version 1\r\n    'first' # keep\r\n        false\r\n    'second' true # also keep\r\n    unknown (1 2)\r\n}}\r\necho done";
        fs::write(&path, original).unwrap();
        let changes = [
            PreferenceChange {
                key: "first",
                value: Some(&Value::Bool(true)),
                expected: Some(&Value::Bool(false)),
            },
            PreferenceChange {
                key: "second",
                value: None,
                expected: Some(&Value::Bool(true)),
            },
            PreferenceChange {
                key: "third",
                value: Some(&Value::Bool(false)),
                expected: None,
            },
        ];
        let profile = save_preferences_checked(&path, DIALECT, &changes, |_| Ok(())).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"x='\xff'\r\nconfig preferences {{\r\n    version 1\r\n    'first' # keep\r\n        true\r\n      # also keep\r\n    unknown (1 2)\r\n    'third' false\r\n}}\r\necho done"
        );
        assert_eq!(profile.values["first"], Value::Bool(true));
        assert!(!profile.values.contains_key("second"));
        assert_eq!(profile.values["third"], Value::Bool(false));
        assert_eq!(profile.executable, b"x='\xff'\r\necho done");
    }

    #[test]
    fn patch_conflict_or_final_validation_error_leaves_file_intact() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        let original = b"config preferences {{ first false second false }}\n";
        fs::write(&path, original).unwrap();
        let mut changes = [
            PreferenceChange {
                key: "first",
                value: Some(&Value::Bool(true)),
                expected: Some(&Value::Bool(false)),
            },
            PreferenceChange {
                key: "second",
                value: Some(&Value::Bool(true)),
                expected: None,
            },
        ];
        let error = save_preferences_checked(&path, DIALECT, &changes, |_| Ok(())).unwrap_err();
        assert!(error.contains("preference second has changed"));
        assert_eq!(fs::read(&path).unwrap(), original);

        changes[1].expected = Some(&Value::Bool(false));
        let error = save_preferences_checked(&path, DIALECT, &changes, |profile| {
            if profile.values["first"] == Value::Bool(true) {
                assert_eq!(profile.values["second"], Value::Bool(true));
                return Err("invalid final profile".into());
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error, "invalid final profile");
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn patch_rejects_duplicate_and_reserved_keys_and_empty_patch_does_not_write() {
        let directory = TestDirectory::new();
        let path = directory.0.join("profiles/rc");
        let current = save_preferences_checked(&path, DIALECT, &[], |_| Ok(())).unwrap();
        assert!(current.values.is_empty());
        assert!(!path.parent().unwrap().exists());

        for (keys, message) in [
            (["first", "first"], "duplicate preference first"),
            (["first", "version"], "version is reserved"),
        ] {
            let changes = keys.map(|key| PreferenceChange {
                key,
                value: Some(&Value::Bool(true)),
                expected: None,
            });
            let error = save_preferences_checked(&path, DIALECT, &changes, |_| Ok(())).unwrap_err();
            assert!(error.contains(message));
            assert!(!path.parent().unwrap().exists());
        }
    }

    #[test]
    fn appends_to_missing_file_or_file_without_final_newline() {
        let directory = TestDirectory::new();
        let path = directory.0.join("profiles/rc");
        let value = Value::Bool(true);
        assert!(read_profile(&path, DIALECT).unwrap().values.is_empty());
        save_preference(&path, DIALECT, "history.private", Some(&value), None).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            b"config preferences {{\n    version 1\n    'history.private' true\n}}\n"
        );
        fs::write(&path, b"# first\r\necho ok").unwrap();
        save_preference(&path, DIALECT, "history.private", Some(&value), None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"# first\r\necho ok\r\nconfig preferences {{\r\n    version 1\r\n    'history.private' true\r\n}}\r\n");
    }

    #[test]
    fn concurrent_distinct_keys_merge_and_stale_same_key_conflicts() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        let first = Value::Bool(true);
        std::thread::scope(|scope| {
            for key in ["first", "second"] {
                let path = &path;
                let first = &first;
                scope
                    .spawn(move || save_preference(path, DIALECT, key, Some(first), None).unwrap());
            }
        });
        assert_eq!(read_profile(&path, DIALECT).unwrap().values.len(), 2);
        assert!(save_preference(&path, DIALECT, "first", Some(&Value::Bool(false)), None).is_err());
        assert_eq!(read_profile(&path, DIALECT).unwrap().values["first"], first);
    }

    #[test]
    fn preserves_symlink_and_existing_permissions() {
        let directory = TestDirectory::new();
        let target = directory.0.join("dot_rc");
        let path = directory.0.join("rc");
        fs::write(&target, b"# dotfile\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink("dot_rc", &path).unwrap();
        save_preference(
            &path,
            DIALECT,
            "history.private",
            Some(&Value::Bool(true)),
            None,
        )
        .unwrap();
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(
            read_profile(&target, DIALECT).unwrap().values["history.private"],
            Value::Bool(true)
        );
    }
}

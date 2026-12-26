use rcrs::core::{Dialect, profile};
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
    legacy: bool,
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

fn declaration(
    source: &[u8],
    dialect: Dialect,
    migration: bool,
) -> Result<Option<Declaration>, String> {
    // The declaration is native even when ordinary rc uses classic syntax.
    // Try native first, then the classic parser for existing compatibility rc.
    let spans = if migration {
        profile::migration_profile_declaration(source, dialect)
    } else {
        profile::profile_declaration(source, dialect, true).or_else(|native| {
            profile::profile_declaration(source, dialect, false).map_err(|_| native)
        })
    }
    .map_err(|error| error.to_string())?;
    let Some((command, dictionary)) = spans else {
        return Ok(None);
    };
    let (entries, _, legacy) =
        data::native_dictionary_prefix_versioned(&source[dictionary.clone()])?;
    Ok(Some(Declaration {
        command,
        dictionary,
        entries,
        legacy,
    }))
}

pub(crate) fn parse_profile(source: &[u8], dialect: Dialect) -> Result<Profile, String> {
    validated_profile(parse_startup_profile(source, dialect)?)
}

fn validated_profile((profile, diagnostic): (Profile, Option<String>)) -> Result<Profile, String> {
    match diagnostic {
        Some(error) => Err(error),
        None => Ok(profile),
    }
}

fn parse_startup_profile(
    source: &[u8],
    dialect: Dialect,
) -> Result<(Profile, Option<String>), String> {
    let declaration = declaration(source, dialect, false)?;
    Ok(profile_from_declaration(source, declaration))
}

fn profile_from_declaration(
    source: &[u8],
    declaration: Option<Declaration>,
) -> (Profile, Option<String>) {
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
        legacy,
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
            && version.value != Value::Number(if legacy { "1" } else { "2" }.into())
        {
            diagnostic = Some(format!(
                "byte {}: unsupported preferences version for this dictionary syntax (expected {})",
                dictionary.start + version.value_span.start + 1,
                if legacy { 1 } else { 2 }
            ));
        } else {
            profile.values = entries
                .into_iter()
                .filter(|entry| entry.key != "version")
                .map(|entry| (entry.key, entry.value))
                .collect();
        }
    }
    (profile, diagnostic)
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

fn newline(source: &[u8]) -> &str {
    if source
        .iter()
        .position(|byte| *byte == b'\n')
        .and_then(|position| position.checked_sub(1))
        .is_some_and(|position| source[position] == b'\r')
    {
        "\r\n"
    } else {
        "\n"
    }
}

fn edit_dictionary(
    source: &mut Vec<u8>,
    dictionary: Range<usize>,
    entries: &[NativeEntry],
    key: &str,
    encoded: Option<&str>,
) -> Result<(), String> {
    let absolute = |span: &Range<usize>| dictionary.start + span.start..dictionary.start + span.end;
    if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
        if let Some(encoded) = encoded {
            source.splice(absolute(&entry.value_span), encoded.bytes());
        } else {
            // Delete the entry's own punctuation along with its key and
            // value. A previous comma can remain as a valid trailing comma.
            if let Some(comma) = &entry.comma_span {
                source.drain(absolute(comma));
            }
            source.drain(absolute(&entry.value_span));
            source.drain(absolute(
                entry.colon_span.as_ref().expect("current dictionary"),
            ));
            source.drain(absolute(&entry.key_span));
        }
    } else if let Some(encoded) = encoded {
        let quoted = if key == "version" {
            key.to_owned()
        } else {
            data::encode("rcrs", &Value::String(key.into()))?
        };
        let mut close = dictionary.end - 2;
        if entries.is_empty() {
            // A current empty dictionary contains a single colon after
            // optional whitespace and comments. Replace only that marker.
            let mut index = dictionary.start + 2;
            while index < close {
                match source[index] {
                    b'#' => {
                        index += source[index..close]
                            .iter()
                            .position(|byte| *byte == b'\n')
                            .unwrap_or(close - index);
                    }
                    byte if byte.is_ascii_whitespace() => index += 1,
                    b':' => break,
                    _ => return Err("invalid empty preferences dictionary".into()),
                }
            }
            if index == close {
                return Err("missing empty preferences dictionary delimiter".into());
            }
            source.splice(index..index + 1, format!("{quoted}: {encoded}").bytes());
            return Ok(());
        }
        if let Some(last) = entries.last()
            && last.comma_span.is_none()
        {
            source.insert(dictionary.start + last.value_span.end, b',');
            close += 1;
        }
        let newline = newline(source);
        let line_start = source[..close]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |position| position + 1);
        if source[line_start..close]
            .iter()
            .all(|byte| matches!(byte, b' ' | b'\t'))
        {
            let line = format!("    {quoted}: {encoded},{newline}");
            source.splice(line_start..line_start, line.bytes());
        } else {
            let line = format!("{newline}    {quoted}: {encoded},{newline}");
            source.splice(close..close, line.bytes());
        }
    }
    Ok(())
}

fn update_source(
    source: &[u8],
    dialect: Dialect,
    key: &str,
    value: Option<&Value>,
) -> Result<Vec<u8>, String> {
    let encoded = value.map(|value| data::encode("rcrs", value)).transpose()?;
    let mut result = source.to_vec();
    if let Some(Declaration {
        dictionary,
        entries,
        legacy,
        ..
    }) = declaration(source, dialect, false)?
    {
        if legacy {
            return Err("legacy preferences version 1; convert a copy using rcrs --migrate-profile PATH before saving".into());
        }
        if !entries.iter().any(|entry| entry.key == "version") {
            edit_dictionary(&mut result, dictionary, &entries, "version", Some("2"))?;
            let declaration = declaration(&result, dialect, false)?.expect("updated declaration");
            edit_dictionary(
                &mut result,
                declaration.dictionary,
                &declaration.entries,
                key,
                encoded.as_deref(),
            )?;
        } else {
            edit_dictionary(&mut result, dictionary, &entries, key, encoded.as_deref())?;
        }
    } else if let Some(encoded) = encoded {
        let newline = newline(source);
        if !source.is_empty() && !source.ends_with(b"\n") {
            result.extend_from_slice(newline.as_bytes());
        }
        let quoted = data::encode("rcrs", &Value::String(key.into()))?;
        let block = format!(
            "config preferences {{{{{newline}    version: 2,{newline}    {quoted}: {encoded},{newline}}}}}{newline}"
        );
        result.extend_from_slice(block.as_bytes());
    }
    Ok(result)
}

/// Transform only the passive preference block. The caller publishes the
/// completed copy to stdout, leaving original files and executable bytes alone.
pub(crate) fn migrate_profile(source: &[u8], dialect: Dialect) -> Result<Vec<u8>, String> {
    let original = declaration(source, dialect, true)?;
    let dictionary = original
        .as_ref()
        .filter(|declaration| declaration.legacy)
        .map(|declaration| declaration.dictionary.clone());
    let previous = validated_profile(profile_from_declaration(source, original))?;
    let Some(dictionary) = dictionary else {
        return Ok(source.to_vec());
    };
    let mut result = source.to_vec();
    let converted = data::migrate_legacy_dictionary(&source[dictionary.clone()])?;
    let (entries, length) = data::native_current_dictionary_prefix(converted.as_bytes())?;
    let start = dictionary.start;
    result.splice(dictionary, converted.bytes());
    edit_dictionary(
        &mut result,
        start..start + length,
        &entries,
        "version",
        Some("2"),
    )?;
    let updated = declaration(&result, dialect, true)?;
    let current = validated_profile(profile_from_declaration(&result, updated))?;
    if current.values != previous.values || current.executable != previous.executable {
        return Err("could not preserve preferences and executable source while converting".into());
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
    use rcrs::core::syntax;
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
        let before = b"# config preferences {{ bogus 1 }}\nfn test-profile { echo 'config preferences {{ bogus 2 }}' }\nfn other { config preferences {{ ignored: 3 }} }\ncat <<END\nconfig preferences {{ bogus 4 }}\nEND\n";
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
            b"config preferences {{ version: 1 }}",
            b"config preferences {{ version: 2 unknown true }}",
            b"config preferences {{ version: 3 }}",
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
        let source =
            b"echo startup\nconfig preferences {{ version: 3, unknown: true }}\necho finish";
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
        let original = b"x='\xff'\r\nconfig preferences {{\r\n    version: 2,\r\n    'editor.keymap': # keep this\r\n        'emacs', # and this\r\n    'unknown': {{1, 2}},\r\n}}\r\necho done";
        fs::write(&path, original).unwrap();
        let emacs = Value::String("emacs".into());
        let vi = Value::String("vi".into());
        save_preference(&path, DIALECT, "editor.keymap", Some(&vi), Some(&emacs)).unwrap();
        let updated = fs::read(&path).unwrap();
        let expected = [b"x='\xff'\r\nconfig preferences {{\r\n    version: 2,\r\n    'editor.keymap': # keep this\r\n        ".as_slice(), b"'vi'", b", # and this\r\n    'unknown': {{1, 2}},\r\n}}\r\necho done"].concat();
        assert_eq!(updated, expected);
        save_preference(&path, DIALECT, "editor.keymap", None, Some(&vi)).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"x='\xff'\r\nconfig preferences {{\r\n    version: 2,\r\n     # keep this\r\n         # and this\r\n    'unknown': {{1, 2}},\r\n}}\r\necho done"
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
                .windows(b"    'history.private': true,\r\n}}".len())
                .any(|bytes| bytes == b"    'history.private': true,\r\n}}")
        );
    }

    #[test]
    fn patch_updates_multiple_entries_and_preserves_unrelated_source() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        let original = b"x='\xff'\r\nconfig preferences {{\r\n    version: 2,\r\n    'first': # keep\r\n        false,\r\n    'second': true, # also keep\r\n    unknown: {{1, 2}}\r\n}}\r\necho done";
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
            b"x='\xff'\r\nconfig preferences {{\r\n    version: 2,\r\n    'first': # keep\r\n        true,\r\n      # also keep\r\n    unknown: {{1, 2}},\r\n    'third': false,\r\n}}\r\necho done"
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
        let original = b"config preferences {{ version: 2, first: false, second: false }}\n";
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
            b"config preferences {{\n    version: 2,\n    'history.private': true,\n}}\n"
        );
        fs::write(&path, b"# first\r\necho ok").unwrap();
        save_preference(&path, DIALECT, "history.private", Some(&value), None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"# first\r\necho ok\r\nconfig preferences {{\r\n    version: 2,\r\n    'history.private': true,\r\n}}\r\n");
    }

    #[test]
    fn legacy_preferences_remain_readable_until_explicit_conversion() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        let original = b"# before\r\nvar='\xff'\r\nconfig preferences {{\r\n version 1\r\n # old unknown values\r\n unknown (alpha # nested list\r\n   {{name '42' # nested dictionary\r\n     empty {{# empty dictionary\r\n     }} flags (true null)}})\r\n key:with-punctuation a|b\r\n}} # after block\r\necho finish";
        fs::write(&path, original).unwrap();
        let previous = read_profile(&path, DIALECT).unwrap();
        assert_eq!(
            previous.values["key:with-punctuation"],
            Value::String("a|b".into())
        );
        let error =
            save_preference(&path, DIALECT, "another", Some(&Value::Bool(true)), None).unwrap_err();
        assert!(error.contains("--migrate-profile"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), original);

        let converted = migrate_profile(original, DIALECT).unwrap();
        let current = parse_profile(&converted, DIALECT).unwrap();
        assert_eq!(current.values, previous.values);
        assert_eq!(current.executable, previous.executable);
        assert_eq!(
            current.values["unknown"],
            Value::Vector(vec![
                Value::String("alpha".into()),
                Value::Dict(vec![
                    ("name".into(), Value::String("42".into())),
                    ("empty".into(), Value::Dict(vec![])),
                    (
                        "flags".into(),
                        Value::Vector(vec![Value::Bool(true), Value::Null])
                    ),
                ]),
            ])
        );
        assert!(converted.starts_with(b"# before\r\nvar='\xff'\r\n"));
        assert!(converted.ends_with(b"}} # after block\r\necho finish"));
        for preserved in [
            "version: 2,",
            "# old unknown values\r\n",
            "# nested list\r\n",
            "# nested dictionary\r\n",
            "# empty dictionary\r\n",
            "'key:with-punctuation': 'a|b',",
        ] {
            assert!(
                converted
                    .windows(preserved.len())
                    .any(|window| window == preserved.as_bytes()),
                "{preserved}"
            );
        }
        assert_eq!(migrate_profile(&converted, DIALECT).unwrap(), converted);
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn explicit_legacy_version_disambiguates_unknown_version_colon_key() {
        for original in [
            b"config preferences {{ version 1 version: 99 }}\n".as_slice(),
            b"config preferences {{ version: 99 version 1 }}\n",
        ] {
            let previous = parse_profile(original, DIALECT).unwrap();
            assert_eq!(previous.values["version:"], Value::Number("99".into()));
            assert!(!previous.values.contains_key("version"));
            let migrated = migrate_profile(original, DIALECT).unwrap();
            assert_eq!(
                parse_profile(&migrated, DIALECT).unwrap().values,
                previous.values
            );
            let migrated = String::from_utf8(migrated).unwrap();
            assert!(migrated.contains("'version:': 99"));
            assert!(migrated.contains("version: 2"));
        }
    }

    #[test]
    fn supported_versions_take_precedence_over_other_decoded_version_fields() {
        let legacy = b"config preferences {{'x': version, 1 : val, version: 7}}\n";
        let previous = parse_profile(legacy, DIALECT).unwrap();
        assert_eq!(previous.values["x"], Value::String(":".into()));
        assert_eq!(previous.values[":"], Value::String("val".into()));
        assert_eq!(previous.values["version:"], Value::Number("7".into()));
        let migrated = migrate_profile(legacy, DIALECT).unwrap();
        assert_eq!(
            parse_profile(&migrated, DIALECT).unwrap().values,
            previous.values
        );

        let current = b"config preferences {{'x': version, 7 : val, version: 2}}\n";
        let profile = parse_profile(current, DIALECT).unwrap();
        assert_eq!(profile.values["x"], Value::String("version".into()));
        assert_eq!(profile.values["7"], Value::String("val".into()));
        assert_eq!(migrate_profile(current, DIALECT).unwrap(), current);

        for ambiguous in [
            b"config preferences {{'x': version, 1 : val, version: 2}}\n".as_slice(),
            b"config preferences {{'x': version, 3 : val, version: 7}}\n",
        ] {
            for error in [
                parse_profile(ambiguous, DIALECT).unwrap_err(),
                migrate_profile(ambiguous, DIALECT).unwrap_err(),
            ] {
                assert!(
                    error.contains("ambiguous preferences version fields"),
                    "{error}"
                );
                assert!(error.contains("quote ambiguous keys"), "{error}");
            }
        }
        for unsupported in [
            b"config preferences {{version 3}}\n".as_slice(),
            b"config preferences {{version: 3}}\n",
        ] {
            let error = parse_profile(unsupported, DIALECT).unwrap_err();
            assert!(error.contains("unsupported preferences version"), "{error}");
        }
    }

    #[test]
    fn unversioned_profiles_require_explicit_selection_only_when_ambiguous() {
        for key in ["my:key", "version:key", "version:2"] {
            let legacy = format!("config preferences {{{{ {key} value }}}}\n");
            let previous = parse_profile(legacy.as_bytes(), DIALECT).unwrap();
            assert_eq!(previous.values[key], Value::String("value".into()));
            let migrated = migrate_profile(legacy.as_bytes(), DIALECT).unwrap();
            assert_eq!(
                parse_profile(&migrated, DIALECT).unwrap().values,
                previous.values
            );
        }

        let source = b"config preferences {{ name: Alice }}\n";
        for error in [
            parse_profile(source, DIALECT).unwrap_err(),
            migrate_profile(source, DIALECT).unwrap_err(),
        ] {
            assert!(
                error.contains("ambiguous unversioned preferences dictionary"),
                "{error}"
            );
            assert!(error.contains("version 1 or version: 2"), "{error}");
        }
        let legacy = b"config preferences {{ version 1 name: Alice }}\n";
        let current = b"config preferences {{ version: 2, name: Alice }}\n";
        assert_eq!(
            parse_profile(legacy, DIALECT).unwrap().values["name:"],
            Value::String("Alice".into())
        );
        assert_eq!(
            parse_profile(current, DIALECT).unwrap().values["name"],
            Value::String("Alice".into())
        );

        let current_only = b"config preferences {{ 'name': Alice }}\n";
        let profile = parse_profile(current_only, DIALECT).unwrap();
        assert_eq!(profile.values["name"], Value::String("Alice".into()));
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        fs::write(&path, current_only).unwrap();
        save_preference(&path, DIALECT, "another", Some(&Value::Bool(true)), None).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("version: 2"));
    }

    #[test]
    fn migration_alone_accepts_old_executable_literals_and_legacy_else_scope() {
        let before = b"v={{name old}}\nfn old { echo {{x old}} |> get x }\n";
        let preferences = b"config preferences {{ version 1 history.private true }}\n";
        let after = b"fn later { x=words{get name $v}; echo $_x {{other ($v {{}})}} }\n";
        let source = [before.as_slice(), preferences, after].concat();
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            assert!(parse_profile(&source, dialect).is_err());
            let migrated = migrate_profile(&source, dialect).unwrap();
            assert!(migrated.starts_with(before));
            assert!(migrated.ends_with(after));
            assert!(parse_profile(&migrated, dialect).is_err());
            assert!(syntax::check_with_data(&migrated, dialect, true).is_err());
            for compound in [
                b"if (true)\nconfig preferences {{ version 1 history.private true }}\n".as_slice(),
                b"if (false) echo never\nelse\nconfig preferences {{ version 1 history.private true }}\n",
                b"config preferences {{ version 1 history.private true }} && echo extra\n",
                b"config preferences {{ version 1 history.private true }} >file\n",
                b"config preferences {{ version 1 history.private true }}\nconfig preferences {{ version 1 }}\n",
            ] {
                let source = [before.as_slice(), compound, after].concat();
                let error = migrate_profile(&source, dialect).unwrap_err();
                assert!(error.contains("profile declaration") || error.contains("duplicate config preferences"), "{dialect:?}: {error}");
            }
        }
    }

    #[test]
    fn unversioned_empty_dictionary_can_be_migrated_or_edited() {
        let old = b"config preferences {{# preserve\n}}\n";
        assert!(parse_profile(old, DIALECT).unwrap().values.is_empty());
        let migrated = migrate_profile(old, DIALECT).unwrap();
        assert_eq!(migrated, b"config preferences {{# preserve\nversion: 2}}\n");
        assert!(parse_profile(&migrated, DIALECT).unwrap().values.is_empty());
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        fs::write(&path, b"config preferences {{# colon : in a comment\n:}}\n").unwrap();
        let value = Value::Bool(true);
        save_preference(&path, DIALECT, "added", Some(&value), None).unwrap();
        assert_eq!(read_profile(&path, DIALECT).unwrap().values["added"], value);
        assert_eq!(
            fs::read(&path).unwrap(),
            b"config preferences {{# colon : in a comment\nversion: 2,\n    'added': true,\n}}\n"
        );
        save_preference(&path, DIALECT, "added", None, Some(&value)).unwrap();
        assert!(read_profile(&path, DIALECT).unwrap().values.is_empty());
    }

    #[test]
    fn delete_final_entry_without_a_trailing_comma_preserves_comments() {
        let directory = TestDirectory::new();
        let path = directory.0.join("rc");
        fs::write(
            &path,
            b"config preferences {{ version: 2, known: false, final: true # keep\n}}\n",
        )
        .unwrap();
        save_preference(&path, DIALECT, "final", None, Some(&Value::Bool(true))).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"config preferences {{ version: 2, known: false,   # keep\n}}\n"
        );
        assert_eq!(
            read_profile(&path, DIALECT).unwrap().values["known"],
            Value::Bool(false)
        );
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

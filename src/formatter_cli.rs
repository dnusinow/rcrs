use rcrs::core::Dialect;
use rcrs::core::source_format::{Formatted, format_source};
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Print,
    Check,
    Diff,
    Write,
}

pub(crate) fn run(
    args: &[OsString],
    dialect: Dialect,
    structured_data: bool,
) -> Result<i32, String> {
    let (mode, paths) = arguments(args)?;
    let mut stdout = io::stdout().lock();
    let mut status = 0;
    for path in paths {
        let result = format_input(path, mode, dialect, structured_data, &mut stdout);
        match result {
            Ok(changed) => status = status.max(i32::from(changed)),
            Err(error) => {
                eprintln!("rcrs: {}: {error}", path.to_string_lossy());
                status = 2;
            }
        }
    }
    stdout.flush().map_err(|error| format!("stdout: {error}"))?;
    Ok(status)
}

fn arguments(args: &[OsString]) -> Result<(Mode, &[OsString]), String> {
    let mut mode = Mode::Print;
    let mut paths = args;
    let mut literal_paths = false;
    while let [arg, rest @ ..] = paths {
        match arg.as_bytes() {
            b"--" => {
                literal_paths = true;
                paths = rest;
                break;
            }
            b"-" => break,
            flag @ (b"--check" | b"--diff" | b"--write") => {
                if mode != Mode::Print {
                    return Err("--format accepts only one output mode".into());
                }
                mode = match flag {
                    b"--check" => Mode::Check,
                    b"--diff" => Mode::Diff,
                    _ => Mode::Write,
                };
                paths = rest;
            }
            flag if flag.starts_with(b"-") => {
                return Err(format!("unknown --format option {}", arg.to_string_lossy()));
            }
            _ => break,
        }
    }
    if paths.is_empty() || (mode == Mode::Print && paths.len() != 1) {
        return Err(if mode == Mode::Print {
            "--format in print mode requires exactly one input".into()
        } else {
            "--format requires at least one input".into()
        });
    }
    if mode == Mode::Write && paths.iter().any(|path| path == "-") {
        return Err("--format --write requires file paths and cannot read from stdin".into());
    }
    if paths.len() > 1 && paths.iter().any(|path| path == "-") {
        return Err("--format requires a single input when reading from stdin".into());
    }
    if !literal_paths
        && let Some(flag) = paths
            .iter()
            .find(|arg| *arg != "-" && arg.as_bytes().starts_with(b"-"))
    {
        return Err(format!(
            "use -- before the input {}",
            flag.to_string_lossy()
        ));
    }
    Ok((mode, paths))
}

fn format_input(
    path: &OsStr,
    mode: Mode,
    dialect: Dialect,
    structured_data: bool,
    out: &mut impl Write,
) -> Result<bool, String> {
    if mode == Mode::Write {
        let path = Path::new(path);
        let (source, metadata) = read_write_target(path).map_err(|error| error.to_string())?;
        let formatted =
            format_source(&source, dialect, structured_data).map_err(|error| error.to_string())?;
        if formatted.bytes != source {
            replace_source(path, &metadata, &source, &formatted.bytes)
                .map_err(|error| error.to_string())?;
        }
        return Ok(false);
    }
    let source = if path == "-" {
        super::stdin_source()
    } else {
        fs::read(path)
    }
    .map_err(|error| error.to_string())?;
    let formatted =
        format_source(&source, dialect, structured_data).map_err(|error| error.to_string())?;
    let changed = formatted.bytes != source;
    match mode {
        Mode::Print => out.write_all(&formatted.bytes),
        Mode::Check if changed => out
            .write_all(path.as_bytes())
            .and_then(|()| out.write_all(b"\n")),
        Mode::Diff if changed => unified_diff(out, path.as_bytes(), &source, &formatted),
        Mode::Check | Mode::Diff => Ok(()),
        Mode::Write => unreachable!(),
    }
    .map_err(|error| format!("stdout: {error}"))?;
    Ok(changed && mode != Mode::Print)
}

fn read_write_target(path: &Path) -> io::Result<(Vec<u8>, Metadata)> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() {
        return Err(io::Error::other(
            "--write requires a regular file (symbolic links are refused)",
        ));
    }
    if before.nlink() != 1 {
        return Err(io::Error::other(
            "--write refuses files with multiple hard links",
        ));
    }

    // A raced replacement with a symlink or FIFO must neither redirect
    // the read nor block it before we can validate the opened file.
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    check_target(&before, &file.metadata()?)?;
    let mut source = Vec::new();
    file.read_to_end(&mut source)?;
    check_target(&before, &fs::symlink_metadata(path)?)?;
    Ok((source, before))
}

fn check_target(before: &Metadata, current: &Metadata) -> io::Result<()> {
    if current.is_file()
        && current.nlink() == 1
        && current.dev() == before.dev()
        && current.ino() == before.ino()
        && current.mode() == before.mode()
        && current.len() == before.len()
        && (current.mtime(), current.mtime_nsec()) == (before.mtime(), before.mtime_nsec())
        && (current.ctime(), current.ctime_nsec()) == (before.ctime(), before.ctime_nsec())
    {
        return Ok(());
    }
    Err(target_changed())
}

fn target_changed() -> io::Error {
    io::Error::other("file changed during formatting")
}

fn replace_source(path: &Path, before: &Metadata, source: &[u8], updated: &[u8]) -> io::Result<()> {
    let parent = path.parent().expect("a regular file has a parent");
    let mut attempt = 0;
    let (temporary, mut file) = loop {
        let temporary = parent.join(format!(".rcrs-format-{}-{attempt}", std::process::id()));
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
        file.set_permissions(before.permissions())?;
        file.sync_all()?;
        drop(file);

        check_target(before, &fs::symlink_metadata(path)?)?;
        let (current_bytes, current_metadata) = read_write_target(path)?;
        if current_bytes != source {
            return Err(target_changed());
        }
        check_target(before, &current_metadata)?;
        // Unix rename is atomic, but another writer can still change the
        // destination between the final check and replacement.
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

struct Change {
    old: Range<usize>,
    new: Range<usize>,
}

/// Complete lines in the unchanged spans between edits give the diff its
/// anchors, including when an edit inserted or removed line breaks.
fn line_changes(old: &[&[u8]], new: &[&[u8]], formatted: &Formatted) -> Vec<Change> {
    let old_offsets = line_offsets(old);
    let new_offsets = line_offsets(new);
    let mut changes = Vec::new();
    let mut old_byte = 0;
    let mut new_byte = 0;
    let mut old_start = 0;
    let mut new_start = 0;

    let spans = formatted
        .edits
        .iter()
        .map(|edit| (edit.range.start, edit.range.end, edit.replacement.len()));
    for (unchanged_end, edit_end, replacement_len) in
        spans.chain(std::iter::once((old_offsets[old.len()], 0, 0)))
    {
        let first_line = old_offsets.partition_point(|&offset| offset < old_byte);
        let past_last_line = old_offsets.partition_point(|&offset| offset <= unchanged_end);
        for old_line in first_line..past_last_line - 1 {
            let expected = new_byte + (old_offsets[old_line] - old_byte);
            let Ok(new_line) = new_offsets.binary_search(&expected) else {
                continue;
            };
            if new.get(new_line) != Some(&old[old_line]) {
                continue;
            }
            if old_start != old_line || new_start != new_line {
                changes.push(Change {
                    old: old_start..old_line,
                    new: new_start..new_line,
                });
            }
            old_start = old_line + 1;
            new_start = new_line + 1;
        }
        new_byte += unchanged_end - old_byte + replacement_len;
        old_byte = edit_end;
    }
    if old_start != old.len() || new_start != new.len() {
        changes.push(Change {
            old: old_start..old.len(),
            new: new_start..new.len(),
        });
    }
    changes
}

fn line_offsets(lines: &[&[u8]]) -> Vec<usize> {
    let mut offsets = vec![0];
    for line in lines {
        offsets.push(offsets.last().unwrap() + line.len());
    }
    offsets
}

fn unified_diff(
    out: &mut impl Write,
    path: &[u8],
    source: &[u8],
    formatted: &Formatted,
) -> io::Result<()> {
    const CONTEXT: usize = 3;
    let old: Vec<_> = source.split_inclusive(|&byte| byte == b'\n').collect();
    let new: Vec<_> = formatted
        .bytes
        .split_inclusive(|&byte| byte == b'\n')
        .collect();
    let changes = line_changes(&old, &new, formatted);
    for header in [b"--- ", b"+++ "] {
        out.write_all(header)?;
        write_diff_path(out, path)?;
        out.write_all(b"\n")?;
    }
    let mut remaining = changes.as_slice();
    while let Some(first) = remaining.first() {
        let mut count = 1;
        while count < remaining.len()
            && remaining[count].old.start - remaining[count - 1].old.end <= CONTEXT * 2
        {
            count += 1;
        }
        let (hunk, next) = remaining.split_at(count);
        remaining = next;
        let last = &hunk[count - 1];
        let before = first.old.start.min(CONTEXT);
        let after = (old.len() - last.old.end).min(CONTEXT);
        let old_range = first.old.start - before..last.old.end + after;
        let new_range = first.new.start - before..last.new.end + after;
        writeln!(
            out,
            "@@ -{} +{} @@",
            hunk_range(&old_range),
            hunk_range(&new_range),
        )?;
        let mut cursor = old_range.start;
        for change in hunk {
            write_lines(out, b' ', &old[cursor..change.old.start])?;
            write_lines(out, b'-', &old[change.old.clone()])?;
            write_lines(out, b'+', &new[change.new.clone()])?;
            cursor = change.old.end;
        }
        write_lines(out, b' ', &old[cursor..old_range.end])?;
    }
    Ok(())
}

// Use C-style patch pathname quoting for paths that cannot be written bare.
fn write_diff_path(out: &mut impl Write, path: &[u8]) -> io::Result<()> {
    if path
        .iter()
        .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'))
    {
        return out.write_all(path);
    }
    out.write_all(b"\"")?;
    for &byte in path {
        match byte {
            b'"' => out.write_all(b"\\\"")?,
            b'\\' => out.write_all(b"\\\\")?,
            b'\t' => out.write_all(b"\\t")?,
            b'\n' => out.write_all(b"\\n")?,
            b'\r' => out.write_all(b"\\r")?,
            b' '..=b'~' => out.write_all(&[byte])?,
            _ => write!(out, "\\{byte:03o}")?,
        }
    }
    out.write_all(b"\"")
}

fn hunk_range(range: &Range<usize>) -> String {
    match range.len() {
        0 => format!("{},0", range.start),
        1 => (range.start + 1).to_string(),
        count => format!("{},{count}", range.start + 1),
    }
}

fn write_lines(out: &mut impl Write, prefix: u8, lines: &[&[u8]]) -> io::Result<()> {
    for line in lines {
        out.write_all(&[prefix])?;
        out.write_all(line)?;
        if !line.ends_with(b"\n") {
            out.write_all(b"\n\\ No newline at end of file\n")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_destinations_survive_and_discard_staged_output() {
        let dir = std::env::temp_dir().join(format!("rcrs-format-writer-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("source");
        let replacement = dir.join("replacement");
        let original = b"echo   original
";
        for replace_inode in [false, true] {
            fs::write(&path, original).unwrap();
            let (source, metadata) = read_write_target(&path).unwrap();
            let intervening_bytes = if replace_inode {
                // Preserve bytes and mode, so detection depends on the identity.
                fs::write(&replacement, original).unwrap();
                fs::set_permissions(&replacement, metadata.permissions()).unwrap();
                fs::rename(&replacement, &path).unwrap();
                original.as_slice()
            } else {
                let edited = b"echo intervening edit
";
                fs::write(&path, edited).unwrap();
                edited.as_slice()
            };

            let error = replace_source(
                &path,
                &metadata,
                &source,
                b"echo original
",
            )
            .unwrap_err();
            assert_eq!(error.to_string(), "file changed during formatting");
            assert_eq!(fs::read(&path).unwrap(), intervening_bytes);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

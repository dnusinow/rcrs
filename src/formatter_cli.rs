use rcrs::core::Dialect;
use rcrs::core::source_format::{Formatted, format_source};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Print,
    Check,
    Diff,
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
            b"--check" | b"--diff" => {
                if mode != Mode::Print {
                    return Err("--format accepts only one output mode".into());
                }
                mode = if arg == "--check" {
                    Mode::Check
                } else {
                    Mode::Diff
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
    }
    .map_err(|error| format!("stdout: {error}"))?;
    Ok(changed && mode != Mode::Print)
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

use rcrs::core::Shell;
use std::ffi::{CStr, CString, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

struct DraftDirectory(PathBuf);

impl DraftDirectory {
    fn new() -> io::Result<Self> {
        let template = std::env::temp_dir().join("rcrs-editor.XXXXXX");
        let mut bytes = CString::new(template.as_os_str().as_bytes())
            .map_err(io::Error::other)?
            .into_bytes_with_nul();
        // mkdtemp modifies the writable template in place and creates a private directory.
        let directory = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
        if directory.is_null() {
            return Err(io::Error::last_os_error());
        }
        // The returned pointer is the original, NUL-terminated template buffer.
        let path = unsafe { CStr::from_ptr(directory) }.to_bytes().to_owned();
        Ok(Self(OsString::from_vec(path).into()))
    }
}

impl Drop for DraftDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn edit(shell: &mut Shell, source: &str, cursor: usize) -> io::Result<String> {
    let directory = DraftDirectory::new()?;
    let path = directory.0.join("draft.rc");
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?
        .write_all(source.as_bytes())?;
    let before = &source[..cursor];
    let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    edit_file(shell, &path, line, column)?;
    fs::read_to_string(path)
}

pub(super) fn editor_command(shell: &Shell) -> Vec<OsString> {
    [b"VISUAL".as_slice(), b"EDITOR"]
        .into_iter()
        .filter_map(|name| shell.variable(name))
        .find(|words| words.first().is_some_and(|word| !word.is_empty()))
        .unwrap_or_else(|| vec!["vi".into()])
}

pub(super) fn edit_file(
    shell: &mut Shell,
    path: &Path,
    line: usize,
    column: usize,
) -> io::Result<()> {
    let mut words = editor_command(shell);
    let executable = shell
        .command_paths(words[0].as_bytes())
        .next()
        .ok_or_else(|| io::Error::other(format!("editor {:?} not found", words[0])))?
        .into_os_string();
    words[0] = executable;

    let line = line.to_string();
    let column = column.to_string();
    let mut has_file = false;
    for arg in &mut words[1..] {
        let mut rest = arg.as_bytes();
        let mut expanded = Vec::new();
        while !rest.is_empty() {
            if let Some(tail) = rest.strip_prefix(b"{file}") {
                has_file = true;
                expanded.extend(path.as_os_str().as_bytes());
                rest = tail;
            } else if let Some(tail) = rest.strip_prefix(b"{line}") {
                expanded.extend(line.as_bytes());
                rest = tail;
            } else if let Some(tail) = rest.strip_prefix(b"{column}") {
                expanded.extend(column.as_bytes());
                rest = tail;
            } else {
                expanded.push(rest[0]);
                rest = &rest[1..];
            }
        }
        *arg = OsString::from_vec(expanded);
    }
    if !has_file {
        words.push(path.as_os_str().to_owned());
    }
    match shell
        .run_foreground_utility(&words)
        .map_err(io::Error::other)?
    {
        0 => Ok(()),
        status => Err(io::Error::other(format!(
            "external editor exited with status {status}"
        ))),
    }
}

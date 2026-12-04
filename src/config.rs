use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const STARTER: &str =
    "+# rcrs reads this file as rc code when an interactive terminal session starts.
# Uncomment a line to enable it.

# Classic prompt (the default prompt is workbench).
# theme use rc

# Vi editing (the default keymap is emacs).
# rcrs_keymap=vi
# bind chord vi-insert 'k j' editor vi-normal

# Define shortcuts as rc functions. $* passes along the arguments.
# fn ll { ls -lah $* }
";

pub(crate) fn path() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|dir| dir.join("rcrs/rc"))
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

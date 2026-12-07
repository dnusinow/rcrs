use super::{Bytes, Shell};
use crate::core::{Dialect, Error, format};
use std::env;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub(super) struct DirectoryTrail {
    entries: Vec<PathBuf>,
    position: usize,
}

impl DirectoryTrail {
    fn record(&mut self, current: PathBuf) {
        if self.entries[self.position] != current {
            self.entries.truncate(self.position + 1);
            self.entries.push(current);
            self.position = self.entries.len() - 1;
        }
    }

    fn navigate(&mut self, older: bool) -> bool {
        let step = if older { -1 } else { 1 };
        let mut position = self.position;
        while let Some(next) = position.checked_add_signed(step)
            && let Some(path) = self.entries.get(next)
        {
            if env::set_current_dir(path).is_ok() {
                self.position = next;
                return true;
            }
            position = next;
        }
        false
    }
}

impl Shell {
    pub fn enable_directory_trail(&mut self) {
        if self.structured_data()
            && let Ok(current) = env::current_dir()
        {
            self.directory_trail = Some(DirectoryTrail {
                entries: vec![current],
                position: 0,
            });
        }
    }

    /// Run `rcrs_chpwd NEW` when the working directory differs from the last
    /// prompt, and once at the first prompt. The command status is preserved.
    pub fn run_directory_hook(&mut self) -> Result<(), Error> {
        let Ok(current) = env::current_dir() else {
            return Ok(());
        };
        if !self.structured_data() || self.hook_directory.as_ref() == Some(&current) {
            return Ok(());
        }
        self.hook_directory = Some(current.clone());
        let status = self.status;
        let words = self.variable(b"status").unwrap_or_default();
        let result = self.run_function(b"rcrs_chpwd", &[current.into_os_string()]);
        self.restore_status(status, words);
        // A hook that changes directory does not trigger itself again.
        self.hook_directory = env::current_dir().ok();
        result.map(|_| ())
    }

    /// A lone word names a directory and no command, with `rcrs_autocd=1` in a
    /// terminal session of default rcrs.
    pub(super) fn autocd_directory(&self, command: &[u8]) -> bool {
        self.jobs.is_some()
            && self.structured_data()
            && self
                .lookup(b"rcrs_autocd")
                .is_some_and(|value| value == [b"1"])
            && Path::new(OsStr::from_bytes(command)).is_dir()
            && !self.paths(command).iter().any(|path| {
                use std::os::unix::fs::PermissionsExt;
                path.metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    }

    pub fn navigate_directory_trail(&mut self, older: bool) -> bool {
        self.directory_trail
            .as_mut()
            .is_some_and(|trail| trail.navigate(older))
    }

    pub(super) fn cd(&mut self, args: &[Bytes]) -> Result<(), Error> {
        if args.len() > 1 {
            return Err(Error::eval("too many arguments to cd"));
        }
        let target = args
            .first()
            .cloned()
            .or_else(|| self.lookup(b"home")?.into_iter().next())
            .unwrap_or_default();
        let path = Path::new(OsStr::from_bytes(&target));
        let success = self.change_using_cdpath(path, true);
        if !success {
            eprintln!("couldn't cd to {}", path.display());
        }
        self.set_status(i32::from(!success));
        Ok(())
    }

    fn change_using_cdpath(&mut self, target: &Path, report_search_match: bool) -> bool {
        let bytes = target.as_os_str().as_bytes();
        let search =
            if target.is_absolute() || bytes.starts_with(b"./") || bytes.starts_with(b"../") {
                vec![Vec::new()]
            } else {
                self.lookup(b"cdpath").unwrap_or_else(|| vec![Vec::new()])
            };
        for dir in search {
            let full = Path::new(OsStr::from_bytes(&dir)).join(target);
            if self.change_directory(&full).is_ok() {
                if report_search_match && !dir.is_empty() && dir != b"." {
                    if self.dialect == Dialect::Plan9Port {
                        eprintln!("{}", full.display());
                    } else {
                        println!("{}", full.display());
                    }
                }
                return true;
            }
        }
        false
    }

    pub fn change_directory(&mut self, directory: &Path) -> io::Result<()> {
        env::set_current_dir(directory)?;
        if let Some(trail) = &mut self.directory_trail
            && let Ok(current) = env::current_dir()
        {
            trail.record(current);
        }
        Ok(())
    }

    pub(super) fn directory_stack_command(
        &mut self,
        name: &[u8],
        args: &[Bytes],
    ) -> Result<(), Error> {
        let result = match (name, args) {
            (b"pushd", [dir]) => self.push_directory(Path::new(OsStr::from_bytes(dir))),
            (b"pushd", []) => self.back_to_saved_directory(true),
            (b"popd", []) => self.back_to_saved_directory(false),
            (b"dirs", []) => self.print_directory_stack(),
            (b"pushd", _) => return Err(Error::eval("usage: pushd [DIRECTORY]")),
            (b"popd", _) => return Err(Error::eval("usage: popd")),
            (b"dirs", _) => return Err(Error::eval("usage: dirs")),
            _ => unreachable!(),
        };
        if let Err(error) = &result {
            eprintln!("{}: {error}", String::from_utf8_lossy(name));
        }
        self.set_status(i32::from(result.is_err()));
        Ok(())
    }

    fn push_directory(&mut self, directory: &Path) -> io::Result<()> {
        let previous = env::current_dir()?;
        if !self.change_using_cdpath(directory, false) {
            return Err(io::Error::other(format!(
                "couldn't change to {}",
                directory.display()
            )));
        }
        self.directory_stack.push(previous);
        Ok(())
    }

    fn back_to_saved_directory(&mut self, swap: bool) -> io::Result<()> {
        let directory = self
            .directory_stack
            .last()
            .cloned()
            .ok_or_else(|| io::Error::other("directory stack is empty"))?;
        let previous = swap.then(env::current_dir).transpose()?;
        self.change_directory(&directory).map_err(|error| {
            io::Error::other(format!(
                "couldn't change to {} ({error})",
                directory.display()
            ))
        })?;
        self.directory_stack.pop();
        self.directory_stack.extend(previous);
        Ok(())
    }

    fn print_directory_stack(&self) -> io::Result<()> {
        let current = env::current_dir()?;
        let mut output = io::stdout().lock();
        for path in std::iter::once(&current).chain(self.directory_stack.iter().rev()) {
            output.write_all(&format::quote_word(path.as_os_str().as_bytes()))?;
            output.write_all(b"\n")?;
        }
        output.flush()
    }
}

use rcrs::core::Argument;
use rcrs::data::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::fd::RawFd;

#[derive(Default)]
pub(crate) struct WatchRegistry {
    fds: BTreeMap<RawFd, Vec<OsString>>,
    job_callback: Option<Vec<OsString>>,
    redraw_requested: bool,
}

impl WatchRegistry {
    pub fn add(&mut self, fd: RawFd, command: Vec<OsString>) -> Result<(), String> {
        if fd < 3 {
            return Err(format!(
                "refusing to watch standard descriptor {fd} (must be >= 3)"
            ));
        }
        if command.is_empty() {
            return Err("usage: editor watch add FD CALLBACK [ARG ...]".into());
        }
        // Validate the descriptor is open and mark FD_CLOEXEC so forked child
        // commands never inherit shell watcher channels.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 {
            let error = std::io::Error::last_os_error();
            return Err(format!("descriptor {fd} is not open: {error}"));
        }
        if (flags & libc::FD_CLOEXEC) == 0
            && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
        {
            let error = std::io::Error::last_os_error();
            return Err(format!(
                "failed to set FD_CLOEXEC on descriptor {fd}: {error}"
            ));
        }
        self.fds.insert(fd, command);
        Ok(())
    }

    pub fn remove(&mut self, fd: RawFd) {
        self.fds.remove(&fd);
    }

    pub fn fds(&self) -> Vec<RawFd> {
        self.fds.keys().copied().collect()
    }

    pub fn callback_for(&self, fd: RawFd) -> Option<Vec<OsString>> {
        self.fds.get(&fd).cloned()
    }

    pub fn take_callback_for(&mut self, fd: RawFd) -> Option<Vec<OsString>> {
        self.fds.remove(&fd)
    }

    pub fn set_job_callback(&mut self, command: Option<Vec<OsString>>) {
        self.job_callback = command;
    }

    pub fn job_callback(&self) -> Option<Vec<OsString>> {
        self.job_callback.clone()
    }

    pub fn request_redraw(&mut self) {
        self.redraw_requested = true;
    }

    pub fn take_redraw_request(&mut self) -> bool {
        std::mem::take(&mut self.redraw_requested)
    }

    pub fn list_value(&self) -> Value {
        Value::Vector(
            self.fds
                .iter()
                .map(|(&fd, command)| {
                    Value::Dict(vec![
                        ("fd".into(), Value::Number(fd.to_string())),
                        ("command".into(), words_to_value(command)),
                    ])
                })
                .collect(),
        )
    }

    pub fn job_value(&self) -> Value {
        match &self.job_callback {
            Some(command) => Value::Dict(vec![("command".into(), words_to_value(command))]),
            None => Value::Null,
        }
    }
}

fn words_to_value(words: &[OsString]) -> Value {
    use std::os::unix::ffi::OsStrExt;
    Value::Vector(
        words
            .iter()
            .map(|word| {
                word.to_str().map_or_else(
                    || Value::Bytes(word.as_bytes().to_vec()),
                    |text| Value::String(text.into()),
                )
            })
            .collect(),
    )
}

pub(crate) fn parse_fd(arg: &Argument) -> Result<RawFd, String> {
    let text = match arg {
        Argument::Word(word) => word.to_str().ok_or("expected integer file descriptor")?,
        Argument::Value(Value::Number(text) | Value::String(text)) => text.as_str(),
        Argument::Value(_) => return Err("expected integer file descriptor".into()),
    };
    text.parse::<RawFd>()
        .map_err(|_| format!("invalid file descriptor {text:?}"))
}

pub(crate) fn args_to_words(args: &[Argument]) -> Result<Vec<OsString>, String> {
    args.iter()
        .map(|arg| match arg {
            Argument::Word(word) => Ok(word.clone()),
            Argument::Value(Value::String(text) | Value::Number(text)) => Ok(OsString::from(text)),
            Argument::Value(_) => Err("watch callback arguments must be strings".into()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn add_validates_fd_and_sets_cloexec() {
        let mut registry = WatchRegistry::default();
        assert!(registry.add(0, vec!["cb".into()]).is_err());
        assert!(registry.add(2, vec!["cb".into()]).is_err());
        assert!(registry.add(9999, vec!["cb".into()]).is_err());

        let (read_fd, _write_fd) = rcrs::unix::pipe_cloexec().unwrap();
        let fd = read_fd.as_raw_fd();
        // Clear FD_CLOEXEC first to verify add() re-enables it.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert!(flags >= 0);
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) },
            0
        );

        registry
            .add(fd, vec!["on_msg".into(), "tag".into()])
            .unwrap();
        let after = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_ne!(after & libc::FD_CLOEXEC, 0, "FD_CLOEXEC must be set");
        assert_eq!(registry.fds(), vec![fd]);
        registry.remove(fd);
        assert!(registry.fds().is_empty());
    }
}

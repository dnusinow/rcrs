//! Bounded interactive command history with an optional on-disk journal.

mod zsh;

use std::collections::{HashSet, VecDeque};
use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const LEGACY_MAGIC: &[u8; 9] = b"RCRSHIST\x01";
const MAGIC: &[u8; 9] = b"RCRSHIST\x02";
const HEADER_LEN: usize = 12;
const MAX_SOURCE: usize = 16 * 1024 * 1024;
const MAX_DIRECTORY: usize = 64 * 1024;
const DEFAULT_CAPACITY: usize = 1000;

#[derive(Debug, Clone)]
pub struct HistoryConfig {
    pub path: Option<PathBuf>,
    pub capacity: usize,
}

impl HistoryConfig {
    pub fn from_env() -> Self {
        let state_root = env::var_os("XDG_STATE_HOME")
            .filter(|path| !path.is_empty() && Path::new(path).is_absolute())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|home| !home.is_empty())
                    .map(|home| PathBuf::from(home).join(".local/state"))
            });
        let capacity = env::var("RCRS_HISTORY_SIZE")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_CAPACITY);
        let persistence = env::var_os("RCRS_HISTORY_PERSIST").is_none_or(|value| value != "0");
        Self {
            path: state_root
                .filter(|_| persistence)
                .map(|root| root.join("rcrs/history")),
            capacity,
        }
    }
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub source: Vec<u8>,
    pub timestamp: i64,
    pub directory: Option<PathBuf>,
}

pub struct History {
    config: HistoryConfig,
    entries: Vec<Entry>,
    private: bool,
}

impl History {
    pub fn new(config: HistoryConfig) -> Self {
        Self {
            config,
            entries: Vec::new(),
            private: false,
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        let Some(path) = &self.config.path else {
            return Ok(());
        };
        match load(path, self.config.capacity) {
            Ok(Some(entries)) => self.entries = entries,
            Ok(None) => {}
            Err(error) => {
                self.config.path = None;
                return Err(error);
            }
        }
        Ok(())
    }

    /// Call only after the parser accepts the complete submitted command.
    pub fn record(&mut self, source: &[u8]) -> io::Result<()> {
        self.record_in(source, None)
    }

    /// Record the working directory at submission, before evaluation can change it.
    pub fn record_in(&mut self, source: &[u8], directory: Option<&Path>) -> io::Result<()> {
        if self.private || self.config.capacity == 0 || source.iter().all(u8::is_ascii_whitespace) {
            return Ok(());
        }
        let entry = Entry {
            source: source.to_vec(),
            directory: directory
                .filter(|path| path.as_os_str().as_bytes().len() <= MAX_DIRECTORY)
                .map(Path::to_owned),
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|duration| duration.as_secs().try_into().ok())
                .unwrap_or(0),
        };
        if let Some(path) = &self.config.path {
            match append(path, self.config.capacity, &entry) {
                Ok(entries) => {
                    self.entries = entries;
                    return Ok(());
                }
                Err(error) => {
                    self.config.path = None;
                    self.push(entry);
                    return Err(error);
                }
            }
        }
        self.push(entry);
        Ok(())
    }

    pub fn suggestion(&self, prefix: &str, directory: Option<&Path>) -> Option<&str> {
        if prefix.trim().is_empty() {
            return None;
        }
        fn suffix<'a>(entry: &'a Entry, prefix: &str) -> Option<&'a str> {
            let tail = entry.source.strip_prefix(prefix.as_bytes())?;
            std::str::from_utf8(tail)
                .ok()
                .filter(|tail| !tail.is_empty())
        }
        directory
            .and_then(|directory| {
                self.entries
                    .iter()
                    .rev()
                    .filter(|entry| entry.directory.as_deref() == Some(directory))
                    .find_map(|entry| suffix(entry, prefix))
            })
            .or_else(|| {
                self.entries
                    .iter()
                    .rev()
                    .find_map(|entry| suffix(entry, prefix))
            })
    }

    /// Add a Zsh history file before existing entries, within the retention limit.
    pub fn import_zsh(&mut self, source: &Path) -> io::Result<usize> {
        let path = self.config.path.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "history persistence is disabled",
            )
        })?;
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(source)?;
        let input_metadata = input.metadata()?;
        if !input_metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a Zsh history file",
            ));
        }
        let incoming = zsh::read(BufReader::new(input), self.config.capacity)?;
        if incoming.is_empty() {
            return Ok(0);
        }
        let (_lock, file) = open_history(path)?;
        let metadata = file.metadata()?;
        if metadata.dev() == input_metadata.dev() && metadata.ino() == input_metadata.ino() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "source is the rcrs history file",
            ));
        }
        let mut log = read_log(file, self.config.capacity)?;
        let available = self.config.capacity - log.entries.len();
        let mut seen: HashSet<_> = log
            .entries
            .iter()
            .map(|entry| (entry.timestamp, entry.source.as_slice()))
            .collect();
        let new_entries: Vec<_> = incoming
            .iter()
            .rev()
            .filter(|entry| seen.insert((entry.timestamp, entry.source.as_slice())))
            .take(available)
            .cloned()
            .collect();
        let count = new_entries.len();
        if count > 0 {
            for entry in new_entries {
                log.entries.push_front(entry);
            }
            replace(path, &log.entries)?;
        }
        self.entries = log.entries.into();
        Ok(count)
    }

    fn push(&mut self, entry: Entry) {
        if self.entries.len() == self.config.capacity {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }
}

/// Lock a stable inode, separate from the file replaced during compaction.
fn lock(path: &Path, operation: libc::c_int) -> io::Result<File> {
    let mut name: OsString = path.as_os_str().into();
    name.push(".lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(name)?;
    loop {
        // The open file owns the descriptor and releases its lock when dropped.
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
            return Ok(file);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn load(path: &Path, capacity: usize) -> io::Result<Option<Vec<Entry>>> {
    match path.symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let _lock = lock(path, libc::LOCK_SH)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    Ok(Some(read_log(file, capacity)?.entries.into()))
}

struct Log {
    entries: VecDeque<Entry>,
    count: usize,
    valid_end: u64,
    legacy: bool,
}

fn read_log(file: impl Read, capacity: usize) -> io::Result<Log> {
    let mut reader = BufReader::new(file);
    let mut prefix = Vec::new();
    (&mut reader)
        .take(MAGIC.len() as u64)
        .read_to_end(&mut prefix)?;
    if !MAGIC.starts_with(&prefix) && !LEGACY_MAGIC.starts_with(&prefix) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported history format",
        ));
    }
    let mut log = Log {
        entries: VecDeque::new(),
        count: 0,
        valid_end: 0,
        legacy: prefix == LEGACY_MAGIC,
    };
    if prefix.len() < MAGIC.len() {
        return Ok(log);
    }
    log.valid_end = MAGIC.len() as u64;

    while let Some((entry, encoded_len)) = read_frame(&mut reader, log.legacy)? {
        log.count += 1;
        log.valid_end += encoded_len as u64;
        if capacity > 0 {
            if log.entries.len() == capacity {
                log.entries.pop_front();
            }
            log.entries.push_back(entry);
        }
    }
    Ok(log)
}

fn read_frame(reader: &mut impl Read, legacy: bool) -> io::Result<Option<(Entry, usize)>> {
    let mut header = [0; HEADER_LEN];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let timestamp = i64::from_le_bytes(header[..8].try_into().unwrap());
    let length = u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
    let mut directory_length = [0; 4];
    if !legacy {
        match reader.read_exact(&mut directory_length) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    let directory_length = u32::from_le_bytes(directory_length) as usize;
    if length > MAX_SOURCE || directory_length > MAX_DIRECTORY {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized history record",
        ));
    }
    let mut source = vec![0; length];
    let mut directory = vec![0; directory_length];
    match reader
        .read_exact(&mut source)
        .and_then(|()| reader.read_exact(&mut directory))
    {
        Ok(()) => Ok(Some((
            Entry {
                source,
                timestamp,
                directory: (!directory.is_empty())
                    .then(|| PathBuf::from(OsString::from_vec(directory))),
            },
            HEADER_LEN + usize::from(!legacy) * 4 + length + directory_length,
        ))),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_frame(mut output: impl Write, entry: &Entry) -> io::Result<()> {
    let directory = entry
        .directory
        .as_deref()
        .map_or(&[][..], |path| path.as_os_str().as_bytes());
    output.write_all(&entry.timestamp.to_le_bytes())?;
    output.write_all(&(entry.source.len() as u32).to_le_bytes())?;
    output.write_all(&(directory.len() as u32).to_le_bytes())?;
    output.write_all(&entry.source)?;
    output.write_all(directory)
}

fn open_history(path: &Path) -> io::Result<(File, File)> {
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let lock = lock(path, libc::LOCK_EX)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok((lock, file))
}

fn append(path: &Path, capacity: usize, entry: &Entry) -> io::Result<Vec<Entry>> {
    if entry.source.len() > MAX_SOURCE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "oversized history record",
        ));
    }
    let (_lock, mut file) = open_history(path)?;
    let mut log = read_log(&file, capacity.saturating_sub(1))?;
    log.entries.push_back(entry.clone());
    if log.legacy || log.count >= capacity.saturating_add((capacity / 10).max(1)) {
        replace(path, &log.entries)?;
    } else {
        file.set_len(log.valid_end)?;
        file.seek(SeekFrom::Start(log.valid_end))?;
        if log.valid_end == 0 {
            file.write_all(MAGIC)?;
        }
        write_frame(&mut file, entry)?;
        file.sync_data()?;
    }
    Ok(log.entries.into())
}

fn replace(path: &Path, entries: &VecDeque<Entry>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temporary, mut file) = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".tmp-{}-{sequence}", std::process::id()));
        let temporary = PathBuf::from(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(MAGIC)?;
        for entry in entries {
            write_frame(&mut file, entry)?;
        }
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

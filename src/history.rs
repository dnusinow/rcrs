//! Bounded interactive command history with an optional on-disk journal.

mod zsh;

use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const LEGACY_MAGIC: &[u8; 9] = b"RCRSHIST\x01";
const MAGIC: &[u8; 9] = b"RCRSHIST\x02";
const HEADER_LEN: usize = 12;
const MAX_SOURCE: usize = 16 * 1024 * 1024;
const MAX_DIRECTORY: usize = 64 * 1024;
pub const DEFAULT_CAPACITY: usize = 1000;

#[derive(Debug, Clone)]
pub struct HistoryConfig {
    pub path: Option<PathBuf>,
    pub capacity: usize,
}

impl HistoryConfig {
    pub fn journal_path() -> Option<PathBuf> {
        env::var_os("XDG_STATE_HOME")
            .filter(|path| !path.is_empty() && Path::new(path).is_absolute())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|home| !home.is_empty())
                    .map(|home| PathBuf::from(home).join(".local/state"))
            })
            .map(|root| root.join("rcrs/history"))
    }

    pub fn from_env() -> Self {
        let capacity = env::var("RCRS_HISTORY_SIZE")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_CAPACITY);
        let persistence = env::var_os("RCRS_HISTORY_PERSIST").is_none_or(|value| value != "0");
        Self {
            path: Self::journal_path().filter(|_| persistence),
            capacity,
        }
    }

    pub fn startup_retention() -> usize {
        env::var("RCRS_HISTORY_RETENTION")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or_else(|| {
                let capacity = Self::from_env().capacity;
                if capacity == 0 {
                    DEFAULT_CAPACITY
                } else {
                    capacity
                }
            })
    }
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    pub source: Vec<u8>,
    pub timestamp: i64,
    pub directory: Option<PathBuf>,
}

struct MemoryEntry {
    entry: Entry,
    // Remember the durable entry seen just before recording locally. This
    // keeps later journal appends ordered after a memory-only command even
    // when their timestamps have the same second.
    anchor: Option<Arc<Entry>>,
    anchored: bool,
}

pub struct History {
    config: HistoryConfig,
    requested_path: Option<PathBuf>,
    retention: usize,
    entries: Vec<Entry>,
    visible_local: Vec<bool>,
    memory_entries: Vec<MemoryEntry>,
    last_disk: Option<Arc<Entry>>,
    disk_known: bool,
    storage_error: Option<String>,
    private: bool,
}

impl History {
    pub fn new(config: HistoryConfig) -> Self {
        let requested_path = config.path.clone();
        let retention = config.capacity;
        Self {
            config,
            requested_path,
            retention,
            entries: Vec::new(),
            visible_local: Vec::new(),
            memory_entries: Vec::new(),
            last_disk: None,
            disk_known: false,
            storage_error: None,
            private: false,
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    pub fn storage_error(&self) -> Option<&str> {
        self.storage_error.as_deref()
    }

    pub fn retry_persistence(&mut self) {
        if self.storage_error.is_some() {
            self.requested_path = None;
        }
    }

    /// Reconfigure the visible window and journal independently. Disabling
    /// persistence retains the current window. Re-enabling never uploads
    /// commands recorded while the journal was inactive.
    pub fn configure(
        &mut self,
        capacity: usize,
        retention: usize,
        path: Option<PathBuf>,
    ) -> io::Result<()> {
        if retention == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "journal retention must be positive",
            ));
        }
        let resize = self.config.capacity != capacity;
        self.config.capacity = capacity;
        self.retention = retention;
        let switch = self.requested_path != path;
        if switch {
            self.requested_path = path.clone();
            self.config.path = path;
            self.storage_error = None;
        }
        self.trim();
        if switch && let Some(path) = &self.config.path {
            // Validate access when the user explicitly enables the journal.
            let result = open_history(path).and_then(|(_lock, file)| read_log(file, capacity));
            match result {
                Ok(log) => self.merge_disk(log.entries.into()),
                Err(error) => return Err(self.fail_storage(error)),
            }
        } else if resize {
            self.refresh()?;
        }
        Ok(())
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        let Some(path) = &self.config.path else {
            return Ok(());
        };
        match load(path, self.config.capacity) {
            Ok(Some(entries)) => self.merge_disk(entries),
            Ok(None) => {
                if self.last_disk.is_none() {
                    self.disk_known = true;
                }
            }
            Err(error) => {
                return Err(self.fail_storage(error));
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
        self.record_with_compaction(source, directory, true)
    }

    /// When the shared retention policy cannot be established, still record
    /// the command but defer compaction until a later, authoritative write.
    pub fn record_with_compaction(
        &mut self,
        source: &[u8],
        directory: Option<&Path>,
        compact: bool,
    ) -> io::Result<()> {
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
            match append(path, self.config.capacity, self.retention, &entry, compact) {
                Ok(entries) => {
                    self.merge_disk(entries);
                    return Ok(());
                }
                Err(error) => {
                    self.push_local(entry);
                    return Err(self.fail_storage(error));
                }
            }
        }
        self.push_local(entry);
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
        let incoming = zsh::read(BufReader::new(input), self.retention)?;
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
        let mut log = read_log(file, self.retention)?;
        let available = self.retention - log.entries.len();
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
        self.merge_disk(log.entries.into());
        Ok(count)
    }

    fn fail_storage(&mut self, error: io::Error) -> io::Error {
        self.config.path = None;
        self.storage_error = Some(error.to_string());
        error
    }

    fn push_local(&mut self, entry: Entry) {
        self.memory_entries.push(MemoryEntry {
            entry: entry.clone(),
            anchor: self.last_disk.clone(),
            anchored: self.disk_known,
        });
        self.entries.push(entry);
        self.visible_local.push(true);
        self.trim();
    }

    fn trim(&mut self) {
        let dropped = self.entries.len().saturating_sub(self.config.capacity);
        let local = self.visible_local[..dropped]
            .iter()
            .filter(|local| **local)
            .count();
        self.entries.drain(..dropped);
        self.visible_local.drain(..dropped);
        self.memory_entries.drain(..local);
    }

    fn merge_disk(&mut self, disk: Vec<Entry>) {
        self.last_disk = disk.last().cloned().map(Arc::new);
        self.disk_known = true;
        if self.memory_entries.is_empty() {
            self.visible_local = vec![false; disk.len()];
            self.entries = disk;
            self.trim();
            return;
        }
        let positions: HashMap<_, _> = disk
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry, index + 1))
            .collect();
        let mut insertions = vec![Vec::new(); disk.len() + 1];
        let mut previous = 0;
        let mut anchors = HashMap::<usize, Arc<Entry>>::new();
        for local in &mut self.memory_entries {
            let known_position = match (&local.anchor, local.anchored) {
                (Some(anchor), _) => positions.get(anchor.as_ref()).copied(),
                (None, true) => Some(0),
                (None, false) => None,
            };
            let position = known_position
                .unwrap_or_else(|| {
                    disk.iter()
                        .rposition(|entry| {
                            entry.timestamp < local.entry.timestamp
                                || (!local.anchored && entry.timestamp == local.entry.timestamp)
                        })
                        .map_or(0, |index| index + 1)
                })
                .max(previous);
            if known_position != Some(position) {
                local.anchor = position.checked_sub(1).map(|index| {
                    Arc::clone(
                        anchors
                            .entry(index)
                            .or_insert_with(|| Arc::new(disk[index].clone())),
                    )
                });
                local.anchored = true;
            }
            insertions[position].push(local.entry.clone());
            previous = position;
        }
        self.entries.clear();
        self.visible_local.clear();
        for (index, locals) in insertions.into_iter().enumerate() {
            self.visible_local
                .extend(std::iter::repeat_n(true, locals.len()));
            self.entries.extend(locals);
            if let Some(entry) = disk.get(index) {
                self.entries.push(entry.clone());
                self.visible_local.push(false);
            }
        }
        self.trim();
    }
}

fn validate_journal_file(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected an owned regular history file with one link",
        ));
    }
    Ok(())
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
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(name)?;
    validate_journal_file(&file)?;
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
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    validate_journal_file(&file)?;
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
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    validate_journal_file(&file)?;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok((lock, file))
}

fn append(
    path: &Path,
    capacity: usize,
    retention: usize,
    entry: &Entry,
    compact: bool,
) -> io::Result<Vec<Entry>> {
    if entry.source.len() > MAX_SOURCE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "oversized history record",
        ));
    }
    let (_lock, mut file) = open_history(path)?;
    // An ordinary append only needs the visible window. Load the larger
    // retention window under the same journal lock when compaction is due.
    let visible = capacity.saturating_sub(1);
    let mut log = read_log(&file, visible)?;
    let rewrite =
        log.legacy || compact && log.count >= retention.saturating_add((retention / 10).max(1));
    let rewrite_capacity = if compact {
        retention.saturating_sub(1)
    } else {
        usize::MAX
    };
    if rewrite && rewrite_capacity > visible {
        file.seek(SeekFrom::Start(0))?;
        log = read_log(&file, rewrite_capacity)?;
    }
    log.entries.push_back(entry.clone());
    if rewrite {
        if compact {
            let excess = log.entries.len().saturating_sub(retention.max(1));
            log.entries.drain(..excess);
        }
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
    let excess = log.entries.len().saturating_sub(capacity);
    log.entries.drain(..excess);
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

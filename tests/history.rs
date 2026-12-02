use rcrs::history::{History, HistoryConfig};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let process = std::process::id();
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("rcrs-history-test-{process}-{sequence}"));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn history(&self) -> PathBuf {
        self.0.join("history")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn on_disk(path: &Path, capacity: usize) -> History {
    History::new(HistoryConfig {
        path: Some(path.to_owned()),
        capacity,
    })
}

fn sources(history: &History) -> Vec<&[u8]> {
    history
        .entries()
        .iter()
        .map(|entry| entry.source.as_slice())
        .collect()
}

#[test]
fn stores_multiline_source_exactly_and_skips_empty_or_private_commands() {
    let mut history = History::new(HistoryConfig {
        path: None,
        capacity: 2,
    });
    history.record(b"  \t\n").unwrap();
    history.set_private(true);
    history.record(b"echo secret").unwrap();
    history.set_private(false);
    history.record(b"echo first").unwrap();
    history.record(b"if (true) {\n  echo second\n}\n").unwrap();
    history.record(b"false").unwrap();
    assert_eq!(
        sources(&history),
        [b"if (true) {\n  echo second\n}\n".as_slice(), b"false"]
    );
    assert!(history.entries()[0].timestamp > 0);
}

#[test]
fn survives_restart_and_recovers_an_incomplete_final_append() {
    let dir = TempDir::new();
    let path = dir.history();
    on_disk(&path, 10).record(b"echo first").unwrap();
    let permissions = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(permissions, 0o600);
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&[1, 2, 3])
        .unwrap();
    let mut history = on_disk(&path, 10);
    history.refresh().unwrap();
    assert_eq!(sources(&history), [b"echo first"]);
    history.record(b"echo second").unwrap();
    let mut reopened = on_disk(&path, 10);
    reopened.refresh().unwrap();
    assert_eq!(
        sources(&reopened),
        [b"echo first".as_slice(), b"echo second"]
    );
}

#[test]
fn simultaneous_writers_compact_without_losing_or_splitting_records() {
    let dir = TempDir::new();
    let path = dir.history();
    let mut workers = Vec::new();
    for id in 0..2 {
        let path = path.clone();
        workers.push(thread::spawn(move || {
            let mut history = on_disk(&path, 10);
            for sequence in 0..40 {
                history
                    .record(format!("{id}:{sequence}").as_bytes())
                    .unwrap();
            }
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let mut history = on_disk(&path, 30);
    history.refresh().unwrap();
    let records = sources(&history);
    assert!((10..=11).contains(&records.len()));
    assert_eq!(
        records
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        records.len()
    );
    assert!(records.contains(&b"0:39".as_slice()) || records.contains(&b"1:39".as_slice()));
    for record in records {
        let record = std::str::from_utf8(record).unwrap();
        let (id, sequence) = record.split_once(':').unwrap();
        assert!(matches!(id, "0" | "1"));
        assert!(sequence.parse::<u32>().unwrap() < 40);
    }
}

#[test]
fn keeps_memory_entries_when_storage_fails() {
    let dir = TempDir::new();
    let blocked = dir.0.join("file");
    fs::write(&blocked, b"block directory").unwrap();
    let mut history = on_disk(&blocked.join("history"), 10);
    assert!(history.record(b"first").is_err());
    history.record(b"second").unwrap();
    history.refresh().unwrap();
    assert_eq!(sources(&history), [b"first".as_slice(), b"second"]);
}

#[test]
fn saturated_history_can_append_and_restricts_existing_permissions() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new();
    let path = dir.history();
    let mut history = on_disk(&path, 2);
    history.record(b"one").unwrap();
    history.record(b"two").unwrap();
    let inode = fs::metadata(&path).unwrap().ino();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    history.record(b"three").unwrap();
    let metadata = fs::metadata(&path).unwrap();
    assert_eq!(metadata.ino(), inode);
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    assert_eq!(sources(&history), [b"two".as_slice(), b"three"]);
}

#[test]
fn prefers_directory_prefix_after_reopening_legacy_history() {
    let dir = TempDir::new();
    let path = dir.history();
    let mut legacy = b"RCRSHIST\x01".to_vec();
    legacy.extend(12i64.to_le_bytes());
    legacy.extend(12u32.to_le_bytes());
    legacy.extend(b"cargo legacy");
    fs::write(&path, legacy).unwrap();

    let project = dir.0.join("project");
    let other = dir.0.join("other");
    let mut history = on_disk(&path, 10);
    history.record_in(b"cargo test", Some(&project)).unwrap();
    history.record_in(b"cargo tree", Some(&other)).unwrap();
    history.refresh().unwrap();

    assert_eq!(history.entries()[0].directory, None);
    assert_eq!(history.entries()[1].directory.as_ref(), Some(&project));
    assert_eq!(history.suggestion("cargo t", Some(&project)), Some("est"));
    assert_eq!(history.suggestion("cargo t", None), Some("ree"));
    assert_eq!(history.suggestion("cargo l", Some(&project)), Some("egacy"));
    assert_eq!(history.suggestion("cargo test", Some(&project)), None);
}

#[test]
fn zsh_import_keeps_multiline_source_and_preserves_existing_history() {
    use std::process::Command;

    let dir = TempDir::new();
    let state = dir.0.join("state");
    let path = state.join("rcrs/history");
    on_disk(&path, 10).record(b"echo rcrs").unwrap();
    let input = dir.0.join("zsh_history");
    let zsh = b": 123:1;echo 'one\\\ntwo'\n: 124:0;touch marker\n";
    fs::write(&input, zsh).unwrap();
    let import = || {
        Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .arg("--import-zsh-history")
            .arg(&input)
            .env("XDG_STATE_HOME", &state)
            .env("RCRS_HISTORY_PERSIST", "1")
            .env("RCRS_HISTORY_SIZE", "10")
            .current_dir(&dir.0)
            .output()
            .unwrap()
    };

    let first = import();
    assert!(first.status.success(), "{first:?}");
    assert_eq!(first.stdout, b"Imported 2 Zsh history entries.\n");
    let repeated = import();
    assert!(repeated.status.success(), "{repeated:?}");
    assert_eq!(repeated.stdout, b"Imported 0 Zsh history entries.\n");

    let mut history = on_disk(&path, 10);
    history.refresh().unwrap();
    assert_eq!(
        sources(&history),
        [b"echo 'one\ntwo'".as_slice(), b"touch marker", b"echo rcrs"]
    );
    assert_eq!(history.entries()[0].timestamp, 123);
    assert!(!dir.0.join("marker").exists());
    assert_eq!(fs::read(input).unwrap(), zsh);
}

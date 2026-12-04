use rcrs::completion::check_cancellation;
use rcrs::data::Value;
use rcrs::editor::{Choice, Completion, PickerKind};
use std::collections::VecDeque;
use std::fs;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: usize = 1000;
const SCAN_LIMIT: usize = 4000;

pub(super) fn scan(
    cwd: &Path,
    kind: &PickerKind,
    replace: Range<usize>,
    query: &str,
) -> Completion {
    let mut pending = VecDeque::from([PathBuf::new()]);
    let mut choices = Vec::new();
    let mut visited = 0;
    let query = query.to_lowercase();
    let deadline = Instant::now() + Duration::from_millis(325);
    'scan: while let Some(directory) = pending.pop_front() {
        if Instant::now() >= deadline || check_cancellation().is_err() {
            break;
        }
        let Ok(entries) = fs::read_dir(cwd.join(&directory)) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if choices.len() >= LIMIT
                || (query.is_empty() && visited > SCAN_LIMIT)
                || Instant::now() >= deadline
                || check_cancellation().is_err()
            {
                break 'scan;
            }
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let path = directory.join(name);
            let Some(value) = path.to_str() else {
                continue;
            };
            let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_directory {
                pending.push_back(path.clone());
            }
            if *kind == PickerKind::Directory && !is_directory && !entry.path().is_dir() {
                continue;
            }
            if !query.is_empty() {
                let searchable = value.to_lowercase();
                if !query
                    .split_whitespace()
                    .all(|word| searchable.contains(word))
                {
                    continue;
                }
            }
            choices.push(Choice {
                value: if *kind == PickerKind::Directory {
                    format!("./{value}")
                } else {
                    value.to_owned()
                },
                display: if is_directory || *kind == PickerKind::Directory {
                    format!("{value}/")
                } else {
                    value.to_owned()
                },
                description: None,
                group: None,
            });
        }
    }
    choices.sort_by(|left, right| left.value.cmp(&right.value));
    Completion {
        replace,
        choices,
        common: None,
    }
}

pub(super) fn provider_context(source: &str, cursor: usize, cwd: &Path, query: &str) -> Value {
    Value::Dict(vec![
        ("buffer".into(), Value::String(source.into())),
        ("cursor".into(), Value::Number(cursor.to_string())),
        (
            "cwd".into(),
            cwd.to_str().map_or_else(
                || Value::Bytes(cwd.as_os_str().as_bytes().to_vec()),
                |cwd| Value::String(cwd.into()),
            ),
        ),
        ("query".into(), Value::String(query.into())),
    ])
}

pub(super) fn provider_choices(value: Value, replace: Range<usize>) -> Option<Completion> {
    let Value::Vector(records) = value else {
        return None;
    };
    let choices = records
        .into_iter()
        .take(LIMIT)
        .map(|record| {
            let Value::Dict(fields) = record else {
                return None;
            };
            let field = |name| {
                fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value)
            };
            let Some(Value::String(display)) = field("label") else {
                return None;
            };
            let Some(Value::String(value)) = field("value") else {
                return None;
            };
            let description = match field("description") {
                None | Some(Value::Null) => None,
                Some(Value::String(description)) => Some(description.clone()),
                _ => return None,
            };
            if value.contains('\0') {
                return None;
            }
            Some(Choice {
                value: value.clone(),
                display: display.clone(),
                description,
                group: None,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Completion {
        replace,
        choices,
        common: None,
    })
}

#[cfg(test)]
#[test]
fn searching_finds_paths_outside_the_initial_batch() {
    let root = std::env::temp_dir().join(format!("rcrs-picker-scan-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    std::fs::create_dir(root.join("nested")).unwrap();
    for index in 0..LIMIT {
        std::fs::File::create(root.join(index.to_string())).unwrap();
    }
    std::fs::File::create(root.join("nested/target")).unwrap();
    assert_eq!(
        scan(&root, &PickerKind::File, 0..0, "").choices.len(),
        LIMIT
    );
    let matches = scan(&root, &PickerKind::File, 0..0, "target").choices;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].value, "nested/target");
}

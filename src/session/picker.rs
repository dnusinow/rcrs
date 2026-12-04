use rcrs::completion::check_cancellation;
use rcrs::editor::{Choice, Completion, PickerKind};
use std::collections::VecDeque;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

const LIMIT: usize = 1000;
const SCAN_LIMIT: usize = 4000;

pub(super) fn scan(cwd: &Path, kind: PickerKind, replace: Range<usize>) -> Completion {
    let mut pending = VecDeque::from([PathBuf::new()]);
    let mut choices = Vec::new();
    let mut visited = 0;
    'scan: while let Some(directory) = pending.pop_front() {
        if check_cancellation().is_err() {
            break;
        }
        let Ok(entries) = fs::read_dir(cwd.join(&directory)) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if choices.len() >= LIMIT || visited > SCAN_LIMIT || check_cancellation().is_err() {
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
            if kind == PickerKind::Directory && !is_directory && !entry.path().is_dir() {
                continue;
            }
            choices.push(Choice {
                value: if kind == PickerKind::Directory {
                    format!("./{value}")
                } else {
                    value.to_owned()
                },
                display: if is_directory || kind == PickerKind::Directory {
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

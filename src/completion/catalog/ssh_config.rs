//! Read Host operands and expand Include files in local OpenSSH configuration.
use crate::completion::Environment;
use std::collections::{BTreeSet, HashSet};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

const CONFIG_LIMIT: u64 = 256 * 1024;
const FILE_LIMIT: usize = 64;
const GLOB_BUDGET: usize = 4096;

pub(super) fn host_patterns(env: &Environment, alternate: Option<&str>) -> BTreeSet<String> {
    let mut state = Config {
        home: env.home.as_deref(),
        hosts: BTreeSet::new(),
        visited: HashSet::new(),
        glob_budget: GLOB_BUDGET,
    };
    let user_root = env.home.as_ref().map(|home| home.join(".ssh"));
    let system_root = Path::new("/etc/ssh");
    if let Some(alternate) = alternate {
        let path = alternate
            .strip_prefix("~/")
            .and_then(|tail| env.home.as_ref().map(|home| home.join(tail)))
            .unwrap_or_else(|| env.cwd.join(alternate));
        state.read(&path, user_root.as_deref().unwrap_or(&env.cwd), 0);
    } else {
        if let Some(root) = user_root {
            state.read(&root.join("config"), &root, 0);
        }
        state.read(&system_root.join("ssh_config"), system_root, 0);
    }
    state.hosts
}

struct Config<'a> {
    home: Option<&'a Path>,
    hosts: BTreeSet<String>,
    visited: HashSet<PathBuf>,
    glob_budget: usize,
}

impl Config<'_> {
    fn read(&mut self, path: &Path, base: &Path, depth: usize) {
        if self.visited.len() >= FILE_LIMIT || depth >= 16 {
            return;
        }
        let Ok(path) = path.canonicalize() else {
            return;
        };
        if !self.visited.insert(path.clone()) {
            return;
        }
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
        else {
            return;
        };
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return;
        }
        let mut data = String::new();
        if !file
            .take(CONFIG_LIMIT + 1)
            .read_to_string(&mut data)
            .is_ok_and(|len| len as u64 <= CONFIG_LIMIT)
        {
            return;
        }
        for (key, values) in data.lines().filter_map(directive) {
            if key.eq_ignore_ascii_case("host") {
                self.hosts.extend(values);
            } else if key.eq_ignore_ascii_case("include") {
                for value in values {
                    let path = match value.strip_prefix("~/") {
                        Some(relative) => {
                            let Some(home) = self.home else { continue };
                            home.join(relative)
                        }
                        _ => base.join(value),
                    };
                    for include in expand_include(&path, &mut self.glob_budget) {
                        self.read(&include, base, depth + 1);
                    }
                }
            }
        }
    }
}

fn directive(line: &str) -> Option<(&str, Vec<String>)> {
    let line = line.trim_start();
    if line.starts_with('#') {
        return None;
    }
    let (key, rest) = line.split_at(line.find(|ch: char| ch.is_whitespace() || ch == '=')?);
    if !(key.eq_ignore_ascii_case("host") || key.eq_ignore_ascii_case("include")) {
        return None;
    }
    let mut rest = rest.trim_start();
    if let Some(tail) = rest.strip_prefix('=') {
        rest = tail.trim_start();
    }
    let mut words = Vec::new();
    let mut word = String::new();
    let mut input = rest.chars();
    let mut quoted = false;
    while let Some(ch) = input.next() {
        match ch {
            '"' => quoted = !quoted,
            '\\' => word.push(input.next()?),
            '#' if !quoted && word.is_empty() => break,
            ch if ch.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(ch),
        }
    }
    if quoted {
        return None;
    }
    if !word.is_empty() {
        words.push(word);
    }
    Some((key, words))
}

fn expand_include(path: &Path, budget: &mut usize) -> Vec<PathBuf> {
    let mut prefixes = vec![PathBuf::new()];
    for component in path.components() {
        let Component::Normal(name) = component else {
            for prefix in &mut prefixes {
                prefix.push(component.as_os_str());
            }
            continue;
        };
        if !name.as_bytes().iter().any(|byte| b"*?[".contains(byte)) {
            for prefix in &mut prefixes {
                prefix.push(name);
            }
            continue;
        }
        let Ok(pattern) = CString::new(name.as_bytes()) else {
            return Vec::new();
        };
        let mut matching = Vec::new();
        for prefix in &prefixes {
            let Ok(entries) = fs::read_dir(prefix) else {
                continue;
            };
            for entry in entries {
                if *budget == 0 {
                    break;
                }
                *budget -= 1;
                let Ok(entry) = entry else { continue };
                let Ok(name) = CString::new(entry.file_name().as_bytes()) else {
                    continue;
                };
                // Both pointers are live NUL-terminated strings.
                if unsafe { libc::fnmatch(pattern.as_ptr(), name.as_ptr(), libc::FNM_PERIOD) } == 0
                {
                    matching.push(entry.path());
                }
            }
        }
        matching.sort_unstable();
        prefixes = matching;
    }
    prefixes
}

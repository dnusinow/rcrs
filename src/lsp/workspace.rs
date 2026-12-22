use super::Document;
use rcrs::analysis::Options;
use rcrs::core::Dialect;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

const MAX_SOURCE_BYTES: u64 = 512 * 1024;
const MAX_FILES: usize = 64;

#[derive(Default)]
pub(super) struct Workspace {
    pub roots: Vec<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub path: Vec<PathBuf>,
}

impl Workspace {
    pub fn resolve_sources<'a>(
        &self,
        uri: &str,
        open: &'a BTreeMap<String, Document>,
        loaded: &'a mut BTreeMap<String, Document>,
        options: Options,
    ) -> BTreeMap<(String, Vec<u8>), String> {
        let mut links = BTreeMap::new();
        if self.roots.is_empty() {
            return links;
        }
        let mut to_visit = vec![uri.to_owned()];
        let mut visited = BTreeSet::new();
        let Some(cwd) = self.cwd.as_deref().or_else(|| {
            let document = workspace_path(&file_path(uri)?)?;
            self.roots
                .iter()
                .filter(|root| document.starts_with(root))
                .max_by_key(|root| root.components().count())
                .map(PathBuf::as_path)
        }) else {
            return links;
        };
        let open_paths: BTreeMap<_, _> = open
            .keys()
            .filter_map(|uri| {
                let path = workspace_path(&file_path(uri)?)?;
                Some((path, uri.clone()))
            })
            .collect();

        while let Some(uri) = to_visit.pop() {
            if visited.len() >= MAX_FILES {
                break;
            }
            if !visited.insert(uri.clone()) {
                continue;
            }
            let Some(document) = open.get(&uri).or_else(|| loaded.get(&uri)) else {
                continue;
            };
            let sources: Vec<_> = document
                .analysis
                .literal_sources()
                .into_iter()
                .map(<[u8]>::to_vec)
                .collect();
            for source in sources {
                if links.contains_key(&(uri.clone(), source.clone())) {
                    continue;
                }
                let word = Path::new(OsStr::from_bytes(&source));
                let direct = options.dialect == Dialect::Rakitzis
                    || source.starts_with(b"/")
                    || source.starts_with(b"./")
                    || source.starts_with(b"../")
                    || self.path.is_empty();
                let candidates = if direct {
                    vec![cwd.join(word)]
                } else {
                    self.path
                        .iter()
                        .map(|prefix| cwd.join(prefix).join(word))
                        .collect()
                };
                for candidate in candidates {
                    let Some(path) = workspace_path(&candidate).filter(|path| {
                        self.roots.iter().any(|root| path.starts_with(root))
                            && (open_paths.contains_key(path) || path.is_file())
                    }) else {
                        continue;
                    };
                    let target = open_paths
                        .get(&path)
                        .cloned()
                        .unwrap_or_else(|| file_uri(&path));
                    if !open.contains_key(&target) && !loaded.contains_key(&target) {
                        if loaded.len() >= MAX_FILES {
                            break;
                        }
                        let Some(text) = read_text(&path) else { break };
                        loaded.insert(target.clone(), Document::new(text, None, options));
                    }
                    links.insert((uri.clone(), source), target.clone());
                    if !visited.contains(&target) {
                        to_visit.push(target);
                    }
                    break;
                }
            }
        }
        links
    }
}

fn workspace_path(path: &Path) -> Option<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Some(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
        }
        Err(_) => None,
    }
}

fn read_text(path: &Path) -> Option<String> {
    // The caller has already resolved the path and checked workspace roots.
    // Walk the resulting absolute path through directory descriptors so a
    // concurrent symlink replacement cannot redirect a later open.
    let mut parts = path.components().peekable();
    if parts.next()? != Component::RootDir {
        return None;
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open("/")
        .ok()?;
    while let Some(component) = parts.next() {
        let Component::Normal(name) = component else {
            return None;
        };
        let name = CString::new(name.as_bytes()).ok()?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOFOLLOW;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        let descriptor = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if descriptor < 0 {
            return None;
        }
        // A successful openat returns a new descriptor owned by this File.
        file = unsafe { fs::File::from_raw_fd(descriptor) };
    }
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_SOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub(super) fn file_path(uri: &str) -> Option<PathBuf> {
    let uri = uri.strip_prefix("file://")?;
    let bytes = uri
        .strip_prefix("localhost")
        .filter(|tail| tail.starts_with('/'))
        .unwrap_or(uri)
        .as_bytes();
    if bytes.first() != Some(&b'/') || bytes.iter().any(|byte| b"?#".contains(byte)) {
        return None;
    }
    let mut path = Vec::new();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let decoded = if byte == b'%' {
            let high = char::from(*bytes.get(index + 1)?).to_digit(16)?;
            let low = char::from(*bytes.get(index + 2)?).to_digit(16)?;
            index += 2;
            (high * 16 + low) as u8
        } else {
            byte
        };
        if decoded == 0 {
            return None;
        }
        path.push(decoded);
        index += 1;
    }
    Some(PathBuf::from(OsString::from_vec(path)))
}

fn file_uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut uri = "file://".to_owned();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to String");
        }
    }
    uri
}

pub(super) fn roots(params: &serde_json::Value) -> Vec<PathBuf> {
    let uris: Vec<_> = if let Some(folders) = params["workspaceFolders"].as_array() {
        folders
            .iter()
            .filter_map(|folder| folder["uri"].as_str())
            .collect()
    } else {
        params["rootUri"].as_str().into_iter().collect()
    };
    uris.into_iter()
        .filter_map(file_path)
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_source_open_rejects_replaced_directory_components() {
        let root = std::env::temp_dir().join(format!("rcrs-source-open-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let directory = root.join("directory");
        let elsewhere = root.join("elsewhere");
        fs::create_dir(&directory).unwrap();
        fs::create_dir(&elsewhere).unwrap();
        fs::write(directory.join("file.rc"), "echo original").unwrap();
        fs::write(elsewhere.join("file.rc"), "echo elsewhere").unwrap();
        let path = directory.join("file.rc").canonicalize().unwrap();
        assert_eq!(read_text(&path).as_deref(), Some("echo original"));
        fs::rename(&directory, root.join("original")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &directory).unwrap();
        assert_eq!(read_text(&path), None);
    }
}

use crate::inspection::read_regular;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const METADATA_LIMIT: u64 = 8 * 1024;
const MAX_ANCESTORS: usize = 64;

/// Read only HEAD metadata. Running Git could load repository configuration
/// that invokes external programs, even when querying status.
pub fn git_branch(cwd: &Path) -> Option<Vec<u8>> {
    if !cwd.is_absolute() {
        return None;
    }
    for root in cwd.ancestors().take(MAX_ANCESTORS) {
        let git = root.join(".git");
        let metadata = match fs::symlink_metadata(&git) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let git = if metadata.is_dir() {
            git
        } else if metadata.is_file() {
            let pointer = read_regular(&git, METADATA_LIMIT)?;
            let target = trim_line(&pointer).strip_prefix(b"gitdir: ")?;
            if target.is_empty() || target.iter().any(|byte| matches!(byte, 0 | b'\n' | b'\r')) {
                return None;
            }
            root.join(OsStr::from_bytes(target))
        } else {
            return None;
        };
        let head = read_regular(&git.join("HEAD"), METADATA_LIMIT)?;
        return parse_head(&head);
    }
    None
}

fn trim_line(bytes: &[u8]) -> &[u8] {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    bytes.strip_suffix(b"\r").unwrap_or(bytes)
}

fn parse_head(bytes: &[u8]) -> Option<Vec<u8>> {
    let head = trim_line(bytes);
    if let Some(name) = head.strip_prefix(b"ref: refs/heads/") {
        let valid = !name.is_empty()
            && !name.iter().any(|byte| {
                byte.is_ascii_control() || byte.is_ascii_whitespace() || b"~^:?*[\\".contains(byte)
            })
            && !name.windows(2).any(|pair| pair == b".." || pair == b"@{")
            && !name.ends_with(b".")
            && name.split(|byte| *byte == b'/').all(|part| {
                !part.is_empty() && !part.starts_with(b".") && !part.ends_with(b".lock")
            });
        return valid.then(|| name.to_vec());
    }
    if matches!(head.len(), 40 | 64) && head.iter().all(u8::is_ascii_hexdigit) {
        return Some(head[..8].to_vec());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_worktrees_without_following_head_symlinks() {
        let root = std::env::temp_dir().join(format!("rcrs-git-inspection-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let metadata = root.join("metadata");
        let worktree = root.join("worktree");
        let nested = worktree.join("nested");
        fs::create_dir(&metadata).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::write(worktree.join(".git"), "gitdir: ../metadata\n").unwrap();
        fs::write(metadata.join("HEAD"), "ref: refs/heads/worktree\n").unwrap();
        assert_eq!(git_branch(&nested), Some(b"worktree".to_vec()));
        fs::rename(metadata.join("HEAD"), metadata.join("other")).unwrap();
        std::os::unix::fs::symlink("other", metadata.join("HEAD")).unwrap();
        assert_eq!(git_branch(&nested), None);
    }

    #[test]
    fn accepts_branch_and_detached_head_metadata() {
        assert_eq!(
            parse_head(b"ref: refs/heads/feature/a\n"),
            Some(b"feature/a".to_vec())
        );
        assert_eq!(
            parse_head(b"abcd1234abcd1234abcd1234abcd1234abcd1234\n"),
            Some(b"abcd1234".to_vec())
        );
        assert_eq!(
            parse_head(b"ref: refs/heads/bad\nref: refs/heads/other\n"),
            None
        );
        assert_eq!(parse_head(b"ref: refs/heads/../bad\n"), None);
        assert_eq!(parse_head(b"abcd1234\n"), None);
    }
}

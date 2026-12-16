//! Path jail: relative names inside the sandbox only, no "..", no absolute paths, no symlinks,
//! no ".git", and files are opened without following symlinks (API3).

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum JailError {
    Empty,
    Absolute,
    Escape,
    Symlink,
    GitDir,
    Io(String),
}

impl JailError {
    pub fn code(&self) -> &'static str {
        match self {
            JailError::Empty => "invalid_path",
            JailError::Absolute => "absolute_path",
            JailError::Escape => "path_escape",
            JailError::Symlink => "symlink_rejected",
            JailError::GitDir => "path_forbidden",
            JailError::Io(_) => "io_error",
        }
    }
}

/// Resolves a relative name under root. Every existing component must be a real file or dir.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, JailError> {
    if rel.is_empty() || rel.contains('\0') {
        return Err(JailError::Empty);
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(JailError::Absolute);
    }
    let root = root
        .canonicalize()
        .map_err(|e| JailError::Io(e.to_string()))?;
    let mut cur = root.clone();
    for c in p.components() {
        match c {
            Component::Normal(n) => {
                if n == ".git" {
                    return Err(JailError::GitDir);
                }
                cur.push(n);
                match std::fs::symlink_metadata(&cur) {
                    Ok(m) if m.file_type().is_symlink() => return Err(JailError::Symlink),
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(JailError::Io(e.to_string())),
                }
            }
            Component::CurDir => {}
            _ => return Err(JailError::Escape),
        }
    }
    // Belt and braces: the deepest existing ancestor must canonicalize inside the root.
    let mut probe = cur.clone();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let c = probe
        .canonicalize()
        .map_err(|e| JailError::Io(e.to_string()))?;
    if !c.starts_with(&root) {
        return Err(JailError::Escape);
    }
    Ok(cur)
}

pub fn read(root: &Path, rel: &str, max: usize) -> Result<Vec<u8>, JailError> {
    let p = resolve(root, rel)?;
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)
        .map_err(|e| JailError::Io(e.to_string()))?;
    let mut buf = Vec::new();
    Read::by_ref(&mut f)
        .take(max as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| JailError::Io(e.to_string()))?;
    if buf.len() > max {
        return Err(JailError::Io("file too large".into()));
    }
    Ok(buf)
}

/// Current sha256 of a jailed file, or None if it does not exist.
pub fn current_hash(root: &Path, rel: &str) -> Result<Option<String>, JailError> {
    let p = resolve(root, rel)?;
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)
    {
        Ok(mut f) => {
            let mut b = Vec::new();
            f.read_to_end(&mut b)
                .map_err(|e| JailError::Io(e.to_string()))?;
            Ok(Some(crate::sha256_hex(&b)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(JailError::Io(e.to_string())),
    }
}

/// Writes without following symlinks. Parent dirs are created inside the jail.
pub fn write(root: &Path, rel: &str, data: &[u8]) -> Result<(), JailError> {
    let p = resolve(root, rel)?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| JailError::Io(e.to_string()))?;
        // Re-check after creating directories.
        resolve(root, rel)?;
    }
    let mut f: File = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)
        .map_err(|e| JailError::Io(e.to_string()))?;
    f.write_all(data).map_err(|e| JailError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("root/sub")).unwrap();
        d
    }

    #[test]
    fn rejects_escapes() {
        let d = tmp("esc");
        let root = d.join("root");
        assert_eq!(resolve(&root, "../x").unwrap_err(), JailError::Escape);
        assert_eq!(
            resolve(&root, "sub/../../x").unwrap_err(),
            JailError::Escape
        );
        assert_eq!(
            resolve(&root, "/etc/passwd").unwrap_err(),
            JailError::Absolute
        );
        assert_eq!(
            resolve(&root, ".git/hooks/pre-commit").unwrap_err(),
            JailError::GitDir
        );
        assert!(resolve(&root, "sub/ok.txt").is_ok());
    }

    #[test]
    fn rejects_symlinks_and_leaves_outside_untouched() {
        let d = tmp("sym");
        let root = d.join("root");
        std::fs::write(d.join("outside.txt"), b"keep").unwrap();
        std::os::unix::fs::symlink(d.join("outside.txt"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&d, root.join("linkdir")).unwrap();
        assert_eq!(
            write(&root, "link.txt", b"pwned").unwrap_err(),
            JailError::Symlink
        );
        assert_eq!(
            write(&root, "linkdir/new.txt", b"pwned").unwrap_err(),
            JailError::Symlink
        );
        assert_eq!(
            read(&root, "link.txt", 100).unwrap_err(),
            JailError::Symlink
        );
        assert_eq!(std::fs::read(d.join("outside.txt")).unwrap(), b"keep");
        assert!(!d.join("new.txt").exists());
        write(&root, "sub/a/b.txt", b"hi").unwrap();
        assert_eq!(read(&root, "sub/a/b.txt", 100).unwrap(), b"hi");
    }
}

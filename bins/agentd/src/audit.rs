//! Append-only, hash-chained audit log (API13, API17). Each line holds the previous line's hash.
//! The log never contains tokens: callers pass redacted arguments and an argument hash only.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::Path;

use serde_json::{Map, Value};

use crate::sha256_hex;

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn entry_hash(prev: &str, body: &Map<String, Value>) -> String {
    // serde_json maps are sorted by key, so this serialization is canonical.
    let s = serde_json::to_string(body).expect("json");
    sha256_hex(format!("{prev}\n{s}").as_bytes())
}

fn open(path: &Path) -> std::io::Result<std::fs::File> {
    OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// Checks the log can be opened for append. Called before a tool runs, so a call is refused
/// rather than run unaudited.
pub fn writable(path: &Path) -> std::io::Result<()> {
    open(path).map(|_| ())
}

/// Appends one entry under an exclusive lock, so several agentd processes can share one log.
pub fn append(path: &Path, mut body: Map<String, Value>) -> std::io::Result<String> {
    let mut f = open(path)?;
    // SAFETY: flock on an fd we own.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut text = String::new();
    f.seek(SeekFrom::Start(0))?;
    f.read_to_string(&mut text)?;
    let (prev, seq) = match text.lines().last() {
        Some(l) => {
            let v: Value = serde_json::from_str(l).map_err(std::io::Error::other)?;
            (
                v["hash"].as_str().unwrap_or(GENESIS).to_string(),
                v["seq"].as_u64().unwrap_or(0) + 1,
            )
        }
        None => (GENESIS.to_string(), 0),
    };
    body.insert("seq".into(), seq.into());
    body.insert("prev".into(), prev.clone().into());
    let h = entry_hash(&prev, &body);
    body.insert("hash".into(), h.clone().into());
    writeln!(f, "{}", Value::Object(body))?;
    f.flush()?;
    // SAFETY: as above.
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) };
    Ok(h)
}

/// Checks the whole chain. Returns the number of entries, or the first broken line (1-based).
pub fn verify(path: &Path) -> Result<usize, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut prev = GENESIS.to_string();
    let mut n = 0;
    for (i, line) in text.lines().enumerate() {
        let v: Value =
            serde_json::from_str(line).map_err(|_| format!("line {}: not json", i + 1))?;
        let Value::Object(mut body) = v else {
            return Err(format!("line {}: not an object", i + 1));
        };
        let Some(Value::String(h)) = body.remove("hash") else {
            return Err(format!("line {}: no hash", i + 1));
        };
        if body.get("prev").and_then(Value::as_str) != Some(prev.as_str()) {
            return Err(format!("line {}: prev does not match", i + 1));
        }
        if body.get("seq").and_then(Value::as_u64) != Some(i as u64) {
            return Err(format!("line {}: seq out of order", i + 1));
        }
        if entry_hash(&prev, &body) != h {
            return Err(format!("line {}: hash does not match", i + 1));
        }
        prev = h;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_detects_edit_and_delete() {
        let p = std::env::temp_dir().join(format!("audit-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        for i in 0..4 {
            let mut m = Map::new();
            m.insert("tool".into(), format!("t{i}").into());
            append(&p, m).unwrap();
        }
        assert_eq!(verify(&p), Ok(4));
        let text = std::fs::read_to_string(&p).unwrap();
        std::fs::write(&p, text.replacen("\"t1\"", "\"tX\"", 1)).unwrap();
        assert!(verify(&p).unwrap_err().starts_with("line 2"));
        let lines: Vec<&str> = text.lines().collect();
        std::fs::write(&p, format!("{}\n{}\n{}\n", lines[0], lines[2], lines[3])).unwrap();
        assert!(verify(&p).is_err());
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn unwritable_log_is_an_error() {
        let d = std::env::temp_dir().join(format!("audit-dir-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(writable(&d).is_err());
        assert!(append(&d, Map::new()).is_err());
        std::fs::remove_dir(&d).ok();
    }
}

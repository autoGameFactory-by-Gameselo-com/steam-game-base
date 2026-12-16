//! Build-tier sandbox (API14). Each build, test or replay.verify job runs under bubblewrap with
//! every namespace unshared (no network) and a root filesystem built from an allowlist: system
//! dirs and the toolchain read-only, the agent's worktree, home and target dir read-write, and a
//! fresh /tmp. Nothing else is mounted, so build scripts and proc macros cannot read the real home
//! folder, Steam config, keyrings, the audit log, the config file or other agents' sandboxes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const BWRAP: &str = "/usr/bin/bwrap";

/// System paths a toolchain needs, mounted read-only when they exist.
const SYSTEM_RO: &[&str] = &[
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/alternatives",
];

pub struct Spec<'a> {
    pub root: &'a Path,
    pub home: &'a Path,
    pub target: &'a Path,
    pub toolchain_bin: &'a Path,
    pub cargo_home: &'a Path,
    pub rustup_home: &'a Path,
}

/// The bubblewrap arguments that come before the job's own argv.
pub fn bwrap_args(s: &Spec) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(OsString::from));
    push(&[
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--ro-bind",
        "/usr",
        "/usr",
    ]);
    for p in SYSTEM_RO {
        push(&["--ro-bind-try", p, p]);
    }
    push(&["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    let mut bind = |flag: &str, p: &Path| {
        a.push(flag.into());
        a.push(p.into());
        a.push(p.into());
    };
    bind("--ro-bind", s.toolchain_bin);
    bind("--ro-bind", s.cargo_home);
    bind("--ro-bind-try", s.rustup_home);
    // The cargo home is visible read-only; registry tokens in it are masked.
    for name in ["credentials.toml", "credentials"] {
        let f: PathBuf = s.cargo_home.join(name);
        if f.exists() {
            a.extend(["--ro-bind".into(), "/dev/null".into(), f.into_os_string()]);
        }
    }
    let mut bind = |p: &Path| {
        a.push("--bind".into());
        a.push(p.into());
        a.push(p.into());
    };
    bind(s.root);
    bind(s.home);
    bind(s.target);
    a.push("--chdir".into());
    a.push(s.root.into());
    a.push("--".into());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Vec<String> {
        let s = Spec {
            root: Path::new("/w/sb"),
            home: Path::new("/s/home/a"),
            target: Path::new("/s/target/a"),
            toolchain_bin: Path::new("/h/.cargo/bin"),
            cargo_home: Path::new("/h/.cargo"),
            rustup_home: Path::new("/h/.rustup"),
        };
        bwrap_args(&s)
            .into_iter()
            .map(|x| x.to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn mounts_only_the_allowlist() {
        let a = spec();
        assert!(a.starts_with(&["--unshare-all".to_string()]));
        assert!(!a.contains(&"--share-net".to_string()));
        let sources: Vec<&str> = a
            .windows(3)
            .filter(|w| w[0].ends_with("bind") || w[0].ends_with("bind-try"))
            .map(|w| w[1].as_str())
            .collect();
        for s in &sources {
            assert!(
                *s == "/usr"
                    || SYSTEM_RO.contains(s)
                    || [
                        "/w/sb",
                        "/s/home/a",
                        "/s/target/a",
                        "/h/.cargo/bin",
                        "/h/.cargo",
                        "/h/.rustup"
                    ]
                    .contains(s),
                "unexpected mount {s}"
            );
        }
        assert!(!sources.contains(&"/") && !sources.contains(&"/h") && !sources.contains(&"/home"));
        let rw: Vec<&str> = a
            .windows(2)
            .filter(|w| w[0] == "--bind")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(rw, ["/w/sb", "/s/home/a", "/s/target/a"]);
        assert_eq!(a.last().map(String::as_str), Some("--"));
    }
}

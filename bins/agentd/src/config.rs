use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{ct_eq, sha256_hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    Read,
    SimWrite,
    SharedWrite,
    Build,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentCfg {
    pub agent_id: String,
    /// sha256 of the token. The token itself is never stored.
    pub token_sha256: String,
    pub tiers: Vec<Tier>,
    pub sandbox: PathBuf,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub agents: Vec<AgentCfg>,
    pub audit_log: PathBuf,
    pub state_dir: PathBuf,
    pub sim_bin: PathBuf,
    pub toolchain_bin: PathBuf,
    pub cargo_home: PathBuf,
    pub rustup_home: PathBuf,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default)]
    pub limits: Limits,
}

fn default_seed() -> u64 {
    42
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub calls_per_minute: u32,
    pub max_request_bytes: usize,
    pub max_file_bytes: usize,
    pub step_budget_ticks: u64,
    pub max_ticks_per_call: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            calls_per_minute: 300,
            max_request_bytes: 512 * 1024,
            max_file_bytes: 256 * 1024,
            step_budget_ticks: 60 * 60 * 10,
            max_ticks_per_call: 60 * 60,
        }
    }
}

fn inside(p: &Path, root: &Path) -> bool {
    p.starts_with(root)
}

fn canon_or_parent(p: &Path) -> std::io::Result<PathBuf> {
    match p.canonicalize() {
        Ok(c) => Ok(c),
        Err(_) => {
            let parent = p.parent().unwrap_or(Path::new("/")).canonicalize()?;
            Ok(parent.join(p.file_name().unwrap_or_default()))
        }
    }
}

impl Config {
    /// Loads the config. Refuses files readable by group or others, and an audit log or
    /// state dir that sits inside any agent sandbox (API17).
    pub fn load(path: &Path) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("config: {e}"))?;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err("config must be mode 0600".into());
        }
        let cfg: Config = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("config: {e}"))?;
        let log = canon_or_parent(&cfg.audit_log).map_err(|e| format!("audit_log: {e}"))?;
        let state = canon_or_parent(&cfg.state_dir).map_err(|e| format!("state_dir: {e}"))?;
        for a in &cfg.agents {
            let sb = a
                .sandbox
                .canonicalize()
                .map_err(|e| format!("sandbox {}: {e}", a.agent_id))?;
            if inside(&log, &sb) || inside(&state, &sb) || inside(&sb, &state) {
                return Err(format!(
                    "audit log and state dir must be outside sandbox of {}",
                    a.agent_id
                ));
            }
        }
        Ok(cfg)
    }

    /// Maps a raw token to an agent. Compares against every agent so timing does not leak which one matched.
    pub fn authenticate(&self, token: &str) -> Option<&AgentCfg> {
        if token.is_empty() {
            return None;
        }
        let h = sha256_hex(token.as_bytes());
        let mut found = None;
        for a in &self.agents {
            if ct_eq(&h, &a.token_sha256) && !a.revoked && found.is_none() {
                found = Some(a);
            }
        }
        found
    }
}

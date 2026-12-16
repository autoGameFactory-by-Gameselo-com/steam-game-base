//! Optional shared session (off by default, API5). One coordinator owns one headless sim as a
//! child process and speaks to it over the child's stdin/stdout. agentd processes reach the
//! coordinator over a Unix socket (dir 0700, socket 0600); there is no TCP listener anywhere.
//! The coordinator re-authenticates each call's token and stamps the agent_id itself.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::config::{Config, Tier};

pub fn socket_path(cfg: &Config) -> PathBuf {
    cfg.state_dir.join("session").join("session.sock")
}

/// Client side, used by agentd. The token goes over the private socket only, never into the log.
pub fn call(cfg: &Config, token: &str, req: Value) -> Result<Value, String> {
    let mut s =
        UnixStream::connect(socket_path(cfg)).map_err(|_| "session_unavailable".to_string())?;
    writeln!(s, "{}", json!({"token": token, "req": req})).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

struct SimChild {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_changeset: u64,
    closed: bool,
}

impl SimChild {
    fn send(&mut self, v: &Value) -> Result<Value, String> {
        if self.closed {
            return Err("session_closed".into());
        }
        writeln!(self.stdin, "{v}").map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        self.stdout
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        serde_json::from_str(&line).map_err(|e| e.to_string())
    }
}

pub fn run(cfg: Config) -> std::io::Result<()> {
    let dir = cfg.state_dir.join("session");
    std::fs::create_dir_all(dir.join("replays"))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let sock = socket_path(&cfg);
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600))?;
    let mut child = Command::new(&cfg.sim_bin)
        .args(["serve", "--seed", &cfg.seed.to_string()])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take().expect("stdin");
    let stdout = BufReader::new(child.stdout.take().expect("stdout"));
    eprintln!(
        "agentd session: sim pid {} on a pipe, socket {}",
        child.id(),
        sock.display()
    );
    let sim = Arc::new(Mutex::new(SimChild {
        _child: child,
        stdin,
        stdout,
        next_changeset: 1,
        closed: false,
    }));
    let cfg = Arc::new(cfg);
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let (sim, cfg) = (sim.clone(), cfg.clone());
        std::thread::spawn(move || {
            let _ = handle(conn, &cfg, &sim);
        });
    }
    Ok(())
}

fn handle(conn: UnixStream, cfg: &Config, sim: &Mutex<SimChild>) -> std::io::Result<()> {
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let resp = match serde_json::from_str::<Value>(&line) {
        Ok(v) => respond(cfg, sim, &v),
        Err(_) => json!({"ok": false, "error": "bad_request"}),
    };
    let mut w = conn;
    writeln!(w, "{resp}")
}

fn respond(cfg: &Config, sim: &Mutex<SimChild>, v: &Value) -> Value {
    let Some(agent) = cfg.authenticate(v["token"].as_str().unwrap_or("")) else {
        return json!({"ok": false, "error": "unauthorized"});
    };
    let req = &v["req"];
    let cmd = req["cmd"].as_str().unwrap_or("");
    let need = match cmd {
        "hash" | "get" | "version" => Tier::Read,
        "submit" | "step" | "save" => Tier::SharedWrite,
        _ => return json!({"ok": false, "error": "unknown_command"}),
    };
    if !agent.tiers.contains(&need) {
        return json!({"ok": false, "error": "forbidden_tier"});
    }
    let mut s = sim.lock().expect("lock");
    let out = match cmd {
        "hash" => s.send(&json!({"cmd": "hash"})),
        "version" => s.send(&json!({"cmd": "version"})),
        "get" => s.send(&json!({"cmd": "get", "sim_id": req["sim_id"]})),
        "step" => s.send(&json!({"cmd": "step", "ticks": req["ticks"]})),
        "submit" => {
            let id = s.next_changeset;
            s.next_changeset += 1;
            s.send(&json!({"cmd": "submit", "changeset": {
                "id": id,
                "agent_id": agent.agent_id,
                "base_version": req["base_version"],
                "dry_run": req["dry_run"].as_bool().unwrap_or(false),
                "ops": req["ops"],
            }}))
        }
        "save" => save(cfg, &mut s),
        _ => unreachable!(),
    };
    out.unwrap_or_else(|e| json!({"ok": false, "error": e}))
}

/// Ends the session: the sim writes its replay (edits included), then the coordinator verifies it 3 times.
fn save(cfg: &Config, s: &mut SimChild) -> Result<Value, String> {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = cfg
        .state_dir
        .join("session")
        .join("replays")
        .join(format!("session-{n}.replay"));
    let r = s.send(&json!({"cmd": "save", "path": path, "git_sha": "session"}))?;
    s.closed = true;
    let out = Command::new(&cfg.sim_bin)
        .args(["verify", "--runs", "3"])
        .arg(&path)
        .env_clear()
        .output()
        .map_err(|e| e.to_string())?;
    let report = String::from_utf8_lossy(&out.stdout).to_string();
    Ok(json!({
        "ok": r["ok"].as_bool().unwrap_or(false),
        "ticks": r["ticks"],
        "replay": file_name(&path),
        "verified": out.status.success(),
        "verify_report": report.lines().filter(|l| l.contains("run ")).collect::<Vec<_>>(),
    }))
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

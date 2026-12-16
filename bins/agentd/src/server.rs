//! The stdio server: JSON-RPC 2.0, one request per line, MCP-style initialize / tools/list / tools/call.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::config::{AgentCfg, Config, Tier};
use crate::{API_VERSION, MCP_PROTOCOL_VERSION, audit, jail, sandbox, session, sha256_hex};

type ToolResult = Result<Value, (String, String)>;

fn err(code: &str, detail: impl Into<String>) -> (String, String) {
    (code.to_string(), detail.into())
}

pub struct Tool {
    pub name: &'static str,
    pub tier: Tier,
    pub description: &'static str,
    pub input: Value,
}

pub fn tools() -> Vec<Tool> {
    let empty = json!({"type": "object", "properties": {}, "additionalProperties": false});
    let path = json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"], "additionalProperties": false});
    vec![
        Tool {
            name: "rpc.discover",
            tier: Tier::Read,
            description: "API version and the tool list.",
            input: empty.clone(),
        },
        Tool {
            name: "fs.read",
            tier: Tier::Read,
            description: "Read a file inside your sandbox (relative path).",
            input: path.clone(),
        },
        Tool {
            name: "fs.list",
            tier: Tier::Read,
            description: "List a directory inside your sandbox.",
            input: path,
        },
        Tool {
            name: "fs.write",
            tier: Tier::SimWrite,
            description: "Write a file inside your sandbox. Compare-and-swap: pass the current sha256, or null for a new file.",
            input: json!({"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}, "expected_sha256": {"type": ["string", "null"]}}, "required": ["path", "content"], "additionalProperties": false}),
        },
        Tool {
            name: "build",
            tier: Tier::Build,
            description: "cargo build of the workspace in your sandbox, offline, no network.",
            input: empty.clone(),
        },
        Tool {
            name: "test",
            tier: Tier::Build,
            description: "cargo test of the workspace in your sandbox, offline, no network.",
            input: empty.clone(),
        },
        Tool {
            name: "replay.verify",
            tier: Tier::Build,
            description: "Verify every tests/replays/*.replay in your sandbox, 3 runs each.",
            input: empty.clone(),
        },
        Tool {
            name: "task.status",
            tier: Tier::Read,
            description: "Status of a build, test or replay.verify task.",
            input: json!({"type": "object", "properties": {"task_id": {"type": "integer"}}, "required": ["task_id"], "additionalProperties": false}),
        },
        Tool {
            name: "session.hash",
            tier: Tier::Read,
            description: "Shared session state hash.",
            input: empty.clone(),
        },
        Tool {
            name: "session.get",
            tier: Tier::Read,
            description: "Read one entity of the shared session by SimId.",
            input: json!({"type": "object", "properties": {"sim_id": {"type": "integer"}}, "required": ["sim_id"], "additionalProperties": false}),
        },
        Tool {
            name: "session.submit",
            tier: Tier::SharedWrite,
            description: "Queue a changeset for the next tick boundary. Rejected if base_version is stale.",
            input: json!({"type": "object", "properties": {"base_version": {"type": "integer"}, "dry_run": {"type": "boolean"}, "ops": {"type": "array", "maxItems": 64}}, "required": ["base_version", "ops"], "additionalProperties": false}),
        },
        Tool {
            name: "session.step",
            tier: Tier::SharedWrite,
            description: "Advance the shared session by N ticks.",
            input: json!({"type": "object", "properties": {"ticks": {"type": "integer", "minimum": 1}}, "required": ["ticks"], "additionalProperties": false}),
        },
        Tool {
            name: "session.save",
            tier: Tier::SharedWrite,
            description: "End the session, save its replay with edits, and verify it.",
            input: empty,
        },
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArg {
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArg {
    path: String,
    content: String,
    #[serde(default)]
    expected_sha256: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskArg {
    task_id: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetArg {
    sim_id: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitArg {
    base_version: u64,
    #[serde(default)]
    dry_run: bool,
    ops: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepArg {
    ticks: u64,
}

fn parse<T: for<'de> Deserialize<'de>>(v: &Value) -> Result<T, (String, String)> {
    serde_json::from_value(v.clone()).map_err(|e| err("invalid_arguments", e.to_string()))
}

/// Replace large or sensitive argument values before they reach the audit log.
fn redact(v: &Value) -> Value {
    match v {
        Value::String(s) if s.len() > 120 => Value::String(format!("<redacted {} bytes>", s.len())),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| {
                    if k == "content" {
                        (
                            k.clone(),
                            Value::String(format!(
                                "<redacted {} bytes>",
                                x.as_str().map(str::len).unwrap_or(0)
                            )),
                        )
                    } else {
                        (k.clone(), redact(x))
                    }
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(redact).collect()),
        x => x.clone(),
    }
}

pub struct Server {
    cfg: Config,
    agent: Option<usize>,
    token: String,
    tasks: BTreeMap<u64, Value>,
    next_task: u64,
    calls: VecDeque<Instant>,
    ticks_used: u64,
}

impl Server {
    pub fn new(cfg: Config, token: String) -> Self {
        let agent = cfg
            .authenticate(&token)
            .map(|a| cfg.agents.iter().position(|b| std::ptr::eq(a, b)).unwrap());
        Self {
            cfg,
            agent,
            token,
            tasks: BTreeMap::new(),
            next_task: 1,
            calls: VecDeque::new(),
            ticks_used: 0,
        }
    }

    fn agent(&self) -> Option<&AgentCfg> {
        self.agent.map(|i| &self.cfg.agents[i])
    }

    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let started = Instant::now();
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}}).to_string()),
        };
        let id = req.get("id").cloned();
        let method = req["method"].as_str().unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(json!({}));
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => {
                let want = params.get("api_version").and_then(Value::as_str);
                if want.is_some_and(|w| w != API_VERSION) {
                    Err((
                        -32001,
                        format!("unsupported api_version; server speaks {API_VERSION}"),
                    ))
                } else {
                    Ok(json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "serverInfo": {"name": "agentd", "version": env!("CARGO_PKG_VERSION")},
                        "capabilities": {"tools": {}},
                        "api_version": API_VERSION,
                        "authenticated": self.agent.is_some(),
                    }))
                }
            }
            "notifications/initialized" => return None,
            "tools/list" => Ok(json!({"tools": tools().iter().map(|t| json!({
                "name": t.name, "description": t.description, "inputSchema": t.input,
                "outputSchema": {"type": "object"}, "tier": format!("{:?}", t.tier),
            })).collect::<Vec<_>>()})),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("").to_string();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                // Fail closed: no tool runs if its audit entry cannot be written, and a result
                // whose entry failed to write is withheld.
                let r = match audit::writable(&self.cfg.audit_log) {
                    Ok(()) => {
                        let r = self.call(&name, &args, line.len());
                        match self.log(&name, &args, &r, line.len(), started) {
                            Ok(()) => r,
                            Err(e) => {
                                eprintln!("agentd: audit append failed: {e}");
                                Err(err(
                                    "audit_failed",
                                    "audit entry not written; result withheld",
                                ))
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("agentd: audit log not writable: {e}");
                        Err(err(
                            "audit_unavailable",
                            "audit log not writable; call refused",
                        ))
                    }
                };
                let (ok, body) = match &r {
                    Ok(v) => (true, v.clone()),
                    Err((code, detail)) => (false, json!({"error": code, "detail": detail})),
                };
                Ok(
                    json!({"content": [{"type": "text", "text": body.to_string()}], "structuredContent": body, "isError": !ok}),
                )
            }
            _ => Err((-32601, "method not found".into())),
        };
        id.as_ref()?;
        Some(
            match result {
                Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                Err((code, m)) => {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": m}})
                }
            }
            .to_string(),
        )
    }

    fn log(
        &self,
        tool: &str,
        args: &Value,
        r: &ToolResult,
        bytes_in: usize,
        started: Instant,
    ) -> std::io::Result<()> {
        let mut m = Map::new();
        m.insert(
            "ts_ms".into(),
            json!(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
            ),
        );
        m.insert(
            "agent_id".into(),
            json!(
                self.agent()
                    .map(|a| a.agent_id.as_str())
                    .unwrap_or("unauthenticated")
            ),
        );
        m.insert("tool".into(), json!(tool));
        m.insert(
            "args_sha256".into(),
            json!(sha256_hex(args.to_string().as_bytes())),
        );
        m.insert("args".into(), redact(args));
        match r {
            Ok(v) => {
                m.insert("result".into(), json!("ok"));
                m.insert("bytes_out".into(), json!(v.to_string().len()));
                for k in ["tick_before", "tick", "task_id", "status"] {
                    if let Some(x) = v.get(k) {
                        m.insert(
                            if k == "tick" {
                                "tick_after".into()
                            } else {
                                k.to_string()
                            },
                            x.clone(),
                        );
                    }
                }
            }
            Err((code, _)) => {
                m.insert("result".into(), json!(format!("error:{code}")));
            }
        }
        m.insert(
            "session".into(),
            json!(if tool.starts_with("session.") {
                "shared"
            } else {
                "sandbox"
            }),
        );
        m.insert("bytes_in".into(), json!(bytes_in));
        m.insert(
            "duration_ms".into(),
            json!(started.elapsed().as_millis() as u64),
        );
        audit::append(&self.cfg.audit_log, m).map(|_| ())
    }

    fn call(&mut self, name: &str, args: &Value, bytes: usize) -> ToolResult {
        let lim = self.cfg.limits.clone();
        if bytes > lim.max_request_bytes {
            return Err(err("limit_exceeded", "request too large"));
        }
        let now = Instant::now();
        while self
            .calls
            .front()
            .is_some_and(|t| now.duration_since(*t).as_secs() >= 60)
        {
            self.calls.pop_front();
        }
        if self.calls.len() as u32 >= lim.calls_per_minute {
            return Err(err("limit_exceeded", "rate limit"));
        }
        self.calls.push_back(now);
        let Some(agent) = self.agent() else {
            return Err(err("unauthorized", "no valid token"));
        };
        let Some(tool) = tools().into_iter().find(|t| t.name == name) else {
            return Err(err("unknown_tool", name));
        };
        if !agent.tiers.contains(&tool.tier) {
            return Err(err(
                "forbidden_tier",
                format!("{name} needs {:?}", tool.tier),
            ));
        }
        let root = agent.sandbox.clone();
        let jerr = |e: jail::JailError| err(e.code(), format!("{e:?}"));
        match name {
            "rpc.discover" => {
                parse::<Empty>(args)?;
                Ok(
                    json!({"api_version": API_VERSION, "tools": tools().iter().map(|t| t.name).collect::<Vec<_>>()}),
                )
            }
            "fs.read" => {
                let a: PathArg = parse(args)?;
                let b = jail::read(&root, &a.path, lim.max_file_bytes).map_err(jerr)?;
                Ok(
                    json!({"path": a.path, "sha256": sha256_hex(&b), "content": String::from_utf8_lossy(&b)}),
                )
            }
            "fs.list" => {
                let a: PathArg = parse(args)?;
                let p = jail::resolve(&root, &a.path).map_err(jerr)?;
                let mut names: Vec<String> = std::fs::read_dir(&p)
                    .map_err(|e| err("io_error", e.to_string()))?
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n != ".git")
                    .collect();
                names.sort();
                Ok(json!({"path": a.path, "entries": names}))
            }
            "fs.write" => {
                let a: WriteArg = parse(args)?;
                if a.content.len() > lim.max_file_bytes {
                    return Err(err("limit_exceeded", "file too large"));
                }
                let cur = jail::current_hash(&root, &a.path).map_err(jerr)?;
                if cur != a.expected_sha256 {
                    return Err(err(
                        "hash_mismatch",
                        format!(
                            "current sha256 is {}",
                            cur.as_deref().unwrap_or("null (new file)")
                        ),
                    ));
                }
                jail::write(&root, &a.path, a.content.as_bytes()).map_err(jerr)?;
                Ok(
                    json!({"path": a.path, "sha256": sha256_hex(a.content.as_bytes()), "bytes": a.content.len()}),
                )
            }
            "build" | "test" | "replay.verify" => {
                parse::<Empty>(args)?;
                self.job(name, &root)
            }
            "task.status" => {
                let a: TaskArg = parse(args)?;
                self.tasks
                    .get(&a.task_id)
                    .cloned()
                    .ok_or_else(|| err("unknown_task", a.task_id.to_string()))
            }
            "session.hash" => {
                parse::<Empty>(args)?;
                self.session(json!({"cmd": "hash"}))
            }
            "session.get" => {
                let a: GetArg = parse(args)?;
                self.session(json!({"cmd": "get", "sim_id": a.sim_id}))
            }
            "session.submit" => {
                let a: SubmitArg = parse(args)?;
                if a.ops.len() > 64 {
                    return Err(err("limit_exceeded", "too many ops"));
                }
                self.session(json!({"cmd": "submit", "base_version": a.base_version, "dry_run": a.dry_run, "ops": a.ops}))
            }
            "session.step" => {
                let a: StepArg = parse(args)?;
                if a.ticks == 0
                    || a.ticks > lim.max_ticks_per_call
                    || self.ticks_used + a.ticks > lim.step_budget_ticks
                {
                    return Err(err("limit_exceeded", "step budget"));
                }
                self.ticks_used += a.ticks;
                self.session(json!({"cmd": "step", "ticks": a.ticks}))
            }
            "session.save" => {
                parse::<Empty>(args)?;
                self.session(json!({"cmd": "save"}))
            }
            _ => Err(err("unknown_tool", name)),
        }
    }

    fn session(&self, req: Value) -> ToolResult {
        let v = session::call(&self.cfg, &self.token, req).map_err(|e| err("session_error", e))?;
        if v["ok"].as_bool() == Some(true) {
            Ok(v)
        } else {
            let code = v["error"].as_str().unwrap_or("session_error").to_string();
            Err((code, v.to_string()))
        }
    }

    /// Fixed argument lists only. Runs under bubblewrap with no network, an allowlisted
    /// filesystem (see sandbox.rs) and a scrubbed env (API14).
    /// `--offline` without `--locked`: a new workspace crate must be able to add itself to Cargo.lock,
    /// but nothing outside the local registry cache can be fetched. CI still builds with `--locked`.
    fn job(&mut self, kind: &str, root: &Path) -> ToolResult {
        let agent_id = self.agent().map(|a| a.agent_id.clone()).unwrap_or_default();
        let mut argv: Vec<String> = match kind {
            "build" => vec!["cargo", "build", "--offline", "--workspace"],
            "test" => vec!["cargo", "test", "--offline", "--workspace"],
            _ => vec![
                "cargo",
                "run",
                "--offline",
                "--release",
                "-p",
                "sim",
                "--",
                "verify",
                "--runs",
                "3",
            ],
        }
        .into_iter()
        .map(String::from)
        .collect();
        if kind == "replay.verify" {
            let dir =
                jail::resolve(root, "tests/replays").map_err(|e| err(e.code(), "tests/replays"))?;
            let mut files: Vec<String> = std::fs::read_dir(dir)
                .map_err(|e| err("io_error", e.to_string()))?
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.ends_with(".replay"))
                .map(|n| format!("tests/replays/{n}"))
                .collect();
            files.sort();
            argv.extend(files);
        }
        let home = self.cfg.state_dir.join("home").join(&agent_id);
        let target = self.cfg.state_dir.join("target").join(&agent_id);
        std::fs::create_dir_all(&home).map_err(|e| err("io_error", e.to_string()))?;
        let path = format!("{}:/usr/bin:/bin", self.cfg.toolchain_bin.display());
        std::fs::create_dir_all(&target).map_err(|e| err("io_error", e.to_string()))?;
        let root = root
            .canonicalize()
            .map_err(|e| err("io_error", e.to_string()))?;
        let wrap = sandbox::bwrap_args(&sandbox::Spec {
            root: &root,
            home: &home,
            target: &target,
            toolchain_bin: &self.cfg.toolchain_bin,
            cargo_home: &self.cfg.cargo_home,
            rustup_home: &self.cfg.rustup_home,
        });
        let out = Command::new(sandbox::BWRAP)
            .args(&wrap)
            .args(&argv)
            .current_dir(&root)
            .env_clear()
            .env("PATH", path)
            .env("HOME", &home)
            .env("CARGO_HOME", &self.cfg.cargo_home)
            .env("RUSTUP_HOME", &self.cfg.rustup_home)
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("TMPDIR", "/tmp")
            .output()
            .map_err(|e| err("sandbox_unavailable", e.to_string()))?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let tail: Vec<&str> = text
            .lines()
            .rev()
            .take(25)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let id = self.next_task;
        self.next_task += 1;
        let v = json!({
            "task_id": id,
            "kind": kind,
            "status": if out.status.success() { "completed" } else { "failed" },
            "exit_code": out.status.code(),
            "output_tail": tail,
        });
        self.tasks.insert(id, v.clone());
        Ok(v)
    }
}

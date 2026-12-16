use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use agentd::config::Config;
use agentd::server::Server;
use agentd::{audit, session, sha256_hex};

const USAGE: &str = "usage:
  agentd serve --config <file>      MCP over stdio; the token is read from AGENTD_TOKEN
  agentd session --config <file>    shared-session coordinator (Unix socket, sim on a pipe)
  agentd audit-verify <log>         check the audit log hash chain
  agentd hash-token                 read a token on stdin, print its sha256 for the config";

fn config(args: &[String]) -> Result<Config, String> {
    let p = args
        .iter()
        .position(|a| a == "--config")
        .and_then(|i| args.get(i + 1))
        .ok_or("missing --config")?;
    Config::load(&PathBuf::from(p))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("serve") => {
            let cfg = match config(&args) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("agentd: {e}");
                    return ExitCode::from(2);
                }
            };
            let token = std::env::var("AGENTD_TOKEN").unwrap_or_default();
            let mut server = Server::new(cfg, token);
            let stdin = std::io::stdin();
            let mut out = std::io::stdout().lock();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                if let Some(resp) = server.handle_line(&line)
                    && writeln!(out, "{resp}").and_then(|_| out.flush()).is_err()
                {
                    break;
                }
            }
            ExitCode::SUCCESS
        }
        Some("session") => match config(&args) {
            Ok(c) => match session::run(c) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("agentd session: {e}");
                    ExitCode::FAILURE
                }
            },
            Err(e) => {
                eprintln!("agentd: {e}");
                ExitCode::from(2)
            }
        },
        Some("audit-verify") => match args.get(1).map(PathBuf::from).map(|p| audit::verify(&p)) {
            Some(Ok(n)) => {
                println!("audit chain OK: {n} entries");
                ExitCode::SUCCESS
            }
            Some(Err(e)) => {
                println!("audit chain BROKEN: {e}");
                ExitCode::FAILURE
            }
            None => {
                eprintln!("{USAGE}");
                ExitCode::from(2)
            }
        },
        Some("hash-token") => {
            let mut t = String::new();
            std::io::stdin().read_line(&mut t).ok();
            println!("{}", sha256_hex(t.trim().as_bytes()));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

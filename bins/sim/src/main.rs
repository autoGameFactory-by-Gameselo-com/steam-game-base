use std::process::ExitCode;

use sim::{Replay, record, serve, verify_once};

const USAGE: &str = "usage:
  sim record --seed <u64> --seconds <n> --out <file>
  sim verify [--runs <n>] <file>...
  sim serve --seed <u64>        (line-delimited JSON on stdin/stdout, no network)";

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn git_sha() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("record") => {
            let (Some(seed), Some(secs), Some(out)) = (
                arg(&args, "--seed"),
                arg(&args, "--seconds"),
                arg(&args, "--out"),
            ) else {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            };
            let r = record(
                seed.parse().expect("seed"),
                secs.parse::<u64>().expect("seconds") * 60,
                git_sha(),
            );
            std::fs::write(&out, serde_json::to_vec(&r).expect("json")).expect("write replay");
            println!(
                "recorded {out}: {} ticks, {} checkpoints, breaks {:?}, final {}",
                r.ticks,
                r.checkpoints.len(),
                r.breaks,
                r.checkpoints.last().map(|c| c.hash.as_str()).unwrap_or("-")
            );
            ExitCode::SUCCESS
        }
        Some("verify") => {
            let runs: usize = arg(&args, "--runs")
                .map(|s| s.parse().expect("runs"))
                .unwrap_or(3);
            let mut files = Vec::new();
            let mut skip = false;
            for a in &args[1..] {
                if skip {
                    skip = false;
                } else if a == "--runs" {
                    skip = true;
                } else {
                    files.push(a.clone());
                }
            }
            if files.is_empty() {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            println!(
                "platform: {}-{} | sim built with {} | target {}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                env!("SIM_RUSTC_VERSION"),
                env!("SIM_TARGET")
            );
            let mut ok = true;
            for f in files {
                let r: Replay = serde_json::from_slice(&std::fs::read(&f).expect("read replay"))
                    .expect("parse replay");
                if r.sim_version != game_core::SIM_VERSION
                    || r.format_version != game_core::REPLAY_FORMAT_VERSION
                {
                    println!(
                        "{f}: FAIL sim_version/format mismatch (replay {}/{}, binary {}/{})",
                        r.sim_version,
                        r.format_version,
                        game_core::SIM_VERSION,
                        game_core::REPLAY_FORMAT_VERSION
                    );
                    ok = false;
                    continue;
                }
                println!(
                    "{f}: seed {} | {} ticks ({} s) | recorded at {} with {} on {} | rapier {} bevy {}",
                    r.seed,
                    r.ticks,
                    r.ticks / 60,
                    r.git_sha,
                    r.rustc,
                    r.target,
                    r.rapier,
                    r.bevy
                );
                for run in 1..=runs {
                    let rep = verify_once(&r, run);
                    let pass = rep.mismatches.is_empty();
                    ok &= pass;
                    println!(
                        "  run {run}/{runs}: {} | {} checkpoints compared | first mismatch tick {:?} | breaks {:?} | final {}",
                        if pass { "PASS" } else { "FAIL" },
                        rep.checkpoints,
                        rep.mismatches.first(),
                        rep.breaks,
                        rep.final_hash
                    );
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Some("serve") => {
            let seed = arg(&args, "--seed")
                .map(|s| s.parse().expect("seed"))
                .unwrap_or(1);
            let stdin = std::io::stdin();
            serve(seed, stdin.lock(), std::io::stdout().lock()).expect("serve");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

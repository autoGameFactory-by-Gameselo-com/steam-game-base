use std::io::Cursor;

use sim::{Replay, record, serve, verify_once};

fn short() -> Replay {
    // 20 s covers the first wall break (around tick 329) and its 10 s chunk window.
    record(42, 20 * 60, "test".into())
}

#[test]
fn same_seed_same_hashes_three_runs() {
    let r = short();
    assert_eq!(r.checkpoints.len(), 20);
    assert!(!r.breaks.is_empty(), "a wall breaks in the first 20 s");
    assert!(r.breaks.iter().all(|b| b.2 >= 8), "at least 8 pieces");
    for run in 1..=3 {
        let rep = verify_once(&r, run);
        assert!(rep.mismatches.is_empty(), "run {run}: {:?}", rep.mismatches);
    }
}

#[test]
fn chunks_sleep_or_despawn_within_10s() {
    let r = short();
    let (break_tick, _, _) = r.breaks[0];
    let mut by_tick = std::collections::BTreeMap::<u64, Vec<game_core::Input>>::new();
    for i in &r.inputs {
        by_tick.entry(i.tick).or_default().push(i.input.clone());
    }
    let mut s = sim::Sim::new(r.seed);
    for t in 1..=break_tick + 601 {
        s.step(by_tick.remove(&t).unwrap_or_default());
    }
    assert_eq!(s.awake_chunks_from(break_tick), 0);
}

#[test]
fn tampered_checkpoint_is_caught() {
    let mut r = short();
    r.checkpoints[7].hash = "0000000000000000".into();
    let rep = verify_once(&r, 1);
    assert_eq!(rep.mismatches.first(), Some(&(8 * 60)));
}

#[test]
fn changed_input_is_caught() {
    let mut r = short();
    let i = r
        .inputs
        .iter()
        .position(|i| matches!(i.input, game_core::Input::Fire { .. }))
        .unwrap();
    r.inputs.remove(i);
    assert!(!verify_once(&r, 1).mismatches.is_empty());
}

#[test]
fn golden_replay_verifies() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/replays/arena_180s.replay"
    );
    let r: Replay = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(r.ticks >= 180 * 60);
    assert!(verify_once(&r, 1).mismatches.is_empty());
}

fn session(cmds: &[&str], seed: u64) -> Vec<serde_json::Value> {
    let input = cmds.join("\n") + "\n";
    let mut out = Vec::new();
    serve(seed, Cursor::new(input), &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn same_base_version_exactly_one_applies_and_replay_verifies() {
    let dir = std::env::temp_dir().join(format!("sim-conflict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let save = dir.join("session.replay");
    let a = r#"{"cmd":"submit","changeset":{"id":1,"agent_id":"agent_a","base_version":0,"ops":[{"op":"set_linvel","sim_id":3,"v":[0.0,4.0,0.0]}]}}"#;
    let b = r#"{"cmd":"submit","changeset":{"id":2,"agent_id":"agent_b","base_version":0,"ops":[{"op":"set_linvel","sim_id":3,"v":[2.0,0.0,0.0]}]}}"#;
    let stale = r#"{"cmd":"submit","changeset":{"id":3,"agent_id":"agent_b","base_version":0,"ops":[{"op":"impulse","sim_id":3,"v":[1.0,0.0,0.0]}]}}"#;
    let save_cmd = format!(
        r#"{{"cmd":"save","path":"{}","git_sha":"test"}}"#,
        save.display()
    );
    let out = session(
        &[
            r#"{"cmd":"step","ticks":30}"#,
            a,
            b,
            r#"{"cmd":"step","ticks":1}"#,
            stale,
            r#"{"cmd":"step","ticks":89}"#,
            &save_cmd,
        ],
        42,
    );
    assert_eq!(out[1]["queued"], true);
    assert_eq!(out[2]["queued"], true);
    let step = &out[3];
    assert_eq!(step["applied"].as_array().unwrap().len(), 1);
    assert_eq!(step["applied"][0]["agent_id"], "agent_a");
    assert_eq!(step["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(step["conflicts"][0]["agent_id"], "agent_b");
    assert_eq!(step["conflicts"][0]["error"], "version_conflict");
    assert_eq!(step["version"], 1);
    // A stale base_version is rejected at submit, and nothing changes.
    assert_eq!(out[4]["error"], "version_conflict");
    assert_eq!(out[6]["ok"], true);
    let r: Replay = serde_json::from_slice(&std::fs::read(&save).unwrap()).unwrap();
    assert_eq!(r.ticks, 120);
    assert!(
        r.inputs
            .iter()
            .any(|i| matches!(i.input, game_core::Input::Edit { .. }))
    );
    for run in 1..=3 {
        assert!(verify_once(&r, run).mismatches.is_empty());
    }
    std::fs::remove_dir_all(&dir).ok();
}

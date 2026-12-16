//! AC-API16: the golden replay must verify under shuffled system order.
//! Needs bevy's `debug` feature (ScheduleBuildSettings::shuffle_seed), so it only builds with
//! `--features shuffle`. Release builds never turn that feature on.
#![cfg(feature = "shuffle")]

use sim::{Replay, verify_shuffled};

const SEEDS: [u64; 4] = [1, 2, 3, 0xC0FFEE];
const GOLDEN_FINAL: &str = "ab5dcc41ceec91fc";

fn golden() -> Replay {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/replays/arena_180s.replay"
    );
    serde_json::from_slice(&std::fs::read(path).expect("read replay")).expect("parse replay")
}

#[test]
fn golden_replay_verifies_under_shuffled_system_order() {
    let r = golden();
    for seed in SEEDS {
        let rep = verify_shuffled(&r, 1, seed);
        println!(
            "shuffle_seed {seed}: mismatches {:?} | {} checkpoints | final {}",
            rep.mismatches, rep.checkpoints, rep.final_hash
        );
        assert!(
            rep.mismatches.is_empty(),
            "shuffle_seed {seed} changed the replay"
        );
        assert_eq!(
            rep.final_hash, GOLDEN_FINAL,
            "shuffle_seed {seed} changed the final hash"
        );
    }
}

#[test]
fn shuffle_seed_is_applied_to_the_fixed_schedule() {
    let sim = sim::Sim::new_shuffled(1, 42);
    assert_eq!(sim.shuffle_seed(), Some(42));
}

//! The tape's locked epochs (header key 104, tape-convert's `locked_epochs`) reach the engine's unlock registry.
//!
//! Its own test binary: the registry is process-wide, so these must not run beside other replays.

use std::path::{Path, PathBuf};

use sts2_content::unlocks::{self, Epoch};
use sts2_core::GameVersion;

fn here(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// The first-floors fixture with its header row's `locked_epochs` set.
fn tape_with(locked: &[&str]) -> cairn_sim::tape::Tape {
    let text = std::fs::read_to_string(here("tests/fixtures/first-floors.jsonl")).expect("fixture");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut head: serde_json::Value = serde_json::from_str(&lines[0]).expect("header row");
    head["locked_epochs"] = serde_json::json!(locked);
    lines[0] = head.to_string();
    cairn_sim::tape::load_str(Path::new("locked.jsonl"), &lines.join("\n")).expect("load")
}

#[test]
fn the_driver_installs_the_tapes_locked_epochs() {
    // A pool epoch locks its cards; an epoch that only gates a start-screen choice changes nothing.
    let t = tape_with(&["IRONCLAD2_EPOCH", "POTION1_EPOCH", "SILENT1_EPOCH"]);
    assert_eq!(cairn_sim::seek::why_not(&t), None);
    let _d = cairn_sim::driver::TapeDriver::new(t, false, 0, None).expect("driver");
    let mut want: Vec<_> = Epoch::Ironclad2.cards(GameVersion::V0_114_0).to_vec();
    want.sort();
    assert_eq!(unlocks::locked_cards(), want);
    let mut potions: Vec<_> = Epoch::Potion1.potions().to_vec();
    potions.sort();
    assert_eq!(unlocks::locked_potions(), potions);

    // The next tape, with nothing locked, clears the registry.
    let _d = cairn_sim::driver::TapeDriver::new(tape_with(&[]), false, 0, None).expect("driver");
    assert!(!unlocks::any_locked());
    assert!(unlocks::locked_potions().is_empty());

    // The room-content epochs reach the run: without Neow it starts on the map, one move to the starting point.
    let t = tape_with(&[
        "IRONCLAD2_EPOCH",
        "NEOW_EPOCH",
        "DARV_EPOCH",
        "EVENT1_EPOCH",
        "ACT2_B_EPOCH",
    ]);
    assert_eq!(cairn_sim::seek::why_not(&t), None);
    let d = cairn_sim::driver::TapeDriver::new(t, false, 0, None).expect("driver");
    let locks = d.rm.run_state.content_locks;
    assert!(locks.neow && locks.darv && locks.event1 && !locks.orobas);
    assert_eq!(d.phase(), "map_choice");
    let moves: Vec<_> = d
        .actions()
        .into_iter()
        .filter(|a| a["action"] == "move")
        .collect();
    assert_eq!(moves.len(), 1, "{moves:?}");

    // An epoch no build has refuses the tape.
    let t = tape_with(&["IRONCLAD2_EPOCH", "SOME_FUTURE_EPOCH"]);
    assert_eq!(
        cairn_sim::seek::why_not(&t).as_deref(),
        Some("locked epoch the engine does not model: SOME_FUTURE_EPOCH")
    );
}

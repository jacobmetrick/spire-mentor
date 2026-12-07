//! The tape's unseen encounters (header key 105, tape-convert's `unseen_encounters`) pick each act's boss by the
//! game's discovery order (`ActModel.ApplyDiscoveryOrderModifications`) in a standard, non-custom run.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn here(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// The first-floors fixture with its header row changed by `edit`.
fn tape_with(edit: impl FnOnce(&mut Value)) -> cairn_sim::tape::Tape {
    let text = std::fs::read_to_string(here("tests/fixtures/first-floors.jsonl")).expect("fixture");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut head: Value = serde_json::from_str(&lines[0]).expect("header row");
    edit(&mut head);
    lines[0] = head.to_string();
    cairn_sim::tape::load_str(Path::new("unseen.jsonl"), &lines.join("\n")).expect("load")
}

fn bosses(t: cairn_sim::tape::Tape) -> Vec<&'static str> {
    let d = cairn_sim::driver::TapeDriver::new(t, false, 0, None).expect("driver");
    d.rm.run_state
        .generated_rooms
        .iter()
        .map(|r| r.boss_id)
        .collect()
}

#[test]
fn unseen_bosses_come_in_discovery_order() {
    // The fixture is a Sealed Deck run; say it was not custom so the game's rule applies.
    let rolled = bosses(tape_with(|h| h["custom_game"] = json!(false)));
    let all_unseen = json!([
        "ENCOUNTER.VANTOM_BOSS",
        "ENCOUNTER.CEREMONIAL_BEAST_BOSS",
        "ENCOUNTER.THE_KIN_BOSS",
        "ENCOUNTER.WATERFALL_GIANT_BOSS",
        "ENCOUNTER.SOUL_FYSH_BOSS",
        "ENCOUNTER.LAGAVULIN_MATRIARCH_BOSS",
        "ENCOUNTER.THE_INSATIABLE_BOSS",
        "ENCOUNTER.KNOWLEDGE_DEMON_BOSS",
        "ENCOUNTER.KAISER_CRAB_BOSS",
        "ENCOUNTER.QUEEN_BOSS",
        "ENCOUNTER.TEST_SUBJECT_BOSS",
        "ENCOUNTER.AEONGLASS_BOSS",
    ]);
    let fresh = bosses(tape_with(|h| {
        h["custom_game"] = json!(false);
        h["unseen_encounters"] = all_unseen.clone();
    }));
    assert_eq!(fresh.len(), 3);
    assert!(
        fresh[0] == "VANTOM_BOSS" || fresh[0] == "WATERFALL_GIANT_BOSS",
        "act 1: {fresh:?}"
    );
    assert_eq!(&fresh[1..], ["THE_INSATIABLE_BOSS", "QUEEN_BOSS"]);

    // A custom run keeps the rolled bosses.
    let custom = bosses(tape_with(|h| {
        h["custom_game"] = json!(true);
        h["unseen_encounters"] = all_unseen.clone();
    }));
    assert_eq!(custom, rolled);
}

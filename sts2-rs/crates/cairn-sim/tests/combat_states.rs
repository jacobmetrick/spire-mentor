//! The combat loader's export (`combat_dump`): the fight's combat history and the skipped duration ticks ride in
//! each row's `load`, on the committed fixture `tests/fixtures/first-floors.jsonl`.

use std::path::PathBuf;

use serde_json::Value;

fn here(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

#[test]
fn combat_rows_carry_the_fights_history_and_skipped_ticks() {
    let tape = cairn_sim::tape::load(&here("tests/fixtures/first-floors.jsonl")).expect("load");
    let mut d = cairn_sim::driver::TapeDriver::new(tape, false, 1_000_000, None).expect("driver");
    let dump = cairn_sim::combat_dump::attach(&mut d);
    d.run();
    let rows = std::mem::take(&mut dump.borrow_mut().rows);
    assert!(!rows.is_empty(), "the fixture has fights");
    let mut grew = false;
    let mut last = 0usize;
    for r in &rows {
        let load = &r["load"];
        assert!(load["skip_ticks"].is_array(), "skip_ticks in every row");
        assert!(load["card_props"].is_object(), "card_props in every row");
        let ap = load["power_appliers"]
            .as_object()
            .expect("power_appliers in every row");
        assert!(
            ap.values().all(|v| v == "player" || v.as_u64().is_some()),
            "an applier is a creature uid or \"player\""
        );
        assert_eq!(
            load["hunt_card_rewards"], 0,
            "The Hunt's card rewards in every row (the fixture has none)"
        );
        let h = load["history"].as_array().expect("history in every row");
        for e in h {
            let e = e.as_array().expect("a row is [round, side, kind, fields]");
            assert_eq!(e.len(), 4);
            assert!(e[0].as_u64().is_some_and(|r| r >= 1));
            assert!(matches!(e[1].as_str(), Some("P" | "E")));
            assert!(
                e[2].as_str().is_some_and(|k| k.ends_with("Entry")),
                "only the game's entry kinds: {e:?}"
            );
            assert!(e[3].is_object());
        }
        grew |= h.len() > last;
        last = h.len();
    }
    assert!(grew, "the history grows as a fight goes on");
    assert!(
        rows.iter().any(|r| r["load"]["power_appliers"]
            .as_object()
            .is_some_and(|m| !m.is_empty())),
        "some power has an applier"
    );
    // The game's next choice ID: counted on from the tape's choices, so it never goes down on a tape without a resume.
    let ids: Vec<i64> = rows
        .iter()
        .filter_map(|r| r["load"]["next_choice_id"].as_i64())
        .collect();
    assert!(
        !ids.is_empty(),
        "next_choice_id once the tape has had a choice"
    );
    assert!(
        ids.windows(2).all(|w| w[0] <= w[1]),
        "choice IDs only grow: {ids:?}"
    );
    // A played card shows as a started and a finished play, in that order.
    let h: Vec<&Value> = rows
        .iter()
        .flat_map(|r| r["load"]["history"].as_array().unwrap().iter())
        .collect();
    let started = h
        .iter()
        .position(|e| e[2] == "CardPlayStartedEntry")
        .expect("a card play");
    assert!(h[started..]
        .iter()
        .any(|e| e[2] == "CardPlayFinishedEntry" && e[3]["card"] == h[started][3]["card"]));
}

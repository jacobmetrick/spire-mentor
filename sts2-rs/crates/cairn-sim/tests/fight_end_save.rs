//! `fight_end_save`: the game's save at a won fight's end, with the room finished (`pre_finished_room`), on the
//! committed fixture `tests/fixtures/first-floors.jsonl`.

use std::path::PathBuf;

use serde_json::Value;

fn here(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

#[test]
fn a_fight_end_save_holds_the_finished_room() {
    let path = here("tests/fixtures/first-floors.jsonl");
    let raw: Vec<Value> = std::fs::read_to_string(&path)
        .expect("fixture")
        .lines()
        .map(|l| serde_json::from_str(l).expect("row"))
        .collect();
    // The record right after the fixture's first CombatEnd, and that fight's floor.
    let at = raw
        .iter()
        .position(|r| r["kind"] == "Boundary" && r["type"] == "CombatEnd")
        .expect("the fixture has a fight");
    let floor = raw[at]["floor"].as_i64().expect("floor");
    let record = raw[at + 1]["i"].as_i64().expect("record");

    let tape = cairn_sim::tape::load(&path).expect("load");
    let mut d = cairn_sim::driver::TapeDriver::new(tape, false, 1_000_000, None).expect("driver");
    let ex = cairn_sim::save::attach_fight_end(&mut d, record);
    d.run();
    let e = ex.borrow();
    assert!(e.refused.is_none(), "refused: {:?}", e.refused);
    let save = e.save.as_ref().expect("a save at the fight's end");

    let room = &save["pre_finished_room"];
    assert_eq!(room["is_pre_finished"], true);
    assert!(
        room["encounter_id"]
            .as_str()
            .is_some_and(|x| x.starts_with("ENCOUNTER.")),
        "the fight's encounter: {room}"
    );
    assert!(matches!(
        room["room_type"].as_str(),
        Some("monster" | "elite" | "boss")
    ));
    assert!(room["reward_proportion"].as_f64().is_some());

    // The room history holds the fight's own floor; the visited points hold its point once.
    let entries: usize = save["map_point_history"]
        .as_array()
        .expect("history")
        .iter()
        .map(|a| a.as_array().map_or(0, Vec::len))
        .sum();
    assert_eq!(
        i64::try_from(entries).unwrap(),
        floor,
        "one entry per floor up to the fight's"
    );
    let coords = save["visited_map_coords"].as_array().expect("coords");
    assert!(
        coords.windows(2).all(|w| w[0] != w[1]),
        "no point twice in a row: {coords:?}"
    );
    // The run as it stood before the reward roll: the player's state is there, the fight's leftovers too.
    assert!(save["players"][0]["current_hp"].as_i64().is_some());
    assert!(save["cairn_player_combat"].is_array());
}

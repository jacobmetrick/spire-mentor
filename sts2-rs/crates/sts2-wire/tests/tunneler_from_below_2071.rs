//! GH #2071: from v0.113.1 the game names Tunneler's burrowed attack
//! `FROM_BELOW_MOVE` (`Tunneler.cs:74`; `BELOW_MOVE` in v0.111.0). A wire
//! state carrying that id must rebuild the Tunneler on the engine's
//! `BELOW_MOVE_1` state with its move log intact, not drop its AI.

use serde_json::Value;
use sts2_core::{GameVersion, MonsterAi};
use sts2_wire::emit::combat::combat_state_to_value;

fn tunneler_state(version: GameVersion) -> sts2_core::CombatState {
    sts2_wire::scenario::build_scenario_state_for_version(
        version,
        7,
        "Ironclad",
        &vec!["DEFEND_IRONCLAD".to_owned(); 10],
        80,
        80,
        &[],
        &[],
        "TUNNELER_WEAK",
        0,
        None,
        None,
    )
    .expect("scenario")
}

/// Set every monster dict's `move_state` and AI log to the game's ids.
fn park_on(v: &mut Value, move_state: &str, log: &[&str]) -> usize {
    let mut n = 0;
    match v {
        Value::Object(m) => {
            if m.contains_key("move_state") && m.contains_key("ai") {
                m.insert("move_state".to_owned(), Value::from(move_state));
                m["ai"]["log"] = Value::Array(log.iter().map(|s| Value::from(*s)).collect());
                n += 1;
            }
            for (_, child) in m.iter_mut() {
                n += park_on(child, move_state, log);
            }
        }
        Value::Array(a) => {
            for child in a {
                n += park_on(child, move_state, log);
            }
        }
        _ => {}
    }
    n
}

#[test]
fn a_burrowed_tunneler_keeps_its_move_machine() {
    for (version, below) in [
        (GameVersion::V0_111_0, "BELOW_MOVE"),
        (GameVersion::V0_113_0, "FROM_BELOW_MOVE"),
        (GameVersion::V0_114_0, "FROM_BELOW_MOVE"),
    ] {
        let state = tunneler_state(version);
        let mut wire = combat_state_to_value(&state).expect("serializes");
        assert_eq!(
            park_on(
                &mut wire,
                below,
                &["BITE_MOVE", "BURROW_MOVE", below, below]
            ),
            1,
            "{version:?}"
        );
        let back = sts2_wire::state_from_json(&wire).expect("rebuilds");
        let uid = back.enemy_uids[0];
        let c = back.creatures.iter().find(|c| c.id == uid.0).unwrap();
        let ai =
            c.ai.as_ref()
                .unwrap_or_else(|| panic!("{version:?}: {below} dropped the Tunneler's AI"));
        assert_eq!(ai.current_state_id(), "BELOW_MOVE_1", "{version:?}");
        // C# logs the rolled move, so the log's last entry is the current
        // one; the earlier `below` is a performed one.
        assert_eq!(
            ai.move_history().len(),
            3,
            "{version:?}: {:?}",
            ai.move_history()
        );
        assert_eq!(
            ai.move_history().last().copied(),
            ai.move_state_id_relaxed("BELOW_MOVE_1"),
            "{version:?}: the logged {below} is the burrowed attack"
        );
        assert!(
            !ai.move_history()
                .contains(&MonsterAi::UNRESOLVED_LOGGED_MOVE),
            "{version:?}: unresolved log {:?}",
            ai.move_history()
        );
    }
}

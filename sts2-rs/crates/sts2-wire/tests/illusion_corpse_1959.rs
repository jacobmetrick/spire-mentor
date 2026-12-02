//! GH #1959: an Illusion corpse rebuilt from a wire that names no move.
//!
//! C# `IllusionPower.AfterDeath` arms a synthetic `REVIVE_MOVE` (a lone
//! `HealIntent`, `IllusionPower.cs:83-88`) that no catalog lists, so a
//! referee-view move tracker cannot name it and sends `move_state: null`.
//! The corpse must still revive with its move machine: AI-less, it rolled
//! the engine's stand-in Attack 5 every turn after.

mod common;

use common::{end_turn, fight, power_kinds};
use sts2_core::{MonsterKind, PowerKind, StepResult};

#[test]
fn an_illusion_corpse_without_a_move_revives_with_its_ai() {
    let mut state = fight(
        "Ironclad",
        &["DEFEND_IRONCLAD"; 20],
        900,
        &[],
        &[],
        "FOGMOG_NORMAL",
        10,
    );
    let eye = |s: &sts2_core::CombatState| {
        s.creatures
            .iter()
            .position(|c| c.species == Some(MonsterKind::EyeWithTeeth))
    };
    for _ in 0..3 {
        if eye(&state).is_some() {
            break;
        }
        assert_eq!(end_turn(&mut state), StepResult::Advanced);
    }
    let i = eye(&state).expect("Fogmog summoned its Eye");
    assert!(power_kinds(&state, &state.creatures[i]).contains(&PowerKind::Illusion));

    let mut wire = sts2_wire::emit::combat::combat_state_to_value(&state).expect("serializes");
    let enc = wire["encounter"].as_array_mut().unwrap();
    let corpse = enc
        .iter_mut()
        .find(|e| e["kind"] == "EyeWithTeeth")
        .expect("the Eye is on the wire");
    corpse["hp"] = 0.into();
    corpse["is_dead"] = true.into();
    corpse["move_state"] = serde_json::Value::Null;
    corpse.as_object_mut().unwrap().remove("ai");
    corpse["intents"] = serde_json::json!([{"kind": "Heal"}]);

    let mut back = sts2_wire::state_from_json(&wire).expect("rebuilds");
    assert_eq!(end_turn(&mut back), StepResult::Advanced);
    let revived = &back.creatures[eye(&back).expect("the Eye stays")];
    assert!(revived.current_hp > 0, "the Illusion revived");
    let ai = revived.ai.as_ref().expect("revived with its move machine");
    assert_eq!(ai.current_state_id(), "DISTRACT");
}

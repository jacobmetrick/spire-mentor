//! C# `WaterfallGiant.PressureGunMove` raises `CurrentPressureGunDamage` by
//! 5 after each hit, a private field no producer sends. The engine keeps the
//! ramp in the giant's move table, so a board rebuilt from the wire read the
//! base damage again (Spire Bench seed 180001621, GH #1908): the rebuild must
//! recover it from the move log.

mod common;

use common::{end_turn, fight};
use sts2_core::{CombatState, MonsterKind, StepResult};
use sts2_wire::emit::combat::{combat_state_to_value, enemy_intent_forecast};

fn giant_log(state: &CombatState) -> Vec<String> {
    state
        .creatures
        .iter()
        .find(|c| c.species == Some(MonsterKind::WaterfallGiant))
        .and_then(|c| c.ai.as_ref())
        .map(|ai| ai.move_history().iter().map(|s| (*s).to_string()).collect())
        .unwrap_or_default()
}

#[test]
fn a_rebuilt_giant_keeps_its_pressure_gun_ramp() {
    let mut state = fight(
        "Ironclad",
        &["DEFEND_IRONCLAD"; 10],
        999,
        &[],
        &[],
        "WATERFALL_GIANT_BOSS",
        10,
    );
    // Two Pressure Guns behind it, and the forecast reaching the next one.
    let mut checked = 0;
    for _ in 0..14 {
        assert_eq!(end_turn(&mut state), StepResult::Advanced);
        let guns = giant_log(&state)
            .iter()
            .filter(|m| *m == "PRESSURE_GUN")
            .count();
        if guns == 0 {
            continue;
        }
        let back = sts2_wire::state_from_json(&combat_state_to_value(&state).expect("serializes"))
            .expect("parses");
        assert_eq!(
            enemy_intent_forecast(&back, 6).expect("forecast"),
            enemy_intent_forecast(&state, 6).expect("forecast"),
            "after {guns} Pressure Gun(s), log {:?}",
            giant_log(&state)
        );
        checked += 1;
    }
    assert!(
        checked >= 5,
        "the giant reached its Pressure Gun ({checked})"
    );
}

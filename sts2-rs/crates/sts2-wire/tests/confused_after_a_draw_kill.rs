//! A kill inside the draw stops Confused's cost roll (GH #1907, corpus seed
//! 180001550).
//!
//! The turn-start hand draw finds the draw pile empty and reshuffles. The
//! Abacus's `AfterShuffle` block feeds Juggernaut, which kills the last enemy.
//! C# `CardPileCmd.Draw` does not recheck `IsOverOrEnding` after the shuffle,
//! so it still draws that card, but `Hook.AfterCardDrawn` walks
//! `IterateCombatHookListeners`, which yields nothing once the combat is
//! ending (Hook.cs:101). Confused never rolls, and the run's
//! `CombatEnergyCosts` stream stays where it was. The engine rolled once, and
//! the next fight's costs ran one roll ahead.

use sts2_wire::state_from_json_str;

fn install() {
    sts2_content::cards::dispatch::ensure_installed();
    sts2_content::relics::dispatch::ensure_installed();
}

/// Turn 2 with an empty draw pile, six Defends in the discard, Confused,
/// Juggernaut 6 and The Abacus (6 block on a shuffle).
fn reshuffle_fight(version: &str, enemy_hp: i32) -> sts2_core::CombatState {
    let card = |id: &str, i: usize| serde_json::json!({"id": id, "stable_idx": i, "kind": "card", "upgraded": false});
    let v = serde_json::json!({
        "wire_version": 1, "game_version": version, "phase": "PlayerPlayPhase", "round": 2,
        "side": "Player", "is_elite": false, "turn": 2, "combat_id": 0,
        "rng": {"seed": 1, "ascension": 0},
        "player": {"class": "ironclad", "hp": 80, "max_hp": 80, "block": 0, "energy": 0,
                   "max_energy": 3, "energy_regen_per_turn": 3, "gold": 0,
                   "relics": [{"id": "THE_ABACUS", "counter": -1}],
                   "powers": [{"name": "CONFUSED", "amount": 1}, {"name": "JUGGERNAUT", "amount": 6}],
                   "potions": []},
        "deck": {"hand": [card("STRIKE_IRONCLAD", 1)], "draw_pile": [],
                 "discard_pile": (0..6).map(|i| card("DEFEND_IRONCLAD", 10 + i)).collect::<Vec<_>>(),
                 "exhaust_pile": []},
        "encounter": [{"kind": "Nibbit", "uid": 1, "hp": enemy_hp, "max_hp": 100, "block": 0,
                       "powers": [], "intents": [{"kind": "Attack", "amount": 1, "times": 1}],
                       "intent_history": [], "is_dead": false, "is_escaped": false}],
    });
    state_from_json_str(&v.to_string()).expect("parses")
}

#[test]
fn a_kill_on_the_reshuffle_draws_the_card_without_its_cost_roll() {
    install();
    for version in ["v0.107.1", "v0.111.0"] {
        let mut s = reshuffle_fight(version, 4);
        let rolls = s.run_rng.combat_energy_costs.counter();
        let shuffles = s.run_rng.shuffle.counter();
        let r = sts2_core::apply(&mut s, sts2_core::Action::EndTurn);
        assert_eq!(r, sts2_core::StepResult::CombatWon, "{version}");
        assert!(
            s.run_rng.shuffle.counter() > shuffles,
            "{version}: the hand draw reshuffled"
        );
        assert_eq!(
            s.player.hand.len(),
            1,
            "{version}: C# still draws the card the shuffle put on top"
        );
        assert_eq!(
            s.run_rng.combat_energy_costs.counter(),
            rolls,
            "{version}: Confused does not roll once the combat is ending"
        );
    }
}

/// The same draw with an enemy that survives the block: every drawn card rolls.
#[test]
fn a_draw_that_kills_nothing_rolls_every_card() {
    install();
    for version in ["v0.107.1", "v0.111.0"] {
        let mut s = reshuffle_fight(version, 100);
        let rolls = s.run_rng.combat_energy_costs.counter();
        let _ = sts2_core::apply(&mut s, sts2_core::Action::EndTurn);
        assert!(!s.is_over, "{version}");
        assert_eq!(s.player.hand.len(), 5, "{version}");
        assert_eq!(
            s.run_rng.combat_energy_costs.counter() - rolls,
            5,
            "{version}: one roll per drawn card"
        );
    }
}

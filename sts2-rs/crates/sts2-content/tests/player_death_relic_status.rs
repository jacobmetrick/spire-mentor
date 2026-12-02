//! Relic icons on a player's death, as C# leaves them at game over.
//!
//! 1. A player The Gambit kills is off the hook walk for the rest of the hit.
//! C# `Hook.AfterDamageReceived` walks `CombatState.IterateHookListeners`: the
//! player creature's powers, then that player's relics. Each listener is
//! checked when it is reached (`CombatState.Contains`), and a relic needs
//! `Owner.IsActiveForHooks`, which `Player.DeactivateHooks` clears once the
//! player is dead. `TheGambitPower.AfterDamageReceived` kills the player
//! (`CreatureCmd.Kill`), so the relics after it in the same walk do not run:
//! Emotion Chip does not light. Regent random loadout v0.113.0 seed 5010:
//! Aeonglass's Eye Lasers set off The Gambit, and Rust showed the chip active
//! at game over while C# showed it normal.
//!
//! 2. Red Skull lights on the way down. `CreatureCmd.Kill` and a lethal
//! `CreatureCmd.Damage` raise `AfterCurrentHpChanged` at 0 HP before
//! `Hook.ShouldDie`, while the player is still on the walk, so
//! `RedSkull.ModifyStrengthIfNecessary` sets `Status = Active`; no combat-end
//! hook resets it on a loss. Ironclad random loadout v0.114.0 seeds 5046,
//! 5065, 5098 and 5110: The Insatiable's Sandpit killed the player above half
//! HP, and Rust showed Red Skull normal at game over.

use std::num::NonZeroU32;

use sts2_core::hooks::{CreatureRef, ValueProps};
use sts2_core::{
    CombatPhase, CombatState, CreatureUid, GameVersion, MonsterKind, Power, PowerKind, PowerUid,
    RelicKind,
};

/// A 100-HP player on the enemy turn with Emotion Chip, and one Nibbit.
fn fresh(version: GameVersion) -> (CombatState, CreatureUid) {
    sts2_content::cards::dispatch::ensure_installed();
    sts2_content::relics::dispatch::ensure_installed();
    let mut state = CombatState {
        game_version: version,
        ..CombatState::default()
    };
    state.player.current_hp = 100;
    state.player.max_hp = 100;
    state.round = 1;
    let _ = state.init_player_creature();
    let enemy = state.spawn_enemy(MonsterKind::Nibbit);
    state.phase = CombatPhase::EnemyTurnExec;
    state.relics.push(sts2_core::Relic {
        id: NonZeroU32::new(1).expect("nz"),
        kind: RelicKind::EmotionChip,
        counter: 0,
        is_wax: false,
        is_melted: false,
    });
    (state, enemy)
}

fn give_gambit(state: &mut CombatState) {
    let pid = NonZeroU32::new(5000).expect("nz");
    state.powers.push(Power::new(pid, PowerKind::TheGambit, 1));
    state.player.powers.push(PowerUid(pid));
}

fn chip_active(state: &CombatState) -> bool {
    let chip = state
        .relics
        .iter()
        .find(|r| r.kind == RelicKind::EmotionChip)
        .expect("chip");
    sts2_core::relic_effects::emotion_chip::status_active(chip.counter)
}

/// The enemy hits the player for 6 unblocked (a powered attack).
fn enemy_hits_player(state: &mut CombatState, enemy: CreatureUid) {
    let _ = sts2_core::combat_loop::apply_damage_to_player(
        state,
        CreatureRef::Enemy(enemy),
        6,
        ValueProps::MOVE,
        None,
    );
}

#[test]
fn a_hit_that_costs_hp_lights_emotion_chip() {
    for v in [
        GameVersion::V0_111_0,
        GameVersion::V0_113_0,
        GameVersion::V0_114_0,
    ] {
        let (mut s, enemy) = fresh(v);
        enemy_hits_player(&mut s, enemy);
        assert_eq!(s.player.current_hp, 94, "{v:?}");
        assert!(
            chip_active(&s),
            "{v:?}: the chip lights on a hit that cost HP"
        );
    }
}

#[test]
fn a_gambit_kill_leaves_emotion_chip_unlit() {
    for v in [
        GameVersion::V0_111_0,
        GameVersion::V0_113_0,
        GameVersion::V0_114_0,
    ] {
        let (mut s, enemy) = fresh(v);
        give_gambit(&mut s);
        enemy_hits_player(&mut s, enemy);
        assert_eq!(s.player.current_hp, 0, "{v:?}: The Gambit kills");
        assert!(s.is_over && !s.player_won, "{v:?}: the combat is lost");
        assert!(
            !chip_active(&s),
            "{v:?}: the dead player's relics are off the walk, the chip stays normal"
        );
    }
}

fn red_skull_lit(state: &CombatState) -> bool {
    let skull = state
        .relics
        .iter()
        .find(|r| r.kind == RelicKind::RedSkull)
        .expect("red skull");
    skull.counter == 1
}

#[test]
fn a_gambit_kill_above_half_hp_lights_red_skull() {
    for v in [
        GameVersion::V0_111_0,
        GameVersion::V0_113_0,
        GameVersion::V0_114_0,
    ] {
        let (mut s, enemy) = fresh(v);
        s.relics.push(sts2_core::Relic {
            id: NonZeroU32::new(2).expect("nz"),
            kind: RelicKind::RedSkull,
            counter: 0,
            is_wax: false,
            is_melted: false,
        });
        give_gambit(&mut s);
        enemy_hits_player(&mut s, enemy);
        assert_eq!(s.player.current_hp, 0, "{v:?}: The Gambit kills");
        assert!(
            red_skull_lit(&s),
            "{v:?}: the 0-HP change lit Red Skull before the death"
        );
    }
}

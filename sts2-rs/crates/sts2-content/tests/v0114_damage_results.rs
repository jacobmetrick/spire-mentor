//! v0.114.0's `DamageResults` refactor of `CreatureCmd.Damage` (GH #1930):
//! the orderings it changed against v0.113.1, each pinned on `V0_114_0` and
//! checked unchanged on `V0_113_0`. Expected values are read off the
//! decomps (`Commands/CreatureCmd.cs`, `Entities.Creatures/DamageResults.cs`),
//! not off the engine.

use std::num::NonZeroU32;

use sts2_core::hooks::{CreatureRef, ValueProps};
use sts2_core::{
    CombatPhase, CombatState, CreatureUid, GameVersion, MonsterKind, Power, PowerKind, PowerUid,
};

const V113: GameVersion = GameVersion::V0_113_0;
const V114: GameVersion = GameVersion::V0_114_0;

/// A 100-HP player in the play phase and one Nibbit (`hp` HP, no block).
fn fresh(version: GameVersion, enemy_hp: i32) -> (CombatState, CreatureUid) {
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
    let c = creature_mut(&mut state, enemy);
    c.current_hp = enemy_hp;
    c.max_hp = enemy_hp;
    c.block = 0;
    state.phase = CombatPhase::PlayerPlayPhase;
    (state, enemy)
}

fn creature_mut(state: &mut CombatState, uid: CreatureUid) -> &mut sts2_core::Creature {
    state
        .creatures
        .iter_mut()
        .find(|c| c.id == uid.0)
        .expect("creature")
}

fn hp(state: &CombatState, uid: CreatureUid) -> i32 {
    state
        .creatures
        .iter()
        .find(|c| c.id == uid.0)
        .expect("creature")
        .current_hp
}

fn next_power_id(state: &CombatState) -> NonZeroU32 {
    let max = state.powers.iter().map(|p| p.id.get()).max().unwrap_or(0);
    NonZeroU32::new(max + 1000).expect("nz")
}

fn add_creature_power(state: &mut CombatState, uid: CreatureUid, kind: PowerKind, amount: i32) {
    let pid = next_power_id(state);
    state.powers.push(Power::new(pid, kind, amount));
    creature_mut(state, uid).powers.push(PowerUid(pid));
}

fn add_player_power(state: &mut CombatState, kind: PowerKind, amount: i32) {
    let pid = next_power_id(state);
    state.powers.push(Power::new(pid, kind, amount));
    state.player.powers.push(PowerUid(pid));
}

fn add_relic(state: &mut CombatState, kind: sts2_core::RelicKind) {
    let id = NonZeroU32::new(u32::try_from(state.relics.len() + 1).expect("u32")).expect("nz");
    state.relics.push(sts2_core::Relic {
        id,
        kind,
        counter: 0,
        is_wax: false,
        is_melted: false,
    });
}

fn relic_counter(state: &CombatState, kind: sts2_core::RelicKind) -> i32 {
    state
        .relics
        .iter()
        .find(|r| r.kind == kind)
        .expect("relic")
        .counter
}

// ── 1. The hit is worked out before Thorns ──────────────────────────────

/// v0.114.0 `GetDamageResults` (CreatureCmd.cs:312) runs every `ModifyHpLost`
/// stage before `BeforeDamageReceived` (:334). The player has Thorns 5 and
/// Beating Remnant (20 HP a turn); a 3-HP Explosive(15) Nibbit hits for 18.
/// Thorns kills it and the explosion costs the player 15. v0.114.0 capped
/// the hit against the 20 still allowed before the explosion, so all 18
/// land (33 lost); v0.113.1 capped it afterwards, at the 5 left (20 lost).
#[test]
fn the_hit_is_capped_before_the_thorns_reflect_on_v0114() {
    for (v, lost) in [(V114, 33), (V113, 20)] {
        let (mut s, enemy) = fresh(v, 3);
        add_relic(&mut s, sts2_core::RelicKind::BeatingRemnant);
        add_player_power(&mut s, PowerKind::Thorns, 5);
        add_creature_power(&mut s, enemy, PowerKind::Explosive, 15);
        s.phase = CombatPhase::EnemyTurnExec;
        let _ = sts2_core::combat_loop::apply_damage_to_player(
            &mut s,
            CreatureRef::Enemy(enemy),
            18,
            ValueProps::MOVE,
            None,
        );
        assert_eq!(hp(&s, enemy), 0, "{v:?}: the reflect kills");
        assert_eq!(100 - s.player.current_hp, lost, "{v:?}");
    }
}

/// The same precompute on an enemy target: its `DamageResult` is fixed
/// before Thorns. A 10-HP Nibbit with Thorns 3 takes a 9-damage hit from a
/// player holding Inferno 6: the reflect costs the player HP on their turn,
/// so Inferno hits the Nibbit for 6 before the hit lands. v0.114.0's result
/// is the dry run against 10 HP (9 lost, not lethal, no overkill), and the
/// Nibbit ends at 0 either way; v0.113.1 computed it against the 4 HP left.
#[test]
fn an_enemy_hit_reports_the_precomputed_result_on_v0114() {
    for (v, hp_loss, killed, overkill) in [(V114, 9, false, 0), (V113, 4, true, 5)] {
        let (mut s, enemy) = fresh(v, 10);
        add_creature_power(&mut s, enemy, PowerKind::Thorns, 3);
        add_player_power(&mut s, PowerKind::Inferno, 6);
        let out = sts2_core::damage::apply_damage_full(
            &mut s,
            CreatureRef::Player,
            enemy,
            9,
            ValueProps::MOVE,
            None,
        );
        assert_eq!(s.player.current_hp, 97, "{v:?}: Thorns reflected 3");
        assert_eq!(hp(&s, enemy), 0, "{v:?}");
        assert_eq!(out.hp_loss, hp_loss, "{v:?}");
        assert_eq!(out.was_target_killed, killed, "{v:?}");
        assert_eq!(out.overkill, overkill, "{v:?}");
    }
}

// ── 2. The redirect results come after the original's ───────────────────

/// v0.114.0 `DamageResults.AllResults()` (DamageResults.cs:64-100) yields
/// the original target's result before the Osty's unblocked redirect, and
/// `CreatureCmd.Damage`'s results loop (CreatureCmd.cs:398-431) runs each
/// result's hooks in that order. A 10-damage hit with a 5-HP Osty soaking
/// half: the player's Flame Barrier 4 (`AfterDamageReceived`) now answers
/// before the Osty's `AfterCurrentHpChanged` fires Necro Mastery's 5, so the
/// dealer's Buffer 1 eats the Flame Barrier. v0.113.1 ran the Osty's result
/// first: the Buffer ate Necro Mastery's 5 and Flame Barrier's 4 landed.
#[test]
fn the_players_result_hooks_run_before_the_ostys_on_v0114() {
    for (v, enemy_lost) in [(V114, 5), (V113, 4)] {
        let (mut s, enemy) = fresh(v, 100);
        let pet = s.summon_osty(5).expect("Osty summoned");
        add_player_power(&mut s, PowerKind::NecroMastery, 1);
        add_player_power(&mut s, PowerKind::FlameBarrier, 4);
        add_creature_power(&mut s, enemy, PowerKind::Buffer, 1);
        s.phase = CombatPhase::EnemyTurnExec;
        let _ = sts2_core::combat_loop::apply_damage_to_player(
            &mut s,
            CreatureRef::Enemy(enemy),
            10,
            ValueProps::MOVE,
            None,
        );
        assert_eq!(hp(&s, pet), 0, "{v:?}: the Osty soaks 5");
        assert_eq!(s.player.current_hp, 95, "{v:?}: the player takes the rest");
        assert_eq!(100 - hp(&s, enemy), enemy_lost, "{v:?}");
    }
}

// ── 4. A pet's owner gets a block-only result ────────────────────────────

/// Thorns 5 reflected onto the player's attacking 10-HP Osty, with the
/// player holding `block` and Emotion Chip. Returns the player's block, the
/// Osty's HP and whether the chip armed.
fn thorns_onto_osty(v: GameVersion, block: i32) -> (i32, i32, bool) {
    let (mut s, enemy) = fresh(v, 100);
    let pet = s.summon_osty(10).expect("Osty summoned");
    add_relic(&mut s, sts2_core::RelicKind::EmotionChip);
    add_creature_power(&mut s, enemy, PowerKind::Thorns, 5);
    s.player.block = block;
    s.sync_creature_block_from_player();
    let _ = sts2_core::damage::apply_damage_full(
        &mut s,
        CreatureRef::Enemy(pet),
        enemy,
        6,
        ValueProps::MOVE,
        None,
    );
    assert_eq!(hp(&s, enemy), 94, "{v:?}: the Osty hits");
    (
        s.player.block,
        hp(&s, pet),
        relic_counter(&s, sts2_core::RelicKind::EmotionChip) != 0,
    )
}

/// v0.114.0 `GetDamageResults` gives a pet's owner its own `DamageResult`
/// for the block it lends the pet (`blockRedirect`, CreatureCmd.cs:543-559),
/// recorded in the history like any result (:340). With 3 block the block
/// takes 3 and the Osty 2, so the player's result is not fully blocked
/// (`WasFullyBlocked` needs the Osty's HP loss to be 0) and Emotion Chip
/// arms for the next turn. v0.113.1 gave the player no result.
#[test]
fn a_pets_owner_records_a_block_only_result_on_v0114() {
    assert_eq!(thorns_onto_osty(V114, 3), (0, 8, true));
    assert_eq!(thorns_onto_osty(V113, 3), (0, 8, false));
    // No block lent at all is still a result (not fully blocked: nothing
    // was blocked and the pet holds no block).
    assert_eq!(thorns_onto_osty(V114, 0), (0, 5, true));
    assert_eq!(thorns_onto_osty(V113, 0), (0, 5, false));
}

/// The block-only result is fully blocked when the block took the whole hit:
/// the chip stays quiet on both builds.
#[test]
fn a_fully_lent_block_does_not_arm_emotion_chip() {
    assert_eq!(thorns_onto_osty(V114, 8), (3, 10, false));
    assert_eq!(thorns_onto_osty(V113, 8), (3, 10, false));
}

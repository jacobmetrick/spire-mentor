//! Relic hook timing and shape fixes from the 2026-11-30 port audit
//! (parent GH #2074): each test drives a relic through the engine with the
//! content listeners installed and pins the C# behaviour.

use smallvec::SmallVec;
use std::num::NonZeroU32;

use sts2_core::cards::CardId;
use sts2_core::potions::CharacterId;
use sts2_core::{
    CardUid, CombatPhase, CombatState, Creature, CreatureUid, GameVersion, IntentHistory,
    MonsterId, MonsterKind, Power, PowerKind, PowerUid, Relic, RelicKind,
};

const VERSIONS: [GameVersion; 3] = [
    GameVersion::V0_111_0,
    GameVersion::V0_113_0,
    GameVersion::V0_114_0,
];

fn install() {
    sts2_content::cards::dispatch::install_default_registry();
    sts2_content::relics::dispatch::ensure_installed();
    sts2_content::potions::dispatch::ensure_installed();
    sts2_core::register_card_factory(sts2_content::cards::spec_index::card_pod_from_id);
}

/// One Nibbit at `enemy_hp`, a player at 80/80 in the play phase holding
/// `relics`.
fn fresh(
    version: GameVersion,
    character: CharacterId,
    enemy_hp: i32,
    relics: &[RelicKind],
) -> CombatState {
    install();
    let mut state = CombatState {
        game_version: version,
        rng: sts2_core::dotnet_rng::Rng::new(7),
        run_rng: sts2_core::run_rng_set::RunRngSet::new(7),
        ..CombatState::default()
    };
    let id = NonZeroU32::new(1).expect("nz");
    state.creatures.push(Creature {
        id,
        current_hp: enemy_hp,
        max_hp: enemy_hp,
        block: 0,
        powers: SmallVec::new(),
        species: Some(MonsterKind::Nibbit),
        intent: None,
        intent_history: IntentHistory::default(),
        monster_id: MonsterId("Nibbit"),
        ai: None,
    });
    state.enemy_uids.push(CreatureUid(id));
    state.player.character = Some(character);
    state.player.current_hp = 80;
    state.player.max_hp = 80;
    state.player.energy = 3;
    state.player.max_energy = 3;
    let _ = state.init_player_creature();
    state.phase = CombatPhase::PlayerPlayPhase;
    state.round = 1;
    for (i, &kind) in relics.iter().enumerate() {
        state.relics.push(Relic {
            id: NonZeroU32::new(u32::try_from(i + 1).expect("u32")).expect("nz"),
            kind,
            counter: kind.initial_counter(),
            is_wax: false,
            is_melted: false,
        });
    }
    state
}

fn add_player_power(state: &mut CombatState, raw: u32, kind: PowerKind, amount: i32) {
    let pid = NonZeroU32::new(raw).expect("nz");
    state.powers.push(Power::new(pid, kind, amount));
    state.player.powers.push(PowerUid(pid));
}

fn add_card(state: &mut CombatState, card_id: CardId) -> CardUid {
    let mut card = sts2_core::lookup_card_factory()
        .and_then(|f| f(card_id, false))
        .expect("card factory has the card");
    let uid = CardUid::new(u32::try_from(state.cards.len() + 1).expect("fits")).expect("nz");
    card.uid = uid;
    state.cards.push(card);
    uid
}

fn relic_counter(state: &mut CombatState, kind: RelicKind) -> &mut i32 {
    &mut state
        .relics
        .iter_mut()
        .find(|r| r.kind == kind)
        .expect("relic")
        .counter
}

fn enemy_hp(state: &CombatState) -> i32 {
    state.creatures[0].current_hp
}

// ── Galactic Dust: one GainBlock per spend (GH #2056) ────────────────────

/// C# `GalacticDust.AfterStarsSpent` (GalacticDust.cs:88-99, all builds):
/// a spend that takes the tally from 5 to 20 is ONE unpowered
/// `GainBlock(20)`, so Juggernaut hits once.
#[test]
fn galactic_dust_grants_one_block_gain_per_spend() {
    for version in VERSIONS {
        let mut state = fresh(
            version,
            CharacterId::Regent,
            100,
            &[RelicKind::GalacticDust],
        );
        *relic_counter(&mut state, RelicKind::GalacticDust) = 5;
        add_player_power(&mut state, 50, PowerKind::Juggernaut, 5);
        state.player.stars = 15;
        let spent = state.spend_stars(15);
        assert_eq!(spent, 15);
        assert_eq!(state.player.block, 20, "{version:?}: 20 Block in all");
        assert_eq!(
            *relic_counter(&mut state, RelicKind::GalacticDust),
            0,
            "{version:?}"
        );
        assert_eq!(
            enemy_hp(&state),
            95,
            "{version:?}: one AfterBlockGained, one Juggernaut hit"
        );
    }
}

// ── Pael's Flesh: +1 max energy at the turn-start reset (GH #2058) ───────

/// C# `PaelsFlesh.ModifyMaxEnergy` (PaelsFlesh.cs:37-48) adds 1 from turn 3,
/// so the reset in `SetupPlayerTurn` fills 4, and the four Voids drawn after
/// it take that to 0. The port granted the +1 after the draw, clamped at 0
/// first and ended on 1.
#[test]
fn paels_flesh_energy_is_in_the_turn_start_reset() {
    for version in VERSIONS {
        let mut state = fresh(
            version,
            CharacterId::Ironclad,
            100,
            &[RelicKind::PaelsFlesh],
        );
        for _ in 0..4 {
            let uid = add_card(&mut state, CardId::Void);
            state.player.draw.push(uid);
        }
        let uid = add_card(&mut state, CardId::DefendIronclad);
        state.player.draw.push(uid);
        state.round = 3;
        state.player.energy = 0;
        state.phase = CombatPhase::PlayerTurnStart;
        let _ = sts2_core::combat_loop::start_player_turn(&mut state);
        assert_eq!(state.player.hand.len(), 5, "{version:?}: the hand drew");
        assert_eq!(
            state.player.max_energy, 4,
            "{version:?}: MaxEnergy counts it"
        );
        assert_eq!(
            state.player.energy, 0,
            "{version:?}: 4 at the reset, then four Voids"
        );
    }
}

/// Before turn 3 Pael's Flesh adds nothing.
#[test]
fn paels_flesh_adds_nothing_before_turn_three() {
    for round in [1_u16, 2] {
        let mut state = fresh(
            GameVersion::V0_111_0,
            CharacterId::Ironclad,
            100,
            &[RelicKind::PaelsFlesh],
        );
        for _ in 0..5 {
            let uid = add_card(&mut state, CardId::DefendIronclad);
            state.player.draw.push(uid);
        }
        state.round = round;
        state.phase = CombatPhase::PlayerTurnStart;
        let _ = sts2_core::combat_loop::start_player_turn(&mut state);
        assert_eq!(state.player.max_energy, 3, "turn {round}");
        assert_eq!(state.player.energy, 3, "turn {round}");
    }
}

// ── Red Skull: an enemy's HP change re-checks the threshold (GH #2065) ───

/// Red Skull applied at 40/80. Brightest Flame's kind of max-HP loss (40/78,
/// no damage since 40 <= 78) lifts the player above half without a re-check.
/// C# `RedSkull.AfterCurrentHpChanged` (RedSkull.cs:59-65) runs on any
/// creature's HP change, so the next unblocked hit on the enemy removes the
/// +3 Strength; a fully blocked one does not.
#[test]
fn red_skull_rechecks_on_an_enemy_hp_change() {
    for version in VERSIONS {
        let mut state = fresh(version, CharacterId::Ironclad, 100, &[RelicKind::RedSkull]);
        let player = state.player.creature_uid.expect("player");
        // 40/80: at half, so the combat-start probe applies +3.
        state.player.current_hp = 40;
        state.sync_player_creature();
        let _ = sts2_core::relic_effects::dispatch_before_combat_start(&mut state);
        assert_eq!(
            state.player_power_amount(PowerKind::Strength),
            3,
            "{version:?}: at half HP Red Skull applies +3"
        );
        let enemy = state.enemy_uids[0];
        let _ = state.creature_lose_max_hp(player, 2);
        assert_eq!((state.player.current_hp, state.player.max_hp), (40, 78));
        assert_eq!(
            state.player_power_amount(PowerKind::Strength),
            3,
            "{version:?}: no HP changed, no re-check yet"
        );
        state.creatures[0].block = 50;
        let _ = sts2_core::card_effects::deal_damage_player_to_enemy(&mut state, enemy, 5);
        assert_eq!(
            state.player_power_amount(PowerKind::Strength),
            3,
            "{version:?}: a fully blocked hit changes no HP"
        );
        state.creatures[0].block = 0;
        let _ = sts2_core::card_effects::deal_damage_player_to_enemy(&mut state, enemy, 5);
        assert_eq!(
            state.player_power_amount(PowerKind::Strength),
            0,
            "{version:?}: the enemy's HP change re-checks 40 > 39"
        );
    }
}

// ── Mummified Hand reads the live base cost (GH #2048) ───────────────────

/// Tezcatara's Ember sets a Strike's `_base` to 0 (`UpgradeBy(-base)`). With
/// no hand card costing anything now (pools 1 and 2 empty), C#'s pool 3
/// (`GetWithModifiers(None) > 0`, MummifiedHand.cs:32) holds only the 2-cost
/// card made free this turn, so every roll lands on it. The port read the
/// printed cost and also offered the Ember Strike.
#[test]
fn mummified_hand_leaves_an_ember_card_out_of_the_favorable_pool() {
    for seed in 0..16 {
        let mut state = fresh(
            GameVersion::V0_111_0,
            CharacterId::Ironclad,
            100,
            &[RelicKind::MummifiedHand],
        );
        state.run_rng = sts2_core::run_rng_set::RunRngSet::new(seed);
        let ember = add_card(&mut state, CardId::StrikeIronclad);
        let idx = usize::try_from(ember.0.get() - 1).expect("idx");
        state.cards[idx].cost.upgrade_by(-1);
        assert_eq!(state.cards[idx].base_cost(), 0);
        state.player.hand.push(ember);
        let costly = add_card(&mut state, CardId::Bludgeon);
        let idx2 = usize::try_from(costly.0.get() - 1).expect("idx");
        assert!(state.cards[idx2].base_cost() > 0);
        state.cards[idx2].cost.set_this_turn(0, false);
        state.player.hand.push(costly);
        let power = add_card(&mut state, CardId::Inflame);
        let card = &state.cards[usize::try_from(power.0.get() - 1).expect("idx")];
        let ctx = sts2_core::relic_effects::CardEventCtx {
            card_id: card.card_id,
            card_uid: Some(power),
            target: None,
            card_tags: card.tags,
            energy_spent: 0,
        };
        let _ = sts2_core::relic_effects::dispatch_after_card_played(&mut state, &ctx);
        let free = |uid: CardUid| {
            sts2_core::card_by_uid(&state.cards, uid)
                .expect("card")
                .cost
                .has(sts2_core::LocalCostMod::FREE_THIS_TURN)
        };
        assert!(free(costly), "seed {seed}: the 2-cost card is freed");
        assert!(!free(ember), "seed {seed}: the Ember Strike is not");
    }
}

//! Anger and Outrage add a copy of themselves made by C# `CardModel.CreateClone`
//! (`Cards/Anger.cs`, `Cards/Outrage.cs`), so the copy is a clone (`IsClone`):
//! `Card::is_clone`, `generated_in_combat` = `GENERATED_AS_CLONE` in the combat
//! dump. Playback's combat loader reads that mark to give a loaded copy the
//! deck card's `FloorAddedToDeck`, which `CreateClone` keeps; a card generated
//! fresh (mark 1) keeps the floor it was made on (Cairn v0.111 sweep, Armaments
//! room P8XD f31).

use smallvec::SmallVec;
use std::num::NonZeroU32;

use sts2_content::cards::dispatch as content_dispatch;
use sts2_content::cards::v0111::card_pod_for;
use sts2_core::cards::{CardId, GENERATED_AS_CLONE};
use sts2_core::potions::CharacterId;
use sts2_core::{
    CardUid, CombatPhase, CombatState, Creature, CreatureUid, GameVersion, IntentHistory,
    MonsterId, MonsterKind,
};

fn fresh(version: GameVersion) -> CombatState {
    content_dispatch::ensure_installed();
    sts2_content::relics::dispatch::ensure_installed();
    let mut state = CombatState {
        game_version: version,
        ..CombatState::default()
    };
    let id = NonZeroU32::new(1).expect("nz");
    state.creatures.push(Creature {
        id,
        current_hp: 100,
        max_hp: 100,
        block: 0,
        powers: SmallVec::new(),
        species: Some(MonsterKind::Nibbit),
        intent: None,
        intent_history: IntentHistory::default(),
        monster_id: MonsterId("Nibbit"),
        ai: None,
    });
    state.enemy_uids.push(CreatureUid(id));
    state.player.current_hp = 80;
    state.player.max_hp = 80;
    state.player.energy = 5;
    state.player.max_energy = 3;
    state.player.character = Some(CharacterId::Ironclad);
    let _ = state.init_player_creature();
    state.phase = CombatPhase::PlayerPlayPhase;
    state
}

/// Plays `id` from hand at the enemy; returns the state afterwards and the
/// played card's uid.
fn play(version: GameVersion, id: CardId) -> (CombatState, CardUid) {
    let mut state = fresh(version);
    let uid = CardUid::new(1).expect("nz");
    let mut card = card_pod_for(id, false, version).expect("spec");
    card.uid = uid;
    state.cards.push(card);
    state.player.hand.push(uid);
    let _ = sts2_core::combat_loop::play_card(&mut state, 0, Some(0));
    (state, uid)
}

fn assert_copy_is_clone(version: GameVersion, id: CardId) {
    let (state, played) = play(version, id);
    let copies: Vec<_> = state
        .player
        .discard
        .iter()
        .filter(|&&u| u != played)
        .map(|&u| state.cards.iter().find(|c| c.uid == u).expect("card"))
        .collect();
    assert_eq!(
        copies.len(),
        1,
        "{id:?} {version:?}: one copy in the discard pile"
    );
    let copy = copies[0];
    assert_eq!(copy.card_id, id);
    assert!(
        copy.is_clone(),
        "{id:?} {version:?}: the copy is a CreateClone clone"
    );
    assert_eq!(
        copy.combat_var(sts2_core::cards::VarKey::GeneratedInCombat),
        GENERATED_AS_CLONE
    );
    let original = state
        .cards
        .iter()
        .find(|c| c.uid == played)
        .expect("played");
    assert!(!original.is_clone(), "the played card itself is no clone");
}

#[test]
fn anger_copy_is_a_clone() {
    for version in [
        GameVersion::V0_111_0,
        GameVersion::V0_113_0,
        GameVersion::V0_114_0,
    ] {
        assert_copy_is_clone(version, CardId::Anger);
    }
}

#[test]
fn outrage_copy_is_a_clone() {
    assert_copy_is_clone(GameVersion::V0_111_0, CardId::Outrage);
}

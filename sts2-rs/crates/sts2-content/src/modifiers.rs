//! The content half of run modifiers ([`sts2_core::modifiers`]): what a
//! modifier does at run creation and at Neow.

use sts2_core::cards::Card;
use sts2_core::modifiers::{
    Modifier, ALL_STAR_CARDS, DEADLY_EVENTS_ELITE_ODDS, SEALED_DECK_CARDS, SEALED_DECK_PICKS,
};
use sts2_core::runstate::{CardRewardGenerationOptions, RunState};
use sts2_core::RelicId;

/// The modifier whose Neow option is on offer: C# `Neow.GenerateNeowModifiers`
/// lists the modifiers' options in the run's order and offers the first; each
/// one taken offers the next (`OnModifierOptionSelected`). Neow's event page
/// counts the options taken (a Blitz Neow's own option is page 0, so its
/// modifier options start at page 1).
#[must_use]
pub fn neow_option(state: &RunState) -> Option<Modifier> {
    let taken = usize::from(state.event_state.page)
        .saturating_sub(usize::from(state.game_mode.is_blitz()));
    state
        .modifiers
        .iter()
        .copied()
        .filter(|m| m.has_neow_option())
        .nth(taken)
}

/// Take a modifier's Neow option.
pub fn take_neow_option(state: &mut RunState, modifier: Modifier) {
    match modifier {
        Modifier::SealedDeck => sealed_deck_choose_cards(state),
        Modifier::AllStar => all_star_obtain_cards(state),
        Modifier::Flight
        | Modifier::Terminal
        | Modifier::DeadlyEvents
        | Modifier::BigGameHunter => {}
    }
}

/// The run-creation half of the modifiers (C# `ModifierModel.OnRunCreated`
/// -> `AfterRunCreated`, which `RunManager.InitializeNewRun` calls after the
/// relic grab bags are populated). `DeadlyEvents.AfterRunCreated`
/// (`Models.Modifiers/DeadlyEvents.cs`): Juzu Bracelet leaves the player's
/// and the shared grab bags, and a `?` room's Elite odds become 0.1, current
/// and base. (`SealedDeck`'s deck clear is `RunManager::with_modifiers`.)
pub fn after_run_created(state: &mut RunState) {
    if state.has_modifier(Modifier::DeadlyEvents) {
        state.remove_relic_from_grab_bags(RelicId::JuzuBracelet);
        let odds = &mut state.unknown_map_point_odds;
        odds.current
            .insert(sts2_core::runstate::RoomType::Elite, DEADLY_EVENTS_ELITE_ODDS);
        odds.set_base_odds(sts2_core::runstate::RoomType::Elite, DEADLY_EVENTS_ELITE_ODDS);
    }
}

/// C# `AllStar.ObtainCards` (`Models.Modifiers/AllStar.cs`, v0.111.0 to
/// v0.114.0): five times, `CardFactory.CreateForReward(player, 1,
/// ForNonCombatWithUniformOdds([ColorlessCardPool]).WithFlags(
/// NoRarityModification | NoCardPoolModifications))`, then
/// `CardPileCmd.Add(card, Deck)`. The Neow `Rng` it is handed goes unused:
/// the options carry no `RngOverride`, so each card is one `NextItem` on
/// `PlayerRng.Rewards` over the colorless pool minus Basic and Ancient cards
/// (uniform odds roll no rarity; `ForNonCombatWithUniformOdds` stamps
/// `NoUpgradeRoll`). Each call has its own empty blacklist, so the five can
/// repeat.
pub fn all_star_obtain_cards(state: &mut RunState) {
    for _ in 0..ALL_STAR_CARDS {
        let Some(card) = crate::cards::spec_index::roll_uniform_colorless_card(state) else {
            break;
        };
        state.add_card_to_deck_with_hooks(card, sts2_core::relic_effects::AddSource::Other);
    }
}

/// C# `SealedDeck.ChooseCards` (`Models.Modifiers/SealedDeck.cs`, v0.114.0):
/// `CardFactory.CreateForReward(player, 30, new CardCreationOptions(
/// [Character.CardPool], Other, RegularEncounter).WithFlags(NoUpgradeRoll |
/// ForceRarityOddsChange | IsCardReward))` on `PlayerRng.Rewards`, so per card
/// a pity-moving rarity roll (`CardRarityOdds.Roll`, forced by
/// `ForceRarityOddsChange`) and a pick, no upgrade roll; then a mandatory pick
/// of exactly ten (`FromSimpleGridForRewards`, not cancelable), added to the
/// deck; then Pandora's Box leaves the player's and the shared grab bags.
///
/// The options stay in roll order. `CompareCards` (rarity, then the localized
/// title) is only the selector's display order (`CardSelectorPrefs.Comparison`);
/// unlike Blitz's `OrderBy`, the list itself isn't sorted, and the player's
/// choice indexes it in roll order (confirmed on N5WQALPVD6BR, v0.114.0).
pub fn sealed_deck_choose_cards(state: &mut RunState) {
    let character = state.character_id;
    let opts = CardRewardGenerationOptions {
        context: "regular",
        num_cards: SEALED_DECK_CARDS as u8,
        roll_upgrade: false,
        card_creation_source: "other",
        ..CardRewardGenerationOptions::default()
    };
    let cards: Vec<Card> = crate::cards::spec_index::roll_card_reward_cards(state, opts, character);
    let pick = SEALED_DECK_PICKS.min(cards.len());
    if pick > 0 {
        state.pending_card_grants.push(sts2_core::runstate::PendingCardGrant {
            options: cards,
            pick,
            min_pick: pick,
        });
    }
    state.remove_relic_from_grab_bags(RelicId::PandorasBox);
}

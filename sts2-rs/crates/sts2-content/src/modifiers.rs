//! The content half of run modifiers ([`sts2_core::modifiers`]): what a
//! modifier does at Neow.

use sts2_core::cards::Card;
use sts2_core::modifiers::{Modifier, SEALED_DECK_CARDS, SEALED_DECK_PICKS};
use sts2_core::runstate::{CardRewardGenerationOptions, RunState};
use sts2_core::RelicId;

/// The modifier whose Neow option is on offer: C# `Neow.GenerateNeowModifiers`
/// offers the first modifier option, and each one taken offers the next
/// (`OnModifierOptionSelected`). Only SealedDeck has one so far, so this is
/// the run's SealedDeck, if any.
#[must_use]
pub fn neow_option(state: &RunState) -> Option<Modifier> {
    state.modifiers.iter().copied().find(|m| m.has_neow_option())
}

/// Take a modifier's Neow option.
pub fn take_neow_option(state: &mut RunState, modifier: Modifier) {
    match modifier {
        Modifier::SealedDeck => sealed_deck_choose_cards(state),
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

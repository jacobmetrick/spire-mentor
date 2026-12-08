//! The content half of run modifiers ([`sts2_core::modifiers`]): what a
//! modifier does at run creation and at Neow.

use sts2_core::cards::Card;
use sts2_core::modifiers::{
    Modifier, ALL_STAR_CARDS, DEADLY_EVENTS_ELITE_ODDS, DRAFT_REWARDS, DRAFT_REWARD_CARDS,
    INSANITY_CARDS, SEALED_DECK_CARDS, SEALED_DECK_PICKS, SPECIALIZED_COPIES,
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
    let taken =
        usize::from(state.event_state.page).saturating_sub(usize::from(state.game_mode.is_blitz()));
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
        Modifier::Specialized => specialized_obtain_cards(state),
        Modifier::Insanity => insanity_obtain_cards(state),
        Modifier::Draft => draft_offer_rewards(state),
        // No Neow option (`has_neow_option` is false).
        _ => {}
    }
}

/// The run-creation half of the modifiers (C# `ModifierModel.OnRunCreated`
/// -> `AfterRunCreated`, which `RunManager.InitializeNewRun` calls after the
/// relic grab bags are populated). `DeadlyEvents.AfterRunCreated`
/// (`Models.Modifiers/DeadlyEvents.cs`): Juzu Bracelet leaves the player's
/// and the shared grab bags, and a `?` room's Elite odds become 0.1, current
/// and base. (`SealedDeck`'s deck clear is `RunManager::with_modifiers`.)
pub fn after_run_created(state: &mut RunState) {
    after_run_created_inner(state);
    // The run then enters act 1 (`RunManager.EnterAct`), before Neow's room.
    after_act_entered(state);
}

/// The modifiers' `AfterActEntered`. `CursedRun.AfterActEntered`
/// (`Models.Modifiers/CursedRun.cs`): one curse from the curse pool's
/// `CanBeGeneratedByModifiers` cards, `NextItem` on
/// `PlayerRng.NonCombatGeneration` (v0.113.0 on; v0.111.0 drew on
/// `RunState.Rng.Niche`), added to the deck: Neow's Bones' roll.
pub fn after_act_entered(state: &mut RunState) {
    if state.has_modifier(Modifier::CursedRun) {
        if let Some(curse) = crate::relics::neow_relics::roll_neows_bones_curse(state) {
            state.add_card_to_deck_with_hooks(curse, sts2_core::relic_effects::AddSource::Other);
        }
    }
}

fn after_run_created_inner(state: &mut RunState) {
    if state.has_modifier(Modifier::DeadlyEvents) {
        state.remove_relic_from_grab_bags(RelicId::JuzuBracelet);
        let odds = &mut state.unknown_map_point_odds;
        odds.current.insert(
            sts2_core::runstate::RoomType::Elite,
            DEADLY_EVENTS_ELITE_ODDS,
        );
        odds.set_base_odds(
            sts2_core::runstate::RoomType::Elite,
            DEADLY_EVENTS_ELITE_ODDS,
        );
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

/// C# `Specialized.ObtainCards` (`Models.Modifiers/Specialized.cs`, v0.111.0
/// to v0.114.0): one `CardFactory.CreateForReward(player, 1,
/// ForNonCombatWithUniformOdds([Character.CardPool]))` card (one
/// `PlayerRng.Rewards` `NextItem` over the character pool minus Basic and
/// Ancient cards, no rarity or upgrade roll), then five clones of it added to
/// the deck one by one.
pub fn specialized_obtain_cards(state: &mut RunState) {
    let Some(card) = crate::cards::spec_index::roll_uniform_character_card(state) else {
        return;
    };
    for _ in 0..SPECIALIZED_COPIES {
        state.add_card_to_deck_with_hooks(card, sts2_core::relic_effects::AddSource::Other);
    }
}

/// C# `Insanity.ObtainCards` (`Models.Modifiers/Insanity.cs`, v0.111.0 to
/// v0.114.0): thirty times one uniform character-pool card (as
/// [`specialized_obtain_cards`]'s, each with its own empty blacklist, so they
/// can repeat), each added to the deck; then Pandora's Box leaves the
/// player's and the shared grab bags.
pub fn insanity_obtain_cards(state: &mut RunState) {
    for _ in 0..INSANITY_CARDS {
        let Some(card) = crate::cards::spec_index::roll_uniform_character_card(state) else {
            break;
        };
        state.add_card_to_deck_with_hooks(card, sts2_core::relic_effects::AddSource::Other);
    }
    state.remove_relic_from_grab_bags(RelicId::PandorasBox);
}

/// C# `Draft.OfferRewards` (`Models.Modifiers/Draft.cs`, v0.111.0 to
/// v0.114.0): ten `new CardReward(new CardCreationOptions([Character.CardPool],
/// Other, RegularEncounter).WithFlags(NoUpgradeRoll), 3, player) { CanSkip =
/// false }`, each populated and picked in turn: per card a base-odds rarity
/// roll (source `Other`: no pity), a pick, no upgrade roll, all on
/// `PlayerRng.Rewards`. A pick draws nothing, so the ten slates are rolled up
/// front and queued as one-card grants. Then Pandora's Box leaves the grab
/// bags.
pub fn draft_offer_rewards(state: &mut RunState) {
    for _ in 0..DRAFT_REWARDS {
        let mut cards = crate::cards::spec_index::roll_noncombat_card_reward_cards_no_upgrade(
            state,
            DRAFT_REWARD_CARDS,
        );
        let _ = sts2_core::run_effects::dispatch_modify_card_reward_options_late(state, &mut cards);
        if cards.is_empty() {
            continue;
        }
        state
            .pending_card_grants
            .push(sts2_core::runstate::PendingCardGrant {
                options: cards,
                pick: 1,
                min_pick: 1,
            });
    }
    state.remove_relic_from_grab_bags(RelicId::PandorasBox);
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
        state
            .pending_card_grants
            .push(sts2_core::runstate::PendingCardGrant {
                options: cards,
                pick,
                min_pick: pick,
            });
    }
    state.remove_relic_from_grab_bags(RelicId::PandorasBox);
}

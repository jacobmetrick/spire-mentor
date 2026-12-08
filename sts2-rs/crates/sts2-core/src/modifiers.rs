//! Run modifiers (C# `ModifierModel`, `Models.Modifiers/`): the custom-run
//! and daily options a run can be created with. Each one changes the run from
//! its creation on; see each variant for what the engine models.
//!
//! Only the modifiers listed here are modelled. [`Modifier::from_id`] returns
//! `None` for any other, so a host refuses such a run instead of replaying it
//! as a standard one.

/// A run modifier the engine models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modifier {
    /// `SealedDeck` (`Models.Modifiers/SealedDeck.cs`, v0.111.0 to v0.114.0):
    /// `ClearsPlayerDeck`, so the starting deck is emptied when the run is
    /// created (`ModifierModel.OnRunCreated`, before the ascension effects add
    /// Ascender's Bane); Neow offers only this modifier's option, which rolls
    /// thirty card-reward cards and adds the ten the player picks; then
    /// Pandora's Box leaves every relic grab bag.
    SealedDeck,
    /// `Flight` (`Models.Modifiers/Flight.cs`): `ShouldAllowFreeTravel`, so
    /// from a map node the player may move to any node of the next row
    /// (`MapTravel.GetTravelablePointsFrom`), as Winged Boots allow.
    Flight,
    /// `Terminal` (`Models.Modifiers/Terminal.cs`): each time the player
    /// enters a base room (a map room, Neow's, an act's Ancient) they lose 1
    /// max HP, and in a combat room they get 5 Plating.
    Terminal,
    /// `AllStar` (`Models.Modifiers/AllStar.cs`): a Neow option adding five
    /// random colorless cards to the deck.
    AllStar,
    /// `DeadlyEvents` (`Models.Modifiers/DeadlyEvents.cs`): Juzu Bracelet
    /// leaves the grab bags, a `?` room can be an Elite (base odds 0.1), and
    /// an unrolled Treasure's odds grow twice as fast.
    DeadlyEvents,
    /// `BigGameHunter` (`Models.Modifiers/BigGameHunter.cs`):
    /// `ModifyGeneratedMap` rebuilds a standard or Spoils act map with 2.5
    /// times its Elites, placed ignoring the placement rules; an elite
    /// fight's card reward offers only Rare cards, at uniform odds.
    BigGameHunter,
    /// `Specialized` (`Models.Modifiers/Specialized.cs`): a Neow option adding
    /// five copies of one random card of the character's pool.
    Specialized,
    /// `Insanity` (`Models.Modifiers/Insanity.cs`): `ClearsPlayerDeck`; a Neow
    /// option adding thirty random cards of the character's pool; then
    /// Pandora's Box leaves the grab bags.
    Insanity,
    /// `Draft` (`Models.Modifiers/Draft.cs`): `ClearsPlayerDeck`; a Neow
    /// option offering ten unskippable three-card rewards; then Pandora's Box
    /// leaves the grab bags.
    Draft,
    /// `Midas` (`Models.Modifiers/Midas.cs`): a combat's gold rewards are
    /// doubled (`TryModifyRewardsLate`) and rest sites offer no Smith.
    Midas,
    /// `Murderous` (`Models.Modifiers/Murderous.cs`): every creature gets 3
    /// Strength on entering a combat room, and so does each enemy added later.
    Murderous,
    /// `NightTerrors` (`Models.Modifiers/NightTerrors.cs`): a rest heals to
    /// full max HP, then (unless mimicked) costs min(5, max HP - 1) max HP.
    NightTerrors,
    /// `Vintage` (`Models.Modifiers/Vintage.cs`): a Monster room's card
    /// reward becomes a relic reward.
    Vintage,
    /// `Hoarder` (`Models.Modifiers/Hoarder.cs`): each card created into the
    /// deck brings two clones, and the merchant removes no cards.
    Hoarder,
    /// `CursedRun` (`Models.Modifiers/CursedRun.cs`): on entering each act the
    /// player gets one random curse.
    CursedRun,
    /// `CharacterCards` (`Models.Modifiers/CharacterCards.cs`): another
    /// character's pool (its saved `CharacterModel`,
    /// `RunState::character_cards`) joins card rewards and the merchant's
    /// character cards.
    CharacterCards,
}

impl Modifier {
    /// Every modelled modifier.
    pub const ALL: [Self; 16] = [
        Self::SealedDeck,
        Self::Flight,
        Self::Terminal,
        Self::AllStar,
        Self::DeadlyEvents,
        Self::BigGameHunter,
        Self::Specialized,
        Self::Insanity,
        Self::Draft,
        Self::Midas,
        Self::Murderous,
        Self::NightTerrors,
        Self::Vintage,
        Self::Hoarder,
        Self::CursedRun,
        Self::CharacterCards,
    ];

    /// The modifier for a C# model id entry (`"SEALED_DECK"`, with or without
    /// the `MODIFIER.` prefix), or `None` for one the engine doesn't model.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id.strip_prefix("MODIFIER.").unwrap_or(id) {
            "SEALED_DECK" => Some(Self::SealedDeck),
            "FLIGHT" => Some(Self::Flight),
            "TERMINAL" => Some(Self::Terminal),
            "ALL_STAR" => Some(Self::AllStar),
            "DEADLY_EVENTS" => Some(Self::DeadlyEvents),
            "BIG_GAME_HUNTER" => Some(Self::BigGameHunter),
            "SPECIALIZED" => Some(Self::Specialized),
            "INSANITY" => Some(Self::Insanity),
            "DRAFT" => Some(Self::Draft),
            "MIDAS" => Some(Self::Midas),
            "MURDEROUS" => Some(Self::Murderous),
            "NIGHT_TERRORS" => Some(Self::NightTerrors),
            "VINTAGE" => Some(Self::Vintage),
            "HOARDER" => Some(Self::Hoarder),
            "CURSED_RUN" => Some(Self::CursedRun),
            "CHARACTER_CARDS" => Some(Self::CharacterCards),
            _ => None,
        }
    }

    /// The C# model id entry.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::SealedDeck => "SEALED_DECK",
            Self::Flight => "FLIGHT",
            Self::Terminal => "TERMINAL",
            Self::AllStar => "ALL_STAR",
            Self::DeadlyEvents => "DEADLY_EVENTS",
            Self::BigGameHunter => "BIG_GAME_HUNTER",
            Self::Specialized => "SPECIALIZED",
            Self::Insanity => "INSANITY",
            Self::Draft => "DRAFT",
            Self::Midas => "MIDAS",
            Self::Murderous => "MURDEROUS",
            Self::NightTerrors => "NIGHT_TERRORS",
            Self::Vintage => "VINTAGE",
            Self::Hoarder => "HOARDER",
            Self::CursedRun => "CURSED_RUN",
            Self::CharacterCards => "CHARACTER_CARDS",
        }
    }

    /// C# `ClearsPlayerDeck`.
    #[must_use]
    pub const fn clears_player_deck(self) -> bool {
        matches!(self, Self::SealedDeck | Self::Insanity | Self::Draft)
    }

    /// True when the modifier has a Neow option (`GenerateNeowOption` returns
    /// a function).
    #[must_use]
    pub const fn has_neow_option(self) -> bool {
        matches!(
            self,
            Self::SealedDeck | Self::AllStar | Self::Specialized | Self::Insanity | Self::Draft
        )
    }
}

/// `BigGameHunter.ModifyGeneratedMap`: the regenerated map's Elite count is
/// `(int)Math.Round(elites * 2.5f)`, rounding half to even.
pub const BIG_GAME_HUNTER_ELITE_SCALE: f32 = 2.5;
/// `Specialized.ObtainCards`: five copies.
pub const SPECIALIZED_COPIES: usize = 5;
/// `Insanity.ObtainCards`: thirty cards.
pub const INSANITY_CARDS: usize = 30;
/// `Draft.OfferRewards`: ten rewards of three cards.
pub const DRAFT_REWARDS: usize = 10;
/// `Draft.OfferRewards`: `new CardReward(options, 3, player)`.
pub const DRAFT_REWARD_CARDS: usize = 3;
/// `Hoarder.AfterCardChangedPiles`: two clones.
pub const HOARDER_CLONES: usize = 2;
/// `NightTerrors.AfterRestSiteHeal`: at most 5 max HP lost.
pub const NIGHT_TERRORS_MAX_HP_LOSS: i32 = 5;
/// `SealedDeck.ChooseCards`: thirty cards on offer.
pub const SEALED_DECK_CARDS: usize = 30;
/// `AllStar.ObtainCards`: five colorless cards.
pub const ALL_STAR_CARDS: usize = 5;
/// `DeadlyEvents.AfterRunCreated`: a `?` room's Elite odds, current and base.
pub const DEADLY_EVENTS_ELITE_ODDS: f32 = 0.1;
/// `new CardSelectorPrefs(prompt, 10)`, not cancelable: exactly ten are taken.
pub const SEALED_DECK_PICKS: usize = 10;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        assert_eq!(
            Modifier::from_id("MODIFIER.SEALED_DECK"),
            Some(Modifier::SealedDeck)
        );
        assert_eq!(Modifier::from_id("SEALED_DECK"), Some(Modifier::SealedDeck));
        assert_eq!(Modifier::from_id("HEADSTART"), None);
        assert_eq!(Modifier::SealedDeck.id(), "SEALED_DECK");
        for m in Modifier::ALL {
            assert_eq!(Modifier::from_id(m.id()), Some(m));
        }
    }
}

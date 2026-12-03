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
}

impl Modifier {
    /// The modifier for a C# model id entry (`"SEALED_DECK"`, with or without
    /// the `MODIFIER.` prefix), or `None` for one the engine doesn't model.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id.strip_prefix("MODIFIER.").unwrap_or(id) {
            "SEALED_DECK" => Some(Self::SealedDeck),
            _ => None,
        }
    }

    /// The C# model id entry.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::SealedDeck => "SEALED_DECK",
        }
    }

    /// C# `ClearsPlayerDeck`.
    #[must_use]
    pub const fn clears_player_deck(self) -> bool {
        matches!(self, Self::SealedDeck)
    }

    /// True when the modifier has a Neow option (`GenerateNeowOption` returns
    /// a function).
    #[must_use]
    pub const fn has_neow_option(self) -> bool {
        matches!(self, Self::SealedDeck)
    }
}

/// `SealedDeck.ChooseCards`: thirty cards on offer.
pub const SEALED_DECK_CARDS: usize = 30;
/// `new CardSelectorPrefs(prompt, 10)`, not cancelable: exactly ten are taken.
pub const SEALED_DECK_PICKS: usize = 10;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        assert_eq!(Modifier::from_id("MODIFIER.SEALED_DECK"), Some(Modifier::SealedDeck));
        assert_eq!(Modifier::from_id("SEALED_DECK"), Some(Modifier::SealedDeck));
        assert_eq!(Modifier::from_id("DRAFT"), None);
        assert_eq!(Modifier::SealedDeck.id(), "SEALED_DECK");
    }
}

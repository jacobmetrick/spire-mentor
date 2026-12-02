//! Epoch-gated card unlocks — the engine's stand-in for C# `UnlockState`.
//!
//! GH #367. Every character card pool overrides
//! `CardPoolModel.FilterThroughEpochs(UnlockState, cards)` to prune the cards
//! belonging to epochs the save has not revealed, and `GetUnlockedCards`
//! (`CardPoolModel.cs:83-96`) runs that filter before ANY consumer sees the
//! pool — combat generation, card rewards and shop stock alike.
//!
//! sts2-rs had no `UnlockState` concept at all. The implicit assumption was
//! "headless `UnlockState.all`", which is right for the C# oracle (it builds
//! one) and wrong for a live save mid-timeline. The visible symptom was a
//! `combat_card_generation` cursor drift of exactly **mirror = world + 1** on
//! every turn transition where CROSSBOW was owned (37/37 end_turn records on
//! the 2026-08-03 live Regent A1 corpus): `UnstableShuffle` reads `len - 1`
//! ints, so the read count *measures* the pool size, and Regent5Epoch holds
//! exactly one Attack — 29 vs 28. The untyped potion pools drifted by +3, the
//! full epoch size, confirming it independently (Rust 79 vs 76).
//!
//! The registry is process-level, which is the staging the issue calls for:
//! the save's true unlock state is inference at this point, so the live arm
//! installs what it can infer and a wire-carried version follows. The default
//! is EMPTY — nothing locked, i.e. `UnlockState.all` — so the oracle, every
//! training run and every existing test are bit-identical to before.
//!
//! GH #2093: relics and potions are gated the same way.
//! `<Character>RelicPool.GetUnlockedRelics` drops the relics of the
//! character's 3/6 epochs and `SharedRelicPool`'s drops `Relic1-5`'s; the
//! character potion pool is empty until `<Character>4Epoch` is revealed and
//! `SharedPotionPool`'s drops `Potion1-2`'s. The grab bag
//! (`RelicGrabBag.Populate`) and every potion roll (`GetPotionOptions`) read
//! those filtered pools, so a locked relic shifts the up-front shuffle and a
//! locked potion the roll's index.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::RwLock;

use sts2_core::cards::CardId;
use sts2_core::potions::PotionKind;
use sts2_core::relics::RelicId;
use sts2_core::GameVersion;

/// A timeline epoch that gates three cards, relics or potions behind a
/// reveal.
///
/// The full set that any pool's unlock filter consults: per character, three
/// card epochs (positions 2/5/7, `CardPool.FilterThroughEpochs`), two relic
/// epochs (3/6, `RelicPool.GetUnlockedRelics`) and one potion epoch (4,
/// `PotionPool.GetUnlockedPotions`); plus five colorless card epochs, five
/// shared relic epochs and two shared potion epochs. v0.113.0 added The
/// Fool's six. `tests/epochs_match_decomp.rs` pins the table to every
/// `IsEpochRevealed<…>` call in the decomp's card, relic and potion pools and
/// to each epoch's `Cards` / `Relics` / `Potions`, per build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Epoch {
    Ironclad2,
    Ironclad5,
    Ironclad7,
    Silent2,
    Silent5,
    Silent7,
    Defect2,
    Defect5,
    Defect7,
    Regent2,
    Regent5,
    Regent7,
    Necrobinder2,
    Necrobinder5,
    Necrobinder7,
    Fool2,
    Fool5,
    Fool7,
    Colorless1,
    Colorless2,
    Colorless3,
    Colorless4,
    Colorless5,
    Ironclad3,
    Ironclad4,
    Ironclad6,
    Silent3,
    Silent4,
    Silent6,
    Defect3,
    Defect4,
    Defect6,
    Regent3,
    Regent4,
    Regent6,
    Necrobinder3,
    Necrobinder4,
    Necrobinder6,
    Fool3,
    Fool4,
    Fool6,
    Relic1,
    Relic2,
    Relic3,
    Relic4,
    Relic5,
    Potion1,
    Potion2,
}

impl Epoch {
    /// Every epoch, in declaration order.
    pub const ALL: [Self; 48] = [
        Self::Ironclad2,
        Self::Ironclad5,
        Self::Ironclad7,
        Self::Silent2,
        Self::Silent5,
        Self::Silent7,
        Self::Defect2,
        Self::Defect5,
        Self::Defect7,
        Self::Regent2,
        Self::Regent5,
        Self::Regent7,
        Self::Necrobinder2,
        Self::Necrobinder5,
        Self::Necrobinder7,
        Self::Fool2,
        Self::Fool5,
        Self::Fool7,
        Self::Colorless1,
        Self::Colorless2,
        Self::Colorless3,
        Self::Colorless4,
        Self::Colorless5,
        Self::Ironclad3,
        Self::Ironclad4,
        Self::Ironclad6,
        Self::Silent3,
        Self::Silent4,
        Self::Silent6,
        Self::Defect3,
        Self::Defect4,
        Self::Defect6,
        Self::Regent3,
        Self::Regent4,
        Self::Regent6,
        Self::Necrobinder3,
        Self::Necrobinder4,
        Self::Necrobinder6,
        Self::Fool3,
        Self::Fool4,
        Self::Fool6,
        Self::Relic1,
        Self::Relic2,
        Self::Relic3,
        Self::Relic4,
        Self::Relic5,
        Self::Potion1,
        Self::Potion2,
    ];

    /// C# `<Name>Epoch.Id` — the string the save file keys reveals by.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Ironclad2 => "IRONCLAD2_EPOCH",
            Self::Ironclad5 => "IRONCLAD5_EPOCH",
            Self::Ironclad7 => "IRONCLAD7_EPOCH",
            Self::Silent2 => "SILENT2_EPOCH",
            Self::Silent5 => "SILENT5_EPOCH",
            Self::Silent7 => "SILENT7_EPOCH",
            Self::Defect2 => "DEFECT2_EPOCH",
            Self::Defect5 => "DEFECT5_EPOCH",
            Self::Defect7 => "DEFECT7_EPOCH",
            Self::Regent2 => "REGENT2_EPOCH",
            Self::Regent5 => "REGENT5_EPOCH",
            Self::Regent7 => "REGENT7_EPOCH",
            Self::Necrobinder2 => "NECROBINDER2_EPOCH",
            Self::Necrobinder5 => "NECROBINDER5_EPOCH",
            Self::Necrobinder7 => "NECROBINDER7_EPOCH",
            Self::Fool2 => "FOOL2_EPOCH",
            Self::Fool5 => "FOOL5_EPOCH",
            Self::Fool7 => "FOOL7_EPOCH",
            Self::Colorless1 => "COLORLESS1_EPOCH",
            Self::Colorless2 => "COLORLESS2_EPOCH",
            Self::Colorless3 => "COLORLESS3_EPOCH",
            Self::Colorless4 => "COLORLESS4_EPOCH",
            Self::Colorless5 => "COLORLESS5_EPOCH",
            Self::Ironclad3 => "IRONCLAD3_EPOCH",
            Self::Ironclad4 => "IRONCLAD4_EPOCH",
            Self::Ironclad6 => "IRONCLAD6_EPOCH",
            Self::Silent3 => "SILENT3_EPOCH",
            Self::Silent4 => "SILENT4_EPOCH",
            Self::Silent6 => "SILENT6_EPOCH",
            Self::Defect3 => "DEFECT3_EPOCH",
            Self::Defect4 => "DEFECT4_EPOCH",
            Self::Defect6 => "DEFECT6_EPOCH",
            Self::Regent3 => "REGENT3_EPOCH",
            Self::Regent4 => "REGENT4_EPOCH",
            Self::Regent6 => "REGENT6_EPOCH",
            Self::Necrobinder3 => "NECROBINDER3_EPOCH",
            Self::Necrobinder4 => "NECROBINDER4_EPOCH",
            Self::Necrobinder6 => "NECROBINDER6_EPOCH",
            Self::Fool3 => "FOOL3_EPOCH",
            Self::Fool4 => "FOOL4_EPOCH",
            Self::Fool6 => "FOOL6_EPOCH",
            Self::Relic1 => "RELIC1_EPOCH",
            Self::Relic2 => "RELIC2_EPOCH",
            Self::Relic3 => "RELIC3_EPOCH",
            Self::Relic4 => "RELIC4_EPOCH",
            Self::Relic5 => "RELIC5_EPOCH",
            Self::Potion1 => "POTION1_EPOCH",
            Self::Potion2 => "POTION2_EPOCH",
        }
    }

    /// Resolve a C# epoch id (`"REGENT5_EPOCH"`) to its variant, case-
    /// insensitively. `None` for an id this engine does not model.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|e| e.id().eq_ignore_ascii_case(id))
    }

    /// Whether game build `version` has this epoch.
    #[must_use]
    pub const fn exists_in(self, version: GameVersion) -> bool {
        match self {
            Self::Fool2 | Self::Fool3 | Self::Fool4 | Self::Fool5 | Self::Fool6 | Self::Fool7 => {
                version as u8 >= GameVersion::V0_113_0 as u8
            }
            _ => true,
        }
    }

    /// The cards this epoch gates in game build `version` — C#
    /// `<Name>Epoch.Cards`. Three for a card epoch, none for a relic or
    /// potion one.
    #[must_use]
    pub const fn cards(self, version: GameVersion) -> &'static [CardId] {
        match self {
            Self::Ironclad2 => &[CardId::MoltenFist, CardId::CrueltyCard, CardId::Dominate],
            Self::Ironclad5 => &[CardId::Cinder, CardId::PactsEnd, CardId::DrumOfBattleCard],
            Self::Ironclad7 => &[CardId::BloodWall, CardId::TearAsunder, CardId::InfernoCard],
            Self::Silent2 => &[CardId::Snakebite, CardId::BubbleBubble, CardId::Accelerant],
            Self::Silent5 => &[CardId::Reflex, CardId::MasterPlanner, CardId::HandTrick],
            Self::Silent7 => &[
                CardId::HiddenDaggers,
                CardId::BladeOfInk,
                CardId::PhantomBladesCard,
            ],
            Self::Defect2 => &[CardId::LoopCard, CardId::NullCard, CardId::ConsumingShadow],
            Self::Defect5 => &[CardId::Barrage, CardId::FlakCannon, CardId::Smokestack],
            Self::Defect7 => &[CardId::Turbo, CardId::Scavenge, CardId::HelixDrill],
            Self::Regent2 => &[CardId::SpoilsOfBattle, CardId::SwordSage, CardId::Furnace],
            Self::Regent5 => &[CardId::Begone, CardId::Arsenal, CardId::Supermassive],
            Self::Regent7 => &[CardId::Patter, CardId::HeavenlyDrill, CardId::LunarBlast],
            Self::Necrobinder2 => &[CardId::Scourge, CardId::Oblivion, CardId::CountdownCard],
            Self::Necrobinder5 => &[CardId::Afterlife, CardId::Sacrifice, CardId::CalcifyCard],
            Self::Necrobinder7 => &[
                CardId::SculptingStrike,
                CardId::Veilpiercer,
                CardId::BansheesCry,
            ],
            // v0.114.0 `Fool2Epoch.Cards` swapped Quiver for Honing; both
            // stay in the Fool pool in both builds.
            Self::Fool2 if version as u8 >= GameVersion::V0_114_0 as u8 => {
                &[CardId::ArrowStab, CardId::HoningCard, CardId::BlossomShot]
            }
            Self::Fool2 => &[CardId::ArrowStab, CardId::Quiver, CardId::BlossomShot],
            Self::Fool5 => &[CardId::WahTouch, CardId::KiVerseCard, CardId::ChoLimbs],
            Self::Fool7 => &[CardId::SorrowfulStrike, CardId::EnnuiCard, CardId::Growth],
            Self::Colorless1 => &[CardId::Automation, CardId::Entropy, CardId::Catastrophe],
            Self::Colorless2 => &[CardId::EternalArmor, CardId::Jackpot, CardId::PrepTime],
            Self::Colorless3 => &[CardId::Rend, CardId::BeatDown, CardId::Prowess],
            Self::Colorless4 => &[CardId::Alchemize, CardId::NostalgiaCard, CardId::Scrawl],
            Self::Colorless5 => &[CardId::Splash, CardId::Anointed, CardId::CalamityCard],
            _ => &[],
        }
    }

    /// The relics this epoch gates — C# `<Name>Epoch.Relics`, which
    /// `<Character>RelicPool` / `SharedRelicPool.GetUnlockedRelics` drop
    /// while it is unrevealed. Three for a relic epoch, none otherwise. No
    /// build has changed them.
    #[must_use]
    pub const fn relics(self) -> &'static [RelicId] {
        match self {
            Self::Ironclad3 => &[
                RelicId::RedSkull,
                RelicId::PaperPhrog,
                RelicId::RuinedHelmet,
            ],
            Self::Ironclad6 => &[
                RelicId::SelfFormingClay,
                RelicId::CharonsAshes,
                RelicId::DemonTongue,
            ],
            Self::Silent3 => &[
                RelicId::ToughBandages,
                RelicId::PaperKrane,
                RelicId::Tingsha,
            ],
            Self::Silent6 => &[
                RelicId::TwistedFunnel,
                RelicId::SneckoSkull,
                RelicId::HelicalDart,
            ],
            Self::Defect3 => &[
                RelicId::DataDisk,
                RelicId::SymbioticVirus,
                RelicId::Metronome,
            ],
            Self::Defect6 => &[
                RelicId::GoldPlatedCables,
                RelicId::EmotionChip,
                RelicId::PowerCell,
            ],
            Self::Regent3 => &[
                RelicId::FencingManual,
                RelicId::GalacticDust,
                RelicId::LunarPastry,
            ],
            Self::Regent6 => &[RelicId::Regalite, RelicId::MiniRegent, RelicId::OrangeDough],
            Self::Necrobinder3 => &[
                RelicId::BoneFlute,
                RelicId::FuneraryMask,
                RelicId::BookRepairKnife,
            ],
            Self::Necrobinder6 => &[RelicId::IvoryTile, RelicId::BigHat, RelicId::Bookmark],
            Self::Fool3 => &[RelicId::ExerciseMat, RelicId::Fertilizer, RelicId::Ocarina],
            Self::Fool6 => &[
                RelicId::WhittlingKnife,
                RelicId::ConductorsBaton,
                RelicId::Twine,
            ],
            Self::Relic1 => &[
                RelicId::UnsettlingLamp,
                RelicId::IntimidatingHelmet,
                RelicId::ReptileTrinket,
            ],
            Self::Relic2 => &[
                RelicId::BookOfFiveRings,
                RelicId::IceCream,
                RelicId::Kusarigama,
            ],
            Self::Relic3 => &[
                RelicId::VexingPuzzlebox,
                RelicId::RippleBasin,
                RelicId::FestivePopper,
            ],
            Self::Relic4 => &[
                RelicId::MiniatureCannon,
                RelicId::TungstenRod,
                RelicId::WhiteStar,
            ],
            Self::Relic5 => &[
                RelicId::TinyMailbox,
                RelicId::JossPaper,
                RelicId::BeatingRemnant,
            ],
            _ => &[],
        }
    }

    /// The potions this epoch gates — C# `<Name>Epoch.Potions`. A character's
    /// `<Character>4Epoch` holds its whole potion pool, which
    /// `GetUnlockedPotions` empties while it is unrevealed;
    /// `SharedPotionPool` drops `Potion1-2`'s. Three for a potion epoch, none
    /// otherwise. No build has changed them.
    #[must_use]
    pub const fn potions(self) -> &'static [PotionKind] {
        match self {
            Self::Ironclad4 => &[
                PotionKind::BloodPotion,
                PotionKind::SoldiersStew,
                PotionKind::Ashwater,
            ],
            Self::Silent4 => &[
                PotionKind::PoisonPotion,
                PotionKind::GhostInAJar,
                PotionKind::CunningPotion,
            ],
            Self::Defect4 => &[
                PotionKind::FocusPotion,
                PotionKind::EssenceOfDarkness,
                PotionKind::PotionOfCapacity,
            ],
            Self::Regent4 => &[
                PotionKind::StarPotion,
                PotionKind::CosmicConcoction,
                PotionKind::KingsCourage,
            ],
            Self::Necrobinder4 => &[
                PotionKind::PotionOfDoom,
                PotionKind::PotOfGhouls,
                PotionKind::BoneBrew,
            ],
            Self::Fool4 => &[
                PotionKind::PrecisionPotion,
                PotionKind::BottledSong,
                PotionKind::CrystallineEuphoria,
            ],
            Self::Potion1 => &[
                PotionKind::BeetleJuice,
                PotionKind::MazalethsGift,
                PotionKind::DropletOfPrecognition,
            ],
            Self::Potion2 => &[
                PotionKind::PowderedDemise,
                PotionKind::ShipInABottle,
                PotionKind::TouchOfInsanity,
            ],
            _ => &[],
        }
    }
}

/// Cheap "is any card locked?" probe. `false` — the default — means every
/// card pool takes its original memoized path with no filtering work.
static ANY_LOCKED: AtomicBool = AtomicBool::new(false);

/// The same probe for relics and potions, so the unlocked default skips the
/// registry read in the grab bag and every potion roll.
static ANY_ITEM_LOCKED: AtomicBool = AtomicBool::new(false);

/// Bumped on every mutation so pool caches keyed on it rebuild. Starts at 1 so
/// a cache entry can use 0 as "never populated".
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// Everything an unrevealed epoch takes out of a pool.
struct Locked {
    cards: BTreeSet<CardId>,
    relics: BTreeSet<RelicId>,
    potions: BTreeSet<PotionKind>,
}

static LOCKED: RwLock<Locked> = RwLock::new(Locked {
    cards: BTreeSet::new(),
    relics: BTreeSet::new(),
    potions: BTreeSet::new(),
});

fn install(locked: Locked) {
    let any_card = !locked.cards.is_empty();
    let any_item = !locked.relics.is_empty() || !locked.potions.is_empty();
    *LOCKED.write().expect("lock registry poisoned") = locked;
    // Order matters: publish the generation bump before the fast-path flag, so
    // a reader that sees `any_locked() == true` cannot then read a stale
    // generation and serve a cache entry built without the filter.
    GENERATION.fetch_add(1, Ordering::AcqRel);
    ANY_LOCKED.store(any_card, Ordering::Release);
    ANY_ITEM_LOCKED.store(any_item, Ordering::Release);
}

/// Install the process-level lock state as exactly these cards, nothing else
/// locked, replacing any previous state.
///
/// Prefer [`set_locked_epochs`] where the input really is "which epochs has
/// this save revealed" — locking a partial epoch is expressible but has no C#
/// counterpart. Passing an empty slice restores `UnlockState.all`.
pub fn set_locked_cards(ids: &[CardId]) {
    install(Locked {
        cards: ids.iter().copied().collect(),
        relics: BTreeSet::new(),
        potions: BTreeSet::new(),
    });
}

/// Install the lock state as "these epochs are NOT revealed" — the direct
/// analogue of the pools' `!unlockState.IsEpochRevealed<E>()` arms: their
/// cards, relics and potions all leave the pools.
pub fn set_locked_epochs(epochs: &[Epoch], version: GameVersion) {
    install(Locked {
        cards: epochs
            .iter()
            .flat_map(|e| e.cards(version))
            .copied()
            .collect(),
        relics: epochs.iter().flat_map(|e| e.relics()).copied().collect(),
        potions: epochs.iter().flat_map(|e| e.potions()).copied().collect(),
    });
}

/// The epochs a save has NOT revealed, given the C# ids it has: the wire's
/// `run_state.unlocked_epochs` (`UnlockState.ToSerializable().UnlockedEpochs`).
/// This engine's epochs minus `revealed`, compared case- and
/// whitespace-insensitively; a revealed id the engine does not model
/// (`SILENT1_EPOCH`, `UNDERDOCKS_EPOCH`, …) is ignored, never a lock.
#[must_use]
pub fn locked_from_revealed<'a>(revealed: impl IntoIterator<Item = &'a str>) -> Vec<Epoch> {
    let seen: BTreeSet<String> = revealed
        .into_iter()
        .map(|id| id.trim().to_ascii_uppercase())
        .collect();
    Epoch::ALL
        .into_iter()
        .filter(|e| !seen.contains(e.id()))
        .collect()
}

/// Restore the default: nothing locked, i.e. `UnlockState.all`.
pub fn clear_locked_cards() {
    set_locked_cards(&[]);
}

/// True when any card is locked. A relaxed atomic load — the intended guard in
/// front of every filtering path so the unlocked default costs nothing.
#[must_use]
pub fn any_locked() -> bool {
    ANY_LOCKED.load(Ordering::Acquire)
}

/// The current registry generation, for caches that must rebuild on change.
#[must_use]
pub fn locked_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// True when `id` is gated behind an unrevealed epoch.
#[must_use]
pub fn is_card_locked(id: CardId) -> bool {
    if !any_locked() {
        return false;
    }
    LOCKED
        .read()
        .expect("lock registry poisoned")
        .cards
        .contains(&id)
}

/// True when relic `id` is gated behind an unrevealed epoch.
#[must_use]
pub fn is_relic_locked(id: RelicId) -> bool {
    ANY_ITEM_LOCKED.load(Ordering::Acquire)
        && LOCKED
            .read()
            .expect("lock registry poisoned")
            .relics
            .contains(&id)
}

/// True when potion `kind` is gated behind an unrevealed epoch.
#[must_use]
pub fn is_potion_locked(kind: PotionKind) -> bool {
    ANY_ITEM_LOCKED.load(Ordering::Acquire)
        && LOCKED
            .read()
            .expect("lock registry poisoned")
            .potions
            .contains(&kind)
}

/// Every currently-locked card, sorted. Diagnostic / test surface.
#[must_use]
pub fn locked_cards() -> Vec<CardId> {
    LOCKED
        .read()
        .expect("lock registry poisoned")
        .cards
        .iter()
        .copied()
        .collect()
}

/// Every currently-locked relic, sorted. Diagnostic / test surface.
#[must_use]
pub fn locked_relics() -> Vec<RelicId> {
    LOCKED
        .read()
        .expect("lock registry poisoned")
        .relics
        .iter()
        .copied()
        .collect()
}

/// Every currently-locked potion, sorted. Diagnostic / test surface.
#[must_use]
pub fn locked_potions() -> Vec<PotionKind> {
    LOCKED
        .read()
        .expect("lock registry poisoned")
        .potions
        .iter()
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In every build each epoch gates exactly three cards, relics or
    /// potions (one kind only), and no item sits in two epochs, which is
    /// what makes "locked" a plain set, not a multiset.
    #[test]
    fn every_epoch_gates_three_distinct_items_of_one_kind() {
        for (version, epochs) in [(GameVersion::V0_111_0, 42), (GameVersion::V0_114_0, 48)] {
            let mut cards: BTreeSet<CardId> = BTreeSet::new();
            let mut relics: BTreeSet<RelicId> = BTreeSet::new();
            let mut potions: BTreeSet<PotionKind> = BTreeSet::new();
            let live: Vec<Epoch> = Epoch::ALL
                .into_iter()
                .filter(|e| e.exists_in(version))
                .collect();
            for e in &live {
                let (c, r, p) = (e.cards(version), e.relics(), e.potions());
                assert_eq!(c.len() + r.len() + p.len(), 3, "{e:?}");
                assert!(
                    [c.len(), r.len(), p.len()].contains(&3),
                    "{e:?} mixes kinds"
                );
                for x in c {
                    assert!(cards.insert(*x), "{version:?}: {x:?} is in two epochs");
                }
                for x in r {
                    assert!(relics.insert(*x), "{version:?}: {x:?} is in two epochs");
                }
                for x in p {
                    assert!(potions.insert(*x), "{version:?}: {x:?} is in two epochs");
                }
            }
            assert_eq!(live.len(), epochs, "{version:?}");
        }
    }

    /// Locking a relic or potion epoch locks its items and no cards, so the
    /// card pools keep their unfiltered fast path.
    #[test]
    fn relic_and_potion_epochs_lock_items_not_cards() {
        set_locked_epochs(&[Epoch::Ironclad3, Epoch::Potion1], GameVersion::V0_114_0);
        assert!(!any_locked(), "no card is locked");
        assert!(is_relic_locked(RelicId::RedSkull));
        assert!(!is_relic_locked(RelicId::SelfFormingClay));
        assert!(is_potion_locked(PotionKind::BeetleJuice));
        assert!(!is_potion_locked(PotionKind::BloodPotion));
        assert_eq!(locked_relics().len(), 3);
        assert_eq!(locked_potions().len(), 3);
        clear_locked_cards();
        assert!(!is_relic_locked(RelicId::RedSkull));
        assert!(!is_potion_locked(PotionKind::BeetleJuice));
    }

    /// v0.114.0's Fool 2 gates Honing where v0.113's gated Quiver.
    #[test]
    fn fool2_gates_quiver_then_honing() {
        set_locked_epochs(&[Epoch::Fool2], GameVersion::V0_113_0);
        assert!(is_card_locked(CardId::Quiver));
        assert!(!is_card_locked(CardId::HoningCard));
        set_locked_epochs(&[Epoch::Fool2], GameVersion::V0_114_0);
        assert!(is_card_locked(CardId::HoningCard));
        assert!(!is_card_locked(CardId::Quiver));
        clear_locked_cards();
    }

    #[test]
    fn locked_is_the_complement_of_the_revealed_ids() {
        assert_eq!(locked_from_revealed([]), Epoch::ALL.to_vec());
        let all: Vec<&str> = Epoch::ALL.iter().map(|e| e.id()).collect();
        assert!(locked_from_revealed(all.iter().copied()).is_empty());
        let sloppy: Vec<String> = all[1..]
            .iter()
            .map(|id| format!(" {} ", id.to_lowercase()))
            .chain(["SILENT1_EPOCH".to_owned()])
            .collect();
        assert_eq!(
            locked_from_revealed(sloppy.iter().map(String::as_str)),
            vec![Epoch::ALL[0]]
        );
    }

    #[test]
    fn epoch_ids_round_trip() {
        for e in Epoch::ALL {
            assert_eq!(Epoch::from_id(e.id()), Some(e));
        }
        assert_eq!(Epoch::from_id("regent5_epoch"), Some(Epoch::Regent5));
        assert_eq!(Epoch::from_id("NOT_AN_EPOCH"), None);
    }

    /// The default is `UnlockState.all`: nothing locked, and the fast-path
    /// probe is false so no pool does any filtering work.
    #[test]
    fn the_default_locks_nothing() {
        assert!(!any_locked());
        assert!(!is_card_locked(CardId::Supermassive));
        assert!(locked_cards().is_empty());
    }

    #[test]
    fn locking_an_epoch_locks_exactly_its_three_cards() {
        set_locked_epochs(&[Epoch::Regent5], GameVersion::V0_107_1);
        assert!(any_locked());
        for c in Epoch::Regent5.cards(GameVersion::V0_107_1) {
            assert!(is_card_locked(*c), "{c:?} is behind Regent5");
        }
        assert!(
            !is_card_locked(CardId::Orbit),
            "an unrelated Regent card stays available"
        );
        assert_eq!(locked_cards().len(), 3);

        clear_locked_cards();
        assert!(!any_locked());
        assert!(!is_card_locked(CardId::Supermassive));
    }

    #[test]
    fn the_generation_advances_on_every_mutation() {
        let g0 = locked_generation();
        set_locked_epochs(&[Epoch::Regent2], GameVersion::V0_107_1);
        let g1 = locked_generation();
        assert!(g1 > g0, "install bumps the generation");
        clear_locked_cards();
        assert!(locked_generation() > g1, "clear bumps it too");
    }
}

//! The unlock epochs (`sts2_content::unlocks::Epoch`), in every game build the
//! engine plays, are the decomp's: every `IsEpochRevealed<E>()` a card, relic
//! or potion pool consults (`Models.CardPools/*CardPool.cs`
//! `FilterThroughEpochs`, `Models.RelicPools/*RelicPool.cs`
//! `GetUnlockedRelics`, `Models.PotionPools/*PotionPool.cs`
//! `GetUnlockedPotions`), with the cards, relics and potions `E` lists.
//!
//! The live arm locks `known_epochs() - revealed`, so a missing epoch leaves
//! its items in the pool on a save that has not revealed it. For cards the
//! pool size shows up as a `combat_card_generation` cursor drift (GH #367);
//! for relics it moves the grab bag's up-front shuffle and for potions every
//! roll's index (GH #2093). v0.113 added The Fool's six epochs, and v0.114
//! swapped Fool 2's Quiver for Honing.
//!
//! Reads the sibling `sts2-wiki` checkout's per-build decomp (or
//! `STS2_DECOMP_ROOT`) and skips a build whose tree is absent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sts2_content::names::{card_id_from_str, potion_kind_from_str, relic_id_from_str_any_build};
use sts2_content::unlocks::Epoch;
use sts2_core::cards::CardId;
use sts2_core::potions::PotionKind;
use sts2_core::relics::RelicId;
use sts2_core::GameVersion;

fn decomp_root() -> PathBuf {
    std::env::var_os("STS2_DECOMP_ROOT").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../sts2-wiki/decompiled"),
        PathBuf::from,
    )
}

/// The text between `open` and the next `close` after it, everywhere in `s`.
fn all_between<'a>(s: &'a str, open: &str, close: char) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(at) = rest.find(open) {
        rest = &rest[at + open.len()..];
        let end = rest.find(close).expect("closing delimiter");
        out.push(&rest[..end]);
    }
    out
}

/// What one epoch gates, each list sorted.
#[derive(Debug, Default, PartialEq, Eq)]
struct Gates {
    cards: Vec<CardId>,
    relics: Vec<RelicId>,
    potions: Vec<PotionKind>,
}

/// The model classes an epoch's `List<{model}> {getter}` lists.
fn listed<'a>(epoch: &'a str, model: &str, getter: &str) -> Vec<&'a str> {
    epoch
        .split(&format!("List<{model}Model> {getter}"))
        .nth(1)
        .and_then(|s| s.split("return list").next())
        .map(|body| all_between(body, &format!("ModelDb.{model}<"), '>'))
        .unwrap_or_default()
}

/// Epoch id -> what it gates, for every epoch a card, relic or potion pool
/// filters on.
fn decomp_epochs(root: &Path) -> BTreeMap<String, Gates> {
    let epochs = root.join("MegaCrit.Sts2.Core.Timeline.Epochs");
    let mut out = BTreeMap::new();
    for pools in ["CardPools", "RelicPools", "PotionPools"] {
        let dir = root.join(format!("MegaCrit.Sts2.Core.Models.{pools}"));
        for entry in std::fs::read_dir(&dir).expect("pools").flatten() {
            let src = std::fs::read_to_string(entry.path()).expect("read pool");
            for class in all_between(&src, "IsEpochRevealed<", '>') {
                let epoch = std::fs::read_to_string(epochs.join(format!("{class}.cs")))
                    .unwrap_or_else(|e| panic!("{class}.cs: {e}"));
                let id = all_between(&epoch, "string Id => \"", '"')
                    .first()
                    .copied()
                    .unwrap_or_else(|| panic!("{class}: no Id"))
                    .to_owned();
                let mut gates = Gates {
                    cards: listed(&epoch, "Card", "Cards")
                        .into_iter()
                        .map(|c| card_id_from_str(c).unwrap_or_else(|| panic!("{class}: card {c}")))
                        .collect(),
                    relics: listed(&epoch, "Relic", "Relics")
                        .into_iter()
                        .map(|r| {
                            relic_id_from_str_any_build(r)
                                .unwrap_or_else(|| panic!("{class}: relic {r}"))
                        })
                        .collect(),
                    potions: listed(&epoch, "Potion", "Potions")
                        .into_iter()
                        .map(|p| {
                            potion_kind_from_str(p).unwrap_or_else(|| panic!("{class}: potion {p}"))
                        })
                        .collect(),
                };
                gates.cards.sort();
                gates.relics.sort();
                gates.potions.sort();
                out.insert(id, gates);
            }
        }
    }
    out
}

#[test]
fn unlock_epochs_match_the_decomp_in_every_build() {
    let builds = [
        ("v0.107.1", GameVersion::V0_107_1),
        ("v0.111.0", GameVersion::V0_111_0),
        // `V0_113_0` plays v0.113.1, which replaced v0.113.0 on Steam.
        ("v0.113.1", GameVersion::V0_113_0),
        ("v0.114.0", GameVersion::V0_114_0),
    ];
    let mut checked_any = false;
    for (dir, version) in builds {
        let root = decomp_root().join(dir);
        if !root.join("MegaCrit.Sts2.Core.Timeline.Epochs").is_dir() {
            eprintln!(
                "skipping {dir}: no decompiled epochs under {}",
                root.display()
            );
            continue;
        }
        checked_any = true;
        let decomp = decomp_epochs(&root);
        let ours: BTreeMap<String, Gates> = Epoch::ALL
            .into_iter()
            .filter(|e| e.exists_in(version))
            .map(|e| {
                let mut gates = Gates {
                    cards: e.cards(version).to_vec(),
                    relics: e.relics().to_vec(),
                    potions: e.potions().to_vec(),
                };
                gates.cards.sort();
                gates.relics.sort();
                gates.potions.sort();
                (e.id().to_owned(), gates)
            })
            .collect();
        assert_eq!(ours, decomp, "{dir}: epochs differ from the decomp");
    }
    if !checked_any {
        eprintln!("skipping: no decompiled epochs (set STS2_DECOMP_ROOT)");
    }
}

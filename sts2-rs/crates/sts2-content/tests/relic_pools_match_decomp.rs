//! The relic grab bag's pre-shuffle buckets, in every game build the engine
//! plays, are the decomp's: `RelicGrabBag.Populate` files each relic of
//! `SharedRelicPool` and then of the character's `<Character>RelicPool`
//! (`GenerateAllRelics`, C# order) under its `Rarity`, keeping Common,
//! Uncommon, Rare and Shop. The up-front RNG shuffles each bucket in place,
//! so a relic in the wrong bucket or position changes every later relic
//! roll (bead `sts2-rs-7e04v`).
//!
//! Reads the sibling `sts2-wiki` checkout's per-build decomp (or
//! `STS2_DECOMP_ROOT`) and skips a build whose tree is absent. A character
//! the build does not have (The Fool before v0.113) is skipped.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sts2_content::names::relic_id_from_str_any_build;
use sts2_content::relics::grab_bag::{grab_bag_buckets, shared_grab_bag_buckets};
use sts2_core::potions::CharacterId;
use sts2_core::relics::RelicId;
use sts2_core::RelicRarity;

fn decomp_root() -> PathBuf {
    std::env::var_os("STS2_DECOMP_ROOT").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../sts2-wiki/decompiled"),
        PathBuf::from,
    )
}

/// The relic classes a pool's `GenerateAllRelics` lists, in C# order.
fn pool_relics(build: &Path, pool: &str) -> Option<Vec<String>> {
    let src = std::fs::read_to_string(
        build
            .join("MegaCrit.Sts2.Core.Models.RelicPools")
            .join(format!("{pool}.cs")),
    )
    .ok()?;
    let at = src.find("GenerateAllRelics").expect("GenerateAllRelics");
    let body = &src[at..];
    // The array literal's closing brace: past the method's own `{`.
    let open = body.find("new RelicModel[").expect("array literal");
    let end = open + body[open..].find('}').expect("}");
    Some(
        body[open..end]
            .match_indices("ModelDb.Relic<")
            .map(|(i, _)| {
                let rest = &body[open + i + "ModelDb.Relic<".len()..];
                rest[..rest.find('>').expect(">")].to_owned()
            })
            .collect(),
    )
}

/// `relics` filed by their decomp `Rarity`, grab-bag rarities only.
fn buckets(build: &Path, relics: &[String]) -> BTreeMap<RelicRarity, Vec<RelicId>> {
    let mut out: BTreeMap<RelicRarity, Vec<RelicId>> = BTreeMap::new();
    for class in relics {
        let src = std::fs::read_to_string(
            build
                .join("MegaCrit.Sts2.Core.Models.Relics")
                .join(format!("{class}.cs")),
        )
        .unwrap_or_else(|e| panic!("{class}.cs: {e}"));
        let key = "RelicRarity Rarity => RelicRarity.";
        let at = src
            .find(key)
            .unwrap_or_else(|| panic!("{class}: no Rarity"));
        let rest = &src[at + key.len()..];
        let rarity = match &rest[..rest.find(';').expect(";")] {
            "Common" => RelicRarity::Common,
            "Uncommon" => RelicRarity::Uncommon,
            "Rare" => RelicRarity::Rare,
            "Shop" => RelicRarity::Shop,
            _ => continue,
        };
        let id =
            relic_id_from_str_any_build(class).unwrap_or_else(|| panic!("no RelicId for {class}"));
        out.entry(rarity).or_default().push(id);
    }
    for r in [
        RelicRarity::Common,
        RelicRarity::Uncommon,
        RelicRarity::Rare,
        RelicRarity::Shop,
    ] {
        out.entry(r).or_default();
    }
    out
}

#[test]
fn relic_grab_bag_buckets_match_the_decomp_in_every_build() {
    // The engine's buckets take no build: no build has changed them yet.
    let builds = ["v0.107.1", "v0.111.0", "v0.113.1", "v0.114.0"];
    let chars = [
        ("Ironclad", CharacterId::Ironclad),
        ("Silent", CharacterId::Silent),
        ("Defect", CharacterId::Defect),
        ("Regent", CharacterId::Regent),
        ("Necrobinder", CharacterId::Necrobinder),
        ("Fool", CharacterId::Fool),
    ];
    let mut checked = 0;
    for dir in builds {
        let build = decomp_root().join(dir);
        let Some(shared) = pool_relics(&build, "SharedRelicPool") else {
            eprintln!("skipping {dir}: no decompiled relic pools");
            continue;
        };
        checked += 1;
        assert_eq!(
            shared_grab_bag_buckets(),
            buckets(&build, &shared),
            "{dir} SharedRelicPool"
        );
        for (name, character) in chars {
            let Some(own) = pool_relics(&build, &format!("{name}RelicPool")) else {
                continue;
            };
            let mut expected = buckets(&build, &shared);
            for (rarity, ids) in buckets(&build, &own) {
                expected.entry(rarity).or_default().extend(ids);
            }
            assert_eq!(
                grab_bag_buckets(character),
                expected,
                "{dir} {name} grab bag"
            );
        }
    }
    if checked == 0 {
        eprintln!("skipping: no decompiled relic pools (set STS2_DECOMP_ROOT)");
    }
}

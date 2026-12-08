//! The saved settings a run modifier carries, which tape headers leave out:
//! `CharacterCards`' character (its `[SavedProperty] CharacterModel`). The
//! engine takes it as `CHARACTER_CARDS:<character>`.
//!
//! Sources, first found wins: the header's `modifier_props` (newer recorders),
//! the run history's `modifiers[].props` (`--history`), and for a daily the
//! game's own roll of the day's modifiers (`NDailyRunScreen.SetupLobbyParams`,
//! `ModifierModel.Pick2Good1Bad`), checked against the header's modifier ids.

use serde_json::Value;
use sts2_core::dotnet_rng::Rng;
use sts2_core::GameVersion;

/// `ModelDb.GoodModifiers`, v0.111.0 to v0.114.0.
const GOOD: [&str; 9] = [
    "DRAFT",
    "SEALED_DECK",
    "HOARDER",
    "SPECIALIZED",
    "INSANITY",
    "ALL_STAR",
    "FLIGHT",
    "VINTAGE",
    "CHARACTER_CARDS",
];
/// `ModelDb.BadModifiers`, v0.111.0 to v0.114.0.
const BAD: [&str; 7] = [
    "DEADLY_EVENTS",
    "CURSED_RUN",
    "BIG_GAME_HUNTER",
    "MIDAS",
    "MURDEROUS",
    "NIGHT_TERRORS",
    "TERMINAL",
];
/// `ModelDb.MutuallyExclusiveModifiers`' one set.
const EXCLUSIVE: [&str; 3] = ["SEALED_DECK", "DRAFT", "INSANITY"];

/// `ModelDb.AllCharacters` for a build (the Fool joined in v0.113.0).
fn all_characters(version: GameVersion) -> &'static [&'static str] {
    const SIX: [&str; 6] = [
        "IRONCLAD",
        "SILENT",
        "REGENT",
        "NECROBINDER",
        "DEFECT",
        "FOOL",
    ];
    if version >= GameVersion::V0_113_0 {
        &SIX
    } else {
        &SIX[..5]
    }
}

/// The day's modifiers as `NDailyRunScreen.SetupLobbyParams` rolls them for
/// the date `dd_MM_yyyy`: `rng = new Rng(GetDeterministicHashCode(date))`,
/// three child Rngs off `rng.NextUnsignedLong()`, the fourth feeding
/// `Pick2Good1Bad(rng4, excluded)`. Ids, with `CHARACTER_CARDS:<CHARACTER>`.
#[must_use]
pub fn daily_modifiers(date: &str, version: GameVersion, excluded: &[&str]) -> Vec<String> {
    let mut rng = Rng::from_seed(version.seed_hash(&sts2_core::canonicalize_seed(date)));
    let _rng2 = rng.next_unsigned_long();
    let _rng3 = rng.next_unsigned_long();
    let mut rng4 = Rng::from_seed(rng.next_unsigned_long());
    let characters: Vec<&str> = all_characters(version)
        .iter()
        .copied()
        .filter(|c| !excluded.contains(c))
        .collect();
    let mut good: Vec<&str> = GOOD.to_vec();
    if characters.is_empty() {
        good.retain(|m| *m != "CHARACTER_CARDS");
    }
    let mut out = Vec::new();
    for _ in 0..2 {
        if good.is_empty() {
            break;
        }
        let pick = good[rng4.next_int_exclusive(0, good.len() as i32) as usize];
        if pick == "CHARACTER_CARDS" {
            let c = characters[rng4.next_int_exclusive(0, characters.len() as i32) as usize];
            out.push(format!("{pick}:{c}"));
        } else {
            out.push(pick.to_string());
        }
        good.retain(|m| *m != pick);
        if EXCLUSIVE.contains(&pick) {
            good.retain(|m| !EXCLUSIVE.contains(m));
        }
    }
    out.push(BAD[rng4.next_int_exclusive(0, BAD.len() as i32) as usize].to_string());
    out
}

/// The first `CHARACTER.X` string anywhere under `v`, as `X`.
fn character_in(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => s.strip_prefix("CHARACTER.").map(str::to_string),
        Value::Array(a) => a.iter().find_map(character_in),
        Value::Object(o) => o.values().find_map(character_in),
        _ => None,
    }
}

/// `CharacterCards`' character for a tape: header props, run history, or
/// the daily roll (only when it reproduces the header's modifier ids).
#[must_use]
pub fn character_cards(
    header: &Value,
    ids: &[String],
    history: Option<&Value>,
    version: GameVersion,
    seed: &str,
    player: &str,
) -> Option<String> {
    let at = ids.iter().position(|m| m == "CHARACTER_CARDS")?;
    if let Some(c) = header
        .get("modifier_props")
        .and_then(|p| p.get(at))
        .and_then(character_in)
    {
        return Some(c);
    }
    let from_history = history
        .and_then(|h| h.get("modifiers"))
        .and_then(Value::as_array)
        .and_then(|ms| {
            ms.iter().find(|m| {
                m.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.ends_with("CHARACTER_CARDS"))
            })
        })
        .and_then(|m| m.get("props"))
        .and_then(character_in);
    if from_history.is_some() {
        return from_history;
    }
    let daily = header
        .get("daily")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || header.get("game_mode").and_then(Value::as_i64) == Some(2);
    if !daily || seed.len() < 10 {
        return None;
    }
    let rolled = daily_modifiers(&seed[..10], version, &[player]);
    let bare: Vec<&str> = rolled
        .iter()
        .map(|m| m.split(':').next().unwrap_or(""))
        .collect();
    if bare != ids.iter().map(String::as_str).collect::<Vec<_>>() {
        return None;
    }
    rolled
        .iter()
        .find_map(|m| m.strip_prefix("CHARACTER_CARDS:"))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A v0.114.0 run history (`CHARACTER_CARDS` with Regent) shaped as the
    /// game saves it.
    #[test]
    fn history_props_name_the_character() {
        let h: Value = serde_json::json!({"modifiers": [
            {"id": "MODIFIER.INSANITY"},
            {"id": "MODIFIER.CHARACTER_CARDS",
             "props": {"model_ids": [{"name": "CharacterModel", "value": "CHARACTER.REGENT"}]}}
        ]});
        let ids = vec!["INSANITY".to_string(), "CHARACTER_CARDS".to_string()];
        let got = character_cards(
            &serde_json::json!({}),
            &ids,
            Some(&h),
            GameVersion::V0_114_0,
            "ABC",
            "SILENT",
        );
        assert_eq!(got.as_deref(), Some("REGENT"));
    }

    /// The daily roll gives two good modifiers (never two of the exclusive
    /// three) and one bad one.
    #[test]
    fn daily_roll_has_two_good_and_one_bad() {
        for day in ["02_10_2026", "19_11_2026", "25_11_2026"] {
            let m = daily_modifiers(day, GameVersion::V0_114_0, &["SILENT"]);
            assert_eq!(m.len(), 3);
            let base: Vec<&str> = m.iter().map(|x| x.split(':').next().unwrap()).collect();
            assert!(GOOD.contains(&base[0]) && GOOD.contains(&base[1]));
            assert!(BAD.contains(&base[2]));
            assert!(!(EXCLUSIVE.contains(&base[0]) && EXCLUSIVE.contains(&base[1])));
        }
    }
}

/// Checks [`daily_modifiers`] against the game's own daily run histories
/// when `CAIRN_DAILY_RUNS` names a JSON map `seed -> [build, [characters],
/// [ids with CHARACTER_CARDS:<character>]]` (skipped otherwise).
#[cfg(test)]
mod daily_check {
    use super::*;

    #[test]
    fn daily_roll_matches_the_game() {
        let Some(path) = std::env::var_os("CAIRN_DAILY_RUNS") else {
            eprintln!("daily_roll_matches_the_game: skipped (set CAIRN_DAILY_RUNS)");
            return;
        };
        let runs: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut checked, mut bad) = (0, Vec::new());
        for (seed, r) in runs.as_object().unwrap() {
            let build = r[0].as_str().unwrap_or("");
            let version = if build.starts_with("v0.111") || build.starts_with("v0.112") {
                GameVersion::V0_111_0
            } else if build.starts_with("v0.113") {
                GameVersion::V0_113_0
            } else if build.starts_with("v0.114") {
                GameVersion::V0_114_0
            } else {
                continue;
            };
            let players: Vec<&str> = r[1]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let want: Vec<&str> = r[2]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let got = daily_modifiers(&seed[..10], version, &players);
            checked += 1;
            if got != want {
                bad.push(format!("{seed} {build}: got {got:?} want {want:?}"));
            }
        }
        assert!(
            bad.is_empty(),
            "{} of {checked} differ:\n{}",
            bad.len(),
            bad.join("\n")
        );
        eprintln!("{checked} dailies match");
    }
}

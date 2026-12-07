//! Every usable tape, deduped by seed: a port of mentor-accuracy's `tape_run_all.py` (selection rules and the
//! `tape-results.json` rows). The headers come from tape-convert's `inventory` output, one JSON per line.

use std::path::Path;

use serde_json::{json, Map, Value};

use crate::py::{get, py_str, truthy};
use crate::tape::game_mode_name;

/// Run modifiers the engine models (`replay.MODELLED_MODIFIERS`): the ids of
/// [`sts2_core::modifiers::Modifier::ALL`].
#[must_use]
pub fn modelled_modifiers() -> Vec<&'static str> {
    sts2_core::modifiers::Modifier::ALL
        .iter()
        .map(|m| m.id())
        .collect()
}

/// The run's modifiers that are not the base game's: `Modifier::ALL` is every `Models.Modifiers` model of the game
/// (`DeprecatedModifier` aside, which no run is created with), so any other id was added by a mod.
#[must_use]
pub fn unmodelled_modifiers(mods: &Value) -> Vec<String> {
    crate::py::items(mods)
        .iter()
        .map(|m| py_str(m).rsplit('.').next().unwrap_or("").to_string())
        .filter(|m| sts2_core::modifiers::Modifier::from_id(m).is_none())
        .collect()
}

fn last_part(m: &Value) -> String {
    py_str(m).rsplit('.').next().unwrap_or("").to_string()
}

/// Why the engine can't model a modded run, or None. The engine models the base game only, so a tape is refused when
/// it says a mod changed the run, by generic data only (spgn-spec E13, "Replaying a modded run"; no mod is named here):
///
/// - a loaded mod in the E13 build inventory (`mods[].affects_gameplay`, preamble key 30 entry key 3) that does not
///   declare `affects_gameplay: false` in its manifest, or one in a resumed session's inventory
///   (`later_mods_affecting_gameplay`, session key 30). The recorder and replayer declare `false`, so they never count;
/// - any mod state or mod choice record (kinds 14 and 16, `mod_records`): a mod kept state in the run or showed its
///   own screen;
/// - a run modifier (key 5) that is not one of the base game's ([`unmodelled_modifiers`]): a mod added it. This is
///   the only sign on a tape without a build inventory.
///
/// A tape without a build inventory (older Cairn, spgn-recorder and Spirebird tapes) lists mods by ID only, which says
/// nothing about what they did, so it is not refused here; a mod that changed such a run shows as a divergence.
#[must_use]
pub fn modded_run(h: &Value) -> Option<String> {
    let affecting: Vec<String> = crate::py::items(get(h, "mods"))
        .iter()
        .filter(|m| {
            !get(m, "affects_gameplay").is_null() && get(m, "affects_gameplay") != &json!(false)
        })
        .map(|m| py_str(get(m, "id")))
        .collect();
    let later = get(h, "later_mods_affecting_gameplay")
        .as_u64()
        .unwrap_or(0);
    if !affecting.is_empty() {
        let n = affecting.len();
        return Some(format!(
            "modded run ({n} mod{} affect{} gameplay: {})",
            if n == 1 { "" } else { "s" },
            if n == 1 { "s" } else { "" },
            affecting.join(", ")
        ));
    }
    if later > 0 {
        return Some(format!(
            "modded run ({later} mod{} in a resumed session affect{} gameplay)",
            if later == 1 { "" } else { "s" },
            if later == 1 { "s" } else { "" }
        ));
    }
    let records = get(h, "mod_records").as_u64().unwrap_or(0);
    if records > 0 {
        return Some(format!(
            "modded run ({records} mod state or mod choice record{})",
            if records == 1 { "" } else { "s" }
        ));
    }
    let added = unmodelled_modifiers(get(h, "modifiers"));
    if !added.is_empty() {
        return Some(format!(
            "modded run (modifier{} not in the base game: {})",
            if added.len() == 1 { "" } else { "s" },
            added.join(", ")
        ));
    }
    None
}

/// Why the engine can't model the profile's first run (STS2's tutorial run), or None.
///
/// The header row's `first_run` (Playback `TapeRows.HeaderOf`: header key 106, or an E9 entry with number of runs 0)
/// says the game ran its first-run rules, keyed on the players' number of runs being 0 (spgn-spec core 4.5 and
/// `design/ftue.md`): a fixed Act 1 room order, the first `?` rooms, fixed card rewards, potions, relics and gold for
/// an Ironclad with no epochs, Gorget in the first chest, and no Neow on a profile without its epoch. The engine
/// starts every run with Neow and every epoch revealed and models none of these, so it would simulate another run;
/// spgn-spec core 4.5 says a simulator that does not model them must not simulate such a tape.
#[must_use]
pub fn first_run(h: &Value) -> Option<String> {
    truthy(get(h, "first_run")).then(|| {
        "the profile's first run (the tutorial run: fixed rooms and rewards the engine does not model)".into()
    })
}

/// Whether a locked epoch only gates a start-screen choice: a character (`<CHARACTER>1_EPOCH`) or a game mode. A run
/// made with that choice had it revealed, so its lock changes nothing in the run.
fn gates_start_choice(id: &str) -> bool {
    const MODES: [&str; 4] = [
        "BLITZ_EPOCH",
        "DREAD_EPOCH",
        "DAILY_RUN_EPOCH",
        "CUSTOM_AND_SEEDS_EPOCH",
    ];
    const CHARACTERS: [&str; 6] = [
        "IRONCLAD",
        "SILENT",
        "DEFECT",
        "REGENT",
        "NECROBINDER",
        "FOOL",
    ];
    MODES.contains(&id)
        || id
            .strip_suffix("1_EPOCH")
            .is_some_and(|c| CHARACTERS.contains(&c))
}

/// The tape's locked epochs (header key 104, tape-convert's `locked_epochs`) that the engine models: their cards,
/// relics and potions leave its pools ([`sts2_content::unlocks::set_locked_epochs`]). An epoch the build lacks is
/// left out.
#[must_use]
pub fn modelled_locked_epochs(
    h: &Value,
    version: sts2_core::GameVersion,
) -> Vec<sts2_content::unlocks::Epoch> {
    crate::py::items(get(h, "locked_epochs"))
        .iter()
        .filter_map(|e| sts2_content::unlocks::Epoch::from_id(&py_str(e)))
        .filter(|e| e.exists_in(version))
        .collect()
}

/// Whether a locked epoch gates nothing in any build the engine plays: `ACT2_B_EPOCH` and `ACT3_B_EPOCH` only queue
/// an unlock text (`Act2BEpoch.QueueUnlocks`, `Act3BEpoch.QueueUnlocks`); no `IsEpochRevealed` reads them in v0.111.0,
/// v0.113.1 or v0.114.0, and the acts have no B variant.
fn gates_nothing(id: &str) -> bool {
    matches!(id, "ACT2_B_EPOCH" | "ACT3_B_EPOCH")
}

/// The tape's locked epochs that change its rooms (header key 104): Neow's, Underdocks', Darv's, Orobas' and the
/// events' ([`sts2_core::run_room_gen::ContentLocks`]).
#[must_use]
pub fn content_locks(h: &Value) -> sts2_core::run_room_gen::ContentLocks {
    let ids: Vec<String> = crate::py::items(get(h, "locked_epochs"))
        .iter()
        .map(py_str)
        .collect();
    sts2_core::run_room_gen::ContentLocks::from_locked_ids(ids.iter().map(String::as_str))
}

/// The tape's locked epochs whose effect on the run the engine does not model: not a pool epoch
/// ([`modelled_locked_epochs`]), not a room-content one ([`content_locks`]), and not one that only gates a
/// start-screen choice or nothing at all.
#[must_use]
pub fn unmodelled_locked_epochs(h: &Value) -> Vec<String> {
    crate::py::items(get(h, "locked_epochs"))
        .iter()
        .map(py_str)
        .filter(|e| {
            sts2_content::unlocks::Epoch::from_id(e).is_none()
                && !sts2_core::run_room_gen::ContentLocks::models(e)
                && !gates_start_choice(e)
                && !gates_nothing(e)
        })
        .collect()
}

/// Why the engine can't model the run's locked epochs ([`unmodelled_locked_epochs`]), or None.
#[must_use]
pub fn locked_epochs(h: &Value) -> Option<String> {
    let locked = unmodelled_locked_epochs(h);
    (!locked.is_empty()).then(|| {
        format!(
            "locked epoch{} the engine does not model: {}",
            if locked.len() == 1 { "" } else { "s" },
            locked.join(", ")
        )
    })
}

/// Whether the run was a custom run: tape-convert's `custom_game` (run params key 7, Cairn E8), or on v0.111 the
/// game mode `Custom`. A tape that does not say (Spirebird's) counts as custom when it has modifiers and is not a
/// daily: a standard run has none.
fn custom_game(h: &Value) -> bool {
    match get(h, "custom_game") {
        Value::Bool(b) => *b,
        _ => {
            game_mode_name(get(h, "build").as_str(), get(h, "game_mode")) == Some("custom")
                || (!crate::py::items(get(h, "modifiers")).is_empty() && !truthy(get(h, "daily")))
        }
    }
}

/// The encounters the run's boss discovery order treats as unseen: header key 105 (tape-convert's
/// `unseen_encounters`, the run's merged unlock state, which is what the game reads), as `UPPER_SNAKE` entries, in
/// a standard, non-custom run; empty otherwise. C# `RunManager.GenerateRooms` calls
/// `ActModel.ApplyDiscoveryOrderModifications(RunState.UnlockState)` only when `ShouldApplyTutorialModifications`
/// (standard mode, not custom), and it puts each act's first `BossDiscoveryOrder` boss the state has not seen in the
/// act's boss room ([`sts2_core::run_room_gen::with_unseen_encounters`]). That is the game's only read of seen
/// encounters (v0.111.0 to v0.114.0); the Overgrowth first-run room order is keyed on the number of runs instead
/// ([`first_run`]).
#[must_use]
pub fn discovery_unseen_encounters(h: &Value) -> Vec<String> {
    if game_mode_name(get(h, "build").as_str(), get(h, "game_mode")) != Some("standard")
        || custom_game(h)
    {
        return Vec::new();
    }
    crate::py::items(get(h, "unseen_encounters"))
        .iter()
        .map(|e| {
            let e = py_str(e);
            e.strip_prefix("ENCOUNTER.").unwrap_or(&e).to_owned()
        })
        .collect()
}

/// `tape_run_all.why_not`: why a tape can't be replayed, or None.
#[must_use]
pub fn why_not(h: &Value) -> Option<String> {
    if truthy(get(h, "error")) {
        return Some(format!("unreadable: {}", py_str(get(h, "error"))));
    }
    if !crate::py::py_eq(get(h, "player_count"), &json!(1)) || truthy(get(h, "multiplayer")) {
        return Some("co-op".into());
    }
    if let Some(why) = modded_run(h) {
        return Some(why);
    }
    if let Some(why) = first_run(h) {
        return Some(why);
    }
    if let Some(why) = locked_epochs(h) {
        return Some(why);
    }
    if game_mode_name(get(h, "build").as_str(), get(h, "game_mode")).is_none() {
        return Some(format!("game mode {}", py_str(get(h, "game_mode"))));
    }
    if !truthy(get(h, "has_net_ids")) {
        return Some("no net-ID table, payloads can't be decoded".into());
    }
    None
}

/// The inventory's headers, one per seed (the one with the most records), sorted by (build, seed).
#[must_use]
pub fn select(heads: Vec<Value>) -> Vec<Value> {
    let mut order: Vec<String> = Vec::new();
    let mut best: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    for h in heads {
        let seed = if truthy(get(&h, "seed")) {
            py_str(get(&h, "seed"))
        } else {
            py_str(get(&h, "file"))
        };
        let recs = |v: &Value| get(v, "records").as_i64().unwrap_or(0);
        match best.get(&seed) {
            Some(b) if recs(&h) <= recs(b) => {}
            Some(_) => {
                best.insert(seed, h);
            }
            None => {
                order.push(seed.clone());
                best.insert(seed, h);
            }
        }
    }
    let mut out: Vec<Value> = order.into_iter().filter_map(|s| best.remove(&s)).collect();
    let key = |h: &Value| (py_str(get(h, "build")), py_str(get(h, "seed")));
    out.sort_by_key(key);
    out
}

/// The `tape-results.json` row's leading fields.
#[must_use]
pub fn base(h: &Value) -> Map<String, Value> {
    let character = get(h, "characters").get(0).map_or_else(
        || "?".to_string(),
        |c| py_str(c).rsplit('.').next().unwrap_or("").to_string(),
    );
    let mut mode = game_mode_name(get(h, "build").as_str(), get(h, "game_mode"))
        .map_or_else(|| py_str(get(h, "game_mode")), str::to_string);
    for m in crate::py::items(get(h, "modifiers")) {
        mode.push_str(&format!(
            " + {}",
            last_part(m).to_lowercase().replace('_', " ")
        ));
    }
    let v = json!({
        "seed": get(h, "seed"), "build": get(h, "build"), "character": character,
        "ascension": get(h, "ascension"), "mode": mode, "records": get(h, "records"),
        "result": get(h, "result"), "claimed_floor": get(h, "claimed_floor"), "file": get(h, "file"),
    });
    v.as_object().cloned().unwrap_or_default()
}

/// `tape_run_all.main` without the conversion step: one result row per selected header.
///
/// `jsonl_dir/SEED.jsonl` is the converted tape; `history_dir/SEED.run` the run history of a mid-run tape.
pub fn run_all(
    heads: Vec<Value>,
    jsonl_dir: &Path,
    history_dir: Option<&Path>,
    keep_going: usize,
) -> Vec<Value> {
    let mut results = Vec::new();
    for h in select(heads) {
        let mut row = base(&h);
        if let Some(why) = why_not(&h) {
            row.insert("status".into(), json!("skipped"));
            row.insert("why".into(), json!(why));
            row.insert("divergences".into(), json!([]));
            results.push(Value::Object(row));
            continue;
        }
        let seed = py_str(get(&h, "seed"));
        let js = jsonl_dir.join(format!("{seed}.jsonl"));
        let t0 = std::time::Instant::now();
        let tape = match crate::tape::load(&js) {
            Ok(t) => t,
            Err(e) => {
                row.insert("status".into(), json!("skipped"));
                row.insert(
                    "why".into(),
                    json!(format!("the driver can't read it: {e}")),
                );
                row.insert("divergences".into(), json!([]));
                eprintln!("{seed} skipped  {e}");
                results.push(Value::Object(row));
                continue;
            }
        };
        let history = history_dir.and_then(|d| read_history(&d.join(format!("{seed}.run"))));
        let res = match crate::driver::TapeDriver::new(tape, false, keep_going, history) {
            Ok(mut d) => d.run().to_value(),
            Err(e) => {
                json!({"status": "error", "divergences": [{"kind": "error", "field": "ValueError", "recorded": e}]})
            }
        };
        let mode = row.get("mode").cloned().unwrap_or(Value::Null);
        if let Some(o) = res.as_object() {
            for (k, v) in o {
                row.insert(k.clone(), v.clone());
            }
        }
        row.insert("mode".into(), mode);
        let first = row.get("divergences").and_then(|d| d.get(0)).cloned();
        eprintln!(
            "{seed} {:8} floor {}/{}{}  ({:.2}s)",
            py_str(row.get("status").unwrap_or(&Value::Null)),
            py_str(row.get("floor").unwrap_or(&Value::Null)),
            py_str(get(&h, "claimed_floor")),
            first.map_or(String::new(), |f| format!(
                "  {} {}",
                py_str(get(&f, "kind")),
                py_str(get(&f, "field"))
            )),
            t0.elapsed().as_secs_f64()
        );
        results.push(Value::Object(row));
    }
    results
}

/// A run history file's JSON, or None when missing or unreadable.
#[must_use]
pub fn read_history(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_not_follows_tape_run_all() {
        let ok = json!({"player_count": 1, "multiplayer": false, "modifiers": ["MODIFIER.TERMINAL"],
                        "build": "v0.114.0", "game_mode": 1, "has_net_ids": true});
        assert_eq!(why_not(&ok), None);
        let mut coop = ok.clone();
        coop["player_count"] = json!(2);
        assert_eq!(why_not(&coop).as_deref(), Some("co-op"));
        let mut mods = ok.clone();
        mods["modifiers"] = json!(["MODIFIER.TERMINAL", "MODIFIER.HEADSTART"]);
        assert_eq!(
            why_not(&mods).as_deref(),
            Some("modded run (modifier not in the base game: HEADSTART)")
        );
        let mut mode = ok.clone();
        mode["game_mode"] = json!(3);
        assert_eq!(why_not(&mode).as_deref(), Some("game mode 3"));
        let mut ids = ok.clone();
        ids["has_net_ids"] = json!(false);
        assert_eq!(
            why_not(&ids).as_deref(),
            Some("no net-ID table, payloads can't be decoded")
        );

        // The profile's first run (header key 106 or E9 number of runs 0, as tape-convert's `first_run`).
        let mut first = ok.clone();
        first["first_run"] = json!(false);
        assert_eq!(why_not(&first), None);
        first["first_run"] = json!(true);
        assert_eq!(
            why_not(&first).as_deref(),
            Some("the profile's first run (the tutorial run: fixed rooms and rewards the engine does not model)")
        );

        // Locked epochs (header key 104): pool epochs are modelled, start-screen ones change nothing, others refuse.
        let mut ep = ok.clone();
        ep["locked_epochs"] = json!([
            "IRONCLAD2_EPOCH",
            "RELIC1_EPOCH",
            "POTION2_EPOCH",
            "SILENT1_EPOCH",
            "DREAD_EPOCH",
            "CUSTOM_AND_SEEDS_EPOCH"
        ]);
        assert_eq!(why_not(&ep), None);
        assert_eq!(
            modelled_locked_epochs(&ep, sts2_core::GameVersion::V0_114_0).len(),
            3
        );
        // Room-content epochs are modelled; the B acts' gate nothing; an epoch no build has refuses.
        ep["locked_epochs"] = json!([
            "IRONCLAD2_EPOCH",
            "NEOW_EPOCH",
            "UNDERDOCKS_EPOCH",
            "DARV_EPOCH",
            "OROBAS_EPOCH",
            "EVENT1_EPOCH",
            "EVENT2_EPOCH",
            "EVENT3_EPOCH",
            "ACT2_B_EPOCH",
            "ACT3_B_EPOCH"
        ]);
        assert_eq!(why_not(&ep), None);
        assert_eq!(
            content_locks(&ep),
            sts2_core::run_room_gen::ContentLocks {
                neow: true,
                underdocks: true,
                darv: true,
                orobas: true,
                event1: true,
                event2: true,
                event3: true,
            }
        );
        ep["locked_epochs"] = json!(["EVENT2_EPOCH", "ACT4_EPOCH", "WHATEVER_EPOCH"]);
        assert_eq!(
            why_not(&ep).as_deref(),
            Some("locked epochs the engine does not model: ACT4_EPOCH, WHATEVER_EPOCH")
        );
        assert_eq!(
            content_locks(&ep),
            sts2_core::run_room_gen::ContentLocks {
                event2: true,
                ..sts2_core::run_room_gen::ContentLocks::NONE
            }
        );
        // The Fool's epochs are not in builds before v0.113.0.
        ep["locked_epochs"] = json!(["FOOL2_EPOCH"]);
        assert!(modelled_locked_epochs(&ep, sts2_core::GameVersion::V0_111_0).is_empty());

        // Mods: only what the tape says about them counts, never their names.
        let quiet = json!({"id": "A", "version": "1", "affects_gameplay": false, "patches_outside_ui": 200});
        let loud =
            json!({"id": "B", "version": "1", "affects_gameplay": true, "patches_outside_ui": 3});
        let mut m = ok.clone();
        m["mods"] = json!([quiet.clone()]);
        assert_eq!(why_not(&m), None);
        m["mods"] = json!([quiet.clone(), loud.clone(), {"id": "C", "affects_gameplay": true}]);
        assert_eq!(
            why_not(&m).as_deref(),
            Some("modded run (2 mods affect gameplay: B, C)")
        );
        m["mods"] = json!([loud]);
        m["modifiers"] = json!(["MODIFIER.SOME_MOD_MODIFIER"]);
        assert_eq!(
            why_not(&m).as_deref(),
            Some("modded run (1 mod affects gameplay: B)")
        );
        // No build inventory (an older tape): IDs alone refuse nothing.
        let mut old = ok.clone();
        old["mods"] = json!([{"id": "B", "version": "1"}]);
        assert_eq!(why_not(&old), None);
        let mut later = ok.clone();
        later["mods"] = json!([quiet.clone()]);
        later["later_mods_affecting_gameplay"] = json!(1);
        assert_eq!(
            why_not(&later).as_deref(),
            Some("modded run (1 mod in a resumed session affects gameplay)")
        );
        let mut recs = ok;
        recs["mods"] = json!([quiet]);
        recs["mod_records"] = json!(3);
        assert_eq!(
            why_not(&recs).as_deref(),
            Some("modded run (3 mod state or mod choice records)")
        );
    }

    #[test]
    fn unseen_encounters_apply_in_standard_non_custom_runs() {
        let h = json!({"build": "v0.114.0", "game_mode": 1, "modifiers": [],
                       "unseen_encounters": ["ENCOUNTER.VANTOM_BOSS", "ENCOUNTER.NIBBITS_WEAK"]});
        assert_eq!(
            discovery_unseen_encounters(&h),
            ["VANTOM_BOSS", "NIBBITS_WEAK"]
        );
        let mut custom = h.clone();
        custom["custom_game"] = json!(true);
        assert!(discovery_unseen_encounters(&custom).is_empty());
        let mut unsaid = h.clone();
        unsaid["modifiers"] = json!(["MODIFIER.TERMINAL"]);
        assert!(
            discovery_unseen_encounters(&unsaid).is_empty(),
            "modifiers, no flag: custom"
        );
        unsaid["custom_game"] = json!(false);
        assert_eq!(discovery_unseen_encounters(&unsaid).len(), 2);
        let mut daily = h.clone();
        daily["game_mode"] = json!(2);
        assert!(discovery_unseen_encounters(&daily).is_empty());
        let mut v111_custom = h.clone();
        v111_custom["build"] = json!("v0.111.0");
        v111_custom["game_mode"] = json!(3);
        assert!(discovery_unseen_encounters(&v111_custom).is_empty());
        assert!(
            discovery_unseen_encounters(&json!({"build": "v0.114.0", "game_mode": 1})).is_empty()
        );
    }

    #[test]
    fn select_keeps_the_longest_tape_per_seed() {
        let heads = vec![
            json!({"seed": "B", "build": "v0.114.0", "records": 5, "file": "b1"}),
            json!({"seed": "A", "build": "v0.114.0", "records": 5, "file": "a"}),
            json!({"seed": "B", "build": "v0.114.0", "records": 9, "file": "b2"}),
            json!({"seed": "C", "build": "v0.111.0", "records": 1, "file": "c"}),
        ];
        let out = select(heads);
        let files: Vec<&str> = out.iter().map(|h| h["file"].as_str().unwrap()).collect();
        assert_eq!(files, ["c", "a", "b2"]);
    }

    #[test]
    fn base_mode_names_modifiers() {
        let h = json!({"seed": "S", "build": "v0.114.0", "game_mode": 1, "characters": ["CHARACTER.IRONCLAD"],
                       "modifiers": ["MODIFIER.ALL_STAR"]});
        assert_eq!(base(&h)["mode"], "standard + all star");
        assert_eq!(base(&h)["character"], "IRONCLAD");
    }
}

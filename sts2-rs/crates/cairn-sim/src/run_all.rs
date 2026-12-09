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
/// - any mod choice record (kind 16, `mod_choice_records`): a mod showed its own screen, whose picks can move the
///   run's RNG;
/// - a mod state record (kind 14, `mod_state_records`) on a tape without a build inventory (`mod_inventory`), which
///   can't say whether the mod that kept it affects gameplay. With an inventory and no mod in it (or in a resumed
///   session) affecting gameplay, the state belongs to mods that declare `affects_gameplay: false`, which never block
///   a replay (spgn-spec `design/mod-declared-data.md` 7.1): a library keeping its own saved properties. If such a
///   declaration is wrong, the run shows as a divergence rather than a skip. A row from an older tape-convert has only
///   the total `mod_records`, which can't tell the two kinds apart, so it refuses as before;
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
    let count = |key| get(h, key).as_u64().unwrap_or(0);
    let plural = |n: u64| if n == 1 { "" } else { "s" };
    if get(h, "mod_state_records").is_null() && get(h, "mod_choice_records").is_null() {
        let records = count("mod_records");
        if records > 0 {
            return Some(format!(
                "modded run ({records} mod state or mod choice record{})",
                plural(records)
            ));
        }
    }
    let choices = count("mod_choice_records");
    if choices > 0 {
        return Some(format!(
            "modded run ({choices} mod choice record{}: a mod's own screen)",
            plural(choices)
        ));
    }
    let states = count("mod_state_records");
    if states > 0 && !truthy(get(h, "mod_inventory")) {
        return Some(format!(
            "modded run ({states} mod state record{} and no mod inventory to say whether their mods affect gameplay)",
            plural(states)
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

/// The engine's name for an act-1 model ID, or None for an act it does not have.
fn act1_name(id: &str) -> Option<&'static str> {
    match id {
        "ACT.OVERGROWTH" => Some("overgrowth"),
        "ACT.UNDERDOCKS" => Some("underdocks"),
        _ => None,
    }
}

/// The first act the game drew for this run: the tape's own (header `acts`, run params key 10, spgn-spec E19), else
/// the run history's `acts`. None when neither says, or names an act the engine does not have; the engine then draws
/// act 1 from the seed.
///
/// The game's draw (`ActModel.GetRandomList`) is not a function of the seed and unlocks alone: in single player
/// outside test mode, an unlocked Underdocks the profile has not discovered (`ProgressState.DiscoveredActs`) is taken
/// without reading the RNG (`ActModel.GetRandomList`: v0.111.0 `ActModel.cs:550`, v0.114.0 `:576`). No tape records
/// the discovered acts, but the drawn acts settle it, and they also cover a mod that changes the draw.
#[must_use]
pub fn recorded_act1(h: &Value, history: Option<&Value>) -> Option<&'static str> {
    let first = |v: &Value| crate::py::items(get(v, "acts")).first().map(py_str);
    first(h)
        .or_else(|| history.and_then(first))
        .and_then(|id| act1_name(&id))
}

/// Why the engine can't play the tape's first act: the tape's acts (E19) start with one the engine does not have,
/// such as a mod's.
#[must_use]
pub fn unknown_act1(h: &Value) -> Option<String> {
    let id = py_str(crate::py::items(get(h, "acts")).first()?);
    act1_name(&id)
        .is_none()
        .then(|| format!("act 1 is {id}, which the engine does not have"))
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
/// ([`crate::first_run::profile_runs`]).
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

/// Why a tape that starts mid-run is skipped when no run history (`.run` file) was found for it: the engine needs
/// the earlier floors to build the run it resumes.
pub const NO_HISTORY: &str =
    "the tape starts mid-run and no run history (.run file) was found for it";

/// `tape_run_all.why_not`: why a tape can't be replayed, or None.
#[must_use]
pub fn why_not(h: &Value) -> Option<String> {
    if truthy(get(h, "error")) {
        return Some(format!("unreadable: {}", py_str(get(h, "error"))));
    }
    // Co-op when the header says so; a header without a player count (null) is not co-op on that alone.
    let players = get(h, "player_count");
    if (!players.is_null() && !crate::py::py_eq(players, &json!(1)))
        || truthy(get(h, "multiplayer"))
    {
        return Some("co-op".into());
    }
    if let Some(why) = modded_run(h) {
        return Some(why);
    }
    if let Some(why) = locked_epochs(h) {
        return Some(why);
    }
    if let Some(why) = unknown_act1(h) {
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
        // A resume the replay can't place is the engine's limit, a skip; any other unreadable JSONL is an error.
        let tape = match crate::tape::load(&js) {
            Ok(t) => t,
            Err(e) => {
                let skip = e.contains(crate::tape::NO_SAVE_POINT);
                if skip {
                    row.insert("status".into(), json!("skipped"));
                    row.insert("why".into(), json!(e));
                    row.insert("divergences".into(), json!([]));
                } else {
                    row.insert("status".into(), json!("error"));
                    row.insert(
                        "divergences".into(),
                        json!([{"kind": "error", "field": "the driver can't read it", "recorded": e}]),
                    );
                }
                eprintln!("{seed} {}  {e}", if skip { "skipped" } else { "error  " });
                results.push(Value::Object(row));
                continue;
            }
        };
        let history = history_dir.and_then(|d| read_history(&d.join(format!("{seed}.run"))));
        let res = match crate::start(tape, history, keep_going, false) {
            crate::Start::Driver(mut d) => d.run().to_value(),
            crate::Start::Skipped(why) => {
                json!({"status": "skipped", "why": why, "divergences": []})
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

/// Make `history_dir/SEED.run` for each seed that `from` (folders of the game's run histories) has a run of. The
/// game's files are only ever copied (into `history_dir/raw/`, once each), never read in place.
pub fn fetch_histories(seeds: &[String], history_dir: &Path, from: &[std::path::PathBuf]) {
    let want: Vec<&String> = seeds
        .iter()
        .filter(|s| !history_dir.join(format!("{s}.run")).exists())
        .collect();
    if want.is_empty() {
        return;
    }
    let raw = history_dir.join("raw");
    if std::fs::create_dir_all(&raw).is_err() {
        return;
    }
    for (n, d) in from.iter().enumerate() {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        for f in rd.filter_map(Result::ok).map(|e| e.path()) {
            if f.extension().and_then(|x| x.to_str()) != Some("run") || !f.is_file() {
                continue;
            }
            let name = f
                .file_name()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dest = raw.join(format!("{n}-{name}"));
            if !dest.exists() {
                let _ = std::fs::copy(&f, &dest);
            }
        }
    }
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&raw)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|f| f.extension().and_then(|x| x.to_str()) == Some("run"))
                .collect()
        })
        .unwrap_or_default();
    files.sort_by_key(|p| p.display().to_string().to_lowercase());
    let files: Vec<(std::path::PathBuf, Vec<u8>)> = files
        .into_iter()
        .filter_map(|f| std::fs::read(&f).ok().map(|b| (f, b)))
        .collect();
    for seed in want {
        let needle = format!("\"seed\": \"{seed}\"");
        let needle = needle.as_bytes();
        if let Some((f, _)) = files
            .iter()
            .find(|(_, b)| b.windows(needle.len()).any(|w| w == needle))
        {
            let _ = std::fs::copy(f, history_dir.join(format!("{seed}.run")));
        }
    }
}

/// Where `run-all --spgn` finds and keeps its files.
#[derive(Debug)]
pub struct SpgnRun<'a> {
    /// Folders of `.spgn` tapes (copies, only read).
    pub dirs: Vec<std::path::PathBuf>,
    /// tape-convert's executable.
    pub tape_convert: &'a Path,
    /// The inventory written: one header per tape, with the folder it is in (`dir`).
    pub inventory: &'a Path,
    /// The converted tapes, `SEED.jsonl`; a tape converted before is not converted again.
    pub jsonl_dir: &'a Path,
    /// The run histories, `SEED.run`.
    pub history_dir: &'a Path,
    /// Folders of the game's run histories that missing `SEED.run` files are copied from ([`fetch_histories`]).
    pub game_history: Vec<std::path::PathBuf>,
    /// A folder of game builds (`<build>/data_sts2_*_x86_64`): each tape is converted with its own build's game
    /// data when it is there ([`crate::convert::convert_by_build`]), else with the inherited `STS2_DATA`.
    pub game_builds: Option<&'a Path>,
    /// `TapeDriver`'s `keep_going`.
    pub keep_going: usize,
}

/// `tape_run_all.main`: read every tape's header, convert every usable tape (again), copy the run histories
/// of their seeds, and replay them ([`run_all`]); a tape whose conversion failed is a `skipped` row with the reason.
///
/// # Errors
/// tape-convert can't read the folders, or the inventory can't be written.
pub fn run_spgn(o: &SpgnRun<'_>) -> Result<Vec<Value>, String> {
    let dirs: Vec<std::path::PathBuf> = o.dirs.iter().filter(|d| d.is_dir()).cloned().collect();
    let mut heads = crate::convert::inventory(o.tape_convert, &dirs)?;
    for h in &mut heads {
        let file = py_str(get(h, "file"));
        if let Some(d) = dirs.iter().find(|d| d.join(&file).exists()) {
            h["dir"] = json!(d.display().to_string());
        }
    }
    let mut text = String::new();
    for h in &heads {
        text.push_str(&h.to_string());
        text.push('\n');
    }
    std::fs::write(o.inventory, text).map_err(|e| format!("{}: {e}", o.inventory.display()))?;
    let best = select(heads.clone());
    let src =
        |h: &Value| Path::new(get(h, "dir").as_str().unwrap_or("")).join(py_str(get(h, "file")));
    let usable: Vec<&Value> = best.iter().filter(|h| why_not(h).is_none()).collect();
    std::fs::create_dir_all(o.jsonl_dir).map_err(|e| format!("{}: {e}", o.jsonl_dir.display()))?;
    // Every usable tape is converted again on each run, in one tape-convert process per game build (its start-up
    // loads the game's DLL): about a second a tape, and the JSONL then always matches the current converter (a
    // convert-once cache kept rows from before a header field, such as `acts`, was added).
    let todo: Vec<(std::path::PathBuf, std::path::PathBuf, String)> = usable
        .iter()
        .map(|h| {
            (
                src(h),
                o.jsonl_dir
                    .join(format!("{}.jsonl", py_str(get(h, "seed")))),
                py_str(get(h, "build")),
            )
        })
        .collect();
    let failed: std::collections::BTreeMap<std::path::PathBuf, String> =
        crate::convert::convert_by_build(o.tape_convert, &todo, o.game_builds)
            .into_iter()
            .filter_map(|(k, v)| v.map(|e| (k, e)))
            .collect();
    let seeds: Vec<String> = usable.iter().map(|h| py_str(get(h, "seed"))).collect();
    fetch_histories(&seeds, o.history_dir, &o.game_history);
    let key = |v: &Value| {
        if truthy(get(v, "seed")) {
            py_str(get(v, "seed"))
        } else {
            py_str(get(v, "file"))
        }
    };
    let by_key: std::collections::BTreeMap<String, &Value> =
        best.iter().map(|h| (key(h), h)).collect();
    let mut results = run_all(heads, o.jsonl_dir, Some(o.history_dir), o.keep_going);
    for r in &mut results {
        if let Some(err) = by_key.get(&key(r)).and_then(|h| failed.get(&src(h))) {
            // Our converter failing is a fault to see, not a tape the engine can't model: an error, as in `check`.
            r["status"] = json!("error");
            if let Some(o) = r.as_object_mut() {
                o.remove("why");
            }
            r["divergences"] =
                json!([{"kind": "error", "field": "tape-convert failed", "recorded": err}]);
        }
    }
    Ok(results)
}

/// Python's `str.title()`.
fn title(s: &str) -> String {
    let mut out = String::new();
    let mut prev_cased = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_cased {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            prev_cased = true;
        } else {
            out.push(c);
            prev_cased = false;
        }
    }
    out
}

fn esc(x: &Value) -> String {
    py_str(x).replace('|', "\\|").replace('\n', " ")
}

/// A hand triage of a first divergence: the tape's seed, the tape record it is at, and its cause.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Triage {
    /// The tape's seed.
    pub seed: String,
    /// The tape record (`s`) of the first divergence.
    pub record: i64,
    /// What caused it.
    pub cause: String,
}

/// `tape-results.md` for the `tape-results.json` rows: the replayed tapes with their first divergence and its
/// `triage` cause, the mid-run starts, and the tapes that can't be replayed.
#[must_use]
pub fn results_md(results: &[Value], triage: &[Triage]) -> String {
    let s = |v: &Value| py_str(v);
    let run: Vec<&Value> = results
        .iter()
        .filter(|r| get(r, "status") != "skipped")
        .collect();
    let skipped: Vec<&Value> = results
        .iter()
        .filter(|r| get(r, "status") == "skipped")
        .collect();
    let mut out: Vec<String> = vec![
        "# Spire Mentor replay accuracy: SPGN tapes".into(),
        String::new(),
        "Each usable tape (single player, no modifiers but the ones the engine models, not a daily, deduped by seed) \
         replayed through Spire Mentor's engine. A run either reaches the tape's end with every checkpoint matching, \
         or stops at its first divergence. Generated by `cairn-sim run-all --md`; row numbers are tape record \
         indexes."
            .into(),
        String::new(),
        "| Seed | Build | Char | A | Mode | Reached / tape floors | Tape result | Decisions | Plays | Checks | Result \
         | First divergence (floor, record, field: recorded vs engine) | Cause (triage) |"
            .into(),
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|".into(),
    ];
    for r in &run {
        let d = get(r, "divergences").get(0);
        let div = d.map_or_else(
            || "none".to_string(),
            |d| {
                format!(
                    "f{} #{} {} **{}**: {} vs {}",
                    s(get(d, "floor")),
                    s(get(d, "s")),
                    s(get(d, "kind")),
                    esc(get(d, "field")),
                    crate::py::cut(&esc(get(d, "recorded")), 120),
                    crate::py::cut(&esc(get(d, "engine")), 120)
                )
            },
        );
        let status = s(get(r, "status"));
        let res = match status.as_str() {
            "end" => "matched to end",
            "diverged" => "diverged",
            "error" => "driver error",
            other => other,
        };
        let cause = d.map_or_else(String::new, |d| {
            triage
                .iter()
                .find(|t| {
                    get(r, "seed").as_str() == Some(&*t.seed)
                        && crate::py::py_eq(get(d, "s"), &json!(t.record))
                })
                .map_or_else(|| "not triaged".to_string(), |t| t.cause.clone())
        });
        let result = if truthy(get(r, "result")) {
            s(get(r, "result"))
        } else {
            "unfinished".into()
        };
        out.push(format!(
            "| {} | {} | {} | {} | {} | {} / {} | {result} | {} | {} | {} | {res} | {div} | {cause} |",
            s(get(r, "seed")),
            s(get(r, "build")),
            title(&s(get(r, "character"))),
            s(get(r, "ascension")),
            s(get(r, "mode")),
            s(get(r, "floor")),
            s(get(r, "claimed_floor")),
            s(get(r, "decisions")),
            s(get(r, "plays")),
            s(get(r, "checks")),
        ));
    }
    let mid: Vec<&&Value> = run.iter().filter(|r| truthy(get(r, "start"))).collect();
    if !mid.is_empty() {
        out.extend([
            String::new(),
            format!("## Mid-run starts ({})", mid.len()),
            String::new(),
            "Tapes whose recording began partway through the run. The engine is fast-forwarded through the earlier \
             floors from the game's run history (cairn-sim's `history` module), then checked against the tape's \
             first record: the deck checksum, the relic count, and every RNG stream the skipped fights don't use."
                .into(),
            String::new(),
            "| Seed | Fast-forwarded floors | Deck checksum | Relics (tape, engine) | RNG streams off (tape, engine) \
             | Notes |"
                .into(),
            "|---|---|---|---|---|---|".into(),
        ]);
        for r in mid {
            let st = get(r, "start");
            let rng = get(st, "rng_off");
            let notes: Vec<String> = crate::py::items(get(st, "notes"))
                .iter()
                .map(py_str)
                .collect();
            out.push(format!(
                "| {} | 1–{} | {} | {} | {} | {} |",
                s(get(r, "seed")),
                s(get(st, "from_floor")),
                if truthy(get(st, "deck_crc_ok")) {
                    "match"
                } else {
                    "differs"
                },
                esc(get(st, "relic_count")),
                if truthy(rng) { esc(rng) } else { "none".into() },
                esc(&json!(notes.join("; "))),
            ));
        }
    }
    out.extend([
        String::new(),
        format!("## Not replayable ({})", skipped.len()),
        String::new(),
        "| Seed | Build | Char | Mode | Why |".into(),
        "|---|---|---|---|---|".into(),
    ]);
    for r in skipped {
        out.push(format!(
            "| {} | {} | {} | {} | {} |",
            s(get(r, "seed")),
            s(get(r, "build")),
            title(&s(get(r, "character"))),
            s(get(r, "mode")),
            esc(get(r, "why"))
        ));
    }
    out.join("\n") + "\n"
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
        // No player count: only the multiplayer flag says co-op.
        coop["player_count"] = Value::Null;
        assert_eq!(why_not(&coop), None);
        coop["multiplayer"] = json!(true);
        assert_eq!(why_not(&coop).as_deref(), Some("co-op"));
        let mut mods = ok.clone();
        mods["modifiers"] = json!(["MODIFIER.TERMINAL", "MODIFIER.HEADSTART"]);
        assert_eq!(
            why_not(&mods).as_deref(),
            Some("modded run (modifier not in the base game: HEADSTART)")
        );
        let mut mode = ok.clone();
        mode["game_mode"] = json!(5);
        assert_eq!(why_not(&mode).as_deref(), Some("game mode 5"));
        mode["game_mode"] = json!(3);
        assert_eq!(why_not(&mode), None, "Dread (3 from v0.113)");
        let mut ids = ok.clone();
        ids["has_net_ids"] = json!(false);
        assert_eq!(
            why_not(&ids).as_deref(),
            Some("no net-ID table, payloads can't be decoded")
        );

        // The profile's first run (header key 106 or E9 number of runs 0, as tape-convert's `first_run`) is
        // simulated with the first-run rules.
        let mut first = ok.clone();
        first["first_run"] = json!(true);
        assert_eq!(why_not(&first), None);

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
        // A row from an older tape-convert: only the total, so it refuses.
        let mut recs = ok.clone();
        recs["mods"] = json!([quiet.clone()]);
        recs["mod_records"] = json!(3);
        assert_eq!(
            why_not(&recs).as_deref(),
            Some("modded run (3 mod state or mod choice records)")
        );
        // Mod state from mods that all declare affects_gameplay: false (a library's saved properties) refuses nothing.
        let mut state = ok.clone();
        state["mods"] = json!([quiet.clone()]);
        state["mod_inventory"] = json!(true);
        state["mod_records"] = json!(10);
        state["mod_state_records"] = json!(10);
        state["mod_choice_records"] = json!(0);
        assert_eq!(why_not(&state), None);
        // ...but a mod's own screen (kind 16) still does.
        let mut choice = state.clone();
        choice["mod_records"] = json!(11);
        choice["mod_choice_records"] = json!(1);
        assert_eq!(
            why_not(&choice).as_deref(),
            Some("modded run (1 mod choice record: a mod's own screen)")
        );
        // A gameplay mod, in the header or a resumed session, refuses as before whatever the records are.
        let mut loud_state = state.clone();
        loud_state["mods"] = json!([quiet.clone(), {"id": "B", "affects_gameplay": true}]);
        assert_eq!(
            why_not(&loud_state).as_deref(),
            Some("modded run (1 mod affects gameplay: B)")
        );
        let mut later_state = state.clone();
        later_state["later_mods_affecting_gameplay"] = json!(2);
        assert_eq!(
            why_not(&later_state).as_deref(),
            Some("modded run (2 mods in a resumed session affect gameplay)")
        );
        // Mod state on a tape without a build inventory: nothing says what its mods did.
        let mut no_inv = ok;
        no_inv["mods"] = json!([{"id": "B", "version": "1"}]);
        no_inv["mod_inventory"] = json!(false);
        no_inv["mod_state_records"] = json!(1);
        no_inv["mod_choice_records"] = json!(0);
        assert_eq!(
            why_not(&no_inv).as_deref(),
            Some("modded run (1 mod state record and no mod inventory to say whether their mods affect gameplay)")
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
    fn recorded_act1_takes_the_tape_then_the_history() {
        let acts = |a: &str| json!({"acts": [a, "ACT.HIVE", "ACT.GLORY"]});
        // The tape's own acts (E19) come first.
        assert_eq!(
            recorded_act1(&acts("ACT.UNDERDOCKS"), Some(&acts("ACT.OVERGROWTH"))),
            Some("underdocks")
        );
        // Without them, the run history's.
        assert_eq!(
            recorded_act1(&json!({}), Some(&acts("ACT.UNDERDOCKS"))),
            Some("underdocks")
        );
        assert_eq!(
            recorded_act1(&json!({"acts": null}), Some(&acts("ACT.OVERGROWTH"))),
            Some("overgrowth")
        );
        // Neither, or an act the engine does not have: the engine draws it.
        assert_eq!(recorded_act1(&json!({}), None), None);
        assert_eq!(recorded_act1(&json!({}), Some(&acts("ACT.EXORDIUM"))), None);
    }

    #[test]
    fn an_unknown_first_act_on_the_tape_is_refused() {
        let h = |a: &str| {
            json!({"player_count": 1, "has_net_ids": true, "build": "v0.114.0", "game_mode": 1,
                                 "acts": [a, "ACT.HIVE", "ACT.GLORY"]})
        };
        assert_eq!(unknown_act1(&h("ACT.UNDERDOCKS")), None);
        assert_eq!(
            why_not(&h("ACT.EXORDIUM")).as_deref(),
            Some("act 1 is ACT.EXORDIUM, which the engine does not have")
        );
        assert_eq!(unknown_act1(&json!({})), None);
    }

    #[test]
    fn base_mode_names_modifiers() {
        let h = json!({"seed": "S", "build": "v0.114.0", "game_mode": 1, "characters": ["CHARACTER.IRONCLAD"],
                       "modifiers": ["MODIFIER.ALL_STAR"]});
        assert_eq!(base(&h)["mode"], "standard + all star");
        assert_eq!(base(&h)["character"], "IRONCLAD");
    }

    #[test]
    fn results_md_rows_and_triage() {
        let rows = vec![
            json!({"seed": "AAA", "build": "v0.114.0", "character": "IRONCLAD", "ascension": 3, "mode": "standard",
                   "floor": 9, "claimed_floor": 48, "result": null, "decisions": 4, "plays": 5, "checks": 6,
                   "status": "diverged", "divergences": [{"floor": 9, "s": 69, "kind": "room", "field": "gold|x",
                   "recorded": [1, "a"], "engine": null}]}),
            json!({"seed": "BBB", "build": "v0.114.0", "character": "SILENT", "mode": "standard",
                   "status": "skipped", "why": "co-op", "divergences": []}),
        ];
        let triage = [Triage {
            seed: "AAA".into(),
            record: 69,
            cause: "console".into(),
        }];
        let md = results_md(&rows, &triage);
        assert!(md.contains(
            r"| AAA | v0.114.0 | Ironclad | 3 | standard | 9 / 48 | unfinished | 4 | 5 | 6 | diverged | f9 #69 room **gold\|x**: [1, 'a'] vs None | console |"
        ));
        assert!(md.contains("## Not replayable (1)"));
        assert!(md.contains("| BBB | v0.114.0 | Silent | standard | co-op |"));
        assert!(!md.contains("Mid-run"));
    }
}

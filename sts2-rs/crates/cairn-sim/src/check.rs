//! The simulator step of a test-environment check (`cairn-sim check`): every recording in a folder of copies,
//! through tape-convert and the tape driver, one result file each and a summary. A port of mentor-accuracy's
//! `sim_check.py`.
//!
//! A tape recorded from a continued save (it starts mid-run) needs the run's history, the game's `.run` file: it is
//! looked up as Cairn Playback does (`RunHistoryLookup.Pick`, [`find_history`]); with none, the tape is skipped with
//! the reason. A recording the engine can't model ([`crate::run_all::why_not`]) gets a `skipped` line with the reason.
//! Spire Codex journals (`.jsonl`) are listed as skipped: their replay was removed (parked in mentor-accuracy's git
//! history).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::py::{get, py_eq, py_str, truthy};

/// The paths a `;`-separated target names, trimmed, empty parts left out.
fn split_paths(s: &str) -> Vec<PathBuf> {
    s.split(';')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Paths sorted the way Python sorts Windows paths (case-insensitively).
fn sort_paths(v: &mut [PathBuf]) {
    v.sort_by_key(|p| p.display().to_string().to_lowercase());
}

/// The recordings a target names: each `;`-separated part is a file, or a folder whose `.spgn` and `.jsonl` files
/// are taken (sorted).
#[must_use]
pub fn files_in(target: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in split_paths(target) {
        if p.is_dir() {
            let mut fs: Vec<PathBuf> = std::fs::read_dir(&p)
                .map(|rd| {
                    rd.filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|f| {
                            matches!(
                                f.extension().and_then(|e| e.to_str()),
                                Some("spgn" | "jsonl")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            sort_paths(&mut fs);
            out.extend(fs);
        } else if p.exists() {
            out.push(p);
        }
    }
    out
}

/// Where run histories are looked up: the `extra` folders, a `history` folder in each target folder, and `own`
/// (the harness's copies).
#[must_use]
pub fn history_dirs(target: &str, extra: &str, own: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = split_paths(extra);
    dirs.extend(
        split_paths(target)
            .into_iter()
            .filter(|p| p.is_dir())
            .map(|p| p.join("history")),
    );
    dirs.extend(own.map(Path::to_path_buf));
    dirs
}

/// Whether a converted tape opens on a `RunStart` after the run's first floor (a recording of a continued save), so
/// the engine needs the run's history to play the floors before it ([`crate::seek`]'s `needs_history`).
#[must_use]
pub fn starts_mid_run(jsonl: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(jsonl) else {
        return false;
    };
    for line in text.lines().skip(1) {
        let Ok(r) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if get(&r, "kind").as_str() == Some("Boundary")
            && get(&r, "type").as_str() == Some("RunStart")
        {
            return truthy(get(&r, "floor"));
        }
    }
    false
}

/// The UTC time in a recorder file name (`SEED_20261008T025313Z_victory.spgn`) as Unix seconds, or None.
#[must_use]
pub fn recorded_at(file_name: &str) -> Option<i64> {
    let bytes = file_name.as_bytes();
    (0..bytes.len()).find_map(|start| {
        let stamp = bytes.get(start..start + 17)?;
        let digits = |r: std::ops::Range<usize>| stamp[r].iter().all(u8::is_ascii_digit);
        if stamp[0] != b'_'
            || !digits(1..9)
            || stamp[9] != b'T'
            || !digits(10..16)
            || stamp[16] != b'Z'
        {
            return None;
        }
        let num = |r: std::ops::Range<usize>| -> i64 {
            std::str::from_utf8(&stamp[r])
                .ok()
                .and_then(|x| x.parse().ok())
                .unwrap_or(0)
        };
        let (year, month, day) = (num(1..5), num(5..7), num(7..9));
        let (hour, minute, second) = (num(10..12), num(12..14), num(14..16));
        // `datetime.strptime` refuses an impossible date; the ranges are its checks.
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hour > 23
            || minute > 59
            || second > 61
        {
            return None;
        }
        Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
    })
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The run history (a `.run` file under any of `dirs`, only read) for the tape with header `h`, or None.
///
/// The match is Cairn Playback's (`RunHistoryLookup.Pick`): same seed, then build, ascension and characters where
/// the file says them; the file with the tape's recorded start time (E16) if there is one; otherwise, of several runs
/// of the seed, the latest that began before the tape was written.
#[must_use]
pub fn find_history(h: &Value, dirs: &[PathBuf]) -> Option<(PathBuf, Value)> {
    let seed = get(h, "seed");
    if !truthy(seed) {
        return None;
    }
    let needle = format!("\"{}\"", py_str(seed));
    let mut paths = BTreeSet::new();
    for d in dirs.iter().filter(|d| d.is_dir()) {
        walk_runs(d, &mut paths);
    }
    let mut paths: Vec<PathBuf> = paths.into_iter().collect();
    sort_paths(&mut paths);
    let mut found: Vec<(i64, PathBuf, Value)> = Vec::new();
    for path in paths {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !text.contains(&needle) {
            continue;
        }
        let Ok(root) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if !root.is_object() || get(&root, "seed") != seed {
            continue;
        }
        let (build, build_id) = (get(h, "build"), get(&root, "build_id"));
        if truthy(build)
            && truthy(build_id)
            && py_str(build_id).to_lowercase() != py_str(build).to_lowercase()
        {
            continue;
        }
        let asc = get(&root, "ascension");
        if asc.is_i64() && !get(h, "ascension").is_null() && !py_eq(asc, get(h, "ascension")) {
            continue;
        }
        let chars = get(h, "characters");
        if let Some(players) = get(&root, "players").as_array() {
            if truthy(chars) {
                let theirs: Vec<Value> = players
                    .iter()
                    .map(|p| get(p, "character").clone())
                    .collect();
                if !py_eq(&Value::Array(theirs), chars) {
                    continue;
                }
            }
        }
        let start = get(&root, "start_time").as_i64().unwrap_or(0);
        found.push((start, path, root));
    }
    if found.is_empty() {
        return None;
    }
    let exact = get(h, "start_time");
    if !exact.is_null() {
        if let Some((_, path, root)) = found.iter().find(|(s, _, _)| py_eq(&json!(s), exact)) {
            return Some((path.clone(), root.clone()));
        }
    }
    if found.len() > 1 {
        if let Some(at) = recorded_at(get(h, "file").as_str().unwrap_or("")) {
            let before: Vec<_> = found.iter().filter(|f| f.0 <= at).cloned().collect();
            if !before.is_empty() {
                found = before;
            }
        }
    }
    // Python's `max`: the first of equal starts.
    let mut best = 0;
    for (i, f) in found.iter().enumerate() {
        if f.0 > found[best].0 {
            best = i;
        }
    }
    let (_, path, root) = found.swap_remove(best);
    Some((path, root))
}

fn walk_runs(dir: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            walk_runs(&p, out);
        } else if p.extension().and_then(|x| x.to_str()) == Some("run") {
            out.insert(p);
        }
    }
}

/// What a check needs besides its recordings.
#[derive(Debug)]
pub struct Options<'a> {
    /// tape-convert's executable.
    pub tape_convert: &'a Path,
    /// The `cairn-sim` executable each tape is replayed with (a process per tape, so an engine crash is one tape's
    /// error, not the step's).
    pub cairn_sim: &'a Path,
    /// Where run histories are looked up ([`history_dirs`]).
    pub history_dirs: Vec<PathBuf>,
    /// Where the converted tapes go while the check runs.
    pub scratch: &'a Path,
    /// A folder of game builds: each tape is converted with its own build's game data when it is there
    /// ([`crate::convert::convert_by_build`]).
    pub game_builds: Option<&'a Path>,
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Replay a converted tape with the `cairn-sim replay` binary; `history`: the run's `.run` file, for a tape that
/// starts mid-run.
fn replay_tape(
    exe: &Path,
    jsonl: &Path,
    history: Option<&Path>,
) -> Result<Map<String, Value>, String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("replay").arg(jsonl).arg("--json");
    if let Some(h) = history {
        cmd.arg("--history").arg(h);
    }
    let out = cmd
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        let n = err.chars().count();
        let tail: String = err.chars().skip(n.saturating_sub(300)).collect();
        let code = out
            .status
            .code()
            .map_or_else(|| "signal".into(), |c| c.to_string());
        return Err(format!("cairn-sim failed ({code}): {tail}"));
    }
    let mut res =
        obj(serde_json::from_slice(&out.stdout).map_err(|e| format!("cairn-sim output: {e}"))?);
    res.insert("driver".into(), json!("cairn-sim"));
    Ok(res)
}

/// Check one tape from its header and its conversion (the JSONL, or the conversion's error); a tape that starts
/// mid-run with its run history from `hist_dirs`.
#[must_use]
pub fn check_tape(
    path: &Path,
    h: Option<&Value>,
    js: Option<&Result<PathBuf, String>>,
    exe: &Path,
    hist_dirs: &[PathBuf],
) -> Value {
    let name = file_name(path);
    let Some(h) = h else {
        return json!({"file": name, "status": "skipped", "why": "tape-convert could not read the header"});
    };
    let character = get(h, "characters")
        .as_array()
        .and_then(|c| c.first())
        .map_or_else(
            || "?".to_string(),
            |c| py_str(c).rsplit('.').next().unwrap_or("").to_string(),
        );
    let mut base = obj(
        json!({"file": name, "seed": get(h, "seed"), "build": get(h, "build"),
        "character": character, "claimed_floor": get(h, "claimed_floor")}),
    );
    let with = |base: &mut Map<String, Value>, kv: Value| {
        base.extend(obj(kv));
        Value::Object(base.clone())
    };
    if let Some(why) = crate::run_all::why_not(h) {
        return with(&mut base, json!({"status": "skipped", "why": why}));
    }
    let js = match js {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            return with(
                &mut base,
                json!({"status": "error", "why": format!("tape-convert failed: {e}")}),
            )
        }
        None => {
            return with(
                &mut base,
                json!({"status": "error", "why": "tape-convert failed: None"}),
            )
        }
    };
    let mut history = None;
    if starts_mid_run(js) {
        let mut hh = h.clone();
        hh["file"] = json!(name);
        let Some((p, _)) = find_history(&hh, hist_dirs) else {
            return with(
                &mut base,
                json!({"status": "skipped",
                       "why": "the tape starts mid-run and no run history (.run file) was found for it"}),
            );
        };
        base.insert("history".into(), json!(file_name(&p)));
        history = Some(p);
    }
    match replay_tape(exe, js, history.as_deref()) {
        Ok(res) => {
            base.extend(res);
            Value::Object(base)
        }
        Err(e) => json!({"file": name, "status": "error", "why": e}),
    }
}

/// A journal: its replay was removed (parked).
#[must_use]
pub fn check_journal(path: &Path) -> Value {
    json!({"file": file_name(path), "status": "skipped", "why": "Codex journal replay removed (parked)"})
}

/// The one-line summary of a result (`summary.json`'s row) and the line printed for it.
#[must_use]
pub fn summary_line(path: &Path, res: &Value) -> (Value, String) {
    let first = get(res, "divergences")
        .get(0)
        .cloned()
        .unwrap_or(Value::Null);
    let line = json!({"file": file_name(path), "status": get(res, "status"), "floor": get(res, "floor"),
                      "why": get(res, "why"), "first_divergence": first});
    let detail = if truthy(get(res, "why")) {
        py_str(get(res, "why"))
    } else if first.is_null() {
        String::new()
    } else {
        format!(
            "{} {} at floor {}",
            py_str(get(&first, "kind")),
            py_str(get(&first, "field")),
            py_str(get(&first, "floor"))
        )
    };
    let floor = res.get("floor").map_or_else(|| "-".into(), py_str);
    let text = format!(
        "{}  {}  floor {floor}  {detail}",
        file_name(path),
        py_str(get(res, "status"))
    );
    (line, text)
}

/// Check every recording `files_in(target)` names: the per-recording results, in order, with their paths.
/// `on_result` sees each as it is made (the command line writes and prints it).
pub fn check(
    target: &str,
    o: &Options<'_>,
    mut on_result: impl FnMut(&Path, &Value),
) -> Vec<(PathBuf, Value)> {
    let files = files_in(target);
    // Headers and conversions for every tape up front: one tape-convert start each, not one per tape.
    let spgns: Vec<PathBuf> = files
        .iter()
        .filter(|f| f.extension().and_then(|e| e.to_str()) == Some("spgn"))
        .cloned()
        .collect();
    let heads = crate::convert::headers(o.tape_convert, &spgns);
    let usable: Vec<&PathBuf> = spgns
        .iter()
        .filter(|f| {
            heads
                .get(*f)
                .is_some_and(|h| crate::run_all::why_not(h).is_none())
        })
        .collect();
    let pairs: Vec<(PathBuf, PathBuf, String)> = usable
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let build = heads
                .get(*p)
                .map(|h| py_str(get(h, "build")))
                .unwrap_or_default();
            (
                (*p).clone(),
                o.scratch.join(format!("{i}-{stem}.jsonl")),
                build,
            )
        })
        .collect();
    let errs = crate::convert::convert_by_build(o.tape_convert, &pairs, o.game_builds);
    let converted: std::collections::BTreeMap<PathBuf, Result<PathBuf, String>> = pairs
        .into_iter()
        .map(|(src, dst, _)| {
            let r = match errs.get(&src) {
                Some(Some(e)) => Err(e.clone()),
                _ => Ok(dst),
            };
            (src, r)
        })
        .collect();
    let mut out = Vec::new();
    for f in files {
        let res = if f.extension().and_then(|e| e.to_str()) == Some("spgn") {
            check_tape(
                &f,
                heads.get(&f),
                converted.get(&f),
                o.cairn_sim,
                &o.history_dirs,
            )
        } else {
            check_journal(&f)
        };
        on_result(&f, &res);
        out.push((f, res));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_at_reads_the_file_name() {
        assert_eq!(
            recorded_at("SEED_20261008T025313Z_victory.spgn"),
            Some(1_791_427_993)
        );
        assert_eq!(recorded_at("SEED_victory.spgn"), None);
        assert_eq!(recorded_at("SEED_20261308T025313Z.spgn"), None);
    }

    #[test]
    fn find_history_matches_like_playback() {
        let dir = std::env::temp_dir().join(format!("cairn-sim-hist-{}", std::process::id()));
        let sub = dir.join("profile1");
        std::fs::create_dir_all(&sub).unwrap();
        let run = |start: i64, asc: i64| {
            json!({"seed": "ABC", "build_id": "v0.114.0", "ascension": asc, "start_time": start,
                   "players": [{"character": "CHARACTER.IRONCLAD"}]})
            .to_string()
        };
        std::fs::write(sub.join("a.run"), run(100, 5)).unwrap();
        std::fs::write(sub.join("b.run"), run(300, 5)).unwrap();
        std::fs::write(sub.join("c.run"), run(200, 5)).unwrap();
        std::fs::write(sub.join("d.run"), run(400, 9)).unwrap();
        std::fs::write(sub.join("e.run"), "{\"seed\": \"OTHER\"}").unwrap();
        let h = json!({"seed": "ABC", "build": "V0.114.0", "ascension": 5,
                       "characters": ["CHARACTER.IRONCLAD"], "file": "ABC.spgn"});
        let dirs = [dir.clone()];
        let name = |r: Option<(PathBuf, Value)>| r.map(|(p, _)| file_name(&p));
        // The latest run of the seed, the other ascension left out.
        assert_eq!(name(find_history(&h, &dirs)).as_deref(), Some("b.run"));
        // The recorded start time wins.
        let mut exact = h.clone();
        exact["start_time"] = json!(100);
        assert_eq!(name(find_history(&exact, &dirs)).as_deref(), Some("a.run"));
        // The latest that began before the tape was written (1970-01-01T00:04:10Z = 250).
        let mut at = h.clone();
        at["file"] = json!("ABC_19700101T000410Z_victory.spgn");
        assert_eq!(name(find_history(&at, &dirs)).as_deref(), Some("c.run"));
        let mut other = h.clone();
        other["characters"] = json!(["CHARACTER.SILENT"]);
        assert_eq!(name(find_history(&other, &dirs)), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn summary_line_says_why_or_where() {
        let p = Path::new("x/T.spgn");
        let (_, skipped) = summary_line(p, &json!({"status": "skipped", "why": "co-op"}));
        assert_eq!(skipped, "T.spgn  skipped  floor -  co-op");
        let res = json!({"status": "diverged", "floor": 7,
                         "divergences": [{"kind": "deck", "field": "cards", "floor": 7}]});
        let (line, text) = summary_line(p, &res);
        assert_eq!(text, "T.spgn  diverged  floor 7  deck cards at floor 7");
        assert_eq!(line["first_divergence"]["field"], "cards");
        assert_eq!(line["why"], Value::Null);
    }
}

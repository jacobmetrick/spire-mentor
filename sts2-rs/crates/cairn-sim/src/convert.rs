//! tape-convert, the converter built on the game's own SPGN reader, run as a child process: tape headers
//! (`inventory`) and conversions to the JSONL this crate replays (`convert-many`). A port of mentor-accuracy's
//! `tapes.py` (`headers`, `convert_pairs`). Each call starts one tape-convert process, whose start-up loads the
//! game's DLL, so callers batch their tapes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::py::{get, py_str};

fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// `tape-convert inventory ARGS...`: one header per tape, for files or folders of tapes.
///
/// # Errors
/// tape-convert can't be started or fails.
pub fn inventory(exe: &Path, args: &[PathBuf]) -> Result<Vec<Value>, String> {
    let out = Command::new(exe)
        .arg("inventory")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    if !out.status.success() {
        return Err(format!(
            "tape-convert inventory failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(json_lines(&String::from_utf8_lossy(&out.stdout)))
}

/// `tape-convert inventory` over files: the header lines it printed, even when it then failed, and whether it ran to
/// the end. `Err` only when it can't be started.
fn inventory_partial(exe: &Path, paths: &[PathBuf]) -> Result<(Vec<Value>, bool), String> {
    let out = Command::new(exe)
        .arg("inventory")
        .args(paths)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    Ok((
        json_lines(&String::from_utf8_lossy(&out.stdout)),
        out.status.success(),
    ))
}

/// Pair header lines with the files they came from, by file name and in order: tape-convert prints one line per
/// file (an `error` line for a tape it can't read), but a line can be missing when it stops early, and another file's
/// line must not shift onto the wrong tape.
fn match_headers(paths: &[PathBuf], lines: Vec<Value>) -> BTreeMap<PathBuf, Value> {
    let mut out = BTreeMap::new();
    let mut next = 0;
    for h in lines {
        let Some(name) = get(&h, "file").as_str().map(str::to_owned) else {
            continue;
        };
        let at = paths[next..]
            .iter()
            .position(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == name));
        if let Some(i) = at {
            out.insert(paths[next + i].clone(), h);
            next += i + 1;
        }
    }
    out
}

/// The header of each tape in `paths` from one tape-convert process. A tape it can't read gets its `error` line
/// ([`crate::run_all::why_not`] skips it as unreadable). When tape-convert stops early (a crash on one tape), the
/// tapes it printed nothing for are read again one at a time, so one bad tape doesn't take the others' headers with
/// it; a tape still without a header is left out.
#[must_use]
pub fn headers(exe: &Path, paths: &[PathBuf]) -> BTreeMap<PathBuf, Value> {
    if paths.is_empty() {
        return BTreeMap::new();
    }
    let Ok((lines, finished)) = inventory_partial(exe, paths) else {
        return BTreeMap::new();
    };
    let mut out = match_headers(paths, lines);
    if !finished || out.len() < paths.len() {
        for p in paths {
            if out.contains_key(p) {
                continue;
            }
            if let Ok((lines, _)) = inventory_partial(exe, std::slice::from_ref(p)) {
                out.extend(match_headers(std::slice::from_ref(p), lines));
            }
        }
    }
    out
}

/// The game data folder of `build` (a tape header's `build`, such as `v0.111.0`) in a folder of game builds
/// (`<builds>/<build>/data_sts2_windows_x86_64` or `data_sts2_linuxbsd_x86_64`, whichever holds `sts2.dll`).
#[must_use]
pub fn game_data(builds: &Path, build: &str) -> Option<PathBuf> {
    if build.is_empty() || build.contains(['/', '\\']) || build.starts_with('.') {
        return None;
    }
    ["data_sts2_windows_x86_64", "data_sts2_linuxbsd_x86_64"]
        .iter()
        .map(|d| builds.join(build).join(d))
        .find(|d| d.join("sts2.dll").is_file())
}

/// [`convert_pairs`] with each tape decoded by the game it was recorded on: `(tape, out.jsonl, build)` triples,
/// grouped by `builds/<build>`'s game data ([`game_data`]), one tape-convert process per group with `STS2_DATA` set
/// to it. A tape whose build is not in `builds` (or no `builds`) uses the inherited `STS2_DATA`. A tape from another
/// build's layout can fail to decode (v0.111.0 tapes with the v0.114.0 game run out of memory), so a corpus with
/// several builds needs this.
#[must_use]
pub fn convert_by_build(
    exe: &Path,
    items: &[(PathBuf, PathBuf, String)],
    builds: Option<&Path>,
) -> BTreeMap<PathBuf, Option<String>> {
    let mut groups: BTreeMap<Option<PathBuf>, Vec<(PathBuf, PathBuf)>> = BTreeMap::new();
    for (src, dst, build) in items {
        let data = builds.and_then(|b| game_data(b, build));
        groups
            .entry(data)
            .or_default()
            .push((src.clone(), dst.clone()));
    }
    let mut res = BTreeMap::new();
    for (data, pairs) in groups {
        res.extend(convert_pairs_with(exe, &pairs, data.as_deref()));
    }
    res
}

/// Convert `(tape, out.jsonl)` pairs in one tape-convert process: `{tape: None if converted, else its error}`.
#[must_use]
pub fn convert_pairs(
    exe: &Path,
    pairs: &[(PathBuf, PathBuf)],
) -> BTreeMap<PathBuf, Option<String>> {
    convert_pairs_with(exe, pairs, None)
}

/// [`convert_pairs`] with `STS2_DATA` set to `data` for the tape-convert process (else inherited).
fn convert_pairs_with(
    exe: &Path,
    pairs: &[(PathBuf, PathBuf)],
    data: Option<&Path>,
) -> BTreeMap<PathBuf, Option<String>> {
    if pairs.is_empty() {
        return BTreeMap::new();
    }
    let mut listing = String::new();
    for (src, dst) in pairs {
        let _ = writeln!(listing, "{}\t{}", src.display(), dst.display());
    }
    let mut cmd = Command::new(exe);
    if let Some(d) = data {
        cmd.env("STS2_DATA", d);
    }
    let (stdout, stderr) = match cmd
        .args(["convert-many", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                // A failed write shows as missing statuses below.
                let _ = stdin.write_all(listing.as_bytes());
            }
            match child.wait_with_output() {
                Ok(o) => (
                    String::from_utf8_lossy(&o.stdout).into_owned(),
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                ),
                Err(e) => (String::new(), e.to_string()),
            }
        }
        Err(e) => (String::new(), format!("{}: {e}", exe.display())),
    };
    let tail: String = {
        let s = stderr.trim();
        let n = s.chars().count();
        s.chars().skip(n.saturating_sub(300)).collect()
    };
    let by_in: BTreeMap<String, &PathBuf> = pairs
        .iter()
        .map(|(src, _)| (src.display().to_string(), src))
        .collect();
    let mut res: BTreeMap<PathBuf, Option<String>> = pairs
        .iter()
        .map(|(src, _)| {
            (
                src.clone(),
                Some(format!("tape-convert gave no status: {tail}")),
            )
        })
        .collect();
    for st in json_lines(&stdout) {
        if let Some(src) = get(&st, "in").as_str().and_then(|s| by_in.get(s)) {
            let err = if crate::py::truthy(get(&st, "ok")) {
                None
            } else {
                let e = get(&st, "error");
                Some(if crate::py::truthy(e) {
                    py_str(e)
                } else {
                    "failed".into()
                })
            };
            res.insert((*src).clone(), err);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::{game_data, match_headers};
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn game_data_finds_either_platform_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("cairn-sim-game-data-{}", std::process::id()));
        let win = root.join("v0.111.0").join("data_sts2_windows_x86_64");
        let lin = root.join("v0.114.0").join("data_sts2_linuxbsd_x86_64");
        let empty = root.join("v0.113.1").join("data_sts2_windows_x86_64");
        for d in [&win, &lin, &empty] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        std::fs::write(win.join("sts2.dll"), b"").expect("write");
        std::fs::write(lin.join("sts2.dll"), b"").expect("write");
        assert_eq!(game_data(&root, "v0.111.0"), Some(win));
        assert_eq!(game_data(&root, "v0.114.0"), Some(lin));
        assert_eq!(game_data(&root, "v0.113.1"), None, "no sts2.dll");
        assert_eq!(game_data(&root, "v0.112.0"), None, "not there");
        assert_eq!(game_data(&root, ""), None);
        assert_eq!(game_data(&root, "../v0.111.0"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn headers_pair_by_name_in_order() {
        let paths: Vec<PathBuf> = ["a/X.spgn", "b/Y.spgn", "c/X.spgn", "d/Z.spgn"]
            .iter()
            .map(PathBuf::from)
            .collect();
        // Y's line is missing (tape-convert stopped there), a stray line has no file.
        let lines = vec![
            json!({"file": "X.spgn", "n": 1}),
            json!({"note": "stray"}),
            json!({"file": "X.spgn", "n": 2}),
            json!({"file": "Z.spgn", "error": "bad"}),
        ];
        let got = match_headers(&paths, lines);
        assert_eq!(got.len(), 3);
        assert_eq!(got[&paths[0]]["n"], 1);
        assert!(!got.contains_key(&paths[1]));
        assert_eq!(got[&paths[2]]["n"], 2);
        assert_eq!(got[&paths[3]]["error"], "bad");
    }
}

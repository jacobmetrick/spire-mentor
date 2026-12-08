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

/// The header of each tape in `paths` from one tape-convert process; a tape it can't read is left out, and so is
/// every tape when tape-convert fails.
#[must_use]
pub fn headers(exe: &Path, paths: &[PathBuf]) -> BTreeMap<PathBuf, Value> {
    if paths.is_empty() {
        return BTreeMap::new();
    }
    let Ok(lines) = inventory(exe, paths) else {
        return BTreeMap::new();
    };
    // One line per file argument, in order.
    paths
        .iter()
        .zip(lines)
        .filter(|(p, h)| {
            p.file_name()
                .is_some_and(|n| get(h, "file").as_str() == Some(&*n.to_string_lossy()))
        })
        .map(|(p, h)| (p.clone(), h))
        .collect()
}

/// Convert `(tape, out.jsonl)` pairs in one tape-convert process: `{tape: None if converted, else its error}`.
#[must_use]
pub fn convert_pairs(
    exe: &Path,
    pairs: &[(PathBuf, PathBuf)],
) -> BTreeMap<PathBuf, Option<String>> {
    if pairs.is_empty() {
        return BTreeMap::new();
    }
    let mut listing = String::new();
    for (src, dst) in pairs {
        let _ = writeln!(listing, "{}\t{}", src.display(), dst.display());
    }
    let (stdout, stderr) = match Command::new(exe)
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

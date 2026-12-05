//! Golden results: a driver change that moves any tape's result shows up here.
//!
//! - `fixture_result_is_pinned` always runs: the committed, anonymised fixture `tests/fixtures/first-floors.jsonl`
//!   (the first floors of a Sealed Deck run) against `tests/fixtures/first-floors.result.json`.
//! - `run_all_matches_golden` runs when `CAIRN_TAPES` names a tapes folder (mentor-accuracy's `work/tapes`:
//!   `inventory.jsonl` from `tape-convert inventory`, converted tapes in `jsonl/SEED.jsonl`, run histories of
//!   mid-run tapes in `history/SEED.run`) and compares `run-all`'s rows with `tests/golden/tape-results.json`.
//!   The tapes are user data and aren't committed; the golden rows leave out the tape file names. Skipped
//!   (passes with a note) without `CAIRN_TAPES`.
//!
//! After a deliberate change, rerun with `CAIRN_GOLDEN_UPDATE=1` to rewrite the expected files, and review the
//! diff.

use std::path::{Path, PathBuf};

use serde_json::Value;

fn here(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn pretty(v: &Value) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(v, &mut ser).expect("serialize");
    String::from_utf8(buf).expect("utf-8") + "\n"
}

fn updating() -> bool {
    std::env::var_os("CAIRN_GOLDEN_UPDATE").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Compare with the expected file, or rewrite it under `CAIRN_GOLDEN_UPDATE`.
fn expect_file(path: &Path, got: &Value) -> Option<Value> {
    if updating() {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, pretty(got)).expect("write golden");
        return None;
    }
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e} (CAIRN_GOLDEN_UPDATE=1 writes it)", path.display()));
    Some(serde_json::from_str(&text).expect("golden json"))
}

#[test]
fn fixture_result_is_pinned() {
    let got = cairn_sim::replay(&here("tests/fixtures/first-floors.jsonl"), None, 0, false)
        .expect("replay");
    if let Some(want) = expect_file(&here("tests/fixtures/first-floors.result.json"), &got) {
        assert_eq!(got, want, "first-floors result moved:\n{}", pretty(&got));
    }
}

#[test]
fn stepping_row_by_row_gives_run_s_result() {
    let tape = cairn_sim::tape::load(&here("tests/fixtures/first-floors.jsonl")).expect("load");
    let mut a = cairn_sim::driver::TapeDriver::new(tape.clone(), false, 0, None).expect("new");
    let whole = a.run().to_value();
    let mut b = cairn_sim::driver::TapeDriver::new(tape, false, 0, None).expect("new");
    let mut steps = 0;
    while b.advance() {
        steps += 1;
    }
    assert!(b.done && !b.advance());
    assert!(steps > 50, "only {steps} rows stepped");
    assert_eq!(b.res.to_value(), whole);
}

fn strip_file(mut rows: Vec<Value>) -> Value {
    for r in &mut rows {
        if let Some(o) = r.as_object_mut() {
            o.remove("file");
        }
    }
    Value::Array(rows)
}

#[test]
fn run_all_matches_golden() {
    let Some(tapes) = std::env::var_os("CAIRN_TAPES").map(PathBuf::from) else {
        eprintln!("run_all_matches_golden: skipped (set CAIRN_TAPES to a tapes folder)");
        return;
    };
    let inv = std::fs::read_to_string(tapes.join("inventory.jsonl")).expect("inventory.jsonl");
    let heads: Vec<Value> = inv
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("inventory line"))
        .collect();
    let rows =
        cairn_sim::run_all::run_all(heads, &tapes.join("jsonl"), Some(&tapes.join("history")), 0);
    let got = strip_file(rows);
    let Some(want) = expect_file(&here("tests/golden/tape-results.json"), &got) else {
        return;
    };
    let key = |r: &Value| r["seed"].to_string();
    let (g, w) = (
        got.as_array().expect("rows"),
        want.as_array().expect("rows"),
    );
    let mut moved: Vec<String> = Vec::new();
    for r in w {
        match g.iter().find(|x| key(x) == key(r)) {
            None => moved.push(format!("{} missing", key(r))),
            Some(x) if x != r => moved.push(format!(
                "{}: was {} floor {}, now {} floor {}",
                key(r),
                r["status"],
                r["floor"],
                x["status"],
                x["floor"]
            )),
            Some(_) => {}
        }
    }
    for x in g {
        if !w.iter().any(|r| key(r) == key(x)) {
            moved.push(format!("{} new", key(x)));
        }
    }
    assert!(
        moved.is_empty(),
        "{} tape(s) moved from tests/golden/tape-results.json:\n{}",
        moved.len(),
        moved.join("\n")
    );
}

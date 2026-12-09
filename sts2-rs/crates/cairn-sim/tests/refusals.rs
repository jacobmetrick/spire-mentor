//! `cairn_sim::replay` skips a tape the engine won't replay, with the same reasons `run-all` gives, instead of
//! returning an error or a divergence.

use std::path::{Path, PathBuf};

use serde_json::Value;

fn here(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// The fixture tape with `edit` applied to its rows, written to a temporary file.
fn edited(name: &str, edit: impl FnOnce(&mut Vec<Value>)) -> PathBuf {
    let text = std::fs::read_to_string(here("tests/fixtures/first-floors.jsonl")).expect("fixture");
    let mut rows: Vec<Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("row"))
        .collect();
    edit(&mut rows);
    let dir = std::env::temp_dir().join(format!("cairn-sim-refusals-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(name);
    let out: Vec<String> = rows.iter().map(Value::to_string).collect();
    std::fs::write(&path, out.join("\n")).expect("write");
    path
}

fn replay(path: &Path) -> Value {
    cairn_sim::replay(path, None, 0, false).expect("a refusal is a result, not an error")
}

#[test]
fn header_reasons_skip() {
    let p = edited("coop.jsonl", |rows| rows[0]["player_count"] = 2.into());
    let got = replay(&p);
    assert_eq!(got["status"], "skipped");
    assert_eq!(got["why"], "co-op");
    assert_eq!(got["seed"], "0QMW9DE588F4");
}

#[test]
fn engine_setup_errors_skip() {
    let p = edited("character.jsonl", |rows| {
        rows[0]["characters"] = serde_json::json!(["CHARACTER.NOBODY"]);
    });
    let got = replay(&p);
    assert_eq!(got["status"], "skipped", "{got}");
    assert!(
        got["why"]
            .as_str()
            .is_some_and(|w| w.starts_with("the engine can't set up the run: ")),
        "{got}"
    );
}

#[test]
fn mid_run_without_history_skips() {
    let p = edited("midrun.jsonl", |rows| {
        let rs = rows
            .iter_mut()
            .find(|r| r["type"] == "RunStart")
            .expect("RunStart");
        rs["floor"] = 3.into();
    });
    let got = replay(&p);
    assert_eq!(got["status"], "skipped", "{got}");
    assert_eq!(got["why"], cairn_sim::run_all::NO_HISTORY);
}

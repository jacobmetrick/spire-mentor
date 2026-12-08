//! The profile's first run reaches the engine's first-run rules (`sts2_core::first_run`).
//!
//! Its own test binary: the driver sets the process-wide unlock registry.
//!
//! `first_run_tapes_probe` (ignored) simulates the first-run tapes in `CAIRN_TAPES/jsonl` (and `FIRST_RUN_TAPES`, `;`-separated) and
//! prints where each one stands (`PROBE_VERBOSE=1` logs each step): `cargo test -p cairn-sim --test first_run -- --ignored --nocapture`.

use std::path::{Path, PathBuf};

use sts2_core::first_run::{OVERGROWTH_ELITES, OVERGROWTH_EVENTS, OVERGROWTH_NORMALS};

fn here(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// The first-floors fixture as a standard first run with every v0.114 epoch locked but the act ones (the act-1
/// roll is not this test's business).
fn first_run_tape(first_run: bool) -> cairn_sim::tape::Tape {
    let text = std::fs::read_to_string(here("tests/fixtures/first-floors.jsonl")).expect("fixture");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut head: serde_json::Value = serde_json::from_str(&lines[0]).expect("header row");
    head["modifiers"] = serde_json::json!([]);
    head["first_run"] = serde_json::json!(first_run);
    lines[0] = head.to_string();
    cairn_sim::tape::load_str(Path::new("first-run.jsonl"), &lines.join("\n")).expect("load")
}

#[test]
fn a_first_run_gets_the_first_run_rules() {
    let d =
        cairn_sim::driver::TapeDriver::new(first_run_tape(true), false, 0, None).expect("driver");
    let rs = &d.rm.run_state;
    assert!(rs.is_first_run());
    assert_eq!(rs.revealed_epochs, Some(66));
    assert!(rs.tutorial_modifications);
    if rs.act1 == sts2_core::act_selection::ActVariant::Overgrowth {
        let rooms = &rs.generated_rooms[0];
        assert_eq!(&rooms.normal_encounters[..7], &OVERGROWTH_NORMALS);
        assert_eq!(&rooms.events_shuffled[..2], &OVERGROWTH_EVENTS);
        assert_eq!(&rooms.elite_encounters[..2], &OVERGROWTH_ELITES);
    }

    let d =
        cairn_sim::driver::TapeDriver::new(first_run_tape(false), false, 0, None).expect("driver");
    assert_eq!(d.rm.run_state.number_of_runs, None);
    assert!(!d.rm.run_state.tutorial_modifications);
}

/// The first-run tapes on disk, simulated with the refusal skipped: prints each one's status and first divergence.
#[test]
#[ignore = "a probe: needs CAIRN_TAPES and prints rather than asserts"]
fn first_run_tapes_probe() {
    let Some(tapes) = std::env::var_os("CAIRN_TAPES").map(PathBuf::from) else {
        eprintln!("first_run_tapes_probe: set CAIRN_TAPES");
        return;
    };
    let extra = std::env::var("FIRST_RUN_TAPES").unwrap_or_default();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(tapes.join("jsonl"))
        .expect("jsonl folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    paths.extend(
        extra
            .split(';')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
    );
    paths.sort();
    for p in paths {
        let Ok(t) = cairn_sim::tape::load(&p) else {
            continue;
        };
        let first = t
            .rows
            .first()
            .is_some_and(|h| cairn_sim::py::truthy(cairn_sim::py::get(h, "first_run")));
        if !first {
            continue;
        }
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        match cairn_sim::driver::TapeDriver::new(
            t,
            std::env::var_os("PROBE_VERBOSE").is_some(),
            0,
            None,
        ) {
            Err(e) => println!("{name}: error {e}"),
            Ok(mut d) => {
                let r = d.run().to_value();
                let div = r["divergences"].get(0).cloned().unwrap_or_default();
                println!("{name}: {} floor {} {}", r["status"], r["floor"], div);
            }
        }
    }
}

/// A first run's seek save (`CAIRN_TAPES/jsonl`, skipped without it): one history entry per floor before the
/// hand-off, with no Neow entry when the run started without Neow. The game counts the history's entries as its
/// floor (`TotalFloor`), which seeds each fight's roster, so a phantom entry gave the hand-off's fight another
/// roster.
#[test]
fn a_first_run_seek_save_has_no_phantom_start_room() {
    let Some(tapes) = std::env::var_os("CAIRN_TAPES").map(PathBuf::from) else {
        eprintln!("a_first_run_seek_save_has_no_phantom_start_room: skipped (set CAIRN_TAPES)");
        return;
    };
    let Ok(dir) = std::fs::read_dir(tapes.join("jsonl")) else {
        return;
    };
    let mut paths: Vec<PathBuf> = dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for p in paths {
        let Ok(t) = cairn_sim::tape::load(&p) else {
            continue;
        };
        let first = t
            .rows
            .first()
            .is_some_and(|h| cairn_sim::py::truthy(cairn_sim::py::get(h, "first_run")));
        if !first || cairn_sim::seek::why_not(&t).is_some() {
            continue;
        }
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        for h in cairn_sim::seek::handoff_points(&t.rows).iter().take(2) {
            let out = cairn_sim::seek::seek(t.clone(), h, None).expect("seek");
            let (Some(save), Some(note)) = (&out.save, &out.note) else {
                continue;
            };
            let gaps = note["gaps"].to_string();
            assert!(
                !gaps.contains("more entries than the tape floors"),
                "{name} at {h}: {gaps}"
            );
            let entries: usize = save["map_point_history"]
                .as_array()
                .expect("history")
                .iter()
                .map(|a| a.as_array().map_or(0, Vec::len))
                .sum();
            let floor = h["floor"].as_i64().expect("floor");
            assert_eq!(i64::try_from(entries).unwrap(), floor - 1, "{name} at {h}");
            if save["extra_fields"]["started_with_neow"] == false {
                assert_ne!(
                    save["map_point_history"][0][0]["map_point_type"], "ancient",
                    "{name} at {h}: no Neow, no start room"
                );
            }
        }
    }
}

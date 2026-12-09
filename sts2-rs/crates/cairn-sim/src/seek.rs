//! Seek in a recorded run: simulate a tape up to a hand-off point and write the save the game loads there. A
//! port of mentor-accuracy's `seek.py`, shared by the `cairn-sim seek` command and the C ABI ([`crate::ffi`]).
//!
//! **Hand-off points.** The game saves a run inside the map move into a room
//! (`RunManager.EnterMapPointInternal`), so a seek stops at a map move: [`Target::Floor`] is the move into
//! that floor, [`Target::Record`] the last move whose room starts at or before that tape record.
//! `resume_record` is the tape index of the new room's first record (the one after the old room's RoomExit);
//! Playback replays from there.

use std::time::Instant;

use serde_json::{json, Value};

use crate::driver::{RunResult, TapeDriver};
use crate::py::{as_int, get};
use crate::save::{self, Capture};
use crate::tape::Tape;

/// Where to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The map move into this floor.
    Floor(i64),
    /// The last hand-off point whose room starts at or before this tape record.
    Record(i64),
}

fn t(r: &Value) -> &str {
    get(r, "t").as_str().unwrap_or("")
}

/// `seek.handoff_points`: every map move the game saves inside, as `{floor, act, room, move_record,
/// resume_record, room_enter_record}`.
///
/// In Blitz, `RunManager.EnterAct` moves to the next act's starting point (its Ancient) itself, saving
/// there, so the tape has no map move into it: the hand-off is the vote to move to the next act
/// (`move_record`), whose window reaches the Ancient's RoomEnter in a later act. Elsewhere that vote is
/// followed by a MapRoom (the player's own move to the Ancient is a map move) or, after the last act's
/// boss, by The Architect's room in the same act (no save).
#[must_use]
pub fn handoff_points(rows: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for (k, r) in rows.iter().enumerate() {
        let next_act = t(r) == "Action_NetVoteToMoveToNextActAction";
        if t(r) != "Action_NetMoveToMapCoordAction" && !next_act {
            continue;
        }
        let (mut exit_k, mut enter) = (None, None);
        for (j, row) in rows
            .iter()
            .enumerate()
            .take((k + 16).min(rows.len()))
            .skip(k + 1)
        {
            let tj = t(row);
            if tj == "Boundary_RoomExit" && exit_k.is_none() {
                exit_k = Some(j);
            } else if tj == "Boundary_RoomEnter" {
                enter = Some(row);
                break;
            } else if tj.starts_with("Action_") || tj == "Choice" {
                break;
            }
        }
        let Some(enter) = enter else { continue };
        if next_act
            && (get(enter, "room").as_str() != Some("EventRoom")
                || as_int(get(enter, "act")) <= as_int(get(get(r, "action"), "currentActIndex")))
        {
            continue;
        }
        let first = &rows[exit_k.map_or(k + 1, |e| e + 1)];
        out.push(json!({
            "floor": get(enter, "floor"), "act": get(enter, "act"), "room": get(enter, "room"),
            "move_record": get(r, "s"), "resume_record": get(first, "s"), "room_enter_record": get(enter, "s"),
        }));
    }
    out
}

/// `seek.pick`: the hand-off point for a target.
///
/// # Errors
/// No map move into the floor, or none at or before the record.
pub fn pick(points: &[Value], target: Target) -> Result<Value, String> {
    match target {
        Target::Floor(f) => points
            .iter()
            .find(|p| as_int(get(p, "floor")) == Some(f))
            .cloned()
            .ok_or_else(|| {
                let floors: Vec<String> =
                    points.iter().map(|p| get(p, "floor").to_string()).collect();
                format!(
                    "no map move into floor {f}; hand-off floors: [{}]",
                    floors.join(", ")
                )
            }),
        Target::Record(s) => {
            let hit = points
                .iter()
                .rev()
                .find(|p| as_int(get(p, "resume_record")).is_some_and(|r| r <= s));
            hit.cloned().ok_or_else(|| match points.first() {
                Some(p) => format!(
                    "no hand-off point at or before record {s}; the first is {}",
                    get(p, "resume_record")
                ),
                None => format!("no hand-off point at or before record {s}; the tape has none"),
            })
        }
    }
}

/// `SeekDriver.state`: the engine's state at the hand-off (before the move).
#[must_use]
pub fn state(d: &TapeDriver) -> Value {
    use sts2_wire::emit::run_manager as emit_rm;
    let rm = &d.rm;
    let deck: Vec<String> = emit_rm::master_deck_detailed(rm)
        .into_iter()
        .map(|(c, up)| if up { format!("{c}+") } else { c })
        .collect();
    json!({
        "engine_act_floor": rm.run_state.act_floor, "engine_total_floor": rm.run_state.total_floor,
        "hp": rm.run_state.current_hp, "max_hp": rm.run_state.max_hp, "gold": emit_rm::gold(rm),
        "deck": deck, "relics": emit_rm::relics(rm), "potions": emit_rm::potions(rm),
        "rng": emit_rm::rng_counters(rm),
    })
}

/// What a seek reached.
#[derive(Debug, Clone)]
pub struct SeekOut {
    /// The hand-off point.
    pub handoff: Value,
    /// The save (`SerializableRun`), when the move was reached.
    pub save: Option<Value>,
    /// The export note (`gaps`, counters), when reached.
    pub note: Option<Value>,
    /// The engine's state at the hand-off, when reached.
    pub state: Option<Value>,
    /// The driver's result (floor reached, divergences).
    pub res: RunResult,
    pub seconds: f64,
}

impl SeekOut {
    /// The export gaps (empty when not reached).
    #[must_use]
    pub fn gaps(&self) -> Vec<Value> {
        self.note
            .as_ref()
            .map(|n| crate::py::items(get(n, "gaps")).to_vec())
            .unwrap_or_default()
    }

    /// `seek.seek`'s status.
    #[must_use]
    pub fn status(&self) -> &'static str {
        match (&self.save, self.res.divergences.is_empty()) {
            (None, _) => "not reached",
            (Some(_), true) => "reached",
            (Some(_), false) => "reached after divergence",
        }
    }

    /// `seek.seek`'s report (without the paths of files written).
    #[must_use]
    pub fn report(&self, tape: &Tape) -> Value {
        let mut r = json!({
            "seed": tape.seed, "build": tape.build, "character": tape.character, "handoff": self.handoff,
            "simulated_seconds": (self.seconds * 1000.0).round() / 1000.0, "divergences": self.res.divergences,
            "status": self.status(),
        });
        if self.save.is_none() {
            r["why"] = json!(format!(
                "the engine stopped at floor {} before the map move into floor {}",
                crate::py::py_str(&self.res.floor),
                get(&self.handoff, "floor")
            ));
        } else {
            r["state"] = self.state.clone().unwrap_or(Value::Null);
            r["export_gaps"] = Value::Array(self.gaps());
        }
        r
    }
}

/// `seek.SeekDriver` + `seek.seek`: drive the engine along the tape (through divergences, which are
/// reported) and stop at the map move into the hand-off's floor.
///
/// # Errors
/// The engine refuses the run.
pub fn seek(tape: Tape, handoff: &Value, history: Option<Value>) -> Result<SeekOut, String> {
    let floor = as_int(get(handoff, "floor")).unwrap_or(0);
    let started = Instant::now();
    let mut d = TapeDriver::new(tape, false, 1_000_000, history)
        .map_err(|e| format!("the engine can't model this run (it can't set up the run: {e})"))?;
    let ex = save::attach(&mut d, floor, false);
    d.run();
    let seconds = started.elapsed().as_secs_f64();
    let mut e = ex.borrow_mut();
    let state = e.save.is_some().then(|| state(&d));
    Ok(SeekOut {
        handoff: handoff.clone(),
        save: e.save.take(),
        note: e.note.take(),
        state,
        res: d.res.clone(),
        seconds,
    })
}

/// `seek.AllDriver`: one pass over the whole tape, keeping the save at every map move (for undo: no room is
/// simulated twice). Returns the saves, the driver's result and the seconds it took.
///
/// # Errors
/// The engine refuses the run.
pub fn seek_all(
    tape: Tape,
    history: Option<Value>,
) -> Result<(Vec<Capture>, RunResult, f64), String> {
    let started = Instant::now();
    let mut d = TapeDriver::new(tape, false, 1_000_000, history)
        .map_err(|e| format!("the engine can't model this run (it can't set up the run: {e})"))?;
    let ex = save::attach(&mut d, 0, true);
    d.run();
    let seconds = started.elapsed().as_secs_f64();
    let saves = std::mem::take(&mut ex.borrow_mut().saves);
    Ok((saves, d.res.clone(), seconds))
}

/// A Cairn Playback start file (`cairn-start/1`).
#[must_use]
pub fn start_file(
    tape: &str,
    record: &Value,
    source: &str,
    gaps: &[Value],
    divergences: &[Value],
    save: &Value,
) -> Value {
    json!({"format": "cairn-start/1", "tape": tape, "record": record, "source": source, "gaps": gaps,
           "divergences_before": divergences, "save": save})
}

/// The engine's commit: `CAIRN_SIM_COMMIT` at build time, else `git rev-parse --short HEAD` in the fork,
/// else "unknown".
#[must_use]
pub fn engine_commit() -> String {
    if let Some(c) = option_env!("CAIRN_SIM_COMMIT") {
        if !c.is_empty() {
            return c.to_string();
        }
    }
    std::process::Command::new("git")
        .args([
            "-C",
            env!("CARGO_MANIFEST_DIR"),
            "rev-parse",
            "--short",
            "HEAD",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

/// Whether the tape starts mid-run (and so needs the run's history).
#[must_use]
pub fn needs_history(tape: &Tape) -> bool {
    crate::history::plan(&tape.rows).is_some()
}

/// Why the engine can't model a tape (`tape_run_all.why_not` on the tape's own header row), or None.
#[must_use]
pub fn why_not(tape: &Tape) -> Option<String> {
    crate::run_all::why_not(&tape.rows[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(t: &str, s: i64, extra: Value) -> Value {
        let mut r = json!({"t": t, "s": s, "floor": 1});
        if let (Some(o), Some(e)) = (r.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                o.insert(k.clone(), v.clone());
            }
        }
        r
    }

    #[test]
    fn handoffs_and_pick() {
        let rows = vec![
            json!({"t": "tape_header"}),
            row("Action_NetMoveToMapCoordAction", 10, json!({})),
            row("Boundary_RoomExit", 11, json!({})),
            row("Boundary_CombatStart", 12, json!({"floor": 2})),
            row(
                "Boundary_RoomEnter",
                13,
                json!({"floor": 2, "act": 0, "room": "CombatRoom"}),
            ),
            row("Action_NetMoveToMapCoordAction", 20, json!({"floor": 2})),
            row(
                "Boundary_RoomEnter",
                21,
                json!({"floor": 3, "act": 0, "room": "EventRoom"}),
            ),
        ];
        let p = handoff_points(&rows);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0]["resume_record"], 12);
        assert_eq!(p[0]["room_enter_record"], 13);
        assert_eq!(p[1]["resume_record"], 21);
        assert_eq!(pick(&p, Target::Floor(3)).unwrap()["move_record"], 20);
        assert_eq!(pick(&p, Target::Record(15)).unwrap()["floor"], 2);
        assert!(pick(&p, Target::Record(5)).is_err());
        assert!(pick(&p, Target::Floor(9))
            .unwrap_err()
            .contains("hand-off floors: [2, 3]"));
    }

    #[test]
    fn next_act_vote_is_a_handoff_only_into_an_ancient() {
        let vote = |s: i64, act: i64| {
            row(
                "Action_NetVoteToMoveToNextActAction",
                s,
                json!({"action": {"currentActIndex": act}}),
            )
        };
        let rows = vec![
            json!({"t": "tape_header"}),
            // Blitz: straight into the next act's Ancient.
            vote(10, 0),
            row("Boundary_RoomExit", 11, json!({"floor": 8})),
            row(
                "Boundary_RoomEnter",
                12,
                json!({"floor": 9, "act": 1, "room": "EventRoom"}),
            ),
            // Standard: a MapRoom first (the move to the Ancient is a map move).
            vote(20, 1),
            row("Boundary_RoomExit", 21, json!({"floor": 17})),
            row(
                "Boundary_RoomEnter",
                22,
                json!({"floor": 17, "act": 2, "room": "MapRoom"}),
            ),
            // The last act: The Architect, same act.
            vote(30, 2),
            row(
                "Boundary_RoomEnter",
                31,
                json!({"floor": 24, "act": 2, "room": "EventRoom"}),
            ),
        ];
        let p = handoff_points(&rows);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0]["floor"], 9);
        assert_eq!(p[0]["move_record"], 10);
        assert_eq!(p[0]["resume_record"], 12);
    }
}

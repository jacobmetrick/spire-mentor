//! Reading a converted tape (`tape_replay.load`, `undo_to_save`, the game-mode tables).
//!
//! Rows stay `serde_json::Value`s, as tape-convert writes them, with the driver's `floor`, `s` and `t` added.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::py::{get, short, truthy};

/// `tape_replay.game_mode_name`: the tape's game mode as a name, read with the enum of the tape's build;
/// `None` if the engine can't play it. Before v0.113 the game's GameMode was None, Standard, Daily, Custom
/// (Dread and Blitz came in v0.113 as 3 and 4, and a custom run became Standard with modifiers). A tape with no build
/// is read with the enum of the build the driver plays it as (`GameVersion::default()`), so the two agree.
#[must_use]
pub fn game_mode_name(build: Option<&str>, mode: &Value) -> Option<&'static str> {
    let mut v: Vec<i64> = digits(build.unwrap_or("")).into_iter().take(3).collect();
    if v.is_empty() {
        v = digits(sts2_core::GameVersion::default().as_str());
    }
    let mode = mode.as_i64()?;
    if v < vec![0, 113] {
        match mode {
            1 => Some("standard"),
            2 => Some("daily"),
            3 => Some("custom"),
            _ => None,
        }
    } else {
        match mode {
            1 => Some("standard"),
            2 => Some("daily"),
            3 => Some("dread"),
            4 => Some("blitz"),
            _ => None,
        }
    }
}

/// `re.findall(r"\d+", s)` as ints.
fn digits(s: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(cur.parse().unwrap_or(i64::MAX));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur.parse().unwrap_or(i64::MAX));
    }
    out
}

/// `tape_replay.engine_mode`: a Custom or Daily run plays as Standard.
#[must_use]
pub fn engine_mode(name: &str) -> String {
    if name == "custom" || name == "daily" {
        "standard".into()
    } else {
        name.into()
    }
}

/// The end of [`load`]'s error for a resume it can't place: the game resumed from a state that no earlier save point on
/// the tape has, so the replay has nothing to rewind to. Callers report it as a skip, not an error.
pub const NO_SAVE_POINT: &str = "no earlier save point has its state";

/// A loaded tape (`tape_replay.load`'s namespace).
#[derive(Debug, Clone)]
pub struct Tape {
    pub path: PathBuf,
    /// `load`'s `header` dict.
    pub header: Value,
    /// The tape-convert header row first, then the records (resumed sessions' undone rows dropped).
    pub rows: Vec<Value>,
    pub seed: Value,
    pub build: Value,
    pub character: String,
    pub ascension: Value,
    pub game_mode: String,
    pub modifiers: Vec<Value>,
    pub player_count: Value,
}

/// The rows' save points: a resumed session reloads the last of them.
pub const SAVE_POINTS: [&str; 2] = ["Boundary_RoomEnter", "Boundary_CombatEnd"];

fn t(r: &Value) -> &str {
    get(r, "t").as_str().unwrap_or("")
}

/// `tape_replay.load` over the JSONL text of a tape.
///
/// # Errors
/// Unreadable JSON, or a resume whose state matches no earlier save point (`undo_to_save`'s `ValueError`).
pub fn load_str(path: &Path, text: &str) -> Result<Tape, String> {
    let mut rows = Vec::new();
    for l in text.lines() {
        if l.trim().is_empty() {
            continue;
        }
        rows.push(
            serde_json::from_str::<Value>(l).map_err(|e| format!("{}: {e}", path.display()))?,
        );
    }
    if rows.is_empty() {
        return Err(format!("{}: empty tape", path.display()));
    }
    let h = rows[0].clone();
    let build = get(&h, "build").clone();
    let character = short(
        get(&h, "characters")
            .get(0)
            .and_then(Value::as_str)
            .unwrap_or(""),
    );
    let mode_name = game_mode_name(build.as_str(), get(&h, "game_mode")).map_or_else(
        || format!("mode {}", crate::py::py_str(get(&h, "game_mode"))),
        str::to_string,
    );
    let game_mode = engine_mode(&mode_name);
    let header = serde_json::json!({
        "seed": get(&h, "seed"), "build_id": build, "character": character,
        "ascension": get(&h, "ascension"), "game_mode": game_mode,
        "modifiers": get(&h, "modifiers"), "daily": get(&h, "daily"),
        "player_count": get(&h, "player_count"), "result": get(&h, "result"),
    });
    let mut floor = Value::from(0);
    let mut out: Vec<Value> = vec![h.clone()];
    for mut r in rows.into_iter().skip(1) {
        let kind = get(&r, "kind").as_str().unwrap_or("").to_string();
        if kind == "Boundary" && !get(&r, "floor").is_null() {
            floor = get(&r, "floor").clone();
        }
        let tt = match kind.as_str() {
            "Action" | "Boundary" => format!("{kind}_{}", crate::py::py_str(get(&r, "type"))),
            "Aux" => format!(
                "Aux_{}",
                crate::py::py_str(get(get(&r, "fields"), "AuxType"))
            ),
            _ => kind.clone(),
        };
        let obj = r.as_object_mut().ok_or("a tape row that is no object")?;
        obj.insert("floor".into(), floor.clone());
        let i = obj.get("i").cloned().unwrap_or(Value::Null);
        obj.insert("s".into(), i);
        obj.insert("t".into(), Value::from(tt.as_str()));
        if tt == "Boundary_RunStart" && out.iter().any(|x| t(x) == "Boundary_RunStart") {
            undo_to_save(&mut out, &mut r)?;
            // The resumed session starts here (the tape's own Session row went with the rows the resume undid):
            // the game makes new synchronizers, so its choice IDs count from 0 again (`TapeDriver::next_choice_id`).
            out.push(serde_json::json!({"t": "Session", "s": get(&r, "s").clone(), "floor": get(&r, "floor").clone()}));
            continue;
        }
        out.push(r);
    }
    Ok(Tape {
        path: path.to_path_buf(),
        seed: get(&header, "seed").clone(),
        build: get(&header, "build_id").clone(),
        character: get(&header, "character").as_str().unwrap_or("").to_string(),
        ascension: get(&header, "ascension").clone(),
        game_mode: get(&header, "game_mode").as_str().unwrap_or("").to_string(),
        modifiers: get(&header, "modifiers")
            .as_array()
            .cloned()
            .unwrap_or_default(),
        player_count: get(&header, "player_count").clone(),
        header,
        rows: out,
    })
}

/// `tape_replay.load`.
///
/// # Errors
/// See [`load_str`]; also an unreadable file.
pub fn load(path: &Path) -> Result<Tape, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    load_str(path, &text)
}

/// `tape_replay.undo_to_save`: a resumed session reloads the last save (made on entering a room and at
/// combat end), so what was done after it in the earlier session never happened. Drop those rows.
///
/// # Errors
/// No earlier save point has the resumed state (the Python's `ValueError`, same message).
pub fn undo_to_save(out: &mut Vec<Value>, resume: &mut Value) -> Result<(), String> {
    let want = get(resume, "state").clone();
    // The state a room entry saved: the game saves before the room's AfterRoomEntered hooks (Terminal's
    // max HP loss), so it is the state of the boundary just before the entry (its RoomExit or CombatStart).
    let before_hooks = |out: &[Value], k: usize| -> Option<Value> {
        if t(&out[k]) != "Boundary_RoomEnter" {
            return None;
        }
        let prev = out[..k]
            .iter()
            .rev()
            .find(|x| t(x).starts_with("Boundary_"))?;
        if matches!(t(prev), "Boundary_RoomExit" | "Boundary_CombatStart") {
            Some(get(prev, "state").clone())
        } else {
            None
        }
    };
    for k in (1..out.len()).rev() {
        if SAVE_POINTS.contains(&t(&out[k])) {
            // `want in (out[k].get("state"), before_hooks(k))`
            let hit = crate::py::py_eq(&want, get(&out[k], "state"))
                || before_hooks(out, k).is_some_and(|b| crate::py::py_eq(&want, &b))
                || (want.is_null() && before_hooks(out, k).is_none());
            if hit {
                let undone: Vec<Value> = out[k + 1..].iter().map(|x| get(x, "s").clone()).collect();
                resume["undone"] = Value::Array(undone);
                out.truncate(k + 1);
                return Ok(());
            }
        }
    }
    // The game saves an event room again once its option is taken (WY8S4RELNUH2: act 3's Ancient, then quit
    // before moving on). The resumed state then matches no boundary: it has what the option gave.
    for k in (1..out.len()).rev() {
        if t(&out[k]) == "Boundary_RoomEnter" {
            let after: Vec<&str> = out[k + 1..].iter().map(t).collect();
            if get(&out[k], "room").as_str() == Some("EventRoom")
                && crate::py::py_eq(get(&out[k], "floor"), get(resume, "floor"))
                && after.contains(&"Aux_event_option")
                && !after.iter().any(|x| x.starts_with("Action_"))
            {
                resume["undone"] = Value::Array(Vec::new());
                return Ok(());
            }
            break;
        }
    }
    Err(format!(
        "resume at record {}: {NO_SAVE_POINT}",
        crate::py::py_str(get(resume, "s"))
    ))
}

/// Whether a value is set (`x is not None`) and truthy, for header fields.
#[must_use]
pub fn is_set(v: &Value) -> bool {
    truthy(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(i: i64, t: &str, state: Value) -> Value {
        json!({"i": i, "s": i, "t": t, "floor": 1, "state": state})
    }

    #[test]
    fn game_modes_by_build() {
        assert_eq!(game_mode_name(Some("v0.111.0"), &json!(3)), Some("custom"));
        assert_eq!(game_mode_name(Some("v0.114.0"), &json!(3)), Some("dread"));
        assert_eq!(game_mode_name(Some("v0.114.0"), &json!(0)), None);
        assert_eq!(game_mode_name(Some("v0.114.0"), &json!(4)), Some("blitz"));
        assert_eq!(game_mode_name(None, &json!(1)), Some("standard"));
        // No build: the enum of the build the driver plays it as (v0.107.1), where 3 is Custom.
        assert_eq!(game_mode_name(None, &json!(3)), Some("custom"));
        assert_eq!(game_mode_name(None, &json!(4)), None);
        assert_eq!(engine_mode("daily"), "standard");
    }

    #[test]
    fn undo_to_save_drops_rows_after_the_matching_save() {
        let mut out = vec![
            json!({}),
            row(1, "Boundary_RunStart", json!({"Hp": 80})),
            row(2, "Boundary_RoomEnter", json!({"Hp": 70})),
            row(3, "Action_NetPlayCardAction", Value::Null),
            row(4, "Boundary_CombatEnd", json!({"Hp": 60})),
            row(5, "Action_NetMoveToMapCoordAction", Value::Null),
        ];
        let mut resume = row(6, "Boundary_RunStart", json!({"Hp": 70}));
        undo_to_save(&mut out, &mut resume).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(resume["undone"], json!([3, 4, 5]));
    }

    #[test]
    fn undo_to_save_uses_the_state_before_a_rooms_hooks() {
        let mut out = vec![
            json!({}),
            row(1, "Boundary_RoomExit", json!({"MaxHp": 80})),
            row(2, "Boundary_RoomEnter", json!({"MaxHp": 79})),
            row(3, "Action_NetPlayCardAction", Value::Null),
        ];
        let mut resume = row(4, "Boundary_RunStart", json!({"MaxHp": 80}));
        undo_to_save(&mut out, &mut resume).unwrap();
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn undo_to_save_refuses_an_unknown_state() {
        let mut out = vec![json!({}), row(1, "Boundary_RoomEnter", json!({"Hp": 1}))];
        let mut resume = row(2, "Boundary_RunStart", json!({"Hp": 2}));
        let e = undo_to_save(&mut out, &mut resume).unwrap_err();
        assert_eq!(e, "resume at record 2: no earlier save point has its state");
    }

    #[test]
    fn undo_to_save_keeps_an_event_room_saved_after_its_option() {
        let mut out = vec![
            json!({}),
            json!({"s": 1, "t": "Boundary_RoomEnter", "room": "EventRoom", "floor": 17, "state": {"Hp": 1}}),
            json!({"s": 2, "t": "Aux_event_option", "floor": 17}),
        ];
        let mut resume = json!({"s": 3, "t": "Boundary_RunStart", "floor": 17, "state": {"Hp": 5}});
        undo_to_save(&mut out, &mut resume).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(resume["undone"], json!([]));
    }
}

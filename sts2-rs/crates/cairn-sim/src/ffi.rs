//! The C ABI Cairn Playback loads (`cairn_sim.dll`): one JSON request/response call, so the interface never
//! changes shape.
//!
//! ```text
//! int32_t cairn_sim_call(const char *method, const uint8_t *req, size_t req_len, uint8_t **resp, size_t *resp_len);
//! void    cairn_sim_free(uint8_t *resp, size_t resp_len);
//! ```
//!
//! Returns 0 with the response, 1 with `{"error": ...}` (a refusal or a failure) and 2 with
//! `{"error": "engine panic: ..."}` for a panic, which never crosses into the game: every call runs inside
//! `catch_unwind` (the default panic hook still prints the message to stderr). The response is UTF-8 JSON
//! in a buffer the caller hands back to `cairn_sim_free` with the same length.
//!
//! Methods:
//! - `version`: `{engine_commit, crate_version, builds, modifiers}`.
//! - `handoffs` `{"rows": JSONL}`: `{"points": [...]}`, the tape's hand-off points.
//! - `seek` `{"rows": JSONL, "floor": N | "record": S, "game_version": "v0.114.0", "history": {...}?}`:
//!   `{record, save, source, note, gaps, simulated_seconds}`, or a refusal when the engine can't model the
//!   run (co-op, a mode or modifier it doesn't model), the build differs, a mid-run tape comes without its
//!   history, the target isn't reached, or the engine parted from the tape before it.
//! - `combat_states` `{"rows": JSONL, "records": [S, ...]?}` (rewind prototype): `{states: [{s, t, floor, state,
//!   load}], status, divergences, seconds}`, the engine's combat state before each in-combat decision at those
//!   records (all when `records` is absent); see `combat_dump`.
#![allow(unsafe_code)]

use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use serde_json::{json, Value};

use crate::py::{as_int, get, py_str};
use crate::seek::{self, Target};

/// Success.
pub const OK: i32 = 0;
/// Refused or failed: the response is `{"error": ...}`.
pub const REFUSED: i32 = 1;
/// A caught panic: the response is `{"error": "engine panic: ..."}`.
pub const PANIC: i32 = 2;

/// The game builds the engine models.
#[must_use]
pub fn builds() -> Vec<&'static str> {
    sts2_core::GameVersion::ALL
        .iter()
        .map(|v| v.as_str())
        .collect()
}

fn load_rows(req: &Value) -> Result<crate::tape::Tape, String> {
    let Some(rows) = get(req, "rows").as_str() else {
        return Err("the request has no \"rows\" (the tape's JSONL text)".into());
    };
    crate::tape::load_str(Path::new("<rows>"), rows)
        .map_err(|e| format!("the tape's rows can't be read: {e}"))
}

fn version() -> Value {
    json!({
        "engine_commit": seek::engine_commit(),
        "crate_version": env!("CARGO_PKG_VERSION"),
        "builds": builds(),
        "modifiers": crate::run_all::modelled_modifiers(),
    })
}

fn handoffs(req: &Value) -> Result<Value, String> {
    let tape = load_rows(req)?;
    Ok(json!({ "points": seek::handoff_points(&tape.rows) }))
}

fn seek_call(req: &Value) -> Result<Value, String> {
    let tape = load_rows(req)?;
    if let Some(why) = seek::why_not(&tape) {
        return Err(format!("the engine can't model this run ({why})"));
    }
    let build = py_str(&tape.build);
    let want = get(req, "game_version");
    match want.as_str() {
        None => return Err("the request has no \"game_version\" (the installed game's build)".into()),
        Some(v) if v != build => {
            return Err(format!(
                "the tape was recorded on {build}, the game is {v}: the save would not load the same run"
            ))
        }
        Some(_) => {}
    }
    // A hotfix plays as its base build (v0.113.1 as v0.113.0), as the drivers read it: the parser decides, not
    // the list of model names.
    if build.parse::<sts2_core::GameVersion>().is_err() {
        return Err(format!("the engine doesn't model build {build}"));
    }
    let history = match get(req, "history") {
        Value::Null => None,
        h => Some(h.clone()),
    };
    if history.is_none() && seek::needs_history(&tape) {
        return Err(
            "the tape starts mid-run and no run history was given (\"history\": the run's .run file)"
                .into(),
        );
    }
    let target = match (as_int(get(req, "floor")), as_int(get(req, "record"))) {
        (Some(f), None) => Target::Floor(f),
        (None, Some(s)) => Target::Record(s),
        _ => return Err("pass exactly one of \"floor\" and \"record\"".into()),
    };
    let points = seek::handoff_points(&tape.rows);
    let handoff = seek::pick(&points, target)?;
    let out = seek::seek(tape, &handoff, history)?;
    let first = out.res.divergences.first();
    let Some(save) = &out.save else {
        let why = format!(
            "the engine stopped at floor {} before the map move into floor {}",
            py_str(&out.res.floor),
            get(&handoff, "floor")
        );
        return Err(match first {
            Some(d) => format!("{why} ({})", describe(d)),
            None => why,
        });
    };
    if let Some(d) = first {
        return Err(format!(
            "the engine parted from the tape before the target, so its save can't be trusted: {}",
            describe(d)
        ));
    }
    Ok(json!({
        "record": get(&handoff, "resume_record"),
        "save": save,
        "source": format!("Spire Mentor {} via cairn-sim", seek::engine_commit()),
        "note": format!(
            "the game's save inside the map move into floor {}; replay the tape from record {} (the room's first)",
            get(&handoff, "floor"), get(&handoff, "resume_record")
        ),
        "gaps": out.gaps(),
        "simulated_seconds": (out.seconds * 1000.0).round() / 1000.0,
    }))
}

/// `fight_end_save` `{"rows": JSONL, "record": S, "game_version": ..., "history": {...}?}`: the game's save
/// when the fight that ends right before tape record `S` (the record after its CombatEnd) ends, with the room
/// finished (`pre_finished_room`); a load puts the run on that fight's reward screen. Refused as `seek` is, and
/// when the fight added rewards the writer doesn't model.
fn fight_end_save(req: &Value) -> Result<Value, String> {
    let tape = load_rows(req)?;
    if let Some(why) = seek::why_not(&tape) {
        return Err(format!("the engine can't model this run ({why})"));
    }
    let build = py_str(&tape.build);
    match get(req, "game_version").as_str() {
        None => return Err("the request has no \"game_version\" (the installed game's build)".into()),
        Some(v) if v != build => {
            return Err(format!("the tape was recorded on {build}, the game is {v}: the save would not load the same run"))
        }
        Some(_) => {}
    }
    if build.parse::<sts2_core::GameVersion>().is_err() {
        return Err(format!("the engine doesn't model build {build}"));
    }
    let history = match get(req, "history") {
        Value::Null => None,
        h => Some(h.clone()),
    };
    if history.is_none() && seek::needs_history(&tape) {
        return Err("the tape starts mid-run and no run history was given (\"history\": the run's .run file)".into());
    }
    let Some(record) = as_int(get(req, "record")) else {
        return Err("no \"record\" (the tape record right after the fight's CombatEnd)".into());
    };
    let started = std::time::Instant::now();
    let mut d = crate::driver::TapeDriver::new(tape, false, 1_000_000, history)
        .map_err(|e| format!("the engine can't model this run (it can't set up the run: {e})"))?;
    let ex = crate::save::attach_fight_end(&mut d, record);
    d.run();
    let secs = started.elapsed().as_secs_f64();
    let mut e = ex.borrow_mut();
    if let Some(why) = e.refused.take() {
        return Err(why);
    }
    let Some(save) = e.save.take() else {
        let why = format!(
            "the engine stopped at floor {} before record {record}",
            py_str(&d.res.floor)
        );
        return Err(match d.res.divergences.first() {
            Some(x) => format!("{why} ({})", describe(x)),
            None => why,
        });
    };
    if let Some(x) = d.res.divergences.first() {
        return Err(format!("the engine parted from the tape before the fight's end, so its save can't be trusted: {}", describe(x)));
    }
    let gaps = get(e.note.as_ref().unwrap_or(&Value::Null), "gaps").clone();
    Ok(json!({
        "record": record,
        "save": save,
        "source": format!("Spire Mentor {} via cairn-sim (fight's end)", seek::engine_commit()),
        "note": format!("the game's save at the end of the fight before record {record}, the room finished; replay the tape from record {record}"),
        "gaps": gaps,
        "simulated_seconds": (secs * 1000.0).round() / 1000.0,
    }))
}

fn combat_states(req: &Value) -> Result<Value, String> {
    let tape = load_rows(req)?;
    if let Some(why) = seek::why_not(&tape) {
        return Err(format!("the engine can't model this run ({why})"));
    }
    let only = get(req, "records")
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect());
    let mut d = crate::driver::TapeDriver::new(tape, false, 1_000_000, None)
        .map_err(|e| format!("the engine can't model this run (it can't set up the run: {e})"))?;
    let dump = crate::combat_dump::attach_only(&mut d, only);
    let started = std::time::Instant::now();
    d.run();
    let secs = started.elapsed().as_secs_f64();
    let rows = std::mem::take(&mut dump.borrow_mut().rows);
    Ok(json!({
        "states": rows,
        "status": d.res.status.clone(),
        "divergences": d.res.divergences.iter().take(3).map(describe).collect::<Vec<_>>(),
        "seconds": (secs * 1000.0).round() / 1000.0,
    }))
}

/// A divergence in one line: `kind field at floor F (record S): recorded X, engine Y`.
fn describe(d: &Value) -> String {
    let short = |v: &Value| crate::py::cut(&v.to_string(), 120);
    format!(
        "{} {} at floor {} (record {}): recorded {}, engine {}",
        py_str(get(d, "kind")),
        py_str(get(d, "field")),
        py_str(get(d, "floor")),
        py_str(get(d, "s")),
        short(get(d, "recorded")),
        short(get(d, "engine"))
    )
}

/// One call, without the C types: `(code, response)`. Panics are caught here.
#[must_use]
pub fn call(method: &str, req: &[u8]) -> (i32, Value) {
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<Value, String> {
        let req: Value = if req.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(req).map_err(|e| format!("the request isn't JSON: {e}"))?
        };
        match method {
            "version" => Ok(version()),
            "handoffs" => handoffs(&req),
            "seek" => seek_call(&req),
            "combat_states" => combat_states(&req),
            "fight_end_save" => fight_end_save(&req),
            #[cfg(test)]
            "__panic" => panic!("forced by the test"),
            other => Err(format!(
                "unknown method {other:?} (version, handoffs, seek, combat_states, fight_end_save)"
            )),
        }
    }));
    match r {
        Ok(Ok(v)) => (OK, v),
        Ok(Err(e)) => (REFUSED, json!({ "error": e })),
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "(no message)".into());
            (PANIC, json!({ "error": format!("engine panic: {msg}") }))
        }
    }
}

/// Run `method` with the JSON request `req[..req_len]`; the JSON response goes to `*resp` / `*resp_len`.
///
/// Returns [`OK`], [`REFUSED`] or [`PANIC`]. With a null `resp` or `resp_len` nothing is written and the
/// call returns [`REFUSED`].
///
/// # Safety
/// `method` is null or a NUL-terminated string; `req` is null (only with `req_len` 0) or points to
/// `req_len` readable bytes; `resp` and `resp_len` are null or writable. The response must be released with
/// [`cairn_sim_free`] and the length written here.
#[no_mangle]
pub unsafe extern "C" fn cairn_sim_call(
    method: *const c_char,
    req: *const u8,
    req_len: usize,
    resp: *mut *mut u8,
    resp_len: *mut usize,
) -> i32 {
    if resp.is_null() || resp_len.is_null() {
        return REFUSED;
    }
    // SAFETY: both checked non-null; the caller passes writable pointers.
    unsafe {
        *resp = std::ptr::null_mut();
        *resp_len = 0;
    }
    let (code, body) = if method.is_null() {
        (REFUSED, json!({"error": "method is null"}))
    } else if req.is_null() && req_len != 0 {
        (REFUSED, json!({"error": "req is null"}))
    } else {
        // SAFETY: non-null and NUL-terminated by the contract above.
        let m = unsafe { CStr::from_ptr(method) }.to_str();
        let bytes: &[u8] = if req_len == 0 {
            &[]
        } else {
            // SAFETY: non-null, `req_len` readable bytes by the contract above.
            unsafe { std::slice::from_raw_parts(req, req_len) }
        };
        match m {
            Ok(m) => call(m, bytes),
            Err(_) => (REFUSED, json!({"error": "method isn't UTF-8"})),
        }
    };
    let out: Box<[u8]> = serde_json::to_vec(&body)
        .unwrap_or_else(|_| b"{\"error\":\"response not serializable\"}".to_vec())
        .into_boxed_slice();
    let len = out.len();
    // SAFETY: checked non-null above; ownership of the buffer passes to the caller until cairn_sim_free.
    unsafe {
        *resp_len = len;
        *resp = Box::into_raw(out).cast::<u8>();
    }
    code
}

/// Release a response of [`cairn_sim_call`]. A null `resp` is ignored.
///
/// # Safety
/// `resp` and `resp_len` are exactly what one `cairn_sim_call` wrote, freed once.
#[no_mangle]
pub unsafe extern "C" fn cairn_sim_free(resp: *mut u8, resp_len: usize) {
    if resp.is_null() {
        return;
    }
    // SAFETY: a Box<[u8]> of this length that cairn_sim_call gave away.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(resp, resp_len)) });
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/first-floors.jsonl");

    /// Call through the exported functions, as the game does.
    fn ffi(method: &str, req: &Value) -> (i32, Value) {
        let m = std::ffi::CString::new(method).unwrap();
        let body = serde_json::to_vec(req).unwrap();
        let mut resp: *mut u8 = std::ptr::null_mut();
        let mut len = 0usize;
        // SAFETY: valid pointers per the contract; the response is freed below.
        let code = unsafe {
            cairn_sim_call(
                m.as_ptr(),
                body.as_ptr(),
                body.len(),
                &raw mut resp,
                &raw mut len,
            )
        };
        assert!(!resp.is_null());
        // SAFETY: cairn_sim_call wrote `len` bytes at `resp`.
        let out: Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(resp, len) }).unwrap();
        // SAFETY: exactly what cairn_sim_call returned, once.
        unsafe { cairn_sim_free(resp, len) };
        (code, out)
    }

    #[test]
    fn version_lists_builds_and_modifiers() {
        let (code, v) = ffi("version", &Value::Null);
        assert_eq!(code, OK);
        assert!(v["builds"].as_array().unwrap().contains(&json!("v0.114.0")));
        assert!(v["modifiers"]
            .as_array()
            .unwrap()
            .contains(&json!("SEALED_DECK")));
        assert_eq!(v["crate_version"], env!("CARGO_PKG_VERSION"));
        assert!(v["engine_commit"].is_string());
    }

    #[test]
    fn handoffs_of_the_fixture() {
        let (code, v) = ffi("handoffs", &json!({"rows": FIXTURE}));
        assert_eq!(code, OK);
        let floors: Vec<i64> = v["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["floor"].as_i64().unwrap())
            .collect();
        assert_eq!(floors, [2, 3, 4, 5, 6]);
    }

    /// A tape and game on a hotfix of a modelled build (v0.114.3 of v0.114.0) seek like the base build; a build
    /// of no modelled line is refused.
    #[test]
    fn seek_accepts_a_hotfix_of_a_modelled_build() {
        let with_build = |b: &str| {
            let mut rows: Vec<String> = FIXTURE.lines().map(str::to_string).collect();
            let mut h: Value = serde_json::from_str(&rows[0]).unwrap();
            h["build"] = json!(b);
            rows[0] = h.to_string();
            rows.join("\n")
        };
        let (code, v) = ffi(
            "seek",
            &json!({"rows": with_build("v0.114.3"), "floor": 6, "game_version": "v0.114.3"}),
        );
        assert_eq!(code, OK, "{v}");
        let (code, v) = ffi(
            "seek",
            &json!({"rows": with_build("v0.112.0"), "floor": 6, "game_version": "v0.112.0"}),
        );
        assert_eq!(code, REFUSED, "{v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .contains("doesn't model build v0.112.0"),
            "{v}"
        );
    }

    #[test]
    fn seek_writes_the_save() {
        let (code, v) = ffi(
            "seek",
            &json!({"rows": FIXTURE, "floor": 6, "game_version": "v0.114.0"}),
        );
        assert_eq!(code, OK, "{v}");
        let save = &v["save"];
        assert_eq!(save["schema_version"], 22);
        assert_eq!(
            save["players"][0]["max_energy"],
            sts2_core::combat_loop::BASE_MAX_ENERGY
        );
        // Floors 1-5 are in the history; the move into 6 is the last visited coord.
        assert_eq!(save["map_point_history"][0].as_array().unwrap().len(), 5);
        // The last fight's leftover player combat state, outside the game's schema (Cairn Playback restores it).
        let left = &save["cairn_player_combat"][0];
        assert_eq!(left["net_id"], 1);
        assert!(left["turn_number"].as_i64().unwrap() >= 1, "{left}");
        assert!(left["energy"].as_i64().unwrap() >= 0, "{left}");
        assert_eq!(
            v["record"],
            seek::pick(
                &seek::handoff_points(
                    &crate::tape::load_str(Path::new("f"), FIXTURE).unwrap().rows
                ),
                Target::Floor(6)
            )
            .unwrap()["resume_record"]
        );
        assert!(v["source"].as_str().unwrap().starts_with("Spire Mentor "));
        // By record: the last hand-off at or before it.
        let rec = v["record"].as_i64().unwrap();
        let (code, w) = ffi(
            "seek",
            &json!({"rows": FIXTURE, "record": rec + 3, "game_version": "v0.114.0"}),
        );
        assert_eq!(code, OK);
        assert_eq!(w["record"], rec);
    }

    #[test]
    fn seek_refuses() {
        let refuse = |req: Value, needle: &str| {
            let (code, v) = ffi("seek", &req);
            assert_eq!(code, REFUSED, "{v}");
            let e = v["error"].as_str().unwrap();
            assert!(e.contains(needle), "{e}");
        };
        refuse(
            json!({"rows": FIXTURE, "floor": 6, "game_version": "v0.113.0"}),
            "recorded on v0.114.0",
        );
        refuse(json!({"rows": FIXTURE, "floor": 6}), "game_version");
        refuse(
            json!({"rows": FIXTURE, "floor": 30, "game_version": "v0.114.0"}),
            "no map move into floor 30",
        );
        let mut coop: Vec<String> = FIXTURE.lines().map(str::to_string).collect();
        let mut h: Value = serde_json::from_str(&coop[0]).unwrap();
        h["player_count"] = json!(2);
        coop[0] = h.to_string();
        refuse(
            json!({"rows": coop.join("\n"), "floor": 6, "game_version": "v0.114.0"}),
            "co-op",
        );
        h["player_count"] = json!(1);
        h["modifiers"] = json!(["MODIFIER.HEADSTART"]);
        coop[0] = h.to_string();
        refuse(
            json!({"rows": coop.join("\n"), "floor": 6, "game_version": "v0.114.0"}),
            "HEADSTART",
        );
        refuse(json!({"floor": 6}), "rows");
        let (code, v) = ffi("nope", &Value::Null);
        assert_eq!(
            (
                code,
                v["error"].as_str().unwrap().contains("unknown method")
            ),
            (REFUSED, true)
        );
    }

    #[test]
    fn seek_refuses_after_a_divergence() {
        // Play a card the hand doesn't hold in the first fight: the engine parts from the tape there.
        let mut rows: Vec<Value> = FIXTURE
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let k = rows
            .iter()
            .position(|r| r["type"] == "NetPlayCardAction")
            .unwrap();
        rows[k]["action"]["modelId"] = json!("CARD.BLUDGEON");
        let text: Vec<String> = rows.iter().map(Value::to_string).collect();
        let (code, v) = ffi(
            "seek",
            &json!({"rows": text.join("\n"), "floor": 6, "game_version": "v0.114.0"}),
        );
        assert_eq!(code, REFUSED);
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .contains("parted from the tape"),
            "{v}"
        );
    }

    #[test]
    fn a_panic_is_caught() {
        let (code, v) = ffi("__panic", &Value::Null);
        assert_eq!(code, PANIC);
        assert_eq!(v["error"], "engine panic: forced by the test");
    }

    #[test]
    fn null_pointers_are_refused() {
        let mut resp: *mut u8 = std::ptr::null_mut();
        let mut len = 0usize;
        // SAFETY: null method and request are part of the contract.
        let code = unsafe {
            cairn_sim_call(
                std::ptr::null(),
                std::ptr::null(),
                0,
                &raw mut resp,
                &raw mut len,
            )
        };
        assert_eq!(code, REFUSED);
        // SAFETY: as returned.
        unsafe { cairn_sim_free(resp, len) };
        // SAFETY: a null response pointer is refused without writing.
        let code = unsafe {
            cairn_sim_call(
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                &raw mut len,
            )
        };
        assert_eq!(code, REFUSED);
        // SAFETY: freeing null is a no-op.
        unsafe { cairn_sim_free(std::ptr::null_mut(), 0) };
    }
}

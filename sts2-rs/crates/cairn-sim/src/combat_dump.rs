//! Rewind prototype (Cairn Playback, docs/UNDO-VIA-SIMULATOR.md): the engine's combat state before every
//! decision of a tape, keyed by the tape record of that decision. Playback compares it with the game's state at
//! the same record, and later writes it into the game's combat.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{json, Value};

use crate::driver::{DriverHooks, TapeDriver, R};
use crate::py::get;

/// The states collected so far: one `{s, t, floor, state}` per decision row met in combat.
#[derive(Default)]
pub struct Dump {
    pub rows: Vec<Value>,
}

struct DumpHook(Rc<RefCell<Dump>>);

fn is_decision(t: &str) -> bool {
    t == "Choice" || (t.starts_with("Action_") && t != "Action_NetMoveToMapCoordAction")
}

impl DriverHooks for DumpHook {
    fn after_step(&mut self, d: &TapeDriver, ri: usize) -> R {
        let Some(c) = &d.rm.combat else { return Ok(()) };
        let Some(next) = d.j.rows.get(ri + 1) else { return Ok(()) };
        let t = get(next, "t").as_str().unwrap_or("");
        if !is_decision(t) {
            return Ok(());
        }
        let state = sts2_wire::emit::combat_state_to_value(c).unwrap_or_else(|e| json!({"error": e.to_string()}));
        self.0.borrow_mut().rows.push(json!({
            "s": get(next, "s"), "t": t, "floor": d.res.floor.clone(), "state": state,
        }));
        Ok(())
    }
}

/// Attach the dump to a driver before `run`.
pub fn attach(d: &mut TapeDriver) -> Rc<RefCell<Dump>> {
    let dump = Rc::new(RefCell::new(Dump::default()));
    d.hooks = Some(Box::new(DumpHook(Rc::clone(&dump))));
    dump
}

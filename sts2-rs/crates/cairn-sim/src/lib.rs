//! Cairn's tape driver in Rust: replays a converted SPGN tape (tape-convert's JSONL) through the engine and
//! reports where it parts from the recording.
//!
//! A port of mentor-accuracy's Python driver (`tape_replay.py`, the parts of `replay.py` it uses, and
//! `history_start.py`), kept function for function with the Python names so the two read side by side.
//! `cairn-sim replay TAPE` prints the same result JSON as `tape_replay.py`.
//!
//! - [`tape`]: `load`, `undo_to_save`
//! - [`console`]: the recorded dev console commands
//! - [`driver`]: `TapeDriver` (with `replay.Driver`'s helpers), and the hook points a save writer uses
//! - [`history`]: the mid-run fast-forward from a run history
//! - [`run_all`]: `tape_run_all.py`'s selection and result rows
//! - [`py`]: the Python semantics the comparisons rely on
//! - [`save`]: `save_export.py`, the game save at a map move
//! - [`seek`]: `seek.py`, hand-off points and the seek shared by the CLI and the C ABI
//! - [`ffi`]: the C ABI (`cairn_sim_call`, `cairn_sim_free`)

pub mod combat_dump;
pub mod console;
pub mod driver;
pub mod ffi;
pub mod first_run;
pub mod history;
pub mod modifier_props;
pub mod py;
pub mod run_all;
pub mod save;
pub mod seek;
pub mod tape;

use std::path::Path;

/// This crate's source-content hash (`sts2_srchash`), folded into `sts2_rs.src_hash()` like
/// `sts2_core::SRC_HASH`.
pub const SRC_HASH: &str = env!("CAIRN_SIM_SRC_HASH");

use serde_json::Value;

/// Replay one tape (with the run history of a mid-run tape) and return `Result.__dict__`.
///
/// A run with locked epochs the engine does not model is not replayed: the result is `status: "skipped"` with the
/// reason ([`run_all::locked_epochs`]), as `run-all` and `tape_why_not` give it, so a caller that converts a tape
/// without asking `tape_why_not` first still gets a clean refusal instead of a divergence at the first map move. The
/// profile's first run is replayed with the first-run rules ([`first_run::profile_runs`]).
///
/// # Errors
/// The tape can't be read, or the engine refuses the run.
pub fn replay(
    path: &Path,
    history: Option<Value>,
    keep_going: usize,
    verbose: bool,
) -> Result<Value, String> {
    let tape = tape::load(path)?;
    if let Some(why) = tape
        .rows
        .first()
        .and_then(run_all::locked_epochs)
    {
        return Ok(serde_json::json!({
            "seed": tape.seed, "build": tape.build, "character": tape.character,
            "ascension": tape.ascension, "mode": tape.game_mode, "rows": tape.rows.len(),
            "status": "skipped", "why": why, "divergences": [],
        }));
    }
    let mut d = driver::TapeDriver::new(tape, verbose, keep_going, history)?;
    Ok(d.run().to_value())
}

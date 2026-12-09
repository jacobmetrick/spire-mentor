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
//! - [`run_all`]: `tape_run_all.py`'s selection, result rows and `tape-results.md`
//! - [`check`]: `sim_check.py`, the simulator step of a test-environment check
//! - [`convert`]: tape-convert run as a child process (headers and conversions)
//! - [`py`]: the Python semantics the comparisons rely on
//! - [`save`]: `save_export.py`, the game save at a map move
//! - [`seek`]: `seek.py`, hand-off points and the seek shared by the CLI and the C ABI
//! - [`ffi`]: the C ABI (`cairn_sim_call`, `cairn_sim_free`)

pub mod check;
pub mod combat_dump;
pub mod console;
pub mod convert;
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

/// Why the engine won't replay a tape that it could load, or None: the header's reasons ([`run_all::why_not`]),
/// or a tape that starts mid-run without its run history ([`run_all::NO_HISTORY`]). Every replay path asks this
/// before it builds a [`driver::TapeDriver`], so a tape is skipped for the same reasons everywhere.
#[must_use]
pub fn refusal(tape: &tape::Tape, history: Option<&Value>) -> Option<String> {
    run_all::why_not(&tape.rows[0]).or_else(|| {
        (history.is_none() && seek::needs_history(tape)).then(|| run_all::NO_HISTORY.to_string())
    })
}

/// A replay that starts, or the reason it is skipped.
pub enum Start {
    /// The engine built the run.
    Driver(Box<driver::TapeDriver>),
    /// The engine won't replay it: [`refusal`], or [`driver::TapeDriver::new`] refused the run (an unknown build
    /// or character, a modifier it can't set up).
    Skipped(String),
}

impl std::fmt::Debug for Start {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Driver(_) => f.write_str("Start::Driver(..)"),
            Self::Skipped(why) => f.debug_tuple("Start::Skipped").field(why).finish(),
        }
    }
}

/// [`refusal`], then [`driver::TapeDriver::new`], whose errors are refusals too: they all say the engine can't set
/// up this run, never that a replay went wrong.
#[must_use]
pub fn start(tape: tape::Tape, history: Option<Value>, keep_going: usize, verbose: bool) -> Start {
    if let Some(why) = refusal(&tape, history.as_ref()) {
        return Start::Skipped(why);
    }
    match driver::TapeDriver::new(tape, verbose, keep_going, history) {
        Ok(d) => Start::Driver(Box::new(d)),
        Err(e) => Start::Skipped(format!("the engine can't set up the run: {e}")),
    }
}

/// The result of a skipped replay, `Result.__dict__`'s shape with `why`.
#[must_use]
pub fn skipped(tape: &tape::Tape, why: &str) -> Value {
    serde_json::json!({
        "seed": tape.seed, "build": tape.build, "character": tape.character,
        "ascension": tape.ascension, "mode": tape.game_mode, "rows": tape.rows.len(),
        "status": "skipped", "why": why, "divergences": [],
    })
}

/// Replay one tape (with the run history of a mid-run tape) and return `Result.__dict__`.
///
/// A tape the engine won't replay ([`start`]) is not an error: the result is `status: "skipped"` with the reason,
/// as `run-all` and `tape_why_not` give it, so a caller that converts a tape without asking `tape_why_not` first
/// still gets a clean refusal instead of a divergence or an error. So is a resume that matches no earlier save point
/// ([`tape::NO_SAVE_POINT`]). The profile's first run is replayed with the first-run rules
/// ([`first_run::profile_runs`]).
///
/// # Errors
/// The tape can't be read.
pub fn replay(
    path: &Path,
    history: Option<Value>,
    keep_going: usize,
    verbose: bool,
) -> Result<Value, String> {
    let tape = match tape::load(path) {
        Ok(t) => t,
        Err(e) if e.contains(tape::NO_SAVE_POINT) => {
            return Ok(serde_json::json!({"status": "skipped", "why": e, "divergences": []}));
        }
        Err(e) => return Err(e),
    };
    let mut skip = skipped(&tape, "");
    match start(tape, history, keep_going, verbose) {
        Start::Driver(mut d) => Ok(d.run().to_value()),
        Start::Skipped(why) => {
            skip["why"] = Value::from(why);
            Ok(skip)
        }
    }
}

/// Python's `json.dumps(v, indent=1)` (`ensure_ascii` too: every character past `~` as `\uXXXX`), the layout of
/// the result files mentor-accuracy's scripts wrote. Keys come in `serde_json`'s order (sorted).
#[must_use]
pub fn pretty_ascii(v: &Value) -> String {
    use serde_json::ser::{Formatter, PrettyFormatter};
    use std::io::{self, Write};

    struct Ascii<'a>(PrettyFormatter<'a>);
    impl Formatter for Ascii<'_> {
        fn write_string_fragment<W: ?Sized + Write>(
            &mut self,
            w: &mut W,
            s: &str,
        ) -> io::Result<()> {
            for c in s.chars() {
                if (' '..='~').contains(&c) {
                    w.write_all(&[c as u8])?;
                } else {
                    let mut buf = [0u16; 2];
                    for u in c.encode_utf16(&mut buf) {
                        write!(w, "\\u{u:04x}")?;
                    }
                }
            }
            Ok(())
        }
        fn begin_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.begin_array(w)
        }
        fn end_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.end_array(w)
        }
        fn begin_array_value<W: ?Sized + Write>(
            &mut self,
            w: &mut W,
            first: bool,
        ) -> io::Result<()> {
            self.0.begin_array_value(w, first)
        }
        fn end_array_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.end_array_value(w)
        }
        fn begin_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.begin_object(w)
        }
        fn end_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.end_object(w)
        }
        fn begin_object_key<W: ?Sized + Write>(
            &mut self,
            w: &mut W,
            first: bool,
        ) -> io::Result<()> {
            self.0.begin_object_key(w, first)
        }
        fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.begin_object_value(w)
        }
        fn end_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
            self.0.end_object_value(w)
        }
    }
    let mut buf = Vec::new();
    let mut ser =
        serde_json::Serializer::with_formatter(&mut buf, Ascii(PrettyFormatter::with_indent(b" ")));
    serde::Serialize::serialize(v, &mut ser).ok();
    String::from_utf8(buf).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn pretty_ascii_is_pythons_layout() {
        let v = serde_json::json!({"a": [1, "é…😀"], "b": {}, "c": [], "d": "x\"\n\u{7f}"});
        assert_eq!(
            super::pretty_ascii(&v),
            r#"{
 "a": [
  1,
  "\u00e9\u2026\ud83d\ude00"
 ],
 "b": {},
 "c": [],
 "d": "x\"\n\u007f"
}"#
        );
    }
}

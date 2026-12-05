//! `sts2_rs.TapeDriver`: Cairn's tape driver ([`cairn_sim::driver::TapeDriver`]) stepped from Python.
//!
//! The same driver `cairn-sim replay` runs, one tape row at a time, so a diagnostic script can look at the
//! engine between rows (hand, piles, RNG counters, deck) without a second copy of the tape logic in Python.
//!
//! ```python
//! d = sts2_rs.TapeDriver(open(path, encoding="utf-8").read())
//! d.run_to(812)                    # step every row before record 812
//! print(d.row["t"], d.rm.relics())  # the next row, and the engine as it stands
//! d.step(); print(d.result())
//! ```

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use serde_json::Value;

use cairn_sim::driver::{NumKey, TapeDriver, PLAYER_RNG, RUN_RNG};

fn py_err(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// A tape replayed by the Rust driver, one row at a time.
///
/// `TapeDriver(jsonl_text, history=None, keep_going=0, verbose=False)`: `jsonl_text` is tape-convert's JSONL,
/// `history` the run history (the `.run` file's JSON, as a dict) of a tape recorded from mid-run.
#[pyclass(name = "TapeDriver", module = "sts2_rs", unsendable)]
pub struct PyTapeDriver {
    d: TapeDriver,
}

impl std::fmt::Debug for PyTapeDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.d.fmt(f)
    }
}

fn row_s(row: &Value) -> Option<i64> {
    row.get("s").and_then(Value::as_i64)
}

#[pymethods]
impl PyTapeDriver {
    #[new]
    #[pyo3(signature = (jsonl_text, history=None, keep_going=0, verbose=false, path="tape.jsonl"))]
    fn new(
        jsonl_text: &str,
        history: Option<&Bound<'_, PyAny>>,
        keep_going: usize,
        verbose: bool,
        path: &str,
    ) -> PyResult<Self> {
        let tape =
            cairn_sim::tape::load_str(std::path::Path::new(path), jsonl_text).map_err(py_err)?;
        let history: Option<Value> = history
            .filter(|h| !h.is_none())
            .map(|h| pythonize::depythonize(h))
            .transpose()?;
        let d = TapeDriver::new(tape, verbose, keep_going, history).map_err(py_err)?;
        Ok(Self { d })
    }

    /// Step the next row. Returns the row stepped (a dict), or None once the run has stopped (the tape
    /// ended, or a divergence past `keep_going` or an error ended it; see `result()`).
    fn step<'py>(&mut self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        if self.d.done {
            return Ok(None);
        }
        let i = self.d.next;
        self.d.advance();
        match self.d.j.rows.get(i) {
            Some(r) if self.d.row == Some(i) => Ok(Some(crate::value_to_py(py, r)?)),
            _ => Ok(None),
        }
    }

    /// Step every row before the first row whose record index `s` is at least `s`, so that row is `row`
    /// (not stepped yet). Returns False if the run stopped first.
    fn run_to(&mut self, s: i64) -> bool {
        while !self.d.done {
            match self.d.j.rows.get(self.d.next) {
                Some(r) if row_s(r).is_some_and(|x| x >= s) => return true,
                _ => {
                    self.d.advance();
                }
            }
        }
        false
    }

    /// Step to the end of the tape (or the stop) and return `result()`.
    fn run<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.d.run();
        self.result(py)
    }

    /// The run's result as far as it went (`cairn-sim replay`'s JSON): status, floor, last_s, decisions,
    /// plays, checks, divergences, ... `status` is final once `done`.
    fn result<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        crate::value_to_pydict(py, &self.d.res.to_value())
    }

    /// True once the run has stopped.
    #[getter]
    fn done(&self) -> bool {
        self.d.done
    }

    /// The next row `step()` handles (a dict), or None at the end of the tape.
    #[getter]
    fn row<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        self.d
            .j
            .rows
            .get(self.d.next)
            .map(|r| crate::value_to_py(py, r))
            .transpose()
    }

    /// The row last stepped (a dict), or None before the first step.
    #[getter]
    fn last<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        self.d
            .row
            .and_then(|i| self.d.j.rows.get(i))
            .map(|r| crate::value_to_py(py, r))
            .transpose()
    }

    /// The index of the next row in `rows` (row 0 is the tape header).
    #[getter(i)]
    fn next_index(&self) -> usize {
        self.d.next
    }

    /// Every row of the tape, as dicts (row 0 is the header).
    #[getter]
    fn rows<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        crate::value_to_pylist(py, &Value::Array(self.d.j.rows.clone()))
    }

    /// The engine as it stands: a `RunManager` holding a copy of the driver's run. Reading it is safe;
    /// actions taken on it don't reach the driver.
    #[getter]
    fn rm(&self) -> crate::run_manager::PyRunManager {
        crate::run_manager::PyRunManager::from_inner(self.d.rm.clone())
    }

    /// The engine's phase (`RunManager.phase()`).
    fn phase(&self) -> &'static str {
        self.d.phase()
    }

    /// The legal actions (`RunManager.available_actions()`).
    fn actions<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        crate::value_to_pylist(py, &Value::Array(self.d.actions()))
    }

    /// The live combat in bridge shape (`CombatState.get_state()`); ValueError out of combat.
    fn combat<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let v = self
            .d
            .combat()
            .map_err(|_| py_err(format!("not in combat (phase {})", self.d.phase())))?;
        crate::value_to_py(py, &v)
    }

    /// The combat's card piles by name (`state_to_dict(combat)["deck"]`'s lists); ValueError out of combat.
    fn piles<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let p = self
            .d
            .piles()
            .map_err(|_| py_err(format!("not in combat (phase {})", self.d.phase())))?;
        let v = Value::Object(p.into_iter().map(|(k, v)| (k, Value::Array(v))).collect());
        crate::value_to_py(py, &v)
    }

    /// The potion belt as the driver tracks it (slot -> potion id or None).
    #[getter]
    fn belt(&self) -> Vec<Option<String>> {
        self.d.belt.clone()
    }

    /// The combat card numbers: {stable card id: number}; a card made and gone unseen is keyed
    /// `("vanished", n)`.
    #[getter]
    fn num_of<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let out = PyDict::new(py);
        for (k, n) in &self.d.num_of {
            match k {
                NumKey::Sid(s) => out.set_item(s, n)?,
                NumKey::Vanished(s) => out.set_item(("vanished", s), n)?,
            }
        }
        Ok(out)
    }

    fn __repr__(&self) -> String {
        format!(
            "TapeDriver({} row {}/{}{})",
            cairn_sim::py::py_str(&self.d.j.seed),
            self.d.next,
            self.d.j.rows.len(),
            if self.d.done { ", stopped" } else { "" }
        )
    }
}

/// The game's deck checksum (`DeckCrc` in a tape's state rows) of `debug_save_parts()["deck"]`.
#[pyfunction]
fn tape_deck_crc(deck: &Bound<'_, PyAny>) -> PyResult<u32> {
    let v: Value = pythonize::depythonize(deck)?;
    let Value::Array(cards) = v else {
        return Err(py_err("deck_crc wants a list of card dicts"));
    };
    Ok(cairn_sim::history::deck_crc(&cards))
}

/// Why the engine can't replay a tape, from tape-convert's inventory line (co-op, modifiers, game mode,
/// ...), or None.
#[pyfunction]
fn tape_why_not(header: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
    let v: Value = pythonize::depythonize(header)?;
    Ok(cairn_sim::run_all::why_not(&v))
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyTapeDriver>()?;
    m.add_function(wrap_pyfunction!(tape_deck_crc, m)?)?;
    m.add_function(wrap_pyfunction!(tape_why_not, m)?)?;
    // Tape RNG counter name -> the engine's rng_counters() name, for the streams the driver compares.
    let pairs = |xs: &[(&str, &str)]| -> PyResult<Py<PyDict>> {
        let d = PyDict::new(m.py());
        for (t, e) in xs {
            d.set_item(t, e)?;
        }
        Ok(d.unbind())
    };
    m.add("TAPE_RUN_RNG", pairs(&RUN_RNG)?)?;
    m.add("TAPE_PLAYER_RNG", pairs(&PLAYER_RNG)?)?;
    Ok(())
}

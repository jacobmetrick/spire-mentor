//! The tape driver: a function-for-function port of mentor-accuracy's `tape_replay.TapeDriver` and the parts
//! of `replay.Driver` it uses, keeping the Python names so the two read side by side.
//!
//! Python's exceptions are [`Stop`]: a [`Divergence`] (caught per row by [`TapeDriver::run`]), a driver or
//! engine error (ends the run with status `error`), or [`Stop::Captured`] (a hook ended the run early).

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Value};
use sts2_core::run_manager::RunManager;
use sts2_wire::emit::run_manager as emit_rm;

use crate::py::{
    as_int, card_key, card_key_up, card_key_v, contains, cut, dict, dumps, flat, flat_v, get,
    items, or, py_eq, py_str, short, short_v, to_value, truthy, Key, NONE, P,
};
use crate::tape::Tape;

// ── results and stops ────────────────────────────────────────────────────

/// `replay.Divergence`: where the engine and the tape part ways.
#[derive(Debug, Clone)]
pub struct Divergence {
    pub kind: String,
    pub field: String,
    pub recorded: P,
    pub engine: P,
    /// The row being handled when it was raised (`self.row`): its floor, s and t.
    pub row: (Value, Value, Value),
}

/// What ends a handler early.
#[derive(Debug, Clone)]
pub enum Stop {
    Div(Box<Divergence>),
    /// An exception other than a divergence: (Python exception class name, message).
    Error(&'static str, String),
    /// A hook ended the run (save_export's `Captured`).
    Captured,
}

/// A handler's result.
pub type R<T = ()> = Result<T, Stop>;

/// An error stop.
pub fn err<T>(name: &'static str, msg: impl Into<String>) -> R<T> {
    Err(Stop::Error(name, msg.into()))
}

/// `replay.Result`: what a replay reached. Serialized with the Python's field names and order.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub seed: Value,
    pub build: Value,
    pub character: String,
    pub ascension: Value,
    pub mode: String,
    pub rows: usize,
    pub decisions: i64,
    pub plays: i64,
    pub checks: i64,
    pub floor: Value,
    pub last_s: Value,
    pub status: String,
    pub divergences: Vec<Value>,
    /// `history_start.start_from_history`'s report, for a tape that starts mid-run.
    pub start: Option<Value>,
}

impl RunResult {
    /// `Result.__dict__`.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "seed": self.seed, "build": self.build, "character": self.character, "ascension": self.ascension,
            "mode": self.mode, "rows": self.rows, "decisions": self.decisions, "plays": self.plays,
            "checks": self.checks, "floor": self.floor, "last_s": self.last_s, "status": self.status,
            "divergences": self.divergences,
        });
        if let Some(s) = &self.start {
            v["start"] = s.clone();
        }
        v
    }
}

/// Hook points for a driver subclass (save_export's `ExportDriver` overrides `step`, `take` and `run`).
pub trait DriverHooks {
    /// After [`TapeDriver::step`] handled a row without a divergence.
    fn after_step(&mut self, _d: &TapeDriver, _row: usize) -> R {
        Ok(())
    }
    /// Before [`TapeDriver::take`] takes an action; `Err(Stop::Captured)` ends the run.
    fn before_take(&mut self, _d: &TapeDriver, _act: &Value) -> R {
        Ok(())
    }
    /// At the game's move to the next act's starting point (its Ancient), which the engine has already
    /// entered (its `boss_relic` phase), so no `move` is taken: `dest` is the point (`{col, row}`) and
    /// `enter_row` the tape's RoomEnter of the Ancient's room. `Err(Stop::Captured)` ends the run.
    fn at_ancient_move(&mut self, _d: &TapeDriver, _dest: &Value, _enter_row: &Value) -> R {
        Ok(())
    }
}

/// `replay.CHARACTER`.
fn character_name(c: &str) -> String {
    match c {
        "IRONCLAD" => "Ironclad".into(),
        "SILENT" => "Silent".into(),
        "DEFECT" => "Defect".into(),
        "NECROBINDER" => "Necrobinder".into(),
        "REGENT" => "Regent".into(),
        "FOOL" => "Fool".into(),
        other => {
            // str.title()
            let mut out = String::new();
            let mut up = true;
            for ch in other.chars() {
                if ch.is_alphabetic() {
                    if up {
                        out.extend(ch.to_uppercase());
                    } else {
                        out.extend(ch.to_lowercase());
                    }
                    up = false;
                } else {
                    out.push(ch);
                    up = true;
                }
            }
            out
        }
    }
}

/// Tape RNG counter names -> the engine's `rng_counters()` names. Shuffle and MonsterAi advance inside
/// combat at different points than the boundary snapshot; skipped.
pub const RUN_RNG: [(&str, &str); 3] = [
    ("UpFront", "up_front"),
    ("Niche", "niche"),
    ("TreasureRoomRelics", "treasure_room_relics"),
];
pub const PLAYER_RNG: [(&str, &str); 3] = [
    ("Rewards", "rewards"),
    ("Shops", "shops"),
    ("Transformations", "transformations"),
];

/// `TapeDriver.DECK_VERBS`.
pub const DECK_VERBS: [&str; 5] = [
    "remove_deck_card",
    "upgrade_deck_card",
    "transform_deck_card",
    "enchant_deck_card",
    "smith_card",
];

/// A combat card number's owner (`num_of`'s keys): a card's stable id, or a card made and gone unseen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NumKey {
    Sid(i64),
    Vanished(i64),
}

/// One `check_deck` line: (card id, upgrades, enchantments as Python's `str`).
pub type DeckLine = (String, i64, String);

fn t(r: &Value) -> &str {
    get(r, "t").as_str().unwrap_or("")
}

fn s_of(r: &Value) -> i64 {
    get(r, "s").as_i64().unwrap_or(-1)
}

fn act_is(a: &Value, name: &str) -> bool {
    get(a, "action").as_str() == Some(name)
}

fn any_act(acts: &[Value], name: &str) -> bool {
    acts.iter().any(|a| act_is(a, name))
}

fn keys_p(keys: &[Key]) -> P {
    P::L(keys.iter().map(P::from).collect())
}

fn strs_p(v: &[String]) -> P {
    P::L(v.iter().map(P::from).collect())
}

/// The tape driver (`tape_replay.TapeDriver` on `replay.Driver`).
pub struct TapeDriver {
    pub j: Tape,
    pub verbose: bool,
    pub keep_going: usize,
    pub res: RunResult,
    pub rm: RunManager,
    /// `self.row`: the index of the row `run` is handling (None before the first).
    pub row: Option<usize>,
    pub consumed: HashSet<i64>,
    pub won: bool,
    pub combat_plays: i64,
    pub open_combat: Value,
    /// `self.i`: the row index look-aheads count from.
    pub i: usize,
    // TapeDriver
    pub last_select: Value,
    pub pile_size: usize,
    pub belt: Vec<Option<String>>,
    /// `num_of`: card number by owner, and its inverse (numbers are 0..n in insertion order).
    pub num_of: BTreeMap<NumKey, usize>,
    pub by_num: Vec<NumKey>,
    pub deck_ok: Option<Vec<DeckLine>>,
    pub deck_off: Option<(i64, String, Vec<DeckLine>)>,
    pub sphere_floor: Value,
    /// The game's next player choice ID as of the last recorded choice: (that choice's `choice_id` + 1, the engine's
    /// `choice_ids_reserved` then, the fight it was counted in, as [`TapeDriver::fights`] then).
    /// [`TapeDriver::next_choice_id`] counts on from it.
    pub choice_base: Option<(i64, u32, u32)>,
    /// Fights begun so far (`Boundary_CombatStart` rows): which fight the engine's combat log belongs to. Between
    /// fights the engine still holds the last one.
    pub fights: u32,
    /// The run history for a tape that starts mid-run (history_start.py reads it from the game's folders).
    pub history: Option<Value>,
    pub hooks: Option<Box<dyn DriverHooks>>,
    /// The next row [`TapeDriver::advance`] steps (rows start at 1: row 0 is the header).
    pub next: usize,
    /// The run has stopped: every row stepped, or a divergence or error ended it.
    pub done: bool,
}

impl std::fmt::Debug for TapeDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapeDriver")
            .field("path", &self.j.path)
            .field("i", &self.i)
            .finish_non_exhaustive()
    }
}

/// Install the engine's dispatch registries once (what importing `sts2_rs` does).
pub fn ensure_engine() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        sts2_content::cards::dispatch::install_default_registry();
        sts2_content::relics::dispatch::ensure_installed();
        sts2_content::potions::dispatch::ensure_installed();
        sts2_core::coop::register_teammate_policy(sts2_mcts::expert::teammate_policy);
    });
}

impl TapeDriver {
    /// `TapeDriver(tape, verbose, keep_going)`.
    ///
    /// # Errors
    /// The engine refuses the run (an unknown build, character or modifier).
    pub fn new(
        j: Tape,
        verbose: bool,
        keep_going: usize,
        history: Option<Value>,
    ) -> Result<Self, String> {
        ensure_engine();
        let modifiers: Vec<String> = j
            .modifiers
            .iter()
            .map(|m| py_str(m).rsplit('.').next().unwrap_or("").to_string())
            .collect();
        let character = character_name(&j.character);
        let seed = py_str(&j.seed);
        let build = py_str(&j.build);
        let modifiers = with_modifier_settings(modifiers, &j, history.as_ref(), &seed, &build)?;
        // The run's locked epochs (header key 104): their cards, relics and potions leave the engine's pools before
        // the run is built (the grab bags and Neow roll from them). The registry is process-wide, so every tape sets
        // it, an unlocked one to nothing locked.
        let version = if j.build.is_null() {
            sts2_core::GameVersion::default()
        } else {
            build
                .parse::<sts2_core::GameVersion>()
                .map_err(|e| e.to_string())?
        };
        let locked = crate::run_all::modelled_locked_epochs(&j.rows[0], version);
        sts2_content::unlocks::set_locked_epochs(&locked, version);
        // The run's unseen encounters (header key 105) pick each act's boss by the game's discovery order while the
        // rooms are generated.
        let unseen = crate::run_all::discovery_unseen_encounters(&j.rows[0]);
        let (mut rm, _) = sts2_core::run_room_gen::with_unseen_encounters(&unseen, || {
            sts2_wire::run_builder::build_run(&sts2_wire::run_builder::RunOptions {
                seed: 0,
                character: &character,
                deck: None,
                max_hp: None,
                string_seed: Some(&seed),
                ascension_level: as_int(&j.ascension).unwrap_or(0) as u8,
                neow_start: true,
                interactive_card_removal: Some(true),
                direct_event_relic_grant: None,
                interactive_card_upgrade: Some(true),
                interactive_card_transform: Some(true),
                interactive_potion_swap: true,
                ooc_potion_actions: false,
                deck_select_screens: true,
                reward_screen: true,
                // The act the game drew (the tape's E19 acts or the run history), else a draw from the seed.
                act1: crate::run_all::recorded_act1(&j.rows[0], history.as_ref()).unwrap_or("roll"),
                game_version: if j.build.is_null() {
                    None
                } else {
                    Some(&build)
                },
                mode: None,
                game_mode: Some(&j.game_mode),
                modifiers: &modifiers,
                // The locked epochs that change the run's rooms (no Neow, no Underdocks, Ancients and events out).
                content_locks: crate::run_all::content_locks(&j.rows[0]),
            })
        })?;
        // The game always shows turn-start picks (Entropy's transform); the tape records the pick, so the
        // engine must offer it instead of taking the first cards.
        rm.run_state.interactive_turn_start_picks = true;
        // The profile's first run: its number of runs and revealed epochs, for the first-run rules (no RNG, so after
        // the build is the same as before it).
        if let Some((runs, revealed, tutorial)) =
            crate::first_run::profile_runs(&j.rows[0], version)
        {
            rm.run_state.set_profile_runs(runs, revealed, tutorial);
        }
        let res = RunResult {
            seed: j.seed.clone(),
            build: j.build.clone(),
            character: j.character.clone(),
            ascension: j.ascension.clone(),
            mode: j.game_mode.clone(),
            rows: j.rows.len(),
            decisions: 0,
            plays: 0,
            checks: 0,
            floor: Value::from(0),
            last_s: Value::from(0),
            status: "end".into(),
            divergences: Vec::new(),
            start: None,
        };
        Ok(Self {
            j,
            verbose,
            keep_going,
            res,
            rm,
            row: None,
            consumed: HashSet::new(),
            won: false,
            combat_plays: 0,
            open_combat: Value::Null,
            i: 0,
            last_select: Value::Null,
            pile_size: 0,
            belt: Vec::new(),
            num_of: BTreeMap::new(),
            by_num: Vec::new(),
            deck_ok: None,
            deck_off: None,
            sphere_floor: Value::Null,
            choice_base: None,
            fights: 0,
            history,
            hooks: None,
            next: 1,
            done: false,
        })
    }

    // ── helpers (replay.Driver) ───────────────────────────────────────
    pub fn log(&self, msg: &str) {
        if self.verbose {
            let (f, s, _) = self.row_ref();
            eprintln!("  [s={} f={}] {msg}", py_str(&s), py_str(&f));
        }
    }

    fn row_ref(&self) -> (Value, Value, Value) {
        match self.row.and_then(|i| self.j.rows.get(i)) {
            Some(r) => (
                get(r, "floor").clone(),
                get(r, "s").clone(),
                get(r, "t").clone(),
            ),
            None => (Value::Null, Value::Null, Value::Null),
        }
    }

    /// `self.diverge(kind, field, recorded, engine)` (returns the stop to raise).
    pub fn diverge(
        &self,
        kind: &str,
        fld: impl Into<String>,
        recorded: impl Into<P>,
        engine: impl Into<P>,
    ) -> Stop {
        Stop::Div(Box::new(Divergence {
            kind: kind.into(),
            field: fld.into(),
            recorded: recorded.into(),
            engine: engine.into(),
            row: self.row_ref(),
        }))
    }

    /// `self.check(field, recorded, engine)`.
    pub fn check(
        &mut self,
        fld: impl Into<String>,
        recorded: impl Into<P>,
        engine: impl Into<P>,
    ) -> R {
        self.res.checks += 1;
        let (a, b) = (recorded.into(), engine.into());
        if !py_eq(&to_value(&a), &to_value(&b)) {
            return Err(self.diverge("state", fld, a, b));
        }
        Ok(())
    }

    /// `self.actions()`.
    #[must_use]
    pub fn actions(&self) -> Vec<Value> {
        match emit_rm::available_actions(&self.rm) {
            Value::Array(a) => a,
            _ => Vec::new(),
        }
    }

    /// `self.rm.take_action(act)`, with sts2-py's special case for an explicit combat multi-pick
    /// (`run_manager.rs` `take_action`: `combat_resolve_choice_selection` goes straight to
    /// `resolve_combat_choice_selection`).
    pub fn rm_take_action(&mut self, act: &Value) -> R<&'static str> {
        if act_is(act, "combat_resolve_choice_selection") {
            let mut sel: smallvec::SmallVec<[u8; 4]> = smallvec::SmallVec::new();
            for x in items(get(act, "selection")) {
                match as_int(x) {
                    Some(n) if (0..=255).contains(&n) => sel.push(n as u8),
                    _ => return err("OverflowError", format!("selection index {}", py_str(x))),
                }
            }
            let r = self.rm.resolve_combat_choice_selection(sel);
            return Ok(sts2_wire::emit::names::result_str(&r));
        }
        let a = match sts2_wire::emit::run_action_from_value(act) {
            Ok(a) => a,
            Err(e) => return err("ValueError", e.to_string()),
        };
        let r = self.rm.take_action(a);
        Ok(sts2_wire::emit::names::result_str(&r))
    }

    /// `self.take(act)`: a legal action, matched on the keys given.
    pub fn take(&mut self, act: Value) -> R {
        if let Some(mut h) = self.hooks.take() {
            let r = h.before_take(self, &act);
            self.hooks = Some(h);
            r?;
        }
        let mut legal = self.actions();
        let parked = json!({"action": "potion_swap", "discard_slot": null});
        if !act_is(&act, "potion_swap")
            && !legal.is_empty()
            && legal.iter().all(|a| act_is(a, "potion_swap"))
            && contains(&legal, &parked)
        {
            self.resolve_parked_potion()?;
            legal = self.actions();
        }
        let mut act = act;
        if !contains(&legal, &act) {
            // Reward-screen actions carry descriptive keys (id, reward): match on the ones given.
            if let Some(a) = legal.iter().find(|a| {
                act.as_object()
                    .is_some_and(|o| o.iter().all(|(k, v)| py_eq(get(a, k), v)))
            }) {
                act = a.clone();
            }
        }
        if !contains(&legal, &act) {
            let shown: Vec<Value> = legal.iter().take(12).cloned().collect();
            return Err(self.diverge("decision", format!("{} action", self.phase()), act, shown));
        }
        let r = self.rm_take_action(&act)?;
        if self.verbose {
            self.log(&format!(
                "take {} -> {r} phase {}",
                dumps(&P::from(&act)),
                self.phase()
            ));
        }
        Ok(())
    }

    /// `self.phase()`.
    #[must_use]
    pub fn phase(&self) -> &'static str {
        sts2_wire::emit::names::phase_str(self.rm.phase())
    }

    /// `self.combat()`: the live combat in bridge shape (`CombatState.get_state()`).
    pub fn combat(&self) -> R<Value> {
        match &self.rm.combat {
            None => Err(self.diverge("phase", "combat", "in combat", self.phase())),
            Some(c) => Ok(sts2_core::parity::combat_state_to_bridge_state(c)),
        }
    }

    /// `self.hand()`.
    pub fn hand(&self) -> R<Vec<Key>> {
        let st = self.combat()?;
        match st.get("hand") {
            None => Err(self.diverge(
                "phase",
                "hand (engine has a choice open)",
                "player turn",
                get(&st, "kind"),
            )),
            Some(h) => Ok(items(h).iter().map(card_key_v).collect()),
        }
    }

    /// `self.enemies()`.
    pub fn enemies(&self) -> R<Vec<Value>> {
        let st = self.combat()?;
        Ok(items(or(get(&st, "monsters"), get(&st, "enemies"))).to_vec())
    }

    /// `sts2_rs.state_to_dict(self.rm.combat_state())`.
    fn state_dict(&self) -> R<Value> {
        let Some(c) = &self.rm.combat else {
            return err(
                "TypeError",
                "argument 'state': 'NoneType' object cannot be converted to 'CombatState'",
            );
        };
        sts2_wire::emit::combat_state_to_value(c).or_else(|e| err("ValueError", e.to_string()))
    }

    /// `self.rm.combat_state().pending_choice()` (None without a combat).
    fn pending_choice(&self) -> Option<Value> {
        self.rm
            .combat
            .as_ref()
            .and_then(sts2_wire::emit::pending_choice)
    }

    fn potions(&self) -> Vec<String> {
        emit_rm::potions(&self.rm)
    }

    fn relics(&self) -> Vec<String> {
        emit_rm::relics(&self.rm)
    }

    fn reward_screen_entries(&self) -> Vec<Value> {
        items(&emit_rm::reward_screen(&self.rm)).to_vec()
    }

    fn master_deck_keys(&self) -> Vec<Key> {
        emit_rm::master_deck_detailed(&self.rm)
            .into_iter()
            .map(|(c, u)| card_key_up(&c, i64::from(u)))
            .collect()
    }

    fn held_relics(&self) -> Vec<String> {
        self.relics()
            .iter()
            .map(|x| flat(x.split_once('.').map_or(x.as_str(), |(_, b)| b)))
            .collect()
    }

    fn picked_deck_indices(&self) -> Vec<usize> {
        self.rm.deck_select_picked_deck_indices()
    }

    /// `self.rm.materialize_event()` (sts2-py `run_manager.rs`).
    pub fn materialize_event(&mut self) {
        sts2_content::events::dispatch::bind_pending_event_callback(&mut self.rm.run_state);
        self.rm.open_fake_merchant_if_bound();
    }

    fn current_event_name(&self) -> Option<String> {
        self.rm
            .run_state
            .current_event
            .map(|id| id.python_name().to_string())
    }

    fn event_option_infos(&self) -> Vec<Value> {
        items(&emit_rm::event_option_infos_with(&self.rm, false)).to_vec()
    }

    /// `self.rm.debug_win_combat()` (sts2-py `run_manager.rs`).
    pub fn debug_win_combat(&mut self) {
        if let Some(state) = self.rm.combat.as_mut() {
            sts2_core::hooks::dispatch_after_combat_end(
                state,
                &sts2_core::hooks::CombatLifecycleCtx::default(),
            );
            let _ = sts2_core::relic_effects::dispatch_after_combat_end(state);
        }
        let _ = self.rm.resolve_combat_fast(0.0, true);
    }

    fn rows_window(&self, a: usize, b: usize) -> &[Value] {
        let n = self.j.rows.len();
        let (a, b) = (a.min(n), b.min(n));
        &self.j.rows[a..b.max(a)]
    }

    fn rows_from(&self, a: usize) -> &[Value] {
        &self.j.rows[a.min(self.j.rows.len())..]
    }

    // ── run (replay.Driver.run) ───────────────────────────────────────
    /// `self.run()`.
    pub fn run(&mut self) -> &RunResult {
        while self.advance() {}
        &self.res
    }

    /// Step the next row, as one turn of `run`'s loop; false once the run has stopped (the tape ended, or a
    /// divergence past `keep_going` or an error ended it), with `res.status` final.
    pub fn advance(&mut self) -> bool {
        if self.done {
            return false;
        }
        if self.next >= self.j.rows.len() {
            self.res.status = if self.res.divergences.is_empty() {
                "end"
            } else {
                "diverged"
            }
            .into();
            self.done = true;
            return false;
        }
        let i = self.next;
        self.next += 1;
        self.i = i;
        self.row = Some(i);
        self.res.floor = get(&self.j.rows[i], "floor").clone();
        self.res.last_s = get(&self.j.rows[i], "s").clone();
        let mut r = self.step(i);
        if r.is_ok() {
            if let Some(mut h) = self.hooks.take() {
                r = h.after_step(self, i);
                self.hooks = Some(h);
            }
        }
        match r {
            Ok(()) => {}
            Err(Stop::Div(d)) => {
                self.res.divergences.push(describe(&d));
                if self.res.divergences.len() > self.keep_going {
                    self.res.status = "diverged".into();
                    self.done = true;
                }
            }
            Err(Stop::Error(name, msg)) => {
                self.res.status = "error".into();
                self.res.divergences.push(json!({
                    "floor": self.res.floor, "s": self.res.last_s, "kind": "error", "field": name,
                    "recorded": cut(&msg, 200), "engine": "(cairn-sim)",
                }));
                self.done = true;
            }
            Err(Stop::Captured) => self.done = true,
        }
        !self.done
    }

    // ── state anchors ─────────────────────────────────────────────────
    /// 1 with the Terminal modifier (1 max HP lost per room entered), else 0.
    fn terminal(&self) -> i64 {
        i64::from(
            self.j
                .modifiers
                .iter()
                .any(|m| py_str(m).ends_with("TERMINAL")),
        )
    }

    fn check_state(&mut self, r: &Value, what: &str) -> R {
        let st = get(r, "state");
        if !truthy(st) {
            return Ok(());
        }
        let in_combat = self.phase() == "combat";
        let hp = if in_combat {
            get(or(get(&self.combat()?, "player"), &json!({})), "hp").clone()
        } else {
            Value::from(self.rm.run_state.current_hp)
        };
        // The engine heals for the new act when the boss rewards close; the game heals on entering the
        // Ancient's room.
        let before_ancient = self.phase() == "boss_relic" && what != "ancient room";
        // Terminal's max-HP loss for the next room lands early in the engine.
        let victory_early =
            self.phase() == "run_over" && self.rm.run_state.player_won && what != "run end";
        let early = if before_ancient || victory_early {
            self.terminal()
        } else {
            0
        };
        let st_hp = as_int(get(st, "Hp")).unwrap_or(0);
        let st_max = as_int(get(st, "MaxHp")).unwrap_or(0);
        if !before_ancient {
            self.check(
                format!("hp at {what}"),
                Value::from(st_hp.min(st_max - early)),
                hp,
            )?;
        }
        self.check(
            format!("max hp at {what}"),
            Value::from(st_max - early),
            Value::from(self.rm.run_state.max_hp),
        )?;
        self.check(
            format!("gold at {what}"),
            get(st, "Gold"),
            Value::from(emit_rm::gold(&self.rm)),
        )?;
        if !get(st, "Potions").is_null() && !self.parked_potion() {
            let mut rec: Vec<String> = items(get(st, "Potions"))
                .iter()
                .map(|p| flat(&short_v(p)))
                .collect();
            let order = rec.clone();
            rec.sort();
            let mut eng: Vec<String> = self.potions().iter().map(|p| flat(p)).collect();
            eng.sort();
            self.check(format!("potions at {what}"), strs_p(&rec), strs_p(&eng))?;
            self.resync_belt(&order);
        }
        if !get(st, "RelicCount").is_null() {
            self.check(
                format!("relic count at {what}"),
                get(st, "RelicCount"),
                Value::from(self.relics().len()),
            )?;
        }
        if truthy(get(st, "Relics")) {
            let mut rec: Vec<String> = items(get(st, "Relics"))
                .iter()
                .map(|x| flat(&short_v(x)))
                .collect();
            rec.sort();
            let mut eng = self.held_relics();
            eng.sort();
            self.check(format!("relics at {what}"), strs_p(&rec), strs_p(&eng))?;
        }
        self.check_deck(st, what)
    }

    /// The recorder's deck checksum against the engine's deck. A mismatch counts only once it is still
    /// there on a later floor, or at run end; it is reported with the deck change since the last match.
    fn check_deck(&mut self, st: &Value, what: &str) -> R {
        if !truthy(get(st, "DeckCrc")) {
            return Ok(());
        }
        self.res.checks += 1;
        let parts = emit_rm::debug_save_parts(&self.rm);
        let deck = items(get(&parts, "deck"));
        let mut lines: Vec<DeckLine> = deck
            .iter()
            .map(|c| {
                let up = i64::from(truthy(get(c, "upgraded")))
                    + as_int(get(c, "extra_upgrades")).unwrap_or(0);
                let ench = get(c, "enchantments");
                let ench = if truthy(ench) {
                    py_str(ench)
                } else {
                    String::new()
                };
                (py_str(get(c, "id")), up, ench)
            })
            .collect();
        lines.sort();
        if py_eq(
            &Value::from(crate::history::deck_crc(deck)),
            get(st, "DeckCrc"),
        ) {
            self.deck_ok = Some(lines);
            self.deck_off = None;
            return Ok(());
        }
        let floor_now = as_int(&self.res.floor).unwrap_or(0);
        if self.deck_off.is_none() {
            self.deck_off = Some((floor_now, what.to_string(), lines.clone()));
        }
        let (floor, first, _) = self.deck_off.clone().unwrap_or_default();
        if floor < floor_now || what == "run end" {
            let last = counter(self.deck_ok.clone().unwrap_or_default());
            let now = counter(lines);
            self.deck_off = None;
            let line_p = |l: &DeckLine| P::from(json!([l.0, l.1, l.2]));
            let has: Vec<P> = counter_sub(&now, &last).iter().map(line_p).collect();
            let lacks: Vec<P> = counter_sub(&last, &now).iter().map(line_p).collect();
            return Err(self.diverge(
                "state",
                format!("deck checksum at {first} (floor {floor}), still at {what}"),
                get(st, "DeckCrc"),
                dict(vec![
                    ("engine has, since the last match", P::L(has)),
                    ("engine lacks", P::L(lacks)),
                ]),
            ));
        }
        Ok(())
    }

    fn parked_potion(&self) -> bool {
        any_act(&self.actions(), "potion_swap")
    }

    fn check_rng(&mut self, r: &Value, what: &str) -> R {
        let eng = emit_rm::rng_counters(&self.rm);
        let run_rng = get(r, "run_rng");
        for (tn, en) in RUN_RNG {
            if run_rng.get(tn).is_some() && eng.get(en).is_some() {
                self.check(
                    format!("rng.{en} at {what}"),
                    get(run_rng, tn),
                    get(&eng, en),
                )?;
            }
        }
        let prng = or(get(or(get(r, "player_rng"), &json!({})), "0"), &Value::Null).clone();
        // The engine sets up the next act's Ancient when the boss rewards close (its boss_relic phase); the
        // game does it after the act-start snapshot. Darv offering Dusty Tome reads Rewards once at setup
        // (DustyTome.SetupForPlayer), so the engine is one Rewards read ahead until that room.
        let ahead = self.phase() == "boss_relic"
            && emit_rm::boss_relic_options(&self.rm)
                .iter()
                .any(|o| flat(o) == flat("DUSTY_TOME"));
        for (tn, en) in PLAYER_RNG {
            if prng.get(tn).is_some() && eng.get(en).is_some() {
                let e = as_int(get(&eng, en)).unwrap_or(0) - i64::from(ahead && en == "rewards");
                self.check(
                    format!("rng.{en} at {what}"),
                    get(&prng, tn),
                    Value::from(e),
                )?;
            }
        }
        Ok(())
    }

    fn on_boundary_run_start(&mut self, r: &Value) -> R {
        if truthy(get(r, "floor")) {
            // A tape that starts mid-run: fast-forward the engine through the earlier floors from the game's
            // run history (history_start.py).
            crate::history::start_from_history(self, r)?;
            return Ok(());
        }
        // No HP check: the game snapshots before the ascension's starting-HP cut.
        let st = get(r, "state");
        if truthy(st) {
            // The engine has already entered Neow's room, where Terminal takes 1 max HP; the game snapshots before.
            let want = as_int(get(st, "MaxHp")).unwrap_or(0) - self.terminal();
            self.check(
                "max hp at run start",
                Value::from(want),
                Value::from(self.rm.run_state.max_hp),
            )?;
            self.check(
                "gold at run start",
                get(st, "Gold"),
                Value::from(emit_rm::gold(&self.rm)),
            )?;
        }
        Ok(())
    }

    /// [`DriverHooks::at_ancient_move`].
    fn ancient_move_hook(&mut self, dest: &Value, enter: &Value) -> R {
        if let Some(mut h) = self.hooks.take() {
            let res = h.at_ancient_move(self, dest, enter);
            self.hooks = Some(h);
            res?;
        }
        Ok(())
    }

    fn on_boundary_room_enter(&mut self, r: &Value) -> R {
        if self.phase() == "boss_relic"
            && get(r, "room").as_str() == Some("EventRoom")
            && self.rm.run_state.game_mode.is_blitz()
        {
            // Blitz: `RunManager.EnterAct` moves to the act's starting point itself (`EnterMapCoord`, which
            // saves), so the tape has no map move into the Ancient. The point is the source of the act's
            // first map vote (`BlitzActMap.StartingMapPoint`, (3, 0)).
            let start = self
                .rows_window(self.i + 1, self.j.rows.len())
                .iter()
                .find(|x| t(x) == "Action_NetVoteForMapCoordAction")
                .map(|x| get(get(get(x, "action"), "source"), "coord").clone())
                .filter(|c| !c.is_null());
            if let Some(start) = start {
                self.ancient_move_hook(&start, r)?;
            }
        }
        if self.phase() == "boss_relic" {
            let what = if get(r, "room").as_str() == Some("EventRoom") {
                "ancient room"
            } else {
                "act map"
            };
            self.check_state(r, what)?;
        }
        if get(r, "room").as_str() == Some("EventRoom")
            && truthy(get(r, "event"))
            && self.phase() == "event"
        {
            self.ensure_event();
            if get(r, "event").as_str() != Some("EVENT.NEOW") {
                let name = self.current_event_name().unwrap_or_default();
                self.check("event", flat(&short_v(get(r, "event"))), flat(&name))?;
            }
        }
        Ok(())
    }

    fn on_boundary_combat_start(&mut self, r: &Value) -> R {
        self.open_combat = get(r, "s").clone();
        let has_cs = self.rm.combat.is_some();
        let eng = if has_cs {
            short(emit_rm::combat_encounter_id(&self.rm).unwrap_or("None"))
        } else {
            self.phase().to_string()
        };
        self.check("encounter", short_v(get(r, "data")), eng)?;
        self.check_rng(r, "combat start")?;
        let st = get(r, "state");
        if truthy(st) {
            // No HP check here: the game snapshots before combat-start relics. The engine has already started
            // turn 1, the game hasn't: Seal of Gold's turn-start cost is not paid yet.
            let mut want = as_int(get(st, "Gold")).unwrap_or(0);
            if want >= 3 && self.relics().iter().any(|x| flat(x) == "SEALOFGOLD") {
                want -= 3;
            }
            self.check(
                "gold at combat start",
                Value::from(want),
                Value::from(emit_rm::gold(&self.rm)),
            )?;
            self.check_deck(st, "combat start")?;
        }
        // The game numbers a combat's cards right after the opening shuffle, top of the draw pile first
        // (`NetCombatCardDb.StartCombat`); cards made during the fight take the next numbers (number_new_cards).
        let order: Vec<i64> = self
            .rm
            .combat
            .as_ref()
            .and_then(|c| {
                c.combat_log
                    .opening_draw_order
                    .as_deref()
                    .map(|o| o.iter().map(|u| i64::from(u.get())).collect())
            })
            .unwrap_or_default();
        if order.is_empty() {
            return err(
                "RuntimeError",
                "engine has no opening draw order (sts2-rs older than cairn/exact-numbering?)",
            );
        }
        self.num_of.clear();
        self.by_num.clear();
        for (n, sid) in order.iter().enumerate() {
            // {sid: n for n, sid in enumerate(order)}: a repeated sid keeps its last number
            self.num_of.insert(NumKey::Sid(*sid), n);
        }
        self.by_num = vec![NumKey::Vanished(-1); order.len()];
        for (k, n) in &self.num_of {
            self.by_num[*n] = *k;
        }
        self.pile_size = order.len();
        Ok(())
    }

    /// The combat's card piles (`state_to_dict(...)["deck"]`'s lists of card dicts), by pile name.
    pub fn piles(&self) -> R<BTreeMap<String, Vec<Value>>> {
        let sd = self.state_dict()?;
        let mut out = BTreeMap::new();
        if let Some(deck) = get(&sd, "deck").as_object() {
            for (k, v) in deck {
                if let Some(a) = v.as_array() {
                    if a.iter().all(Value::is_object) {
                        out.insert(k.clone(), a.clone());
                    }
                }
            }
        }
        Ok(out)
    }

    /// The `stable_idx` of every card in [`Self::piles`], read off the engine: a card's uid, and the master
    /// deck's synthetic 0..n (`emit::combat_state_to_value` lists it as a pile too). Building the piles' card
    /// dicts (cost and damage previews per card) for this, on every row of a fight, was most of a replay.
    fn pile_sids(&self) -> R<Vec<i64>> {
        let Some(c) = &self.rm.combat else {
            return err(
                "TypeError",
                "argument 'state': 'NoneType' object cannot be converted to 'CombatState'",
            );
        };
        let p = &c.player;
        let mut sids: Vec<i64> = [
            &p.draw[..],
            &p.discard[..],
            &p.hand[..],
            &p.exhaust[..],
            &p.play[..],
        ]
        .into_iter()
        .flatten()
        .map(|u| i64::from(i32::try_from(u.get()).unwrap_or(0)))
        .collect();
        sids.extend((0..c.master_deck.len()).map(|i| i64::from(i32::try_from(i).unwrap_or(0))));
        Ok(sids)
    }

    fn max_sid(&self) -> Option<i64> {
        self.num_of
            .keys()
            .filter_map(|k| {
                if let NumKey::Sid(s) = k {
                    Some(*s)
                } else {
                    None
                }
            })
            .max()
    }

    fn insert_num(&mut self, k: NumKey) {
        if !self.num_of.contains_key(&k) {
            let n = self.num_of.len();
            self.num_of.insert(k, n);
            if self.by_num.len() <= n {
                self.by_num.resize(n + 1, NumKey::Vanished(-1));
            }
            self.by_num[n] = k;
        }
    }

    /// The game's combat card number of every card in a pile now, as [`Self::number_new_cards`] would give
    /// them, without changing the driver: `(number by stable_idx, the next free number)`.
    pub fn card_numbers(&self) -> R<(BTreeMap<i64, usize>, usize)> {
        let mut num_of = self.num_of.clone();
        let mut sids = self.pile_sids()?;
        sids.sort_unstable();
        for sid in sids {
            if !num_of.contains_key(&NumKey::Sid(sid)) {
                let top = num_of
                    .keys()
                    .filter_map(|k| {
                        if let NumKey::Sid(s) = k {
                            Some(*s)
                        } else {
                            None
                        }
                    })
                    .max();
                if let Some(top) = top {
                    for gone in top + 1..sid {
                        let n = num_of.len();
                        num_of.entry(NumKey::Vanished(gone)).or_insert(n);
                    }
                }
                let n = num_of.len();
                num_of.insert(NumKey::Sid(sid), n);
            }
        }
        let next = num_of.len();
        let by_sid = num_of
            .into_iter()
            .filter_map(|(k, n)| {
                if let NumKey::Sid(s) = k {
                    Some((s, n))
                } else {
                    None
                }
            })
            .collect();
        Ok((by_sid, next))
    }

    /// Cards made during the fight get the next numbers, in creation order.
    fn number_new_cards(&mut self) -> R {
        let mut sids = self.pile_sids()?;
        sids.sort_unstable();
        for sid in sids {
            if !self.num_of.contains_key(&NumKey::Sid(sid)) {
                // A card made and gone between two looks (in no pile now) still took a number: keep its place.
                if let Some(top) = self.max_sid() {
                    for gone in top + 1..sid {
                        self.insert_num(NumKey::Vanished(gone));
                    }
                }
                self.insert_num(NumKey::Sid(sid));
            }
        }
        Ok(())
    }

    fn find_card(&self, sid: Option<i64>) -> R<Option<(String, usize, Value)>> {
        let Some(sid) = sid else { return Ok(None) };
        for (pile, cards) in self.piles()? {
            for (i, c) in cards.iter().enumerate() {
                if as_int(get(c, "stable_idx")) == Some(sid) {
                    return Ok(Some((pile, i, c.clone())));
                }
            }
        }
        Ok(None)
    }

    /// (pile, position, card dict) of the card the game numbers n, or None (gone from every pile).
    fn card_numbered(&mut self, n: &Value) -> R<Option<(String, usize, Value)>> {
        self.number_new_cards()?;
        let key = as_int(n)
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| self.by_num.get(n).copied());
        let sid = match key {
            Some(NumKey::Sid(s)) => Some(s),
            _ => None,
        };
        self.find_card(sid)
    }

    /// A Blitz merchant purchase is named only by the shop_purchase row logged after the picks it leads to.
    /// Take it before those.
    fn blitz_pick(&mut self, ri: usize) -> R {
        let row = &self.j.rows[ri];
        if !matches!(t(row), "Choice" | "RewardClaim" | "Aux_shop_purchase")
            || !any_act(&self.actions(), "blitz_choice")
        {
            return Ok(());
        }
        if t(row) == "RewardClaim" && truthy(get(get(row, "fields"), "Skipped")) {
            return Ok(()); // a skip from the room before, logged after the move
        }
        let buy = self
            .rows_window(self.i, self.i + 10)
            .iter()
            .find(|x| {
                t(x) == "Aux_shop_purchase"
                    && py_str(or(get(get(x, "fields"), "Data2"), &json!("")))
                        .starts_with("BlitzMerchant")
            })
            .cloned();
        let Some(buy) = buy else { return Ok(()) };
        if self.consumed.contains(&s_of(&buy)) {
            return Ok(());
        }
        self.consumed.insert(s_of(&buy));
        let d2 = py_str(get(get(&buy, "fields"), "Data2"));
        let kind = d2["BlitzMerchant".len()..].to_string();
        let kind = kind.strip_suffix("Entry").unwrap_or(&kind).to_string();
        // The tape names the entry's class, the engine the game's enum member; one differs.
        let kind = if kind == "RandomCardUpgrades" {
            "RandomUpgrades".to_string()
        } else {
            kind
        };
        let shop = emit_rm::blitz_shop(&self.rm);
        let eng = items(get(or(&shop, &json!({})), "entries")).to_vec();
        let idx = eng.iter().position(|e| {
            get(e, "kind").as_str() == Some(&kind) && get(e, "status").as_str() == Some("Available")
        });
        let Some(idx) = idx else {
            let have: Vec<P> = eng
                .iter()
                .map(|e| P::L(vec![P::from(get(e, "kind")), P::from(get(e, "status"))]))
                .collect();
            return Err(self.diverge("decision", "blitz merchant pick", kind, P::L(have)));
        };
        self.take(json!({"action": "blitz_choice", "idx": idx}))?;
        self.res.decisions += 1;
        Ok(())
    }

    /// `TapeDriver.step(row)`.
    pub fn step(&mut self, ri: usize) -> R {
        if self.phase() == "shop" {
            self.blitz_pick(ri)?;
        }
        if self.phase() == "combat" && !self.num_of.is_empty() {
            self.number_new_cards()?;
        }
        let row = self.j.rows[ri].clone();
        let tt = t(&row).to_string();
        if tt == "Aux_event_option"
            && short_v(get(get(&row, "fields"), "Data")) == "THE_ARCHITECT"
            && self.phase() == "run_over"
        {
            // The act 3 boss won the run in the engine; the Architect's epilogue isn't modelled, so only the
            // run-end state is compared from here.
            self.won = true;
        }
        if self.won && tt != "Boundary_RunEnd" {
            return Ok(());
        }
        self.dispatch(&tt, &row)
    }

    fn dispatch(&mut self, tt: &str, r: &Value) -> R {
        match tt {
            "Boundary_RunStart" => self.on_boundary_run_start(r),
            "Boundary_RoomEnter" => self.on_boundary_room_enter(r),
            "Boundary_CombatStart" => {
                self.fights += 1;
                self.on_boundary_combat_start(r)
            }
            "Boundary_CombatEnd" => self.on_boundary_combat_end(r),
            "Boundary_RoomExit" => self.on_boundary_room_exit(r),
            "Boundary_ActEnter" => self.on_boundary_act_enter(r),
            "Boundary_RunEnd" => self.on_boundary_run_end(r),
            "ConsoleCommand" => self.on_console_command(r),
            "Action_NetMoveToMapCoordAction" => self.on_action_net_move_to_map_coord_action(r),
            "Action_NetPlayCardAction" => self.on_action_net_play_card_action(r),
            "Action_NetEndPlayerTurnAction" => self.on_action_net_end_player_turn_action(r),
            "Action_NetUsePotionAction" => self.on_action_net_use_potion_action(r),
            "Action_NetDiscardPotionGameAction" => self.on_action_net_discard_potion_game_action(r),
            "Choice" => self.on_choice(r),
            "Session" => {
                // A resumed session makes new synchronizers (`RunManager.InitializeShared`): the game counts its
                // choice IDs from 0 again.
                let reserved = self
                    .rm
                    .combat
                    .as_ref()
                    .map_or(0, |c| c.combat_log.choice_ids_reserved);
                self.choice_base = Some((0, reserved, self.fights));
                Ok(())
            }
            "Aux_card_select" => self.on_aux_card_select(r),
            "RewardClaim" => self.on_reward_claim(r),
            "ShopBuy" => self.on_shop_buy(r, false),
            "RestOption" => self.on_rest_option(r),
            "Aux_treasure_relic" => self.on_aux_treasure_relic(r),
            "Aux_event_option" => self.on_aux_event_option(r),
            "Aux_reward_obtained" => self.on_aux_reward_obtained(r),
            // on_Aux_shop_purchase (blitz_pick takes it), on_Aux_crystal_sphere_click / _board (fed to the
            // engine by script_crystal_sphere): nothing to do.
            _ => Ok(()),
        }
    }

    /// A dev console command (record kind 15). Only the ones that change the run matter; [`crate::console`]
    /// applies them, and one it can't model stops the replay by name.
    fn on_console_command(&mut self, r: &Value) -> R {
        let f = get(r, "fields");
        if !truthy(get(f, "ChangesRun")) {
            return Ok(());
        }
        // The game's answer, when the tape has it (spgn-spec E14 part B): a command it refused did nothing. One that threw
        // did the part of its work before the throw, which `console` models as it would without the answer.
        if get(f, "Succeeded").as_bool() == Some(false) {
            return Ok(());
        }
        let command = get(f, "Command").as_str().unwrap_or("");
        let args: Vec<String> = items(get(f, "Args")).iter().map(py_str).collect();
        let seed = get(f, "EncounterSeed").as_u64();
        match crate::console::apply_recorded(self, command, &args, seed)? {
            None => Ok(()),
            Some(why) => Err(self.diverge(
                "unsupported",
                "console command",
                get(f, "Line"),
                format!("not modelled: {why}"),
            )),
        }
    }

    fn on_boundary_combat_end(&mut self, r: &Value) -> R {
        if self.phase() == "combat" {
            let alive: Vec<P> = self
                .enemies()?
                .iter()
                .filter(|e| e.get("is_alive").is_none_or(truthy))
                .map(|e| P::L(vec![P::from(get(e, "id")), P::from(get(e, "hp"))]))
                .collect();
            return Err(self.diverge(
                "phase",
                "combat over",
                "won",
                dict(vec![("engine still in combat, alive", P::L(alive))]),
            ));
        }
        // No RNG check here: the game snapshots before generating the rewards, the engine after.
        self.check_state(r, "combat end")
    }

    fn on_boundary_room_exit(&mut self, r: &Value) -> R {
        if !self.consumed.contains(&s_of(r)) {
            self.check_state(r, "room exit")?;
        }
        Ok(())
    }

    fn on_boundary_act_enter(&mut self, r: &Value) -> R {
        self.check_state(r, "act start")?;
        self.check_rng(r, "act start")
    }

    fn on_boundary_run_end(&mut self, r: &Value) -> R {
        if get(&self.j.header, "result").as_str() == Some("Abandoned") {
            return Ok(()); // an abandoned run is logged at 0 HP; nothing to compare
        }
        if self.phase() == "combat" && py_eq(get(get(r, "state"), "Hp"), &json!(0)) {
            return Ok(()); // died in combat; the engine stops there too
        }
        self.check_state(r, "run end")
    }

    // ── map ───────────────────────────────────────────────────────────
    fn next_room_exit(&self) -> Option<Value> {
        self.rows_window(self.i + 1, self.i + 6)
            .iter()
            .find(|x| t(x) == "Boundary_RoomExit")
            .cloned()
    }

    fn on_action_net_move_to_map_coord_action(&mut self, r: &Value) -> R {
        let col = get(get(get(r, "action"), "destination"), "col").clone();
        if self.phase() == "rewards" {
            // A reward left on the boss's screen keeps the engine there; leaving it takes the engine on to the
            // next act's Ancient (boss_relic).
            self.leave_room()?;
        }
        if self.phase() == "boss_relic" {
            // The move into the next act's Ancient room: the engine is already there. The game saves inside
            // this move (`RunManager.EnterMapCoord` -> `EnterMapPointInternal`), so the hooks see it too.
            let dest = get(get(r, "action"), "destination").clone();
            let enter = self
                .rows_window(self.i + 1, self.i + 12)
                .iter()
                .find(|x| t(x) == "Boundary_RoomEnter")
                .cloned();
            if let Some(enter) = enter {
                self.ancient_move_hook(&dest, &enter)?;
            }
            if let Some(ex) = self.next_room_exit() {
                self.consumed.insert(s_of(&ex));
                self.check_state(&ex, "room exit")?;
            }
            return Ok(());
        }
        self.leave_room()?;
        // The room-exit anchor is logged after the move; compare it before the engine enters the next room.
        if let Some(ex) = self.next_room_exit() {
            self.consumed.insert(s_of(&ex));
            self.check_state(&ex, "room exit")?;
        }
        let moves: Vec<Value> = self
            .actions()
            .into_iter()
            .filter(|a| act_is(a, "move"))
            .collect();
        let want = json!({"action": "move", "col": col});
        if !contains(&moves, &want) {
            return Err(self.diverge("decision", "map move", col, moves));
        }
        self.take(want)?;
        self.res.decisions += 1;
        Ok(())
    }

    /// `replay.Driver.leave_room`: close out a room the tape has no explicit row for leaving.
    pub fn leave_room(&mut self) -> R {
        for _ in 0..6 {
            let p = self.phase();
            let acts = self.actions();
            let has = |n: &str| any_act(&acts, n);
            if has("move") {
                return Ok(());
            }
            if contains(
                &acts,
                &json!({"action": "potion_swap", "discard_slot": null}),
            ) {
                self.resolve_parked_potion()?;
            } else if p == "shop" && has("leave_shop") {
                self.take(json!({"action": "leave_shop"}))?;
            } else if has("skip_relic") {
                self.take(json!({"action": "skip_relic"}))?;
            } else if has("proceed_rewards") {
                self.take(json!({"action": "proceed_rewards"}))?;
            } else if contains(&acts, &json!({"action": "pick_card_reward", "idx": null})) {
                self.take(json!({"action": "pick_card_reward", "idx": null}))?;
            } else {
                return Ok(());
            }
        }
        Ok(())
    }

    /// `replay.Driver.resolve_parked_potion`: a potion offered to a full belt must be settled first. A tape
    /// has no journal swap rows, so this declines it (the look-ahead is kept as in the Python).
    fn resolve_parked_potion(&mut self) -> R {
        let mut found: Option<Value> = None;
        for nxt in self.rows_from(self.i + 1) {
            if matches!(t(nxt), "room" | "combat_start")
                || get(nxt, "decision_type").as_str() == Some("map_node")
            {
                break;
            }
            if t(nxt) == "potion_dropped" && !self.consumed.contains(&s_of(nxt)) {
                found = Some(nxt.clone());
                break;
            }
        }
        if let Some(nxt) = found {
            self.consumed.insert(s_of(&nxt));
            let pots: Vec<String> = self.potions().iter().map(|p| flat(p)).collect();
            let want = flat_v(get(&nxt, "id"));
            let slot = pots.iter().position(|p| *p == want);
            self.rm_take_action(&json!({"action": "potion_swap", "discard_slot": slot}))?;
            return Ok(());
        }
        self.rm_take_action(&json!({"action": "potion_swap", "discard_slot": null}))?;
        self.log("declined parked potion");
        Ok(())
    }

    // ── combat ────────────────────────────────────────────────────────
    /// Engine enemy-list positions in creation order (by creature uid).
    fn enemy_order_by_uid(&self) -> R<Vec<usize>> {
        let sd = self.state_dict()?;
        let enc = items(or(get(&sd, "encounter"), &Value::Null)).to_vec();
        let mut idx: Vec<usize> = (0..enc.len()).collect();
        idx.sort_by_key(|n| {
            as_int(enc[*n].get("uid").unwrap_or(&Value::from(*n))).unwrap_or(*n as i64)
        });
        Ok(idx)
    }

    /// Creature ids rise in spawn order; the player's creature comes first.
    fn enemy_index(&self, target_id: &Value) -> R<Value> {
        if target_id.is_null() {
            return Ok(Value::Null);
        }
        let tid = as_int(target_id).unwrap_or(0);
        let ens = self.enemies()?;
        let alive_at = |i: i64| -> bool {
            i >= 0 && (i as usize) < ens.len() && ens[i as usize].get("is_alive").is_none_or(truthy)
        };
        // The engine's creature uids follow the game's creature ids one up: match on that first.
        let sd = self.state_dict()?;
        let enc = items(or(get(&sd, "encounter"), &Value::Null)).to_vec();
        let by_uid: Vec<usize> = enc
            .iter()
            .enumerate()
            .filter(|(_, e)| py_eq(get(e, "uid"), &Value::from(tid + 1)))
            .map(|(n, _)| n)
            .collect();
        if by_uid.len() == 1 && alive_at(by_uid[0] as i64) {
            return Ok(Value::from(by_uid[0]));
        }
        let allies = items(get(&self.combat()?, "allies")).len() as i64;
        let order = self.enemy_order_by_uid()?;
        let k = tid - 1 - allies;
        let idx = if k >= 0 && (k as usize) < order.len() {
            order[k as usize] as i64
        } else {
            k
        };
        if alive_at(idx) {
            return Ok(Value::from(idx));
        }
        let alive: Vec<usize> = (0..ens.len()).filter(|i| alive_at(*i as i64)).collect();
        Ok(Value::from(if alive.len() == 1 {
            alive[0] as i64
        } else {
            idx
        }))
    }

    fn on_action_net_play_card_action(&mut self, r: &Value) -> R {
        let a = get(r, "action");
        let want = card_key(&short_v(get(a, "modelId"))).0;
        let idx_c = get(get(a, "card"), "CombatCardIndex").clone();
        let hand = self.hand()?;
        let same: Vec<usize> = hand
            .iter()
            .enumerate()
            .filter(|(_, k)| k.0 == want)
            .map(|(i, _)| i)
            .collect();
        if same.is_empty() {
            return Err(self.diverge("state", "hand contains played card", want, keys_p(&hand)));
        }
        let found = self.card_numbered(&idx_c)?;
        let acts = self.actions();
        let legal: Vec<i64> = acts
            .iter()
            .filter(|x| act_is(x, "play_card"))
            .filter_map(|x| as_int(get(x, "hand_idx")))
            .collect();
        let found_i = found
            .as_ref()
            .filter(|f| f.0 == "hand" && same.contains(&f.1))
            .map(|f| f.1);
        let distinct: HashSet<&Key> = same.iter().map(|i| &hand[*i]).collect();
        if found_i.is_none() && same.len() > 1 && distinct.len() > 1 {
            return Err(self.diverge(
                "state",
                format!("card #{} in hand", py_str(&idx_c)),
                want,
                found.map_or(NONE, |f| P::from(f.2)),
            ));
        }
        // A play is queued when it is clicked and checked again when it runs: the game's `PlayCardAction.ExecuteAction`
        // cancels it, changing nothing, when the card can't be played by then (`CanPlay`: Grand Finale's empty draw
        // pile, energy, ...). So a recorded play that no copy in hand can make, in the plain play phase, is that
        // cancel; the checksums that follow catch a play the game did make.
        if !same.iter().any(|i| legal.contains(&(*i as i64)))
            && self.phase() == "combat"
            && contains(&acts, &json!({"action": "end_turn"}))
        {
            self.log(&format!(
                "play of {want} not playable: cancelled when it ran"
            ));
            return Ok(());
        }
        let pref: Vec<usize> = found_i.into_iter().chain(same.iter().copied()).collect();
        let pick_i = pref
            .iter()
            .copied()
            .find(|i| legal.contains(&(*i as i64)))
            .unwrap_or(same[0]);
        let tgt = self.enemy_index(get(a, "targetId"))?;
        let cands: Vec<Value> = self
            .actions()
            .into_iter()
            .filter(|x| act_is(x, "play_card") && as_int(get(x, "hand_idx")) == Some(pick_i as i64))
            .collect();
        let pick = cands
            .iter()
            .find(|x| py_eq(get(x, "target_index"), &tgt))
            .cloned()
            .or_else(|| {
                if cands.len() == 1 {
                    Some(cands[0].clone())
                } else {
                    None
                }
            });
        let Some(pick) = pick else {
            return Err(self.diverge(
                "decision",
                "play_card",
                dict(vec![("card", P::from(want)), ("target", P::from(tgt))]),
                cands,
            ));
        };
        self.take(pick)?;
        self.res.plays += 1;
        self.combat_plays += 1;
        Ok(())
    }

    fn on_action_net_end_player_turn_action(&mut self, _r: &Value) -> R {
        let end = json!({"action": "end_turn"});
        if self.phase() == "combat" && contains(&self.actions(), &end) {
            self.take(end)?;
        }
        // Cards drawn for the next turn get the next combat card numbers, in hand order.
        Ok(())
    }

    /// The game's potion belt keeps fixed slots; the engine's list is compact. Keep a slotted copy in step
    /// with the engine's contents.
    fn sync_belt(&mut self) {
        let eng: Vec<String> = self.potions().iter().map(|p| flat(p)).collect();
        let count = |belt: &[Option<String>], pid: &str| {
            belt.iter().filter(|x| x.as_deref() == Some(pid)).count()
        };
        let mut have_order: Vec<String> = Vec::new();
        for x in self.belt.iter().flatten() {
            if !x.is_empty() && !have_order.contains(x) {
                have_order.push(x.clone());
            }
        }
        for pid in &have_order {
            let have = count(&self.belt, pid);
            let want = eng.iter().filter(|e| *e == pid).count();
            for _ in 0..have.saturating_sub(want) {
                if let Some(i) = self
                    .belt
                    .iter()
                    .rposition(|x| x.as_deref() == Some(pid.as_str()))
                {
                    self.belt[i] = None;
                }
            }
        }
        for pid in &eng {
            let want = eng.iter().filter(|e| *e == pid).count();
            if count(&self.belt, pid) < want {
                match self.belt.iter().position(Option::is_none) {
                    None => self.belt.push(Some(pid.clone())),
                    Some(h) => self.belt[h] = Some(pid.clone()),
                }
            }
        }
    }

    /// A state row lists the game's potions in slot order without the holes: put them in the copy's filled
    /// slots in that order when the copy holds the same potions.
    fn resync_belt(&mut self, recorded: &[String]) {
        self.sync_belt();
        let filled: Vec<usize> = self
            .belt
            .iter()
            .enumerate()
            .filter(|(_, x)| x.as_ref().is_some_and(|s| !s.is_empty()))
            .map(|(i, _)| i)
            .collect();
        let mut a: Vec<String> = recorded.to_vec();
        a.sort();
        let mut b: Vec<String> = filled
            .iter()
            .filter_map(|i| self.belt[*i].clone())
            .collect();
        b.sort();
        if a == b {
            for (i, pid) in filled.iter().zip(recorded) {
                self.belt[*i] = Some(pid.clone());
            }
        }
    }

    fn engine_slot(&mut self, game_slot: &Value) -> R<usize> {
        self.sync_belt();
        let gs = as_int(game_slot).unwrap_or(-1);
        let pid = if gs >= 0 {
            self.belt.get(gs as usize).cloned().flatten()
        } else {
            None
        };
        let eng: Vec<String> = self.potions().iter().map(|p| flat(p)).collect();
        let Some(pid) = pid.filter(|p| eng.contains(p)) else {
            let belt: Vec<P> = self.belt.iter().map(|x| P::from(x.clone())).collect();
            return Err(self.diverge(
                "state",
                "potion in slot",
                game_slot,
                dict(vec![("belt", P::L(belt)), ("engine", strs_p(&eng))]),
            ));
        };
        let nth = self.belt[..gs as usize]
            .iter()
            .filter(|x| x.as_deref() == Some(pid.as_str()))
            .count();
        let at: Vec<usize> = eng
            .iter()
            .enumerate()
            .filter(|(_, x)| **x == pid)
            .map(|(i, _)| i)
            .collect();
        Ok(if nth < at.len() { at[nth] } else { at[0] })
    }

    fn clear_belt_slot(&mut self, game_slot: &Value) -> R {
        let gs = as_int(game_slot).unwrap_or(-1);
        if gs < 0 || gs as usize >= self.belt.len() {
            return err("IndexError", "list assignment index out of range");
        }
        self.belt[gs as usize] = None;
        Ok(())
    }

    fn on_action_net_use_potion_action(&mut self, r: &Value) -> R {
        let a = get(r, "action");
        let game_slot = get(a, "potionIndex").clone();
        let slot = self.engine_slot(&game_slot)?;
        self.clear_belt_slot(&game_slot)?;
        if self.phase() == "combat" {
            let mut tgt = Value::Null;
            let tid = get(a, "targetId");
            if !(tid.is_null() || py_eq(tid, &json!(0))) {
                tgt = self.enemy_index(tid)?;
            }
            let cands: Vec<Value> = self
                .actions()
                .into_iter()
                .filter(|x| {
                    act_is(x, "drink_potion") && as_int(get(x, "potion_slot")) == Some(slot as i64)
                })
                .collect();
            let pick = cands
                .iter()
                .find(|x| py_eq(get(x, "target_index"), &tgt))
                .cloned()
                .or_else(|| {
                    if cands.len() == 1 {
                        Some(cands[0].clone())
                    } else {
                        None
                    }
                });
            let Some(pick) = pick else {
                return Err(self.diverge(
                    "decision",
                    "drink_potion",
                    dict(vec![("slot", P::from(slot)), ("target", P::from(tgt))]),
                    cands,
                ));
            };
            self.take(pick)?;
        } else {
            // The engine offers use_potion_ooc only with ooc_potion_actions on: turn it on for this one use.
            self.rm.run_state.ooc_potion_actions = true;
            let r = (|| -> R {
                let cands: Vec<Value> = self
                    .actions()
                    .into_iter()
                    .filter(|x| {
                        let s = x.get("potion_slot").unwrap_or_else(|| get(x, "slot"));
                        act_is(x, "use_potion_ooc") && as_int(s) == Some(slot as i64)
                    })
                    .collect();
                if cands.is_empty() {
                    let shown: Vec<Value> = self.actions().into_iter().take(10).collect();
                    return Err(self.diverge("decision", "use potion out of combat", slot, shown));
                }
                self.take(cands[0].clone())
            })();
            self.rm.run_state.ooc_potion_actions = false;
            r?;
        }
        self.res.decisions += 1;
        Ok(())
    }

    /// The game's next player choice ID (single player) for the combat state now: the last recorded choice's ID + 1,
    /// plus the IDs the engine counted the game reserving since (`TurnEvents::choice_ids_reserved`; all of this
    /// fight's when the choice was before it). None before the tape's first choice.
    #[must_use]
    pub fn next_choice_id(&self) -> Option<i64> {
        let (base, at, fight) = self.choice_base.as_ref()?;
        let reserved = self
            .rm
            .combat
            .as_ref()
            .map_or(0, |c| c.combat_log.choice_ids_reserved);
        let since = if *fight == self.fights {
            reserved.saturating_sub(*at)
        } else {
            reserved
        };
        Some(base + i64::from(since))
    }

    fn on_choice(&mut self, r: &Value) -> R {
        if let Some(id) = get(r, "choice_id").as_i64() {
            let reserved = self
                .rm
                .combat
                .as_ref()
                .map_or(0, |c| c.combat_log.choice_ids_reserved);
            self.choice_base = Some((id + 1, reserved, self.fights));
        }
        let res = get(r, "result");
        let typ = get(res, "type").as_str().unwrap_or("");
        let idxs = items(get(res, "indexes")).to_vec();
        if typ == "CombatCard" && self.phase() == "combat" {
            let cs: Vec<Value> = items(get(res, "combatCards"))
                .iter()
                .map(|c| get(c, "CombatCardIndex").clone())
                .collect();
            self.combat_choice(&cs)?;
        } else if typ == "DeckCard" {
            let ds: Vec<Value> = items(get(res, "deckCards"))
                .iter()
                .map(|c| get(c, "DeckIndex").clone())
                .collect();
            self.deck_choice(&ds)?;
        } else if typ == "Index"
            && self.phase() == "combat"
            && self.pending_choice().is_some_and(|p| truthy(&p))
        {
            self.combat_index_choice(&idxs)?;
        } else if typ == "Index" && any_act(&self.actions(), "grant_deck_card") {
            self.grant_choice(&idxs)?;
        } else if typ == "Index"
            && matches!(self.phase(), "rewards" | "card_reward")
            && self.card_alternative_pick(&idxs)?
        {
        } else if typ == "Index" && self.phase() == "card_reward" && !self.card_claim_follows() {
            // An event's card pick (Brain Leech's Share Knowledge): the game logs only the index, no claim.
            let idx = idxs.first().cloned().unwrap_or(Value::Null);
            self.take(json!({"action": "pick_card_reward", "idx": idx}))?;
            self.res.decisions += 1;
        }
        // Other Index choices outside combat are card-reward and similar picks; the RewardClaim / Aux rows
        // that follow name what was taken.
        Ok(())
    }

    /// A card reward's index past its cards picks one of its alternatives, which the game lists as Skip, then
    /// Driftwood's reroll, then Pael's Wing's sacrifice (CardRewardAlternative.Generate, CardReward.OnSelect:
    /// index = cards + alternative). Reroll keeps the screen open; the pick from the new cards follows.
    fn card_alternative_pick(&mut self, idxs: &[Value]) -> R<bool> {
        let relics = self.relics();
        let wing = relics.iter().any(|x| flat(x) == "PAELSWING");
        let drift = relics.iter().any(|x| flat(x) == "DRIFTWOOD");
        if idxs.len() != 1 || !(wing || drift) {
            return Ok(false);
        }
        let i = as_int(&idxs[0]).unwrap_or(0);
        let mut alts = vec!["skip"];
        if drift {
            alts.push("reroll_card_reward");
        }
        if wing {
            alts.push("sacrifice_card_reward");
        }
        // The alternative at index i of a reward of n cards; Skip (or a card) leaves it to the claim rows.
        let alt_at = |n: i64| -> Option<&'static str> {
            usize::try_from(i - n)
                .ok()
                .and_then(|k| alts.get(k).copied())
                .filter(|a| *a != "skip")
        };
        if self.phase() == "rewards" {
            // Of several card rewards, the one picked from (when a pick from another follows) doesn't offer
            // the next claimed card.
            let n_of = |e: &Value| items(get(e, "options")).len() as i64;
            let next = self.next_card_claim();
            let offers = |e: &Value, w: &str| {
                items(get(e, "options"))
                    .iter()
                    .any(|o| card_key(&py_str(o)).0 == w)
            };
            let cards: Vec<Value> = self
                .reward_screen_entries()
                .into_iter()
                .filter(|x| get(x, "type").as_str() == Some("card") && alt_at(n_of(x)).is_some())
                .collect();
            let entry = cards
                .iter()
                .find(|e| next.as_deref().is_none_or(|w| !offers(e, w)))
                .or(cards.first())
                .cloned();
            let Some(entry) = entry else { return Ok(false) };
            self.take(json!({"action": "take_reward", "idx": get(&entry, "index")}))?;
        }
        let n = items(&emit_rm::card_reward_options(&self.rm)).len() as i64;
        let skip = i == n && self.phase() == "card_reward" && !self.card_claim_follows();
        if skip {
            // Skip after a reroll, its claim row logged after the move.
            self.take(json!({"action": "pick_card_reward", "idx": null}))?;
            self.res.decisions += 1;
            return Ok(true);
        }
        let Some(alt) = alt_at(n) else {
            return Ok(false);
        };
        let act = json!({"action": alt});
        // The engine offers the reroll only with this host flag on (parity mode leaves it off).
        self.rm.run_state.card_reward_reroll = true;
        let acts = self.actions();
        let r = if contains(&acts, &act) {
            self.take(act)
        } else {
            Err(self.diverge("decision", "card reward alternative", act, acts))
        };
        self.rm.run_state.card_reward_reroll = false;
        r?;
        self.res.decisions += 1;
        Ok(true)
    }

    /// The card of the next card RewardClaim before the player leaves the room.
    fn next_card_claim(&self) -> Option<String> {
        for x in self.rows_from(self.i + 1) {
            if matches!(
                t(x),
                "Action_NetMoveToMapCoordAction"
                    | "Boundary_RoomExit"
                    | "Action_NetVoteForMapCoordAction"
            ) {
                return None;
            }
            let f = get(x, "fields");
            if t(x) == "RewardClaim"
                && get(f, "Type").as_str() == Some("Card")
                && !truthy(get(f, "Skipped"))
            {
                let m = short_v(get(f, "Model"));
                return (!m.is_empty()).then(|| card_key(&m).0);
            }
        }
        None
    }

    /// Whether a card RewardClaim follows before the player leaves the room.
    fn card_claim_follows(&self) -> bool {
        for x in self.rows_from(self.i + 1) {
            if matches!(
                t(x),
                "Action_NetMoveToMapCoordAction"
                    | "Boundary_RoomExit"
                    | "Action_NetVoteForMapCoordAction"
            ) {
                return false;
            }
            if t(x) == "RewardClaim"
                && matches!(
                    get(get(x, "fields"), "Type").as_str(),
                    Some("Card" | "SpecialCard")
                )
            {
                return true;
            }
        }
        false
    }

    fn grant_opts(&self) -> Vec<Key> {
        emit_rm::card_grant_options(&self.rm)
            .into_iter()
            .map(|(i, u)| card_key_up(&i, i64::from(u)))
            .collect()
    }

    /// Pick cards to add from an offered list (Room Full of Cheese): indexes into the offer.
    pub fn grant_choice(&mut self, idxs: &[Value]) -> R {
        let first = self.grant_opts();
        let ix: Vec<i64> = idxs.iter().map(|v| as_int(v).unwrap_or(0)).collect();
        if ix.iter().any(|i| *i >= first.len() as i64) {
            return Err(self.diverge("decision", "card grant pick", idxs.to_vec(), keys_p(&first)));
        }
        let wanted: Vec<Key> = ix
            .iter()
            .map(|i| first[py_index(*i, first.len())].clone())
            .collect();
        for key in wanted {
            let now = self.grant_opts();
            let Some(pos) = now.iter().position(|k| *k == key) else {
                return Err(self.diverge("decision", "card grant pick", key, keys_p(&now)));
            };
            self.take(json!({"action": "grant_deck_card", "idx": pos}))?;
            self.res.decisions += 1;
        }
        if any_act(&self.actions(), "confirm_deck_selection") {
            self.take(json!({"action": "confirm_deck_selection"}))?;
        }
        // An optional grid (Sea Glass: 0 to all) stays open after the picks; the engine closes it with the
        // index one past its options.
        let done = json!({"action": "grant_deck_card", "idx": self.grant_opts().len()});
        if contains(&self.actions(), &done) {
            self.take(done)?;
        }
        Ok(())
    }

    fn offered_of(pc: &Value) -> Vec<Key> {
        items(get(pc, "cards"))
            .iter()
            .map(|c| card_key_up(&py_str(get(c, "id")), i64::from(truthy(get(c, "upgraded")))))
            .collect()
    }

    fn combat_choice(&mut self, idxs: &[Value]) -> R {
        let Some(pc) = self.pending_choice().filter(truthy) else {
            // Taken without a screen in the engine (one candidate); nothing to do.
            return Ok(());
        };
        let offered = Self::offered_of(&pc);
        let piles = self.piles()?;
        let pile_of = |p: &Value| -> Option<String> {
            let s = p.as_str()?;
            Some(
                match s {
                    "hand" => "hand",
                    "discard" => "discard_pile",
                    "draw" => "draw_pile",
                    "exhaust" => "exhaust_pile",
                    other => other,
                }
                .to_string(),
            )
        };
        let mut stable_of: BTreeMap<usize, Value> = BTreeMap::new();
        for (i, c) in items(get(&pc, "cards")).iter().enumerate() {
            let cards = pile_of(get(c, "pile"))
                .and_then(|p| piles.get(&p).cloned())
                .unwrap_or_default();
            if let Some(ci) = as_int(get(c, "index")) {
                if ci >= 0 && (ci as usize) < cards.len() {
                    stable_of.insert(i, get(&cards[ci as usize], "stable_idx").clone());
                }
            }
        }
        let mut picks: Vec<usize> = Vec::new();
        for ci in idxs {
            // One selection names distinct cards: a card already picked can't be another number.
            let found = self.card_numbered(ci)?;
            let k = found.as_ref().map(|f| card_key_v(&f.2));
            let mut free: Vec<usize> = (0..offered.len())
                .filter(|i| {
                    !picks.contains(i)
                        && k.as_ref()
                            .is_none_or(|k| offered[*i] == *k || offered[*i].0 == k.0)
                })
                .collect();
            // The very card first, then the same card and upgrade, then the same card.
            if let Some(f) = &found {
                let sid = get(&f.2, "stable_idx").clone();
                let k = k.clone().unwrap_or_default();
                free.sort_by_key(|i| {
                    (
                        !stable_of.get(i).is_some_and(|s| py_eq(s, &sid)),
                        offered[*i] != k,
                    )
                });
            }
            let distinct: HashSet<&Key> = free.iter().map(|i| &offered[*i]).collect();
            if k.is_none() && distinct.len() > 1 {
                return Err(self.diverge(
                    "unsupported",
                    "combat choice of a card not seen yet (no card number map)",
                    ci,
                    keys_p(&offered),
                ));
            }
            if free.is_empty() {
                return Err(self.diverge(
                    "decision",
                    format!("combat choice ({})", py_str(get(&pc, "kind"))),
                    k.map_or(NONE, P::from),
                    keys_p(&offered),
                ));
            }
            picks.push(free[0]);
        }
        self.resolve_combat_picks(&picks, &offered)
    }

    fn combat_index_choice(&mut self, idxs: &[Value]) -> R {
        let Some(pc) = self.pending_choice() else {
            return err("TypeError", "'NoneType' object is not subscriptable");
        };
        let offered = Self::offered_of(&pc);
        let sel = self
            .rows_window(self.i + 1, self.i + 4)
            .iter()
            .find(|x| t(x) == "Aux_card_select")
            .cloned();
        let mut picks: Vec<usize> = idxs
            .iter()
            .map(|v| as_int(v).unwrap_or(0) as usize)
            .collect();
        if let Some(sel) = sel {
            let f = get(&sel, "fields");
            let mut offer: Vec<String> = offer_ids(f);
            offer.sort();
            let mut eng: Vec<String> = offered.iter().map(|o| o.0.clone()).collect();
            eng.sort();
            self.check("combat card offer", strs_p(&offer), strs_p(&eng))?;
            let want = card_key(&short_v(get(f, "Data"))).0;
            let dflt = idxs.first().map_or(0, |v| as_int(v).unwrap_or(0) as usize);
            picks = vec![offered.iter().position(|o| o.0 == want).unwrap_or(dflt)];
        }
        self.resolve_combat_picks(&picks, &offered)
    }

    fn resolve_combat_picks(&mut self, picks: &[usize], _offered: &[Key]) -> R {
        let take_first =
            json!({"action": "combat_resolve_choice_take_first", "count": picks.len()});
        let pc = self.pending_choice();
        let max_select = pc
            .as_ref()
            .map(|p| as_int(or(get(p, "max_select"), &json!(1))).unwrap_or(1));
        let mut sorted = picks.to_vec();
        sorted.sort_unstable();
        if !picks.is_empty()
            && pc.as_ref().is_some_and(truthy)
            && max_select.unwrap_or(1) > 1
            && (picks.len() as i64)
                < as_int(get(pc.as_ref().unwrap_or(&Value::Null), "max_select")).unwrap_or(0)
        {
            // A pick of any number (Gambling Chip's discard): send the whole selection.
            self.rm_take_action(
                &json!({"action": "combat_resolve_choice_selection", "selection": picks}),
            )?;
        } else if picks.len() == 1 {
            self.take(json!({"action": "combat_resolve_choice", "option": picks[0]}))?;
        } else if !picks.is_empty()
            && sorted == (0..picks.len()).collect::<Vec<_>>()
            && contains(&self.actions(), &take_first)
        {
            self.take(take_first)?;
        } else if picks.is_empty() {
            let skip = self.actions().into_iter().find(|a| {
                get(a, "action")
                    .as_str()
                    .unwrap_or("")
                    .starts_with("combat_resolve_choice")
                    && get(a, "option").is_null()
            });
            if let Some(skip) = skip.filter(truthy) {
                self.take(skip)?;
            }
        } else {
            // An explicit multi-pick; the engine takes it outside the legal-action list.
            self.rm_take_action(
                &json!({"action": "combat_resolve_choice_selection", "selection": picks}),
            )?;
        }
        self.res.decisions += 1;
        Ok(())
    }

    fn on_aux_card_select(&mut self, r: &Value) -> R {
        let f = get(r, "fields");
        self.last_select = get(f, "Data").clone();
        if self.phase() == "card_reward" {
            // A card choice outside the reward screen (Hefty Tablet): the offer and the pick.
            let ids: Vec<String> = emit_rm::card_reward_option_ids(&self.rm)
                .iter()
                .map(|i| card_key(i).0)
                .collect();
            let mut offer = offer_ids(f);
            offer.sort();
            let mut sids = ids.clone();
            sids.sort();
            self.check("card choice offer", strs_p(&offer), strs_p(&sids))?;
            let want = if truthy(get(f, "Data")) {
                Some(card_key(&short_v(get(f, "Data"))).0)
            } else {
                None
            };
            let idx = want.and_then(|w| ids.iter().position(|i| *i == w));
            self.take(json!({"action": "pick_card_reward", "idx": idx}))?;
            self.res.decisions += 1;
        }
        Ok(())
    }

    // ── deck screens ─────────────────────────────────────────────────
    fn any_deck_verb(&self) -> bool {
        let acts = self.actions();
        acts.iter()
            .any(|a| DECK_VERBS.contains(&get(a, "action").as_str().unwrap_or("")))
    }

    fn deck_choice(&mut self, deck_idxs: &[Value]) -> R {
        if self.phase() == "shop" {
            if deck_idxs.is_empty() && !self.any_deck_verb() {
                return Ok(()); // the card-removal screen opened and cancelled: nothing changes
            }
            // The shop's card-removal pick: its ShopBuy row (next) carries the same deck indexes.
            let nxt = self
                .rows_window(self.i + 1, self.i + 4)
                .iter()
                .find(|x| t(x) == "ShopBuy")
                .cloned();
            if let Some(nxt) = nxt {
                let kind = get(get(&nxt, "fields"), "EntryKind")
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if kind == "CardRemoval" {
                    return Ok(());
                }
                if kind == "Relic" && !self.consumed.contains(&s_of(&nxt)) && !self.any_deck_verb()
                {
                    // A relic that picks deck cards when obtained (Dolly's Mirror, Kifuda, Punch Dagger): the pick
                    // is logged before the purchase. Buy it first; its pick screen then takes these indexes.
                    self.consumed.insert(s_of(&nxt));
                    self.on_shop_buy(&nxt, true)?;
                }
            }
        }
        let mut smithed = false;
        if self.phase() == "rest_site" {
            // Smith's pick is recorded before its RestOption row.
            let nxt = self
                .rows_window(self.i + 1, self.i + 8)
                .iter()
                .find(|x| t(x) == "RestOption")
                .cloned();
            if let Some(nxt) = nxt {
                let opt = py_str(get(get(&nxt, "fields"), "Option")).to_uppercase();
                smithed = opt == "SMITH";
                self.consumed.insert(s_of(&nxt));
                self.choose_rest(&opt)?;
                self.res.decisions += 1;
            }
        }
        let acts = self.actions();
        let verb = DECK_VERBS.iter().copied().find(|v| any_act(&acts, v));
        let di: Vec<i64> = deck_idxs.iter().map(|v| as_int(v).unwrap_or(0)).collect();
        if verb.is_none() && smithed && di.len() == 1 {
            // Smith with one upgradable card: the engine upgrades it without a pick; the game logs the pick.
            let deck = emit_rm::master_deck_detailed(&self.rm);
            if di[0] >= deck.len() as i64 || !deck[di[0] as usize].1 {
                let not_up: Vec<String> = deck
                    .iter()
                    .filter(|(_, u)| !u)
                    .map(|(c, _)| c.clone())
                    .collect();
                return Err(self.diverge(
                    "decision",
                    "smith pick",
                    deck_idxs.to_vec(),
                    strs_p(&not_up),
                ));
            }
            return Ok(());
        }
        if verb.is_none()
            && any_act(&acts, "grant_deck_card")
            && emit_rm::card_grant_options(&self.rm) == emit_rm::master_deck_detailed(&self.rm)
        {
            // A copy of a deck card (Dolly's Mirror): the engine offers the deck, in deck order, as a card grant.
            return self.grant_choice(deck_idxs);
        }
        let Some(verb) = verb else {
            return Err(self.diverge(
                "decision",
                "deck card pick",
                deck_idxs.to_vec(),
                self.phase(),
            ));
        };
        // The game's indexes all count in the deck as it was before the pick. A removal's idx counts the cards
        // not picked yet, so a later idx drops by the earlier picks below it (Zen Weaver's two).
        let mut taken: Vec<i64> = Vec::new();
        for d in di {
            let mut idx = self.deck_select_index(verb, d)? as i64;
            if verb == "remove_deck_card" {
                taken.push(idx);
                idx -= taken[..taken.len() - 1]
                    .iter()
                    .filter(|t| **t < idx)
                    .count() as i64;
            }
            self.take(json!({"action": verb, "idx": idx}))?;
            self.res.decisions += 1;
        }
        if any_act(&self.actions(), "confirm_deck_selection") {
            self.take(json!({"action": "confirm_deck_selection"}))?;
        }
        Ok(())
    }

    /// The option index of deck card deck_idx, for an option list that is the deck filtered in deck order.
    /// Falls back to the first option with the card's key when the alignment doesn't reach it.
    pub fn aligned_option(
        deck: &[Key],
        opts: &[Key],
        deck_idx: usize,
        fits: impl Fn(&Key, &Key) -> bool,
    ) -> R<usize> {
        let mut j = 0;
        for (i, d) in deck.iter().enumerate() {
            if j < opts.len() && fits(d, &opts[j]) {
                if i == deck_idx {
                    return Ok(j);
                }
                j += 1;
            }
        }
        let want = &deck[deck_idx];
        if let Some(k) = opts.iter().position(|o| o == want) {
            return Ok(k);
        }
        match opts.iter().position(|o| o.0 == want.0) {
            Some(k) => Ok(k),
            None => err("StopIteration", ""),
        }
    }

    /// Map a master-deck index to the idx the engine's deck-pick action counts in.
    pub fn deck_select_index(&mut self, verb: &str, deck_idx: i64) -> R<usize> {
        let deck = self.master_deck_keys();
        let at = |i: i64| -> R<Key> {
            usize::try_from(i)
                .ok()
                .and_then(|i| deck.get(i).cloned())
                .map_or_else(|| err("IndexError", "list index out of range"), Ok)
        };
        if verb == "remove_deck_card" {
            let opts: Vec<Key> = emit_rm::card_removal_options(&self.rm)
                .into_iter()
                .map(|(i, u)| card_key_up(&i, i64::from(u)))
                .collect();
            let want = at(deck_idx)?;
            if !opts.contains(&want) {
                return Err(self.diverge("decision", verb, want, keys_p(&opts)));
            }
            return Self::aligned_option(&deck, &opts, deck_idx as usize, |d, o| d == o);
        }
        if verb == "smith_card" {
            let opts: Vec<Key> = emit_rm::smith_options(&self.rm)
                .iter()
                .map(|o| card_key(o))
                .collect();
            let want = at(deck_idx)?;
            if !opts.contains(&want) {
                return Err(self.diverge("decision", verb, want, keys_p(&opts)));
            }
            return Self::aligned_option(&deck, &opts, deck_idx as usize, |d, o| {
                d.0 == o.0 && d.1 == 0
            });
        }
        let picked: HashSet<usize> = self.picked_deck_indices().into_iter().collect();
        let all = match verb {
            "enchant_deck_card" => self.rm.enchant_eligible_deck_indices(),
            "upgrade_deck_card" => emit_rm::upgrade_select_deck_indices(&self.rm),
            "transform_deck_card" => self.rm.transform_eligible_deck_indices(),
            other => return err("KeyError", format!("'{other}'")),
        };
        let lst: Vec<usize> = all.into_iter().filter(|i| !picked.contains(i)).collect();
        if let Some(p) = usize::try_from(deck_idx)
            .ok()
            .and_then(|d| lst.iter().position(|i| *i == d))
        {
            return Ok(p);
        }
        let rec = if deck_idx >= 0 && (deck_idx as usize) < deck.len() {
            P::from(&deck[deck_idx as usize])
        } else {
            P::from(deck_idx)
        };
        let offered: Vec<Key> = lst.iter().filter_map(|i| deck.get(*i).cloned()).collect();
        Err(self.diverge("decision", verb, rec, keys_p(&offered)))
    }

    // ── rewards ──────────────────────────────────────────────────────
    /// A claim the game refused (a potion to a full belt): the game refuses a claim exactly when the belt is full.
    fn failed_claim(&self) -> bool {
        let held = self.potions().iter().filter(|p| !p.is_empty()).count() as i32;
        held >= self.rm.run_state.max_potion_slots
    }

    fn next_potion_claim(&self) -> Option<Value> {
        self.rows_window(self.i + 1, self.i + 4)
            .iter()
            .find(|x| {
                t(x) == "RewardClaim" && get(get(x, "fields"), "Type").as_str() == Some("Potion")
            })
            .cloned()
    }

    fn on_action_net_discard_potion_game_action(&mut self, r: &Value) -> R {
        if self.next_potion_claim().is_some() {
            self.rest_before_rewards()?; // making room for Tiny Mailbox's potions, logged before the heal
        }
        let game_slot = get(get(r, "action"), "potionSlotIndex").clone();
        let slot = self.engine_slot(&game_slot)?;
        self.clear_belt_slot(&game_slot)?; // the game names the slot; sync_belt can't tell copies apart
        let act = json!({"action": "discard_potion", "potion_slot": slot});
        if self.parked_potion() {
            // The engine already holds the new potion back (a Blitz merchant's potions): swap this one out.
            if let Some(nxt) = self.next_potion_claim() {
                self.consumed.insert(s_of(&nxt));
            }
            let swap = json!({"action": "potion_swap", "discard_slot": slot});
            let acts = self.actions();
            if !contains(&acts, &swap) {
                return Err(self.diverge("decision", "potion swap", swap, acts));
            }
            self.rm_take_action(&swap)?;
            self.res.decisions += 1;
            return Ok(());
        }
        if self.phase() == "rewards" {
            // Discarding to make room for a reward: in the engine that is taking the reward onto the full belt,
            // then swapping this potion out.
            if let Some(nxt) = self.next_potion_claim() {
                let want = flat(&short_v(get(get(&nxt, "fields"), "Model")));
                let entries = self.reward_screen_entries();
                let e = entries
                    .iter()
                    .find(|x| {
                        get(x, "type").as_str() == Some("potion") && flat_v(get(x, "id")) == want
                    })
                    .cloned();
                let Some(e) = e else {
                    return Err(self.diverge("decision", "Potion reward on screen", want, entries));
                };
                self.consumed.insert(s_of(&nxt));
                self.rm_take_action(&json!({"action": "take_reward", "idx": get(&e, "index")}))?;
                let swap = json!({"action": "potion_swap", "discard_slot": slot});
                let acts = self.actions();
                if !contains(&acts, &swap) {
                    return Err(self.diverge("decision", "potion swap", swap, acts));
                }
                self.rm_take_action(&swap)?;
                self.res.decisions += 1;
                return Ok(());
            }
        }
        // The engine doesn't list discard_potion among the legal actions, but takes it.
        let before = self.potions().len();
        self.rm.run_state.ooc_potion_actions = true; // discard_potion is offered (and taken) only with this on
        let r = self.rm_take_action(&act);
        self.rm.run_state.ooc_potion_actions = false;
        match r {
            Ok(_) => {}
            Err(Stop::Error(_, msg)) => {
                return Err(self.diverge("decision", "discard potion", act, msg))
            }
            Err(e) => return Err(e),
        }
        if self.potions().len() + 1 != before {
            return Err(self.diverge("decision", "discard potion", act, strs_p(&self.potions())));
        }
        self.res.decisions += 1;
        Ok(())
    }

    /// Tiny Mailbox: a rest-site heal's potion rewards (and a discard making room for them) are logged before
    /// the RestOption row. At a rest site, take the room's RestOption first; its heal opens the rewards.
    fn rest_before_rewards(&mut self) -> R {
        if self.phase() != "rest_site" {
            return Ok(());
        }
        let nxt = self
            .rows_from(self.i + 1)
            .iter()
            .take_while(|x| {
                !matches!(
                    t(x),
                    "Action_NetMoveToMapCoordAction"
                        | "Boundary_RoomExit"
                        | "Action_NetVoteForMapCoordAction"
                )
            })
            .find(|x| t(x) == "RestOption")
            .cloned();
        if let Some(nxt) = nxt {
            if !self.consumed.contains(&s_of(&nxt)) {
                self.consumed.insert(s_of(&nxt));
                self.take_rest_option(&nxt)?;
            }
        }
        Ok(())
    }

    fn on_reward_claim(&mut self, r: &Value) -> R {
        let f = get(r, "fields");
        let typ = get(f, "Type").as_str().unwrap_or("").to_string();
        let model = get(f, "Model").clone();
        let skipped = truthy(get(f, "Skipped"));
        if self.consumed.contains(&s_of(r)) {
            return Ok(());
        }
        self.rest_before_rewards()?;
        if self.phase() == "shop" && !skipped {
            // A relic whose pickup offers rewards (Cauldron's potions): the claims are logged before the purchase.
            let nxt = self
                .rows_window(self.i + 1, self.i + 12)
                .iter()
                .find(|x| t(x) == "ShopBuy")
                .cloned();
            if let Some(nxt) = nxt {
                if get(get(&nxt, "fields"), "EntryKind").as_str() == Some("Relic")
                    && !self.consumed.contains(&s_of(&nxt))
                {
                    self.consumed.insert(s_of(&nxt));
                    self.on_shop_buy(&nxt, true)?;
                }
            }
        }
        if typ == "Potion" && !skipped && self.failed_claim() {
            return Ok(());
        }
        if skipped && !matches!(self.phase(), "rewards" | "card_reward") {
            return Ok(()); // a skip logged after the room was left; leaving already skipped it
        }
        if self.phase() == "card_reward" && typ != "Card" {
            self.take(json!({"action": "pick_card_reward", "idx": null}))?;
        }
        if self.phase() != "rewards" && typ != "Card" {
            if typ == "Relic" && any_act(&self.actions(), "pick_relic_reward") {
                self.take(
                    json!({"action": if skipped { "skip_relic" } else { "pick_relic_reward" }}),
                )?;
            }
            return Ok(());
        }
        let entries = if self.phase() == "rewards" {
            self.reward_screen_entries()
        } else {
            Vec::new()
        };
        let kind: &[&str] = match typ.as_str() {
            "Gold" => &["gold"],
            "Potion" => &["potion"],
            "Relic" => &["relic", "chest_relic"],
            "Card" => &["card"],
            "SpecialCard" => &["special_card"],
            _ => &[],
        };
        let model_short = short_v(&model);
        if typ == "Card" {
            let want = card_key_up(&model_short, i64::from(truthy(get(f, "Upgraded"))));
            if self.phase() == "rewards" {
                let mut e = entries
                    .iter()
                    .find(|x| {
                        get(x, "type").as_str() == Some("card")
                            && items(get(x, "options"))
                                .iter()
                                .any(|o| card_key(&py_str(o)).0 == want.0)
                    })
                    .cloned();
                if e.is_none() {
                    e = entries
                        .iter()
                        .find(|x| get(x, "type").as_str() == Some("card"))
                        .cloned();
                }
                if e.is_none() && skipped {
                    return Ok(()); // a skip logged after the move; the next room's screen is already open
                }
                let Some(e) = e else {
                    return Err(self.diverge("decision", "card reward on screen", want, entries));
                };
                self.take(json!({"action": "take_reward", "idx": get(&e, "index")}))?;
            }
            let ids: Vec<String> = emit_rm::card_reward_option_ids(&self.rm)
                .iter()
                .map(|i| card_key(i).0)
                .collect();
            if skipped || model.is_null() {
                self.take(json!({"action": "pick_card_reward", "idx": null}))?;
            } else {
                let Some(p) = ids.iter().position(|i| *i == want.0) else {
                    return Err(self.diverge("decision", "card reward pick", want.0, strs_p(&ids)));
                };
                self.take(json!({"action": "pick_card_reward", "idx": p}))?;
            }
            self.res.decisions += 1;
            return Ok(());
        }
        // A card's engine id may carry a Card suffix the game's id lacks (ArcheryCard / ARCHERY).
        let same = |eid: &Value, x_type: &str| -> bool {
            if flat_v(eid) == flat(&model_short) {
                return true;
            }
            x_type.contains("card") && card_key(&py_str(eid)).0 == card_key(&model_short).0
        };
        let cands: Vec<Value> = entries
            .iter()
            .filter(|x| {
                let x_type = get(x, "type").as_str().unwrap_or("");
                kind.contains(&x_type)
                    && (model.is_null() || get(x, "id").is_null() || same(get(x, "id"), x_type))
            })
            .cloned()
            .collect();
        if cands.is_empty() {
            if skipped {
                return Ok(());
            }
            let sphere = py_eq(&self.sphere_floor, get(r, "floor")) && !self.sphere_floor.is_null();
            if (typ == "Gold" || typ == "Potion") && sphere {
                return Ok(()); // the engine's Crystal Sphere grants these itself; room exit checks gold and potions
            }
            if typ == "Relic" && sphere {
                // The engine's Crystal Sphere obtains its relic itself (crystal_sphere.rs, SphereReward::Relic).
                let held = self.held_relics();
                let want = flat(&model_short);
                let eng = if held.contains(&want) {
                    P::from(want.clone())
                } else {
                    strs_p(&held[held.len().saturating_sub(1)..])
                };
                self.check("crystal sphere relic", want, eng)?;
                self.res.decisions += 1;
                return Ok(());
            }
            let rec = if model_short.is_empty() {
                P::from(get(f, "Gold"))
            } else {
                P::from(model_short.clone())
            };
            return Err(self.diverge("decision", format!("{typ} reward on screen"), rec, entries));
        }
        if skipped {
            return Ok(()); // left on the screen; proceed_rewards drops it
        }
        if typ == "Gold" {
            self.check("gold reward", get(f, "Gold"), get(&cands[0], "amount"))?;
        }
        self.take(json!({"action": "take_reward", "idx": get(&cands[0], "index")}))?;
        if self.parked_potion() {
            self.resolve_parked_potion_tape()?;
        }
        self.res.decisions += 1;
        Ok(())
    }

    /// The tape has no drop record for a full belt: decline the new potion.
    fn resolve_parked_potion_tape(&mut self) -> R {
        self.rm_take_action(&json!({"action": "potion_swap", "discard_slot": null}))?;
        Ok(())
    }

    // ── shop, rest, treasure, events ─────────────────────────────────
    fn on_shop_buy(&mut self, r: &Value, buying_for_pick: bool) -> R {
        if self.consumed.contains(&s_of(r)) && !buying_for_pick {
            return Ok(());
        }
        let f = get(r, "fields");
        let kind = get(f, "EntryKind").as_str().unwrap_or("").to_string();
        let parasol = self.relics().iter().any(|x| {
            let last = x.rsplit('.').next().unwrap_or("");
            last == "LORDS_PARASOL" || last == "LordsParasol"
        });
        if parasol && kind != "CardRemoval" && py_eq(get(f, "Price"), &json!(0)) {
            return Ok(()); // Lord's Parasol bought the whole stock on entering; the engine did that on entry too
        }
        if kind == "CardRemoval" {
            let dis: Vec<i64> = items(get(f, "DeckIndices"))
                .iter()
                .map(|v| as_int(v).unwrap_or(0))
                .collect();
            if any_act(&self.actions(), "remove_deck_card") {
                // A removal already paid for (Lord's Parasol buys it with the stock): the engine waits on the pick.
                for di in dis {
                    let idx = self.deck_select_index("remove_deck_card", di)?;
                    self.take(json!({"action": "remove_deck_card", "idx": idx}))?;
                }
                if any_act(&self.actions(), "confirm_deck_selection") {
                    self.take(json!({"action": "confirm_deck_selection"}))?;
                }
            } else {
                for di in dis {
                    self.take(json!({"action": "shop_remove_card", "deck_idx": di}))?;
                }
            }
            self.res.decisions += 1;
            return Ok(());
        }
        let k = if kind.contains("Card") {
            "card".to_string()
        } else {
            kind.to_lowercase()
        };
        self.on_buy(&k, &short_v(get(f, "Model")))
    }

    /// `replay.Driver.on_buy`.
    fn on_buy(&mut self, kind: &str, id: &str) -> R {
        if kind == "blitz" {
            return Ok(());
        }
        let inv = emit_rm::shop_inventory(&self.rm);
        let rows = items(or(get(&inv, &format!("{kind}s")), get(&inv, kind))).to_vec();
        let ids: Vec<String> = rows
            .iter()
            .map(|e| {
                if kind == "card" {
                    card_key(&py_str(get(e, "id"))).0
                } else {
                    flat_v(get(e, "id"))
                }
            })
            .collect();
        let want = if kind == "card" {
            card_key(id).0
        } else {
            flat(id)
        };
        let Some(p) = ids.iter().position(|i| *i == want) else {
            return Err(self.diverge("decision", format!("shop {kind}"), want, strs_p(&ids)));
        };
        self.take(json!({"action": format!("shop_buy_{kind}"), "idx": p}))?;
        self.res.decisions += 1;
        Ok(())
    }

    fn on_rest_option(&mut self, r: &Value) -> R {
        if self.consumed.contains(&s_of(r)) {
            return Ok(());
        }
        self.take_rest_option(r)
    }

    fn take_rest_option(&mut self, r: &Value) -> R {
        let f = get(r, "fields");
        self.choose_rest(&py_str(get(f, "Option")).to_uppercase())?;
        if truthy(get(f, "DeckIndices")) && self.any_deck_verb() {
            self.deck_choice(items(get(f, "DeckIndices")))?;
        }
        self.res.decisions += 1;
        Ok(())
    }

    /// `replay.Driver.choose_rest`.
    pub fn choose_rest(&mut self, want: &str) -> R {
        let opts: Vec<String> = emit_rm::rest_site_options(&self.rm)
            .into_iter()
            .map(|(o, _)| o)
            .collect();
        let Some(idx) = opts.iter().position(|o| o.to_uppercase() == want) else {
            return Err(self.diverge("decision", "rest option", want, strs_p(&opts)));
        };
        self.take(json!({"action": "rest_option", "idx": idx}))
    }

    fn on_aux_treasure_relic(&mut self, r: &Value) -> R {
        let relic = flat(&short_v(get(get(r, "fields"), "Data")));
        if any_act(&self.actions(), "take_chest_relic") {
            let chest = items(&emit_rm::blitz_chest(&self.rm)).to_vec();
            let ids: Vec<String> = chest.iter().map(|c| flat_v(get(c, "id"))).collect();
            let Some(p) = ids.iter().position(|i| *i == relic) else {
                return Err(self.diverge("decision", "blitz chest relic", relic, strs_p(&ids)));
            };
            return self
                .take(json!({"action": "take_chest_relic", "idx": get(&chest[p], "index")}));
        }
        if any_act(&self.actions(), "collect_treasure") {
            self.take(json!({"action": "collect_treasure"}))?;
        }
        if self.phase() == "rewards" {
            let e = self.reward_screen_entries().into_iter().find(|x| {
                matches!(get(x, "type").as_str(), Some("relic" | "chest_relic"))
                    && flat_v(get(x, "id")) == relic
            });
            if let Some(e) = e.filter(truthy) {
                self.take(json!({"action": "take_reward", "idx": get(&e, "index")}))?;
            }
        }
        let held = self.held_relics();
        let eng = if held.contains(&relic) {
            P::from(relic.clone())
        } else {
            strs_p(&held[held.len().saturating_sub(1)..])
        };
        self.check("treasure relic", relic, eng)
    }

    /// The engine plays the sphere inside the paying option, with its own policy unless told the cells. Hand it
    /// the player's clicks, logged right after this row.
    fn script_crystal_sphere(&mut self) -> R {
        let mut clicks: Vec<(bool, i32, i32)> = Vec::new();
        for x in self.rows_window(self.i + 1, self.i + 40) {
            let tt = t(x);
            if tt == "Aux_crystal_sphere_click" {
                let fields = get(x, "fields");
                let data = py_str(get(fields, "Data"));
                let parts: Vec<&str> = data.split(',').collect();
                if parts.len() != 2 {
                    return err(
                        "ValueError",
                        format!("too many values to unpack (crystal sphere click {data:?})"),
                    );
                }
                let p = |s: &str| s.trim().parse::<i32>();
                let (Ok(cx), Ok(cy)) = (p(parts[0]), p(parts[1])) else {
                    return err("ValueError", format!("invalid literal for int(): {data:?}"));
                };
                let tool = py_str(or(get(fields, "Data2"), &json!("Big")));
                clicks.push((tool.eq_ignore_ascii_case("big"), cx, cy));
            } else if tt == "Aux_event_option" || tt.starts_with("Boundary_") {
                break;
            }
        }
        if !clicks.is_empty() {
            self.rm.run_state.crystal_sphere_clicks = clicks;
        }
        self.sphere_floor = get(&self.j.rows[self.i.min(self.j.rows.len() - 1)], "floor").clone();
        Ok(())
    }

    /// `ensure_event`: materialize the room's event if the engine has not picked it yet.
    pub fn ensure_event(&mut self) {
        if self.phase() == "event" && self.current_event_name().is_none_or(|n| n.is_empty()) {
            self.materialize_event();
        }
    }

    /// `on_Aux_event_option`.
    pub fn on_aux_event_option(&mut self, r: &Value) -> R {
        let f = get(r, "fields");
        let d2 = py_str(or(get(f, "Data2"), &json!("")));
        let (key, extra) = d2
            .split_once('|')
            .map_or((d2.clone(), String::new()), |(a, b)| {
                (a.to_string(), b.to_string())
            });
        let event = short_v(get(f, "Data"));
        let tail = key.rsplit(".options.").next().unwrap_or("").to_uppercase();
        if self.phase() == "boss_relic" {
            let opts: Vec<String> = emit_rm::boss_relic_options(&self.rm)
                .iter()
                .map(|o| flat(o))
                .collect();
            let Some(p) = opts.iter().position(|o| *o == flat(&tail)) else {
                return Err(self.diverge(
                    "decision",
                    format!("ancient relic ({event})"),
                    tail,
                    strs_p(&opts),
                ));
            };
            self.take(json!({"action": "pick_boss_relic", "idx": p}))?;
            self.res.decisions += 1;
            return Ok(());
        }
        if self.phase() != "event" {
            return Err(self.diverge(
                "phase",
                format!("event option ({event})"),
                tail,
                self.phase(),
            ));
        }
        self.ensure_event();
        let infos = self.event_option_infos();
        let matches = |i: &Value| -> bool {
            let k = py_str(or(get(i, "loc_key"), &json!("")));
            (!k.is_empty() && (k == key || k.to_uppercase().ends_with(&format!(".{tail}"))))
                || flat_v(get(i, "label")) == flat(&tail)
                || (!extra.is_empty() && flat_v(get(i, "label")) == flat(&short(&extra)))
        };
        let mut hits: Vec<usize> = infos
            .iter()
            .enumerate()
            .filter(|(_, i)| matches(i))
            .map(|(n, _)| n)
            .collect();
        if hits.is_empty() {
            // A repeated option whose key counts up per page (Slippery Bridge's HOLD_ON_0, ..., HOLD_ON_LOOP):
            // the engine may keep the first page's key. Match on the key without its count.
            let st = stem(&tail);
            hits = infos
                .iter()
                .enumerate()
                .filter(|(_, i)| {
                    let k = py_str(or(get(i, "loc_key"), &json!(""))).to_uppercase();
                    let k = k.rsplit(".OPTIONS.").next().unwrap_or("").to_string();
                    stem(&k) == st && st != tail
                })
                .map(|(n, _)| n)
                .collect();
        }
        // Several options can share a key (The Future of Potions has one per potion): the game's index decides.
        let oi = get(f, "OptionIndex");
        let oi_n = as_int(oi);
        let mut idx: Option<i64> =
            if hits.len() > 1 && oi_n.is_some_and(|o| hits.iter().any(|h| *h as i64 == o)) {
                oi_n
            } else {
                hits.first().map(|h| *h as i64)
            };
        if idx.is_none()
            && !oi.is_null()
            && oi_n.is_some_and(|o| (infos.len() as i64) > o)
            && !infos.iter().any(|i| truthy(get(i, "loc_key")))
        {
            idx = oi_n; // the engine gives this event no keys; fall back to the game's index
        }
        let Some(idx) = idx else {
            let shown: Vec<Value> = infos
                .iter()
                .map(|i| or(get(i, "loc_key"), get(i, "label")).clone())
                .collect();
            return Err(self.diverge("decision", format!("event option ({event})"), key, shown));
        };
        if event == "CRYSTAL_SPHERE" {
            self.script_crystal_sphere()?;
        }
        self.take(json!({"action": "event_choice", "idx": idx}))?;
        self.res.decisions += 1;
        // A relic an option grants (Neow, Ranwid, the Doll Room) waits on the engine's reward screen; the game
        // grants it outright, so the tape logs no claim for it.
        if self.phase() == "rewards" {
            let mut claims: HashSet<String> = HashSet::new();
            for x in self.rows_from(self.i + 1) {
                if matches!(t(x), "Action_NetMoveToMapCoordAction" | "Boundary_RoomExit") {
                    break;
                }
                if t(x) == "RewardClaim" && get(get(x, "fields"), "Type").as_str() == Some("Relic")
                {
                    claims.insert(flat(&short_v(get(get(x, "fields"), "Model"))));
                }
            }
            for e in self.reward_screen_entries() {
                let et = get(&e, "type").as_str().unwrap_or("");
                if matches!(et, "relic" | "chest_relic") && !claims.contains(&flat_v(get(&e, "id")))
                {
                    let now = self.reward_screen_entries().into_iter().find(|x| {
                        py_eq(get(x, "type"), get(&e, "type")) && py_eq(get(x, "id"), get(&e, "id"))
                    });
                    if let Some(now) = now.filter(truthy) {
                        self.take(json!({"action": "take_reward", "idx": get(&now, "index")}))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn on_aux_reward_obtained(&mut self, r: &Value) -> R {
        let f = get(r, "fields");
        if get(f, "Data2").as_str() == Some("relic") {
            let held = self.held_relics();
            let want = flat(&short_v(get(f, "Data")));
            if !held.contains(&want) && self.phase() == "rewards" {
                let e = self.reward_screen_entries().into_iter().find(|x| {
                    matches!(get(x, "type").as_str(), Some("relic" | "chest_relic"))
                        && flat_v(get(x, "id")) == want
                });
                if let Some(e) = e.filter(truthy) {
                    self.take(json!({"action": "take_reward", "idx": get(&e, "index")}))?;
                }
            }
        }
        Ok(())
    }
}

/// `re.sub(r"_(\d+|LOOP)$", "", t)`.
fn stem(s: &str) -> String {
    if let Some(p) = s.strip_suffix("_LOOP") {
        return p.to_string();
    }
    if let Some((head, tail)) = s.rsplit_once('_') {
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            return head.to_string();
        }
    }
    s.to_string()
}

/// The card ids an `Aux_card_select` row's Data2 offers (`card_key({"id": short(m.split("+")[0])})[0]`).
fn offer_ids(f: &Value) -> Vec<String> {
    py_str(or(get(f, "Data2"), &json!("")))
        .split(',')
        .filter(|m| !m.is_empty())
        .map(|m| card_key(&short(m.split('+').next().unwrap_or(""))).0)
        .collect()
}

/// A Python index (negative counts from the end).
fn py_index(i: i64, len: usize) -> usize {
    if i < 0 {
        (len as i64 + i).max(0) as usize
    } else {
        i as usize
    }
}

/// `Counter(lines)` in first-seen order.
fn counter(lines: Vec<DeckLine>) -> Vec<(DeckLine, usize)> {
    let mut out: Vec<(DeckLine, usize)> = Vec::new();
    for l in lines {
        if let Some(e) = out.iter_mut().find(|(k, _)| *k == l) {
            e.1 += 1;
        } else {
            out.push((l, 1));
        }
    }
    out
}

/// `list((a - b).elements())`.
fn counter_sub(a: &[(DeckLine, usize)], b: &[(DeckLine, usize)]) -> Vec<DeckLine> {
    let mut out = Vec::new();
    for (k, n) in a {
        let m = b.iter().find(|(x, _)| x == k).map_or(0, |e| e.1);
        for _ in m..*n {
            out.push(k.clone());
        }
    }
    out
}

/// `Driver.describe(d)`.
#[must_use]
pub fn describe(d: &Divergence) -> Value {
    json!({
        "floor": d.row.0, "s": d.row.1, "row": d.row.2, "kind": d.kind, "field": d.field,
        "recorded": cut(&dumps(&d.recorded), 300), "engine": cut(&dumps(&d.engine), 300),
    })
}

/// The tape's modifier ids with the saved settings the engine needs
/// ([`crate::modifier_props`]): `CHARACTER_CARDS` becomes
/// `CHARACTER_CARDS:<character>`, or the run is refused when no source names
/// the character.
fn with_modifier_settings(
    ids: Vec<String>,
    j: &Tape,
    history: Option<&Value>,
    seed: &str,
    build: &str,
) -> Result<Vec<String>, String> {
    if !ids.iter().any(|m| m == "CHARACTER_CARDS") {
        return Ok(ids);
    }
    let version = build.parse::<sts2_core::GameVersion>().unwrap_or_default();
    let player = j
        .character
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let c = crate::modifier_props::character_cards(&j.header, &ids, history, version, seed, &player)
        .ok_or("modifier CHARACTER_CARDS without its character (no header props, run history or daily roll)")?;
    Ok(ids
        .into_iter()
        .map(|m| {
            if m == "CHARACTER_CARDS" {
                format!("{m}:{c}")
            } else {
                m
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(id: &str, up: i64) -> Key {
        (id.to_string(), up)
    }

    #[test]
    fn aligned_option_follows_deck_order() {
        let deck = vec![
            k("STRIKE", 0),
            k("DEFEND", 0),
            k("STRIKE", 1),
            k("STRIKE", 0),
        ];
        let opts = vec![k("STRIKE", 0), k("DEFEND", 0), k("STRIKE", 0)];
        // The second plain Strike is the third option, not the first.
        assert_eq!(
            TapeDriver::aligned_option(&deck, &opts, 3, |d, o| d == o).unwrap(),
            2
        );
        // Smith's options are the not-upgraded cards: the upgraded Strike falls back to the first match by name.
        assert_eq!(
            TapeDriver::aligned_option(&deck, &opts, 2, |d, o| d.0 == o.0 && d.1 == 0).unwrap(),
            0
        );
    }

    #[test]
    fn stem_strips_a_page_count() {
        assert_eq!(stem("HOLD_ON_0"), "HOLD_ON");
        assert_eq!(stem("HOLD_ON_LOOP"), "HOLD_ON");
        assert_eq!(stem("HOLD_ON"), "HOLD_ON");
        assert_eq!(stem("A_1_2"), "A_1");
    }

    #[test]
    fn counter_difference_keeps_sorted_order() {
        let a = counter(vec![
            ("A".into(), 0, String::new()),
            ("A".into(), 0, String::new()),
            ("B".into(), 1, String::new()),
        ]);
        let b = counter(vec![("A".into(), 0, String::new())]);
        assert_eq!(
            counter_sub(&a, &b),
            vec![
                ("A".into(), 0, String::new()),
                ("B".into(), 1, String::new())
            ]
        );
        assert!(counter_sub(&b, &a).is_empty());
    }

    #[test]
    fn describe_dumps_like_python() {
        let d = Divergence {
            kind: "decision".into(),
            field: "play_card".into(),
            recorded: dict(vec![("card", P::from("BASH")), ("target", NONE)]),
            engine: P::from(json!([{"action": "play_card", "hand_idx": 0}])),
            row: (json!(3), json!(120), json!("Action_NetPlayCardAction")),
        };
        let v = describe(&d);
        assert_eq!(v["recorded"], r#"{"card": "BASH", "target": null}"#);
        assert_eq!(v["engine"], r#"[{"action": "play_card", "hand_idx": 0}]"#);
        assert_eq!(v["s"], 120);
    }

    /// L865GRZWSP5A floor 33: five Grand Finales queued on an empty draw pile; the first one's hit put a Dazed in
    /// the draw pile (Personal Hive), so the game cancelled the other four when they ran. A play the engine can't
    /// make is that cancel: nothing changes, and a playable card still plays.
    #[test]
    fn unplayable_recorded_play_is_cancelled() {
        let header = r#"{"t":"tape_header","file":"cancel.spgn","seed":"CANCELTEST","build":"v0.114.0","characters":["CHARACTER.SILENT"],"ascension":0,"game_mode":1,"modifiers":[],"player_count":1}"#;
        let path = std::env::temp_dir().join(format!("cairn-cancel-{}.jsonl", std::process::id()));
        std::fs::write(&path, format!("{header}\n")).expect("write tape");
        let tape = crate::tape::load(&path).expect("load");
        std::fs::remove_file(&path).ok();
        let d = &mut TapeDriver::new(tape, false, 0, None).expect("new");
        for _ in 0..20 {
            if d.phase() == "combat" {
                break;
            }
            let first = d.actions()[0].clone();
            d.rm_take_action(&first).expect("action");
        }
        assert_eq!(d.phase(), "combat");
        let args = vec!["GRAND_FINALE".to_string()];
        assert_eq!(crate::console::apply(d, "card", &args).expect("card"), None);
        let play = |card: &str| {
            json!({"kind": "Action", "type": "NetPlayCardAction",
                   "action": {"card": {"CombatCardIndex": null}, "modelId": format!("CARD.{card}"), "targetId": null}})
        };
        let hand = d.hand().expect("hand");
        assert!(
            !d.piles().expect("piles")["draw_pile"].is_empty(),
            "Grand Finale needs a draw pile to be unplayable"
        );
        d.on_action_net_play_card_action(&play("GRAND_FINALE"))
            .expect("cancelled, not a divergence");
        assert_eq!(d.hand().expect("hand"), hand);
        assert_eq!(d.res.plays, 0);
        d.on_action_net_play_card_action(&play("DEFEND_SILENT"))
            .expect("a playable card plays");
        assert_eq!(d.res.plays, 1);
    }

    #[test]
    fn character_names() {
        assert_eq!(character_name("NECROBINDER"), "Necrobinder");
        assert_eq!(character_name("NEW_ONE"), "New_One");
    }
}

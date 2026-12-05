//! The game's room-entry save (`current_run.save`, `SerializableRun` schema 22) from the engine: a port of
//! mentor-accuracy's `save_export.py` (`ExportDriver` and its helpers) on the driver's [`DriverHooks`].
//!
//! The game writes its save inside the map move into a room (`RunManager.EnterMapPointInternal`), after the
//! old room is exited, the new coord is added to the visited list and `ActFloor` is set, and before the room
//! type is rolled and the room is created. So the engine state is read just before the driver hands it the
//! move, and the new coord is added here.
//!
//! What the engine supplies: RNG states, deck, relics, potions, HP, gold, odds, relic grab bags, each act's
//! room lists and the visited counters. What the tape supplies: the seed string, the per-floor room history
//! (room types and model ids, which the game reads when it rolls an unknown room), and the floor each card
//! and relic was gained.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use serde_json::{json, Map, Value};
use sts2_wire::emit::run_manager as emit_rm;

use crate::driver::{DriverHooks, Stop, TapeDriver, R};
use crate::py::{as_int, get, items, py_str, truthy};

// ── names ────────────────────────────────────────────────────────────────

/// `save_export.game_card_id`.
pub use crate::history::game_card_id;

/// `save_export.snake`: PascalCase or a display title -> UPPER_SNAKE (`FirePotion` -> `FIRE_POTION`,
/// `"Tezcatara's Ember"` -> `TEZCATARAS_EMBER`).
#[must_use]
pub fn snake(name: &str) -> String {
    let name = name.replace(['\'', '\u{2019}'], "");
    if name.contains(' ') || !name.chars().any(|c| c.is_ascii_lowercase()) {
        let mut out = String::with_capacity(name.len());
        let mut gap = false;
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() {
                if gap && !out.is_empty() {
                    out.push('_');
                }
                gap = false;
                out.push(ch);
            } else {
                gap = true;
            }
        }
        return out.to_uppercase();
    }
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev: Option<char> = None;
    for ch in name.chars() {
        if ch.is_ascii_uppercase()
            && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            out.push('_');
        }
        out.push(ch);
        prev = Some(ch);
    }
    out.to_uppercase()
}

/// `save_export.lower_snake`.
#[must_use]
pub fn lower_snake(debug_name: &str) -> String {
    snake(debug_name).to_lowercase()
}

/// `save_export.f32`: a C# float as System.Text.Json writes it (shortest round-trip, 0.05 not 0.0500000007),
/// i.e. `float(f"{x:.7g}")`.
#[must_use]
pub fn f32(x: f64) -> f64 {
    format!("{x:.6e}").parse().unwrap_or(x)
}

/// `TAPE_ROOM`: the tape's room class -> the history's room type.
fn tape_room(room: &str) -> String {
    match room {
        "CombatRoom" => "monster".into(),
        "EventRoom" => "event".into(),
        "RestSiteRoom" => "rest_site".into(),
        "MerchantRoom" => "shop".into(),
        "TreasureRoom" => "treasure".into(),
        "MapRoom" => "map".into(),
        other => other.to_lowercase(),
    }
}

/// `BASE_ORBS`.
fn base_orbs(character: &str) -> i64 {
    if character == "DEFECT" {
        3
    } else {
        0
    }
}

// ── relic props ──────────────────────────────────────────────────────────

/// `RELIC_PROPS`: the engine's run-side relic counter -> the game's `[SavedProperty]` and how to reduce it
/// (None: as is). The engine counts some relics without the modulo the game applies on each increment.
#[must_use]
pub fn relic_prop(relic: &str) -> Option<(&'static str, Option<i64>)> {
    Some(match relic {
        "HAPPY_FLOWER" => ("TurnsSeen", Some(3)),
        "FAKE_HAPPY_FLOWER" => ("TurnsSeen", Some(5)),
        "PENDULUM" | "POLLINOUS_CORE" => ("TurnsSeen", None),
        "JOSS_PAPER" => ("CardsExhausted", Some(5)),
        "NUNCHAKU" | "PEN_NIB" => ("AttacksPlayed", None),
        "IRON_CLUB" => ("CardsPlayed", None),
        "TUNING_FORK" => ("SkillsPlayed", Some(10)),
        "GALACTIC_DUST" => ("StarsSpent", Some(10)),
        "BOOK_OF_FIVE_RINGS" => ("CardsAdded", None),
        "LASTING_CANDY" => ("CombatRewardsSeen", None),
        "FISHING_ROD" | "TOY_BOX" => ("CombatsSeen", None),
        "GIRYA" => ("TimesLifted", None),
        "PUMPKIN_CANDLE" => ("KindleCount", None),
        "EMBER_TEA" | "BONE_TEA" => ("CombatsLeft", None),
        _ => return None,
    })
}

/// Python's `%` on ints (the result takes the divisor's sign).
fn py_mod(a: i64, m: i64) -> i64 {
    a.rem_euclid(m)
}

/// `save_export.relic_props`: `({"RELIC.X": SavedProperties}, gaps)` for the engine's non-zero relic counters.
#[must_use]
pub fn relic_props(counters: &Map<String, Value>) -> (BTreeMap<String, Value>, Vec<String>) {
    let mut props = BTreeMap::new();
    let mut gaps = Vec::new();
    for (relic, value) in counters {
        let v = as_int(value).unwrap_or(0);
        let Some((name, m)) = relic_prop(relic) else {
            if v != 0 {
                gaps.push(format!(
                    "relic counter not written as props: {relic}={}",
                    py_str(value)
                ));
            }
            continue;
        };
        let v = m.map_or(v, |m| py_mod(v, m));
        if v != 0 {
            props.insert(
                format!("RELIC.{relic}"),
                json!({"ints": [{"name": name, "value": v}]}),
            );
        }
    }
    (props, gaps)
}

// ── difflib ──────────────────────────────────────────────────────────────

/// `difflib.SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks()` without the final sentinel:
/// `(i, j, n)` with `a[i..i+n] == b[j..j+n]`, in Python's order.
#[must_use]
pub fn matching_blocks(a: &[String], b: &[String]) -> Vec<(usize, usize, usize)> {
    let mut b2j: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, x) in b.iter().enumerate() {
        b2j.entry(x.as_str()).or_default().push(j);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, ai) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut new: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = b2j.get(ai.as_str()) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j
                        .checked_sub(1)
                        .and_then(|p| j2len.get(&p))
                        .copied()
                        .unwrap_or(0)
                        + 1;
                    new.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = new;
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a[besti + bestsize] == b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    };
    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut out = Vec::new();
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            out.push((i, j, k));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    out.sort_unstable();
    out
}

// ── the export driver ────────────────────────────────────────────────────

/// One floor's room as the tape shows it (`ExportDriver.rooms[floor]`).
#[derive(Debug, Clone, Default)]
pub struct Room {
    pub act: Value,
    pub room_type: Option<String>,
    pub model_id: Value,
    pub turns: Option<i64>,
    pub state: Value,
}

/// A save kept at a map move (`AllDriver.saves`): floor, save, export note, divergences so far.
#[derive(Debug, Clone)]
pub struct Capture {
    pub floor: i64,
    pub save: Value,
    pub note: Value,
    pub divergences: Vec<Value>,
}

/// `ExportDriver`'s state (and `AllDriver`'s, with `all`).
#[derive(Debug, Default)]
pub struct Export {
    /// The floor whose map move is saved.
    pub target: i64,
    /// Keep a save at every map move instead of stopping at the target (`seek.AllDriver`).
    pub all: bool,
    pub save: Option<Value>,
    pub note: Option<Value>,
    pub saves: Vec<Capture>,
    /// `(card key, floor gained)`, deck order.
    pub deck_floor: Vec<(String, i64)>,
    pub relic_floor: HashMap<String, i64>,
    /// floor -> history entry built from the tape.
    pub rooms: BTreeMap<i64, Room>,
}

/// The hook that feeds an [`Export`] (shared with the caller, which reads the saves after the run).
#[derive(Debug)]
pub struct ExportHook(pub Rc<RefCell<Export>>);

impl DriverHooks for ExportHook {
    fn after_step(&mut self, d: &TapeDriver, row: usize) -> R {
        self.0.borrow_mut().step(d, row);
        Ok(())
    }

    fn before_take(&mut self, d: &TapeDriver, act: &Value) -> R {
        self.0.borrow_mut().take(d, act)
    }
}

/// Attach an export to a driver: stop at the map move into `floor`, or keep every save with `all`.
pub fn attach(d: &mut TapeDriver, floor: i64, all: bool) -> Rc<RefCell<Export>> {
    let ex = Rc::new(RefCell::new(Export {
        target: floor,
        all,
        ..Export::default()
    }));
    d.hooks = Some(Box::new(ExportHook(Rc::clone(&ex))));
    ex
}

fn row_t(r: &Value) -> &str {
    get(r, "t").as_str().unwrap_or("")
}

impl Export {
    /// `ExportDriver.step`'s tracking, after the driver handled row `ri`: when each card and relic arrives,
    /// and what each floor's room was.
    pub fn step(&mut self, d: &TapeDriver, ri: usize) {
        let f = as_int(&d.res.floor).unwrap_or(0).max(1);
        let deck: Vec<String> = emit_rm::master_deck_detailed(&d.rm)
            .into_iter()
            .map(|(c, up)| if up { format!("{c}+") } else { c })
            .collect();
        let mut have: BTreeMap<&str, usize> = BTreeMap::new();
        for (k, _) in &self.deck_floor {
            *have.entry(k.as_str()).or_default() += 1;
        }
        let mut want: BTreeMap<&str, usize> = BTreeMap::new();
        for k in &deck {
            *want.entry(k.as_str()).or_default() += 1;
        }
        if have != want {
            // Align by position on the base card name: the deck keeps its order (a gain appends, an upgrade
            // or a removal stays in place), so an upgraded copy keeps its own floor.
            let old_keys: Vec<String> = self
                .deck_floor
                .iter()
                .map(|(k, _)| k.trim_end_matches('+').to_string())
                .collect();
            let new_keys: Vec<String> = deck
                .iter()
                .map(|k| k.trim_end_matches('+').to_string())
                .collect();
            let mut out: Vec<Option<(String, i64)>> = vec![None; deck.len()];
            for (a, b, n) in matching_blocks(&old_keys, &new_keys) {
                for k in 0..n {
                    out[b + k] = Some((deck[b + k].clone(), self.deck_floor[a + k].1));
                }
            }
            self.deck_floor = out
                .into_iter()
                .enumerate()
                .map(|(i, o)| o.unwrap_or_else(|| (deck[i].clone(), f)))
                .collect();
        }
        for rid in emit_rm::relics(&d.rm) {
            self.relic_floor.entry(rid).or_insert(f);
        }
        let row = &d.j.rows[ri];
        let floor = as_int(get(row, "floor")).unwrap_or(0);
        let act = || match row.get("act") {
            Some(a) => a.clone(),
            None => Value::from(0),
        };
        match row_t(row) {
            "Boundary_RoomEnter" => {
                let e = self.rooms.entry(floor).or_insert_with(|| Room {
                    act: act(),
                    ..Room::default()
                });
                let room = get(row, "room");
                e.room_type = Some(tape_room(if truthy(room) {
                    room.as_str().unwrap_or("")
                } else {
                    ""
                }));
                if truthy(get(row, "event")) {
                    e.model_id = get(row, "event").clone();
                }
            }
            "Boundary_CombatStart" => {
                let e = self.rooms.entry(floor).or_insert_with(|| Room {
                    act: act(),
                    ..Room::default()
                });
                e.model_id = get(row, "data").clone();
                e.turns = Some(0);
            }
            "Boundary_TurnStart" => {
                if let Some(e) = self.rooms.get_mut(&floor) {
                    e.turns = Some(e.turns.unwrap_or(0) + 1);
                }
            }
            "Boundary_RoomExit" | "Boundary_CombatEnd" if truthy(get(row, "state")) => {
                let e = self.rooms.entry(floor).or_insert_with(|| Room {
                    act: act(),
                    ..Room::default()
                });
                e.state = get(row, "state").clone();
            }
            _ => {}
        }
    }

    /// `ExportDriver.take` / `AllDriver.take`: at a map move whose room is entered within the next 11 rows,
    /// build the save (and stop at the target floor unless keeping all).
    ///
    /// A move made by the mid-run fast-forward (`history_start`) is not a tape move: the row being handled is
    /// the RunStart, which has no destination. Python raises `KeyError: 'action'` there; this skips it.
    ///
    /// # Errors
    /// [`Stop::Captured`] at the target floor's move.
    pub fn take(&mut self, d: &TapeDriver, act: &Value) -> R {
        if get(act, "action").as_str() != Some("move") || (!self.all && self.save.is_some()) {
            return Ok(());
        }
        let rows = &d.j.rows;
        let lo = (d.i + 1).min(rows.len());
        let hi = (d.i + 12).min(rows.len());
        let Some(nxt) = rows[lo..hi]
            .iter()
            .find(|x| row_t(x) == "Boundary_RoomEnter")
        else {
            return Ok(());
        };
        let floor = as_int(get(nxt, "floor")).unwrap_or(0);
        if !self.all && floor != self.target {
            return Ok(());
        }
        let Some(dest) = d
            .row
            .and_then(|i| rows.get(i))
            .and_then(|r| r.get("action"))
            .and_then(|a| a.get("destination"))
        else {
            return Ok(());
        };
        if self.all {
            self.target = floor;
        }
        let (save, note) = self.build(d, dest, nxt);
        if self.all {
            self.saves.push(Capture {
                floor,
                save,
                note,
                divergences: d.res.divergences.clone(),
            });
            Ok(())
        } else {
            self.save = Some(save);
            self.note = Some(note);
            Err(Stop::Captured)
        }
    }

    // ── assembling the SerializableRun ────────────────────────────────
    /// `ExportDriver.build`: the save and its export note.
    #[allow(clippy::too_many_lines)]
    pub fn build(&self, d: &TapeDriver, dest: &Value, enter_row: &Value) -> (Value, Value) {
        let rm = &d.rm;
        let p = emit_rm::debug_save_parts(rm);
        let hdr = &d.j.header;
        let character = py_str(get(hdr, "character"));
        let floor = self.target;
        let mut coords: Vec<Value> = items(get(&p, "visited_map_coords"))
            .iter()
            .map(|c| json!({"col": c[0], "row": c[1]}))
            .collect();
        coords.push(json!({"col": get(dest, "col"), "row": get(dest, "row")}));

        let mut deck = Vec::new();
        for (c, (_, fl)) in items(get(&p, "deck")).iter().zip(&self.deck_floor) {
            let mut card = Map::new();
            card.insert(
                "id".into(),
                json!(format!("CARD.{}", game_card_id(&py_str(get(c, "id"))))),
            );
            card.insert("floor_added_to_deck".into(), json!(fl));
            let lvl = i64::from(truthy(get(c, "upgraded")))
                + as_int(get(c, "extra_upgrades")).unwrap_or(0);
            if lvl != 0 {
                card.insert("current_upgrade_level".into(), json!(lvl));
            }
            if let Some(e) = items(get(c, "enchantments")).first() {
                card.insert(
                    "enchantment".into(),
                    json!({"id": format!("ENCHANTMENT.{}", snake(&py_str(&e[0]))), "amount": e[1]}),
                );
            }
            deck.push(Value::Object(card));
        }

        let counters = get(&p, "relic_counters")
            .as_object()
            .cloned()
            .unwrap_or_default();
        let (props, mut gaps) = relic_props(&counters);
        let mut relics = Vec::new();
        for rid in emit_rm::relics(rm) {
            let mut relic = Map::new();
            relic.insert(
                "floor_added_to_deck".into(),
                json!(self.relic_floor.get(&rid).copied().unwrap_or(1)),
            );
            if let Some(pr) = props.get(&rid) {
                relic.insert("props".into(), pr.clone());
            }
            relic.insert("id".into(), json!(rid));
            relics.push(Value::Object(relic));
        }
        let slots = items(get(&p, "potion_slot_indices"));
        let potions: Vec<Value> = emit_rm::potions(rm)
            .iter()
            .enumerate()
            .map(|(i, n)| {
                json!({"id": format!("POTION.{}", snake(n)),
                       "slot_index": slots.get(i).cloned().unwrap_or_else(|| json!(i))})
            })
            .collect();

        let grab = |bag: &Value| {
            let mut lists = Map::new();
            if let Some(o) = bag.as_object() {
                for (k, v) in o {
                    let ids: Vec<Value> = items(v)
                        .iter()
                        .map(|x| json!(format!("RELIC.{}", py_str(x))))
                        .collect();
                    lists.insert(k.to_lowercase(), Value::Array(ids));
                }
            }
            json!({ "relic_id_lists": lists })
        };
        let mut odds = Map::new();
        if let Some(o) = get(&p, "unknown_odds").as_object() {
            for (k, v) in o {
                odds.insert(
                    format!("unknown_map_point_{}_odds_value", k.to_lowercase()),
                    json!(f32(v.as_f64().unwrap_or(0.0))),
                );
            }
        }
        odds.entry("unknown_map_point_elite_odds_value")
            .or_insert(json!(-1));

        // Room history: one list per act, one entry per floor entered before this one.
        let mut history: Vec<Vec<Value>> = Vec::new();
        let acts_rooms = emit_rm::generated_rooms(rm);
        let mut seen: BTreeMap<(&str, i64), i64> = BTreeMap::new();
        let mut engine_hist: std::collections::VecDeque<Value> =
            items(get(&p, "map_point_history"))
                .iter()
                .cloned()
                .collect();
        let mut acts_started: BTreeSet<i64> = BTreeSet::new();
        let empty = Room::default();
        for fl in 1..floor {
            let e = self.rooms.get(&fl).unwrap_or(&empty);
            let a = if self.rooms.contains_key(&fl) {
                as_int(&e.act).unwrap_or(0)
            } else {
                0
            };
            let au = usize::try_from(a).unwrap_or(0);
            while history.len() <= au {
                history.push(Vec::new());
            }
            let (mpt, rt) = if acts_started.insert(a) {
                // The act's first floor is its Ancient, entered without a map move, so the engine's
                // history (appended per visited coord) doesn't hold it.
                ("Ancient".to_string(), "Event".to_string())
            } else if let Some(h) = engine_hist.pop_front() {
                (py_str(&h[0]), py_str(&h[1]))
            } else {
                (
                    "Unknown".to_string(),
                    e.room_type.clone().unwrap_or_else(|| "event".into()),
                )
            };
            let room_type = lower_snake(&rt);
            let mut room = Map::new();
            room.insert("room_type".into(), json!(room_type));
            room.insert("turns_taken".into(), json!(e.turns.unwrap_or(0)));
            if truthy(&e.model_id) {
                room.insert("model_id".into(), e.model_id.clone());
            }
            for kind in ["monster", "elite", "boss"] {
                if room_type == kind {
                    *seen.entry((kind, a)).or_default() += 1;
                }
            }
            let st = &e.state;
            let num = |k: &str| {
                let v = get(st, k);
                if v.is_null() {
                    json!(0)
                } else {
                    v.clone()
                }
            };
            let stats = json!({"player_id": 1, "current_hp": num("Hp"), "max_hp": num("MaxHp"),
                               "current_gold": num("Gold")});
            history[au].push(
                json!({"map_point_type": lower_snake(&mpt), "rooms": [Value::Object(room)],
                                    "player_stats": [stats]}),
            );
        }
        let act_index = as_int(get(&p, "act_index")).unwrap_or(1) - 1; // the engine counts acts from 1
        while history.len() <= usize::try_from(act_index).unwrap_or(0) {
            history.push(Vec::new());
        }

        let mut acts = Vec::new();
        let act1 = emit_rm::act1(rm).to_uppercase();
        let act_ids = [format!("ACT.{act1}"), "ACT.HIVE".into(), "ACT.GLORY".into()];
        for (a, g) in items(&acts_rooms).iter().enumerate() {
            let ai = i64::try_from(a).unwrap_or(0);
            let anc = get(&p, "rooms")
                .get(a)
                .map_or(&Value::Null, |r| get(r, "ancient"));
            let pa = get(&p, "acts").get(a).unwrap_or(&Value::Null);
            let shuffled = if truthy(get(pa, "event_ids_shuffled")) {
                get(pa, "event_ids_shuffled")
            } else {
                get(g, "events_shuffled")
            };
            let count = |k: &str| seen.get(&(k, ai)).copied().unwrap_or(0);
            let enc = |v: &Value| json!(format!("ENCOUNTER.{}", py_str(v)));
            acts.push(json!({"id": act_ids.get(a), "rooms": {
                "ancient_id": if truthy(anc) { json!(format!("EVENT.{}", snake(&py_str(anc)))) } else { Value::Null },
                "boss_encounters_visited": count("boss"),
                "boss_id": enc(get(g, "boss")),
                "elite_encounter_ids": items(get(g, "elite")).iter().map(enc).collect::<Vec<_>>(),
                "elite_encounters_visited": count("elite"),
                "event_ids": items(shuffled).iter().map(|x| json!(format!("EVENT.{}", snake(&py_str(x))))).collect::<Vec<_>>(),
                "events_visited": get(pa, "events_visited"),
                "normal_encounter_ids": items(get(g, "normal")).iter().map(enc).collect::<Vec<_>>(),
                "normal_encounters_visited": count("monster"),
                "second_boss_id": if truthy(get(g, "second_boss")) { enc(get(g, "second_boss")) } else { Value::Null },
            }}));
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_secs());
        let player = json!({
            "base_orb_slot_count": base_orbs(&character),
            "character_id": format!("CHARACTER.{character}"),
            "current_hp": rm.run_state.current_hp, "max_hp": rm.run_state.max_hp, "gold": emit_rm::gold(rm),
            "deck": deck, "relics": relics, "potions": potions,
            "extra_fields": {},
            "max_energy": 3,
            "max_potion_slot_count": get(&p, "max_potion_slots"),
            "net_id": 1,
            "odds": {"card_rarity_odds_value": f32(get(&p, "card_rarity_odds").as_f64().unwrap_or(0.0)),
                     "potion_reward_odds_value": f32(get(&p, "potion_reward_odds").as_f64().unwrap_or(0.0))},
            "relic_grab_bag": grab(get(&p, "relic_grab_bag")),
            "rng": {"seed": get(&p, "rng_seed"), "rngs": get(&p, "player_rngs")},
        });
        let mods = items(get(hdr, "modifiers"));
        let modifiers: Vec<Value> = mods
            .iter()
            .map(|m| {
                let m = py_str(m);
                json!({"id": if m.starts_with("MODIFIER.") { m } else { format!("MODIFIER.{m}") }})
            })
            .collect();
        let run = json!({
            "acts": acts, "ascension": get(hdr, "ascension"), "current_act_index": act_index,
            "events_seen": items(get(&p, "visited_event_ids")).iter()
                .map(|e| json!(format!("EVENT.{}", snake(&py_str(e))))).collect::<Vec<_>>(),
            "extra_fields": {"started_with_neow": true},
            "game_mode": get(hdr, "game_mode"),
            // Modifiers outside a daily come from the custom-run screen (NCustomRunScreen: isCustomGame: true).
            "is_custom_game": !mods.is_empty() && !truthy(get(hdr, "daily")),
            "map_point_history": history, "num_reloads": 0,
            "modifiers": modifiers,
            "odds": odds, "platform_type": "none", "players": [player], "pre_finished_room": null,
            "rng": {"seed": get(hdr, "seed"), "rngs": get(&p, "run_rngs")},
            "run_time": 0, "save_time": now, "schema_version": 22,
            "shared_relic_grab_bag": grab(get(&p, "shared_relic_grab_bag")),
            "start_time": now, "visited_map_coords": coords, "win_time": 0,
        });
        if !engine_hist.is_empty() {
            gaps.push(format!(
                "engine history has {} more entries than the tape floors",
                engine_hist.len()
            ));
        }
        let note = json!({
            "floor": floor, "enter_row": get(enter_row, "s"), "gaps": gaps,
            "engine_counters": emit_rm::rng_counters(rm),
            "tape_counters_at_room_enter": {"run": get(enter_row, "run_rng"), "player": get(enter_row, "player_rng")},
        });
        (run, note)
    }
}

/// `save_export.apply_unlocks`: fill the player's `unlock_state` from the loading profile's `progress.save`
/// (or a run save from it). Unlocks decide which cards and relics can appear, so they must be the loading
/// profile's.
pub fn apply_unlocks(save: &mut Value, unlocks_from: Option<&Value>, note: &mut Value) {
    let Some(r) = unlocks_from else {
        if let Some(g) = note.get_mut("gaps").and_then(Value::as_array_mut) {
            g.push(json!("no unlock_state (pass --unlocks-from)"));
        }
        return;
    };
    let state = if r.get("epochs").is_some() {
        // a progress.save: build it the way UnlockState(ProgressState) does
        let epochs: Vec<Value> = items(get(r, "epochs"))
            .iter()
            .filter(|e| get(e, "state").as_str() == Some("revealed"))
            .map(|e| get(e, "id").clone())
            .collect();
        let seen: Vec<Value> = items(get(r, "encounter_stats"))
            .iter()
            .map(|e| get(e, "encounter_id").clone())
            .collect();
        let runs: i64 = items(get(r, "character_stats"))
            .iter()
            .map(|c| {
                as_int(get(c, "total_wins")).unwrap_or(0)
                    + as_int(get(c, "total_losses")).unwrap_or(0)
            })
            .sum();
        json!({"unlocked_epochs": epochs, "encounters_seen": seen, "number_of_runs": runs})
    } else {
        get(
            get(r, "players").get(0).unwrap_or(&Value::Null),
            "unlock_state",
        )
        .clone()
    };
    if let Some(p) = save
        .get_mut("players")
        .and_then(|p| p.get_mut(0))
        .and_then(Value::as_object_mut)
    {
        p.insert("unlock_state".into(), state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_follows_save_export() {
        assert_eq!(snake("FirePotion"), "FIRE_POTION");
        assert_eq!(snake("Tezcatara's Ember"), "TEZCATARAS_EMBER");
        assert_eq!(snake("NEOW"), "NEOW");
        assert_eq!(snake("Act2Thing"), "ACT2_THING");
        assert_eq!(lower_snake("RestSite"), "rest_site");
    }

    #[test]
    fn f32_rounds_to_seven_digits() {
        assert_eq!(f32(0.050_000_000_7), 0.05);
        assert_eq!(f32(0.0), 0.0);
        assert_eq!(f32(-1.0), -1.0);
        assert_eq!(f32(0.123_456_789), 0.123_456_8);
    }

    #[test]
    fn matching_blocks_follow_difflib() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        // difflib.SequenceMatcher(None, "abxcd", "abcd", autojunk=False).get_matching_blocks()[:-1]
        assert_eq!(
            matching_blocks(&s(&["a", "b", "x", "c", "d"]), &s(&["a", "b", "c", "d"])),
            vec![(0, 0, 2), (3, 2, 2)]
        );
        // two equal cards, one removed: the first copy keeps its place.
        assert_eq!(
            matching_blocks(&s(&["S", "D", "S", "C"]), &s(&["S", "D", "C"])),
            vec![(0, 0, 2), (3, 2, 1)]
        );
    }

    #[test]
    fn relic_props_reduce_and_report() {
        let c = json!({"HAPPY_FLOWER": 4, "PEN_NIB": 0, "VAMBRACE": 1, "TOY_BOX": 2});
        let (props, gaps) = relic_props(c.as_object().unwrap());
        assert_eq!(
            props["RELIC.HAPPY_FLOWER"],
            json!({"ints": [{"name": "TurnsSeen", "value": 1}]})
        );
        assert!(!props.contains_key("RELIC.PEN_NIB"));
        assert_eq!(gaps, ["relic counter not written as props: VAMBRACE=1"]);
    }
}

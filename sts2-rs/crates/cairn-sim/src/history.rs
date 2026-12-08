//! Starting a replay mid-run from the game's run history: a port of mentor-accuracy's `history_start.py`.
//!
//! A tape whose recording began after the run started opens with a RunStart at a later floor. The engine is
//! fast-forwarded through the floors before the tape, deciding as the run history says; fights are won
//! outright and HP, max HP and gold are set to the floor's recorded values. At the tape's start the
//! fast-forward is checked against the tape (deck checksum, relic count, out-of-combat RNG streams) and the
//! fights' own streams are moved forward to the tape's counts.
//!
//! The history JSON is an input ([`TapeDriver::history`]); the Python finds it in the game's folders.

use std::collections::HashSet;

use serde_json::{json, Map, Value};
use sts2_wire::emit::run_manager as emit_rm;

use crate::driver::{err, Stop, TapeDriver, DECK_VERBS, R};
use crate::py::{
    as_int, card_key, card_key_up, contains, dict, flat, flat_v, get, is_upper, items, or, py_str,
    repr, short, short_v, snake_lower, truthy, Key, P,
};

/// Streams only fights use: the fast-forward skips the fights, so these are set from the tape.
const COMBAT_STREAMS: [&str; 8] = [
    "Shuffle",
    "CombatCardGeneration",
    "CombatPotionGeneration",
    "CombatCardSelection",
    "CombatEnergyCosts",
    "CombatTargets",
    "MonsterAi",
    "CombatOrbs",
];

/// `debug_set_rng_counters`' name for a stream.
fn setter_name(name: &str) -> String {
    if name == "treasure_room_relics" {
        "treasure_room".into()
    } else {
        name.into()
    }
}

// ── deck checksum (Spirebird: CRC-32C over sorted ID:upgrade:enchantment:amount lines) ──
/// CRC-32C (Castagnoli).
#[must_use]
pub fn crc32c(data: &[u8]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for b in data {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0x82F6_3B78
            } else {
                c >> 1
            };
        }
    }
    c ^ 0xFFFF_FFFF
}

/// `save_export.game_card_id`: the engine names some cards with a `_CARD` or `_STATUS` suffix; the game's id
/// has none (its only card class ending in one is DeprecatedCard).
#[must_use]
pub fn game_card_id(engine_id: &str) -> String {
    for suffix in ["_CARD", "_STATUS"] {
        if engine_id != "DEPRECATED_CARD" {
            if let Some(s) = engine_id.strip_suffix(suffix) {
                return s.to_string();
            }
        }
    }
    engine_id.to_string()
}

/// The recorder's deck checksum of `debug_save_parts()["deck"]`.
#[must_use]
pub fn deck_crc(parts_deck: &[Value]) -> u32 {
    let mut lines: Vec<String> = parts_deck
        .iter()
        .map(|c| {
            let cid = game_card_id(&py_str(get(c, "id")));
            let up = i64::from(truthy(get(c, "upgraded")))
                + as_int(get(c, "extra_upgrades")).unwrap_or(0);
            match items(get(c, "enchantments")).first() {
                Some(e) => {
                    let name = py_str(e.get(0).unwrap_or(&Value::Null)).to_uppercase();
                    let amt = py_str(e.get(1).unwrap_or(&Value::Null));
                    format!("CARD.{cid}:{up}:ENCHANTMENT.{name}:{amt}")
                }
                None => format!("CARD.{cid}:{up}:-:0"),
            }
        })
        .collect();
    lines.sort();
    crc32c(lines.join("\n").as_bytes())
}

// ── what a history floor says was chosen ─────────────────────────────────
/// `history_start.Todo`: what a history floor says was chosen, consumed as the engine asks.
#[derive(Debug, Clone, Default)]
pub struct Todo {
    pub ps: Value,
    pub gained: Vec<String>,
    pub card_picks: Vec<String>,
    pub card_offers: i64,
    pub removed: Vec<String>,
    pub upgraded: Vec<String>,
    pub transformed: Vec<String>,
    pub enchanted: Vec<String>,
    pub relics: Vec<String>,
    pub relics_bought: Vec<String>,
    pub potions: Vec<String>,
    pub potions_bought: Vec<String>,
    pub rest: Vec<String>,
    pub events: Vec<String>,
    pub events_known: bool,
    pub seen_entries: HashSet<String>,
}

fn ck(c: &Value) -> String {
    card_key(&short_v(get(c, "id"))).0
}

impl Todo {
    #[must_use]
    pub fn new(ps: &Value, point: &Value) -> Self {
        let list = |k: &str| items(get(ps, k)).to_vec();
        let gained = list("cards_gained").iter().map(ck).collect();
        let card_picks = list("card_choices")
            .iter()
            .filter(|c| truthy(get(c, "was_picked")))
            .map(|c| ck(get(c, "card")))
            .collect();
        let card_offers = list("card_choices").len() as i64;
        let removed = list("cards_removed").iter().map(ck).collect();
        let upgraded = list("upgraded_cards")
            .iter()
            .map(|c| card_key(&short_v(if c.is_string() { c } else { get(c, "id") })).0)
            .collect();
        let transformed = list("cards_transformed")
            .iter()
            .map(|c| ck(or(get(c, "original_card"), c)))
            .collect();
        let enchanted = list("cards_enchanted")
            .iter()
            .map(|c| ck(or(get(c, "card"), c)))
            .collect();
        let mut relics: Vec<String> = list("relic_choices")
            .iter()
            .filter(|c| truthy(get(c, "was_picked")))
            .map(|c| flat(&short_v(get(c, "choice"))))
            .collect();
        if truthy(get(ps, "ancient_choice")) {
            // An Ancient's pick, named by its title key (SEA_GLASS.DEFECT.title: Sea Glass); relic_choices repeats it.
            relics = list("ancient_choice")
                .iter()
                .filter(|c| truthy(get(c, "was_chosen")))
                .map(|c| {
                    let key = py_str(or(
                        or(get(get(c, "title"), "key"), get(c, "TextKey")),
                        &json!(""),
                    ));
                    flat(key.split('.').next().unwrap_or(""))
                })
                .collect();
        }
        let relics_bought = list("bought_relics")
            .iter()
            .map(|r| flat(&short_v(r)))
            .collect();
        let potions: Vec<String> = list("potion_choices")
            .iter()
            .filter(|c| truthy(get(c, "was_picked")))
            .map(|c| flat(&short_v(get(c, "choice"))))
            .collect();
        let shop = flat_v(get(point, "map_point_type")) == flat("shop");
        let potions_bought = if shop { potions.clone() } else { Vec::new() };
        if shop {
            relics = Vec::new(); // the shop's relic_choices are its stock; bought_relics says what was bought
        }
        let rest = list("rest_site_choices").iter().map(py_str).collect();
        let events: Vec<String> = list("event_choices")
            .iter()
            .filter(|c| get(get(c, "title"), "table").as_str() != Some("relics"))
            .map(|c| {
                let k = py_str(or(get(get(c, "title"), "key"), &json!("")));
                k.strip_suffix(".title").unwrap_or(&k).to_string()
            })
            .collect();
        let events_known = !events.is_empty();
        Self {
            ps: ps.clone(),
            gained,
            card_picks,
            card_offers,
            removed,
            upgraded,
            transformed,
            enchanted,
            relics,
            relics_bought,
            potions,
            potions_bought,
            rest,
            events,
            events_known,
            seen_entries: HashSet::new(),
        }
    }

    /// `take_gained`.
    pub fn take_gained(&mut self, offered: &[String]) -> Option<String> {
        let k = self.gained.iter().position(|c| offered.contains(c))?;
        let c = self.gained.remove(k);
        if let Some(p) = self.card_picks.iter().position(|x| *x == c) {
            self.card_picks.remove(p);
        }
        Some(c)
    }

    #[must_use]
    pub fn card_wanted(&self) -> bool {
        !self.card_picks.is_empty() || self.card_offers > 0
    }

    /// `take_card`.
    pub fn take_card(&mut self, offered: &[String]) -> Option<String> {
        self.card_offers = (self.card_offers - offered.len() as i64).max(0);
        let k = self.card_picks.iter().position(|c| offered.contains(c))?;
        let c = self.card_picks.remove(k);
        if let Some(p) = self.gained.iter().position(|x| *x == c) {
            self.gained.remove(p);
        }
        Some(c)
    }

    pub fn take_potion(&mut self, pid: &str) -> bool {
        match self.potions.iter().position(|p| p == pid) {
            Some(p) => {
                self.potions.remove(p);
                true
            }
            None => false,
        }
    }

    pub fn take_relic(&mut self, offered: &[String]) -> Option<String> {
        let k = self.relics.iter().position(|r| offered.contains(r))?;
        Some(self.relics.remove(k))
    }

    /// `left()`: the choices not consumed, in the Python's key order.
    #[must_use]
    pub fn left(&self) -> Vec<(&'static str, Vec<String>)> {
        let all: [(&'static str, &Vec<String>); 10] = [
            ("gained", &self.gained),
            ("card_picks", &self.card_picks),
            ("removed", &self.removed),
            ("upgraded", &self.upgraded),
            ("transformed", &self.transformed),
            ("enchanted", &self.enchanted),
            ("relics", &self.relics),
            ("relics_bought", &self.relics_bought),
            ("rest", &self.rest),
            ("events", &self.events),
        ];
        all.into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k, v.clone()))
            .collect()
    }

    fn list_for(&mut self, verb: &str) -> &mut Vec<String> {
        match verb {
            "remove_deck_card" => &mut self.removed,
            "transform_deck_card" => &mut self.transformed,
            "enchant_deck_card" => &mut self.enchanted,
            _ => &mut self.upgraded,
        }
    }
}

fn strs_p(v: &[String]) -> P {
    P::L(v.iter().map(P::from).collect())
}

fn keys_p(keys: &[Key]) -> P {
    P::L(keys.iter().map(P::from).collect())
}

fn act_is(a: &Value, name: &str) -> bool {
    get(a, "action").as_str() == Some(name)
}

fn names_of(acts: &[Value]) -> HashSet<String> {
    acts.iter()
        .filter_map(|a| get(a, "action").as_str().map(str::to_string))
        .collect()
}

/// `history_start.HistoryStart`.
#[derive(Debug, Clone)]
pub struct HistoryStart {
    pub final_deck: Vec<Value>,
    pub points: Vec<Value>,
    pub acts: Vec<usize>,
    pub floor: i64,
    pub notes: Vec<String>,
}

// Methods keep the Python's `self` shape even where they only use the driver.
#[allow(clippy::unused_self)]
impl HistoryStart {
    #[must_use]
    pub fn new(history: &Value) -> Self {
        let players = items(get(history, "players"));
        let final_deck = players
            .first()
            .map(|p| items(get(p, "deck")).to_vec())
            .unwrap_or_default();
        let mph = items(get(history, "map_point_history"));
        let points = mph.iter().flat_map(|a| items(a).iter().cloned()).collect();
        let acts = mph.iter().map(|a| items(a).len()).collect();
        Self {
            final_deck,
            points,
            acts,
            floor: 0,
            notes: Vec::new(),
        }
    }

    fn log(&self, d: &TapeDriver, msg: &str) {
        if d.verbose {
            eprintln!("  [history f={}] {msg}", self.floor);
        }
    }

    fn fail(&self, d: &TapeDriver, what: &str, want: impl Into<P>, have: impl Into<P>) -> Stop {
        let Stop::Div(mut dv) = d.diverge("start", "", want, have) else {
            unreachable!()
        };
        dv.field = format!("history fast-forward floor {}: {what}", self.floor);
        Stop::Div(dv)
    }

    /// (act index, row in that act's map) of a 1-based floor.
    pub fn act_of(&self, d: &TapeDriver, floor: i64) -> R<(usize, i64)> {
        let mut n = floor - 1;
        for (a, k) in self.acts.iter().enumerate() {
            if n < *k as i64 {
                return Ok((a, n));
            }
            n -= *k as i64;
        }
        Err(self.fail(
            d,
            "floor past the history",
            floor,
            self.acts.iter().sum::<usize>(),
        ))
    }

    fn point(&self, f: i64) -> R<&Value> {
        usize::try_from(f - 1)
            .ok()
            .and_then(|i| self.points.get(i))
            .map_or_else(|| err("IndexError", "list index out of range"), Ok)
    }

    // ── map ─────────────────────────────────────────────────────────
    /// The column to move to for `floor`: one whose node type is the history's, on a path that keeps matching
    /// the history's types to the end of the act (or to `upto`), then the tape's own moves.
    fn path_cols(&self, d: &TapeDriver, floor: i64, upto: i64, tape_cols: &[i64]) -> R<i64> {
        let (act, row) = self.act_of(d, floor)?;
        let m = emit_rm::full_map(&d.rm);
        let mut rows: std::collections::BTreeMap<i64, std::collections::BTreeMap<i64, Value>> =
            std::collections::BTreeMap::new();
        let Some(mrows) = get(&m, "rows").as_array() else {
            return err("TypeError", "'NoneType' object is not subscriptable");
        };
        for r in mrows {
            let Some(first) = items(r).first() else {
                continue;
            };
            let entry: std::collections::BTreeMap<i64, Value> = items(r)
                .iter()
                .map(|n| (as_int(get(n, "col")).unwrap_or(0), n.clone()))
                .collect();
            rows.insert(as_int(get(first, "row")).unwrap_or(0), entry);
        }
        let cur = get(&m, "current_coord").clone();
        let mut want: Vec<String> = Vec::new();
        let mut f = floor;
        while f <= upto && self.act_of(d, f)?.0 == act {
            want.push(flat_v(get(self.point(f)?, "map_point_type")));
            f += 1;
        }
        let tail: Vec<i64> = if f > upto {
            tape_cols.to_vec()
        } else {
            Vec::new()
        };
        let boss = or(get(&m, "boss"), &Value::Null).clone();

        fn walk(
            rows: &std::collections::BTreeMap<i64, std::collections::BTreeMap<i64, Value>>,
            boss: &Value,
            want: &[String],
            tail: &[i64],
            col: i64,
            r: i64,
            k: usize,
        ) -> bool {
            let mut node = rows.get(&r).and_then(|x| x.get(&col));
            if node.is_none() && as_int(get(boss, "row")) == Some(r) && !boss.is_null() {
                node = Some(boss);
            }
            let Some(node) = node else { return false };
            if k < want.len() {
                if flat_v(get(node, "type")) != want[k] {
                    return false;
                }
            } else {
                let tk = k - want.len();
                if tk >= tail.len() {
                    return true;
                }
                if col != tail[tk] {
                    return false;
                }
            }
            if k + 1 >= want.len() + tail.len() {
                return true;
            }
            items(get(node, "children")).iter().any(|ch| {
                walk(
                    rows,
                    boss,
                    want,
                    tail,
                    as_int(get(ch, "col")).unwrap_or(0),
                    as_int(get(ch, "row")).unwrap_or(0),
                    k + 1,
                )
            })
        }

        let cand: Vec<i64> = d
            .actions()
            .iter()
            .filter(|a| act_is(a, "move"))
            .filter_map(|a| as_int(get(a, "col")))
            .collect();
        let good: Vec<i64> = cand
            .iter()
            .copied()
            .filter(|c| walk(&rows, &boss, &want, &tail, *c, row, 0))
            .collect();
        if good.is_empty() {
            let mut types = Vec::new();
            for x in floor..=upto.min(floor + 4) {
                types.push(P::from(get(self.point(x)?, "map_point_type")));
            }
            let cand_p = P::L(cand.iter().map(|c| P::from(*c)).collect());
            return Err(self.fail(
                d,
                "no map path matches the history",
                P::L(types),
                dict(vec![("moves", cand_p), ("at", P::from(cur))]),
            ));
        }
        if good.len() > 1 {
            self.log(
                d,
                &format!("map: several paths fit, taking the first {good:?}"),
            );
        }
        Ok(good[0])
    }

    // ── one floor ───────────────────────────────────────────────────
    /// Play floors 1..upto from the history, compare with the tape's RunStart, then move into floor `enter`
    /// and, with `win_entered` (a save taken at that fight's end), win its fight.
    pub fn run(
        &mut self,
        d: &mut TapeDriver,
        start: &Value,
        upto: i64,
        enter: i64,
        tape_cols: &[i64],
        win_entered: bool,
    ) -> R<Map<String, Value>> {
        for f in 1..=upto {
            self.floor = f;
            self.play_floor(d, f, enter, tape_cols)?;
        }
        self.leave(d)?;
        self.order_deck(d, upto)?;
        let mut skip: Vec<&str> = COMBAT_STREAMS.to_vec();
        if win_entered {
            skip.push("Niche");
        }
        let mut out = self.compare(d, start, &skip);
        if !win_entered {
            self.set_streams(d, start, &mut out, None);
        }
        self.set_state(d, start)?;
        self.floor = enter;
        self.enter_floor(d, enter, enter, tape_cols)?;
        if win_entered {
            if d.phase() != "combat" {
                return Err(self.fail(d, "the save's fight", "combat", d.phase()));
            }
            d.debug_win_combat();
            let mut only: Vec<&str> = COMBAT_STREAMS.to_vec();
            only.push("Niche");
            self.set_streams(d, start, &mut out, Some(&only));
            self.set_state(d, start)?;
        }
        out.insert("notes".into(), json!(self.notes));
        Ok(out)
    }

    fn enter_floor(&mut self, d: &mut TapeDriver, f: i64, upto: i64, tape_cols: &[i64]) -> R {
        let typ = flat_v(get(self.point(f)?, "map_point_type"));
        if f == 1 && !d.rm.run_state.content_locks.neow {
            return Ok(()); // Neow: the run starts in its event
        }
        if f == 1 {
            // No Neow (its epoch locked): the run starts on the map and its one move is to the starting point.
            let moves: Vec<Value> = d
                .actions()
                .into_iter()
                .filter(|a| act_is(a, "move"))
                .collect();
            if moves.len() != 1 {
                return Err(self.fail(d, "act start", "one move to the starting point", d.phase()));
            }
            return d.take(moves[0].clone());
        }
        if typ == flat("ancient") {
            // The engine opens the next act's Ancient as it leaves the boss (its boss_relic phase).
            self.leave(d)?;
            if !matches!(d.phase(), "boss_relic" | "event") {
                return Err(self.fail(d, "act start", "ancient", d.phase()));
            }
            return Ok(());
        }
        self.leave(d)?;
        let col = self.path_cols(d, f, upto, tape_cols)?;
        d.take(json!({"action": "move", "col": col}))
    }

    fn leave(&mut self, d: &mut TapeDriver) -> R {
        for _ in 0..12 {
            let acts = d.actions();
            let names = names_of(&acts);
            if names.contains("move") || d.phase() == "boss_relic" {
                return Ok(());
            }
            if contains(
                &acts,
                &json!({"action": "potion_swap", "discard_slot": null}),
            ) {
                d.rm_take_action(&json!({"action": "potion_swap", "discard_slot": null}))?;
            } else if names.contains("leave_shop") {
                d.take(json!({"action": "leave_shop"}))?;
            } else if names.contains("skip_relic") {
                d.take(json!({"action": "skip_relic"}))?;
            } else if names.contains("proceed_rewards") {
                d.take(json!({"action": "proceed_rewards"}))?;
            } else if contains(&acts, &json!({"action": "pick_card_reward", "idx": null})) {
                d.take(json!({"action": "pick_card_reward", "idx": null}))?;
            } else if names.contains("confirm_deck_selection") {
                d.take(json!({"action": "confirm_deck_selection"}))?;
            } else {
                return Ok(());
            }
        }
        Ok(())
    }

    fn play_floor(&mut self, d: &mut TapeDriver, f: i64, upto: i64, tape_cols: &[i64]) -> R {
        let p = self.point(f)?.clone();
        let ps = items(get(&p, "player_stats"))
            .first()
            .cloned()
            .unwrap_or(Value::Null);
        self.enter_floor(d, f, upto, tape_cols)?;
        let mut todo = Todo::new(&ps, &p);
        let mut finished = false;
        for _ in 0..300 {
            if !self.step(d, &mut todo)? {
                finished = true;
                break;
            }
        }
        if !finished {
            return Err(self.fail(d, "floor did not finish", "map", d.phase()));
        }
        let left = self.unexplained(d, todo.left());
        if !left.is_empty() {
            let lp = P::D(
                left.iter()
                    .map(|(k, v)| ((*k).to_string(), strs_p(v)))
                    .collect(),
            );
            self.notes
                .push(format!("floor {f}: not done {}", repr(&lp)));
            self.log(d, &format!("not done {}", repr(&lp)));
        }
        let mut gone: Vec<Value> = items(get(&ps, "potion_used")).to_vec();
        gone.extend(items(get(&ps, "potion_discarded")).iter().cloned());
        self.drop_potions(d, &gone)?;
        let i32_of = |k: &str| as_int(get(&ps, k)).map(|v| v as i32);
        d.rm.debug_set_player(
            i32_of("current_hp"),
            i32_of("max_hp"),
            i32_of("current_gold"),
        );
        Ok(())
    }

    /// Leftover history choices the engine made itself (an event's random upgrades, Crystal Sphere's finds)
    /// are no gap: drop those the deck or relics show.
    fn unexplained(
        &self,
        d: &TapeDriver,
        left: Vec<(&'static str, Vec<String>)>,
    ) -> Vec<(&'static str, Vec<String>)> {
        let deck: Vec<Key> = emit_rm::master_deck_detailed(&d.rm)
            .into_iter()
            .map(|(c, u)| card_key_up(&c, i64::from(u)))
            .collect();
        let relics: HashSet<String> = emit_rm::relics(&d.rm)
            .iter()
            .map(|r| flat(&short(r)))
            .collect();
        left.into_iter()
            .filter_map(|(k, v)| {
                let v: Vec<String> = match k {
                    "upgraded" => v
                        .into_iter()
                        .filter(|c| !deck.contains(&(c.clone(), 1)))
                        .collect(),
                    "gained" => v
                        .into_iter()
                        .filter(|c| !deck.iter().any(|x| x.0 == *c))
                        .collect(),
                    "relics" => v.into_iter().filter(|r| !relics.contains(r)).collect(),
                    _ => v,
                };
                if v.is_empty() {
                    None
                } else {
                    Some((k, v))
                }
            })
            .collect()
    }

    fn drop_potions(&self, d: &mut TapeDriver, gone: &[Value]) -> R {
        if gone.is_empty() {
            return Ok(());
        }
        let mut belt: Vec<String> = emit_rm::potions(&d.rm)
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect();
        for g in gone {
            let want = flat(&short_v(g));
            if let Some(i) = belt.iter().position(|b| flat(b) == want) {
                belt.remove(i);
            }
        }
        let names: Vec<String> = belt
            .iter()
            .map(|b| {
                if is_upper(b) {
                    b.clone()
                } else {
                    snake_lower(b).to_uppercase()
                }
            })
            .collect();
        sts2_wire::graft::set_potion_state(&mut d.rm, &names, &[]).or_else(|e| err("ValueError", e))
    }

    /// Take one decision; false when the floor is done (the map is next).
    fn step(&mut self, d: &mut TapeDriver, t: &mut Todo) -> R<bool> {
        let acts = d.actions();
        let names = names_of(&acts);
        let phase = d.phase();
        if contains(
            &acts,
            &json!({"action": "potion_swap", "discard_slot": null}),
        ) && names.len() == 1
        {
            d.rm_take_action(&json!({"action": "potion_swap", "discard_slot": null}))?;
            return Ok(true);
        }
        if names.contains("grant_deck_card") {
            return self.grant(d, t, &acts);
        }
        if let Some(verb) = DECK_VERBS.iter().find(|v| names.contains(**v)) {
            return self.deck_pick(d, t, verb, &names);
        }
        if phase == "combat" {
            d.debug_win_combat();
            return Ok(true);
        }
        if phase == "rewards" {
            return self.rewards(d, t, &names);
        }
        if phase == "card_reward" {
            let ids: Vec<String> = emit_rm::card_reward_option_ids(&d.rm)
                .iter()
                .map(|i| card_key(i).0)
                .collect();
            let want = t.take_card(&ids).filter(|w| !w.is_empty());
            let idx = want.and_then(|w| ids.iter().position(|i| *i == w));
            d.take(json!({"action": "pick_card_reward", "idx": idx}))?;
            return Ok(true);
        }
        if phase == "event" {
            return self.event(d, t);
        }
        if phase == "boss_relic" {
            let opts: Vec<String> = emit_rm::boss_relic_options(&d.rm)
                .iter()
                .map(|o| flat(o))
                .collect();
            let Some(want) = t.take_relic(&opts) else {
                if truthy(get(&t.ps, "ancient_choice")) {
                    return Err(self.fail(
                        d,
                        "ancient relic",
                        get(&t.ps, "ancient_choice"),
                        strs_p(&opts),
                    ));
                }
                return Ok(false); // the boss's floor is done; the next act's Ancient is the next floor
            };
            let idx = opts.iter().position(|o| *o == want);
            d.take(json!({"action": "pick_boss_relic", "idx": idx}))?;
            return Ok(true);
        }
        if phase == "shop" {
            return self.shop(d, t, &names);
        }
        if phase == "rest_site" {
            if !t.rest.is_empty() {
                let r = t.rest.remove(0).to_uppercase();
                d.choose_rest(&r)?;
                return Ok(true);
            }
            self.leave(d)?;
            return Ok(false);
        }
        if names.contains("collect_treasure") {
            d.take(json!({"action": "collect_treasure"}))?;
            return Ok(true);
        }
        if names.contains("pick_relic_reward") {
            d.take(json!({"action": "pick_relic_reward"}))?;
            return Ok(true);
        }
        if names.contains("move") || phase == "run_over" {
            return Ok(false);
        }
        if names.contains("proceed_rewards")
            || names.contains("leave_shop")
            || names.contains("confirm_deck_selection")
        {
            self.leave(d)?;
            return Ok(true);
        }
        let shown: Vec<Value> = acts.iter().take(8).cloned().collect();
        Err(self.fail(d, "no history decision for this screen", phase, shown))
    }

    fn grant(&mut self, d: &mut TapeDriver, t: &mut Todo, acts: &[Value]) -> R<bool> {
        let opts: Vec<Key> = emit_rm::card_grant_options(&d.rm)
            .into_iter()
            .map(|(i, u)| card_key_up(&i, i64::from(u)))
            .collect();
        let ids: Vec<String> = opts.iter().map(|o| o.0.clone()).collect();
        let Some(want) = t.take_gained(&ids) else {
            let done = json!({"action": "grant_deck_card", "idx": opts.len()});
            if contains(acts, &done) {
                d.take(done)?;
                return Ok(true);
            }
            if acts.iter().any(|a| act_is(a, "confirm_deck_selection")) {
                d.take(json!({"action": "confirm_deck_selection"}))?;
                return Ok(true);
            }
            return Err(self.fail(d, "card grant", strs_p(&t.gained), keys_p(&opts)));
        };
        let idx = ids.iter().position(|i| *i == want);
        d.take(json!({"action": "grant_deck_card", "idx": idx}))?;
        Ok(true)
    }

    fn deck_pick(
        &mut self,
        d: &mut TapeDriver,
        t: &mut Todo,
        verb: &str,
        names: &HashSet<String>,
    ) -> R<bool> {
        let deck: Vec<Key> = emit_rm::master_deck_detailed(&d.rm)
            .into_iter()
            .map(|(c, u)| card_key_up(&c, i64::from(u)))
            .collect();
        let picked: HashSet<usize> = d.rm.deck_select_picked_deck_indices().into_iter().collect();
        let up_only = matches!(verb, "upgrade_deck_card" | "smith_card");
        let src = t.list_for(verb);
        let mut di = None;
        for k in 0..src.len() {
            let want = src[k].clone();
            di = deck
                .iter()
                .enumerate()
                .position(|(i, c)| c.0 == want && (!up_only || c.1 == 0) && !picked.contains(&i));
            if di.is_some() {
                src.remove(k);
                break;
            }
        }
        let src_now = src.clone();
        let Some(di) = di else {
            if names.contains("confirm_deck_selection") {
                d.take(json!({"action": "confirm_deck_selection"}))?;
                return Ok(true);
            }
            return Err(self.fail(
                d,
                &format!("deck pick ({verb})"),
                strs_p(&src_now),
                keys_p(&deck),
            ));
        };
        let idx = d.deck_select_index(verb, di as i64)?;
        d.take(json!({"action": verb, "idx": idx}))?;
        if d.actions()
            .iter()
            .any(|a| act_is(a, "confirm_deck_selection"))
        {
            d.take(json!({"action": "confirm_deck_selection"}))?;
        }
        Ok(true)
    }

    fn rewards(&mut self, d: &mut TapeDriver, t: &mut Todo, names: &HashSet<String>) -> R<bool> {
        let entries = items(&emit_rm::reward_screen(&d.rm)).to_vec();
        for e in &entries {
            let typ = get(e, "type").as_str().unwrap_or("");
            let key = get(e, "index").to_string();
            if t.seen_entries.contains(&key) {
                continue;
            }
            t.seen_entries.insert(key);
            let take = json!({"action": "take_reward", "idx": get(e, "index")});
            if typ == "gold" {
                d.take(take)?;
                return Ok(true);
            }
            if typ == "potion" && t.take_potion(&flat_v(get(e, "id"))) {
                d.take(take)?;
                return Ok(true);
            }
            if matches!(typ, "relic" | "chest_relic")
                && t.take_relic(&[flat_v(get(e, "id"))])
                    .is_some_and(|r| !r.is_empty())
            {
                d.take(take)?;
                return Ok(true);
            }
            if matches!(typ, "card" | "special_card") && t.card_wanted() {
                d.take(take)?;
                return Ok(true);
            }
        }
        t.seen_entries.clear();
        if names.contains("proceed_rewards") {
            d.take(json!({"action": "proceed_rewards"}))?;
            return Ok(true);
        }
        Ok(false)
    }

    fn event(&mut self, d: &mut TapeDriver, t: &mut Todo) -> R<bool> {
        d.ensure_event();
        let infos = items(&emit_rm::event_option_infos_with(&d.rm, false)).to_vec();
        if t.events.is_empty() {
            if infos.is_empty() {
                return Ok(false);
            }
            let name =
                d.rm.run_state
                    .current_event
                    .map(|id| id.python_name().to_string());
            let shown: Vec<Value> = infos
                .iter()
                .map(|i| or(get(i, "loc_key"), get(i, "label")).clone())
                .collect();
            return Err(self.fail(d, "event option past the history", name, shown));
        }
        let key = t.events.remove(0);
        if key.starts_with("SEALED_DECK.") || (infos.len() == 1 && !t.events_known) {
            d.take(json!({"action": "event_choice", "idx": 0}))?;
            return Ok(true);
        }
        let event = key.split('.').next().unwrap_or("").to_string();
        let row = json!({"fields": {"Data": format!("EVENT.{event}"), "Data2": key, "OptionIndex": null}});
        let saved = d.i;
        // No tape rows to look ahead into (the last row has nothing after it). The history has no Crystal
        // Sphere clicks, so the engine plays the sphere with its own policy; its rewards are not compared.
        d.i = d.j.rows.len() - 1;
        let r = d.on_aux_event_option(&row);
        d.i = saved;
        d.sphere_floor = Value::Null;
        r?;
        if event == "CRYSTAL_SPHERE" {
            self.notes.push(format!(
                "floor {}: Crystal Sphere played by the engine's policy",
                self.floor
            ));
        }
        Ok(true)
    }

    fn shop(&mut self, d: &mut TapeDriver, t: &mut Todo, names: &HashSet<String>) -> R<bool> {
        let inv = emit_rm::shop_inventory(&d.rm);
        // Relics first: a discount relic (Membership Card) changes what the rest costs.
        for kind in ["relic", "card", "potion"] {
            let rows = items(get(&inv, &format!("{kind}s"))).to_vec();
            let ids: Vec<String> = rows
                .iter()
                .map(|e| {
                    if kind == "card" {
                        card_key(&py_str(get(e, "id"))).0
                    } else {
                        flat(&short_v(get(e, "id")))
                    }
                })
                .collect();
            let lst_len = match kind {
                "relic" => t.relics_bought.len(),
                "card" => t.gained.len(),
                _ => t.potions_bought.len(),
            };
            for k in 0..lst_len {
                let want = match kind {
                    "relic" => t.relics_bought[k].clone(),
                    "card" => t.gained[k].clone(),
                    _ => t.potions_bought[k].clone(),
                };
                if let Some(p) = ids.iter().position(|i| *i == want) {
                    let act = json!({"action": format!("shop_buy_{kind}"), "idx": p});
                    if contains(&d.actions(), &act) {
                        match kind {
                            "relic" => t.relics_bought.remove(k),
                            "card" => t.gained.remove(k),
                            _ => t.potions_bought.remove(k),
                        };
                        d.take(act)?;
                        return Ok(true);
                    }
                }
            }
        }
        if !t.removed.is_empty() && d.actions().iter().any(|a| act_is(a, "shop_remove_card")) {
            let deck: Vec<Key> = emit_rm::master_deck_detailed(&d.rm)
                .into_iter()
                .map(|(c, u)| card_key_up(&c, i64::from(u)))
                .collect();
            let want = t.removed.remove(0);
            let Some(di) = deck.iter().position(|c| c.0 == want) else {
                return Err(self.fail(d, "shop removal", want, keys_p(&deck)));
            };
            d.take(json!({"action": "shop_remove_card", "deck_idx": di}))?;
            return Ok(true);
        }
        if names.contains("leave_shop") {
            if !t.gained.is_empty() || !t.relics_bought.is_empty() {
                let mut lacked = t.gained.clone();
                lacked.extend(t.relics_bought.iter().cloned());
                self.notes.push(format!(
                    "floor {}: shop lacked {}",
                    self.floor,
                    repr(&strs_p(&lacked))
                ));
            }
            d.take(json!({"action": "leave_shop"}))?;
            return Ok(true);
        }
        Ok(false)
    }

    // ── checks at the tape's start ─────────────────────────────────
    /// Put the deck in the game's order (the history's final deck keeps the cards in the order they were
    /// added). Copies of a card are matched left to right; cards the final deck lacks stay after the card
    /// before them.
    fn order_deck(&mut self, d: &mut TapeDriver, upto: i64) -> R {
        let parts = emit_rm::debug_save_parts(&d.rm);
        let parts = items(get(&parts, "deck")).to_vec();
        let eng: Vec<String> = parts
            .iter()
            .map(|c| card_key(&py_str(get(c, "id"))).0)
            .collect();
        let fin: Vec<String> = self
            .final_deck
            .iter()
            .filter(|c| as_int(or(get(c, "floor_added_to_deck"), &json!(0))).unwrap_or(0) <= upto)
            .map(|c| card_key(&short_v(get(c, "id"))).0)
            .collect();
        let mut used: HashSet<usize> = HashSet::new();
        let mut keys: Vec<(f64, usize)> = Vec::new();
        let mut last = -1.0_f64;
        for (n, e) in eng.iter().enumerate() {
            if let Some(j) = fin
                .iter()
                .enumerate()
                .position(|(j, f)| f == e && !used.contains(&j))
            {
                used.insert(j);
                last = j as f64;
                keys.push((last, n));
            } else {
                keys.push((last + 0.5, n));
            }
        }
        keys.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let order: Vec<usize> = keys.iter().map(|k| k.1).collect();
        if order == (0..eng.len()).collect::<Vec<_>>() {
            return Ok(());
        }
        let specs: Vec<Value> = order
            .iter()
            .map(|n| {
                let c = &parts[*n];
                let up = i64::from(truthy(get(c, "upgraded")))
                    + as_int(get(c, "extra_upgrades")).unwrap_or(0);
                let mut spec = json!({"id": get(c, "id"), "upgraded": up});
                if let Some(e) = items(get(c, "enchantments")).first() {
                    spec["enchantment"] = e.clone();
                }
                spec
            })
            .collect();
        let failed = sts2_wire::graft::set_master_deck(&mut d.rm, &Value::Array(specs))
            .or_else(|e| err("ValueError", e))?;
        let moved: Vec<String> = order
            .iter()
            .enumerate()
            .filter(|(pos, n)| *pos != **n)
            .map(|(_, n)| eng[*n].clone())
            .take(6)
            .collect();
        let mut note = format!(
            "deck reordered to the game's order ({})",
            repr(&strs_p(&moved))
        );
        if !failed.is_empty() {
            note.push_str(&format!("; could not rebuild {}", repr(&strs_p(&failed))));
        }
        self.notes.push(note);
        Ok(())
    }

    /// The tape's RunStart against the engine: deck checksum, relic count, and the RNG streams not in `skip`.
    fn compare(&self, d: &TapeDriver, start: &Value, skip: &[&str]) -> Map<String, Value> {
        let st = get(start, "state");
        let mut out = Map::new();
        if truthy(get(st, "DeckCrc")) {
            let parts = emit_rm::debug_save_parts(&d.rm);
            let ok = crate::py::py_eq(
                &Value::from(deck_crc(items(get(&parts, "deck")))),
                get(st, "DeckCrc"),
            );
            out.insert("deck_crc_ok".into(), Value::from(ok));
        }
        if !get(st, "RelicCount").is_null() {
            out.insert(
                "relic_count".into(),
                json!([get(st, "RelicCount"), emit_rm::relics(&d.rm).len()]),
            );
        }
        let eng = Self::counters(d);
        let mut off = Map::new();
        for (name, want) in Self::streams(start) {
            let have = eng.get(&snake_lower(&name));
            if !skip.contains(&name.as_str()) {
                if let Some(have) = have {
                    if !crate::py::py_eq(have, &want) {
                        off.insert(snake_lower(&name), json!([want, have]));
                    }
                }
            }
        }
        out.insert("rng_off".into(), Value::Object(off));
        out
    }

    /// Every stream's count, by the tape's names in snake case (debug_save_parts has them all).
    fn counters(d: &TapeDriver) -> Map<String, Value> {
        let parts = emit_rm::debug_save_parts(&d.rm);
        let mut out = Map::new();
        for k in ["run_rngs", "player_rngs"] {
            if let Some(o) = get(&parts, k).as_object() {
                for (name, v) in o {
                    out.insert(name.clone(), get(v, "counter").clone());
                }
            }
        }
        out
    }

    /// The tape's run and player streams (tape JSON objects iterate in key order here; the Python iterates
    /// them in file order, which only orders dicts compared as dicts).
    fn streams(start: &Value) -> Vec<(String, Value)> {
        let mut s: Map<String, Value> = get(start, "run_rng")
            .as_object()
            .cloned()
            .unwrap_or_default();
        if let Some(p) = get(or(get(start, "player_rng"), &Value::Null), "0").as_object() {
            for (k, v) in p {
                s.insert(k.clone(), v.clone());
            }
        }
        s.into_iter().collect()
    }

    /// Move streams forward to the tape's counts (all, or `only`). A stream the engine has already passed can't
    /// go back: noted in `out["rng_ahead"]`.
    fn set_streams(
        &self,
        d: &mut TapeDriver,
        start: &Value,
        out: &mut Map<String, Value>,
        only: Option<&[&str]>,
    ) {
        let eng = Self::counters(d);
        let mut setting: Vec<(String, u32)> = Vec::new();
        let mut bad_value = None;
        let ahead = out.entry("rng_ahead").or_insert_with(|| json!({}));
        for (name, want) in Self::streams(start) {
            if only.is_some_and(|o| !o.contains(&name.as_str())) {
                continue;
            }
            let sn = snake_lower(&name);
            let have = eng.get(&sn).and_then(as_int);
            let w = as_int(&want);
            if let (Some(h), Some(w)) = (have, w) {
                if h > w {
                    ahead[sn] = json!([want, have]);
                    continue;
                }
            }
            match w.and_then(|w| u32::try_from(w).ok()) {
                Some(w) => setting.push((setter_name(&sn), w)),
                None => bad_value = Some(py_str(&want)),
            }
        }
        // The Python creates rng_ignored before the call that may raise.
        out.entry("rng_ignored").or_insert_with(|| json!([]));
        if let Some(v) = bad_value {
            out.insert(
                "rng_set_error".into(),
                Value::from(format!("bad counter {v}")),
            );
            return;
        }
        let seed = emit_rm::run_seed(&d.rm);
        match sts2_wire::graft::set_rng_counters(&mut d.rm, seed, &setting) {
            Ok(names) => {
                if let Some(a) = out.get_mut("rng_ignored").and_then(Value::as_array_mut) {
                    a.extend(names.into_iter().map(Value::from));
                }
            }
            Err(e) => {
                out.insert("rng_set_error".into(), Value::from(e));
            }
        }
    }

    /// The save's HP, max HP, gold and potions.
    fn set_state(&self, d: &mut TapeDriver, start: &Value) -> R {
        let st = get(start, "state");
        let i32_of = |k: &str| as_int(get(st, k)).map(|v| v as i32);
        d.rm.debug_set_player(i32_of("Hp"), i32_of("MaxHp"), i32_of("Gold"));
        if !get(st, "Potions").is_null() {
            let names: Vec<String> = items(get(st, "Potions")).iter().map(short_v).collect();
            sts2_wire::graft::set_potion_state(&mut d.rm, &names, &[])
                .or_else(|e| err("ValueError", e))?;
        }
        Ok(())
    }
}

/// Where a mid-run tape starts: (its RunStart, fast-forward through floor, floor to move into, win that
/// fight); None for a tape that starts at the run's start.
#[must_use]
pub fn plan(rows: &[Value]) -> Option<(Value, i64, i64, bool)> {
    let rs = rows
        .iter()
        .find(|r| get(r, "t").as_str() == Some("Boundary_RunStart"))?;
    if !truthy(get(rs, "floor")) {
        return None;
    }
    let rs_floor = as_int(get(rs, "floor")).unwrap_or(0);
    let first = rows
        .iter()
        .find(|r| get(r, "t").as_str() == Some("Boundary_RoomEnter"));
    let f = first.map_or(rs_floor + 1, |r| as_int(get(r, "floor")).unwrap_or(0));
    // Saved at the fight's end (CombatEnd's save): the tape opens on its rewards.
    Some((rs.clone(), f - 1, f, f == rs_floor))
}

/// The tape's map moves before its first act change.
#[must_use]
pub fn tape_move_cols(rows: &[Value]) -> Vec<i64> {
    let mut cols = Vec::new();
    for r in rows {
        match get(r, "t").as_str() {
            Some("Boundary_ActEnter") => break,
            Some("Action_NetMoveToMapCoordAction") => {
                cols.push(as_int(get(get(get(r, "action"), "destination"), "col")).unwrap_or(0));
            }
            _ => {}
        }
    }
    cols
}

/// Called on a mid-run RunStart: fast-forward, settle, and record what was found on the result.
pub fn start_from_history(d: &mut TapeDriver, rs_row: &Value) -> R {
    let Some((rs, upto, enter, win)) = plan(&d.j.rows) else {
        return err("TypeError", "cannot unpack non-iterable NoneType object");
    };
    let Some(history) = d.history.clone() else {
        let Stop::Div(mut dv) = d.diverge(
            "unsupported",
            "mid-run tape without its run history",
            get(&rs, "floor"),
            P::V(Value::Null),
        ) else {
            unreachable!()
        };
        dv.row = (
            get(rs_row, "floor").clone(),
            get(rs_row, "s").clone(),
            get(rs_row, "t").clone(),
        );
        return Err(Stop::Div(dv));
    };
    let mut hs = HistoryStart::new(&history);
    let _ = hs.act_of(d, enter)?;
    let cols = tape_move_cols(&d.j.rows[(d.i + 1).min(d.j.rows.len())..]);
    let mut out = hs.run(d, &rs, upto, enter, &cols, win)?;
    out.insert("from_floor".into(), Value::from(upto));
    out.insert("enter".into(), Value::from(enter));
    out.insert("won_entered".into(), Value::from(win));
    d.res.start = Some(Value::Object(out));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32c_known_value() {
        // RFC 3720 test vector: 32 zero bytes.
        assert_eq!(crc32c(&[0u8; 32]), 0x8A91_36AA);
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    }

    #[test]
    fn deck_crc_lines() {
        let deck = vec![
            json!({"id": "STRIKE_IRONCLAD", "upgraded": false, "extra_upgrades": 0, "enchantments": []}),
            json!({"id": "CHO_BARBS_CARD", "upgraded": true, "extra_upgrades": 0, "enchantments": [["Sharp", 2]]}),
        ];
        let want = crc32c(b"CARD.CHO_BARBS:1:ENCHANTMENT.SHARP:2\nCARD.STRIKE_IRONCLAD:0:-:0");
        assert_eq!(deck_crc(&deck), want);
        assert_eq!(game_card_id("DEPRECATED_CARD"), "DEPRECATED_CARD");
    }

    #[test]
    fn plan_reads_the_resume_point() {
        let rows = vec![
            json!({}),
            json!({"t": "Boundary_RunStart", "floor": 7}),
            json!({"t": "Boundary_RoomEnter", "floor": 8}),
        ];
        let (_, upto, enter, win) = plan(&rows).unwrap();
        assert_eq!((upto, enter, win), (7, 8, false));
        let rows = vec![
            json!({}),
            json!({"t": "Boundary_RunStart", "floor": 7}),
            json!({"t": "Boundary_RoomEnter", "floor": 7}),
        ];
        assert!(plan(&rows).unwrap().3);
        assert!(plan(&[json!({}), json!({"t": "Boundary_RunStart", "floor": 0})]).is_none());
    }

    #[test]
    fn todo_consumes_history_choices() {
        let ps = json!({
            "cards_gained": [{"id": "CARD.ANGER"}],
            "card_choices": [{"card": {"id": "CARD.ANGER"}, "was_picked": true}, {"card": {"id": "CARD.BASH"}}],
            "rest_site_choices": ["SMITH"],
        });
        let mut t = Todo::new(&ps, &json!({"map_point_type": "monster"}));
        assert!(t.card_wanted());
        assert_eq!(
            t.take_card(&["BASH".into(), "ANGER".into()]),
            Some("ANGER".into())
        );
        assert!(t.gained.is_empty());
        let left = t.left();
        assert_eq!(left, vec![("rest", vec!["SMITH".to_string()])]);
    }
}

//! Rewind prototype (Cairn Playback, docs/UNDO-VIA-SIMULATOR.md §8.8): the engine's combat state before every
//! decision of a tape, keyed by the tape record of that decision. Playback compares it with the game's state at
//! the same record, and writes it into the game's combat (a combat loader).
//!
//! Each row is `{s, t, floor, state, load}`: `state` is the engine's wire form
//! (`sts2_wire::emit::combat_state_to_value`); `load` is what a loader needs that the wire form lacks:
//! - `rngs` / `player_rngs`: every RNG stream as the game's `SerializableRng` (`counter`, `s0`..`s3`), keyed by
//!   the game's `RunRngType` / `PlayerRngType` names;
//! - `card_ids`: the game's combat card number (`NetCombatCardDb`) of every card in a pile, by `stable_idx`, and
//!   `next_card_id`, the number the next new card gets.
//! - for the combat loader's later stages: `power_uids`, `extra_turns`, `impaled`, `skip_ticks` (power uids whose
//!   next duration tick is skipped), `history` (the fight's event log), `next_choice_id` (the game's next player
//!   choice ID), `escaped` (monsters that fled, by uid) and `heist_recovered_gold` (stolen gold a killed Heist carrier
//!   handed back: the room's extra gold reward), `hunt_card_rewards` (card rewards The Hunt added for its Fatal kills,
//!   one each: the room's extra card rewards) and `swipe` (cards a Swipe thief stole, by thief and card uid).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use serde_json::{json, Map, Value};
use sts2_core::dotnet_rng::Rng;

use crate::driver::{DriverHooks, TapeDriver, R};
use crate::py::get;

/// The states collected so far: one `{s, t, floor, state, load}` per decision row met in combat.
#[derive(Default, Debug)]
pub struct Dump {
    pub rows: Vec<Value>,
    /// Only these records, when set.
    pub only: Option<BTreeSet<i64>>,
}

struct DumpHook(Rc<RefCell<Dump>>);

fn is_decision(t: &str) -> bool {
    t == "Choice" || (t.starts_with("Action_") && t != "Action_NetMoveToMapCoordAction")
}

fn rng_value(r: &Rng) -> Value {
    let [s0, s1, s2, s3] = r.mega_state();
    json!({"counter": r.counter(), "s0": s0, "s1": s1, "s2": s2, "s3": s3})
}

#[allow(clippy::many_single_char_names)] // d / c / r / s / l as in the rest of this dump
fn load_extras(d: &TapeDriver, c: &sts2_core::CombatState) -> Value {
    let r = &c.run_rng;
    let mut run = Map::new();
    for (name, rng) in [
        ("UpFront", &r.up_front),
        ("Shuffle", &r.shuffle),
        ("UnknownMapPoint", &r.unknown_map_point),
        ("CombatCardGeneration", &r.combat_card_generation),
        ("CombatPotionGeneration", &r.combat_potion_generation),
        ("CombatCardSelection", &r.combat_card_selection),
        ("CombatEnergyCosts", &r.combat_energy_costs),
        ("CombatTargets", &r.combat_targets),
        ("MonsterAi", &r.monster_ai),
        ("Niche", &r.niche),
        ("CombatOrbs", &r.combat_orbs),
        ("TreasureRoomRelics", &r.treasure_room),
    ] {
        run.insert(name.into(), rng_value(rng));
    }
    let mut player = Map::new();
    for (name, rng) in [
        ("Rewards", &r.rewards),
        ("Shops", &r.shops),
        ("Transformations", &r.transformations),
        ("NonCombatGeneration", &r.non_combat_generation),
    ] {
        player.insert(name.into(), rng_value(rng));
    }
    let (ids, next) = match d.card_numbers() {
        Ok((m, n)) => (
            Value::Object(
                m.into_iter()
                    .map(|(s, n)| (s.to_string(), json!(n)))
                    .collect(),
            ),
            json!(n),
        ),
        Err(_) => (Value::Null, Value::Null),
    };
    // Power arena uids, in the wire's order (player: creature powers, then legacy ones not already there;
    // monsters: by creature uid). A uid is handed out when a power is applied, so sorting by it gives the
    // order of application, which is the order the game lists a creature's powers in.
    let mut puids = Map::new();
    let mut player_uids: Vec<u32> = Vec::new();
    if let Some(cr) = c
        .player
        .creature_uid
        .and_then(|u| c.creatures.iter().find(|x| x.id == u.0))
    {
        player_uids.extend(cr.powers.iter().map(|p| p.0.get()));
    }
    for p in &c.player.powers {
        if !player_uids.contains(&p.0.get()) {
            player_uids.push(p.0.get());
        }
    }
    puids.insert("player".into(), json!(player_uids));
    for uid in &c.enemy_uids {
        if let Some(cr) = c.creatures.iter().find(|x| x.id == uid.0) {
            let l: Vec<u32> = cr.powers.iter().map(|p| p.0.get()).collect();
            puids.insert(uid.0.get().to_string(), json!(l));
        }
    }
    // Powers whose next duration tick is skipped (`PowerModel.SkipNextDurationTick`; for Ritual the game's
    // `_wasJustAppliedByEnemy`), by power uid.
    let mut all_uids: Vec<u32> = player_uids.clone();
    for uid in &c.enemy_uids {
        if let Some(cr) = c.creatures.iter().find(|x| x.id == uid.0) {
            all_uids.extend(cr.powers.iter().map(|p| p.0.get()));
        }
    }
    // Who applied each power (`PowerModel.Applier`: Hex ends when its applier dies, `HexPower.AfterDeath`), by power
    // uid: the applier's creature uid, or "player".
    let appliers: Map<String, Value> = all_uids
        .iter()
        .filter_map(|u| {
            let p = std::num::NonZeroU32::new(*u).and_then(|id| c.powers.get_by_id(id))?;
            p.applier.map(|a| {
                let who = if Some(a) == c.player.creature_uid {
                    json!("player")
                } else {
                    json!(a.0.get())
                };
                (u.to_string(), who)
            })
        })
        .collect();
    let skip_ticks: Vec<u32> = all_uids
        .into_iter()
        .filter(|u| {
            std::num::NonZeroU32::new(*u)
                .and_then(|id| c.powers.get_by_id(id))
                .is_some_and(|p| p.skip_next_tick)
        })
        .collect();
    // Monsters that escaped rather than died (the game's `CombatState.EscapedCreatures`, which the gold reward reads:
    // `EncounterModel.CalculateGoldProportion`): HP 0 with an escape as their last move, by creature uid.
    let escaped: Vec<u32> = c
        .creatures
        .iter()
        .filter(|cr| {
            cr.current_hp <= 0
                && cr.intent_history.last_kind == Some(sts2_core::monsters::IntentKindTag::Escape)
        })
        .map(|cr| cr.id.get())
        .collect();
    // Cards stolen this combat by a Swipe thief (the game's `SwipePower.StolenCard`, removed from the run deck at the
    // steal and given back when the thief dies): the thief's creature uid, the stolen combat card's uid (keyed as in
    // `card_ids`; from its master-deck index) and whether it was given back.
    let swipe: Vec<Value> = c
        .swipe_stolen
        .iter()
        .map(|s| {
            let card = s.deck_index.and_then(|i| c.deck_link.and_then(|l| l.uid_of(i))).map(sts2_core::CardUid::get);
            json!({"thief": s.thief.0.get(), "card": card, "deck_index": s.deck_index, "reclaimed": s.reclaimed})
        })
        .collect();
    // The Fool's impaled arrows as the game keeps them (`ImpaledPower.arrowSources`, its `HitCounter`), by
    // creature uid: the arrow-slot indices in FIFO order and the counter.
    let impaled: Map<String, Value> = sts2_core::fool::fool(c)
        .map(|f| {
            f.impaled
                .iter()
                .map(|(uid, slots)| {
                    let counter = sts2_core::fool::impaled_hit_counter(c, *uid);
                    (
                        uid.0.get().to_string(),
                        json!({"slots": slots.to_vec(), "hit_counter": counter}),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    // Cards' saved properties as a save writes them (`save::card_props`: Genetic Algorithm's block, The Scythe's
    // damage, ...), by `stable_idx` (the card uid): a card the play grew keeps them in the game's fields.
    let card_props: Map<String, Value> = c
        .cards
        .as_slice()
        .iter()
        .filter_map(|k| crate::save::card_props(k).map(|p| (k.uid.get().to_string(), p)))
        .collect();
    json!({"rngs": run, "player_rngs": player, "card_ids": ids, "next_card_id": next, "power_uids": puids,
        "card_props": card_props, "power_appliers": appliers,
        "extra_turns": c.combat_log.extra_turns_taken_this_combat, "impaled": impaled, "skip_ticks": skip_ticks,
        "history": history(c), "next_choice_id": d.next_choice_id(), "escaped": escaped,
        "heist_recovered_gold": c.heist_recovered_gold, "hunt_card_rewards": hunt_card_rewards(c), "swipe": swipe,
        "run_relics": run_relics(&d.rm.run_state), "relic_bags": relic_bags(&d.rm.run_state)})
}

/// The run's relics in order (the game's `Player.Relics`). A fight's own relic rows are only the ones with a combat
/// side, so a relic obtained or removed during the fight (a dev console `relic` command) shows only here.
fn run_relics(rs: &sts2_core::runstate::RunState) -> Value {
    Value::Array(rs.relics.iter().map(|r| json!(r.to_python_name())).collect())
}

/// The player's and the shared relic grab bags, by rarity, in order (`RelicGrabBag._deques`). The loader takes from
/// them only where a relic it removes goes back in: `RelicCmd.Obtain` took it out of both.
fn relic_bags(rs: &sts2_core::runstate::RunState) -> Value {
    let bag = |m: &std::collections::BTreeMap<sts2_core::runstate::RelicRarity, Vec<sts2_core::RelicId>>| {
        let o: Map<String, Value> = m
            .iter()
            .map(|(k, v)| (format!("{k:?}"), Value::Array(v.iter().map(|r| json!(r.to_python_name())).collect())))
            .collect();
        Value::Object(o)
    };
    json!({"player": bag(&rs.relic_grab_bag_by_rarity), "shared": bag(&rs.shared_relic_grab_bag_by_rarity)})
}

/// The card rewards The Hunt added to the room so far this fight: the game's `TheHunt.OnPlay` adds one
/// (`CombatRoom.AddExtraReward`, a 3-card reward for the room) per Fatal kill. A load past such a kill skips it, so
/// the loader adds them to the live room.
fn hunt_card_rewards(c: &sts2_core::CombatState) -> u16 {
    c.combat_log.extra_card_rewards_this_combat
}

fn log_creature(c: &sts2_core::event_log::LogCreature) -> Value {
    match c {
        sts2_core::event_log::LogCreature::Player(_) => json!("player"),
        sts2_core::event_log::LogCreature::Monster { uid, .. } => json!(uid),
    }
}

/// The combat's history (the game's `CombatHistory`) as the engine logged it, one compact row per entry:
/// `[round, side ("P"/"E"), kind, fields]`, where a creature is `"player"` or its uid and a card is its id
/// (the log has no card instance). Rows the game has no entry for (power flashes, orb evokes) are left out.
fn history(c: &sts2_core::CombatState) -> Value {
    use sts2_core::event_log::EventLogEntry as E;
    let rows: Vec<Value> = c
        .combat_log
        .event_log
        .rows()
        .iter()
        .filter_map(|r| {
            let f = match &r.entry {
                E::CardPlayStarted { card, upgraded, energy_spent, auto_played, target } => json!({
                    "card": card.to_python_name(), "up": upgraded, "energy": energy_spent,
                    "auto": auto_played, "target": target}),
                E::CardPlayFinished { card, upgraded } => json!({"card": card.to_python_name(), "up": upgraded}),
                E::MonsterMove { monster, move_id } => json!({"monster": log_creature(monster), "move": move_id}),
                E::DamageReceived { dealer, receiver, unblocked, blocked, .. } => json!({
                    "dealer": dealer.as_ref().map(log_creature), "receiver": log_creature(receiver),
                    "unblocked": unblocked, "blocked": blocked}),
                E::BlockGained { receiver, amount } => json!({"receiver": log_creature(receiver), "amount": amount}),
                E::PowerReceived { applier, receiver, power, amount } => json!({
                    "applier": applier.as_ref().map(log_creature), "receiver": log_creature(receiver),
                    "power": power.python_name(), "amount": amount}),
                E::CardDrawn { card, upgraded, from_hand_draw } => json!({
                    "card": card.to_python_name(), "up": upgraded, "hand_draw": from_hand_draw}),
                E::CardGenerated { card, upgraded, by_player, .. } => json!({
                    "card": card.to_python_name(), "up": upgraded, "by_player": by_player}),
                E::CardDiscarded { card, upgraded } | E::CardExhausted { card, upgraded } => json!({
                    "card": card.to_python_name(), "up": upgraded}),
                E::OrbChanneled { orb } => json!({"orb": format!("{orb:?}")}),
                E::PotionUsed { potion, target } => json!({"potion": potion.python_name(), "target": target}),
                E::EnergySpent { amount } => json!({"amount": amount}),
                E::PowerFlashed { .. } | E::OrbEvoked { .. } => return None,
            };
            let side = if matches!(r.side, sts2_core::Side::Player) { "P" } else { "E" };
            Some(json!([r.round, side, r.entry.kind(), f]))
        })
        .collect();
    Value::Array(rows)
}

impl DriverHooks for DumpHook {
    fn after_step(&mut self, d: &TapeDriver, ri: usize) -> R {
        let Some(c) = &d.rm.combat else { return Ok(()) };
        let Some(next) = d.j.rows.get(ri + 1) else {
            return Ok(());
        };
        let t = get(next, "t").as_str().unwrap_or("");
        if !is_decision(t) {
            return Ok(());
        }
        if let Some(only) = &self.0.borrow().only {
            if !get(next, "s").as_i64().is_some_and(|s| only.contains(&s)) {
                return Ok(());
            }
        }
        let state = sts2_wire::emit::combat_state_to_value(c)
            .unwrap_or_else(|e| json!({"error": e.to_string()}));
        let load = load_extras(d, c);
        self.0.borrow_mut().rows.push(json!({
            "s": get(next, "s"), "t": t, "floor": d.res.floor.clone(), "state": state, "load": load,
        }));
        Ok(())
    }
}

/// Attach the dump to a driver before `run`.
pub fn attach(d: &mut TapeDriver) -> Rc<RefCell<Dump>> {
    attach_only(d, None)
}

/// Attach the dump to a driver before `run`, keeping only the decisions at `only` (all when `None`).
pub fn attach_only(d: &mut TapeDriver, only: Option<BTreeSet<i64>>) -> Rc<RefCell<Dump>> {
    d.rm.set_record_combat_history(true);
    let dump = Rc::new(RefCell::new(Dump {
        rows: Vec::new(),
        only,
    }));
    d.hooks = Some(Box::new(DumpHook(Rc::clone(&dump))));
    dump
}

#[cfg(test)]
mod tests {
    /// The Hunt's count rides as the engine keeps it: one per Fatal kill, 0 in a fight without one.
    #[test]
    fn hunt_card_rewards_count_the_fatal_kills() {
        let mut c = sts2_core::CombatState::default();
        assert_eq!(super::hunt_card_rewards(&c), 0);
        c.combat_log.extra_card_rewards_this_combat = 2;
        assert_eq!(super::hunt_card_rewards(&c), 2);
    }
}

//! `console.rs` against the engine, on a fresh run (no tape rows).

use cairn_sim::console::{apply, apply_recorded, COMBAT_ONLY, UNSUPPORTED};
use cairn_sim::driver::TapeDriver;
use cairn_sim::py::flat;
use sts2_wire::emit::run_manager as emit_rm;

fn driver(name: &str) -> TapeDriver {
    let header = r#"{"t":"tape_header","file":"console.spgn","seed":"CONSOLETEST","build":"v0.114.0","characters":["CHARACTER.IRONCLAD"],"ascension":0,"game_mode":1,"modifiers":[],"player_count":1}"#;
    let path =
        std::env::temp_dir().join(format!("cairn-console-{}-{name}.jsonl", std::process::id()));
    std::fs::write(&path, format!("{header}\n")).expect("write tape");
    let tape = cairn_sim::tape::load(&path).expect("load");
    std::fs::remove_file(&path).ok();
    TapeDriver::new(tape, false, 0, None).expect("new")
}

fn why(d: &mut TapeDriver, line: &str) -> Option<&'static str> {
    let mut words = line.split_whitespace().map(String::from);
    let command = words.next().expect("command");
    apply(d, &command, &words.collect::<Vec<_>>()).expect(line)
}

fn ok(d: &mut TapeDriver, line: &str) {
    assert_eq!(why(d, line), None, "{line}");
}

fn stops(d: &mut TapeDriver, line: &str) {
    assert!(why(d, line).is_some(), "{line}");
}

fn fight(d: &mut TapeDriver) {
    for _ in 0..20 {
        if d.phase() == "combat" {
            return;
        }
        let first = d.actions()[0].clone();
        d.rm_take_action(&first).expect("action");
    }
    panic!("no fight reached");
}

fn relics(d: &TapeDriver) -> Vec<String> {
    emit_rm::relics(&d.rm)
        .iter()
        .map(|x| x.trim_start_matches("RELIC.").to_string())
        .collect()
}

fn deck(d: &TapeDriver) -> Vec<String> {
    emit_rm::master_deck(&d.rm)
}

#[test]
fn gold() {
    let d = &mut driver("gold");
    let start = d.rm.run_state.gold;
    for line in ["gold 99", "gold -50", "gold 0", "gold x", "gold"] {
        ok(d, line);
    }
    assert_eq!(d.rm.run_state.gold, start + 99);
    ok(d, "relic BOWLER_HAT");
    let start = d.rm.run_state.gold;
    ok(d, "gold 10");
    assert_eq!(d.rm.run_state.gold, start + 12);
    ok(d, "relic ECTOPLASM");
    ok(d, "gold 10");
    assert_eq!(d.rm.run_state.gold, start + 12);
}

#[test]
fn heal() {
    let d = &mut driver("heal");
    d.rm.debug_set_player(Some(10), None, None);
    ok(d, "heal 5");
    assert_eq!(d.rm.run_state.current_hp, 15);
    ok(d, "heal -5");
    ok(d, "heal 5 1"); // no fight, so no ally to look up
    assert_eq!(d.rm.run_state.current_hp, 15);
    ok(d, "heal 999");
    assert_eq!(d.rm.run_state.current_hp, d.rm.run_state.max_hp);
}

#[test]
fn heal_in_fight_lasts() {
    let d = &mut driver("heal-fight");
    fight(d);
    d.rm.debug_set_player(Some(10), None, None);
    ok(d, "heal 5 0");
    assert_eq!(d.combat().expect("combat")["player"]["hp"], 15);
    d.debug_win_combat();
    assert_eq!(d.rm.run_state.current_hp, 15);
}

#[test]
fn die() {
    let d = &mut driver("die");
    ok(d, "die");
    assert!(d.won);
    assert_eq!(d.rm.run_state.current_hp, 0);
    let d = &mut driver("die-tail");
    ok(d, "relic LIZARD_TAIL");
    stops(d, "die");
}

#[test]
fn potion() {
    let d = &mut driver("potion");
    let slots = usize::try_from(d.rm.run_state.max_potion_slots).expect("slots");
    for _ in 0..=slots {
        ok(d, "potion fire_potion");
    }
    let belt = emit_rm::potions(&d.rm);
    assert_eq!(belt.len(), slots);
    assert!(belt.iter().all(|p| flat(p) == "FIREPOTION"), "{belt:?}");
    stops(d, "potion NOT_A_POTION");
    let d = &mut driver("potion-sozu");
    ok(d, "relic SOZU");
    ok(d, "potion FIRE_POTION");
    assert!(emit_rm::potions(&d.rm).is_empty());
}

#[test]
fn relic_add_remove() {
    let d = &mut driver("relic");
    let before = relics(d);
    let plus = |extra: &str| [before.clone(), vec![extra.to_string()]].concat();
    ok(d, "relic anchor");
    assert_eq!(relics(d), plus("ANCHOR"));
    stops(d, "relic ANCHOR"); // a second copy
    ok(d, "relic remove ANCHOR");
    ok(d, "relic remove ANCHOR"); // not held: the game does nothing
    ok(d, "relic add STRAWBERRY");
    assert_eq!(relics(d), plus("STRAWBERRY"));
    stops(d, "relic ASTROLABE");
    stops(d, "relic ANCH");
    fight(d);
    ok(d, "relic ANCHOR"); // not held: added to the run and the fight
}

fn fight_relics(d: &TapeDriver) -> Vec<String> {
    let state = d.rm.combat.as_ref().expect("fight");
    state
        .relics
        .iter()
        .map(|r| format!("{:?}", r.kind))
        .collect()
}

#[test]
fn relic_in_fight() {
    let d = &mut driver("relic-fight");
    fight(d);
    let before = fight_relics(d);
    ok(d, "relic KUNAI");
    assert_eq!(
        fight_relics(d),
        [before.clone(), vec!["Kunai".to_string()]].concat()
    );
    assert!(relics(d).contains(&"KUNAI".to_string()));
    ok(d, "relic remove KUNAI");
    assert_eq!(fight_relics(d), before);
    stops(d, "relic STRAWBERRY"); // its max HP would be lost to the fight
    d.debug_win_combat();
    ok(d, "relic ANCHOR");
}

#[test]
fn potion_in_fight() {
    let d = &mut driver("potion-fight");
    fight(d);
    let belt = |d: &TapeDriver| d.rm.combat.as_ref().expect("fight").player.potions.len();
    let n = belt(d);
    ok(d, "potion FIRE_POTION");
    assert_eq!(belt(d), n + 1);
    stops(d, "potion NOT_A_POTION");
    d.debug_win_combat();
    assert_eq!(
        emit_rm::potions(&d.rm).len(),
        n + 1,
        "the fight writes its belt back"
    );
}

#[test]
fn card_deck_runs_hooks() {
    let d = &mut driver("card");
    ok(d, "relic FROZEN_EGG");
    ok(d, "relic LUCKY_FYSH");
    let (gold, n) = (d.rm.run_state.gold, deck(d).len());
    ok(d, "card INFLAME Deck");
    assert_eq!(
        emit_rm::master_deck_detailed(&d.rm)[n..],
        [("Inflame".to_string(), true)]
    );
    assert!(d.rm.run_state.gold > gold);
    ok(d, "card INFLAME"); // the hand, outside a fight: the game rejects it
    ok(d, "card INFLAME nowhere");
    assert_eq!(deck(d).len(), n + 1);
    ok(d, "card NOT_A_CARD Deck"); // the game finds no such card
    ok(d, "card INFLAME+ Deck"); // not an exact id: the game finds no card
    assert_eq!(deck(d).len(), n + 1);
}

fn pile_len(d: &TapeDriver, pile: &str) -> usize {
    let state = d.rm.combat.as_ref().expect("fight");
    match pile {
        "hand" => state.player.hand.len(),
        "discard" => state.player.discard.len(),
        "exhaust" => state.player.exhaust.len(),
        _ => state.player.draw.len(),
    }
}

fn last_in(d: &TapeDriver, pile: &str) -> String {
    let state = d.rm.combat.as_ref().expect("fight");
    let last = match pile {
        "hand" => state.player.hand.last(),
        "discard" => state.player.discard.last(),
        _ => state.player.exhaust.last(),
    };
    let uid = *last.expect("a card");
    format!("{:?}", state.cards[uid.0.get() as usize - 1].card_id)
}

#[test]
fn card_in_fight() {
    let d = &mut driver("card-fight");
    fight(d);
    let deck_len = deck(d).len();
    let hand = pile_len(d, "hand");
    ok(d, "card INFLAME");
    assert_eq!(pile_len(d, "hand"), hand + 1);
    assert_eq!(last_in(d, "hand"), "Inflame");
    ok(d, "card WOUND Discard");
    assert_eq!(last_in(d, "discard"), "Wound");
    ok(d, "card BASH 4"); // the pile by number: Exhaust
    assert_eq!(last_in(d, "exhaust"), "Bash");
    let (hand, draw) = (pile_len(d, "hand"), pile_len(d, "draw"));
    ok(d, "card INFLAME+"); // not an exact id: the game finds no card
    ok(d, "card INFLAME nowhere");
    ok(d, "card INFLAME None");
    assert_eq!((pile_len(d, "hand"), pile_len(d, "draw")), (hand, draw));
    ok(d, "card NOT_A_CARD"); // the game finds no such card
    stops(d, "card INFLAME Draw");
    stops(d, "card INFLAME Play");
    // A full hand: the game refuses the command.
    while pile_len(d, "hand") < 10 {
        ok(d, "card INFLAME Hand");
    }
    let discard = pile_len(d, "discard");
    ok(d, "card INFLAME");
    assert_eq!((pile_len(d, "hand"), pile_len(d, "discard")), (10, discard));
    // None of it reaches the deck, and the cards are gone after the fight.
    assert_eq!(deck(d).len(), deck_len);
    d.debug_win_combat();
    assert_eq!(deck(d).len(), deck_len);
}

#[test]
fn remove_card_deck() {
    let d = &mut driver("remove");
    let mut want = deck(d);
    ok(d, "remove_card BASH Deck");
    let bash = want.iter().position(|c| c == "Bash").expect("Bash");
    want.remove(bash);
    assert_eq!(deck(d), want);
    ok(d, "remove_card INFLAME Deck"); // not in the deck
    ok(d, "remove_card BASH"); // the hand, outside a fight
    assert_eq!(deck(d), want);
    ok(d, "card ASCENDERS_BANE Deck");
    stops(d, "remove_card ASCENDERS_BANE Deck");
}

#[test]
fn combat_only_and_unsupported() {
    let d = &mut driver("combat-only");
    let outside: Vec<String> = COMBAT_ONLY
        .iter()
        .map(|(c, _)| {
            if *c == "win" {
                (*c).to_string()
            } else {
                format!("{c} 1")
            }
        })
        .collect();
    for line in &outside {
        ok(d, line);
    }
    for (command, _) in UNSUPPORTED {
        stops(d, &format!("{command} X"));
    }
    for line in [
        "energy 3",
        "kill",
        "kill all",
        "upgrade 0",
        "remove_card BASH",
    ] {
        ok(d, line); // the game fails outside a fight
    }
    stops(d, "win run");
    stops(d, "something_new");
    ok(d, "travel");
    fight(d);
    for line in &outside {
        stops(d, line);
    }
}

#[test]
fn gold_in_fight_lasts() {
    let d = &mut driver("gold-fight");
    ok(d, "relic LUCKY_FYSH");
    fight(d);
    let start = d.rm.run_state.gold;
    ok(d, "gold 10");
    ok(d, "card INFLAME Deck"); // Lucky Fysh's gold, in a fight
    let gained = d.rm.combat.as_ref().expect("fight").gold - start;
    assert!(gained > 10, "{gained}");
    d.debug_win_combat();
    assert!(
        d.rm.run_state.gold >= start + gained,
        "the fight's gold is the run's after it"
    );
}

fn energy_now(d: &TapeDriver) -> i32 {
    d.rm.combat.as_ref().expect("fight").player.energy
}

#[test]
fn energy_in_fight() {
    let d = &mut driver("energy");
    fight(d);
    let start = energy_now(d);
    ok(d, "energy 7");
    assert_eq!(energy_now(d), start + 7);
    for line in ["energy -1", "energy x", "energy"] {
        ok(d, line); // the game rejects these
    }
    assert_eq!(energy_now(d), start + 7);
}

#[test]
fn upgrade_in_fight() {
    let d = &mut driver("upgrade");
    fight(d);
    let upgraded = |d: &TapeDriver, i: usize| {
        let state = d.rm.combat.as_ref().expect("fight");
        sts2_core::card_by_uid(&state.cards, state.player.hand[i])
            .expect("card")
            .upgraded
    };
    assert!(!upgraded(d, 1));
    ok(d, "upgrade 1");
    assert!(upgraded(d, 1));
    ok(d, "upgrade 1"); // already at its max level: the game refuses
    assert!(!upgraded(d, 0));
    ok(d, "upgrade");
    assert!(upgraded(d, 0));
    for line in ["upgrade 99", "upgrade -1", "upgrade x"] {
        ok(d, line);
    }
    assert!(
        deck(d).iter().all(|c| !c.ends_with('+')),
        "the deck is untouched"
    );
}

#[test]
fn remove_card_in_fight() {
    let d = &mut driver("remove-fight");
    fight(d);
    let deck_before = deck(d);
    ok(d, "card INFLAME");
    let hand = pile_len(d, "hand");
    ok(d, "remove_card INFLAME");
    assert_eq!(pile_len(d, "hand"), hand - 1);
    ok(d, "remove_card INFLAME"); // none left in hand
    ok(d, "remove_card INFLAME+");
    ok(d, "remove_card INFLAME discard"); // the game: "Unsupported pile."
    assert_eq!(pile_len(d, "hand"), hand - 1);
    assert_eq!(deck(d), deck_before);
    // The deck, in a fight: the run's deck loses its first copy; the fight is untouched.
    let (hand, draw) = (pile_len(d, "hand"), pile_len(d, "draw"));
    ok(d, "remove_card BASH Deck");
    assert_eq!(deck(d).len(), deck_before.len() - 1);
    assert_eq!(d.phase(), "combat");
    assert_eq!((pile_len(d, "hand"), pile_len(d, "draw")), (hand, draw));
}

#[test]
fn kill_in_fight() {
    let d = &mut driver("kill");
    fight(d);
    ok(d, "kill 9"); // no such enemy: the game refuses
    assert_eq!(d.phase(), "combat");
    ok(d, "kill all");
    assert_ne!(d.phase(), "combat", "the fight is won");
    let d = &mut driver("kill-one");
    fight(d);
    let alive = |d: &TapeDriver| {
        d.rm.combat.as_ref().map_or(0, |s| {
            s.enemy_uids
                .iter()
                .filter(|u| s.creatures.iter().any(|c| c.id == u.0 && c.current_hp > 0))
                .count()
        })
    };
    let n = alive(d);
    ok(d, "kill");
    assert!(n == 1 && d.phase() != "combat" || alive(d) == n - 1);
}

fn enemy_ids(d: &TapeDriver) -> Vec<String> {
    d.enemies()
        .expect("fight")
        .iter()
        .map(|e| {
            e.get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        })
        .collect()
}

#[test]
fn fight_enters_an_encounter_on_a_new_floor_off_the_map() {
    let d = &mut driver("fight");
    let floor = d.rm.run_state.total_floor;
    let history = d.rm.run_state.map_point_history.len();
    let coord = d.rm.run_state.current_room.and_then(|r| r.map_coord);
    // An encounter whose monsters do not draw from its RNG: any seed will do, so a tape without one replays.
    ok(d, "fight THIEVING_HOPPER_WEAK");
    assert_eq!(d.phase(), "combat");
    assert_eq!(d.rm.run_state.total_floor, floor + 1);
    assert_eq!(d.rm.run_state.map_point_history.len(), history + 1);
    assert_eq!(
        d.rm.run_state.current_room.and_then(|r| r.map_coord),
        coord,
        "the map position stays"
    );
    assert_eq!(enemy_ids(d).len(), 1);
    // Typed in the fight: the game leaves it for another, which is not modelled.
    stops(d, "fight THIEVING_HOPPER_WEAK");
}

#[test]
fn fight_takes_its_seed_from_the_argument_or_the_tape() {
    // SLIMES_WEAK draws its slimes from the encounter's RNG: without a seed the fight cannot be followed.
    let d = &mut driver("fight-seedless");
    stops(d, "fight SLIMES_WEAK");
    assert_ne!(d.phase(), "combat");

    let roster = |seed: u64, recorded: bool| {
        let d = &mut driver(&format!("fight-{seed}-{recorded}"));
        let why = if recorded {
            apply_recorded(d, "fight", &["SLIMES_WEAK".to_string()], Some(seed)).expect("fight")
        } else {
            apply(d, "fight", &["slimes_weak".to_string(), seed.to_string()]).expect("fight")
        };
        assert_eq!(why, None);
        assert_eq!(d.phase(), "combat");
        enemy_ids(d)
    };
    // The same seed builds the same fight, given as an argument or recorded (E14 part B); 2^64 - 1 is a valid seed.
    assert_eq!(roster(12_345, false), roster(12_345, true));
    assert!(!roster(u64::MAX, true).is_empty());
    // Some two seeds pick different slimes.
    let first = roster(0, true);
    assert!(
        (1..40).any(|s| roster(s, true) != first),
        "the seed picks the slimes"
    );
}

#[test]
fn fight_the_game_refuses() {
    let d = &mut driver("fight-refused");
    for line in [
        "fight",
        "fight THIEVING_HOPPER_WEAK 1 2",
        "fight THIEVING_HOPPER_WEAK -1",
        "fight THIEVING_HOPPER_WEAK x",
    ] {
        ok(d, line);
        assert_ne!(d.phase(), "combat", "{line}");
    }
    stops(d, "fight NO_SUCH_ENCOUNTER");
}

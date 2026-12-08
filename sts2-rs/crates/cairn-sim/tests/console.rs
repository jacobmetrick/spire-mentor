//! `console.rs` against the engine, on a fresh run (no tape rows).

use cairn_sim::console::{apply, COMBAT_ONLY, UNSUPPORTED};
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
    stops(d, "relic ANCHOR");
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
    stops(d, "card NOT_A_CARD Deck");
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
    stops(d, "card NOT_A_CARD");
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
    stops(d, "win run");
    stops(d, "something_new");
    ok(d, "travel");
    fight(d);
    for line in outside.iter().map(String::as_str).chain([
        "remove_card BASH",
        "potion FIRE_POTION",
        "gold 5",
    ]) {
        stops(d, line);
    }
}

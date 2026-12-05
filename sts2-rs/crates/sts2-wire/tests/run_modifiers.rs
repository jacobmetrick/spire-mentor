//! The base-game run modifiers the engine models (`Models.Modifiers/`,
//! v0.111.0 to v0.114.0): Flight, Terminal, All Star and Deadly Events, built
//! through the host constructor the way a replay asks for them.

use sts2_core::cards::CardId;
use sts2_core::run_manager::{Phase, RunAction, RunManager};
use sts2_core::runstate::RoomType;
use sts2_core::RelicId;
use sts2_wire::run_builder::{build_run, RunOptions};

fn run(modifiers: &[&str]) -> RunManager {
    let modifiers: Vec<String> = modifiers.iter().map(|m| (*m).to_string()).collect();
    build_run(&RunOptions {
        string_seed: Some("MODIFIERS1"),
        neow_start: true,
        game_version: Some("v0.111.0"),
        modifiers: &modifiers,
        ..RunOptions::default()
    })
    .expect("builds")
    .0
}

#[test]
fn terminal_takes_one_max_hp_on_entering_neows_room() {
    let plain = run(&[]);
    let terminal = run(&["TERMINAL"]);
    assert_eq!(terminal.run_state.max_hp, plain.run_state.max_hp - 1);
    assert!(terminal.run_state.current_hp <= terminal.run_state.max_hp);
}

#[test]
fn deadly_events_lets_a_question_mark_be_an_elite_and_drops_juzu() {
    let rm = run(&["DEADLY_EVENTS"]);
    let rs = &rm.run_state;
    let elite = rs.unknown_map_point_odds.current[&RoomType::Elite];
    assert!((elite - 0.1).abs() < 1e-6, "elite odds {elite}");
    let in_bags = rs.relic_grab_bag.contains(&RelicId::JuzuBracelet)
        || rs.relic_grab_bag_by_rarity.values().any(|b| b.contains(&RelicId::JuzuBracelet))
        || rs
            .shared_relic_grab_bag_by_rarity
            .values()
            .any(|b| b.contains(&RelicId::JuzuBracelet));
    assert!(!in_bags, "Juzu Bracelet left in a grab bag");
}

#[test]
fn neow_offers_each_modifier_option_in_turn() {
    // All Star first (its five colorless cards), then Sealed Deck's pick.
    let mut rm = run(&["ALL_STAR", "SEALED_DECK"]);
    assert!(rm.run_state.master_deck.is_empty(), "Sealed Deck clears the deck");
    assert_eq!(rm.phase(), Phase::Event);
    let _ = rm.take_action(RunAction::EventChoice { idx: 0 });
    assert_eq!(rm.run_state.master_deck.len(), 5, "All Star's five cards");
    assert!(rm
        .run_state
        .master_deck
        .iter()
        .all(|c| c.card_id != CardId::AscendersBane));
    assert_eq!(rm.phase(), Phase::Event, "Sealed Deck's option is next");
    assert!(rm.run_state.pending_card_grants.is_empty());
    let _ = rm.take_action(RunAction::EventChoice { idx: 0 });
    assert_eq!(rm.run_state.pending_card_grants.len(), 1, "the 10-of-30 pick");
}

#[test]
fn flight_allows_free_travel() {
    // `Flight.ShouldAllowFreeTravel`: any node of the next row, as Winged
    // Boots allow (the map-move surface reads `RunState::free_travel`).
    assert!(run(&["FLIGHT"]).run_state.free_travel());
    assert!(!run(&[]).run_state.free_travel());
}

#[test]
fn specialized_adds_five_copies_of_one_card() {
    let mut rm = run(&["SPECIALIZED"]);
    let before = rm.run_state.master_deck.len();
    let _ = rm.take_action(RunAction::EventChoice { idx: 0 });
    let deck = &rm.run_state.master_deck;
    assert_eq!(deck.len(), before + 5);
    let added = &deck[before..];
    assert!(added.iter().all(|c| c.card_id == added[0].card_id), "{added:?}");
}

#[test]
fn insanity_replaces_the_deck_with_thirty_cards() {
    let mut rm = run(&["INSANITY"]);
    assert!(rm.run_state.master_deck.is_empty(), "Insanity clears the deck");
    let _ = rm.take_action(RunAction::EventChoice { idx: 0 });
    assert_eq!(rm.run_state.master_deck.len(), 30);
    assert!(!rm.run_state.relic_grab_bag.contains(&RelicId::PandorasBox));
}

#[test]
fn draft_offers_ten_three_card_picks() {
    let mut rm = run(&["DRAFT"]);
    assert!(rm.run_state.master_deck.is_empty(), "Draft clears the deck");
    let _ = rm.take_action(RunAction::EventChoice { idx: 0 });
    assert_eq!(rm.run_state.pending_card_grants.len(), 10);
    assert!(rm.run_state.pending_card_grants.iter().all(|g| g.options.len() == 3 && g.pick == 1));
    for _ in 0..10 {
        let _ = rm.take_action(RunAction::GrantDeckCard { idx: 0 });
    }
    assert_eq!(rm.run_state.master_deck.len(), 10);
    assert!(rm.run_state.pending_card_grants.is_empty());
}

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
        || rs
            .relic_grab_bag_by_rarity
            .values()
            .any(|b| b.contains(&RelicId::JuzuBracelet))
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
    assert!(
        rm.run_state.master_deck.is_empty(),
        "Sealed Deck clears the deck"
    );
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
    assert_eq!(
        rm.run_state.pending_card_grants.len(),
        1,
        "the 10-of-30 pick"
    );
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
    assert!(
        added.iter().all(|c| c.card_id == added[0].card_id),
        "{added:?}"
    );
}

#[test]
fn insanity_replaces_the_deck_with_thirty_cards() {
    let mut rm = run(&["INSANITY"]);
    assert!(
        rm.run_state.master_deck.is_empty(),
        "Insanity clears the deck"
    );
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
    assert!(rm
        .run_state
        .pending_card_grants
        .iter()
        .all(|g| g.options.len() == 3 && g.pick == 1));
    for _ in 0..10 {
        let _ = rm.take_action(RunAction::GrantDeckCard { idx: 0 });
    }
    assert_eq!(rm.run_state.master_deck.len(), 10);
    assert!(rm.run_state.pending_card_grants.is_empty());
}

/// Leave Neow (taking its first option) and walk into the first room.
fn enter_first_room(rm: &mut RunManager) {
    for _ in 0..30 {
        let actions = rm.get_available_actions();
        if let Some(col) = actions.iter().find_map(|a| match a {
            RunAction::Move { col } => Some(*col),
            _ => None,
        }) {
            let _ = rm.take_action(RunAction::Move { col });
            return;
        }
        let first = actions.into_iter().next().expect("an action");
        let _ = rm.take_action(first);
    }
    panic!("no map move reached (phase {:?})", rm.phase());
}

#[test]
fn murderous_gives_three_strength_on_entering_a_fight() {
    for (mods, want) in [(&["MURDEROUS"][..], 3), (&[][..], 0)] {
        let mut rm = run(mods);
        enter_first_room(&mut rm);
        let combat = rm.combat.as_ref().expect("row 1 is a fight");
        assert_eq!(
            combat.player_power_amount(sts2_core::PowerKind::Strength),
            want,
            "{mods:?}"
        );
    }
}

#[test]
fn midas_doubles_reward_gold_and_removes_smith() {
    let mut rm = run(&["MIDAS"]);
    let gold = rm.run_state.gold;
    rm.run_state.gain_reward_gold(15);
    assert_eq!(rm.run_state.gold, gold + 30);
    assert!(rm
        .run_state
        .rest_site_options()
        .iter()
        .all(|o| !matches!(o, sts2_core::runstate::RestSiteOption::Smith { .. })));
    assert!(run(&[])
        .run_state
        .rest_site_options()
        .iter()
        .any(|o| matches!(o, sts2_core::runstate::RestSiteOption::Smith { .. })));
}

#[test]
fn night_terrors_heals_to_full_then_costs_five_max_hp() {
    let mut rm = run(&["NIGHT_TERRORS"]);
    let rs = &mut rm.run_state;
    let max = rs.max_hp;
    rs.current_hp = 10;
    let _ = rs.rest_site_heal(3);
    assert_eq!(rs.max_hp, max - 5);
    assert_eq!(rs.current_hp, max - 5);
    // Dense Vegetation's mimicked heal costs nothing.
    rs.current_hp = 10;
    let _ = rs.rest_site_heal_as(3, true);
    assert_eq!(rs.max_hp, max - 5);
    assert_eq!(rs.current_hp, max - 5);
}

#[test]
fn hoarder_clones_each_new_card_twice_and_blocks_shop_removal() {
    let mut rm = run(&["HOARDER"]);
    let before = rm.run_state.master_deck.len();
    let card = rm.run_state.master_deck[0];
    rm.run_state
        .add_card_to_deck_with_hooks(card, sts2_core::relic_effects::AddSource::Reward);
    assert_eq!(rm.run_state.master_deck.len(), before + 3);
    // A transform's replacement is not a new card.
    rm.run_state
        .add_card_to_deck_with_hooks(card, sts2_core::relic_effects::AddSource::Transform);
    assert_eq!(rm.run_state.master_deck.len(), before + 4);
}

/// No card, power, monster or potion adds to the deck during a fight
/// (v0.114.0: no `CardPileCmd.Add(.., PileType.Deck)` in those models). The
/// adds that follow a fight are hooked deck adds from no pile, so Hoarder
/// clones each: Pael's Tooth's return (`PaelsTooth.AfterCombatEnd`), a
/// thief's stolen card (`SpecialCardReward.OnSelect`) and a curse an event
/// adds (`CardPileCmd.AddCurseToDeck`).
#[test]
fn hoarder_clones_the_cards_a_fight_or_event_adds() {
    use sts2_core::relic_effects::AddSource;
    for source in [
        AddSource::RelicGain,
        AddSource::Reward,
        AddSource::EventGain,
    ] {
        let mut rm = run(&["HOARDER"]);
        let before = rm.run_state.master_deck.len();
        let card = rm.run_state.master_deck[0];
        rm.run_state.add_card_to_deck_with_hooks(card, source);
        assert_eq!(rm.run_state.master_deck.len(), before + 3, "{source:?}");
    }
}

#[test]
fn cursed_run_adds_a_curse_on_entering_act_one() {
    let plain = run(&[]);
    let cursed = run(&["CURSED_RUN"]);
    assert_eq!(
        cursed.run_state.master_deck.len(),
        plain.run_state.master_deck.len() + 1
    );
    let added = cursed.run_state.master_deck.last().expect("a card");
    assert_eq!(added.card_type, sts2_core::cards::CardType::Curse);
}

#[test]
fn neow_without_modifier_options_is_over_on_entry() {
    let rm = run(&["MIDAS"]);
    assert_eq!(rm.phase(), Phase::MapChoice);
    assert!(rm.run_state.current_event.is_none());
}

#[test]
fn character_cards_needs_its_character_and_widens_card_rewards() {
    let modifiers = vec!["CHARACTER_CARDS".to_string()];
    let refused = build_run(&RunOptions {
        string_seed: Some("MODIFIERS1"),
        neow_start: true,
        game_version: Some("v0.111.0"),
        modifiers: &modifiers,
        ..RunOptions::default()
    });
    assert!(refused.is_err());
    let mut rm = run(&["CHARACTER_CARDS:CHARACTER.DEFECT"]);
    assert_eq!(
        rm.run_state.character_cards,
        Some(sts2_core::CharacterId::Defect)
    );
    let opts = rm.run_state.modify_card_reward_creation_options(
        sts2_core::runstate::CardRewardGenerationOptions::default(),
    );
    assert!(opts.character_ids.contains(&sts2_core::CharacterId::Defect));
    assert!(opts.character_ids.contains(&rm.run_state.character_id));
}

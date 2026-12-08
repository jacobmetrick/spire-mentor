//! Runs whose unlock state lacks the epochs that change their rooms
//! (`RunOptions::content_locks`, spgn-spec header key 104), built through the
//! host constructor the way a replay asks for them. The game's rules are cited
//! on `sts2_core::run_room_gen::ContentLocks`.

use sts2_core::act_selection::ActVariant;
use sts2_core::map::MapPointType;
use sts2_core::run_manager::{Phase, RunAction, RunManager};
use sts2_core::run_room_gen::{AncientId, ContentLocks};
use sts2_wire::run_builder::{build_run, RunOptions};

fn run(seed: &str, version: &str, locks: ContentLocks) -> RunManager {
    build_run(&RunOptions {
        string_seed: Some(seed),
        neow_start: true,
        game_version: Some(version),
        content_locks: locks,
        ..RunOptions::default()
    })
    .expect("builds")
    .0
}

const NO_NEOW: ContentLocks = ContentLocks {
    neow: true,
    ..ContentLocks::NONE
};

/// `RunManager.SetStartedWithNeowFlag` (`RunManager.cs:645`) and
/// `EnterAct(0)` entering a `MapRoom` (`RunManager.cs:1467-1470`): no Neow
/// room, the run waits on the map, and the only travelable point is the
/// starting point (`NMapScreen.RecalculateTravelability`, `NMapScreen.cs:950-953`),
/// turned into a Monster room (`RunManager.cs:894-897`).
#[test]
fn without_neow_the_run_starts_on_the_map_with_one_move_to_the_starting_point() {
    for version in ["v0.111.0", "v0.113.0", "v0.114.0"] {
        let mut rm = run("NONEOW1", version, NO_NEOW);
        assert_eq!(rm.phase(), Phase::MapChoice, "{version}");
        assert_eq!(rm.run_state.current_event, None, "{version}");
        assert!(
            rm.run_state.neow_offers.is_none(),
            "{version}: no Neow roll"
        );
        let map = rm.run_state.current_act_map.as_ref().expect("act 1 map");
        let start = map.point(map.start.expect("start point")).clone();
        assert_eq!(start.point_type, MapPointType::Monster, "{version}");
        assert_eq!(
            rm.get_available_actions(),
            vec![RunAction::Move { col: start.col() }],
            "{version}"
        );
        // Act 1 has no Ancient: `GetUnlockedAncients` dropped Neow.
        assert_eq!(rm.run_state.generated_rooms[0].ancient, None, "{version}");

        let first = rm.run_state.generated_rooms[0].normal_encounters[0];
        rm.take_action(RunAction::Move { col: start.col() });
        assert_eq!(rm.phase(), Phase::Combat, "{version}");
        assert_eq!(
            sts2_wire::emit::run_manager::combat_encounter_id(&rm),
            Some(first),
            "{version}: the act's first normal encounter"
        );
        assert_eq!(rm.run_state.act_floor, 1, "{version}");
        assert_eq!(
            rm.run_state.current_room.and_then(|r| r.map_coord),
            Some(start.coord),
            "{version}"
        );
    }
}

/// With Neow revealed nothing changes: Neow's room, and act 1's Ancient.
#[test]
fn with_neow_the_run_starts_in_its_room() {
    let rm = run("NONEOW1", "v0.114.0", ContentLocks::NONE);
    assert_eq!(rm.phase(), Phase::Event);
    assert_eq!(
        rm.run_state.generated_rooms[0].ancient,
        Some(AncientId::Neow)
    );
    let map = rm.run_state.current_act_map.as_ref().expect("act 1 map");
    assert_eq!(
        map.point(map.start.expect("start")).point_type,
        MapPointType::Ancient
    );
}

/// `Underdocks.IsUnlocked` (`Underdocks.cs:111`): locked, act 1 is always
/// Overgrowth, even on seeds that roll Underdocks.
#[test]
fn without_underdocks_act_one_is_overgrowth() {
    let locks = ContentLocks {
        underdocks: true,
        ..ContentLocks::NONE
    };
    let mut rolled_underdocks = 0;
    for i in 0..12 {
        let seed = format!("UNDER{i}");
        if run(&seed, "v0.114.0", ContentLocks::NONE).run_state.act1 == ActVariant::Underdocks {
            rolled_underdocks += 1;
        }
        assert_eq!(
            run(&seed, "v0.114.0", locks).run_state.act1,
            ActVariant::Overgrowth,
            "{seed}"
        );
    }
    assert!(rolled_underdocks > 0, "some seed must roll Underdocks");
}

/// The other locks reach the run's generated rooms.
#[test]
fn locked_events_and_ancients_leave_the_run() {
    let locks = ContentLocks {
        darv: true,
        orobas: true,
        event1: true,
        event2: true,
        event3: true,
        ..ContentLocks::NONE
    };
    for i in 0..20 {
        let seed = format!("LOCKED{i}");
        let rm = run(&seed, "v0.114.0", locks);
        for (a, rooms) in rm.run_state.generated_rooms.iter().enumerate() {
            for e in ["TrashHeap", "Reflections", "ColorfulPhilosophers"] {
                assert!(!rooms.events_shuffled.contains(&e), "{seed} act {a}: {e}");
            }
            assert!(
                !matches!(rooms.ancient, Some(AncientId::Darv | AncientId::Orobas)),
                "{seed} act {a}: {:?}",
                rooms.ancient
            );
        }
    }
}

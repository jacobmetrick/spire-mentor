//! Gold Axe's multiplier through a rebuild (GH #1907, corpus seeds
//! 180000541, 180001899): Whispering Earring's turn-1 auto-plays finish
//! before the fight's first screen, so a board rebuilt there read none of
//! them and Gold Axe hit short by exactly their count.

use sts2_wire::emit::combat::combat_state_to_value;

#[test]
fn the_hosts_finished_play_count_reaches_the_rebuilt_board() {
    let deck: Vec<String> = ["GOLD_AXE", "STRIKE_IRONCLAD", "DEFEND_IRONCLAD"]
        .map(str::to_owned)
        .to_vec();
    let s = sts2_wire::scenario::build_scenario_state_for_version(
        sts2_core::GameVersion::V0_111_0,
        7,
        "Ironclad",
        &deck,
        80,
        80,
        &[],
        &[],
        "AXEBOTS_NORMAL",
        10,
        None,
        None,
    )
    .expect("scenario");
    let mut v = combat_state_to_value(&s).expect("emits");
    let back = sts2_wire::state_from_json(&v).expect("parses");
    assert_eq!(
        back.combat_log.player_card_plays_this_combat, 0,
        "a host that sends no count leaves it at 0"
    );
    v["player"]["card_plays_finished_this_combat"] = 3.into();
    let back = sts2_wire::state_from_json(&v).expect("parses");
    assert_eq!(back.combat_log.player_card_plays_this_combat, 3);
}

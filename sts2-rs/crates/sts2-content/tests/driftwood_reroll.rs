//! Driftwood's card-reward reroll (GH #1608), with the real content wiring.
//!
//! C# `Driftwood.TryModifyRewardsLate` sets `CanReroll` on every `CardReward`
//! of a reward set (`Driftwood.cs:14-25`); `CardRewardAlternative.Generate`
//! then adds the REROLL button (`CardRewardAlternative.cs:62-69`), whose
//! `CardReward.Reroll` clears `CanReroll` and populates the reward again from
//! its `RerollOptions` (v0.111.0 `CardReward.cs:322-332`): the same
//! `CardFactory.CreateForReward` draw on `PlayerRng.Rewards` as the first
//! offer. Same in v0.111.0 and v0.113.0.
use sts2_content::run_callbacks::new_run_manager_for_character_from_string_seed;
use sts2_core::run_manager::{ActionResult, Phase, RunAction, RunManager};
use sts2_core::{CharacterId, RelicId};

fn agent_run(seed: &str, reroll: bool) -> RunManager {
    sts2_content::relics::dispatch::ensure_installed();
    sts2_content::potions::dispatch::ensure_installed();
    let mut rm = new_run_manager_for_character_from_string_seed(seed, CharacterId::Ironclad);
    sts2_content::run_callbacks::initialize_run_setup(&mut rm);
    rm.run_state.set_agent_decisions();
    rm.run_state.card_reward_reroll = reroll;
    rm
}

/// Play the first offered action (an event's last option) until the first
/// card reward of a won fight, keeping the player alive.
fn to_first_card_reward(rm: &mut RunManager) {
    for _ in 0..3000 {
        assert!(!rm.is_over(), "run ended before a card reward");
        rm.debug_set_player(Some(999), Some(999), None);
        if rm.phase() == Phase::CardReward
            && !rm.card_reward_options().is_empty()
            && rm.card_reward_bundles().is_none()
            && rm
                .get_available_actions()
                .contains(&RunAction::PickCardReward { idx: None })
        {
            return;
        }
        let actions = rm.get_available_actions();
        let pick = if rm.phase() == Phase::Event {
            actions
                .iter()
                .rev()
                .find(|a| matches!(a, RunAction::EventChoice { .. }))
                .or(actions.first())
        } else {
            actions.first()
        };
        let Some(&a) = pick else {
            panic!("no action at {:?}", rm.phase());
        };
        let _ = rm.take_action(a);
    }
    panic!("no card reward reached");
}

fn with_driftwood(seed: &str, reroll: bool) -> RunManager {
    let mut rm = agent_run(seed, reroll);
    rm.run_state.relics.push(RelicId::Driftwood);
    to_first_card_reward(&mut rm);
    rm
}

#[test]
fn driftwood_offers_the_reroll_once_per_card_reward() {
    let mut rm = with_driftwood("DRIFT1", true);
    let before = rm.card_reward_options().to_vec();
    assert!(
        rm.get_available_actions()
            .contains(&RunAction::RerollCardReward),
        "{:?}",
        rm.get_available_actions()
    );
    assert_eq!(
        rm.take_action(RunAction::RerollCardReward),
        ActionResult::Advanced
    );
    // The same reward, new cards (`PostAlternateCardRewardAction.DoNothing`).
    assert_eq!(rm.phase(), Phase::CardReward);
    assert_eq!(rm.card_reward_options().len(), before.len());
    let actions = rm.get_available_actions();
    assert!(
        !actions.contains(&RunAction::RerollCardReward),
        "a reward rerolls once (CardReward.Reroll sets CanReroll false): {actions:?}"
    );
    assert!(actions.contains(&RunAction::PickCardReward { idx: None }));
    assert_eq!(
        rm.take_action(RunAction::RerollCardReward),
        ActionResult::InvalidForPhase
    );
    // Picking takes a card off the rerolled offer.
    let deck = rm.run_state.master_deck.len();
    let taken = rm.card_reward_options()[0];
    assert_eq!(
        rm.take_action(RunAction::PickCardReward { idx: Some(0) }),
        ActionResult::Advanced
    );
    assert_eq!(rm.run_state.master_deck.len(), deck + 1);
    assert_eq!(
        rm.run_state.master_deck.last().map(|c| c.card_id),
        Some(taken)
    );
}

#[test]
fn the_reroll_is_the_room_rewards_draw_again() {
    // `Reroll` → `Populate` with `RerollOptions` (= the room's
    // `ForRoom(...).WithFlags(IsFromCombat)` options): the same roll as the
    // first offer, on the Rewards stream, pity included.
    let mut rm = with_driftwood("DRIFT2", true);
    let mut expect = rm.clone();
    let want = sts2_content::run_callbacks::generate_card_reward_options(&mut expect.run_state);
    let want_up = expect.run_state.card_reward_upgraded_flags.clone();
    assert_eq!(
        rm.take_action(RunAction::RerollCardReward),
        ActionResult::Advanced
    );
    assert_eq!(rm.card_reward_options(), want.as_slice());
    assert_eq!(rm.card_reward_upgraded_flags(), want_up.as_slice());
    assert_eq!(
        rm.run_state.rng.rewards.counter(),
        expect.run_state.rng.rewards.counter()
    );
    assert_eq!(
        rm.run_state.card_rarity_odds.current_value.to_bits(),
        expect.run_state.card_rarity_odds.current_value.to_bits()
    );
}

#[test]
fn no_reroll_without_driftwood() {
    let mut rm = agent_run("DRIFT1", true);
    to_first_card_reward(&mut rm);
    assert!(!rm
        .get_available_actions()
        .contains(&RunAction::RerollCardReward));
    assert_eq!(
        rm.take_action(RunAction::RerollCardReward),
        ActionResult::InvalidForPhase
    );
}

#[test]
fn parity_mode_offers_no_reroll() {
    // The flag is off by default: no trained policy has a row for it, and
    // the parity drivers never press the host's REROLL button.
    let mut rm = with_driftwood("DRIFT1", false);
    assert!(!rm
        .get_available_actions()
        .contains(&RunAction::RerollCardReward));
    assert_eq!(
        rm.take_action(RunAction::RerollCardReward),
        ActionResult::InvalidForPhase
    );
}

#[test]
fn driftwood_and_paels_wing_both_offer_their_button() {
    let mut rm = agent_run("DRIFT1", true);
    rm.run_state.relics.push(RelicId::Driftwood);
    rm.run_state.relics.push(RelicId::PaelsWing);
    to_first_card_reward(&mut rm);
    let actions = rm.get_available_actions();
    assert!(
        actions.contains(&RunAction::RerollCardReward),
        "{actions:?}"
    );
    assert!(
        actions.contains(&RunAction::SacrificeCardReward),
        "{actions:?}"
    );
    let _ = rm.take_action(RunAction::RerollCardReward);
    let actions = rm.get_available_actions();
    assert!(!actions.contains(&RunAction::RerollCardReward));
    assert!(actions.contains(&RunAction::SacrificeCardReward));
}

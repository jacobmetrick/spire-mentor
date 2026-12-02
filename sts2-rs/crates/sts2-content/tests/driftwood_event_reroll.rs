//! Driftwood's reroll on an event's or relic's own card reward (GH #2061).
//!
//! C# `Driftwood.TryModifyRewardsLate` sets `CanReroll` on every `CardReward`
//! of a `RewardsSet` (`Driftwood.cs:14-25`), the custom sets
//! `RewardsCmd.OfferCustom` builds included (`RewardsCmd.cs:47-50`,
//! `RewardsSet.GenerateWithoutOffering` → `Hook.ModifyRewards`). A
//! `new CardReward(options, count, player)` keeps `options` as its
//! `RerollOptions` (`CardReward.cs:115-123`, v0.114.0; same in v0.111.0 and
//! v0.113.1), and `Reroll` `Populate`s from them: the event's own draw again,
//! on the event's stream, then the card-reward hooks and `AfterGenerated`.
use sts2_content::run_callbacks::{
    new_run_manager_for_character_from_string_seed, roll_event_card_reward,
};
use sts2_core::card_rewards::RewardRarity;
use sts2_core::events::EventId;
use sts2_core::potions::PotionKind;
use sts2_core::run_manager::{ActionResult, Phase, RunAction, RunManager};
use sts2_core::runstate::EventCardRoll;
use sts2_core::{CharacterId, RelicId};

/// An agent run with the host's REROLL button on, at its first map decision.
fn at_map(seed: &str) -> RunManager {
    sts2_content::relics::dispatch::ensure_installed();
    sts2_content::potions::dispatch::ensure_installed();
    let mut rm = new_run_manager_for_character_from_string_seed(seed, CharacterId::Ironclad);
    sts2_content::run_callbacks::initialize_run_setup(&mut rm);
    rm.run_state.set_agent_decisions();
    rm.run_state.card_reward_reroll = true;
    for _ in 0..200 {
        if rm.phase() == Phase::MapChoice {
            return rm;
        }
        rm.debug_set_player(Some(999), Some(999), None);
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
        let _ = rm.take_action(*pick.expect("an action"));
    }
    panic!("never reached the map");
}

/// Take `event`'s option `idx` with Driftwood held, up to its card reward.
fn event_reward(
    event: EventId,
    idx: usize,
    driftwood: bool,
    setup: impl FnOnce(&mut RunManager),
) -> RunManager {
    let mut rm = at_map("DRIFTEVENT1");
    if driftwood {
        rm.run_state.relics.push(RelicId::Driftwood);
    }
    rm.debug_set_player(Some(999), Some(999), Some(500));
    setup(&mut rm);
    rm.debug_enter_event(
        event,
        sts2_content::events::dispatch::begin_event_in_entered_room,
    );
    assert_eq!(rm.phase(), Phase::Event);
    assert_eq!(
        rm.take_action(RunAction::EventChoice { idx }),
        ActionResult::Advanced
    );
    assert_eq!(
        rm.phase(),
        Phase::CardReward,
        "{event:?} offers a card reward"
    );
    rm
}

/// The reward tier of a card the reward rolled.
fn reward_rarity(id: sts2_core::cards::CardId) -> RewardRarity {
    use sts2_content::cards::CardRarity;
    match sts2_content::cards::spec_index::rarity_for_card_id(id) {
        Some(CardRarity::Common) => RewardRarity::Common,
        Some(CardRarity::Uncommon) => RewardRarity::Uncommon,
        Some(CardRarity::Rare) => RewardRarity::Rare,
        other => panic!("{id:?} is not a reward card: {other:?}"),
    }
}

fn offers_reroll(rm: &RunManager) -> bool {
    rm.get_available_actions()
        .contains(&RunAction::RerollCardReward)
}

/// Reroll, and check the new slate is `roll` drawn again from the state the
/// reroll started at. Returns the `PlayerRng.Rewards` draws it took.
fn reroll_matches(rm: &mut RunManager, roll: EventCardRoll) -> u32 {
    assert!(offers_reroll(rm), "{:?}", rm.get_available_actions());
    let mut expect = rm.clone();
    let want = roll_event_card_reward(&mut expect.run_state, roll);
    let before = rm.run_state.rng.rewards.counter();
    assert_eq!(
        rm.take_action(RunAction::RerollCardReward),
        ActionResult::Advanced
    );
    assert_eq!(rm.phase(), Phase::CardReward);
    assert_eq!(rm.card_reward_options(), want.options.as_slice());
    assert_eq!(rm.card_reward_upgraded_flags(), want.upgraded.as_slice());
    assert_eq!(
        rm.run_state.rng.rewards.counter(),
        expect.run_state.rng.rewards.counter()
    );
    assert!(!offers_reroll(rm), "a reward rerolls once");
    rm.run_state.rng.rewards.counter() - before
}

#[test]
fn brain_leech_rip_rerolls_its_colorless_options() {
    let mut rm = event_reward(EventId::BrainLeech, 1, true, |_| {});
    assert_eq!(rm.card_reward_options().len(), 3);
    // `ForNonCombatWithDefaultOdds(Colorless)`: per card one rarity float
    // and one `NextItem` on Rewards, `NoUpgradeRoll`.
    assert_eq!(reroll_matches(&mut rm, EventCardRoll::Colorless), 6);
}

#[test]
fn no_event_reroll_without_driftwood() {
    let rm = event_reward(EventId::BrainLeech, 1, false, |_| {});
    assert!(!offers_reroll(&rm));
}

#[test]
fn no_event_reroll_with_the_host_flag_off() {
    let rm = event_reward(EventId::BrainLeech, 1, true, |rm| {
        rm.run_state.card_reward_reroll = false;
    });
    assert!(!offers_reroll(&rm));
}

#[test]
fn future_of_potions_reroll_comes_out_upgraded() {
    let mut rm = event_reward(EventId::TheFutureOfPotions, 0, true, |rm| {
        rm.run_state.potions = vec![PotionKind::FirePotion];
    });
    assert!(rm.card_reward_upgraded_flags().iter().all(|&u| u));
    // A common potion trades for Common cards of the slot's type.
    let first = rm.card_reward_options()[0];
    assert_eq!(reward_rarity(first), RewardRarity::Common);
    let card_type = sts2_content::cards::spec_index::spec_for_card_id(first)
        .expect("a card")
        .card_type;
    let draws = reroll_matches(
        &mut rm,
        EventCardRoll::FutureOfPotions {
            rarity: RewardRarity::Common,
            card_type,
        },
    );
    // Uniform odds, no upgrade roll: one `NextInt` per card.
    assert_eq!(
        draws,
        u32::try_from(rm.card_reward_options().len()).unwrap()
    );
    // `AfterGenerated` fires again on the reroll's `Populate`.
    assert!(!rm.card_reward_upgraded_flags().is_empty());
    assert!(rm.card_reward_upgraded_flags().iter().all(|&u| u));
}

#[test]
fn colorful_philosophers_rerolls_from_the_chosen_pool() {
    let mut rm = event_reward(EventId::ColorfulPhilosophers, 0, true, |_| {});
    // Three rewards (Common, Uncommon, Rare) wait in turn; the first is open.
    let first = rm.card_reward_options().to_vec();
    assert!(first
        .iter()
        .all(|&id| reward_rarity(id) == RewardRarity::Common));
    let pool =
        sts2_content::cards::spec_index::character_for_card_id(first[0]).expect("a character card");
    let draws = reroll_matches(
        &mut rm,
        EventCardRoll::UniformRarity {
            pool,
            rarity: RewardRarity::Common,
            count: 3,
            upgrade_roll: true,
            pool_mods: false,
        },
    );
    // Uniform odds: per card one `NextItem` and one upgrade float.
    assert_eq!(draws, 6);
}

#[test]
fn crystal_sphere_rerolls_on_the_event_rng() {
    let mut rm = event_reward(EventId::CrystalSphere, 0, true, |_| {});
    assert!(offers_reroll(&rm), "{:?}", rm.get_available_actions());
    let sphere = rm
        .run_state
        .crystal_sphere_reward_rng
        .clone()
        .expect("the sphere keeps its Rng");
    // The open reward's rarity: every option shares it.
    let id = rm.card_reward_options()[0];
    let rarity = reward_rarity(id);
    let draws = reroll_matches(&mut rm, EventCardRoll::CrystalSphere { rarity });
    assert_eq!(draws, 0, "`WithRngOverride`: Rewards does not move");
    let after = rm
        .run_state
        .crystal_sphere_reward_rng
        .as_ref()
        .expect("kept for the next reward");
    // Uniform odds: per card one `NextItem` and one upgrade float.
    assert_eq!(after.counter() - sphere.counter(), 6);
}

#[test]
fn an_event_card_reward_taken_off_the_reward_screen_rerolls() {
    // A host with the game's reward screen: Brain Leech's custom set waits
    // on it (GH #1641), and taking the card reward opens a rerollable pick.
    let mut rm = at_map("DRIFTEVENT1");
    rm.run_state.relics.push(RelicId::Driftwood);
    rm.run_state.reward_screen = true;
    rm.debug_set_player(Some(999), Some(999), Some(500));
    rm.debug_enter_event(
        EventId::BrainLeech,
        sts2_content::events::dispatch::begin_event_in_entered_room,
    );
    assert_eq!(
        rm.take_action(RunAction::EventChoice { idx: 1 }),
        ActionResult::Advanced
    );
    assert_eq!(rm.phase(), Phase::Rewards);
    let idx = rm
        .reward_screen()
        .expect("the set waits on the screen")
        .iter()
        .find(|e| matches!(e.reward, sts2_core::runstate::ScreenReward::Card(_)))
        .expect("a card reward")
        .index;
    assert_eq!(
        rm.take_action(RunAction::TakeReward { idx }),
        ActionResult::Advanced
    );
    assert_eq!(rm.phase(), Phase::CardReward);
    assert_eq!(reroll_matches(&mut rm, EventCardRoll::Colorless), 6);
}

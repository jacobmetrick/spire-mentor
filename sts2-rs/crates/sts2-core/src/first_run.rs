//! The profile's first run: the game's rules keyed on its number of runs.
//!
//! A first run (`UnlockState.NumberOfRuns == 0`, spgn-spec core 4.5) is a
//! standard run with four changes, the same in v0.111.0, v0.113.1 and
//! v0.114.0:
//!
//! - **Act 1's discovery order.** In a standard, non-custom game
//!   (`RunManager.ShouldApplyTutorialModifications`) every act's rooms get
//!   `ActModel.ApplyDiscoveryOrderModifications` right after they generate
//!   (`RunManager.GenerateRooms`). Overgrowth's own part
//!   (`Overgrowth.ApplyActDiscoveryOrderModifications`) puts seven normal
//!   fights, two events and two elites first, each by
//!   `RoomSet.SwapToOrCreateAtIndex`. It reads no RNG. The other acts'
//!   overrides are empty. The boss half (`BossDiscoveryOrder`, by seen
//!   encounters) is not here.
//! - **The first three `?` rooms.** `UnknownMapPointOdds.Roll` returns Event
//!   while fewer than two `?` points are in the map history and Monster at
//!   two, before reading the odds or the RNG.
//! - **Tutorial rewards.** `RewardsSet.TryGenerateTutorialRewards`: an
//!   Ironclad with 0 runs and no revealed epochs gets a fixed set from the
//!   first seven normal fights, the first two elites and the first boss
//!   ([`TutorialRewards`]).
//! - **Gorget in the first chest.** `TreasureRoomRelicSynchronizer.
//!   TryGetRelicForTutorial`: in single player, the first chest holds Gorget
//!   while the player's bag still has it, after the rarity roll.
//!
//! And one relic rule: `LastingCandy.IsAllowedInternal` refuses Lasting Candy
//! while any player is an Ironclad with 0 runs.
//!
//! [`RunState::number_of_runs`] is `None` unless a host sets it (`cairn-sim`
//! from the tape: E9, else 0 for header key 106); `None` reads as a profile
//! with runs, which is what the engine always played.

use crate::cards::CardId;
use crate::map::MapPointType;
use crate::potions::{CharacterId, PotionKind};
use crate::relics::RelicId;
use crate::run_room_gen::GeneratedActRooms;
use crate::runstate::{RoomType, RunState};

/// `Overgrowth.ApplyActDiscoveryOrderModifications`: the normal fights, by
/// index in `RoomSet.normalEncounters`.
pub const OVERGROWTH_NORMALS: [&str; 7] = [
    "NIBBITS_WEAK",
    "SLIMES_WEAK",
    "SHRINKER_BEETLE_WEAK",
    "INKLETS_NORMAL",
    "MAWLER_NORMAL",
    "RUBY_RAIDERS_NORMAL",
    "NIBBITS_NORMAL",
];

/// The same method's events (`RoomSet.events`), as `EventId::python_name`s.
pub const OVERGROWTH_EVENTS: [&str; 2] = ["ByrdonisNest", "SapphireSeed"];

/// The same method's elites (`RoomSet.eliteEncounters`).
pub const OVERGROWTH_ELITES: [&str; 2] = ["BYRDONIS_ELITE", "PHROG_PARASITE_ELITE"];

/// C# `RoomSet.SwapToOrCreateAtIndex`: move the first `id` in `list` to
/// `index`, swapping with what was there; with no `id` in the list, overwrite
/// `index` with it. An `index` past the end is left alone (C# would throw).
pub fn swap_to_or_create_at_index(list: &mut [&'static str], id: &'static str, index: usize) {
    if index >= list.len() {
        return;
    }
    match list.iter().position(|e| *e == id) {
        Some(at) => list.swap(at, index),
        None => list[index] = id,
    }
}

/// `Overgrowth.ApplyActDiscoveryOrderModifications` on one act's rooms, in
/// the method's order.
pub fn apply_overgrowth_discovery_order(rooms: &mut GeneratedActRooms) {
    for (i, id) in OVERGROWTH_NORMALS.into_iter().enumerate() {
        swap_to_or_create_at_index(&mut rooms.normal_encounters, id, i);
    }
    for (i, id) in OVERGROWTH_EVENTS.into_iter().enumerate() {
        swap_to_or_create_at_index(&mut rooms.events_shuffled, id, i);
    }
    for (i, id) in OVERGROWTH_ELITES.into_iter().enumerate() {
        swap_to_or_create_at_index(&mut rooms.elite_encounters, id, i);
    }
}

/// The gold of a tutorial reward set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TutorialGold {
    /// `new GoldReward(min, max)`: one `Rewards.NextInt(min, max + 1)`, no
    /// Poverty cut.
    Range(i32, i32),
    /// `GoldReward(Encounter.MinGoldReward, Encounter.MaxGoldReward)`: the
    /// room's usual gold roll.
    Encounter,
}

/// One `RewardsSet.TryGenerateTutorialRewards` set, in its list order (gold,
/// potion, relic, card). Nothing in it reads the RNG but the gold and, when
/// the relic has left the player's bag, the relic's rarity roll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TutorialRewards {
    pub gold: TutorialGold,
    /// A fixed `PotionReward`, no drop roll.
    pub potion: Option<PotionKind>,
    /// `GetTutorialRelicReward<T>`: `T` while the player's bag holds it,
    /// otherwise a random `RelicReward(player)`.
    pub relic: Option<RelicId>,
    /// A `CardReward` of these cards, unupgraded, no roll.
    pub cards: [CardId; 3],
}

/// `RewardsSet.GetTutorialMonsterRewards(index)`: the cards and potion of
/// the `index`-th (0-based) normal fight.
#[must_use]
pub fn tutorial_monster_rewards(index: usize) -> Option<([CardId; 3], Option<PotionKind>)> {
    use CardId as C;
    Some(match index {
        0 => ([C::SetupStrikeCard, C::Tremble, C::BloodWall], None),
        1 => ([C::Breakthrough, C::Inflame, C::Anger], None),
        2 => (
            [C::IronWave, C::Dismantle, C::Cinder],
            Some(PotionKind::FirePotion),
        ),
        3 => ([C::Stomp, C::ShrugItOff, C::Armaments], None),
        4 => (
            [C::Thunderclap, C::SetupStrikeCard, C::RageCard],
            Some(PotionKind::StrengthPotion),
        ),
        5 => ([C::BattleTrance, C::TrueGrit, C::Uppercut], None),
        6 => (
            [C::Bloodletting, C::Whirlwind, C::Tremble],
            Some(PotionKind::EnergyPotion),
        ),
        _ => return None,
    })
}

impl RunState {
    /// `UnlockState.NumberOfRuns == 0`: the profile's first run.
    #[must_use]
    pub fn is_first_run(&self) -> bool {
        self.number_of_runs == Some(0)
    }

    /// Set the profile's number of runs and revealed-epoch count
    /// (`UnlockState.NumberOfRuns`, `EpochUnlockCount()`), and whether the
    /// run takes the tutorial modifications
    /// (`RunManager.ShouldApplyTutorialModifications`: a standard game, not a
    /// custom or daily one). Applies Act 1's discovery order to rooms already
    /// generated; it reads no RNG, so setting this after the run is built is
    /// the same as before.
    pub fn set_profile_runs(
        &mut self,
        number_of_runs: u32,
        revealed_epochs: u32,
        tutorial_modifications: bool,
    ) {
        self.number_of_runs = Some(number_of_runs);
        self.revealed_epochs = Some(revealed_epochs);
        self.tutorial_modifications = tutorial_modifications;
        self.apply_act_discovery_order();
    }

    /// `ActModel.ApplyActDiscoveryOrderModifications` on every generated act
    /// (`RunManager.GenerateRooms`), when the run takes the tutorial
    /// modifications. Only Overgrowth's does anything, and only on a first
    /// run. Applying it twice changes nothing.
    pub fn apply_act_discovery_order(&mut self) {
        if !self.tutorial_modifications || !self.is_first_run() {
            return;
        }
        if self.act1 == crate::act_selection::ActVariant::Overgrowth {
            if let Some(rooms) = self.generated_rooms.first_mut() {
                apply_overgrowth_discovery_order(rooms);
            }
        }
    }

    /// The first-run head of `UnknownMapPointOdds.Roll`: Event while fewer
    /// than two `?` points are in the map history (this one is not yet),
    /// Monster at two. `None` past that or off a first run; the roll then
    /// goes on as usual.
    #[must_use]
    pub fn tutorial_unknown_room(&self) -> Option<RoomType> {
        if !self.is_first_run() {
            return None;
        }
        match self.count_map_point_history_entries(None, Some(MapPointType::Unknown)) {
            0 | 1 => Some(RoomType::Event),
            2 => Some(RoomType::Monster),
            _ => None,
        }
    }

    /// `RewardsSet.TryGenerateTutorialRewards` for the combat room just won
    /// (already in the map history): the fixed set, or `None` for the room's
    /// usual rewards.
    #[must_use]
    pub fn tutorial_combat_rewards(&self, room_type: RoomType) -> Option<TutorialRewards> {
        if !self.is_first_run()
            || self.revealed_epochs != Some(0)
            || self.character_id != CharacterId::Ironclad
            || self.game_mode.is_blitz()
        {
            return None;
        }
        match room_type {
            RoomType::Monster => {
                // Map points with a Monster room, this one included.
                let n = self.count_map_point_history_entries(Some(RoomType::Monster), None);
                let (cards, potion) = tutorial_monster_rewards(n.checked_sub(1)?)?;
                Some(TutorialRewards {
                    gold: TutorialGold::Range(10, 20),
                    potion,
                    relic: None,
                    cards,
                })
            }
            RoomType::Elite => {
                let n = self.count_map_point_history_entries(None, Some(MapPointType::Elite));
                let (potion, relic, cards) = match n {
                    1 => (
                        Some(PotionKind::BlockPotion),
                        RelicId::Vajra,
                        [CardId::Bludgeon, CardId::Pyre, CardId::EvilEye],
                    ),
                    2 => (
                        None,
                        RelicId::OrnamentalFan,
                        [CardId::Pillage, CardId::Rampage, CardId::FlameBarrierCard],
                    ),
                    _ => return None,
                };
                let relic = self.player_grab_bag_contains(relic).then_some(relic);
                Some(TutorialRewards {
                    gold: TutorialGold::Encounter,
                    potion,
                    relic,
                    cards,
                })
            }
            // `WithRewardsFromRoom` skips the final act's boss before asking.
            RoomType::Boss
                if usize::from(self.act_index.max(1)) < self.acts.len().max(1)
                    && self.count_map_point_history_entries(None, Some(MapPointType::Boss))
                        == 1 =>
            {
                Some(TutorialRewards {
                    gold: TutorialGold::Encounter,
                    potion: None,
                    relic: None,
                    cards: [CardId::PrimalForce, CardId::DemonFormCard, CardId::Thrash],
                })
            }
            _ => None,
        }
    }

    /// `TreasureRoomRelicSynchronizer.TryGetRelicForTutorial`, called after
    /// the chest's rarity roll: in single player on a first run, at the first
    /// chest (map points with a Treasure room, this one included, at most 1)
    /// while the player's bag holds Gorget, Gorget leaves both bags and is
    /// the chest's relic.
    pub fn take_tutorial_chest_relic(&mut self) -> Option<RelicId> {
        if self.coop_maps
            || !self.is_first_run()
            || self.count_map_point_history_entries(Some(RoomType::Treasure), None) > 1
            || !self.player_grab_bag_contains(RelicId::Gorget)
        {
            return None;
        }
        self.remove_relic_from_grab_bags(RelicId::Gorget);
        Some(RelicId::Gorget)
    }

    /// `LastingCandy.IsAllowedInternal`: refused while a player is an
    /// Ironclad with 0 runs.
    #[must_use]
    pub fn first_run_bars_relic(&self, id: RelicId) -> bool {
        id == RelicId::LastingCandy
            && self.is_first_run()
            && self.character_id == CharacterId::Ironclad
    }

    /// C# `player.RelicGrabBag.Contains(relic)`: the player's per-rarity
    /// deques.
    #[must_use]
    pub fn player_grab_bag_contains(&self, id: RelicId) -> bool {
        self.relic_grab_bag_by_rarity
            .values()
            .any(|b| b.contains(&id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runstate::RelicRarity;

    fn first_run() -> RunState {
        let mut rs = RunState::new();
        rs.number_of_runs = Some(0);
        rs.revealed_epochs = Some(0);
        rs.tutorial_modifications = true;
        rs.character_id = CharacterId::Ironclad;
        rs
    }

    fn rooms() -> GeneratedActRooms {
        GeneratedActRooms {
            normal_encounters: vec![
                "SLIMES_WEAK",
                "FUZZY_WURM_CRAWLER_WEAK",
                "NIBBITS_WEAK",
                "MAWLER_NORMAL",
                "FOGMOG_NORMAL",
                "INKLETS_NORMAL",
                "VINE_SHAMBLER_NORMAL",
                "CUBEX_CONSTRUCT_NORMAL",
                "FLYCONID_NORMAL",
                "SLIMES_NORMAL",
                "OVERGROWTH_CRAWLERS",
                "SLITHERING_STRANGLER_NORMAL",
                "SNAPPING_JAXFRUIT_NORMAL",
                "MAWLER_NORMAL",
                "FOGMOG_NORMAL",
            ],
            elite_encounters: vec![
                "PHROG_PARASITE_ELITE",
                "BYGONE_EFFIGY_ELITE",
                "BYRDONIS_ELITE",
            ],
            events_shuffled: vec!["Wellspring", "SapphireSeed", "AromaOfChaos", "ByrdonisNest"],
            ..GeneratedActRooms::default()
        }
    }

    /// `RoomSet.SwapToOrCreateAtIndex` (decomp `Rooms/RoomSet.cs:177-192`):
    /// a present model swaps into place, an absent one overwrites the slot.
    #[test]
    fn swap_to_or_create_swaps_or_overwrites() {
        let mut l = vec!["A", "B", "C"];
        swap_to_or_create_at_index(&mut l, "C", 0);
        assert_eq!(l, ["C", "B", "A"]);
        swap_to_or_create_at_index(&mut l, "D", 1);
        assert_eq!(l, ["C", "D", "A"]);
        swap_to_or_create_at_index(&mut l, "C", 0);
        assert_eq!(l, ["C", "D", "A"]);
    }

    /// `Overgrowth.ApplyActDiscoveryOrderModifications` (decomp
    /// `Models.Acts/Overgrowth.cs`): normals 0-6, events 0-1, elites 0-1, in
    /// the method's order; RUBY_RAIDERS and SHRINKER_BEETLE are absent here,
    /// so they overwrite their slots.
    #[test]
    fn overgrowth_order_on_a_rolled_act() {
        let mut r = rooms();
        apply_overgrowth_discovery_order(&mut r);
        assert_eq!(&r.normal_encounters[..7], &OVERGROWTH_NORMALS);
        assert_eq!(r.normal_encounters.len(), 15);
        // Slot 1 held FUZZY_WURM after NIBBITS_WEAK swapped in; SLIMES_WEAK
        // moved from 2 to 1 and FUZZY_WURM to 2, then SHRINKER_BEETLE (absent)
        // overwrote slot 2.
        assert!(!r.normal_encounters.contains(&"FUZZY_WURM_CRAWLER_WEAK"));
        assert_eq!(&r.events_shuffled[..2], &OVERGROWTH_EVENTS);
        assert_eq!(r.events_shuffled.len(), 4);
        assert_eq!(&r.elite_encounters[..2], &OVERGROWTH_ELITES);
        assert_eq!(r.elite_encounters[2], "BYGONE_EFFIGY_ELITE");
    }

    /// Only a first run in a standard, non-custom game, only Overgrowth.
    #[test]
    fn discovery_order_gates() {
        let mut rs = first_run();
        rs.generated_rooms = vec![rooms(), rooms(), rooms()];
        rs.number_of_runs = Some(1);
        rs.apply_act_discovery_order();
        assert_eq!(rs.generated_rooms[0], rooms());
        rs.number_of_runs = Some(0);
        rs.tutorial_modifications = false;
        rs.apply_act_discovery_order();
        assert_eq!(rs.generated_rooms[0], rooms());
        rs.act1 = crate::act_selection::ActVariant::Underdocks;
        rs.set_profile_runs(0, 0, true);
        assert_eq!(rs.generated_rooms[0], rooms());
        rs.act1 = crate::act_selection::ActVariant::Overgrowth;
        rs.apply_act_discovery_order();
        assert_eq!(
            &rs.generated_rooms[0].normal_encounters[..7],
            &OVERGROWTH_NORMALS
        );
        assert_eq!(rs.generated_rooms[1], rooms());
    }

    /// `UnknownMapPointOdds.Roll` (decomp `Odds/UnknownMapPointOdds.cs:123-136`).
    #[test]
    fn first_three_unknowns() {
        let mut rs = first_run();
        assert_eq!(rs.tutorial_unknown_room(), Some(RoomType::Event));
        rs.append_to_map_point_history(MapPointType::Unknown, RoomType::Event);
        rs.append_to_map_point_history(MapPointType::Monster, RoomType::Monster);
        assert_eq!(rs.tutorial_unknown_room(), Some(RoomType::Event));
        rs.append_to_map_point_history(MapPointType::Unknown, RoomType::Event);
        assert_eq!(rs.tutorial_unknown_room(), Some(RoomType::Monster));
        rs.append_to_map_point_history(MapPointType::Unknown, RoomType::Monster);
        assert_eq!(rs.tutorial_unknown_room(), None);
        rs.number_of_runs = None;
        rs.map_point_history.clear();
        assert_eq!(rs.tutorial_unknown_room(), None);
    }

    /// `RewardsSet.TryGenerateTutorialRewards` / `GetTutorialMonsterRewards`
    /// (decomp `Rewards/RewardsSet.cs:259-417`).
    #[test]
    fn tutorial_rewards_by_room() {
        let mut rs = first_run();
        rs.relic_grab_bag_by_rarity
            .insert(RelicRarity::Common, vec![RelicId::Vajra, RelicId::Gorget]);
        for i in 0..7 {
            rs.append_to_map_point_history(
                if i == 2 {
                    MapPointType::Unknown
                } else {
                    MapPointType::Monster
                },
                RoomType::Monster,
            );
            let r = rs.tutorial_combat_rewards(RoomType::Monster).unwrap();
            assert_eq!(r.gold, TutorialGold::Range(10, 20));
            assert_eq!((r.cards, r.potion), tutorial_monster_rewards(i).unwrap());
        }
        assert_eq!(
            tutorial_monster_rewards(2).unwrap(),
            (
                [CardId::IronWave, CardId::Dismantle, CardId::Cinder],
                Some(PotionKind::FirePotion)
            )
        );
        rs.append_to_map_point_history(MapPointType::Monster, RoomType::Monster);
        assert_eq!(rs.tutorial_combat_rewards(RoomType::Monster), None);

        rs.append_to_map_point_history(MapPointType::Elite, RoomType::Elite);
        let e1 = rs.tutorial_combat_rewards(RoomType::Elite).unwrap();
        assert_eq!(e1.gold, TutorialGold::Encounter);
        assert_eq!(e1.potion, Some(PotionKind::BlockPotion));
        assert_eq!(e1.relic, Some(RelicId::Vajra));
        assert_eq!(e1.cards, [CardId::Bludgeon, CardId::Pyre, CardId::EvilEye]);
        rs.append_to_map_point_history(MapPointType::Elite, RoomType::Elite);
        let e2 = rs.tutorial_combat_rewards(RoomType::Elite).unwrap();
        // Ornamental Fan is not in this bag: a random relic reward instead.
        assert_eq!((e2.potion, e2.relic), (None, None));
        assert_eq!(
            e2.cards,
            [CardId::Pillage, CardId::Rampage, CardId::FlameBarrierCard]
        );
        rs.append_to_map_point_history(MapPointType::Elite, RoomType::Elite);
        assert_eq!(rs.tutorial_combat_rewards(RoomType::Elite), None);

        rs.act_index = 1;
        rs.append_to_map_point_history(MapPointType::Boss, RoomType::Boss);
        let b = rs.tutorial_combat_rewards(RoomType::Boss).unwrap();
        assert_eq!(
            b.cards,
            [CardId::PrimalForce, CardId::DemonFormCard, CardId::Thrash]
        );
        rs.append_to_map_point_history(MapPointType::Boss, RoomType::Boss);
        assert_eq!(rs.tutorial_combat_rewards(RoomType::Boss), None);
    }

    /// Only an Ironclad with 0 runs and no revealed epochs.
    #[test]
    fn tutorial_rewards_gates() {
        let mut rs = first_run();
        rs.append_to_map_point_history(MapPointType::Monster, RoomType::Monster);
        assert!(rs.tutorial_combat_rewards(RoomType::Monster).is_some());
        rs.revealed_epochs = Some(1);
        assert!(rs.tutorial_combat_rewards(RoomType::Monster).is_none());
        rs.revealed_epochs = Some(0);
        rs.character_id = CharacterId::Silent;
        assert!(rs.tutorial_combat_rewards(RoomType::Monster).is_none());
        rs.character_id = CharacterId::Ironclad;
        rs.number_of_runs = Some(3);
        assert!(rs.tutorial_combat_rewards(RoomType::Monster).is_none());
    }

    /// `TreasureRoomRelicSynchronizer.TryGetRelicForTutorial` (decomp
    /// `Multiplayer.Game/TreasureRoomRelicSynchronizer.cs:449-459`).
    #[test]
    fn gorget_in_the_first_chest() {
        let mut rs = first_run();
        rs.relic_grab_bag_by_rarity
            .insert(RelicRarity::Common, vec![RelicId::Gorget]);
        rs.shared_relic_grab_bag_by_rarity
            .insert(RelicRarity::Common, vec![RelicId::Anchor, RelicId::Gorget]);
        rs.append_to_map_point_history(MapPointType::Treasure, RoomType::Treasure);
        let mut not_first = rs.clone();
        not_first.number_of_runs = Some(2);
        assert_eq!(not_first.take_tutorial_chest_relic(), None);
        assert_eq!(rs.take_tutorial_chest_relic(), Some(RelicId::Gorget));
        assert!(!rs.player_grab_bag_contains(RelicId::Gorget));
        assert_eq!(
            rs.shared_relic_grab_bag_by_rarity[&RelicRarity::Common],
            [RelicId::Anchor]
        );
        assert_eq!(rs.take_tutorial_chest_relic(), None);
    }

    /// `LastingCandy.IsAllowedInternal` (decomp `Models.Relics/LastingCandy.cs:82-98`).
    #[test]
    fn lasting_candy_barred_on_an_ironclad_first_run() {
        let mut rs = first_run();
        assert!(rs.first_run_bars_relic(RelicId::LastingCandy));
        assert!(!rs.is_relic_allowed(RelicId::LastingCandy));
        assert!(!rs.first_run_bars_relic(RelicId::Gorget));
        rs.character_id = CharacterId::Defect;
        assert!(!rs.first_run_bars_relic(RelicId::LastingCandy));
    }
}

//! The game's room-entry save (`current_run.save`, `SerializableRun` schema 22) from the engine: a port of
//! mentor-accuracy's `save_export.py` (`ExportDriver` and its helpers) on the driver's [`DriverHooks`].
//!
//! The game writes its save inside the map move into a room (`RunManager.EnterMapPointInternal`), after the
//! old room is exited, the new coord is added to the visited list and `ActFloor` is set, and before the room
//! type is rolled and the room is created. So the engine state is read just before the driver hands it the
//! move, and the new coord is added here.
//!
//! What the engine supplies: RNG states, deck, relics, potions, HP, gold, odds, relic grab bags, each act's
//! room lists and the visited counters. What the tape supplies: the seed string, the per-floor room history
//! (room types and model ids, which the game reads when it rolls an unknown room), and the floor each card
//! and relic was gained.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use serde_json::{json, Map, Value};
use sts2_wire::emit::run_manager as emit_rm;

use crate::driver::{DriverHooks, Stop, TapeDriver, R};
use crate::py::{as_int, get, items, py_str, truthy};

// ── names ────────────────────────────────────────────────────────────────

/// `save_export.game_card_id`.
pub use crate::history::game_card_id;

/// `save_export.snake`: PascalCase or a display title -> UPPER_SNAKE (`FirePotion` -> `FIRE_POTION`,
/// `"Tezcatara's Ember"` -> `TEZCATARAS_EMBER`).
#[must_use]
pub fn snake(name: &str) -> String {
    let name = name.replace(['\'', '\u{2019}'], "");
    if name.contains(' ') || !name.chars().any(|c| c.is_ascii_lowercase()) {
        let mut out = String::with_capacity(name.len());
        let mut gap = false;
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() {
                if gap && !out.is_empty() {
                    out.push('_');
                }
                gap = false;
                out.push(ch);
            } else {
                gap = true;
            }
        }
        return out.to_uppercase();
    }
    // Also split a one-letter word from the next (`ShipInABottle` -> `SHIP_IN_A_BOTTLE`), which
    // save_export.snake runs together (`SHIP_IN_ABOTTLE`, an id the game doesn't know).
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len() + 4);
    for (i, &ch) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1);
        if ch.is_ascii_uppercase()
            && prev.is_some_and(|p| {
                p.is_ascii_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_ascii_uppercase() && next.is_some_and(char::is_ascii_lowercase))
            })
        {
            out.push('_');
        }
        out.push(ch);
    }
    out.to_uppercase()
}

/// `save_export.lower_snake`.
#[must_use]
pub fn lower_snake(debug_name: &str) -> String {
    snake(debug_name).to_lowercase()
}

/// `save_export.f32`: a C# float as System.Text.Json writes it (shortest round-trip, 0.05 not 0.0500000007),
/// i.e. `float(f"{x:.7g}")`.
#[must_use]
pub fn f32(x: f64) -> f64 {
    format!("{x:.6e}").parse().unwrap_or(x)
}

/// `TAPE_ROOM`: the tape's room class -> the history's room type.
fn tape_room(room: &str) -> String {
    match room {
        "CombatRoom" => "monster".into(),
        "EventRoom" => "event".into(),
        "RestSiteRoom" => "rest_site".into(),
        "MerchantRoom" => "shop".into(),
        "TreasureRoom" => "treasure".into(),
        "MapRoom" => "map".into(),
        other => other.to_lowercase(),
    }
}

/// `BASE_ORBS`.
fn base_orbs(character: &str) -> i64 {
    if character == "DEFECT" {
        3
    } else {
        0
    }
}

// ── relic props ──────────────────────────────────────────────────────────

/// `RELIC_PROPS`: the engine's run-side relic counter -> the game's `[SavedProperty]` and how to reduce it
/// (None: as is). The engine counts some relics without the modulo the game applies on each increment.
#[must_use]
pub fn relic_prop(relic: &str) -> Option<(&'static str, Option<i64>)> {
    Some(match relic {
        "HAPPY_FLOWER" => ("TurnsSeen", Some(3)),
        "FAKE_HAPPY_FLOWER" => ("TurnsSeen", Some(5)),
        "PENDULUM" | "POLLINOUS_CORE" => ("TurnsSeen", None),
        "JOSS_PAPER" => ("CardsExhausted", Some(5)),
        "NUNCHAKU" | "PEN_NIB" => ("AttacksPlayed", None),
        "IRON_CLUB" => ("CardsPlayed", None),
        "TUNING_FORK" => ("SkillsPlayed", Some(10)),
        "GALACTIC_DUST" => ("StarsSpent", Some(10)),
        "BOOK_OF_FIVE_RINGS" => ("CardsAdded", None),
        "LASTING_CANDY" => ("CombatRewardsSeen", None),
        "FISHING_ROD" | "TOY_BOX" => ("CombatsSeen", None),
        "GIRYA" => ("TimesLifted", None),
        "PUMPKIN_CANDLE" => ("KindleCount", None),
        "EMBER_TEA" | "BONE_TEA" => ("CombatsLeft", None),
        _ => return None,
    })
}

/// Python's `%` on ints (the result takes the divisor's sign).
fn py_mod(a: i64, m: i64) -> i64 {
    a.rem_euclid(m)
}

/// `save_export.relic_props`: `({"RELIC.X": SavedProperties}, gaps)` for the engine's non-zero relic counters.
#[must_use]
pub fn relic_props(counters: &Map<String, Value>) -> (BTreeMap<String, Value>, Vec<String>) {
    let mut props = BTreeMap::new();
    let mut gaps = Vec::new();
    for (relic, value) in counters {
        let v = as_int(value).unwrap_or(0);
        let Some((name, m)) = relic_prop(relic) else {
            if v != 0 {
                gaps.push(format!(
                    "relic counter not written as props: {relic}={}",
                    py_str(value)
                ));
            }
            continue;
        };
        let v = m.map_or(v, |m| py_mod(v, m));
        if v != 0 {
            props.insert(
                format!("RELIC.{relic}"),
                json!({"ints": [{"name": name, "value": v}]}),
            );
        }
    }
    (props, gaps)
}

// ── card and relic SavedProperties (closing save_export.py's gaps) ───────

fn ints(list: &[(&str, i64)]) -> Value {
    let l: Vec<Value> = list
        .iter()
        .map(|(n, v)| json!({"name": n, "value": v}))
        .collect();
    json!({ "ints": l })
}

/// A card as the game saves it (`SerializableCard`): its id, the floor it joined the deck, its upgrade level,
/// enchantment and `props`.
#[must_use]
pub fn save_card(c: &sts2_core::cards::Card, floor: i64) -> Value {
    let mut card = Map::new();
    card.insert(
        "id".into(),
        json!(format!("CARD.{}", game_card_id(c.card_id.to_python_name()))),
    );
    card.insert("floor_added_to_deck".into(), json!(floor));
    let lvl = i64::from(c.upgraded) + i64::from(c.extra_upgrades);
    if lvl != 0 {
        card.insert("current_upgrade_level".into(), json!(lvl));
    }
    if let Some((id, amt)) = c.enchantments.iter().next() {
        card.insert(
            "enchantment".into(),
            json!({"id": format!("ENCHANTMENT.{}", snake(id.python_name())), "amount": amt}),
        );
    }
    if let Some(pr) = card_props(c) {
        card.insert("props".into(), pr);
    }
    Value::Object(card)
}

/// A `SerializableReward` of kind `kind` (`reward_type`), every other field at the default the game writes
/// (`Saves.Runs/SerializableReward.cs`).
fn save_reward(kind: &str) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in [
        ("reward_type", json!(kind)),
        ("card_pools", json!([])),
        ("gold_amount", json!(0)),
        ("option_count", json!(0)),
        ("predetermined_model_id", json!("NONE.NONE")),
        ("rarity_odds", json!("none")),
        ("source", json!("none")),
        ("custom_description_encounter_source_id", json!("NONE.NONE")),
        ("was_gold_stolen_back", json!(false)),
    ] {
        m.insert(k.into(), v);
    }
    m
}

/// A deck card's `props` (`SerializableCard.Props`, `SavedProperties.From`): the `[SavedProperty]` values of
/// the seven card classes that have any (v0.114.0 `Models.Cards/{Dowsing,GeneticAlgorithm,Guilty,MadScience,
/// ShowOff,SpoilsMap,TheScythe}.cs`), in declaration order; enums are written as their ints. None for every
/// other card (the game writes no props then).
#[must_use]
pub fn card_props(card: &sts2_core::cards::Card) -> Option<Value> {
    use sts2_core::cards::{CardId, CardType, VarKey};
    let generic = i64::from(card.combat_var(VarKey::Generic));
    Some(match card.card_id {
        // `RoomsEntered` (Dowsing.cs:31) and `CombatsSeen` (Guilty.cs:26): the engine counts both in the deck
        // card's Generic slot (`RunState::tick_dowsing_quests_v0111`, `tick_guilty_after_combat_end`).
        CardId::Dowsing => ints(&[("RoomsEntered", generic)]),
        CardId::Guilty => ints(&[("CombatsSeen", generic)]),
        // `CurrentBlock` = 1 + `IncreasedBlock` (GeneticAlgorithm.cs:16-56); the engine grows the deck card's
        // base block.
        CardId::GeneticAlgorithm => {
            let b = i64::from(card.base_block);
            ints(&[("CurrentBlock", b), ("IncreasedBlock", b - 1)])
        }
        // `CurrentDamage` = 13 + `IncreasedDamage` (TheScythe.cs:19-50), on the deck card's base damage.
        CardId::TheScythe => {
            let dmg = i64::from(card.base_damage);
            ints(&[("CurrentDamage", dmg), ("IncreasedDamage", dmg - 13)])
        }
        // `CurrentAim` = 5 + `IncreasedAim` (ShowOff.cs:19-98); the engine folds IncreasedAim into Generic.
        CardId::ShowOffCard => ints(&[("CurrentAim", 5 + generic), ("IncreasedAim", generic)]),
        // `SpoilsActIndex`, set to 1 by `AfterCreated` (SpoilsMap.cs:43); the engine's quest act is the same
        // (`apply_spoils_map`'s SPOILS_ACT 2, counted from 1).
        CardId::SpoilsMap => ints(&[("SpoilsActIndex", 1)]),
        // `TinkerTimeType` (order -1, AlwaysSave) and `TinkerTimeRider` (SaveIfNotTypeDefault), MadScience.cs:
        // 111-136, packed `(mode << 4) | rider` in Generic (sts2-content `set_mad_science_variant`). The game's
        // CardType counts None=0, Attack, Skill, Power; RiderEffect None=0, Sapping, ... as the engine's.
        CardId::MadScience => {
            let kind = match card.card_type {
                CardType::Skill => 2,
                CardType::Power => 3,
                _ => 1,
            };
            let rider = generic & 0xF;
            if rider == 0 {
                ints(&[("TinkerTimeType", kind)])
            } else {
                ints(&[("TinkerTimeType", kind), ("TinkerTimeRider", rider)])
            }
        }
        _ => return None,
    })
}

/// Relics whose `[SavedProperty]` values the engine doesn't model (v0.114.0 `Models.Relics`): their props
/// stay a gap when owned.
const RELIC_PROPS_UNMODELLED: [(&str, &str); 7] = [
    ("ARCHAIC_TOOTH", "StarterCard, AncientCard"),
    ("BYRDINE", "Hair"),
    ("DUSTY_TOME", "AncientCard"),
    (
        "FUR_COAT",
        "FurCoatCoordCols, FurCoatCoordRows, FurCoatCoordsSet",
    ),
    ("GOLDEN_COMPASS", "GoldenPathAct"),
    ("PAELS_TOOTH", "SerializableCards"),
    ("TOUCH_OF_OROBAS", "StarterRelic, UpgradedRelic"),
];

/// A character's `ModelId` entry (`CHARACTER.DEFECT`).
const fn character_key(c: sts2_core::potions::CharacterId) -> &'static str {
    use sts2_core::potions::CharacterId::{Defect, Fool, Ironclad, Necrobinder, Regent, Silent};
    match c {
        Ironclad => "IRONCLAD",
        Silent => "SILENT",
        Defect => "DEFECT",
        Regent => "REGENT",
        Necrobinder => "NECROBINDER",
        Fool => "FOOL",
    }
}

/// The skin a pet relic picks when obtained: `Skin = new Rng(Owner, Id, 0).NextItem(SkinOptions)` (v0.114.0
/// `Models.Relics/PaelsLegion.cs:122`, `Byrdpip.cs:78`), a stream off the run's seed that the engine's
/// [`sts2_core::run_rng_set::RunRngSet::named`] computes for player slot 0. Cosmetic, but saved and in the state
/// checksum: 2Q8ER2S6B9XM from floor 20 loaded the default `eyes` where the game had `spikes`.
#[must_use]
pub fn relic_skin(rs: &sts2_core::runstate::RunState, relic: &str) -> &'static str {
    const PAELS_LEGION: [&str; 4] = ["eyes", "horns", "spikes", "wings"];
    const BYRDPIP: [&str; 4] = ["version1", "version2", "version3", "version4"];
    let options: &[&'static str] = if relic == "BYRDPIP" {
        &BYRDPIP
    } else {
        &PAELS_LEGION
    };
    let n = i32::try_from(options.len()).unwrap_or(1);
    let i = rs.rng.named(relic).next_int(0, n);
    options[usize::try_from(i).unwrap_or(0)]
}

/// Every owned relic's `props` (`SerializableRelic.Props`) the engine can supply, and the gaps left.
///
/// - Counters in [`relic_prop`] (as `save_export.relic_props`), now written whenever the engine holds the
///   counter, 0 included: the game saves them unconditionally (`[SavedProperty]` is AlwaysSave), and a spent
///   Bone Tea or Ember Tea (CombatsLeft 0) must not load as fresh.
/// - The other counter relics and run fields: Sword of Stone, Tea of Discourtesy, Silver Crucible, Wongo's
///   Mystery Ticket, Winged Boots, Wuppy, Byrdpip's swoops, Fur Coat's act.
/// - Latches: Lizard Tail, Maw Bank, Lava Rock, Silken Tress, Bath Robes, (Fake) Venerable Tea Set,
///   Lava Lamp (false between fights).
/// - `RelicModel.IsWax` / `IsMelted` (SaveIfNotTypeDefault: written only when true).
#[must_use]
pub fn relic_props_full(
    rs: &sts2_core::runstate::RunState,
    counters: &Map<String, Value>,
) -> (BTreeMap<String, Value>, Vec<String>) {
    let mut props: BTreeMap<String, Value> = BTreeMap::new();
    let mut gaps = Vec::new();
    let counter = |r: &str| counters.get(r).and_then(as_int);
    for &rid in &rs.relics {
        let name = rid.to_python_name();
        let c = counter(name);
        let mut ints_: Vec<(&str, i64)> = Vec::new();
        let mut strings: Vec<(&str, &str)> = Vec::new();
        let mut bools: Vec<(&str, bool)> = Vec::new();
        let mut model_ids: Vec<(&str, String)> = Vec::new();
        if let Some((prop, m)) = relic_prop(name) {
            if let Some(v) = c {
                ints_.push((prop, m.map_or(v, |m| py_mod(v, m))));
            }
        }
        match name {
            "SWORD_OF_STONE" => ints_.push(("ElitesDefeated", c.unwrap_or(0))),
            "TEA_OF_DISCOURTESY" => {
                if let Some(v) = c {
                    ints_.push(("CombatsLeft", v));
                }
            }
            "SILVER_CRUCIBLE" => {
                let v = c.unwrap_or(0);
                ints_.push(("TimesUsed", v & 0xff));
                ints_.push(("TreasureRoomsEntered", (v >> 8) & 0xff));
            }
            "WONGOS_MYSTERY_TICKET" => {
                let v = c.unwrap_or(0);
                // The engine's -1 marks "gave its relic", after 5 combats.
                ints_.push(("CombatsFinished", if v < 0 { 5 } else { v }));
                bools.push(("GaveRelic", v < 0));
            }
            "WINGED_BOOTS" => ints_.push(("TimesUsed", i64::from(rs.winged_boots_off_path_used))),
            "WUPPY" => {
                ints_.push(("CurrentHp", i64::from(rs.wuppy_current_hp())));
                ints_.push(("MaxHp", i64::from(rs.wuppy_max_hp())));
            }
            "BYRDPIP" => {
                ints_.push(("SwoopsPlayed", c.unwrap_or(0)));
                strings.push(("Skin", relic_skin(rs, name)));
            }
            "FUR_COAT" => {
                if let Some(a) = rs.fur_coat_act_index {
                    ints_.push(("FurCoatActIndex", i64::from(a)));
                }
            }
            "LIZARD_TAIL" => bools.push(("WasUsed", c.unwrap_or(0) != 0)),
            "MAW_BANK" => bools.push(("HasItemBeenBought", c.unwrap_or(0) != 0)),
            "LAVA_ROCK" => bools.push(("HasTriggered", c.unwrap_or(0) != 0)),
            "SILKEN_TRESS" => bools.push(("IsUsed", c.unwrap_or(0) != 0)),
            "BATH_ROBES" => bools.push((
                "WasUsed",
                c.unwrap_or(0) & i64::from(sts2_core::relic_effects::v0113_event::BATH_ROBES_USED)
                    != 0,
            )),
            "VENERABLE_TEA_SET" | "FAKE_VENERABLE_TEA_SET" => {
                bools.push(("GainEnergyInNextCombat", c == Some(1)));
            }
            "LAVA_LAMP" => bools.push(("TookDamageThisCombat", false)),
            "PAELS_LEGION" => strings.push(("Skin", relic_skin(rs, name))),
            // PaelsWing.RewardsSacrificed: every card reward sacrificed, never reduced (the relic tests it modulo 2).
            "PAELS_WING" => {
                ints_.push(("RewardsSacrificed", i64::from(rs.pael_sacrificed_count())));
            }
            // SeaGlass.CharacterId: the character Orobas stamped it with.
            "SEA_GLASS" => model_ids.push((
                "CharacterId",
                format!("CHARACTER.{}", character_key(rs.sea_glass_character())),
            )),
            _ => {}
        }
        if rs.wax_relics.contains(&rid) {
            bools.push(("IsWax", true));
        }
        if rs.melted_relics.contains(&rid) {
            bools.push(("IsMelted", true));
        }
        if let Some((_, what)) = RELIC_PROPS_UNMODELLED.iter().find(|(r, _)| *r == name) {
            gaps.push(format!("relic props not modelled: {name} ({what})"));
        }
        let mut o = Map::new();
        if !ints_.is_empty() {
            o.insert("ints".into(), ints(&ints_)["ints"].clone());
        }
        if !bools.is_empty() {
            let l: Vec<Value> = bools
                .iter()
                .map(|(n, v)| json!({"name": n, "value": v}))
                .collect();
            o.insert("bools".into(), Value::Array(l));
        }
        if !strings.is_empty() {
            let l: Vec<Value> = strings
                .iter()
                .map(|(n, v)| json!({"name": n, "value": v}))
                .collect();
            o.insert("strings".into(), Value::Array(l));
        }
        if !model_ids.is_empty() {
            let l: Vec<Value> = model_ids
                .iter()
                .map(|(n, v)| json!({"name": n, "value": v}))
                .collect();
            o.insert("model_ids".into(), Value::Array(l));
        }
        if !o.is_empty() {
            props.insert(format!("RELIC.{name}"), Value::Object(o));
        }
    }
    (props, gaps)
}

// ── per-floor player stats (PlayerMapPointHistoryEntry) ──────────────────

/// What the engine shows happened to the player on one floor, the way the game's
/// `PlayerMapPointHistoryEntry` counts it (v0.114.0 `Runs/PlayerMapPointHistoryEntry.cs`; `PlayerCmd.GainGold` /
/// `LoseGold`, `CreatureCmd` damage, heal and max-HP changes), measured as differences between rows.
#[derive(Debug, Clone, Default)]
pub struct FloorStats {
    pub gold_gained: i64,
    pub gold_spent: i64,
    pub gold_lost: i64,
    pub gold_stolen: i64,
    pub damage_taken: i64,
    pub hp_healed: i64,
    pub max_hp_lost: i64,
    pub max_hp_gained: i64,
    /// (hp, max hp, gold) after the floor's last row (`UpdatePlayerStatsInMapPointHistory`).
    pub current: Option<(i64, i64, i64)>,
    pub cards_gained: Vec<Value>,
    pub cards_removed: Vec<Value>,
    pub upgraded_cards: Vec<Value>,
}

impl FloorStats {
    /// Add one row's change: `before` and `after` are (hp, max hp, gold); `phase` the engine's phase after
    /// the row (a gold loss in a fight is a theft, in a shop or event a purchase).
    pub fn add(
        &mut self,
        before: (i64, i64, i64),
        after: (i64, i64, i64),
        phase: &str,
        row_t: &str,
    ) {
        let (dhp, dmax, dgold) = (after.0 - before.0, after.1 - before.1, after.2 - before.2);
        if dgold > 0 {
            self.gold_gained += dgold;
        } else if dgold < 0 {
            if phase == "combat" {
                self.gold_stolen -= dgold;
            } else if phase == "shop" || phase == "event" || row_t == "ShopBuy" {
                self.gold_spent -= dgold;
            } else {
                self.gold_lost -= dgold;
            }
        }
        // A max-HP gain raises HP with it and a loss can cut HP to the new max: neither is a heal or damage.
        let mut hp = dhp;
        if dmax > 0 {
            self.max_hp_gained += dmax;
            hp -= dmax.min(dhp.max(0));
        } else if dmax < 0 {
            self.max_hp_lost -= dmax;
            hp -= dmax.max(dhp.min(0));
        }
        if hp > 0 {
            self.hp_healed += hp;
        } else {
            self.damage_taken -= hp;
        }
        self.current = Some(after);
    }

    /// The history entry's `player_stats[0]`. Lists are written only when not empty
    /// (`SaveIfNotCollectionEmptyOrNull`).
    #[must_use]
    pub fn to_value(&self, fallback: (Value, Value, Value)) -> Value {
        let (hp, max_hp, gold) = match self.current {
            Some((h, m, g)) => (json!(h), json!(m), json!(g)),
            None => fallback,
        };
        let mut v = json!({
            "player_id": 1, "current_hp": hp, "max_hp": max_hp, "current_gold": gold,
            "gold_gained": self.gold_gained, "gold_spent": self.gold_spent, "gold_lost": self.gold_lost,
            "gold_stolen": self.gold_stolen, "damage_taken": self.damage_taken, "hp_healed": self.hp_healed,
            "max_hp_lost": self.max_hp_lost, "max_hp_gained": self.max_hp_gained,
        });
        for (k, l) in [
            ("cards_gained", &self.cards_gained),
            ("cards_removed", &self.cards_removed),
            ("upgraded_cards", &self.upgraded_cards),
        ] {
            if !l.is_empty() {
                v[k] = Value::Array(l.clone());
            }
        }
        v
    }
}

/// (hp, max hp, gold) as the game shows them: the fight's during combat, else the run's.
fn vitals(d: &TapeDriver) -> (i64, i64, i64) {
    let gold = i64::from(emit_rm::gold(&d.rm));
    match (&d.rm.combat, d.phase()) {
        (Some(c), "combat") => (
            i64::from(c.player.current_hp),
            i64::from(c.player.max_hp),
            gold,
        ),
        _ => (
            i64::from(d.rm.run_state.current_hp),
            i64::from(d.rm.run_state.max_hp),
            gold,
        ),
    }
}

/// The game's card ids of the deck as `master_deck_detailed` lists it.
fn deck_ids(d: &TapeDriver) -> Vec<String> {
    emit_rm::effective_master_deck_indices(&d.rm)
        .into_iter()
        .filter_map(|i| d.rm.run_state.master_deck.get(i))
        .map(|c| format!("CARD.{}", game_card_id(c.card_id.to_python_name())))
        .collect()
}

// ── difflib ──────────────────────────────────────────────────────────────

/// `difflib.SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks()` without the final sentinel:
/// `(i, j, n)` with `a[i..i+n] == b[j..j+n]`, in Python's order.
#[must_use]
#[allow(clippy::many_single_char_names)]
pub fn matching_blocks(a: &[String], b: &[String]) -> Vec<(usize, usize, usize)> {
    let mut b2j: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (j, x) in b.iter().enumerate() {
        b2j.entry(x.as_str()).or_default().push(j);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: BTreeMap<usize, usize> = BTreeMap::new();
        for (i, ai) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut new: BTreeMap<usize, usize> = BTreeMap::new();
            if let Some(js) = b2j.get(ai.as_str()) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j
                        .checked_sub(1)
                        .and_then(|p| j2len.get(&p))
                        .copied()
                        .unwrap_or(0)
                        + 1;
                    new.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = new;
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a[besti + bestsize] == b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    };
    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut out = Vec::new();
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            out.push((i, j, k));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    out.sort_unstable();
    out
}

// ── the export driver ────────────────────────────────────────────────────

/// One floor's room as the tape shows it (`ExportDriver.rooms[floor]`).
#[derive(Debug, Clone, Default)]
pub struct Room {
    pub act: Value,
    pub room_type: Option<String>,
    pub model_id: Value,
    pub turns: Option<i64>,
    pub state: Value,
}

/// A save kept at a map move (`AllDriver.saves`): floor, save, export note, divergences so far.
#[derive(Debug, Clone)]
pub struct Capture {
    pub floor: i64,
    pub save: Value,
    pub note: Value,
    pub divergences: Vec<Value>,
}

/// `ExportDriver`'s state (and `AllDriver`'s, with `all`).
#[derive(Debug, Default)]
pub struct Export {
    /// The floor whose map move is saved.
    pub target: i64,
    /// Keep a save at every map move instead of stopping at the target (`seek.AllDriver`).
    pub all: bool,
    pub save: Option<Value>,
    pub note: Option<Value>,
    pub saves: Vec<Capture>,
    /// `(card key, floor gained)`, deck order.
    pub deck_floor: Vec<(String, i64)>,
    pub relic_floor: HashMap<String, i64>,
    /// floor -> history entry built from the tape.
    pub rooms: BTreeMap<i64, Room>,
    /// The game's card ids, aligned with `deck_floor`.
    pub deck_ids: Vec<String>,
    /// (hp, max hp, gold) after the last row.
    pub last: Option<(i64, i64, i64)>,
    /// floor -> what the engine shows happened on it.
    pub stats: BTreeMap<i64, FloorStats>,
    /// The player's combat state as the last fight left it: (turn number, energy, stars).
    pub combat_leftover: Option<(i64, i64, i64)>,
    /// Save at a fight's end instead of a map move: the tape record right after the fight's CombatEnd
    /// boundary ([`Self::capture_fight_end`]).
    pub fight_end: Option<i64>,
    /// Why no fight-end save was made, when the engine refused one.
    pub refused: Option<String>,
    /// [`Self::deck_floor`] as the last fight started: the floors of the cards a thief returns at its end.
    pub fight_deck_floor: Vec<(String, i64)>,
}

/// The hook that feeds an [`Export`] (shared with the caller, which reads the saves after the run).
#[derive(Debug)]
pub struct ExportHook(pub Rc<RefCell<Export>>);

impl DriverHooks for ExportHook {
    fn after_step(&mut self, d: &TapeDriver, row: usize) -> R {
        let mut ex = self.0.borrow_mut();
        ex.step(d, row);
        ex.capture_fight_end(d, row)
    }

    fn before_take(&mut self, d: &TapeDriver, act: &Value) -> R {
        self.0.borrow_mut().take(d, act)
    }

    fn at_ancient_move(&mut self, d: &TapeDriver, dest: &Value, enter_row: &Value) -> R {
        let Some(rm) = d.rm.run_at_ancient_save() else {
            return Ok(());
        };
        self.0.borrow_mut().capture(d, &rm, dest, enter_row)
    }
}

/// Attach an export to a driver: stop at the map move into `floor`, or keep every save with `all`.
pub fn attach(d: &mut TapeDriver, floor: i64, all: bool) -> Rc<RefCell<Export>> {
    let ex = Rc::new(RefCell::new(Export {
        target: floor,
        all,
        ..Export::default()
    }));
    // The save in the move into each act's Ancient is built from the run before that Ancient started.
    d.rm.set_keep_before_ancient(true);
    d.hooks = Some(Box::new(ExportHook(Rc::clone(&ex))));
    ex
}

/// Attach an export that saves at a fight's end: the tape record right after that fight's CombatEnd
/// ([`Export::capture_fight_end`]).
pub fn attach_fight_end(d: &mut TapeDriver, record: i64) -> Rc<RefCell<Export>> {
    let ex = Rc::new(RefCell::new(Export {
        fight_end: Some(record),
        ..Export::default()
    }));
    d.rm.set_keep_at_combat_end(true);
    d.hooks = Some(Box::new(ExportHook(Rc::clone(&ex))));
    ex
}

/// The floor whose stats and arrivals row `t` belongs to, given the floor the replay reports after it. What the
/// map move row does happens on entering the next room (Lord's Parasol's free shop is bought there), after the
/// game appended that room to its map history: it belongs to the next floor (`RelicCmd.Obtain` /
/// `CardPileCmd.Add`: `FloorAddedToDeck = TotalFloor`). The row still carries the floor being left.
fn row_floor(floor: Option<i64>, t: &str) -> i64 {
    floor.unwrap_or(0).max(1) + i64::from(t == "Action_NetMoveToMapCoordAction")
}

fn row_t(r: &Value) -> &str {
    get(r, "t").as_str().unwrap_or("")
}

impl Export {
    /// `ExportDriver.step`'s tracking, after the driver handled row `ri`: when each card and relic arrives,
    /// and what each floor's room was.
    pub fn step(&mut self, d: &TapeDriver, ri: usize) {
        let f = row_floor(as_int(&d.res.floor), row_t(&d.j.rows[ri]));
        let now = vitals(d);
        if let Some(before) = self.last {
            self.stats
                .entry(f)
                .or_default()
                .add(before, now, d.phase(), row_t(&d.j.rows[ri]));
        }
        self.last = Some(now);
        if let Some(c) = &d.rm.combat {
            self.combat_leftover = Some((
                i64::from(c.turn_number()),
                i64::from(c.player.energy),
                i64::from(c.player.stars),
            ));
        }
        let ids = deck_ids(d);
        let deck: Vec<String> = emit_rm::master_deck_detailed(&d.rm)
            .into_iter()
            .map(|(c, up)| if up { format!("{c}+") } else { c })
            .collect();
        let mut have: BTreeMap<&str, usize> = BTreeMap::new();
        for (k, _) in &self.deck_floor {
            *have.entry(k.as_str()).or_default() += 1;
        }
        let mut want: BTreeMap<&str, usize> = BTreeMap::new();
        for k in &deck {
            *want.entry(k.as_str()).or_default() += 1;
        }
        if have != want {
            // Align by position on the base card name: the deck keeps its order (a gain appends, an upgrade
            // or a removal stays in place), so an upgraded copy keeps its own floor.
            let old_keys: Vec<String> = self
                .deck_floor
                .iter()
                .map(|(k, _)| k.trim_end_matches('+').to_string())
                .collect();
            let new_keys: Vec<String> = deck
                .iter()
                .map(|k| k.trim_end_matches('+').to_string())
                .collect();
            let mut out: Vec<Option<(String, i64)>> = vec![None; deck.len()];
            let mut kept = vec![false; self.deck_floor.len()];
            let st = self.stats.entry(f).or_default();
            for (a, b, n) in matching_blocks(&old_keys, &new_keys) {
                for k in 0..n {
                    out[b + k] = Some((deck[b + k].clone(), self.deck_floor[a + k].1));
                    kept[a + k] = true;
                    if !self.deck_floor[a + k].0.ends_with('+') && deck[b + k].ends_with('+') {
                        st.upgraded_cards.push(json!(ids.get(b + k)));
                    }
                }
            }
            for (a, k) in kept.iter().enumerate() {
                if !k {
                    let mut c = json!({"id": self.deck_ids.get(a), "floor_added_to_deck": self.deck_floor[a].1});
                    if self.deck_floor[a].0.ends_with('+') {
                        c["current_upgrade_level"] = json!(1);
                    }
                    st.cards_removed.push(c);
                }
            }
            for (b, o) in out.iter().enumerate() {
                if o.is_none() {
                    let mut c = json!({"id": ids.get(b), "floor_added_to_deck": f});
                    if deck[b].ends_with('+') {
                        c["current_upgrade_level"] = json!(1);
                    }
                    st.cards_gained.push(c);
                }
            }
            self.deck_floor = out
                .into_iter()
                .enumerate()
                .map(|(i, o)| o.unwrap_or_else(|| (deck[i].clone(), f)))
                .collect();
        }
        self.deck_ids = ids;
        for rid in emit_rm::relics(&d.rm) {
            self.relic_floor.entry(rid).or_insert(f);
        }
        let row = &d.j.rows[ri];
        let floor = as_int(get(row, "floor")).unwrap_or(0);
        let act = || match row.get("act") {
            Some(a) => a.clone(),
            None => Value::from(0),
        };
        match row_t(row) {
            "Boundary_RoomEnter" => {
                let e = self.rooms.entry(floor).or_insert_with(|| Room {
                    act: act(),
                    ..Room::default()
                });
                let room = get(row, "room");
                e.room_type = Some(tape_room(if truthy(room) {
                    room.as_str().unwrap_or("")
                } else {
                    ""
                }));
                if truthy(get(row, "event")) {
                    e.model_id = get(row, "event").clone();
                }
            }
            "Boundary_CombatStart" => {
                let e = self.rooms.entry(floor).or_insert_with(|| Room {
                    act: act(),
                    ..Room::default()
                });
                e.model_id = get(row, "data").clone();
                e.turns = Some(0);
                self.fight_deck_floor.clone_from(&self.deck_floor);
            }
            "Boundary_TurnStart" => {
                if let Some(e) = self.rooms.get_mut(&floor) {
                    e.turns = Some(e.turns.unwrap_or(0) + 1);
                }
            }
            "Boundary_RoomExit" | "Boundary_CombatEnd" if truthy(get(row, "state")) => {
                let e = self.rooms.entry(floor).or_insert_with(|| Room {
                    act: act(),
                    ..Room::default()
                });
                e.state = get(row, "state").clone();
            }
            _ => {}
        }
    }

    /// `ExportDriver.take` / `AllDriver.take`: at a map move whose room is entered within the next 11 rows,
    /// build the save (and stop at the target floor unless keeping all).
    ///
    /// A move made by the mid-run fast-forward (`history_start`) is not a tape move: the row being handled is
    /// the RunStart, which has no destination. Python raises `KeyError: 'action'` there; this skips it.
    ///
    /// # Errors
    /// [`Stop::Captured`] at the target floor's move.
    pub fn take(&mut self, d: &TapeDriver, act: &Value) -> R {
        if get(act, "action").as_str() != Some("move") {
            return Ok(());
        }
        let rows = &d.j.rows;
        let lo = (d.i + 1).min(rows.len());
        let hi = (d.i + 12).min(rows.len());
        let Some(nxt) = rows[lo..hi]
            .iter()
            .find(|x| row_t(x) == "Boundary_RoomEnter")
        else {
            return Ok(());
        };
        let Some(dest) = d
            .row
            .and_then(|i| rows.get(i))
            .and_then(|r| r.get("action"))
            .and_then(|a| a.get("destination"))
        else {
            return Ok(());
        };
        self.capture(d, &d.rm, dest, nxt)
    }

    /// Keep the save of the move to `dest` whose room the tape enters at `enter_row` (and stop at the target
    /// floor unless keeping all), built from the run `rm` (see [`Self::build_from`]).
    ///
    /// # Errors
    /// [`Stop::Captured`] at the target floor's move.
    pub fn capture(
        &mut self,
        d: &TapeDriver,
        rm: &sts2_core::run_manager::RunManager,
        dest: &Value,
        enter_row: &Value,
    ) -> R {
        if !self.all && self.save.is_some() {
            return Ok(());
        }
        let floor = as_int(get(enter_row, "floor")).unwrap_or(0);
        if !self.all && floor != self.target {
            return Ok(());
        }
        if self.all {
            self.target = floor;
        }
        let (save, note) = self.build_from(d, rm, dest, enter_row);
        if self.all {
            self.saves.push(Capture {
                floor,
                save,
                note,
                divergences: d.res.divergences.clone(),
            });
            Ok(())
        } else {
            self.save = Some(save);
            self.note = Some(note);
            Err(Stop::Captured)
        }
    }

    /// At the tape's CombatEnd row right before [`Self::fight_end`]: the save the game writes when that fight
    /// ends, with the room finished (`pre_finished_room`), built from the run as it stood then
    /// ([`sts2_core::run_manager::RunManager::run_at_combat_end`]). A load of it puts the run on the fight's
    /// reward screen; the game rolls the rewards again from the save's RNG, so the save is the run before the
    /// roll. The room history holds the fight's own floor (entered, its turns taken), and the visited points
    /// hold its point once.
    ///
    /// The room's `ExtraRewards` (rewards added during the fight) are written by [`Self::fight_extra_rewards`]:
    /// gold handed back (`HeistPower`), Royalties' gold, The Hunt's card rewards and the cards thieves return.
    ///
    /// # Errors
    /// [`Stop::Captured`] once the save is made or refused.
    pub fn capture_fight_end(&mut self, d: &TapeDriver, ri: usize) -> R {
        let Some(want) = self.fight_end else {
            return Ok(());
        };
        let rows = &d.j.rows;
        if row_t(&rows[ri]) != "Boundary_CombatEnd"
            || rows.get(ri + 1).and_then(|r| as_int(get(r, "s"))) != Some(want)
        {
            return Ok(());
        }
        let refuse = |ex: &mut Self, why: String| {
            ex.refused = Some(why);
            Err(Stop::Captured)
        };
        let Some(rm) = d.rm.run_at_combat_end() else {
            return refuse(
                self,
                "the engine kept no run at this fight's end (not a won map fight)".into(),
            );
        };
        let Some(ei) = rows[..ri]
            .iter()
            .rposition(|x| row_t(x) == "Boundary_RoomEnter")
        else {
            return refuse(self, "no room entry before the fight's end".into());
        };
        let enter = &rows[ei];
        let floor = as_int(get(enter, "floor")).unwrap_or(0);
        if as_int(get(&rows[ri], "floor")) != Some(floor) {
            return refuse(
                self,
                "the fight's end is not in the room last entered".into(),
            );
        }
        let Some(dest) = rows[..ei]
            .iter()
            .rev()
            .find_map(|r| r.get("action").and_then(|a| a.get("destination")))
            .cloned()
        else {
            return refuse(self, "no map move into the fight's room".into());
        };
        let rs = &rm.run_state;
        if !rs.pending_rewards.is_empty() {
            return refuse(
                self,
                "the run holds queued rewards the save writer doesn't model".into(),
            );
        }
        let Some(combat) = rm.combat.as_ref() else {
            return refuse(self, "the engine kept no fight at this fight's end".into());
        };
        let Some(room) = rs.current_room else {
            return refuse(self, "the engine has no current room".into());
        };
        self.target = floor + 1; // the history holds the fight's floor
        let (mut save, note) = self.build_from(d, rm, &dest, enter);
        self.target = floor;
        // `build_from` adds the move's destination to the visited points, which the run already holds here.
        if let Some(c) = save
            .get_mut("visited_map_coords")
            .and_then(Value::as_array_mut)
        {
            if c.len() >= 2 && c[c.len() - 1] == c[c.len() - 2] {
                c.pop();
            }
        }
        let character = py_str(get(&d.j.header, "character"));
        let rewards = self.fight_extra_rewards(rm, combat, room.room_type, &character, floor);
        let mut extra = Map::new();
        if !rewards.is_empty() {
            extra.insert("1".into(), Value::Array(rewards));
        }
        let room_type = lower_snake(&format!("{:?}", room.room_type));
        let mut finished = json!({
            // The tape records the fight's CombatStart before its room entry.
            "encounter_id": rows[..ri].iter().rev().take_while(|r| row_t(r) != "Boundary_RoomExit")
                .find(|r| row_t(r) == "Boundary_CombatStart")
                .and_then(|r| get(r, "data").as_str())
                .map(|e| if e.starts_with("ENCOUNTER.") { e.to_string() } else { format!("ENCOUNTER.{e}") }),
            "event_id": null,
            "is_pre_finished": true,
            "parent_event_id": null,
            "reward_proportion": rs.last_combat_gold_proportion,
            "room_type": room_type,
            "should_resume_parent_event": true,
        });
        if !extra.is_empty() {
            finished["extra_rewards"] = Value::Object(extra);
        }
        save["pre_finished_room"] = finished;
        self.save = Some(save);
        self.note = Some(note);
        Err(Stop::Captured)
    }

    /// The rewards a won fight added to its room (`CombatRoom.ExtraRewards`), in the order the game populates
    /// them when the save loads (`RewardsSet.WithRewardsFromRoom`): gold a Heist carrier handed back
    /// (`GoldReward`, stolen back), The Hunt's card reward per Fatal kill (`TheHunt.cs` `OnPlay`:
    /// `CardReward(CardCreationOptions.ForRoom(owner, roomType), 3)`), Royalties' gold, then each card a
    /// thief returns (`SwipePower.cs` `BeforeDeath`: a `SpecialCardReward` of the deck card, described by the
    /// `ThievingHopperWeak` encounter). Gold and card rewards read the rewards RNG as they populate, so their
    /// order is the engine's (`RunManager::populate_fixed_extra_gold_rewards`); a returned card reads none.
    ///
    /// A card reward is written as `CardReward.ToSerializable` writes it: the character's card pool, an
    /// encounter source and the room's rarity odds (`CardCreationOptions.ForRoom`). A returned card keeps the
    /// floor it first joined the deck, found among the cards that left the deck since the fight started.
    fn fight_extra_rewards(
        &self,
        rm: &sts2_core::run_manager::RunManager,
        combat: &sts2_core::CombatState,
        room_type: sts2_core::runstate::RoomType,
        character: &str,
        floor: i64,
    ) -> Vec<Value> {
        use sts2_core::runstate::RoomType;
        let rs = &rm.run_state;
        let mut out = Vec::new();
        let gold = |amount: i32, stolen_back: bool| {
            let mut r = save_reward("gold");
            r.insert("gold_amount".into(), json!(amount));
            r.insert("was_gold_stolen_back".into(), json!(stolen_back));
            Value::Object(r)
        };
        // `pending_extra_reward_gold` holds the Heist gold first (when the carrier died), then Royalties'.
        let mut golds = rs.pending_extra_reward_gold.iter();
        if combat.heist_recovered_gold > 0 {
            if let Some(&g) = golds.next() {
                out.push(gold(g, true));
            }
        }
        let odds = match room_type {
            RoomType::Elite => "elite_encounter",
            RoomType::Boss => "boss_encounter",
            _ => "regular_encounter",
        };
        // `CharacterModel.CardPool`'s id: category `CARD_POOL`, entry the slug of `<Character>CardPool`.
        let pool = format!("CARD_POOL.{character}_CARD_POOL");
        for _ in 0..combat.combat_log.extra_card_rewards_this_combat {
            let mut r = save_reward("card");
            r.insert("card_pools".into(), json!([pool]));
            r.insert("source".into(), json!("encounter"));
            r.insert("rarity_odds".into(), json!(odds));
            r.insert("option_count".into(), json!(3));
            out.push(Value::Object(r));
        }
        for &g in golds {
            out.push(gold(g, false));
        }
        // The cards that left the deck since the fight started, with their floors: a returned card was
        // taken out of its slot (`remove_swiped_cards_from_master_deck`).
        let old: Vec<String> = self
            .fight_deck_floor
            .iter()
            .map(|(k, _)| k.trim_end_matches('+').to_string())
            .collect();
        let now: Vec<String> = rs
            .master_deck
            .iter()
            .map(|c| format!("{:?}", c.card_id))
            .collect();
        let mut kept = vec![false; old.len()];
        for (a, _, n) in matching_blocks(&old, &now) {
            for k in &mut kept[a..a + n] {
                *k = true;
            }
        }
        for c in &rs.pending_swipe_returns {
            let key = format!("{:?}", c.card_id);
            let fl = (0..old.len())
                .find(|&i| !kept[i] && old[i] == key)
                .map_or(floor, |i| {
                    kept[i] = true;
                    self.fight_deck_floor[i].1
                });
            let mut r = save_reward("special_card");
            r.insert("special_card".into(), save_card(c, fl));
            r.insert(
                "custom_description_encounter_source_id".into(),
                json!("ENCOUNTER.THIEVING_HOPPER_WEAK"),
            );
            out.push(Value::Object(r));
        }
        out
    }

    // ── assembling the SerializableRun ────────────────────────────────
    /// `ExportDriver.build`: the save and its export note.
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)]
    pub fn build(&self, d: &TapeDriver, dest: &Value, enter_row: &Value) -> (Value, Value) {
        self.build_from(d, &d.rm, dest, enter_row)
    }

    /// [`Self::build`] from the run `rm` (the driver's own, or the run as the game saves it in the move into
    /// an act's Ancient, [`sts2_core::run_manager::RunManager::run_at_ancient_save`]).
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)]
    pub fn build_from(
        &self,
        d: &TapeDriver,
        rm: &sts2_core::run_manager::RunManager,
        dest: &Value,
        enter_row: &Value,
    ) -> (Value, Value) {
        let p = emit_rm::debug_save_parts(rm);
        let hdr = &d.j.header;
        let character = py_str(get(hdr, "character"));
        let floor = self.target;
        let mut coords: Vec<Value> = items(get(&p, "visited_map_coords"))
            .iter()
            .map(|c| json!({"col": c[0], "row": c[1]}))
            .collect();
        coords.push(json!({"col": get(dest, "col"), "row": get(dest, "row")}));

        let deck: Vec<Value> = rm
            .run_state
            .master_deck
            .iter()
            .zip(&self.deck_floor)
            .map(|(c, (_, fl))| save_card(c, *fl))
            .collect();

        let counters = get(&p, "relic_counters")
            .as_object()
            .cloned()
            .unwrap_or_default();
        let (props, mut gaps) = relic_props_full(&rm.run_state, &counters);
        let mut relics = Vec::new();
        for rid in emit_rm::relics(rm) {
            let mut relic = Map::new();
            relic.insert(
                "floor_added_to_deck".into(),
                json!(self.relic_floor.get(&rid).copied().unwrap_or(1)),
            );
            if let Some(pr) = props.get(&rid) {
                relic.insert("props".into(), pr.clone());
            }
            relic.insert("id".into(), json!(rid));
            relics.push(Value::Object(relic));
        }
        let slots = items(get(&p, "potion_slot_indices"));
        let potions: Vec<Value> = emit_rm::potions(rm)
            .iter()
            .enumerate()
            .map(|(i, n)| {
                json!({"id": format!("POTION.{}", snake(n)),
                       "slot_index": slots.get(i).cloned().unwrap_or_else(|| json!(i))})
            })
            .collect();

        let grab = |bag: &Value| {
            let mut lists = Map::new();
            if let Some(o) = bag.as_object() {
                for (k, v) in o {
                    let ids: Vec<Value> = items(v)
                        .iter()
                        .map(|x| json!(format!("RELIC.{}", py_str(x))))
                        .collect();
                    lists.insert(k.to_lowercase(), Value::Array(ids));
                }
            }
            json!({ "relic_id_lists": lists })
        };
        let mut odds = Map::new();
        if let Some(o) = get(&p, "unknown_odds").as_object() {
            for (k, v) in o {
                odds.insert(
                    format!("unknown_map_point_{}_odds_value", k.to_lowercase()),
                    json!(f32(v.as_f64().unwrap_or(0.0))),
                );
            }
        }
        odds.entry("unknown_map_point_elite_odds_value")
            .or_insert(json!(-1));

        // Room history: one list per act, one entry per floor entered before this one.
        let mut history: Vec<Vec<Value>> = Vec::new();
        let acts_rooms = emit_rm::generated_rooms(rm);
        let mut seen: BTreeMap<(&str, i64), i64> = BTreeMap::new();
        let mut engine_hist: std::collections::VecDeque<Value> =
            items(get(&p, "map_point_history"))
                .iter()
                .cloned()
                .collect();
        let mut acts_started: BTreeSet<i64> = BTreeSet::new();
        let empty = Room::default();
        for fl in 1..floor {
            let e = self.rooms.get(&fl).unwrap_or(&empty);
            let a = if self.rooms.contains_key(&fl) {
                as_int(&e.act).unwrap_or(0)
            } else {
                0
            };
            let au = usize::try_from(a).unwrap_or(0);
            while history.len() <= au {
                history.push(Vec::new());
            }
            // The act's first floor is its Ancient, entered without a map move, so the engine's
            // history (appended per visited coord) doesn't hold it. A run that started without Neow has
            // none in act 1: its first floor is a map room, already in the engine's history.
            let start_room = a > 0 || !rm.run_state.started_without_neow();
            let (mpt, rt) = if acts_started.insert(a) && start_room {
                ("Ancient".to_string(), "Event".to_string())
            } else if let Some(h) = engine_hist.pop_front() {
                (py_str(&h[0]), py_str(&h[1]))
            } else {
                (
                    "Unknown".to_string(),
                    e.room_type.clone().unwrap_or_else(|| "event".into()),
                )
            };
            let room_type = lower_snake(&rt);
            let mut room = Map::new();
            room.insert("room_type".into(), json!(room_type));
            room.insert("turns_taken".into(), json!(e.turns.unwrap_or(0)));
            if truthy(&e.model_id) {
                room.insert("model_id".into(), e.model_id.clone());
            }
            for kind in ["monster", "elite", "boss"] {
                if room_type == kind {
                    *seen.entry((kind, a)).or_default() += 1;
                }
            }
            let st = &e.state;
            let num = |k: &str| {
                let v = get(st, k);
                if v.is_null() {
                    json!(0)
                } else {
                    v.clone()
                }
            };
            // Floors the engine played get its own counts; a mid-run tape's earlier floors keep the tape's
            // last state of the floor (save_export.py's values).
            let stats = self.stats.get(&fl).cloned().unwrap_or_default().to_value((
                num("Hp"),
                num("MaxHp"),
                num("Gold"),
            ));
            history[au].push(
                json!({"map_point_type": lower_snake(&mpt), "rooms": [Value::Object(room)],
                                    "player_stats": [stats]}),
            );
        }
        let act_index = as_int(get(&p, "act_index")).unwrap_or(1) - 1; // the engine counts acts from 1
        while history.len() <= usize::try_from(act_index).unwrap_or(0) {
            history.push(Vec::new());
        }

        let mut acts = Vec::new();
        let act1 = emit_rm::act1(rm).to_uppercase();
        let act_ids = [format!("ACT.{act1}"), "ACT.HIVE".into(), "ACT.GLORY".into()];
        for (a, g) in items(&acts_rooms).iter().enumerate() {
            let ai = i64::try_from(a).unwrap_or(0);
            let anc = get(&p, "rooms")
                .get(a)
                .map_or(&Value::Null, |r| get(r, "ancient"));
            let pa = get(&p, "acts").get(a).unwrap_or(&Value::Null);
            let shuffled = if truthy(get(pa, "event_ids_shuffled")) {
                get(pa, "event_ids_shuffled")
            } else {
                get(g, "events_shuffled")
            };
            let count = |k: &str| seen.get(&(k, ai)).copied().unwrap_or(0);
            let enc = |v: &Value| json!(format!("ENCOUNTER.{}", py_str(v)));
            acts.push(json!({"id": act_ids.get(a), "rooms": {
                "ancient_id": if truthy(anc) { json!(format!("EVENT.{}", snake(&py_str(anc)))) } else { Value::Null },
                "boss_encounters_visited": count("boss"),
                "boss_id": enc(get(g, "boss")),
                "elite_encounter_ids": items(get(g, "elite")).iter().map(enc).collect::<Vec<_>>(),
                "elite_encounters_visited": count("elite"),
                "event_ids": items(shuffled).iter().map(|x| json!(format!("EVENT.{}", snake(&py_str(x))))).collect::<Vec<_>>(),
                "events_visited": get(pa, "events_visited"),
                "normal_encounter_ids": items(get(g, "normal")).iter().map(enc).collect::<Vec<_>>(),
                "normal_encounters_visited": count("monster"),
                "second_boss_id": if truthy(get(g, "second_boss")) { enc(get(g, "second_boss")) } else { Value::Null },
            }}));
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_secs());
        let player = json!({
            "base_orb_slot_count": base_orbs(&character),
            "character_id": format!("CHARACTER.{character}"),
            "current_hp": rm.run_state.current_hp, "max_hp": rm.run_state.max_hp, "gold": emit_rm::gold(rm),
            "deck": deck, "relics": relics, "potions": potions,
            "extra_fields": {},
            // Player.MaxEnergy, the base the engine reads each turn (no build raises it).
            "max_energy": sts2_core::combat_loop::BASE_MAX_ENERGY,
            "max_potion_slot_count": get(&p, "max_potion_slots"),
            "net_id": 1,
            "odds": {"card_rarity_odds_value": f32(get(&p, "card_rarity_odds").as_f64().unwrap_or(0.0)),
                     "potion_reward_odds_value": f32(get(&p, "potion_reward_odds").as_f64().unwrap_or(0.0))},
            "relic_grab_bag": grab(get(&p, "relic_grab_bag")),
            "rng": {"seed": get(&p, "rng_seed"), "rngs": get(&p, "player_rngs")},
        });
        let mods = items(get(hdr, "modifiers"));
        let modifiers: Vec<Value> = mods
            .iter()
            .map(|m| {
                let m = py_str(m);
                json!({"id": if m.starts_with("MODIFIER.") { m } else { format!("MODIFIER.{m}") }})
            })
            .collect();
        let mut run = json!({
            "acts": acts, "ascension": get(hdr, "ascension"), "current_act_index": act_index,
            "events_seen": items(get(&p, "visited_event_ids")).iter()
                .map(|e| json!(format!("EVENT.{}", snake(&py_str(e))))).collect::<Vec<_>>(),
            // C# `ExtraRunFields.StartedWithNeow`: false when the run's unlock state lacks Neow's epoch.
            "extra_fields": {"started_with_neow": !rm.run_state.content_locks.neow},
            "game_mode": get(hdr, "game_mode"),
            // Modifiers outside a daily come from the custom-run screen (NCustomRunScreen: isCustomGame: true).
            "is_custom_game": !mods.is_empty() && !truthy(get(hdr, "daily")),
            "map_point_history": history, "num_reloads": 0,
            "modifiers": modifiers,
            "odds": odds, "platform_type": "none", "players": [player], "pre_finished_room": null,
            "rng": {"seed": get(hdr, "seed"), "rngs": get(&p, "run_rngs")},
            "run_time": 0, "save_time": now, "schema_version": 22,
            "shared_relic_grab_bag": grab(get(&p, "shared_relic_grab_bag")),
            "start_time": now, "visited_map_coords": coords, "win_time": 0,
        });
        // Not part of the game's save (the game skips unknown keys, `MegaCritSerializerContext`'s
        // `UnmappedMemberHandling.Skip`): the player's combat state as the last fight left it. The game keeps
        // `Player.PlayerCombatState` until the next fight resets it, and the state checksum reads its turn number,
        // energy and stars (`NetFullCombatState`), so a checksum before the next fight (an event's exit) differs
        // after a load, which has none. Cairn Playback sets it from here.
        if let Some((turn, energy, stars)) = self.combat_leftover {
            run["cairn_player_combat"] =
                json!([{"net_id": 1, "turn_number": turn, "energy": energy, "stars": stars}]);
        }
        for_build(
            &mut run,
            &py_str(get(hdr, "build_id")),
            truthy(get(hdr, "daily")),
        );
        if !engine_hist.is_empty() {
            gaps.push(format!(
                "engine history has {} more entries than the tape floors",
                engine_hist.len()
            ));
        }
        let note = json!({
            "floor": floor, "enter_row": get(enter_row, "s"), "gaps": gaps,
            "engine_counters": emit_rm::rng_counters(rm),
            "tape_counters_at_room_enter": {"run": get(enter_row, "run_rng"), "player": get(enter_row, "player_rng")},
        });
        (run, note)
    }
}

/// `save_export.apply_unlocks`: fill the player's `unlock_state` from the loading profile's `progress.save`
/// (or a run save from it). Unlocks decide which cards and relics can appear, so they must be the loading
/// profile's.
/// Shapes a v0.114 `SerializableRun` (schema 22) as the tape's build writes it, so that build's game can load it.
/// Before v0.113 (SerializableRun schema 20): no `PlayerRngType.NonCombatGeneration` (added in v0.113), and a
/// custom run is `game_mode: "custom"` without `is_custom_game` (`SerializableRunV20ToV21` makes the change the
/// other way). v0.114's renamed card ids (`SerializableRunV21ToV22`) need nothing: the engine already names a
/// v0.111 run's cards with that build's ids. Other builds are left as they are.
pub fn for_build(run: &mut Value, build: &str, daily: bool) {
    use sts2_core::GameVersion;
    let Ok(v) = build.parse::<GameVersion>() else {
        return;
    };
    if v >= GameVersion::V0_113_0 {
        return;
    }
    let Some(o) = run.as_object_mut() else { return };
    o.insert("schema_version".into(), json!(20));
    let custom = o.remove("is_custom_game").is_some_and(|c| truthy(&c));
    if daily {
        o.insert("game_mode".into(), json!("daily"));
    } else if custom {
        o.insert("game_mode".into(), json!("custom"));
    }
    if let Some(players) = o.get_mut("players").and_then(Value::as_array_mut) {
        for p in players {
            if let Some(rngs) = p.pointer_mut("/rng/rngs").and_then(Value::as_object_mut) {
                rngs.remove("non_combat_generation");
            }
        }
    }
}

pub fn apply_unlocks(save: &mut Value, unlocks_from: Option<&Value>, note: &mut Value) {
    let Some(r) = unlocks_from else {
        if let Some(g) = note.get_mut("gaps").and_then(Value::as_array_mut) {
            g.push(json!("no unlock_state (pass --unlocks-from)"));
        }
        return;
    };
    let state = if r.get("epochs").is_some() {
        // a progress.save: build it the way UnlockState(ProgressState) does
        let epochs: Vec<Value> = items(get(r, "epochs"))
            .iter()
            .filter(|e| get(e, "state").as_str() == Some("revealed"))
            .map(|e| get(e, "id").clone())
            .collect();
        let seen: Vec<Value> = items(get(r, "encounter_stats"))
            .iter()
            .map(|e| get(e, "encounter_id").clone())
            .collect();
        let runs: i64 = items(get(r, "character_stats"))
            .iter()
            .map(|c| {
                as_int(get(c, "total_wins")).unwrap_or(0)
                    + as_int(get(c, "total_losses")).unwrap_or(0)
            })
            .sum();
        json!({"unlocked_epochs": epochs, "encounters_seen": seen, "number_of_runs": runs})
    } else {
        get(
            get(r, "players").get(0).unwrap_or(&Value::Null),
            "unlock_state",
        )
        .clone()
    };
    if let Some(p) = save
        .get_mut("players")
        .and_then(|p| p.get_mut(0))
        .and_then(Value::as_object_mut)
    {
        p.insert("unlock_state".into(), state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_v0114(custom: bool) -> Value {
        json!({"game_mode": "standard", "is_custom_game": custom, "schema_version": 22,
               "players": [{"rng": {"seed": 1, "rngs": {"rewards": 3, "non_combat_generation": 2}}}]})
    }

    #[test]
    fn v0111_saves_use_schema_20() {
        let mut r = run_v0114(true);
        for_build(&mut r, "v0.111.0", false);
        assert_eq!(r["schema_version"], 20);
        assert_eq!(r["game_mode"], "custom");
        assert!(r.get("is_custom_game").is_none());
        assert_eq!(r["players"][0]["rng"]["rngs"], json!({"rewards": 3}));

        let mut r = run_v0114(false);
        for_build(&mut r, "v0.111.0", false);
        assert_eq!(r["game_mode"], "standard");
        let mut r = run_v0114(false);
        for_build(&mut r, "v0.111.0", true);
        assert_eq!(r["game_mode"], "daily");
    }

    #[test]
    fn v0114_saves_are_unchanged() {
        for build in ["v0.114.0", "not a build"] {
            let mut r = run_v0114(true);
            for_build(&mut r, build, false);
            assert_eq!(r, run_v0114(true));
        }
    }

    #[test]
    fn snake_follows_save_export() {
        assert_eq!(snake("FirePotion"), "FIRE_POTION");
        assert_eq!(snake("Tezcatara's Ember"), "TEZCATARAS_EMBER");
        assert_eq!(snake("NEOW"), "NEOW");
        assert_eq!(snake("Act2Thing"), "ACT2_THING");
        assert_eq!(lower_snake("RestSite"), "rest_site");
        // save_export.snake gave SHIP_IN_ABOTTLE, which the game doesn't know.
        assert_eq!(snake("ShipInABottle"), "SHIP_IN_A_BOTTLE");
        assert_eq!(snake("GhostInAJar"), "GHOST_IN_A_JAR");
    }

    fn card(id: sts2_core::cards::CardId) -> sts2_core::cards::Card {
        crate::driver::ensure_engine();
        sts2_core::build_card_for_version(id, false, sts2_core::GameVersion::V0_114_0)
            .unwrap_or_else(|| panic!("{id:?}"))
    }

    /// A fight's added rewards: Heist's gold, The Hunt's card rewards, Royalties' gold, then the cards thieves
    /// returned, each returned card with the floor it first joined the deck.
    #[test]
    fn fight_extra_rewards_follow_the_game() {
        use sts2_core::cards::CardId;
        use sts2_core::runstate::RoomType;
        let mut rm = sts2_core::run_manager::RunManager::new(7, sts2_core::CharacterId::Silent);
        let strike = card(CardId::StrikeSilent);
        let mut neutralize = card(CardId::Neutralize);
        neutralize.upgraded = true;
        // The deck as the fight started: Strike (floor 1), Neutralize (floor 1), Strike (floor 3); a thief took
        // the second Strike and died, so the deck has lost it and the reward returns it.
        rm.run_state.master_deck = vec![strike, neutralize];
        rm.run_state.pending_swipe_returns = vec![strike];
        rm.run_state.pending_extra_reward_gold = vec![25, 6];
        let mut combat = sts2_core::CombatState {
            heist_recovered_gold: 25,
            ..sts2_core::CombatState::default()
        };
        combat.combat_log.extra_card_rewards_this_combat = 2;
        let ex = Export {
            fight_deck_floor: vec![
                ("StrikeSilent".into(), 1),
                ("Neutralize+".into(), 1),
                ("StrikeSilent".into(), 3),
            ],
            ..Export::default()
        };
        let out = ex.fight_extra_rewards(&rm, &combat, RoomType::Elite, "SILENT", 5);
        let kinds: Vec<&str> = out
            .iter()
            .map(|r| r["reward_type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["gold", "card", "card", "gold", "special_card"]);
        assert_eq!(out[0]["gold_amount"], 25);
        assert_eq!(out[0]["was_gold_stolen_back"], true);
        assert_eq!(out[3]["gold_amount"], 6);
        assert_eq!(out[3]["was_gold_stolen_back"], false);
        assert_eq!(
            out[1],
            json!({"reward_type": "card", "card_pools": ["CARD_POOL.SILENT_CARD_POOL"], "gold_amount": 0,
                   "option_count": 3, "predetermined_model_id": "NONE.NONE", "rarity_odds": "elite_encounter",
                   "source": "encounter", "custom_description_encounter_source_id": "NONE.NONE",
                   "was_gold_stolen_back": false})
        );
        assert_eq!(
            out[4],
            json!({"reward_type": "special_card", "special_card": {"id": "CARD.STRIKE_SILENT", "floor_added_to_deck": 3},
                   "card_pools": [], "gold_amount": 0, "option_count": 0, "predetermined_model_id": "NONE.NONE",
                   "rarity_odds": "none", "source": "none",
                   "custom_description_encounter_source_id": "ENCOUNTER.THIEVING_HOPPER_WEAK",
                   "was_gold_stolen_back": false})
        );

        // Without a Heist carrier's death the room's gold is Royalties'; a returned card not found in the
        // fight's starting deck takes the fight's floor.
        let combat = sts2_core::CombatState::default();
        rm.run_state.pending_extra_reward_gold = vec![6];
        let ex = Export::default();
        let out = ex.fight_extra_rewards(&rm, &combat, RoomType::Monster, "SILENT", 5);
        assert_eq!(out[0]["was_gold_stolen_back"], false);
        assert_eq!(out[1]["special_card"]["floor_added_to_deck"], 5);
    }

    #[test]
    fn card_props_follow_the_saved_properties() {
        use sts2_core::cards::{CardId, CardType, VarKey};
        assert_eq!(card_props(&card(CardId::DefendIronclad)), None);
        let mut ga = card(CardId::GeneticAlgorithm);
        ga.base_block = 4;
        assert_eq!(
            card_props(&ga).unwrap(),
            json!({"ints": [{"name": "CurrentBlock", "value": 4}, {"name": "IncreasedBlock", "value": 3}]})
        );
        let mut scythe = card(CardId::TheScythe);
        scythe.base_damage = 16;
        assert_eq!(
            card_props(&scythe).unwrap()["ints"][1],
            json!({"name": "IncreasedDamage", "value": 3})
        );
        let mut guilty = card(CardId::Guilty);
        guilty.set_combat_var(VarKey::Generic, 2);
        assert_eq!(
            card_props(&guilty).unwrap(),
            json!({"ints": [{"name": "CombatsSeen", "value": 2}]})
        );
        let mut dowsing = card(CardId::Dowsing);
        dowsing.set_combat_var(VarKey::Generic, 1);
        assert_eq!(card_props(&dowsing).unwrap()["ints"][0]["value"], 1);
        let mut show = card(CardId::ShowOffCard);
        show.set_combat_var(VarKey::Generic, 2);
        assert_eq!(
            card_props(&show).unwrap(),
            json!({"ints": [{"name": "CurrentAim", "value": 7}, {"name": "IncreasedAim", "value": 2}]})
        );
        assert_eq!(
            card_props(&card(CardId::SpoilsMap)).unwrap()["ints"][0],
            json!({"name": "SpoilsActIndex", "value": 1})
        );
        // Power mode with the Curious rider (8): TinkerTimeType Power = 3 in the game's enum.
        let mut mad = card(CardId::MadScience);
        mad.card_type = CardType::Power;
        mad.set_combat_var(VarKey::Generic, (2 << 4) | 8);
        assert_eq!(
            card_props(&mad).unwrap(),
            json!({"ints": [{"name": "TinkerTimeType", "value": 3}, {"name": "TinkerTimeRider", "value": 8}]})
        );
        mad.set_combat_var(VarKey::Generic, 0);
        mad.card_type = CardType::Attack;
        assert_eq!(
            card_props(&mad).unwrap(),
            json!({"ints": [{"name": "TinkerTimeType", "value": 1}]})
        );
    }

    #[test]
    fn relic_props_cover_counters_latches_and_wax() {
        use sts2_core::relics::RelicId;
        let mut rs = sts2_core::runstate::RunState::new();
        rs.relics = vec![
            RelicId::BoneTea,
            RelicId::LizardTail,
            RelicId::SwordOfStone,
            RelicId::WingedBoots,
            RelicId::SeaGlass,
            RelicId::PaelsWing,
            RelicId::Vambrace,
        ];
        rs.winged_boots_off_path_used = 2;
        rs.pael_state.sacrificed_count = 3;
        rs.wax_relics.insert(RelicId::Vambrace);
        rs.melted_relics.insert(RelicId::Vambrace);
        let c = json!({"BONE_TEA": 0, "LIZARD_TAIL": 1, "SWORD_OF_STONE": 3, "VAMBRACE": 1});
        let (props, gaps) = relic_props_full(&rs, c.as_object().unwrap());
        // A spent Bone Tea saves CombatsLeft 0 (save_export.py left it out, so it loaded fresh).
        assert_eq!(
            props["RELIC.BONE_TEA"],
            json!({"ints": [{"name": "CombatsLeft", "value": 0}]})
        );
        assert_eq!(
            props["RELIC.LIZARD_TAIL"],
            json!({"bools": [{"name": "WasUsed", "value": true}]})
        );
        assert_eq!(props["RELIC.SWORD_OF_STONE"]["ints"][0]["value"], 3);
        assert_eq!(props["RELIC.WINGED_BOOTS"]["ints"][0]["value"], 2);
        assert_eq!(
            props["RELIC.PAELS_WING"],
            json!({"ints": [{"name": "RewardsSacrificed", "value": 3}]})
        );
        assert_eq!(
            props["RELIC.VAMBRACE"],
            json!({"bools": [{"name": "IsWax", "value": true}, {"name": "IsMelted", "value": true}]})
        );
        // RunState::new is an Ironclad run: Orobas stamps another character.
        let sea = &props["RELIC.SEA_GLASS"]["model_ids"][0];
        assert_eq!(sea["name"], "CharacterId");
        assert_eq!(
            sea["value"],
            format!("CHARACTER.{}", character_key(rs.sea_glass_character()))
        );
        assert_ne!(sea["value"], "CHARACTER.IRONCLAD");
        assert!(gaps.is_empty());
    }

    #[test]
    fn a_map_move_row_belongs_to_the_next_floor() {
        // Lord's Parasol's free shop is bought on the move row; its cards get the shop's floor.
        assert_eq!(row_floor(Some(41), "Action_NetMoveToMapCoordAction"), 42);
        assert_eq!(row_floor(Some(41), "Action_NetPlayCardAction"), 41);
        // Before the first room the replay reports no floor (or 0): floor 1.
        assert_eq!(row_floor(None, "Action_NetPlayCardAction"), 1);
        assert_eq!(row_floor(Some(0), "Action_NetMoveToMapCoordAction"), 2);
    }

    #[test]
    fn floor_stats_split_gold_and_hp() {
        let mut st = FloorStats::default();
        st.add(
            (50, 70, 100),
            (40, 70, 100),
            "combat",
            "Action_NetPlayCardAction",
        );
        st.add(
            (40, 70, 100),
            (40, 70, 80),
            "combat",
            "Action_NetEndPlayerTurnAction",
        );
        st.add((40, 70, 80), (40, 70, 120), "rewards", "RewardClaim");
        st.add((40, 70, 120), (40, 70, 45), "shop", "ShopBuy");
        st.add((40, 70, 45), (47, 77, 45), "event", "Choice"); // max HP +7 raises HP 7: no heal
        st.add((47, 77, 45), (60, 77, 45), "rest_site", "RestOption");
        st.add((60, 77, 45), (60, 75, 45), "event", "Choice");
        assert_eq!(
            (
                st.damage_taken,
                st.hp_healed,
                st.max_hp_gained,
                st.max_hp_lost
            ),
            (10, 13, 7, 2)
        );
        assert_eq!(
            (st.gold_gained, st.gold_spent, st.gold_stolen, st.gold_lost),
            (40, 75, 20, 0)
        );
        let v = st.to_value((json!(0), json!(0), json!(0)));
        assert_eq!(
            (&v["current_hp"], &v["max_hp"], &v["current_gold"]),
            (&json!(60), &json!(75), &json!(45))
        );
        assert!(v.get("cards_gained").is_none());
    }

    #[test]
    fn f32_rounds_to_seven_digits() {
        assert_eq!(f32(0.050_000_000_7), 0.05);
        assert_eq!(f32(0.0), 0.0);
        assert_eq!(f32(-1.0), -1.0);
        assert_eq!(f32(0.123_456_789), 0.123_456_8);
    }

    #[test]
    fn matching_blocks_follow_difflib() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        // difflib.SequenceMatcher(None, "abxcd", "abcd", autojunk=False).get_matching_blocks()[:-1]
        assert_eq!(
            matching_blocks(&s(&["a", "b", "x", "c", "d"]), &s(&["a", "b", "c", "d"])),
            vec![(0, 0, 2), (3, 2, 2)]
        );
        // two equal cards, one removed: the first copy keeps its place.
        assert_eq!(
            matching_blocks(&s(&["S", "D", "S", "C"]), &s(&["S", "D", "C"])),
            vec![(0, 0, 2), (3, 2, 1)]
        );
    }

    /// Book of Five Rings saves `CardsAdded`, a running total the game never resets (it heals when the total is a
    /// multiple of 5, v0.114.0 `Models.Relics/BookOfFiveRings.cs`). The engine used to reset its counter at 5, so a
    /// save after the fifth card wrote 0 and every state checksum after loading it differed (29DK4U7SKR7L from floor
    /// 40: `CardsAdded=5` in the game, 0 in the save).
    #[test]
    fn book_of_five_rings_saves_the_running_total() {
        use sts2_core::relics::RelicId;
        use sts2_core::run_effects::{dispatch_on_card_added_to_deck, CardAddedRunCtx};
        sts2_content::relics::dispatch::ensure_installed();
        let mut rs = sts2_core::runstate::RunState::new();
        rs.relics = vec![RelicId::BookOfFiveRings];
        let ctx = CardAddedRunCtx {
            card_id: sts2_core::cards::CardId::StrikeIronclad,
            card_type: sts2_core::cards::CardType::Attack,
            source: sts2_core::relic_effects::AddSource::Reward,
        };
        for _ in 0..7 {
            let _ = dispatch_on_card_added_to_deck(&mut rs, &ctx);
        }
        let counters: Map<String, Value> = rs
            .relic_counters
            .iter()
            .map(|(id, v)| (id.to_python_name().to_string(), json!(v)))
            .collect();
        let (props, _) = relic_props_full(&rs, &counters);
        assert_eq!(
            props["RELIC.BOOK_OF_FIVE_RINGS"],
            json!({"ints": [{"name": "CardsAdded", "value": 7}]})
        );
    }

    /// Pael's Legion's skin from the run's seed: 2Q8ER2S6B9XM (v0.114.0, run seed 6376045096788590120 as the
    /// engine hashes the seed string) had `spikes` in the game's checksum dump.
    #[test]
    fn pet_relic_skin_follows_the_run_seed() {
        use sts2_core::relics::RelicId;
        let mut rs = sts2_core::runstate::RunState::new();
        rs.rng = sts2_core::run_rng_set::RunRngSet::new_for(
            sts2_core::GameVersion::V0_114_0,
            6_376_045_096_788_590_120,
        );
        rs.relics = vec![RelicId::PaelsLegion];
        assert_eq!(relic_skin(&rs, "PAELS_LEGION"), "spikes");
        let (props, gaps) = relic_props_full(&rs, &Map::new());
        assert_eq!(
            props["RELIC.PAELS_LEGION"],
            json!({"strings": [{"name": "Skin", "value": "spikes"}]})
        );
        assert!(gaps.is_empty(), "{gaps:?}");
    }

    #[test]
    fn relic_props_reduce_and_report() {
        let c = json!({"HAPPY_FLOWER": 4, "PEN_NIB": 0, "VAMBRACE": 1, "TOY_BOX": 2});
        let (props, gaps) = relic_props(c.as_object().unwrap());
        assert_eq!(
            props["RELIC.HAPPY_FLOWER"],
            json!({"ints": [{"name": "TurnsSeen", "value": 1}]})
        );
        assert!(!props.contains_key("RELIC.PEN_NIB"));
        assert_eq!(gaps, ["relic counter not written as props: VAMBRACE=1"]);
    }
}

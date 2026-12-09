//! The dev console commands a tape records (record kind 15), applied to the engine.
//!
//! Behaviour read from the v0.114.0 decompile (`DevConsole.ConsoleCommands/*ConsoleCmd.cs`). [`apply`] either
//! makes the engine do what the game did (including nothing, when the game rejects the command) or returns why it
//! can't, and the replay then stops at the command by name.

use serde_json::{json, Value};
use sts2_wire::emit::run_manager as emit_rm;
use sts2_wire::graft;

use crate::driver::{TapeDriver, R};
use crate::py::{as_int, card_key, flat, get, snake};

/// Why a command isn't modelled, or `None` once the engine has done what the game did.
pub type Why = Option<&'static str>;

/// Commands that only do something in a fight. Outside one the game rejects them or changes combat state that is
/// thrown away, so they are skipped; inside one the driver has no way to change the live fight this way.
pub const COMBAT_ONLY: [(&str, &str); 8] = [
    ("afflict", "no call to afflict a card in the live fight"),
    ("block", "no call to give block"),
    ("damage", "no call to damage creatures"),
    ("draw", "no call to draw cards"),
    ("enchant", "no call to enchant a card in hand"),
    ("power", "no call to apply a power"),
    ("stars", "no call to give stars"),
    (
        "win",
        "debug_win_combat runs neither the enemies' death effects nor the victory relics",
    ),
];

/// Commands that stop wherever they are typed.
pub const UNSUPPORTED: [(&str, &str); 5] = [
    ("act", "no call to jump to or replace an act"),
    ("ancient", "no call to open an Ancient with a forced option"),
    (
        "event",
        "debug_enter_event adds no floor to the map history, which later content and RNG depend on",
    ),
    (
        "godmode",
        "no call to apply powers, now or at each later combat start",
    ),
    (
        "room",
        "no call to enter a room off the map that adds its floor to the map history",
    ),
];

/// Relics whose AfterObtained opens a card pick or a reward screen. `force_add_relic` resolves those itself
/// instead of asking, so the engine would not follow the player's recorded picks.
const PICK_ON_OBTAIN: &str = "ArcaneScroll Astrolabe BiiigHug CallingBell Cauldron Claws DollysMirror \
    ElectricShrymp EmptyCage GlassEye GnarledHammer HeftyTablet Kaleidoscope Kifuda LeadPaperweight LostCoffer \
    MassiveScroll NeowsBones NewLeaf Orrery PaelsGrowth PaelsTooth PandorasBox Pomander PrecariousShears \
    PreciseScissors PreservedFog PunchDagger RoyalStamp ScrollBoxes SeaGlass SmallCapsule ToyBox TriBoomerang \
    YummyCookie";

/// `PileType`, in enum order.
const PILES: [&str; 7] = ["none", "draw", "hand", "discard", "exhaust", "play", "deck"];

/// The game's `int.TryParse`.
fn integer(s: Option<&String>) -> Option<i32> {
    s.and_then(|s| s.parse().ok())
}

/// The `[pileName]` argument (default Hand); `None` if the game rejects it.
fn pile(args: &[String]) -> Option<&'static str> {
    let Some(arg) = args.get(1) else {
        return Some("hand");
    };
    match integer(Some(arg)) {
        Some(n) => PILES.get(usize::try_from(n).ok()?).copied(),
        None => PILES.into_iter().find(|p| p.eq_ignore_ascii_case(arg)),
    }
}

/// Run one run-changing command on the driver's engine.
///
/// # Errors
/// The engine refuses a call the command needs.
pub fn apply(d: &mut TapeDriver, command: &str, args: &[String]) -> R<Why> {
    apply_recorded(d, command, args, None)
}

/// [`apply`] with what the tape recorded of the game's answer (spgn-spec E14 part B): the seed the command gave an
/// encounter's RNG (a seedless `fight`'s roll), or `None` on a tape without it.
///
/// # Errors
/// The engine refuses a call the command needs.
pub fn apply_recorded(
    d: &mut TapeDriver,
    command: &str,
    args: &[String],
    seed: Option<u64>,
) -> R<Why> {
    let command = command.to_lowercase();
    let combat = d.phase() == "combat";
    if command == "travel" {
        // Only unlocks the map screen; a jump it allows is then an illegal move, reported there.
        return Ok(None);
    }
    if command == "win" && !args.is_empty() {
        return Ok((args[0] == "run").then_some("no call to win the run"));
    }
    // Outside a fight these three fail in the game (no combat state, or no hand to index).
    if !combat && matches!(command.as_str(), "energy" | "kill" | "upgrade") {
        return Ok(None);
    }
    if let Some((_, why)) = COMBAT_ONLY.iter().find(|(c, _)| *c == command) {
        return Ok(combat.then_some(*why));
    }
    if let Some((_, why)) = UNSUPPORTED.iter().find(|(c, _)| *c == command) {
        return Ok(Some(why));
    }
    let run_gold = d.rm.run_state.gold;
    let why = match command.as_str() {
        "card" => card(d, args, combat)?,
        "die" => die(d),
        "fight" => fight(d, args, seed),
        "energy" => energy(d, args),
        "gold" => gold(d, args),
        "heal" => heal(d, args, combat)?,
        "kill" => kill(d, args),
        "potion" => potion(d, args, combat),
        "relic" => relic(d, args, combat),
        "remove_card" => remove_card(d, args, combat)?,
        "upgrade" => upgrade(d, args),
        _ => Some("unknown command"),
    };
    // The fight keeps its own gold and writes it over the run's when it ends: a command that changed the run's gold
    // in a fight (`gold`, or Lucky Fysh on a deck add) changes the fight's by as much, as the game's one gold does.
    let delta = d.rm.run_state.gold - run_gold;
    if delta != 0 && d.phase() == "combat" {
        if let Some(state) = d.rm.combat.as_mut().filter(|s| !s.is_over) {
            state.gold += delta;
        }
    }
    Ok(why)
}

fn held(d: &TapeDriver, relic: &str) -> bool {
    emit_rm::relics(&d.rm)
        .iter()
        .any(|x| flat(x.split_once('.').map_or(x.as_str(), |(_, b)| b)) == relic)
}

fn gold(d: &mut TapeDriver, args: &[String]) -> Why {
    // PlayerCmd.GainGold does nothing unless the amount is above zero.
    let mut amount = i64::from(integer(args.first()).filter(|n| *n > 0)?);
    if held(d, "ECTOPLASM") {
        return None;
    }
    if held(d, "DRAGONFRUIT") {
        return Some("no call to run Dragon Fruit's max HP gain");
    }
    if held(d, "BOWLERHAT") {
        amount = amount * 5 / 4;
    }
    // The run's gold; in a fight `apply` passes the change on to the fight's.
    let total = i64::from(d.rm.run_state.gold) + amount;
    d.rm.debug_set_player(None, None, Some(i32::try_from(total).unwrap_or(i32::MAX)));
    None
}

fn heal(d: &mut TapeDriver, args: &[String], combat: bool) -> R<Why> {
    let Some(amount) = integer(args.first()).filter(|n| *n >= 0) else {
        return Ok(None);
    };
    if args.len() > 1 {
        // The index is looked up in the fight's allies.
        match integer(args.get(1)) {
            Some(index) if combat => {
                if index != 0 {
                    return Ok(Some("no call to heal another ally"));
                }
            }
            _ => return Ok(None),
        }
    }
    let (hp, max_hp) = if combat {
        if held(d, "REDSKULL") {
            return Ok(Some("no call to update Red Skull after healing in a fight"));
        }
        let state = d.combat()?;
        let player = get(&state, "player");
        let read = |k| {
            as_int(get(player, k))
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(0)
        };
        (read("hp"), read("max_hp"))
    } else {
        (d.rm.run_state.current_hp, d.rm.run_state.max_hp)
    };
    d.rm.debug_set_player(Some(hp.saturating_add(amount).min(max_hp)), None, None);
    Ok(None)
}

fn die(d: &mut TapeDriver) -> Why {
    if held(d, "LIZARDTAIL")
        || emit_rm::potions(&d.rm)
            .iter()
            .any(|p| flat(p) == "FAIRYINABOTTLE")
    {
        return Some("no call to run a death-prevention effect");
    }
    d.rm.debug_set_player(Some(0), None, None);
    d.won = true; // the run is over: like after a win, only the run-end state is compared
    None
}

fn potion(d: &mut TapeDriver, args: &[String], combat: bool) -> Why {
    let new = args.first()?.to_uppercase();
    const UNKNOWN: &str = "the engine does not know this potion";
    let Some(kind) = sts2_wire::state_dict::potion_kind_from_python_name(&new) else {
        return Some(UNKNOWN);
    };
    if combat {
        // `PotionCmd.TryToProcure` on the fight's belt, which the fight writes back to the run when it ends.
        d.rm.combat.as_mut()?.try_procure_potion(kind);
        return None;
    }
    if !d.rm.run_state.pending_potion_swaps.is_empty() {
        return Some("a potion swap is pending");
    }
    let mut belt: Vec<String> = emit_rm::potions(&d.rm).iter().map(|p| snake(p)).collect();
    let slots = usize::try_from(d.rm.run_state.max_potion_slots).unwrap_or(0);
    if held(d, "SOZU") || belt.len() >= slots {
        return None;
    }
    belt.push(new);
    graft::set_potion_state(&mut d.rm, &belt, &[])
        .err()
        .map(|_| UNKNOWN)
}

fn relic(d: &mut TapeDriver, args: &[String], combat: bool) -> Why {
    let verb = args.first()?.to_lowercase();
    let remove = verb == "remove";
    let name = if verb == "add" || remove {
        args.get(1)?
    } else {
        args.first()?
    }
    .to_uppercase();
    // The game also matches partial ids, which this does not follow.
    let Some(id) = graft::resolve_relic_id(&name, d.rm.run_state.game_version)
        .filter(|id| id.to_python_name() == name)
    else {
        return Some("not a relic's exact id (partial ids are not modelled)");
    };
    let owned = d.rm.run_state.relics.contains(&id);
    if remove {
        // No relic overrides AfterRemoved, so dropping it from the list is all the game does.
        if owned {
            d.rm.run_state.relics.retain(|r| *r != id);
            if let (Some(state), Some(kind)) = (d.rm.combat.as_mut(), id.to_relic_kind()) {
                state.relics.retain(|r| r.kind != kind);
            }
        }
        return None;
    }
    if owned {
        return Some("no call to add a second copy of a relic");
    }
    if PICK_ON_OBTAIN
        .split_whitespace()
        .any(|x| flat(x) == flat(&name))
    {
        return Some("the relic opens a pick when obtained, which the engine would answer itself");
    }
    let before = fight_overwrites(&d.rm.run_state);
    if graft::force_add_relic(&mut d.rm, &name).is_err() {
        return Some("the engine cannot add this relic");
    }
    // Takes it out of the grab bags, as RelicCmd.Obtain does.
    d.rm.run_state.remove_relic_from_grab_bags(id);
    if combat {
        return relic_in_fight(d, id, before);
    }
    None
}

/// The run's values a fight keeps its own copy of and does not take from the run while it lasts (HP and max HP,
/// written back when it ends; the potions, likewise; the deck, whose fight copy was dealt at its start). An obtain
/// effect on them in a fight would be lost or never reach the fight. Gold is passed on by [`apply`].
fn fight_overwrites(rs: &sts2_core::runstate::RunState) -> (i32, i32, usize, usize) {
    (
        rs.current_hp,
        rs.max_hp,
        rs.master_deck.len(),
        rs.potions.len(),
    )
}

/// The fight's side of `RelicCmd.Obtain` in a fight, once the run holds the relic: a combat relic row like the ones
/// the fight was built with, so its hooks act from now on (the ones already past this fight, like its start, do not).
fn relic_in_fight(
    d: &mut TapeDriver,
    id: sts2_core::RelicId,
    before: (i32, i32, usize, usize),
) -> Why {
    let rs = &d.rm.run_state;
    if fight_overwrites(rs) != before {
        return Some(
            "the relic's obtain effect changes the run in a fight, which the fight would overwrite",
        );
    }
    // A relic with no combat side (`to_relic_kind` is None) is in the run only, as when a fight is built: done.
    let kind = id.to_relic_kind()?;
    let counter = rs
        .relic_counters
        .get(&id)
        .copied()
        .unwrap_or_else(|| kind.initial_counter());
    // Row ids are the run's relic positions, from 1 (`run_bridge`); the new relic is the run's last.
    let row = std::num::NonZeroU32::new(u32::try_from(rs.relics.len()).unwrap_or(u32::MAX))?;
    let state = d.rm.combat.as_mut()?;
    let mut relic = sts2_core::Relic::new(row, kind);
    relic.counter = counter;
    state.relics.push(relic);
    None
}

fn card(d: &mut TapeDriver, args: &[String], combat: bool) -> R<Why> {
    if args.is_empty() {
        return Ok(None);
    }
    if !known_card(d, &args[0]) {
        return Ok(None);
    }
    let name = args[0].to_uppercase();
    match pile(args) {
        None | Some("none") => return Ok(None),
        Some("deck") => {}
        // Outside a fight the game throws on the missing hand, or adds to a combat pile that is thrown away.
        Some(p) => {
            return Ok(if combat {
                card_in_fight(d, &name, p)
            } else {
                None
            })
        }
    }
    // The card-grant screen adds through the engine's normal deck add, so eggs, Lucky Fysh and the like act.
    for suffix in CARD_SUFFIXES {
        let spec: Value = json!([format!("{name}{suffix}")]);
        if graft::queue_card_grant(&mut d.rm, &spec, 1, 1).is_err() {
            continue;
        }
        let grant = json!({"action": "grant_deck_card", "idx": 0});
        if d.actions() != [grant.clone()] {
            return Ok(Some("the engine did not offer the added card"));
        }
        d.rm_take_action(&grant)?;
        return Ok(None);
    }
    Ok(Some("the engine does not know this card"))
}

/// The engine ids to try for the game's card `Id.Entry`.
const CARD_SUFFIXES: [&str; 3] = ["", "_STATUS", "_CARD"];

/// `card <id> <pile>` for a pile of the live fight: `CombatState.CreateCard`, then a plain `CardPileCmd.Add` to the
/// bottom of the pile.
fn card_in_fight(d: &mut TapeDriver, name: &str, pile: &str) -> Why {
    use sts2_core::card_effects::{add_new_card_to_pile, PileKind};
    let kind = match pile {
        "hand" => PileKind::Hand,
        "discard" => PileKind::Discard,
        "exhaust" => PileKind::Exhaust,
        "draw" => return Some("no call to add a card to the bottom of the draw pile"),
        _ => return Some("no call to add a card to the play pile"),
    };
    let version = d.rm.run_state.game_version;
    let built = CARD_SUFFIXES.iter().find_map(|suffix| {
        let spec = graft::card_spec(&json!(format!("{name}{suffix}"))).ok()?;
        graft::build_card(&spec, version).ok()
    });
    let Some(card) = built else {
        return Some("the engine does not know this card");
    };
    let Some(state) = d.rm.combat.as_mut() else {
        return Some("no live fight to add the card to");
    };
    // The game refuses the command when the hand is already full.
    if kind == PileKind::Hand && state.player.hand.len() >= sts2_core::cards::HAND_LIMIT {
        return None;
    }
    add_new_card_to_pile(state, card, kind);
    None
}

fn remove_card(d: &mut TapeDriver, args: &[String], combat: bool) -> R<Why> {
    if args.is_empty() {
        return Ok(None);
    }
    if !known_card(d, &args[0]) {
        return Ok(None);
    }
    match pile(args) {
        Some("deck") => {}
        Some("hand") => {
            return Ok(if combat {
                remove_from_hand(d, &args[0])
            } else {
                None
            })
        }
        _ => return Ok(None),
    }
    let wanted = flat(&card_key(&args[0].to_uppercase()).0);
    let same = |c: &str| flat(&card_key(c).0) == wanted;
    let in_deck = emit_rm::master_deck(&d.rm)
        .iter()
        .filter(|c| same(c))
        .count();
    if in_deck == 0 {
        return Ok(None);
    }
    // The game removes the first copy in deck order; the removal screen lists the removable cards in that order.
    d.rm.debug_queue_deck_removals(1);
    let options = emit_rm::card_removal_options(&d.rm);
    let first = options.iter().position(|(name, _)| same(name));
    match first {
        Some(idx) if options.iter().filter(|(name, _)| same(name)).count() == in_deck => {
            d.rm_take_action(&json!({"action": "remove_deck_card", "idx": idx}))?;
            Ok(None)
        }
        _ => Ok(Some(
            "the engine's removal screen does not offer every copy of this card",
        )),
    }
}

/// Whether the game's `ModelDb.AllCards` lookup finds `name`; when it does not, `card` and `remove_card` do nothing.
///
/// The game wants the exact `Id.Entry` (`THE_HUNT`, never `THE_HUNT+`), and the engine's id lookups are looser, so
/// anything but upper snake case is not found. A name the engine has no card for is not found either: the engine's
/// card table holds every v0.114.0 card class but the `DeprecatedCard` placeholder (checked against the decompile on
/// 2026-12-08), so the game has no such card (`card GRAND` in the played tape L865GRZWSP5A).
fn known_card(d: &TapeDriver, name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && card_id(d, name).is_some()
}

/// The engine's card id for the game's `Id.Entry`.
fn card_id(d: &TapeDriver, name: &str) -> Option<sts2_core::cards::CardId> {
    let name = name.to_uppercase();
    let version = d.rm.run_state.game_version;
    CARD_SUFFIXES
        .iter()
        .find_map(|suffix| graft::resolve_card_id(&format!("{name}{suffix}"), version))
}

/// `remove_card <id>` (pile Hand) in a fight: `CardPileCmd.RemoveFromCombat` on the first hand card with that id.
fn remove_from_hand(d: &mut TapeDriver, name: &str) -> Why {
    let Some(id) = card_id(d, name) else {
        return Some("the engine does not know this card");
    };
    let Some(state) = d.rm.combat.as_mut() else {
        return Some("no live fight to remove the card from");
    };
    let first =
        state.player.hand.iter().copied().find(|uid| {
            sts2_core::card_by_uid(&state.cards, *uid).is_some_and(|c| c.card_id == id)
        });
    if let Some(uid) = first {
        sts2_core::card_effects::remove_card_from_any_pile(state, uid);
    }
    None
}

/// `energy <n>` in a fight: `PlayerCmd.GainEnergy`.
fn energy(d: &mut TapeDriver, args: &[String]) -> Why {
    let amount = integer(args.first()).filter(|n| *n >= 0)?;
    let state = d.rm.combat.as_mut()?;
    state.gain_energy(amount);
    None
}

/// `upgrade [hand index]` in a fight: `CardCmd.Upgrade` on that hand card (index 0 by default).
fn upgrade(d: &mut TapeDriver, args: &[String]) -> Why {
    let index = match args.first() {
        None => 0,
        Some(_) => integer(args.first())?,
    };
    let state = d.rm.combat.as_mut()?;
    let uid = *state.player.hand.get(usize::try_from(index).ok()?)?;
    // The game refuses a card already at its max level; the engine's upgrade then does nothing either.
    sts2_core::card_effects::upgrade_card_uid(state, uid);
    None
}

/// `kill [index|all]` in a fight: `CreatureCmd.Kill` on the enemies (the first by default), then the win check.
fn kill(d: &mut TapeDriver, args: &[String]) -> Why {
    let state = d.rm.combat.as_mut()?;
    // C# `CombatState.Enemies`: a monster that died is removed from it, so the alive enemies in roster order.
    let enemies: Vec<_> = state
        .enemy_uids
        .iter()
        .copied()
        .filter(|uid| {
            state
                .creatures
                .iter()
                .any(|c| c.id == uid.0 && c.current_hp > 0)
        })
        .collect();
    let targets = match args.first().map(String::as_str) {
        None => match enemies.first() {
            Some(uid) => vec![*uid],
            None => return Some("no enemy left to kill (the game throws)"),
        },
        Some("all") => enemies,
        // An index out of range: the game refuses, nothing to do.
        Some(arg) => vec![*arg.parse::<usize>().ok().and_then(|i| enemies.get(i))?],
    };
    for uid in targets {
        sts2_core::hooks::kill_enemy(state, uid);
    }
    let _ = d.rm.debug_settle_combat();
    None
}

/// `fight <id> [seed]` (`FightConsoleCmd`, v0.114.0): leave the room for a fight with encounter `id` on a new floor
/// off the map (`RunManager.EnterRoomDebug`). The encounter's RNG is `new Rng(seed)`: the seed argument, else the one
/// the tape recorded (E14 part B), else, for an encounter whose monsters do not draw from that RNG, any seed (it then picks
/// only the background).
fn fight(d: &mut TapeDriver, args: &[String], recorded: Option<u64>) -> Why {
    use sts2_content::run_callbacks::{
        build_console_fight, encounter_room_type, ENCOUNTERS_USING_THEIR_RNG,
    };
    // The game's argument checks: an id and at most a seed, which must parse as a `ulong`.
    let id = args.first().filter(|_| args.len() <= 2)?;
    let given = match args.get(1) {
        Some(s) => Some(s.parse::<u64>().ok()?),
        None => None,
    };
    let Some(room_type) = encounter_room_type(id) else {
        return Some("an encounter the engine does not know (or the game's \"not found\")");
    };
    let seed = match given.or(recorded) {
        Some(seed) => seed,
        None if ENCOUNTERS_USING_THEIR_RNG
            .iter()
            .any(|e| e.eq_ignore_ascii_case(id)) =>
        {
            return Some(
                "a seedless fight in an encounter whose monsters depend on its random seed, which this tape does not record",
            );
        }
        None => 0,
    };
    if let Err(why) = d.rm.console_enter_room(room_type) {
        return Some(why);
    }
    let Some(combat) = build_console_fight(&mut d.rm.run_state, id, seed) else {
        return Some("an encounter the engine cannot build");
    };
    let _ = d.rm.console_start_combat(combat);
    None
}

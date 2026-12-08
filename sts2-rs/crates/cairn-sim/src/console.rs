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
pub const COMBAT_ONLY: [(&str, &str); 11] = [
    ("afflict", "no call to afflict a card in the live fight"),
    ("block", "no call to give block"),
    ("damage", "no call to damage creatures"),
    ("draw", "no call to draw cards"),
    ("enchant", "no call to enchant a card in hand"),
    ("energy", "no call to give energy"),
    ("kill", "no call to kill creatures with their death effects"),
    ("power", "no call to apply a power"),
    ("stars", "no call to give stars"),
    ("upgrade", "no call to upgrade a card in hand"),
    (
        "win",
        "debug_win_combat runs neither the enemies' death effects nor the victory relics",
    ),
];

/// Commands that stop wherever they are typed.
pub const UNSUPPORTED: [(&str, &str); 6] = [
    ("act", "no call to jump to or replace an act"),
    ("ancient", "no call to open an Ancient with a forced option"),
    ("event", "debug_enter_event adds no floor to the map history, which later content and RNG depend on"),
    ("fight", "no call to start an encounter with a given RNG seed (without a seed the game's fight is random)"),
    ("godmode", "no call to apply powers, now or at each later combat start"),
    ("room", "no call to enter a room off the map that adds its floor to the map history"),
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
    let command = command.to_lowercase();
    let combat = d.phase() == "combat";
    if command == "travel" {
        // Only unlocks the map screen; a jump it allows is then an illegal move, reported there.
        return Ok(None);
    }
    if command == "win" && !args.is_empty() {
        return Ok((args[0] == "run").then_some("no call to win the run"));
    }
    if let Some((_, why)) = COMBAT_ONLY.iter().find(|(c, _)| *c == command) {
        return Ok(combat.then_some(*why));
    }
    if let Some((_, why)) = UNSUPPORTED.iter().find(|(c, _)| *c == command) {
        return Ok(Some(why));
    }
    Ok(match command.as_str() {
        "card" => card(d, args, combat)?,
        "die" => die(d),
        "gold" => gold(d, args, combat),
        "heal" => heal(d, args, combat)?,
        "potion" => potion(d, args, combat),
        "relic" => relic(d, args, combat),
        "remove_card" => remove_card(d, args, combat)?,
        _ => Some("unknown command"),
    })
}

fn held(d: &TapeDriver, relic: &str) -> bool {
    emit_rm::relics(&d.rm)
        .iter()
        .any(|x| flat(x.split_once('.').map_or(x.as_str(), |(_, b)| b)) == relic)
}

fn gold(d: &mut TapeDriver, args: &[String], combat: bool) -> Why {
    // PlayerCmd.GainGold does nothing unless the amount is above zero.
    let mut amount = i64::from(integer(args.first()).filter(|n| *n > 0)?);
    if combat {
        return Some("the live fight keeps its own gold, which replaces the run's at combat end");
    }
    if held(d, "ECTOPLASM") {
        return None;
    }
    if held(d, "DRAGONFRUIT") {
        return Some("no call to run Dragon Fruit's max HP gain");
    }
    if held(d, "BOWLERHAT") {
        amount = amount * 5 / 4;
    }
    let total = i64::from(emit_rm::gold(&d.rm)) + amount;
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
    if combat {
        return Some("no call to add a potion to the live fight's belt");
    }
    if !d.rm.run_state.pending_potion_swaps.is_empty() {
        return Some("a potion swap is pending");
    }
    const UNKNOWN: &str = "the engine does not know this potion";
    if sts2_wire::state_dict::potion_kind_from_python_name(&new).is_none() {
        return Some(UNKNOWN);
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
    if combat {
        return Some("no call to change the live fight's relics");
    }
    let owned = d.rm.run_state.relics.contains(&id);
    if remove {
        // No relic overrides AfterRemoved, so dropping it from the list is all the game does.
        if owned {
            d.rm.run_state.relics.retain(|r| *r != id);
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
    if graft::force_add_relic(&mut d.rm, &name).is_err() {
        return Some("the engine cannot add this relic");
    }
    // Takes it out of the grab bags, as RelicCmd.Obtain does.
    d.rm.run_state.remove_relic_from_grab_bags(id);
    None
}

fn card(d: &mut TapeDriver, args: &[String], combat: bool) -> R<Why> {
    if args.is_empty() {
        return Ok(None);
    }
    let name = args[0].to_uppercase();
    // The game looks the card up by its exact `Id.Entry` (`THE_HUNT`, never `THE_HUNT+`) and adds nothing if
    // none matches; the engine's id lookup is looser.
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Ok(None);
    }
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
    match pile(args) {
        Some("deck") => {}
        Some("hand") => return Ok(combat.then_some("no call to remove a card from the live fight")),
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

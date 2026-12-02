using System.Reflection;
using MegaCrit.Sts2.Core.Combat;
using MegaCrit.Sts2.Core.Entities.Creatures;
using MegaCrit.Sts2.Core.Entities.Merchant;
using MegaCrit.Sts2.Core.Models;
using MegaCrit.Sts2.Core.Rooms;
using MegaCrit.Sts2.Core.MonsterMoves.MonsterMoveStateMachine;

namespace Sts2Headless;

/// <summary>
/// Experiment-only probe (docs/experiments/2026-11-30-sv-spire-bench): the
/// hidden values SuperVakuu's real-game mod reads (oracle/LiveHints) that the
/// referee view withholds, so a full-information arm can feed them to the
/// agent. Refused in referee mode (Program.HandleCommand).
/// </summary>
public partial class RunSimulator
{
    private const BindingFlags AnyInstance = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

    public Dictionary<string, object?> TruthProbe() =>
        _gameThread.Submit(() =>
        {
            if (_runState == null) return Error("No run in progress");
            var player = _runState.Players[0];
            var odds = _runState.Odds.UnknownMapPoint;
            var d = new Dictionary<string, object?>
            {
                ["type"] = "truth",
                ["odds"] = new Dictionary<string, object?>
                {
                    ["unknown_monster_odds"] = odds.MonsterOdds,
                    ["unknown_elite_odds"] = odds.EliteOdds,
                    ["unknown_treasure_odds"] = odds.TreasureOdds,
                    ["unknown_shop_odds"] = odds.ShopOdds,
                    ["card_rarity_offset"] = player.PlayerOdds.CardRarity.CurrentValue,
                    ["potion_reward_odds"] = player.PlayerOdds.PotionReward.CurrentValue,
                },
            };
            try
            {
                MerchantInventory? inv = OpenFakeMerchant()?.Inventory;
                if (inv == null && _runState.CurrentRoom is MerchantRoom room) inv = GameApi.LocalInventory(room);
                if (inv != null)
                {
                    var costField = typeof(MerchantEntry).GetField("_cost", AnyInstance);
                    d["shop"] = inv.AllEntries.Select(e => new Dictionary<string, object?>
                    {
                        ["kind"] = e.GetType().Name,
                        ["stocked"] = e.IsStocked,
                        ["base_cost"] = costField?.GetValue(e),
                        ["price"] = e.IsStocked ? e.Cost : null,
                    }).ToList();
                }
            }
            catch (Exception ex) { d["shop_error"] = ex.Message; }
            try
            {
                // Relic state as SV's SavedRelic reads it: every [SavedProperty]
                // (by its C# name) plus the scalar fields, and the shown counter.
                d["relics"] = player.Relics.Select(r => new Dictionary<string, object?>
                {
                    ["id"] = r.Id.Entry,
                    ["display"] = r.DisplayAmount,
                    ["saved"] = ProbeSaved(r),
                    ["fields"] = ProbeScalars(r, typeof(RelicModel)),
                }).ToList();
            }
            catch (Exception ex) { d["relics_error"] = ex.Message; }
            try
            {
                var cs = CombatManager.Instance.DebugOnlyGetState();
                if (cs != null && CombatManager.Instance.IsInProgress)
                {
                    var creatures = new List<Creature>();
                    creatures.AddRange(cs.Allies.Where(c => c != null));
                    creatures.AddRange(cs.Enemies.Where(c => c != null));
                    d["creatures"] = creatures.Select(c => ProbeCreature(c, creatures)).ToList();
                }
            }
            catch (Exception ex) { d["combat_error"] = ex.Message; }
            return d;
        });

    private static object? ProbeRead(object owner, string name)
    {
        for (var t = owner.GetType(); t != null; t = t.BaseType)
        {
            var p = t.GetProperty(name, AnyInstance | BindingFlags.DeclaredOnly);
            if (p != null && p.GetIndexParameters().Length == 0) return p.GetValue(owner);
            var f = t.GetField(name, AnyInstance | BindingFlags.DeclaredOnly);
            if (f != null) return f.GetValue(owner);
        }
        return null;
    }

    /// <summary>Every [SavedProperty] scalar property of the object, by name.</summary>
    private static Dictionary<string, object?> ProbeSaved(object owner)
    {
        var d = new Dictionary<string, object?>();
        for (var t = owner.GetType(); t != null && t != typeof(object); t = t.BaseType)
        {
            foreach (var p in t.GetProperties(AnyInstance | BindingFlags.DeclaredOnly))
            {
                if (p.GetIndexParameters().Length != 0) continue;
                if (!p.GetCustomAttributes(true).Any(a => a.GetType().Name == "SavedPropertyAttribute")) continue;
                var v = p.GetValue(owner);
                d.TryAdd(p.Name, v is int or bool or decimal or long ? Convert.ToDouble(v) : v?.ToString());
            }
        }
        return d;
    }

    /// <summary>Every int / bool / decimal field of the object's own classes (not the model base).</summary>
    private static Dictionary<string, object?> ProbeScalars(object? owner, Type stopAt)
    {
        var d = new Dictionary<string, object?>();
        if (owner == null) return d;
        for (var t = owner.GetType(); t != null && t != stopAt && t != typeof(object); t = t.BaseType)
        {
            foreach (var f in t.GetFields(AnyInstance | BindingFlags.DeclaredOnly))
            {
                if (f.FieldType == typeof(int) || f.FieldType == typeof(bool) || f.FieldType == typeof(decimal))
                {
                    var name = f.Name.StartsWith('<') ? f.Name[1..f.Name.IndexOf('>')] : f.Name;
                    d.TryAdd(name, Convert.ToDouble(f.GetValue(owner)));
                }
            }
        }
        return d;
    }

    private static Dictionary<string, object?> ProbeCreature(Creature c, List<Creature> creatures)
    {
        var d = new Dictionary<string, object?>
        {
            ["name"] = c.Monster?.Id.Entry ?? c.Player?.Character?.Id.Entry,
            ["is_enemy"] = c.IsEnemy,
            ["hp"] = c.CurrentHp,
            ["max_hp"] = c.MaxHp,
            ["block"] = c.Block,
            ["slot"] = c.SlotName,
            ["powers"] = c.Powers.Select(p => new Dictionary<string, object?>
            {
                ["id"] = p.Id.Entry,
                ["amount"] = p.Amount,
                ["fields"] = ProbeScalars(p, typeof(PowerModel)),
                ["data"] = ProbeScalars(ProbeRead(p, "_internalData"), typeof(object)),
                ["applier"] = p.Applier == null ? null : creatures.IndexOf(p.Applier),
            }).ToList(),
        };
        var m = c.IsEnemy ? c.Monster : null;
        if (m != null)
        {
            var machine = m.MoveStateMachine;
            object? current = machine == null ? null : ProbeRead(machine, "_currentState");
            d["monster"] = new Dictionary<string, object?>
            {
                ["next_move"] = m.NextMove?.Id,
                ["history"] = machine?.StateLog.Select(s => s.Id).ToList(),
                ["performed_first_move"] = machine == null ? null : ProbeRead(machine, "_performedFirstMove"),
                ["performed"] = current != null && ProbeRead(current, "_performedAtLeastOnce") is true,
                ["follow_up"] = current == null ? null
                    : ProbeRead(current, "FollowUpState") is MoveState followUp ? followUp.Id
                    : m.NextMove?.Id == "STUNNED" ? ProbeRead(current, "FollowUpStateId") as string : null,
                ["fields"] = ProbeScalars(m, typeof(MonsterModel)),
                ["last_spawned"] = (ProbeRead(m, "_lastSpawned") as MonsterModel)?.Id.Entry,
            };
        }
        return d;
    }
}

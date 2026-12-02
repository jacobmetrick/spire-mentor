using System.Text.Json;
using MegaCrit.Sts2.Core.Map;
using MegaCrit.Sts2.Core.Models;
using MegaCrit.Sts2.Core.Rooms;
using MegaCrit.Sts2.Core.Runs;

namespace Sts2Headless;

/// <summary>
/// Experiment-only switches (docs/experiments/2026-11-30-sv-spire-bench). Never
/// set them for scored episodes.
/// <list type="bullet">
/// <item><c>STS2_REFEREE_VANILLA=1</c>: a referee host plays the game's own RNG
/// (seeded by the seed string) instead of the keyed one; the key is ignored.</item>
/// <item><c>STS2_TRANSPLANT=&lt;jsonl&gt;</c>: rows <c>{"seed", "act", "player"}</c>.
/// A run whose seed has a row jumps to that act's start (its Ancient) right
/// after <c>start_run</c>, and the player becomes <c>player</c> (the
/// <c>set_player</c> fields plus <c>potion_slots</c>).</item>
/// <item><c>STS2_RAW_SEED=1</c>: <c>start_run</c> uses the seed string as given,
/// without <c>SeedHelper.CanonicalizeSeed</c> (which maps 'O' to '0' and 'I' to
/// '1'). SV's packaged-game oracle traces were recorded with raw seeds such as
/// <c>RUNORACLE0003</c>; replaying them needs the same string.</item>
/// </list>
/// </summary>
internal static class ExperimentHooks
{
    public static readonly bool Vanilla = Environment.GetEnvironmentVariable("STS2_REFEREE_VANILLA") == "1";

    public static readonly bool RawSeed = Environment.GetEnvironmentVariable("STS2_RAW_SEED") == "1";

    private static readonly Dictionary<string, (int act, Dictionary<string, JsonElement> player)> Rows = Load();

    public static bool HasTransplants => Rows.Count > 0;

    public static (int act, Dictionary<string, JsonElement> player)? TransplantFor(string seed) =>
        Rows.TryGetValue(seed, out var row) ? row : null;

    private static Dictionary<string, (int, Dictionary<string, JsonElement>)> Load()
    {
        var rows = new Dictionary<string, (int, Dictionary<string, JsonElement>)>();
        var path = Environment.GetEnvironmentVariable("STS2_TRANSPLANT");
        if (string.IsNullOrEmpty(path)) return rows;
        foreach (var line in File.ReadAllLines(path))
        {
            if (string.IsNullOrWhiteSpace(line)) continue;
            var doc = JsonDocument.Parse(line).RootElement;
            var player = new Dictionary<string, JsonElement>();
            foreach (var prop in doc.GetProperty("player").EnumerateObject())
                player[prop.Name] = prop.Value.Clone();
            rows[doc.GetProperty("seed").GetString()!] = (doc.GetProperty("act").GetInt32(), player);
        }
        return rows;
    }
}

public partial class RunSimulator
{
    /// <summary>Jump to act <paramref name="act"/> (1-based) and set the player (ExperimentHooks).</summary>
    internal Dictionary<string, object?> Transplant(int act, Dictionary<string, JsonElement> player) =>
        _gameThread.Submit(() => TransplantImpl(act, player));

    private Dictionary<string, object?> TransplantImpl(int act, Dictionary<string, JsonElement> args)
    {
        try
        {
            if (_runState == null) return Error("No run in progress");
            while (_runState.CurrentActIndex < act - 1)
            {
                RunManager.Instance.EnterNextAct().GetAwaiter().GetResult();
                _syncCtx.Pump();
                WaitForActionExecutor();
            }
            var p = _runState.Players[0];
            if (args.TryGetValue("potion_slots", out var ps))
            {
                var slots = GetBackingList<PotionModel?>(p, "_potionSlots") as System.Collections.IList
                         ?? GetBackingList<PotionModel>(p, "_potionSlots");
                if (slots != null)
                {
                    while (slots.Count < ps.GetInt32()) slots.Add(null);
                    while (slots.Count > ps.GetInt32()) slots.RemoveAt(slots.Count - 1);
                }
            }
            var set = SetPlayerImpl(args);
            if (set.TryGetValue("type", out var t) && t as string == "error") return set;
            var map = _runState.Map;
            if (map?.StartingMapPoint != null
                && map.StartingMapPoint.PointType == MapPointType.Ancient
                && _runState.CurrentRoom is MapRoom)
            {
                RunManager.Instance.EnterMapCoord(map.StartingMapPoint.coord).GetAwaiter().GetResult();
                _syncCtx.Pump();
                WaitForActionExecutor();
            }
            return DetectDecisionPoint();
        }
        catch (Exception ex) { return ErrorWithTrace("Transplant failed", ex); }
    }
}

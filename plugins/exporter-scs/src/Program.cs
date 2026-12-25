using System.Text.Json;
using System.Text.Json.Serialization;

namespace WorldForge.ExporterScs;

public sealed record PluginEvent(
    [property: JsonPropertyName("status")] string Status,
    [property: JsonPropertyName("message")] string Message,
    [property: JsonPropertyName("data")] object? Data = null);

public static class Program
{
    public static async Task<int> Main(string[] args)
    {
        try
        {
            if (args.Length == 0)
            {
                Emit(new PluginEvent("error", "missing subcommand: expected probe, export, or verify"));
                return 1;
            }

            var subcmd = args[0].ToLowerInvariant();
            switch (subcmd)
            {
                case "probe":
                {
                    var gameDir = GetArg(args, "--game-dir");
                    var gameTarget = GameProbe.NormalizeGameTarget(GetArg(args, "--game"));
                    var result = GameProbe.Probe(gameDir, gameTarget);
                    Emit(new PluginEvent(
                        result.Found ? "ok" : "warn",
                        result.Found
                            ? $"Detected {result.GameName} with {result.Dlcs.Count} DLCs"
                            : $"{result.GameName} installation not found on this PC",
                        result));
                    return 0;
                }
                case "inspect-assets":
                {
                    var gameDir = GetArg(args, "--game-dir");
                    var gameTarget = GameProbe.NormalizeGameTarget(GetArg(args, "--game"));
                    var info = AssetCatalog.Inspect(gameDir, "owned", gameTarget);
                    Emit(new PluginEvent("ok", $"Found {info.SampleRoadLooks.Count} road looks, {info.SampleModels.Count} models ({gameTarget.ToUpperInvariant()})", info));
                    return 0;
                }
                case "export":
                {
                    var irRoot = GetArg(args, "--ir") ?? throw new ArgumentException("missing --ir");
                    var outDir = GetArg(args, "--out") ?? throw new ArgumentException("missing --out");
                    var modName = GetArg(args, "--name") ?? "worldforge_region";
                    var dlcMode = GetArg(args, "--dlc-mode") ?? "base";
                    var perfTier = GetArg(args, "--perf") ?? "balanced";
                    var gameTarget = GameProbe.NormalizeGameTarget(GetArg(args, "--game"));
                    var gameDir = GetArg(args, "--game-dir");
                    var allowSynthetic = args.Contains("--allow-synthetic-catalog");
                    var buildingBudgetArg = GetArg(args, "--building-budget");
                    int? buildingBudget = int.TryParse(buildingBudgetArg, out var parsedBudget) && parsedBudget > 0
                        ? parsedBudget
                        : null;

                    var irData = await IrReader.ReadAllAsync(irRoot);
                    var exportResult = ScsMapBuilder.Export(
                        irData, outDir, modName, dlcMode, perfTier, gameTarget,
                        gameDir: gameDir,
                        requireInstalledGame: !allowSynthetic,
                        buildingBudgetPerTile: buildingBudget);
                    Emit(new PluginEvent("ok", $"Exported {exportResult.ScsArchivePath} ({gameTarget.ToUpperInvariant()})", exportResult));
                    return 0;
                }
                case "verify":
                {
                    var outDir = GetArg(args, "--out") ?? throw new ArgumentException("missing --out");
                    var modName = GetArg(args, "--name") ?? "worldforge_region";
                    var gameTarget = GameProbe.NormalizeGameTarget(GetArg(args, "--game"));
                    var verifyResult = ModVerifier.Verify(outDir, modName, gameTarget);
                    Emit(new PluginEvent(
                        verifyResult.Valid ? "ok" : "error",
                        verifyResult.Message,
                        verifyResult));
                    return verifyResult.Valid ? 0 : 1;
                }
                case "verify-log":
                {
                    var logPath = GetArg(args, "--log") ?? throw new ArgumentException("missing --log");
                    var outDir = GetArg(args, "--out") ?? throw new ArgumentException("missing --out");
                    var modName = GetArg(args, "--name") ?? "worldforge_region";
                    var gameTarget = GameProbe.NormalizeGameTarget(GetArg(args, "--game"));
                    var driveOk = args.Contains("--drive-delivery-verified");
                    var saveOk = args.Contains("--save-reload-verified");
                    var verifyResult = ModVerifier.VerifyGameLog(logPath, outDir, modName, gameTarget, driveOk, saveOk);
                    Emit(new PluginEvent(
                        verifyResult.Valid ? "ok" : "error",
                        verifyResult.Message,
                        verifyResult));
                    return verifyResult.Valid ? 0 : 1;
                }
                default:
                    Emit(new PluginEvent("error", $"unknown subcommand: {subcmd}"));
                    return 1;
            }
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine(ex.ToString());
            Emit(new PluginEvent("error", ex.Message));
            return 1;
        }
    }

    private static string? GetArg(string[] args, string flag)
    {
        for (var i = 0; i < args.Length - 1; i++)
        {
            if (args[i] == flag)
            {
                return args[i + 1];
            }
        }
        return null;
    }

    private static void Emit(PluginEvent ev)
    {
        Console.WriteLine(JsonSerializer.Serialize(ev));
    }
}

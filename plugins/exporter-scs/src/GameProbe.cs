using TruckLib.HashFs;

namespace WorldForge.ExporterScs;

public sealed record GameProbeResult(
    bool Found,
    string GameName,
    string GameTarget,
    string? InstallPath,
    int BaseArchiveCount,
    List<string> Dlcs,
    bool HashFsReadable);

public static class GameProbe
{
    private static readonly string[] Ets2Paths =
    [
        @"C:\Program Files (x86)\Steam\steamapps\common\Euro Truck Simulator 2",
        @"C:\Program Files\Steam\steamapps\common\Euro Truck Simulator 2",
    ];

    private static readonly string[] AtsPaths =
    [
        @"C:\Program Files (x86)\Steam\steamapps\common\American Truck Simulator",
        @"C:\Program Files\Steam\steamapps\common\American Truck Simulator",
    ];

    public static string NormalizeGameTarget(string? preferredGame) =>
        string.Equals(preferredGame?.Trim(), "ats", StringComparison.OrdinalIgnoreCase) ? "ats" : "ets2";

    public static GameProbeResult Probe(string? explicitPath, string preferredGame = "ets2")
    {
        var target = NormalizeGameTarget(preferredGame);
        var expectedName = target == "ats" ? "American Truck Simulator" : "Euro Truck Simulator 2";

        string? detected = null;
        if (!string.IsNullOrWhiteSpace(explicitPath))
        {
            if (Directory.Exists(explicitPath))
            {
                detected = explicitPath;
            }
        }
        else
        {
            var candidates = target == "ats" ? AtsPaths : Ets2Paths;
            foreach (var candidate in candidates)
            {
                if (Directory.Exists(candidate))
                {
                    detected = candidate;
                    break;
                }
            }
        }

        if (detected is null)
        {
            return new GameProbeResult(false, expectedName, target, null, 0, [], false);
        }

        var gameName = detected.Contains("American Truck Simulator", StringComparison.OrdinalIgnoreCase)
            ? "American Truck Simulator"
            : detected.Contains("Euro Truck Simulator 2", StringComparison.OrdinalIgnoreCase)
                ? "Euro Truck Simulator 2"
                : expectedName;

        var scsFiles = Directory.GetFiles(detected, "*.scs", SearchOption.TopDirectoryOnly)
            .Select(Path.GetFileName)
            .Where(n => n is not null)
            .Cast<string>()
            .OrderBy(n => n)
            .ToList();

        var baseCount = scsFiles.Count(n =>
            n.StartsWith("base", StringComparison.OrdinalIgnoreCase) ||
            n.Equals("def.scs", StringComparison.OrdinalIgnoreCase));

        var dlcs = scsFiles
            .Where(n => n.StartsWith("dlc_", StringComparison.OrdinalIgnoreCase))
            .ToList();

        var hashFsReadable = false;
        var defPath = Path.Combine(detected, "def.scs");
        if (File.Exists(defPath))
        {
            try
            {
                using var reader = HashFsReader.Open(defPath);
                hashFsReadable = reader.EntryExists("def/world/road_look.sii") != EntryType.NotFound
                    || reader.EntryExists("def/city.sii") != EntryType.NotFound;
            }
            catch
            {
                hashFsReadable = false;
            }
        }

        return new GameProbeResult(true, gameName, target, detected, baseCount, dlcs, hashFsReadable);
    }
}

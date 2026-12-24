using TruckLib.HashFs;

namespace WorldForge.ExporterScs;

public sealed record GameProbeResult(
    bool Found,
    string GameName,
    string? InstallPath,
    int BaseArchiveCount,
    List<string> Dlcs,
    bool HashFsReadable);

public static class GameProbe
{
    private static readonly string[] DefaultPaths =
    [
        @"C:\Program Files (x86)\Steam\steamapps\common\Euro Truck Simulator 2",
        @"C:\Program Files (x86)\Steam\steamapps\common\American Truck Simulator",
    ];

    public static GameProbeResult Probe(string? explicitPath, string preferredGame = "ets2")
    {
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
            var ordered = preferredGame.Equals("ats", StringComparison.OrdinalIgnoreCase)
                ? DefaultPaths.Reverse().ToArray()
                : DefaultPaths;
            foreach (var candidate in ordered)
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
            return new GameProbeResult(false, "None", null, 0, [], false);
        }

        var gameName = detected.Contains("American Truck Simulator", StringComparison.OrdinalIgnoreCase)
            ? "American Truck Simulator"
            : "Euro Truck Simulator 2";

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

        return new GameProbeResult(true, gameName, detected, baseCount, dlcs, hashFsReadable);
    }
}

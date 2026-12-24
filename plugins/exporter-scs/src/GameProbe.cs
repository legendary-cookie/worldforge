using System.Text.RegularExpressions;
using Microsoft.Win32;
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
    private static readonly Regex VdfPathRegex = new(@"""path""\s+""([^""]+)""", RegexOptions.Compiled | RegexOptions.IgnoreCase);

    public static string NormalizeGameTarget(string? preferredGame) =>
        string.Equals(preferredGame?.Trim(), "ats", StringComparison.OrdinalIgnoreCase) ? "ats" : "ets2";

    public static List<string> ParseSteamLibraryFoldersVdf(string vdfText)
    {
        var libs = new List<string>();
        foreach (Match m in VdfPathRegex.Matches(vdfText))
        {
            var raw = m.Groups[1].Value.Replace(@"\\", @"\").Trim();
            if (!string.IsNullOrEmpty(raw) && !libs.Contains(raw, StringComparer.OrdinalIgnoreCase))
            {
                libs.Add(raw);
            }
        }
        return libs;
    }

    private static List<string> DiscoverSteamLibraries()
    {
        var roots = new List<string>();
        if (OperatingSystem.IsWindows())
        {
            try
            {
                using var key = Registry.CurrentUser.OpenSubKey(@"Software\Valve\Steam");
                var regPath = key?.GetValue("SteamPath") as string;
                if (!string.IsNullOrWhiteSpace(regPath))
                {
                    roots.Add(regPath.Replace('/', '\\'));
                }
            }
            catch
            {
                // Ignore registry access failures
            }
            roots.Add(@"C:\Program Files (x86)\Steam");
            roots.Add(@"C:\Program Files\Steam");
        }
        else
        {
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            if (!string.IsNullOrWhiteSpace(home))
            {
                roots.Add(Path.Combine(home, ".local", "share", "Steam"));
                roots.Add(Path.Combine(home, ".steam", "steam"));
                roots.Add(Path.Combine(home, "Library", "Application Support", "Steam"));
            }
        }

        var libraries = new List<string>();
        foreach (var root in roots)
        {
            if (!libraries.Contains(root, StringComparer.OrdinalIgnoreCase))
            {
                libraries.Add(root);
            }
            var vdfPath = Path.Combine(root, "steamapps", "libraryfolders.vdf");
            if (File.Exists(vdfPath))
            {
                try
                {
                    foreach (var lib in ParseSteamLibraryFoldersVdf(File.ReadAllText(vdfPath)))
                    {
                        if (!libraries.Contains(lib, StringComparer.OrdinalIgnoreCase))
                        {
                            libraries.Add(lib);
                        }
                    }
                }
                catch
                {
                    // Skip unreadable VDF
                }
            }
        }
        return libraries;
    }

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
            foreach (var lib in DiscoverSteamLibraries())
            {
                var candidate = Path.Combine(lib, "steamapps", "common", expectedName);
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
                    || reader.EntryExists("def/city.sii") != EntryType.NotFound
                    || reader.EntryExists("def/world") == EntryType.Directory;
            }
            catch
            {
                hashFsReadable = false;
            }
        }

        return new GameProbeResult(true, gameName, target, detected, baseCount, dlcs, hashFsReadable);
    }
}

using System.Text;
using System.Text.RegularExpressions;
using TruckLib.HashFs;

namespace WorldForge.ExporterScs;

public sealed record AssetCatalogInfo(
    string? RoadMotorway,
    string? RoadPrimary,
    string? BuildingModel,
    List<string> SampleRoadLooks,
    List<string> SampleModels);

public static class AssetCatalog
{
    private static readonly Regex RoadLookRegex = new(@"road_look\s*:\s*road\.([a-zA-Z0-9_]+)", RegexOptions.Compiled);
    private static readonly Regex ModelDefRegex = new(@"model_def\s*:\s*model\.([a-zA-Z0-9_]+)", RegexOptions.Compiled);

    public static AssetCatalogInfo Inspect(string? gameDir)
    {
        var probe = GameProbe.Probe(gameDir);
        if (!probe.Found || probe.InstallPath is null)
        {
            return new AssetCatalogInfo(null, null, null, [], []);
        }

        var defPath = Path.Combine(probe.InstallPath, "def.scs");
        if (!File.Exists(defPath))
        {
            return new AssetCatalogInfo(null, null, null, [], []);
        }

        var roadLooks = new List<string>();
        var models = new List<string>();

        try
        {
            using var reader = HashFsReader.Open(defPath);
            if (reader.EntryExists("def/world") == EntryType.Directory)
            {
                var dir = reader.GetDirectoryListing("def/world");
                foreach (var file in dir.Files)
                {
                    var name = Path.GetFileName(file);
                    if (name.StartsWith("road_look", StringComparison.OrdinalIgnoreCase) && name.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    {
                        var text = Encoding.UTF8.GetString(reader.Extract(file)[0]);
                        foreach (Match m in RoadLookRegex.Matches(text))
                        {
                            roadLooks.Add(m.Groups[1].Value);
                        }
                    }
                    else if (name.StartsWith("model", StringComparison.OrdinalIgnoreCase) && name.EndsWith(".sii", StringComparison.OrdinalIgnoreCase) && models.Count < 40)
                    {
                        var text = Encoding.UTF8.GetString(reader.Extract(file)[0]);
                        foreach (Match m in ModelDefRegex.Matches(text))
                        {
                            models.Add(m.Groups[1].Value);
                            if (models.Count >= 40) break;
                        }
                    }
                }
            }
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"AssetCatalog inspect warning: {ex.Message}");
        }

        var motorway = roadLooks.FirstOrDefault(r => r.Contains("hw", StringComparison.OrdinalIgnoreCase) || r.Contains("2_2", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault();
        var primary = roadLooks.FirstOrDefault(r => r.Contains("1_1", StringComparison.OrdinalIgnoreCase) || r.Contains("road1", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault();
        var building = models.FirstOrDefault();

        return new AssetCatalogInfo(
            motorway,
            primary,
            building,
            roadLooks.Take(20).ToList(),
            models.Take(20).ToList());
    }
}

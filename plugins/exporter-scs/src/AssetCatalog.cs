using System.Text;
using System.Text.RegularExpressions;
using TruckLib.HashFs;
using TruckLib.Models;
using TruckLib.Models.Ppd;

namespace WorldForge.ExporterScs;

public sealed record VerifiedModelAsset(
    string Token,
    string ModelDesc,
    string Variant,
    string Look,
    string Category);

public sealed record VerifiedPrefabAsset(
    string Token,
    string PpdPath,
    string PmdPath,
    string Variant,
    string Look,
    int NodeCount);

public sealed record AssetCatalogInfo(
    string? RoadMotorway,
    string? RoadPrimary,
    string? RoadUrban,
    string? TerrainGrass,
    string? VegetationForest,
    string? BuildingModel,
    List<VerifiedModelAsset> Buildings,
    List<string> SampleRoadLooks,
    List<string> SampleModels,
    string? TerrainMeadow = null,
    string? TerrainFarmland = null,
    string? TerrainRock = null,
    string? TerrainUrban = null,
    string? TerrainWater = null,
    string? RailingGuardrail = null,
    string? RailingBridge = null,
    string? RoadBridge = null,
    VerifiedPrefabAsset? PrefabGarage = null,
    VerifiedPrefabAsset? PrefabService = null,
    VerifiedPrefabAsset? PrefabCross4 = null,
    VerifiedPrefabAsset? PrefabRound4 = null,
    VerifiedPrefabAsset? PrefabRound3 = null,
    VerifiedPrefabAsset? PrefabCompany = null,
    VerifiedPrefabAsset? PrefabPort = null,
    Dictionary<string, byte>? CountryIds = null,
    bool IsAts = false,
    bool GameFound = false);

public static class AssetCatalog
{
    private static readonly Regex RoadLookRegex = new(@"road_look\s*:\s*road\.([a-zA-Z0-9_]+)", RegexOptions.Compiled);
    private static readonly Regex LegacyLookRegex = new(@"^look\d+$", RegexOptions.Compiled | RegexOptions.IgnoreCase);
    private static readonly Regex ModelDefBlockRegex = new(
        @"model_def\s*:\s*model\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex ModelDescRegex = new(@"model_desc\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex TerrainMatBlockRegex = new(
        @"material_def\s*:\s*terrain_mat\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex VegDataBlockRegex = new(
        @"vegetation_data\s*:\s*veg\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex NameFieldRegex = new(@"name\s*:\s*""([^""]+)""", RegexOptions.Compiled);

    private static readonly string[] ExcludedModelSegments =
    [
        "/prop", "/sign", "/fence", "/lamp", "/decal", "/cable", "/barrier",
        "/bridge", "/tunnel", "/trash", "/ruin", "/construction", "_lod", "_far",
        "_xmas", "aquapark", "tobogan", "chimney", "pipe", "shelter", "e_charger",
        "dust_collector", "chemical_processing", "grain_elevator", "logistic_add"
    ];

    public static AssetCatalogInfo MockForTarget(string preferredGame = "ets2")
    {
        var isAts = GameProbe.NormalizeGameTarget(preferredGame) == "ats";
        var mockBuildings = new List<VerifiedModelAsset>
        {
            new("bld_mock_h1", "/model/building/house_mock_01.pmd", "default", "default", "house"),
            new("bld_mock_a1", "/model/building/apart_mock_01.pmd", "default", "default", "apartment"),
            new("bld_mock_c1", "/model/building/office_mock_01.pmd", "default", "default", "commercial"),
            new("bld_mock_i1", "/model/building/factory_mock_01.pmd", "default", "default", "industrial"),
        };
        return new AssetCatalogInfo(
            "un22_2m",
            "un11_2m",
            "un11_1m",
            "share_5",
            "nm_35",
            mockBuildings[0].Token,
            mockBuildings,
            ["un22_2m", "un11_2m", "un11_1m"],
            mockBuildings.Select(b => b.Token).ToList(),
            TerrainMeadow: "share_716",
            TerrainFarmland: "share_744",
            TerrainRock: "share_16",
            TerrainUrban: "share_28",
            TerrainWater: "wtr_tran_15",
            RailingGuardrail: "3",
            RailingBridge: "13",
            RoadBridge: "un11_bridge",
            CountryIds: new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase)
            {
                ["belgium"] = 2,
                ["france"] = 4,
                ["germany"] = 5,
                ["switzerland"] = 10,
                ["california"] = 1,
            },
            IsAts: isAts,
            GameFound: false);
    }

    public static AssetCatalogInfo Inspect(string? gameDir, string dlcMode = "owned", string preferredGame = "ets2")
    {
        var target = GameProbe.NormalizeGameTarget(preferredGame);
        var probe = GameProbe.Probe(gameDir, target);
        var isAts = target == "ats";
        if (!probe.Found || probe.InstallPath is null)
        {
            return new AssetCatalogInfo(null, null, null, null, null, null, [], [], [], IsAts: isAts, GameFound: false);
        }

        var defPath = Path.Combine(probe.InstallPath, "def.scs");
        if (!File.Exists(defPath))
        {
            return new AssetCatalogInfo(null, null, null, null, null, null, [], [], [], IsAts: isAts, GameFound: false);
        }

        var roadLooks = new List<string>();
        var candidateModels = new List<(string Token, string ModelDesc)>();
        var countryIds = new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase);
        string? terrainGrass = null;
        string? vegetationForest = null;

        try
        {
            using var defReader = HashFsReader.Open(defPath);
            if (defReader.EntryExists("def/country") == EntryType.Directory)
            {
                var cDir = defReader.GetDirectoryListing("def/country");
                foreach (var cf in cDir.Files.Where(f => f.EndsWith(".sui", StringComparison.OrdinalIgnoreCase)))
                {
                    var cText = Encoding.UTF8.GetString(defReader.Extract(cf)[0]);
                    var idMatch = Regex.Match(cText, @"country_id\s*:\s*(\d+)");
                    var cName = Path.GetFileNameWithoutExtension(cf);
                    if (idMatch.Success && byte.TryParse(idMatch.Groups[1].Value, out var cid) && !string.IsNullOrWhiteSpace(cName))
                    {
                        countryIds[cName] = cid;
                    }
                }
            }
            if (defReader.EntryExists("def/world") == EntryType.Directory)
            {
                var dir = defReader.GetDirectoryListing("def/world");
                var files = dir.Files.OrderBy(f => f, StringComparer.OrdinalIgnoreCase).ToList();

                // 1. Road looks: prefer template files (never legacy look0..N)
                var templateFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("road_look.template", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("universal_roads", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in templateFiles)
                {
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in RoadLookRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && (tok.StartsWith("ibe_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("greece_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("blkw_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("rus_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("poc_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("lux_", StringComparison.OrdinalIgnoreCase)))
                        {
                            continue;
                        }
                        if (!LegacyLookRegex.IsMatch(tok) && !roadLooks.Contains(tok))
                        {
                            roadLooks.Add(tok);
                        }
                    }
                }

                // 2. Terrain grass material (prefer base_share)
                var matFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("terrain_material", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("base_share", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in matFiles)
                {
                    if (terrainGrass is not null) break;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in TerrainMatBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && (tok.StartsWith("ibe_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("greece_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("blkw_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("rus_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("poc_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("lux_", StringComparison.OrdinalIgnoreCase)))
                        {
                            continue;
                        }
                        var body = m.Groups[2].Value;
                        var nm = NameFieldRegex.Match(body).Groups[1].Value;
                        if ((nm.Contains("grass", StringComparison.OrdinalIgnoreCase) || nm.Contains("meadow", StringComparison.OrdinalIgnoreCase))
                            && !nm.Contains("DNU", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("sand", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("rock", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("snow", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainGrass = tok;
                            break;
                        }
                    }
                }

                // 3. Vegetation (prefer base_share)
                var vegFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("vegetation.", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("base_share", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in vegFiles)
                {
                    if (vegetationForest is not null) break;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in VegDataBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && (tok.StartsWith("ibe_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("greece_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("blkw_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("rus_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("poc_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("lux_", StringComparison.OrdinalIgnoreCase)))
                        {
                            continue;
                        }
                        var body = m.Groups[2].Value;
                        var nm = NameFieldRegex.Match(body).Groups[1].Value;
                        if ((nm.Contains("forest", StringComparison.OrdinalIgnoreCase)
                             || nm.Contains("leaved", StringComparison.OrdinalIgnoreCase)
                             || nm.Contains("pine", StringComparison.OrdinalIgnoreCase))
                            && !nm.Contains("DNU", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("cactus", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("palm", StringComparison.OrdinalIgnoreCase))
                        {
                            vegetationForest = tok;
                            break;
                        }
                    }
                }

                // 4. Candidate building models
                var modelFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("model", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("base_share", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in modelFiles)
                {
                    if (candidateModels.Count >= 160) break;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in ModelDefBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && (tok.StartsWith("ibe_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("greece_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("blkw_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("rus_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("poc_", StringComparison.OrdinalIgnoreCase)
                            || tok.StartsWith("lux_", StringComparison.OrdinalIgnoreCase)))
                        {
                            continue;
                        }
                        var body = m.Groups[2].Value;
                        var descMatch = ModelDescRegex.Match(body);
                        if (!descMatch.Success) continue;
                        var desc = descMatch.Groups[1].Value;
                        if (!IsBuildingPath(desc)) continue;
                        candidateModels.Add((tok, desc));
                        if (candidateModels.Count >= 160) break;
                    }
                }
            }
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"AssetCatalog def.scs inspect warning: {ex.Message}");
        }

        // Verify building .pmd variants & looks against base_share.scs / base.scs
        var verifiedBuildings = VerifyBuildingModels(probe.InstallPath, candidateModels);

        var motorway = roadLooks.FirstOrDefault(r => r.Equals("un22_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("22_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("hw", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault();
        var primary = roadLooks.FirstOrDefault(r => r.Equals("un11_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("11_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("11", StringComparison.OrdinalIgnoreCase))
            ?? motorway;
        var urban = roadLooks.FirstOrDefault(r => r.Equals("un11_1m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("11_1m", StringComparison.OrdinalIgnoreCase) || r.Contains("city", StringComparison.OrdinalIgnoreCase))
            ?? primary;

        return new AssetCatalogInfo(
            motorway,
            primary,
            urban,
            terrainGrass ?? "share_5",
            vegetationForest ?? "nm_35",
            verifiedBuildings.FirstOrDefault()?.Token,
            verifiedBuildings,
            roadLooks.Take(20).ToList(),
            verifiedBuildings.Select(b => b.Token).Take(20).ToList(),
            TerrainMeadow: "share_716",
            TerrainFarmland: "share_744",
            TerrainRock: "share_16",
            TerrainUrban: "share_28",
            TerrainWater: "wtr_tran_15",
            RailingGuardrail: "3",
            RailingBridge: "13",
            RoadBridge: "un11_bridge",
            PrefabGarage: new VerifiedPrefabAsset("43002", "/prefab/garage_player/garage_small_01.ppd", "/prefab/garage_player/garage_small_01.pmd", "default", "default", 2),
            PrefabService: new VerifiedPrefabAsset("39", "/prefab/service/service.ppd", "/prefab/service/service.pmd", "default", "grass_green", 2),
            PrefabCross4: new VerifiedPrefabAsset("un_14004", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.ppd", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.pmd", "default", "asph_new_01", 4),
            PrefabRound4: new VerifiedPrefabAsset("un_14001", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.pmd", "default", "asph_new_01", 4),
            PrefabRound3: new VerifiedPrefabAsset("un_14002", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.pmd", "default", "asph_new_01", 3),
            PrefabCompany: isAts
                ? new VerifiedPrefabAsset("wh_01", "/prefab/walbert_warehouse/walbert_warehouse.ppd", "/prefab/walbert_warehouse/walbert_warehouse.pmd", "default", "default", 2)
                : new VerifiedPrefabAsset("31", "/prefab/tradeaux_warehouse/tradeaux.ppd", "/prefab/tradeaux_warehouse/tradeaux.pmd", "default", "tradeaux", 2),
            PrefabPort: isAts
                ? null
                : new VerifiedPrefabAsset("191", "/prefab/amsterdam_port/amsterdam_port.ppd", "/prefab/amsterdam_port/amsterdam_port.pmd", "default", "default", 2),
            CountryIds: countryIds,
            IsAts: isAts,
            GameFound: true);
    }

    public static bool TryLoadPrefabFiles(
        string? gameDir,
        VerifiedPrefabAsset asset,
        string preferredGame,
        out PrefabDescriptor? ppd,
        out Model? pmd)
    {
        ppd = null;
        pmd = null;
        var probe = GameProbe.Probe(gameDir, preferredGame);
        if (!probe.Found || probe.InstallPath is null) return false;

        var relPpd = asset.PpdPath.TrimStart('/');
        var relPmd = asset.PmdPath.TrimStart('/');
        foreach (var archiveName in new[] { "base_share.scs", "base.scs" })
        {
            var ap = Path.Combine(probe.InstallPath, archiveName);
            if (!File.Exists(ap)) continue;
            using var reader = HashFsReader.Open(ap);
            if (ppd is null && reader.EntryExists(relPpd) == EntryType.File)
                ppd = PrefabDescriptor.Load(reader.Extract(relPpd)[0]);
            if (pmd is null && reader.EntryExists(relPmd) == EntryType.File)
                pmd = Model.Load(reader.Extract(relPmd)[0], Array.Empty<byte>());
            if (ppd is not null && pmd is not null)
                return true;
        }
        return false;
    }

    private static bool IsBuildingPath(string desc)
    {
        var lower = desc.ToLowerInvariant();
        if (!(lower.Contains("/building/") || lower.Contains("/house/") || lower.Contains("/houses/")))
        {
            return false;
        }
        return !ExcludedModelSegments.Any(seg => lower.Contains(seg, StringComparison.Ordinal));
    }

    private static string CategorizeBuilding(string desc)
    {
        var lower = desc.ToLowerInvariant();
        if (lower.Contains("factory") || lower.Contains("warehouse") || lower.Contains("hall") || lower.Contains("ind") || lower.Contains("barn") || lower.Contains("logistic"))
            return "industrial";
        if (lower.Contains("apart") || lower.Contains("block") || lower.Contains("flat") || lower.Contains("tenement"))
            return "apartment";
        if (lower.Contains("office") || lower.Contains("shop") || lower.Contains("hotel") || lower.Contains("bank") || lower.Contains("city"))
            return "commercial";
        return "house";
    }

    private static List<VerifiedModelAsset> VerifyBuildingModels(
        string installPath,
        List<(string Token, string ModelDesc)> candidates)
    {
        var verified = new List<VerifiedModelAsset>();
        var categoryCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);

        var archivePaths = new[]
        {
            Path.Combine(installPath, "base_share.scs"),
            Path.Combine(installPath, "base.scs"),
        }.Where(File.Exists).ToList();

        var readers = new List<IHashFsReader>();
        try
        {
            foreach (var ap in archivePaths)
            {
                readers.Add(HashFsReader.Open(ap));
            }

            foreach (var (token, desc) in candidates)
            {
                var cat = CategorizeBuilding(desc);
                if (categoryCounts.TryGetValue(cat, out var count) && count >= 6)
                {
                    if (categoryCounts.Count >= 4 && verified.Count >= 24) break;
                    continue;
                }

                var relPmd = desc.TrimStart('/');
                foreach (var reader in readers)
                {
                    if (reader.EntryExists(relPmd) != EntryType.File) continue;
                    try
                    {
                        var pmdBytes = reader.Extract(relPmd)[0];
                        var pmd = Model.Load(pmdBytes, Array.Empty<byte>());
                        if (pmd.Variants.Count > 0 && pmd.Looks.Count > 0)
                        {
                            var variant = pmd.Variants[0].Name.ToString();
                            var look = pmd.Looks[0].Name.ToString();
                            if (!string.IsNullOrWhiteSpace(variant) && !string.IsNullOrWhiteSpace(look))
                            {
                                verified.Add(new VerifiedModelAsset(token, desc, variant, look, cat));
                                categoryCounts[cat] = count + 1;
                                break;
                            }
                        }
                    }
                    catch
                    {
                        // Skip unreadable/incompatible .pmd
                    }
                }
            }
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"AssetCatalog .pmd verify warning: {ex.Message}");
        }
        finally
        {
            foreach (var r in readers) r.Dispose();
        }

        return verified;
    }
}

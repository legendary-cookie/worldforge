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
    private static readonly string[] ArchiveSearchOrder = ["base_map.scs", "base_share.scs", "base.scs"];

    private static readonly Regex RoadLookRegex = new(@"road_look\s*:\s*road\.([a-zA-Z0-9_]+)", RegexOptions.Compiled);
    private static readonly Regex LegacyLookRegex = new(@"^look\d+$", RegexOptions.Compiled | RegexOptions.IgnoreCase);
    private static readonly Regex ModelDefBlockRegex = new(
        @"model_def\s*:\s*model\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex PrefabModelBlockRegex = new(
        @"prefab_model\s*:\s*prefab\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex ModelDescRegex = new(@"model_desc\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex PrefabDescRegex = new(@"prefab_desc\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex TerrainMatBlockRegex = new(
        @"material_def\s*:\s*terrain_mat\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex VegDataBlockRegex = new(
        @"vegetation_data\s*:\s*veg\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex RailingBlockRegex = new(
        @"railing_model\s*:\s*railing\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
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
            isAts ? "us_hw_2" : "un22_2m",
            isAts ? "us_pri_2" : "un11_2m",
            isAts ? "us_urb_1" : "un11_1m",
            isAts ? "grass_01" : "share_5",
            isAts ? "pine_01" : "nm_35",
            mockBuildings[0].Token,
            mockBuildings,
            isAts ? ["us_hw_2", "us_pri_2", "us_urb_1"] : ["un22_2m", "un11_2m", "un11_1m"],
            mockBuildings.Select(b => b.Token).ToList(),
            TerrainMeadow: isAts ? "grass_01" : "share_716",
            TerrainFarmland: isAts ? "grass_01" : "share_744",
            TerrainRock: isAts ? "rock_01" : "share_16",
            TerrainUrban: isAts ? "asph_01" : "share_28",
            TerrainWater: "wtr_tran_15",
            RailingGuardrail: isAts ? null : "3",
            RailingBridge: isAts ? null : "13",
            RoadBridge: isAts ? "us_pri_2" : "un11_bridge",
            CountryIds: new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase)
            {
                ["belgium"] = 2,
                ["france"] = 4,
                ["germany"] = 5,
                ["switzerland"] = 10,
                ["california"] = 1,
                ["nevada"] = 2,
                ["arizona"] = 3,
                ["texas"] = 11,
            },
            IsAts: isAts,
            GameFound: false);
    }

    private static bool IsDlcToken(string tok) =>
        tok.StartsWith("ibe_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("greece_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("blkw_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("rus_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("poc_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("lux_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("tex_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("wa_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("or_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("co_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("mt_", StringComparison.OrdinalIgnoreCase);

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
        var candidatePrefabs = new List<(string Token, string PpdPath, string PmdPath)>();
        var countryIds = new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase);

        string? terrainGrass = null;
        string? terrainMeadow = null;
        string? terrainFarmland = null;
        string? terrainRock = null;
        string? terrainUrban = null;
        string? terrainWater = null;
        string? vegetationForest = null;
        string? railingGuardrail = null;
        string? railingBridge = null;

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
                        if (dlcMode == "base" && IsDlcToken(tok)) continue;
                        if (!LegacyLookRegex.IsMatch(tok) && !roadLooks.Contains(tok))
                        {
                            roadLooks.Add(tok);
                        }
                    }
                }

                // 2. Terrain materials discovered dynamically for BOTH ETS2 & ATS
                var matFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("terrain_material", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("base_share", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in matFiles)
                {
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in TerrainMatBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && IsDlcToken(tok)) continue;
                        var nm = NameFieldRegex.Match(m.Groups[2].Value).Groups[1].Value;
                        if (nm.Contains("DNU", StringComparison.OrdinalIgnoreCase)) continue;

                        if (terrainGrass is null && nm.Contains("grass", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("sand", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("rock", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("snow", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainGrass = tok;
                        }
                        if (terrainMeadow is null && nm.Contains("meadow", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainMeadow = tok;
                        }
                        if (terrainFarmland is null && (nm.Contains("field", StringComparison.OrdinalIgnoreCase) || nm.Contains("farm", StringComparison.OrdinalIgnoreCase) || nm.Contains("dirt", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainFarmland = tok;
                        }
                        if (terrainRock is null && (nm.Contains("rock", StringComparison.OrdinalIgnoreCase) || nm.Contains("cliff", StringComparison.OrdinalIgnoreCase) || nm.Contains("mountain", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainRock = tok;
                        }
                        if (terrainUrban is null && (nm.Contains("asphalt", StringComparison.OrdinalIgnoreCase) || nm.Contains("concrete", StringComparison.OrdinalIgnoreCase) || nm.Contains("city", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainUrban = tok;
                        }
                        if (terrainWater is null && nm.Contains("water", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainWater = tok;
                        }
                    }
                }

                // 3. Vegetation discovered dynamically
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
                        if (dlcMode == "base" && IsDlcToken(tok)) continue;
                        var nm = NameFieldRegex.Match(m.Groups[2].Value).Groups[1].Value;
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

                // 4. Railings discovered dynamically (never hardcode ETS2-only IDs on ATS)
                var railFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("railing", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("base_share", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in railFiles)
                {
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in RailingBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && IsDlcToken(tok)) continue;
                        var nm = NameFieldRegex.Match(m.Groups[2].Value).Groups[1].Value;
                        if (nm.Contains("DNU", StringComparison.OrdinalIgnoreCase)) continue;
                        if (railingGuardrail is null && (nm.Contains("guard", StringComparison.OrdinalIgnoreCase) || nm.Contains("crash", StringComparison.OrdinalIgnoreCase) || nm.Contains("barrier", StringComparison.OrdinalIgnoreCase)))
                        {
                            railingGuardrail = tok;
                        }
                        if (railingBridge is null && nm.Contains("bridge", StringComparison.OrdinalIgnoreCase))
                        {
                            railingBridge = tok;
                        }
                    }
                }

                // 5. Prefabs discovered dynamically from def/world/prefab*.sii
                var prefabFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("prefab", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase))
                    .OrderByDescending(f => f.Contains("base_share", StringComparison.OrdinalIgnoreCase))
                    .ToList();

                foreach (var file in prefabFiles)
                {
                    if (candidatePrefabs.Count >= 400) break;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in PrefabModelBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (dlcMode == "base" && IsDlcToken(tok)) continue;
                        var body = m.Groups[2].Value;
                        var ppdM = PrefabDescRegex.Match(body);
                        var pmdM = ModelDescRegex.Match(body);
                        if (!ppdM.Success || !pmdM.Success) continue;
                        candidatePrefabs.Add((tok, ppdM.Groups[1].Value, pmdM.Groups[1].Value));
                        if (candidatePrefabs.Count >= 400) break;
                    }
                }

                // 6. Candidate building models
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
                        if (dlcMode == "base" && IsDlcToken(tok)) continue;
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

        // Open base_map.scs, base_share.scs, and base.scs once to verify models AND prefabs
        var readers = OpenGameArchives(probe.InstallPath);
        List<VerifiedModelAsset> verifiedBuildings;
        VerifiedPrefabAsset? prefabGarage;
        VerifiedPrefabAsset? prefabService;
        VerifiedPrefabAsset? prefabCross4;
        VerifiedPrefabAsset? prefabRound4;
        VerifiedPrefabAsset? prefabRound3;
        VerifiedPrefabAsset? prefabCompany;
        VerifiedPrefabAsset? prefabPort;

        try
        {
            verifiedBuildings = VerifyBuildingModels(readers, candidateModels);

            prefabGarage = FindAndVerifyPrefab(readers, candidatePrefabs,
                isAts ? ["garage_player", "garage_small"] : ["garage_small_01", "garage_player"])
                ?? VerifyKnownPrefab(readers, "43002", "/prefab/garage_player/garage_small_01.ppd", "/prefab/garage_player/garage_small_01.pmd", !isAts);

            prefabService = FindAndVerifyPrefab(readers, candidatePrefabs, ["service/service", "service"])
                ?? VerifyKnownPrefab(readers, "39", "/prefab/service/service.ppd", "/prefab/service/service.pmd", !isAts);

            prefabCross4 = FindAndVerifyPrefab(readers, candidatePrefabs,
                isAts ? ["cross_temp/us", "cross_1-1_x_1-1", "cross"] : ["un_cross_1-1_x_1-1", "cross_1-1_x_1-1", "cross"])
                ?? VerifyKnownPrefab(readers, "un_14004", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.ppd", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.pmd", !isAts);

            prefabRound4 = FindAndVerifyPrefab(readers, candidatePrefabs,
                isAts ? ["round_1-1_x_1-1", "roundabout"] : ["un_round_1-1_x_1-1", "round_1-1_x_1-1"])
                ?? VerifyKnownPrefab(readers, "un_14001", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.pmd", !isAts);

            prefabRound3 = FindAndVerifyPrefab(readers, candidatePrefabs,
                isAts ? ["round_1-1_t_1-1", "fork_1-1_t_1-1"] : ["un_round_1-1_t_1-1", "round_1-1_t_1-1"])
                ?? VerifyKnownPrefab(readers, "un_14002", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.pmd", !isAts);

            prefabCompany = FindAndVerifyPrefab(readers, candidatePrefabs,
                isAts ? ["walbert_warehouse", "sellplan", "warehouse"] : ["tradeaux_warehouse", "tradeaux", "warehouse"])
                ?? (isAts
                    ? VerifyKnownPrefab(readers, "wh_01", "/prefab/walbert_warehouse/walbert_warehouse.ppd", "/prefab/walbert_warehouse/walbert_warehouse.pmd", true)
                    : VerifyKnownPrefab(readers, "31", "/prefab/tradeaux_warehouse/tradeaux.ppd", "/prefab/tradeaux_warehouse/tradeaux.pmd", true));

            prefabPort = isAts
                ? FindAndVerifyPrefab(readers, candidatePrefabs, ["ferry", "port"])
                : (FindAndVerifyPrefab(readers, candidatePrefabs, ["amsterdam_port", "ferry", "port"])
                    ?? VerifyKnownPrefab(readers, "191", "/prefab/amsterdam_port/amsterdam_port.ppd", "/prefab/amsterdam_port/amsterdam_port.pmd", true));
        }
        finally
        {
            foreach (var r in readers) r.Dispose();
        }

        var motorway = roadLooks.FirstOrDefault(r => r.Equals("un22_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("22_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("hw", StringComparison.OrdinalIgnoreCase) || r.Contains("frwy", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault();
        var primary = roadLooks.FirstOrDefault(r => r.Equals("un11_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("11_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("11", StringComparison.OrdinalIgnoreCase) || r.Contains("us_2", StringComparison.OrdinalIgnoreCase))
            ?? motorway;
        var urban = roadLooks.FirstOrDefault(r => r.Equals("un11_1m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("11_1m", StringComparison.OrdinalIgnoreCase) || r.Contains("city", StringComparison.OrdinalIgnoreCase))
            ?? primary;
        var bridgeLook = roadLooks.FirstOrDefault(r => r.Equals("un11_bridge", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("bridge", StringComparison.OrdinalIgnoreCase))
            ?? primary;

        return new AssetCatalogInfo(
            motorway,
            primary,
            urban,
            terrainGrass ?? (isAts ? null : "share_5"),
            vegetationForest,
            verifiedBuildings.FirstOrDefault()?.Token,
            verifiedBuildings,
            roadLooks.Take(20).ToList(),
            verifiedBuildings.Select(b => b.Token).Take(20).ToList(),
            TerrainMeadow: terrainMeadow ?? terrainGrass,
            TerrainFarmland: terrainFarmland ?? terrainGrass,
            TerrainRock: terrainRock ?? terrainGrass,
            TerrainUrban: terrainUrban ?? terrainGrass,
            TerrainWater: terrainWater,
            RailingGuardrail: railingGuardrail ?? (isAts ? null : "3"),
            RailingBridge: railingBridge ?? (isAts ? null : "13"),
            RoadBridge: bridgeLook,
            PrefabGarage: prefabGarage,
            PrefabService: prefabService,
            PrefabCross4: prefabCross4,
            PrefabRound4: prefabRound4,
            PrefabRound3: prefabRound3,
            PrefabCompany: prefabCompany,
            PrefabPort: prefabPort,
            CountryIds: countryIds,
            IsAts: isAts,
            GameFound: true);
    }

    private static List<IHashFsReader> OpenGameArchives(string installPath)
    {
        var readers = new List<IHashFsReader>();
        foreach (var archiveName in ArchiveSearchOrder)
        {
            var ap = Path.Combine(installPath, archiveName);
            if (!File.Exists(ap)) continue;
            try
            {
                readers.Add(HashFsReader.Open(ap));
            }
            catch
            {
                // Skip unreadable archive
            }
        }
        return readers;
    }

    private static VerifiedPrefabAsset? VerifyKnownPrefab(
        List<IHashFsReader> readers,
        string token,
        string ppdPath,
        string pmdPath,
        bool allowed)
    {
        if (!allowed) return null;
        return VerifyPrefabInReaders(readers, token, ppdPath, pmdPath);
    }

    private static VerifiedPrefabAsset? FindAndVerifyPrefab(
        List<IHashFsReader> readers,
        List<(string Token, string PpdPath, string PmdPath)> candidates,
        string[] patterns)
    {
        foreach (var pat in patterns)
        {
            foreach (var (tok, ppd, pmd) in candidates)
            {
                if (!ppd.Contains(pat, StringComparison.OrdinalIgnoreCase)) continue;
                var verified = VerifyPrefabInReaders(readers, tok, ppd, pmd);
                if (verified is not null) return verified;
            }
        }
        return null;
    }

    private static VerifiedPrefabAsset? VerifyPrefabInReaders(
        List<IHashFsReader> readers,
        string token,
        string ppdPath,
        string pmdPath)
    {
        var relPpd = ppdPath.TrimStart('/');
        var relPmd = pmdPath.TrimStart('/');
        PrefabDescriptor? ppd = null;
        Model? pmd = null;

        foreach (var reader in readers)
        {
            try
            {
                if (ppd is null && reader.EntryExists(relPpd) == EntryType.File)
                    ppd = PrefabDescriptor.Load(reader.Extract(relPpd)[0]);
                if (pmd is null && reader.EntryExists(relPmd) == EntryType.File)
                    pmd = Model.Load(reader.Extract(relPmd)[0], Array.Empty<byte>());
                if (ppd is not null && pmd is not null) break;
            }
            catch
            {
                // Continue probing remaining archives
            }
        }

        if (ppd is null || pmd is null || pmd.Variants.Count == 0 || pmd.Looks.Count == 0)
            return null;

        var variant = pmd.Variants[0].Name.ToString();
        var look = pmd.Looks[0].Name.ToString();
        return new VerifiedPrefabAsset(token, ppdPath, pmdPath, variant, look, ppd.Nodes.Count);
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
        foreach (var archiveName in ArchiveSearchOrder)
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
        List<IHashFsReader> readers,
        List<(string Token, string ModelDesc)> candidates)
    {
        var verified = new List<VerifiedModelAsset>();
        var categoryCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);

        try
        {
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

        return verified;
    }
}

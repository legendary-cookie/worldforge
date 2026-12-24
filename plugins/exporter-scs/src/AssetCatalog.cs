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

public sealed record LoadedPrefabData(
    PrefabDescriptor Descriptor,
    Model? Model);

public sealed record AssetInspectionResult(
    AssetCatalogInfo Info,
    Dictionary<string, LoadedPrefabData> PrefabCache);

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
    bool GameFound = false,
    VerifiedPrefabAsset? PrefabGasStation = null);

public static class AssetCatalog
{
    private static readonly string[] ArchiveSearchOrder = ["base.scs", "base_map.scs", "base_share.scs"];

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
        "dust_collector", "chemical_processing", "grain_elevator", "logistic_add",
        "asphalt_plant", "concrete_plant", "hopper", "conveyor", "drum_mixer",
        "batch_tower", "mobileheim", "mobile_home", "camp_cabin", "silo", "crane",
        "castle", "church", "sprite", "toilet", "air_conditioner"
    ];

    // Cross-game / Academy / PoC prefixes that must NEVER leak into ETS2 catalogs
    private static readonly string[] Ets2CrossGameOrPocPrefixes =
    [
        "ne_", "ut_", "az_", "tx_", "tex_", "wa_", "or_", "co_", "mt_", "nm_",
        "id_", "wy_", "ks_", "ok_", "ar_", "mo_", "ia_", "la_", "ca_", "nv_",
        "aca_", "poc_", "0m", "0q", "0z", "xmas_"
    ];

    // ETS2 map DLC / reskin prefixes excluded in strict "base" mode
    private static readonly string[] Ets2MapDlcPrefixes =
    [
        "dlc_", "fr_", "it_", "balt_", "blke_", "blkw_", "ibe_", "ibe", "greece_",
        "rus_", "ru_", "sc_", "scan_", "nord_", "lux_", "be_", "nl_", "ch_",
        "at_", "ge_", "de_", "dk_", "no_", "se_", "fi_", "pl_", "cz_", "sk_",
        "hu_", "ro_", "bg_", "tr_", "gr_", "es_", "pt_", "hr_", "si_", "rs_",
        "ba_", "me_", "al_", "mk_", "is_", "polar_", "il_", "mod_ger_", "greece"
    ];

    // ATS map DLC / Academy / PoC prefixes excluded in strict "base" mode
    private static readonly string[] AtsMapDlcPrefixes =
    [
        "dlc_", "tx_", "tex_", "wa_", "or_", "co_", "mt_", "nm_", "id_", "wy_",
        "ks_", "ok_", "ne_", "ar_", "mo_", "ia_", "la_", "ut_", "poc_", "aca_",
        "ibe_", "greece_", "blkw_", "blke_", "balt_", "rus_", "lux_", "xmas_"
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
            isAts ? "us_urb_1" : "un11_sw",
            isAts ? "grass_01" : "2",
            isAts ? "pine_01" : "v2_13",
            mockBuildings[0].Token,
            mockBuildings,
            isAts ? ["us_hw_2", "us_pri_2", "us_urb_1"] : ["un22_2m", "un11_2m", "un11_sw", "un11_nar", "un11_bridge"],
            mockBuildings.Select(b => b.Token).ToList(),
            TerrainMeadow: isAts ? "grass_meadow_01" : "19",
            TerrainFarmland: isAts ? "farm_01" : "share_68",
            TerrainRock: isAts ? "rock_01" : "9",
            TerrainUrban: isAts ? "asph_01" : "6",
            TerrainWater: isAts ? "water_01" : "7",
            RailingGuardrail: isAts ? null : "3",
            RailingBridge: isAts ? null : "13",
            RoadBridge: isAts ? "us_pri_2" : "un11_bridge",
            CountryIds: new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase)
            {
                ["belgium"] = 2,
                ["france"] = 4,
                ["germany"] = 5,
                ["switzerland"] = 9,
                ["california"] = 1,
                ["nevada"] = 2,
                ["arizona"] = 3,
                ["texas"] = 11,
            },
            IsAts: isAts,
            GameFound: false);
    }

    public static bool IsDlcToken(string tok, bool isAts = false, bool strictBaseMode = true)
    {
        if (string.IsNullOrWhiteSpace(tok)) return true;

        // Always reject cross-game / Academy / PoC / seasonal tokens on ETS2
        if (!isAts)
        {
            foreach (var pfx in Ets2CrossGameOrPocPrefixes)
            {
                if (tok.StartsWith(pfx, StringComparison.OrdinalIgnoreCase)) return true;
            }
            if (tok.EndsWith("_poc", StringComparison.OrdinalIgnoreCase)
                || tok.Contains("_poc_", StringComparison.OrdinalIgnoreCase)
                || tok.EndsWith("_xmas", StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }
        else
        {
            if (tok.StartsWith("poc_", StringComparison.OrdinalIgnoreCase)
                || tok.StartsWith("aca_", StringComparison.OrdinalIgnoreCase)
                || tok.StartsWith("xmas_", StringComparison.OrdinalIgnoreCase)
                || tok.EndsWith("_poc", StringComparison.OrdinalIgnoreCase)
                || tok.EndsWith("_xmas", StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }

        if (!strictBaseMode) return false;

        var dlcPrefixes = isAts ? AtsMapDlcPrefixes : Ets2MapDlcPrefixes;
        foreach (var pfx in dlcPrefixes)
        {
            if (tok.StartsWith(pfx, StringComparison.OrdinalIgnoreCase)) return true;
        }
        return false;
    }

    private static bool IsExcludedDescPath(string desc, bool isAts)
    {
        var lower = desc.ToLowerInvariant();
        if (lower.Contains("_poc") || lower.Contains("/poc") || lower.Contains("_xmas") || lower.Contains("/xmas"))
            return true;
        if (!isAts)
        {
            // Exclude ATS state-prefixed assets that live in base_share.scs
            var fileName = Path.GetFileName(lower);
            foreach (var pfx in Ets2CrossGameOrPocPrefixes)
            {
                if (pfx.Length >= 3 && fileName.StartsWith(pfx, StringComparison.Ordinal))
                    return true;
            }
        }
        return ExcludedModelSegments.Any(seg => lower.Contains(seg, StringComparison.Ordinal));
    }

    private static bool IsAllowedSiiFileForMode(string filePath, string dlcMode, bool isAts)
    {
        var fn = Path.GetFileName(filePath).ToLowerInvariant();
        if (fn.Contains("dlc_xmas") || fn.Contains("mod_xmas") || fn.Contains("mod_academy") || fn.Contains("mod_polar_circle"))
            return false;
        if (fn.Contains("mod_iceland"))
            return false;
        if (dlcMode == "base")
        {
            if (fn.Contains("dlc_") || fn.Contains("mod_greece") || fn.Contains("mod_balkan")
                || fn.Contains("mod_benelux") || fn.Contains("mod_switzerland")
                || fn.Contains("mod_germany") || fn.Contains("mod_feldbinder")
                || fn.Contains("mod_volvo") || fn.Contains("mod_scania")
                || fn.Contains("base_vehicle") || fn.Contains("farmprops")
                || fn.Contains("forest_harvesting") || fn.Contains("sports"))
            {
                return false;
            }
        }
        if (!isAts && fn.Contains("base_share") && (fn.StartsWith("model.", StringComparison.Ordinal) || fn.StartsWith("vegetation.", StringComparison.Ordinal)))
        {
            // base_share holds ATS cross-game buildings/ponderosa pines; ETS2 has rich authentic base assets in model.sii & vegetation.sii
            return false;
        }
        return true;
    }

    public static AssetCatalogInfo Inspect(string? gameDir, string dlcMode = "owned", string preferredGame = "ets2") =>
        InspectWithCache(gameDir, dlcMode, preferredGame).Info;

    public static AssetInspectionResult InspectWithCache(string? gameDir, string dlcMode = "owned", string preferredGame = "ets2")
    {
        var target = GameProbe.NormalizeGameTarget(preferredGame);
        var probe = GameProbe.Probe(gameDir, target);
        var isAts = target == "ats";
        var strictBase = string.Equals(dlcMode, "base", StringComparison.OrdinalIgnoreCase);
        var prefabCache = new Dictionary<string, LoadedPrefabData>(StringComparer.OrdinalIgnoreCase);

        if (!probe.Found || probe.InstallPath is null)
        {
            return new AssetInspectionResult(
                new AssetCatalogInfo(null, null, null, null, null, null, [], [], [], IsAts: isAts, GameFound: false),
                prefabCache);
        }

        var defPath = Path.Combine(probe.InstallPath, "def.scs");
        if (!File.Exists(defPath))
        {
            return new AssetInspectionResult(
                new AssetCatalogInfo(null, null, null, null, null, null, [], [], [], IsAts: isAts, GameFound: false),
                prefabCache);
        }

        var roadLooks = new List<string>();
        var candidateModels = new List<(string Token, string ModelDesc, int Priority)>();
        var candidatePrefabs = new List<(string Token, string PpdPath, string PmdPath, int Priority)>();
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

                // 1. Road looks: prefer universal_roads template, never legacy look0..N
                var templateFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("road_look.template", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .OrderByDescending(f => f.Contains("universal_roads", StringComparison.OrdinalIgnoreCase))
                    .ThenBy(f => Path.GetFileName(f).Length)
                    .ToList();

                foreach (var file in templateFiles)
                {
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in RoadLookRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBase)) continue;
                        if (tok.Contains("spec", StringComparison.OrdinalIgnoreCase) || tok.Contains("_in", StringComparison.OrdinalIgnoreCase)) continue;
                        if (!LegacyLookRegex.IsMatch(tok) && !roadLooks.Contains(tok))
                        {
                            roadLooks.Add(tok);
                        }
                    }
                }

                // 2. Terrain materials: on ETS2 prefer base terrain_material.sii first, then terrain_material.water.sii, then base_share
                var matFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("terrain_material", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .OrderBy(f =>
                    {
                        var fn = Path.GetFileName(f);
                        if (fn.Equals("terrain_material.sii", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Contains(".water.", StringComparison.OrdinalIgnoreCase)) return 1;
                        if (fn.Contains("base_share", StringComparison.OrdinalIgnoreCase)) return 2;
                        return 3;
                    })
                    .ToList();

                foreach (var file in matFiles)
                {
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in TerrainMatBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBase)) continue;
                        var nm = NameFieldRegex.Match(m.Groups[2].Value).Groups[1].Value;
                        if (string.IsNullOrEmpty(nm) || nm.Contains("DNU", StringComparison.OrdinalIgnoreCase) || nm.Contains("xmas", StringComparison.OrdinalIgnoreCase))
                            continue;

                        if (terrainGrass is null && nm.Contains("grass", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("sand", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("rock", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("snow", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("concrete", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("desert", StringComparison.OrdinalIgnoreCase)
                            && !nm.Contains("dirty", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainGrass = tok;
                        }
                        if (terrainMeadow is null
                            && !string.Equals(tok, terrainGrass, StringComparison.OrdinalIgnoreCase)
                            && (nm.Contains("meadow", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("light grass", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("grassy ground", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("wild flowers", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("grass plain green", StringComparison.OrdinalIgnoreCase)
                                || (nm.Contains("grass green low", StringComparison.OrdinalIgnoreCase) && !nm.Contains("shrubs", StringComparison.OrdinalIgnoreCase))))
                        {
                            terrainMeadow = tok;
                        }
                        if (terrainFarmland is null
                            && (nm.Contains("agricultural field", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("field", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("farm", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("dirt", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainFarmland = tok;
                        }
                        if (terrainRock is null
                            && (nm.Contains("rock grey", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("rocky", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("rock", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("cliff", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("mountain", StringComparison.OrdinalIgnoreCase))
                            && !nm.Contains("grass", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainRock = tok;
                        }
                        if (terrainUrban is null
                            && (nm.Equals("asphalt", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("asphalt tiles", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("asphalt", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("concrete", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("city", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainUrban = tok;
                        }
                        if (terrainWater is null
                            && (nm.Contains("water river", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("water ocean", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("water calm", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("water", StringComparison.OrdinalIgnoreCase))
                            && !nm.Contains("noreflect", StringComparison.OrdinalIgnoreCase))
                        {
                            terrainWater = tok;
                        }
                    }
                }

                // 3. Vegetation: on ETS2 prefer vegetation.sii (European temperate forest), never nm_35 ponderosa pine
                var vegFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("vegetation.", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .OrderBy(f =>
                    {
                        var fn = Path.GetFileName(f);
                        if (!isAts && fn.Equals("vegetation.sii", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (isAts && fn.Contains("base_share", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Contains("base_share", StringComparison.OrdinalIgnoreCase)) return 2;
                        return 1;
                    })
                    .ToList();

                foreach (var file in vegFiles)
                {
                    if (vegetationForest is not null) break;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in VegDataBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBase)) continue;
                        var nm = NameFieldRegex.Match(m.Groups[2].Value).Groups[1].Value;
                        if (string.IsNullOrEmpty(nm)
                            || nm.Contains("DNU", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("cactus", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("palm", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("bush", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("xmas", StringComparison.OrdinalIgnoreCase)
                            || (!isAts && nm.Contains("ponderosa", StringComparison.OrdinalIgnoreCase))
                            || (!isAts && nm.Contains("jeffrey", StringComparison.OrdinalIgnoreCase)))
                        {
                            continue;
                        }
                        if (nm.Contains("mixed forest", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("forest", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("leaved", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("deciduous", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("pine", StringComparison.OrdinalIgnoreCase))
                        {
                            vegetationForest = tok;
                            break;
                        }
                    }
                }

                // 4. Railings discovered dynamically (never hardcode ETS2-only IDs on ATS)
                var railFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("railing", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .OrderBy(f => Path.GetFileName(f).Equals("railing.sii", StringComparison.OrdinalIgnoreCase) ? 0 : 1)
                    .ToList();

                foreach (var file in railFiles)
                {
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in RailingBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBase)) continue;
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

                // 5. Prefabs: prefer prefab.sii (base game) over base_share / mod_* and filter out PoC/DLC tokens
                var prefabFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("prefab", StringComparison.OrdinalIgnoreCase)
                             && !Path.GetFileName(f).StartsWith("prefab_corner", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .OrderBy(f =>
                    {
                        var fn = Path.GetFileName(f);
                        if (fn.Equals("prefab.sii", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Contains("universal_roads", StringComparison.OrdinalIgnoreCase)) return 1;
                        if (fn.Contains("base_share", StringComparison.OrdinalIgnoreCase)) return 3;
                        return 2;
                    })
                    .ToList();

                foreach (var file in prefabFiles)
                {
                    var fn = Path.GetFileName(file);
                    var prio = fn.Equals("prefab.sii", StringComparison.OrdinalIgnoreCase) ? 0
                        : fn.Contains("universal_roads", StringComparison.OrdinalIgnoreCase) ? 1
                        : 2;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in PrefabModelBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBase)) continue;
                        var body = m.Groups[2].Value;
                        var ppdM = PrefabDescRegex.Match(body);
                        var pmdM = ModelDescRegex.Match(body);
                        if (!ppdM.Success || !pmdM.Success) continue;
                        var ppd = ppdM.Groups[1].Value;
                        if (ppd.Contains("_poc", StringComparison.OrdinalIgnoreCase) || ppd.Contains("/poc", StringComparison.OrdinalIgnoreCase)) continue;
                        candidatePrefabs.Add((tok, ppd, pmdM.Groups[1].Value, prio));
                    }
                }

                // 6. Candidate building models: on ETS2 read model.sii & model.stable.sii first (base EU buildings!)
                var modelFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("model", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .OrderBy(f =>
                    {
                        var fn = Path.GetFileName(f);
                        if (fn.Equals("model.sii", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Equals("model.stable.sii", StringComparison.OrdinalIgnoreCase)) return 1;
                        if (fn.Contains("base_share", StringComparison.OrdinalIgnoreCase)) return 3;
                        return 2;
                    })
                    .ToList();

                foreach (var file in modelFiles)
                {
                    var fn = Path.GetFileName(file);
                    var prio = fn.Equals("model.sii", StringComparison.OrdinalIgnoreCase) ? 0
                        : fn.Equals("model.stable.sii", StringComparison.OrdinalIgnoreCase) ? 1
                        : 2;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in ModelDefBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBase)) continue;
                        var body = m.Groups[2].Value;
                        var descMatch = ModelDescRegex.Match(body);
                        if (!descMatch.Success) continue;
                        var desc = descMatch.Groups[1].Value;
                        if (!IsBuildingPath(desc, isAts)) continue;
                        // Prioritize authentic European /model/building/ and /model2/building/ over /asset/building/
                        var descPrio = desc.StartsWith("/model/building/", StringComparison.OrdinalIgnoreCase) ? prio
                            : desc.StartsWith("/model2/building/", StringComparison.OrdinalIgnoreCase) ? prio + 1
                            : prio + 5;
                        candidateModels.Add((tok, desc, descPrio));
                    }
                }
            }
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"AssetCatalog def.scs inspect warning: {ex.Message}");
        }

        // Sort prioritized lists once before opening archives
        var orderedModels = candidateModels
            .OrderBy(c => c.Priority)
            .ThenBy(c => c.Token, StringComparer.OrdinalIgnoreCase)
            .ToList();
        var orderedPrefabs = candidatePrefabs
            .OrderBy(c => c.Priority)
            .ToList();

        // Open base.scs, base_map.scs, base_share.scs ONCE to verify models AND cache loaded prefabs
        var readers = OpenGameArchives(probe.InstallPath);
        List<VerifiedModelAsset> verifiedBuildings;
        VerifiedPrefabAsset? prefabGarage;
        VerifiedPrefabAsset? prefabService;
        VerifiedPrefabAsset? prefabCross4;
        VerifiedPrefabAsset? prefabRound4;
        VerifiedPrefabAsset? prefabRound3;
        VerifiedPrefabAsset? prefabCompany;
        VerifiedPrefabAsset? prefabPort;
        VerifiedPrefabAsset? prefabGasStation;

        try
        {
            verifiedBuildings = VerifyBuildingModels(readers, orderedModels);

            prefabGarage = FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                isAts ? ["garage_player", "garage_small"] : ["garage_small_01", "garage_player"])
                ?? VerifyKnownPrefab(readers, prefabCache, "43002", "/prefab/garage_player/garage_small_01.ppd", "/prefab/garage_player/garage_small_01.pmd", !isAts);

            prefabService = VerifyKnownPrefab(readers, prefabCache, "39", "/prefab/service/service.ppd", "/prefab/service/service.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["prefab/service/service.ppd", "service/service"], excludeKeywords: ["_poc", "/poc", "_uk", "dlc_"]);

            prefabGasStation = VerifyKnownPrefab(readers, prefabCache, "46", "/prefab/gas_small/gasstation_small.ppd", "/prefab/gas_small/gasstation_small.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "25", "/prefab/gas/gas_station.ppd", "/prefab/gas/gas_station.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    ["gasstation_small", "gas_station", "gasstation", "fuel_station"],
                    excludeKeywords: ["_poc", "/poc", "_uk", "company", "fork", "mirrored", "construction", "gate", "toll"]);

            prefabCross4 = VerifyKnownPrefab(readers, prefabCache, "un_14004", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.ppd", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["cross_temp/us", "cross_1-1_x_1-1", "cross"] : ["un_cross_1-1_x_1-1", "cross_1-1_x_1-1", "cross"],
                    excludeKeywords: ["_poc", "port", "gate", "dock", "toll"]);

            prefabRound4 = VerifyKnownPrefab(readers, prefabCache, "un_14001", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["round_1-1_x_1-1", "roundabout"] : ["un_round_1-1_x_1-1", "round_1-1_x_1-1"],
                    excludeKeywords: ["_poc", "port", "gate"]);

            prefabRound3 = VerifyKnownPrefab(readers, prefabCache, "un_14002", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["round_1-1_t_1-1", "fork_1-1_t_1-1"] : ["un_round_1-1_t_1-1", "round_1-1_t_1-1"],
                    excludeKeywords: ["_poc", "port", "gate"]);

            prefabCompany = VerifyKnownPrefab(readers, prefabCache, "31", "/prefab/tradeaux_warehouse/tradeaux.ppd", "/prefab/tradeaux_warehouse/tradeaux.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["walbert_warehouse", "sellplan", "warehouse"] : ["tradeaux_warehouse", "tradeaux", "warehouse"],
                    excludeKeywords: ["_poc", "gate"])
                ?? VerifyKnownPrefab(readers, prefabCache, "wh_01", "/prefab/walbert_warehouse/walbert_warehouse.ppd", "/prefab/walbert_warehouse/walbert_warehouse.pmd", isAts);

            string[] portExclusions = ["/gate", "gate_", "ticket", "toll", "booth", "airport", "support", "construction_dock", "invis_", "cross_temp", "_poc", "/poc", "_uk"];
            prefabPort = isAts
                ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["ferry_port", "harbor", "harbour", "ferry", "port_"], excludeKeywords: portExclusions)
                : (VerifyKnownPrefab(readers, prefabCache, "191", "/prefab/amsterdam_port/amsterdam_port.ppd", "/prefab/amsterdam_port/amsterdam_port.pmd", true)
                    ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                        ["amsterdam_port", "port_calais", "ferry_port", "port_tyne", "/port/", "/ports/", "harbour", "harbor"],
                        excludeKeywords: portExclusions));
        }
        finally
        {
            foreach (var r in readers) r.Dispose();
        }

        var motorway = roadLooks.FirstOrDefault(r => r.Equals("un22_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("22_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("hw", StringComparison.OrdinalIgnoreCase) || r.Contains("frwy", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault();
        var primary = roadLooks.FirstOrDefault(r => r.Equals("un11_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("11_2m", StringComparison.OrdinalIgnoreCase) || r.Equals("un11", StringComparison.OrdinalIgnoreCase) || r.Contains("us_2", StringComparison.OrdinalIgnoreCase))
            ?? motorway;
        var urban = roadLooks.FirstOrDefault(r => r.Equals("un11_sw", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Equals("un11_1m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Equals("un11_nar", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => !string.Equals(r, primary, StringComparison.OrdinalIgnoreCase)
                && (r.Contains("sw", StringComparison.OrdinalIgnoreCase)
                    || r.Contains("city", StringComparison.OrdinalIgnoreCase)
                    || r.Contains("urban", StringComparison.OrdinalIgnoreCase)
                    || r.Contains("nar", StringComparison.OrdinalIgnoreCase)))
            ?? roadLooks.FirstOrDefault(r => !string.Equals(r, primary, StringComparison.OrdinalIgnoreCase)
                && !string.Equals(r, motorway, StringComparison.OrdinalIgnoreCase)
                && !r.Contains("bridge", StringComparison.OrdinalIgnoreCase)
                && !r.Contains("dirt", StringComparison.OrdinalIgnoreCase))
            ?? primary;
        var bridgeLook = roadLooks.FirstOrDefault(r => r.Equals("un11_bridge", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("bridge", StringComparison.OrdinalIgnoreCase))
            ?? primary;

        if (string.Equals(terrainMeadow, terrainGrass, StringComparison.OrdinalIgnoreCase))
        {
            terrainMeadow = isAts ? terrainMeadow : "19";
        }

        var info = new AssetCatalogInfo(
            motorway,
            primary,
            urban,
            terrainGrass ?? (isAts ? null : "2"),
            vegetationForest ?? (isAts ? null : "v2_13"),
            verifiedBuildings.FirstOrDefault()?.Token,
            verifiedBuildings,
            roadLooks.Take(20).ToList(),
            verifiedBuildings.Select(b => b.Token).Take(20).ToList(),
            TerrainMeadow: terrainMeadow ?? (isAts ? terrainGrass : "19"),
            TerrainFarmland: terrainFarmland ?? terrainGrass,
            TerrainRock: terrainRock ?? terrainGrass,
            TerrainUrban: terrainUrban ?? terrainGrass,
            TerrainWater: terrainWater ?? (isAts ? null : "7"),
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
            GameFound: true,
            PrefabGasStation: prefabGasStation);

        return new AssetInspectionResult(info, prefabCache);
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
        Dictionary<string, LoadedPrefabData> prefabCache,
        string token,
        string ppdPath,
        string pmdPath,
        bool allowed)
    {
        if (!allowed) return null;
        return VerifyPrefabInReaders(readers, prefabCache, token, ppdPath, pmdPath);
    }

    private static VerifiedPrefabAsset? FindAndVerifyPrefab(
        List<IHashFsReader> readers,
        List<(string Token, string PpdPath, string PmdPath, int Priority)> candidates,
        Dictionary<string, LoadedPrefabData> prefabCache,
        string[] patterns,
        string[]? excludeKeywords = null)
    {
        foreach (var pat in patterns)
        {
            foreach (var (tok, ppd, pmd, _) in candidates)
            {
                if (!ppd.Contains(pat, StringComparison.OrdinalIgnoreCase)) continue;
                if (excludeKeywords is not null && excludeKeywords.Any(ex => ppd.Contains(ex, StringComparison.OrdinalIgnoreCase)))
                    continue;
                var verified = VerifyPrefabInReaders(readers, prefabCache, tok, ppd, pmd);
                if (verified is not null) return verified;
            }
        }
        return null;
    }

    private static VerifiedPrefabAsset? VerifyPrefabInReaders(
        List<IHashFsReader> readers,
        Dictionary<string, LoadedPrefabData> prefabCache,
        string token,
        string ppdPath,
        string pmdPath)
    {
        if (prefabCache.TryGetValue(ppdPath, out var cached) && cached.Model is not null)
        {
            return new VerifiedPrefabAsset(
                token,
                ppdPath,
                pmdPath,
                cached.Model.Variants[0].Name.ToString(),
                cached.Model.Looks[0].Name.ToString(),
                cached.Descriptor.Nodes.Count);
        }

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

        prefabCache[ppdPath] = new LoadedPrefabData(ppd, pmd);
        prefabCache[token] = new LoadedPrefabData(ppd, pmd);

        var variant = pmd.Variants[0].Name.ToString();
        var look = pmd.Looks[0].Name.ToString();
        return new VerifiedPrefabAsset(token, ppdPath, pmdPath, variant, look, ppd.Nodes.Count);
    }

    public static bool TryGetCachedPrefab(
        Dictionary<string, LoadedPrefabData>? cache,
        VerifiedPrefabAsset? asset,
        out PrefabDescriptor? ppd,
        out Model? pmd)
    {
        ppd = null;
        pmd = null;
        if (cache is null || asset is null) return false;
        if (cache.TryGetValue(asset.PpdPath, out var data) || cache.TryGetValue(asset.Token, out data))
        {
            ppd = data.Descriptor;
            pmd = data.Model;
            return ppd is not null;
        }
        return false;
    }

    private static bool IsBuildingPath(string desc, bool isAts)
    {
        var lower = desc.ToLowerInvariant();
        if (!(lower.Contains("/building/") || lower.Contains("/house/") || lower.Contains("/houses/")))
        {
            return false;
        }
        return !IsExcludedDescPath(desc, isAts);
    }

    private static string CategorizeBuilding(string desc)
    {
        var lower = desc.ToLowerInvariant();
        if (lower.Contains("factory") || lower.Contains("warehouse") || lower.Contains("hall") || lower.Contains("ind") || lower.Contains("barn") || lower.Contains("logistic") || lower.Contains("garage"))
            return "industrial";
        if (lower.Contains("apart") || lower.Contains("block") || lower.Contains("flat") || lower.Contains("tenement") || lower.Contains("pref_"))
            return "apartment";
        if (lower.Contains("office") || lower.Contains("shop") || lower.Contains("hotel") || lower.Contains("bank") || lower.Contains("city") || lower.Contains("admin") || lower.Contains("tower"))
            return "commercial";
        return "house";
    }

    private static List<VerifiedModelAsset> VerifyBuildingModels(
        List<IHashFsReader> readers,
        List<(string Token, string ModelDesc, int Priority)> candidates)
    {
        var verified = new List<VerifiedModelAsset>();
        var seenTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var categoryCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);

        try
        {
            foreach (var (token, desc, _) in candidates)
            {
                if (!seenTokens.Add(token)) continue;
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

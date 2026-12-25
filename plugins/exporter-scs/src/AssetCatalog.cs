using System.Collections.Concurrent;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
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
    string Category,
    float MaxRadiusM = 12f,
    float HeightM = 10f,
    float WidthM = 12f,
    float DepthM = 10f,
    List<string>? AllLooks = null,
    List<string>? AllVariants = null,
    string StyleTag = "general");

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

public sealed record VerifiedRoadTemplateStyle(
    string Token,
    string RightLook,
    string RightVariant,
    string? LeftLook = null,
    string? LeftVariant = null,
    string Material = "0");

public sealed record VerifiedBaseTreeAsset(
    string PmdPath,
    string Look,
    string Variant);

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
    VerifiedPrefabAsset? PrefabGasStation = null,
    VerifiedPrefabAsset? PrefabCross3 = null,
    List<string>? CompanyTokens = null,
    HashSet<string>? LanedRoadLooks = null,
    Dictionary<string, VerifiedRoadTemplateStyle>? RoadStyles = null,
    HashSet<byte>? UniversalRoadSafeCountryIds = null,
    string? RoadMotorway3 = null,
    string? RoadBoulevard = null,
    VerifiedPrefabAsset? PrefabCross2x2_4 = null,
    VerifiedPrefabAsset? PrefabCross2x2_3 = null,
    VerifiedPrefabAsset? PrefabRound2x2_4 = null,
    VerifiedPrefabAsset? PrefabCross2x1_4 = null,
    VerifiedPrefabAsset? PrefabCross2x1_3 = null,
    VerifiedPrefabAsset? PrefabRound2x1_4 = null,
    VerifiedPrefabAsset? PrefabFork2To1 = null,
    string? EdgeSidewalk = null,
    string? EdgeSidewalkLook = null,
    string? EdgeCurb = null,
    string? EdgeCurbLook = null,
    string? EdgeShoulder = null,
    string? EdgeShoulderAsphalt = null,
    string? EdgeBridgeCurb = null,
    string? RoadModelLamp = null,
    string? RoadModelDelineator = null,
    string? CornerSidewalk = null,
    string? CornerCurb = null,
    string? CornerShoulder = null,
    string? CornerCurb2x2 = null,
    VerifiedPrefabAsset? PrefabDealer = null,
    string? DealerBrand = null,
    string? RailingTunnel1Lane = null,
    string? RailingTunnel2Lane = null,
    VerifiedPrefabAsset? PrefabCross4Uk = null,
    VerifiedPrefabAsset? PrefabCross3Uk = null,
    VerifiedPrefabAsset? PrefabRound2x2Uk = null,
    HashSet<string>? VerifiedSignTokens = null,
    string? SpeedSignUrban30 = null,
    string? SpeedSignUrban50 = null,
    string? SpeedSignRural90 = null,
    string? TerrainDesert = null,
    string? TerrainSnow = null,
    string? TerrainUrbanTiles = null,
    string? EdgeGerSidewalk = null,
    string? EdgeGerCurb = null,
    string? EdgeGerShoulder = null,
    string? EdgeGerShoulderAsphalt = null,
    string? EdgeGerDrain = null,
    VerifiedPrefabAsset? PrefabBorder1Lane = null,
    VerifiedPrefabAsset? PrefabBorder2Lane = null,
    VerifiedPrefabAsset? PrefabPortCompact = null,
    List<VerifiedModelAsset>? UrbanProps = null,
    List<VerifiedModelAsset>? Landmarks = null,
    List<VerifiedModelAsset>? CornerBuildings = null,
    List<VerifiedModelAsset>? ParkProps = null,
    List<VerifiedModelAsset>? WalkwayStructures = null,
    string? RoadDirt = null,
    string? TerrainParkGrass = null,
    string? TerrainCobblestone = null,
    string? TerrainParkingAsphalt = null,
    string? TerrainPlaygroundSand = null,
    string? SchemeWalkwayPavement = null,
    string? SchemeWalkwayHex = null,
    string? SchemeParkHedge = null,
    string? SchemeFlowerHedge = null,
    string? SchemePlanterHedge = null,
    string? SchemeParkFence = null,
    string? SchemeParkingRow = null,
    string? SchemeCoveredWalkway = null,
    string? SignTunnelDe = null,
    string? SignTunnelUk = null,
    string? SignCrosswalkDe = null,
    string? SignParkingDe = null,
    string? SignParkingUk = null,
    string? SignWalkwayDe = null,
    HashSet<string>? DefinedBuildingSchemes = null,
    List<string>? PedestrianMovers = null,
    List<string>? CyclistMovers = null,
    List<string>? TrainMovers = null,
    List<string>? BoatMovers = null,
    bool HasEditableStreetSigns = false,
    List<VerifiedModelAsset>? ParkedCars = null,
    List<VerifiedModelAsset>? StreetFurnitureModels = null,
    List<VerifiedModelAsset>? WaterfrontProps = null,
    VerifiedModelAsset? TreeGrateModel = null,
    List<VerifiedModelAsset>? AlpineMountainModels = null,
    Dictionary<string, List<VerifiedBaseTreeAsset>>? VerifiedBaseTreePmds = null);

public static class AssetCatalog
{
    private static readonly string[] ArchiveSearchOrder = ["base.scs", "base_map.scs", "base_share.scs", "base_vehicle.scs"];

    private static readonly Regex RoadLookBlockRegex = new(
        @"road_look\s*:\s*road\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex LegacyLookRegex = new(@"^look\d+$", RegexOptions.Compiled | RegexOptions.IgnoreCase);
    private static readonly Regex ModelDefBlockRegex = new(
        @"model_def\s*:\s*model\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex PrefabModelBlockRegex = new(
        @"prefab_model\s*:\s*prefab\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex ModelDescRegex = new(@"model_desc\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex PrefabDescRegex = new(@"prefab_desc\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex TemplateRightRegex = new(@"template_right\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex TemplateLeftRegex = new(@"template_left\s*:\s*""([^""]+)""", RegexOptions.Compiled);
    private static readonly Regex TerrainMatBlockRegex = new(
        @"material_def\s*:\s*terrain_mat\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex VegDataBlockRegex = new(
        @"vegetation_data\s*:\s*veg\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex RailingBlockRegex = new(
        @"railing_model\s*:\s*railing\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex SignModelBlockRegex = new(
        @"sign_model\s*:\s*sign\.([a-zA-Z0-9_]+)\s*\{([^}]*)\}",
        RegexOptions.Compiled | RegexOptions.Singleline);
    private static readonly Regex NameFieldRegex = new(@"name\s*:\s*""([^""]+)""", RegexOptions.Compiled);

    private static readonly HashSet<string> OwnedMapDlcArchiveNames = new(StringComparer.OrdinalIgnoreCase)
    {
        // ETS2 map DLCs
        "dlc_east.scs", "dlc_north.scs", "dlc_fr.scs", "dlc_it.scs",
        "dlc_balt.scs", "dlc_balkan_e.scs", "dlc_iberia.scs",
        "dlc_balkan_w.scs", "dlc_west_balkans.scs", "dlc_greece.scs",
        "dlc_nordic_horizons.scs",
        // ATS state/map DLCs
        "dlc_az.scs", "dlc_nm.scs", "dlc_or.scs", "dlc_wa.scs", "dlc_ut.scs",
        "dlc_id.scs", "dlc_co.scs", "dlc_wy.scs", "dlc_mt.scs", "dlc_tx.scs",
        "dlc_ok.scs", "dlc_ks.scs", "dlc_ne.scs", "dlc_ar.scs", "dlc_mo.scs",
        "dlc_ia.scs", "dlc_la.scs", "dlc_il.scs"
    };

    private static readonly string[] ExcludedModelSegments =
    [
        "/prop", "/sign", "/fence", "/lamp", "/decal", "/cable", "/barrier",
        "/bridge", "/tunnel", "/trash", "/ruin", "/construction", "_lod", "_far",
        "_xmas", "aquapark", "tobogan", "chimney", "pipe", "shelter", "e_charger",
        "dust_collector", "chemical_processing", "grain_elevator", "logistic_add",
        "asphalt_plant", "concrete_plant", "hopper", "conveyor", "drum_mixer",
        "batch_tower", "mobileheim", "mobile_home", "camp_cabin", "silo", "crane",
        "castle", "church", "sprite", "toilet", "air_conditioner",
        "_village", "village_", "_town", "town_", "strade", "stadium",
        "skyline", "distant", "panoram", "harbour", "harbor", "airport", "terminal",
        "london_block", "toll_booth", "bus_stop", "busstop", "bike_parking",
        "lime_kiln", "parking_", "restarea", "checkpoint", "billboard", "kiosk",
        "barrier_", "gate_", "bench_", "trash_bin"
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
            new("bld_mock_h1", "/model/building/house_mock_01.pmd", "default", "default", "house", 7f, 7.5f, 10f, 8f, ["default", "look2"], ["default", "var2"], "general"),
            new("bld_mock_h2", "/model/building/house_alpine_01.pmd", "default", "default", "house", 8f, 8.5f, 11f, 9f, ["default", "look2"], ["default"], "alpine"),
            new("bld_mock_a1", "/model/building/apart_mock_01.pmd", "default", "default", "apartment", 10f, 14f, 15f, 10f, ["default", "look2", "look3"], ["default", "var2"], "germany"),
            new("bld_mock_a2", "/model/building/apart_lux_01.pmd", "default", "default", "apartment", 11f, 16f, 16f, 11f, ["default", "look2"], ["default"], "benelux"),
            new("bld_mock_c1", "/model/building/office_mock_01.pmd", "default", "default", "commercial", 11f, 22f, 16f, 12f, ["default", "look2"], ["default"], "general"),
            new("bld_mock_i1", "/model/building/factory_mock_01.pmd", "default", "default", "industrial", 12f, 11f, 18f, 12f, ["default"], ["default"], "general"),
        };
        var mockLanedRoads = isAts
            ? new HashSet<string>(["us_hw_3", "us_hw_2", "us_city_2", "us_pri_2", "us_urb_1"], StringComparer.OrdinalIgnoreCase)
            : new HashSet<string>(["ger14", "ger11", "ger29", "ger7", "ger1", "ger4", "un33_2m", "un22_2m", "un22", "un11", "un11_2m", "un11_nar", "un11_bridge"], StringComparer.OrdinalIgnoreCase);
        var mockCountries = new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase);
        if (isAts)
        {
            string[] usStates =
            [
                "california", "nevada", "arizona", "new_mexico", "oregon", "washington",
                "utah", "idaho", "colorado", "wyoming", "montana", "texas", "oklahoma",
                "kansas", "nebraska", "arkansas", "missouri", "iowa", "louisiana", "florida",
                "georgia", "alabama", "mississippi", "tennessee", "kentucky", "south_carolina",
                "north_carolina", "virginia", "west_virginia", "maryland", "delaware", "dc",
                "pennsylvania", "new_jersey", "new_york", "connecticut", "rhode_island",
                "massachusetts", "vermont", "new_hampshire", "maine", "ohio", "michigan",
                "indiana", "illinois", "wisconsin", "minnesota", "north_dakota", "south_dakota",
                "alaska", "hawaii", "bc", "alberta", "ontario", "quebec", "mexico"
            ];
            for (byte i = 0; i < usStates.Length; i++) mockCountries[usStates[i]] = (byte)(i + 1);
        }
        else
        {
            string[] euCountries =
            [
                "austria", "belgium", "czech", "france", "germany", "italy", "netherlands",
                "poland", "switzerland", "uk", "slovakia", "luxembourg", "denmark", "sweden",
                "norway", "finland", "spain", "portugal", "hungary", "romania", "bulgaria",
                "greece", "turkey", "slovenia", "croatia", "serbia", "bosnia", "montenegro",
                "albania", "north_macedonia", "estonia", "latvia", "lithuania", "russia", "ireland"
            ];
            for (byte i = 0; i < euCountries.Length; i++) mockCountries[euCountries[i]] = (byte)(i + 1);
        }
        var mockSigns = isAts
            ? new HashSet<string>(["us_speed_35", "us_speed_55", "us_speed_65", "us_border_ca", "us_border_nv", "us_border_az", "us_border_tx"], StringComparer.OrdinalIgnoreCase)
            : new HashSet<string>(["279", "283", "278", "282", "813", "812", "757", "758", "824", "823", "754", "753", "756", "755", "752", "827", "826", "759", "763", "761", "762", "825", "482", "34", "93"], StringComparer.OrdinalIgnoreCase);
        return new AssetCatalogInfo(
            isAts ? "us_hw_2" : "ger11",
            isAts ? "us_pri_2" : "ger1",
            isAts ? "us_urb_1" : "ger4",
            isAts ? "grass_01" : "2",
            isAts ? "pine_01" : "v2_13",
            mockBuildings[0].Token,
            mockBuildings,
            mockLanedRoads.ToList(),
            mockBuildings.Select(b => b.Token).ToList(),
            TerrainMeadow: isAts ? "meadow_01" : "19",
            TerrainFarmland: isAts ? "farm_01" : "share_68",
            TerrainRock: isAts ? "rock_01" : "9",
            TerrainUrban: isAts ? "asph_01" : "6",
            TerrainWater: isAts ? "water_01" : "7",
            RailingGuardrail: isAts ? "us_guard_1" : "140",
            RailingBridge: isAts ? "us_bridge_1" : "13",
            RoadBridge: isAts ? "us_pri_2" : "ger1",
            CountryIds: mockCountries,
            IsAts: isAts,
            GameFound: false,
            CompanyTokens: isAts
                ? ["walbert", "sellgoods", "eddy", "charged"]
                : ["tradeaux", "stokes", "transinet"],
            LanedRoadLooks: mockLanedRoads,
            RoadMotorway3: isAts ? "us_hw_3" : "ger14",
            RoadBoulevard: isAts ? "us_city_2" : "ger29",
            EdgeSidewalk: isAts ? null : "un_sw_15",
            EdgeSidewalkLook: isAts ? null : "t00a_00a",
            EdgeCurb: isAts ? null : "un_crb_15",
            EdgeCurbLook: isAts ? null : "00a",
            EdgeShoulder: isAts ? null : "un_sh_15",
            EdgeShoulderAsphalt: isAts ? null : "un_shasp_15",
            EdgeBridgeCurb: isAts ? null : "un_crb_spec",
            RoadModelLamp: isAts ? "us_lamp_1" : "mod_ger_7",
            RoadModelDelineator: isAts ? "us_post_1" : "219",
            CornerSidewalk: isAts ? null : "ger48",
            CornerCurb: isAts ? null : "ger47",
            CornerShoulder: isAts ? null : "ger46",
            CornerCurb2x2: isAts ? null : "ger142",
            DealerBrand: isAts ? "kenworth" : "volvo",
            RailingTunnel1Lane: isAts ? "us_tun_1" : "37",
            RailingTunnel2Lane: isAts ? "us_tun_2" : "28",
            VerifiedSignTokens: mockSigns,
            SpeedSignUrban30: isAts ? "us_speed_35" : "482",
            SpeedSignUrban50: isAts ? "us_speed_55" : "34",
            SpeedSignRural90: isAts ? "us_speed_65" : "93",
            TerrainDesert: isAts ? "sand_01" : "share_570",
            TerrainSnow: isAts ? "snow_01" : "11",
            TerrainUrbanTiles: isAts ? "asph_01" : "151",
            EdgeGerSidewalk: isAts ? null : "ger_sw_3m_a",
            EdgeGerCurb: isAts ? null : "ger_curb_15",
            EdgeGerShoulder: isAts ? null : "ger_sh_15",
            EdgeGerShoulderAsphalt: isAts ? null : "ger_sh_as_15",
            EdgeGerDrain: isAts ? null : "ger_drain_15",
            UrbanProps: isAts ? null : [
                new("1036", "/model/vegetation/tree/buk_tree_1_high_model.pmd", "default", "default", "tree_street", 4.5f, 9f, 6f, 6f, ["default"], ["default"], "prop"),
                new("1sc", "/model/vegetation/tree/sc_single_oak_tree.pmd", "default", "default", "tree_park", 8.5f, 12f, 10f, 10f, ["default"], ["default"], "prop"),
                new("lux_7e000", "/model2/building/bus_stops/bus_stop_01_nl_lux.pmd", "thick_frame", "grey_ad1", "bus_stop", 2.5f, 3f, 4.7f, 1.5f, ["grey_ad1"], ["thick_frame"], "prop"),
                new("ok_41008", "/asset/props/bench/ok_bench_city_generic.pmd", "default", "05_black", "bench", 1.0f, 1.0f, 1.5f, 0.6f, ["05_black"], ["default"], "prop"),
                new("3n000", "/asset/props/street/ok_flowerpot_concrete2.pmd", "default1", "cncrtwhite", "planter", 0.8f, 1.3f, 1.0f, 1.0f, ["cncrtwhite"], ["default1"], "prop"),
                new("ibe_09014", "/model2/props/street/chairs_umbrella_01_ibe.pmd", "var1", "default", "cafe", 2.2f, 2.9f, 3.2f, 3.2f, ["default"], ["var1"], "prop"),
                new("2t001", "/model2/shop/tourist/tourist_stall_01_blkw.pmd", "magazines1", "default", "kiosk", 2.2f, 1.9f, 3.8f, 1.5f, ["default"], ["magazines1"], "prop"),
                new("il_79001", "/asset/props/street/il_bicycle.pmd", "default", "default", "bike", 1.2f, 1.2f, 2.0f, 1.2f, ["default"], ["default"], "prop"),
                new("at_2t003", "/model2/props/street/trash_bin_small_01_at.pmd", "default", "default", "bin", 0.4f, 1.1f, 0.6f, 0.6f, ["default"], ["default"], "prop"),
            ],
            Landmarks: isAts ? null : [
                new("lux_2z009", "/model2/building/church/church_01_be_lux.pmd", "default", "brown_brick", "church", 20f, 40f, 39f, 19f, ["brown_brick", "white_brick"], ["default"], "landmark"),
                new("lux_4u001", "/model2/landmark/be/roche_chateau_01_lux.pmd", "default", "default", "castle", 50f, 30f, 102f, 92f, ["default"], ["default"], "landmark"),
                new("lux_32001", "/model2/props/tower_gate_mid_01_lu_lux.pmd", "var1", "beige_stone", "tower", 9f, 35f, 12f, 12f, ["beige_stone"], ["var1"], "landmark"),
                new("lux_0m002", "/model2/landmark/nl/groningen_monument_01_lux.pmd", "default", "default", "monument", 3f, 7.5f, 1.6f, 3.6f, ["default"], ["default"], "landmark"),
                new("lux_0o00a", "/model2/landmark/nl/groningen_stadium_02_lux.pmd", "default", "default", "stadium", 48f, 16f, 91f, 86f, ["default"], ["default"], "landmark"),
                new("lux_3m005", "/model2/landmark/nl/groningen_railway_station_01_lux.pmd", "default", "default", "station", 16f, 26f, 21f, 27f, ["default"], ["default"], "landmark"),
                new("lux_4y003", "/model2/landmark/nl/groningen_museum_complex_03_lux.pmd", "default", "default", "civic", 24f, 20f, 44f, 44f, ["default"], ["default"], "landmark"),
            ],
            CornerBuildings: isAts ? null : [
                new("de_0k001", "/model2/building/flats/de/block_of_flats_07_corner_de.pmd", "flats_low", "redgrey", "corner", 10f, 21f, 13.5f, 14.1f, ["redgrey"], ["flats_low"], "germany"),
                new("de_25001", "/model2/building/flats/block_of_flats_02_corner_de.pmd", "corner_short", "grey", "corner", 11f, 22f, 15.5f, 14.1f, ["grey"], ["corner_short"], "germany"),
            ],
            ParkProps: isAts ? null : [
                new("0900c", "/model2/props/street/playground/children_toys_01.pmd", "default", "default", "playground", 6.5f, 1.7f, 9.8f, 8.6f, ["default"], ["default"], "park"),
                new("dlc_fr_435", "/model2/props/street/playground/toys_house_01_fr.pmd", "default", "default", "playground", 3.4f, 3.2f, 4.4f, 5.0f, ["default"], ["default"], "park"),
                new("dlc_fr_352", "/model2/props/street/playground/basketball_01_fr.pmd", "default", "default", "pitch", 16f, 3.5f, 28.2f, 15.2f, ["default"], ["default"], "park"),
                new("shr_02000", "/asset/water/fountain_small_1.pmd", "variant1", "default", "fountain", 3.0f, 1.5f, 4.2f, 4.2f, ["default"], ["variant1"], "park"),
                new("rus_0m005", "/asset/props/garden/summerhouse_01_rus.pmd", "var1", "default", "gazebo", 3.5f, 5.3f, 5.2f, 4.5f, ["default"], ["var1"], "park"),
            ],
            WalkwayStructures: isAts ? null : [
                new("blkw_0u00b", "/model2/bridge/footbridge_03_blkw.pmd", "default", "white", "footbridge_wide", 16f, 15.1f, 29.1f, 13.4f, ["white"], ["default"], "walkway"),
                new("dlc_fr_147", "/model2/distribution/footbridge_01_fr.pmd", "default", "default", "footbridge_park", 4.5f, 3.6f, 1.8f, 8.0f, ["default"], ["default"], "walkway"),
                new("de_0v007", "/model2/props/street/subway_entrance_01_de.pmd", "var1", "default", "underpass", 11.5f, 6.5f, 12.5f, 19.0f, ["default"], ["var1"], "walkway"),
                new("0101y", "/model2/props/street/stairs_concrete_01_de.pmd", "default", "look01", "stairs", 9.8f, 3.1f, 17.9f, 7.7f, ["look01"], ["default"], "walkway"),
                new("ch_25002", "/model2/landmark/ch/goschenen_tunnel_entrance_ch.pmd", "default", "default", "tunnel_portal", 28f, 16.7f, 51.3f, 30.7f, ["default"], ["default"], "walkway"),
                new("tx_1e00a", "/asset/building/house/tx_car_shelter_2.pmd", "variant1", "default", "parking_structure", 5.5f, 3.7f, 7.3f, 7.6f, ["default"], ["variant1"], "walkway"),
            ],
            RoadDirt: isAts ? null : "ger37",
            TerrainParkGrass: isAts ? null : "77",
            TerrainCobblestone: isAts ? null : "dlc_balt_21",
            TerrainParkingAsphalt: isAts ? null : "blke_7",
            TerrainPlaygroundSand: isAts ? null : "187",
            SchemeWalkwayPavement: isAts ? null : "scheme37",
            SchemeWalkwayHex: isAts ? null : "scheme55",
            SchemeParkHedge: isAts ? null : "scheme16",
            SchemeFlowerHedge: isAts ? null : "scheme80",
            SchemePlanterHedge: isAts ? null : "dlc_no_44",
            SchemeParkFence: isAts ? null : "dlc_no_30",
            SchemeParkingRow: isAts ? null : "dlc_no_69",
            SchemeCoveredWalkway: isAts ? null : "dlc_no_146",
            SignTunnelDe: isAts ? null : "157",
            SignTunnelUk: isAts ? null : "441",
            SignCrosswalkDe: isAts ? null : "de_3",
            SignParkingDe: isAts ? null : "28",
            SignParkingUk: isAts ? null : "437",
            SignWalkwayDe: isAts ? null : "5g05k");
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
                || fn.Contains("mod_feldbinder")
                || fn.Contains("mod_volvo") || fn.Contains("mod_scania")
                || fn.Contains("base_vehicle") || fn.Contains("farmprops")
                || fn.Contains("forest_harvesting") || fn.Contains("sports"))
            {
                return false;
            }
            // Allow base.scs European rework buildings (mod_germany*, mod_switzerland*, mod_benelux*)
            // for model*.sii because VerifyBuildingModels strictly requires physical .pmd/.pmg presence in base.scs!
            if (!fn.StartsWith("model.", StringComparison.Ordinal)
                && (fn.Contains("mod_benelux") || fn.Contains("mod_switzerland") || fn.Contains("mod_germany")))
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

    private static readonly ConcurrentDictionary<string, AssetInspectionResult> InspectionCache = new(StringComparer.OrdinalIgnoreCase);

    private static List<string> ResolveGameArchivePaths(string installPath, string dlcMode)
    {
        var paths = new List<string>();
        foreach (var archiveName in ArchiveSearchOrder)
        {
            var ap = Path.Combine(installPath, archiveName);
            if (File.Exists(ap)) paths.Add(ap);
        }
        if (string.Equals(dlcMode, "owned", StringComparison.OrdinalIgnoreCase) && Directory.Exists(installPath))
        {
            foreach (var dlcPath in Directory.GetFiles(installPath, "dlc_*.scs").OrderBy(f => f, StringComparer.OrdinalIgnoreCase))
            {
                if (!OwnedMapDlcArchiveNames.Contains(Path.GetFileName(dlcPath))) continue;
                paths.Add(dlcPath);
            }
        }
        return paths;
    }

    private static string BuildArchiveStamp(string installPath, string dlcMode, string target)
    {
        var sb = new StringBuilder();
        sb.Append("v071|").Append(installPath.ToLowerInvariant()).Append('|').Append(dlcMode.ToLowerInvariant()).Append('|').Append(target.ToLowerInvariant());
        var defPath = Path.Combine(installPath, "def.scs");
        var allPaths = new List<string>();
        if (File.Exists(defPath)) allPaths.Add(defPath);
        allPaths.AddRange(ResolveGameArchivePaths(installPath, dlcMode));
        foreach (var p in allPaths.OrderBy(x => Path.GetFileName(x), StringComparer.OrdinalIgnoreCase))
        {
            if (!File.Exists(p)) continue;
            var fi = new FileInfo(p);
            sb.Append('|').Append(Path.GetFileName(p).ToLowerInvariant()).Append(':').Append(fi.Length).Append(':').Append(fi.LastWriteTimeUtc.Ticks);
        }
        return sb.ToString();
    }

    private static string GetBuildingsDiskCachePath(string stamp)
    {
        var hash = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(stamp)))[..16].ToLowerInvariant();
        var root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "WorldForge", "cache");
        return Path.Combine(root, $"scs_buildings_v071_{hash}.json");
    }

    private static bool IsValidCachedBuildingAsset(VerifiedModelAsset? b, List<IHashFsReader> readers)
    {
        if (b is null) return false;
        if (string.IsNullOrWhiteSpace(b.Token) || string.IsNullOrWhiteSpace(b.ModelDesc)
            || string.IsNullOrWhiteSpace(b.Variant) || string.IsNullOrWhiteSpace(b.Look)
            || string.IsNullOrWhiteSpace(b.Category))
            return false;
        if (!float.IsFinite(b.MaxRadiusM) || b.MaxRadiusM < 0.25f || b.MaxRadiusM > 250f) return false;
        if (!float.IsFinite(b.HeightM) || b.HeightM < 0.5f || b.HeightM > 350f) return false;
        if (!float.IsFinite(b.WidthM) || b.WidthM < 0.5f || b.WidthM > 400f) return false;
        if (!float.IsFinite(b.DepthM) || b.DepthM < 0.5f || b.DepthM > 400f) return false;
        if (b.AllLooks is not null && (b.AllLooks.Count == 0 || b.AllLooks.Any(string.IsNullOrWhiteSpace))) return false;
        if (b.AllVariants is not null && (b.AllVariants.Count == 0 || b.AllVariants.Any(string.IsNullOrWhiteSpace))) return false;
        var rel = b.ModelDesc.TrimStart('/');
        return readers.Any(r => r.EntryExists(rel) == EntryType.File);
    }

    private static List<VerifiedModelAsset>? TryLoadBuildingsDiskCache(string stamp, List<IHashFsReader> readers)
    {
        try
        {
            var path = GetBuildingsDiskCachePath(stamp);
            if (!File.Exists(path)) return null;
            var list = JsonSerializer.Deserialize<List<VerifiedModelAsset>>(File.ReadAllText(path));
            if (list is null || list.Count < 20) return null;
            foreach (var item in list)
            {
                if (!IsValidCachedBuildingAsset(item, readers)) return null;
            }
            return list;
        }
        catch
        {
            return null;
        }
    }

    private static void TrySaveBuildingsDiskCache(string stamp, List<VerifiedModelAsset> buildings)
    {
        if (buildings.Count < 20) return;
        try
        {
            var path = GetBuildingsDiskCachePath(stamp);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            var tmp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(buildings));
            File.Move(tmp, path, overwrite: true);
        }
        catch { }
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

        var archiveStamp = BuildArchiveStamp(probe.InstallPath, dlcMode, target);
        if (InspectionCache.TryGetValue(archiveStamp, out var cachedResult))
        {
            return cachedResult;
        }

        var roadLooks = new List<string>();
        var lanedRoadLooks = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var roadTemplatePaths = new Dictionary<string, (string? RightPmd, string? LeftPmd)>(StringComparer.OrdinalIgnoreCase);
        var verifiedCompanyTokens = new List<string>();
        var candidateModels = new List<(string Token, string ModelDesc, int Priority)>();
        var candidatePrefabs = new List<(string Token, string PpdPath, string PmdPath, int Priority)>();
        var countryIds = new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase);
        var countryIdToIso = new Dictionary<byte, string>();

        string? terrainGrass = null;
        string? terrainMeadow = null;
        string? terrainFarmland = null;
        string? terrainRock = null;
        string? terrainUrban = null;
        string? terrainUrbanTiles = null;
        string? terrainDesert = null;
        string? terrainSnow = null;
        string? terrainWater = null;
        string? vegetationForest = null;
        string? railingGuardrail = null;
        string? railingBridge = null;
        bool hasRailing140 = false;
        bool hasRailing13 = false;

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
                    var isoMatch = Regex.Match(cText, @"iso_country_code\s*:\s*([a-zA-Z0-9_]+)");
                    var cName = Path.GetFileNameWithoutExtension(cf);
                    if (idMatch.Success && byte.TryParse(idMatch.Groups[1].Value, out var cid) && !string.IsNullOrWhiteSpace(cName))
                    {
                        countryIds[cName] = cid;
                        if (isoMatch.Success)
                            countryIdToIso[cid] = isoMatch.Groups[1].Value.ToLowerInvariant();
                    }
                }
            }

            // Discover verified base-game company tokens that support the warehouse depot prefab
            string[] preferredCompanies = isAts
                ? ["walbert", "sellgoods", "eddy", "charged", "bitumen"]
                : ["eurogoodies", "stokes", "posped", "tradeaux", "transinet"];
            foreach (var comp in preferredCompanies)
            {
                if (defReader.EntryExists($"def/company/{comp}.sui") == EntryType.File)
                {
                    verifiedCompanyTokens.Add(comp);
                }
            }

            if (defReader.EntryExists("def/world") == EntryType.Directory)
            {
                var dir = defReader.GetDirectoryListing("def/world");
                var files = dir.Files.OrderBy(f => f, StringComparer.OrdinalIgnoreCase).ToList();

                // 1. Road looks: prefer universal_roads template, never legacy look0..N, and REQUIRE traffic lanes!
                //    (Sidewalks such as un11_sw have zero lanes_left/lanes_right and break ETS2 GPS routing.)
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
                    foreach (Match m in RoadLookBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        var body = m.Groups[2].Value;
                        var isBaseGerRoad = !isAts && tok is "ger1" or "ger4" or "ger7" or "ger29" or "ger11" or "ger14" or "ger37";
                        if (!isBaseGerRoad && IsDlcToken(tok, isAts, strictBase)) continue;
                        if (tok.Contains("spec", StringComparison.OrdinalIgnoreCase)
                            || tok.Contains("_in", StringComparison.OrdinalIgnoreCase)
                            || tok.Contains("tdai", StringComparison.OrdinalIgnoreCase)
                            || tok.EndsWith("_sw", StringComparison.OrdinalIgnoreCase))
                            continue;
                        var hasTrafficLanes = body.Contains("lanes_left", StringComparison.OrdinalIgnoreCase)
                            || body.Contains("lanes_right", StringComparison.OrdinalIgnoreCase);
                        var nm = NameFieldRegex.Match(body).Groups[1].Value;
                        if (!hasTrafficLanes
                            || nm.Contains("DO NOT USE", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("sidewalk", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("invis", StringComparison.OrdinalIgnoreCase)
                            || nm.Contains("tram", StringComparison.OrdinalIgnoreCase))
                            continue;
                        if (!LegacyLookRegex.IsMatch(tok))
                        {
                            lanedRoadLooks.Add(tok);
                            if (!roadLooks.Contains(tok))
                            {
                                roadLooks.Add(tok);
                            }
                            if (!roadTemplatePaths.ContainsKey(tok))
                            {
                                var rM = TemplateRightRegex.Match(body);
                                var lM = TemplateLeftRegex.Match(body);
                                roadTemplatePaths[tok] = (
                                    rM.Success ? rM.Groups[1].Value : null,
                                    lM.Success ? lM.Groups[1].Value : null);
                            }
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
                        if (terrainUrbanTiles is null
                            && (tok.Equals("151", StringComparison.OrdinalIgnoreCase)
                                || tok.Equals("share_545", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("asphalt tiles eu 01", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("artificial tiles 11 01", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("sidewalk tiles", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainUrbanTiles = tok;
                        }
                        if (terrainDesert is null
                            && (tok.Equals("share_570", StringComparison.OrdinalIgnoreCase)
                                || tok.Equals("3", StringComparison.OrdinalIgnoreCase)
                                || nm.Contains("desert sandy soil", StringComparison.OrdinalIgnoreCase)
                                || nm.Equals("sand", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainDesert = tok;
                        }
                        if (terrainSnow is null
                            && (tok.Equals("11", StringComparison.OrdinalIgnoreCase)
                                || nm.Equals("snow", StringComparison.OrdinalIgnoreCase)))
                        {
                            terrainSnow = tok;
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
                        var body = m.Groups[2].Value;
                        var nm = NameFieldRegex.Match(body).Groups[1].Value;
                        if (nm.Contains("DNU", StringComparison.OrdinalIgnoreCase)) continue;
                        if (!isAts && tok.Equals("140", StringComparison.OrdinalIgnoreCase))
                        {
                            hasRailing140 = true;
                        }
                        if (!isAts && tok.Equals("13", StringComparison.OrdinalIgnoreCase))
                        {
                            hasRailing13 = true;
                        }
                        if (railingGuardrail is null && (nm.Contains("guard", StringComparison.OrdinalIgnoreCase) || nm.Contains("crash", StringComparison.OrdinalIgnoreCase) || nm.Contains("barrier", StringComparison.OrdinalIgnoreCase) || body.Contains("crash_barrier", StringComparison.OrdinalIgnoreCase)))
                        {
                            railingGuardrail = tok;
                        }
                        if (railingBridge is null && (nm.Contains("bridge", StringComparison.OrdinalIgnoreCase) || body.Contains("/bridge/", StringComparison.OrdinalIgnoreCase)))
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

                // 6. Candidate building models: unlock ALL physically-present base.scs European & global buildings
                //    (Germany/Switzerland/Benelux/Austria/France/Italy/Baltics/Balkans/Iberia reworked base models
                //    plus model.sii & model.stable.sii). VerifyBuildingModels strictly requires physical .pmd/.pmg
                //    presence inside the opened archives (zero DLC dependency in "base" mode!).
                var modelFiles = files
                    .Where(f => Path.GetFileName(f).StartsWith("model", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("dlc_xmas", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_xmas", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_academy", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_polar_circle", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_iceland", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("base_vehicle", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("farmprops", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("forest_harvesting", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("sports", StringComparison.OrdinalIgnoreCase)
                             && !(!isAts && f.Contains("base_share", StringComparison.OrdinalIgnoreCase)))
                    .OrderBy(f =>
                    {
                        var fn = Path.GetFileName(f);
                        if (fn.Contains("mod_germany", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Contains("mod_switzerland", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Contains("mod_benelux", StringComparison.OrdinalIgnoreCase)) return 0;
                        if (fn.Equals("model.stable.sii", StringComparison.OrdinalIgnoreCase)) return 1;
                        if (fn.Equals("model.sii", StringComparison.OrdinalIgnoreCase)) return 2;
                        if (fn.Contains("base_share", StringComparison.OrdinalIgnoreCase)) return 4;
                        return 3;
                    })
                    .ToList();

                foreach (var file in modelFiles)
                {
                    var fn = Path.GetFileName(file);
                    var isModernBaseReskin = !isAts && (fn.Contains("mod_germany", StringComparison.OrdinalIgnoreCase)
                        || fn.Contains("mod_switzerland", StringComparison.OrdinalIgnoreCase)
                        || fn.Contains("mod_benelux", StringComparison.OrdinalIgnoreCase));
                    var prio = isModernBaseReskin ? 0
                        : fn.Equals("model.stable.sii", StringComparison.OrdinalIgnoreCase) ? 1
                        : fn.Equals("model.sii", StringComparison.OrdinalIgnoreCase) ? 2
                        : 3;
                    var text = Encoding.UTF8.GetString(defReader.Extract(file)[0]);
                    foreach (Match m in ModelDefBlockRegex.Matches(text))
                    {
                        var tok = m.Groups[1].Value;
                        if (IsDlcToken(tok, isAts, strictBaseMode: false)) continue;
                        var body = m.Groups[2].Value;
                        var descMatch = ModelDescRegex.Match(body);
                        if (!descMatch.Success) continue;
                        var desc = descMatch.Groups[1].Value;
                        if (!IsBuildingPath(desc, isAts)) continue;
                        // Prioritize crisp modern /model2/building/ and /model/building/ assets over /asset/building/
                        var descPrio = desc.StartsWith("/model2/building/", StringComparison.OrdinalIgnoreCase) ? prio
                            : desc.StartsWith("/model/building/", StringComparison.OrdinalIgnoreCase) ? prio + 1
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

        // Collect candidate sign tokens -> model_desc from def/world/sign*.sii, active building_scheme definitions,
        // and base-verified living movers (pedestrians, cyclists, trains, boats) + editable sign templates!
        var candidateSigns = new Dictionary<string, (string ModelDesc, string SignName)>(StringComparer.OrdinalIgnoreCase);
        var definedBuildingSchemes = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var definedBaseModels = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var candidateMovers = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var hasSignTemplSii = false;
        string? atsTunnelRailing = null;
        string? atsLampModel = null;
        string? atsDelineatorModel = null;

        try
        {
            using var defReader = HashFsReader.Open(defPath);
            if (defReader.EntryExists("def/sign/templates.sii") == EntryType.File)
            {
                var tmplTxt = Encoding.UTF8.GetString(defReader.Extract("def/sign/templates.sii")[0]);
                hasSignTemplSii = tmplTxt.Contains("s_w_citypart", StringComparison.OrdinalIgnoreCase)
                    && tmplTxt.Contains("city_start_b", StringComparison.OrdinalIgnoreCase)
                    && tmplTxt.Contains("city_start_g", StringComparison.OrdinalIgnoreCase);
            }
            if (defReader.EntryExists("def/world") == EntryType.Directory)
            {
                var worldFiles = defReader.GetDirectoryListing("def/world").Files;
                // Index ALL active base-game model_def tokens -> model_desc from def.scs (zero paid DLCs)
                // so curated props, landmarks, parked cars, furniture & waterfront models are strictly verified
                // against BOTH active base definitions AND physical .pmd/.pmg archive files!
                var allDefModelFiles = worldFiles
                    .Where(f => Path.GetFileName(f).StartsWith("model", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("dlc_xmas", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_xmas", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_academy", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_polar_circle", StringComparison.OrdinalIgnoreCase)
                             && !f.Contains("mod_iceland", StringComparison.OrdinalIgnoreCase))
                    .ToList();
                foreach (var dmf in allDefModelFiles)
                {
                    var dtxt = Encoding.UTF8.GetString(defReader.Extract(dmf)[0]);
                    foreach (Match dm in ModelDefBlockRegex.Matches(dtxt))
                    {
                        var md = ModelDescRegex.Match(dm.Groups[2].Value);
                        if (md.Success) definedBaseModels.TryAdd(dm.Groups[1].Value, md.Groups[1].Value.Replace('\\', '/'));
                    }
                }
                var moverFiles = worldFiles
                    .Where(f => Path.GetFileName(f).StartsWith("mover", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .ToList();
                var moverDefRx = new Regex(@"mover_model\s*:\s*mover\.([a-zA-Z0-9_]+)\s*\{([^}]+)\}", RegexOptions.Singleline | RegexOptions.Compiled);
                foreach (var mvf in moverFiles)
                {
                    var mtxt = Encoding.UTF8.GetString(defReader.Extract(mvf)[0]);
                    foreach (Match mvm in moverDefRx.Matches(mtxt))
                    {
                        var md = ModelDescRegex.Match(mvm.Groups[2].Value);
                        if (md.Success) candidateMovers.TryAdd(mvm.Groups[1].Value, md.Groups[1].Value);
                    }
                }
                var schemeFiles = worldFiles
                    .Where(f => Path.GetFileName(f).StartsWith("building_scheme", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .ToList();
                var schemeDefRx = new Regex(@"building_scheme\s*:\s*bld_scheme\.([a-zA-Z0-9_]+)", RegexOptions.Compiled);
                foreach (var bsf in schemeFiles)
                {
                    var btxt = Encoding.UTF8.GetString(defReader.Extract(bsf)[0]);
                    foreach (Match bm in schemeDefRx.Matches(btxt))
                        definedBuildingSchemes.Add(bm.Groups[1].Value);
                }

                var signFiles = worldFiles
                    .Where(f => Path.GetFileName(f).StartsWith("sign", StringComparison.OrdinalIgnoreCase)
                             && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                             && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                    .ToList();
                foreach (var sf in signFiles)
                {
                    var stxt = Encoding.UTF8.GetString(defReader.Extract(sf)[0]);
                    foreach (Match sm in SignModelBlockRegex.Matches(stxt))
                    {
                        var stok = sm.Groups[1].Value;
                        var sbody = sm.Groups[2].Value;
                        var md = ModelDescRegex.Match(sbody);
                        if (!md.Success) continue;
                        var desc = md.Groups[1].Value;
                        var nmM = Regex.Match(sbody, @"sign_name\s*:\s*""([^""]+)""");
                        var nm = nmM.Success ? nmM.Groups[1].Value : "";
                        candidateSigns.TryAdd(stok, (desc, nm));
                        if (isAts && sbody.Contains("road_model: true", StringComparison.OrdinalIgnoreCase))
                        {
                            if (atsLampModel is null && (desc.Contains("lamp", StringComparison.OrdinalIgnoreCase) || nm.Contains("lamp", StringComparison.OrdinalIgnoreCase)))
                                atsLampModel = stok;
                            if (atsDelineatorModel is null && (desc.Contains("post", StringComparison.OrdinalIgnoreCase) || desc.Contains("delineator", StringComparison.OrdinalIgnoreCase)))
                                atsDelineatorModel = stok;
                        }
                    }
                }
                if (isAts)
                {
                    var railFiles = defReader.GetDirectoryListing("def/world").Files
                        .Where(f => Path.GetFileName(f).StartsWith("railing", StringComparison.OrdinalIgnoreCase)
                                 && f.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                                 && IsAllowedSiiFileForMode(f, dlcMode, isAts))
                        .ToList();
                    foreach (var rf in railFiles)
                    {
                        var rtxt = Encoding.UTF8.GetString(defReader.Extract(rf)[0]);
                        foreach (Match rm in RailingBlockRegex.Matches(rtxt))
                        {
                            if (atsTunnelRailing is null && rm.Groups[2].Value.Contains("tunnel: true", StringComparison.OrdinalIgnoreCase))
                                atsTunnelRailing = rm.Groups[1].Value;
                        }
                    }
                }
            }
        }
        catch { }

        // Open base.scs, base_map.scs, base_share.scs, base_vehicle.scs (+ installed map DLCs in "owned" mode) ONCE
        // baseReaders is tracked per-archive during open so skipped unreadable archives can never shift DLC readers in!
        var (readers, baseReaders) = OpenGameArchives(probe.InstallPath, dlcMode);
        List<VerifiedModelAsset> verifiedBuildings;
        VerifiedPrefabAsset? prefabGarage;
        VerifiedPrefabAsset? prefabService;
        VerifiedPrefabAsset? prefabDealer = null;
        string? dealerBrand = null;
        VerifiedPrefabAsset? prefabCross4;
        VerifiedPrefabAsset? prefabCross3;
        VerifiedPrefabAsset? prefabCross4Uk = null;
        VerifiedPrefabAsset? prefabCross3Uk = null;
        VerifiedPrefabAsset? prefabRound2x2Uk = null;
        VerifiedPrefabAsset? prefabCross2x2_4;
        VerifiedPrefabAsset? prefabCross2x2_3;
        VerifiedPrefabAsset? prefabCross2x1_4;
        VerifiedPrefabAsset? prefabCross2x1_3;
        VerifiedPrefabAsset? prefabRound4;
        VerifiedPrefabAsset? prefabRound2x2_4;
        VerifiedPrefabAsset? prefabRound2x1_4;
        VerifiedPrefabAsset? prefabFork2To1;
        VerifiedPrefabAsset? prefabRound3;
        VerifiedPrefabAsset? prefabCompany;
        VerifiedPrefabAsset? prefabPort;
        VerifiedPrefabAsset? prefabPortCompact = null;
        VerifiedPrefabAsset? prefabBorder1Lane = null;
        VerifiedPrefabAsset? prefabBorder2Lane = null;
        VerifiedPrefabAsset? prefabGasStation;
        var urbanProps = new List<VerifiedModelAsset>();
        var landmarks = new List<VerifiedModelAsset>();
        var cornerBuildings = new List<VerifiedModelAsset>();
        var parkProps = new List<VerifiedModelAsset>();
        var walkwayStructures = new List<VerifiedModelAsset>();
        string? terrainParkGrass = null;
        string? terrainCobblestone = null;
        string? terrainParkingAsphalt = null;
        string? terrainPlaygroundSand = null;
        string? schemeWalkwayPavement = null;
        string? schemeWalkwayHex = null;
        string? schemeParkHedge = null;
        string? schemeFlowerHedge = null;
        string? schemePlanterHedge = null;
        string? schemeParkFence = null;
        string? schemeParkingRow = null;
        string? schemeCoveredWalkway = null;
        string? signTunnelDe = null;
        string? signTunnelUk = null;
        string? signCrosswalkDe = null;
        string? signParkingDe = null;
        string? signParkingUk = null;
        string? signWalkwayDe = null;
        var pedestrianMovers = new List<string>();
        var cyclistMovers = new List<string>();
        var trainMovers = new List<string>();
        var boatMovers = new List<string>();
        var hasEditableStreetSigns = false;
        var parkedCars = new List<VerifiedModelAsset>();
        var streetFurnitureModels = new List<VerifiedModelAsset>();
        var waterfrontProps = new List<VerifiedModelAsset>();
        VerifiedModelAsset? treeGrateModel = null;
        var alpineMountainModels = new List<VerifiedModelAsset>();
        var verifiedBaseTreePmds = new Dictionary<string, List<VerifiedBaseTreeAsset>>(StringComparer.OrdinalIgnoreCase);
        var roadStyles = new Dictionary<string, VerifiedRoadTemplateStyle>(StringComparer.OrdinalIgnoreCase);
        var universalSafeCountryIds = new HashSet<byte>();
        var verifiedSignTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        string? edgeSidewalk = null;
        string? edgeSidewalkLook = null;
        string? edgeCurb = null;
        string? edgeCurbLook = null;
        string? edgeShoulder = null;
        string? edgeShoulderAsphalt = null;
        string? edgeBridgeCurb = null;
        string? edgeGerSidewalk = null;
        string? edgeGerCurb = null;
        string? edgeGerShoulder = null;
        string? edgeGerShoulderAsphalt = null;
        string? edgeGerDrain = null;
        string? roadModelLamp = null;
        string? roadModelDelineator = null;
        string? cornerSidewalk = null;
        string? cornerCurb = null;
        string? cornerShoulder = null;
        string? cornerCurb2x2 = null;
        string? railingTunnel1Lane = null;
        string? railingTunnel2Lane = null;
        string? speedSignUrban30 = null;
        string? speedSignUrban50 = null;
        string? speedSignRural90 = null;

        try
        {
            verifiedBuildings = TryLoadBuildingsDiskCache(archiveStamp, readers) ?? VerifyBuildingModels(readers, orderedModels);
            TrySaveBuildingsDiskCache(archiveStamp, verifiedBuildings);

            // Prefer non-deprecated Garage Medium 01 (43001) on ETS2, falling back to 43002
            prefabGarage = VerifyKnownPrefab(readers, prefabCache, "43001", "/prefab/garage_player/garage_medium_01.ppd", "/prefab/garage_player/garage_medium_01.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["garage_player", "garage_small"] : ["garage_medium_01", "garage_small_01", "garage_player"])
                ?? VerifyKnownPrefab(readers, prefabCache, "43002", "/prefab/garage_player/garage_small_01.ppd", "/prefab/garage_player/garage_small_01.pmd", !isAts);

            // Prefer modern base.scs service prefab dlc_it_170 (service_01_it.ppd, zero DLC required, used in base Germany):
            // its Node[1] at (15.0, +31.4) sits dead-center in the open guardrail entrance gap, whereas legacy prefab.39's
            // Node[0] at (27.1, +15.8) lies 15.6m behind the perimeter guardrail!
            prefabService = VerifyKnownPrefab(readers, prefabCache, "dlc_it_170", "/prefab2/service/service_01_it.ppd", "/prefab2/service/service_01_it.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "39", "/prefab/service/service.ppd", "/prefab/service/service.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["service_01_it", "prefab/service/service.ppd", "service/service"], excludeKeywords: ["_poc", "/poc", "_uk"]);

            // Prefer 1-lane base-game road gas station (prefab.59, maxIn=1, maxOut=1) so un11/un11_nar connections
            // NEVER trigger ETS2's '[traffic] Unable to determine output road lane 3' mismatch (prefab.46 is 3-lane highway!)
            prefabGasStation = VerifyKnownPrefab(readers, prefabCache, "59", "/prefab/gas_small_road/gasstation_small_road.ppd", "/prefab/gas_small_road/gasstation_small_road.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "25", "/prefab/gas/gas_station.ppd", "/prefab/gas/gas_station.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    ["gasstation_small_road", "gas_small_road", "gas_station", "gasstation", "fuel_station"],
                    excludeKeywords: ["_poc", "/poc", "_uk", "company", "fork", "mirrored", "construction", "gate", "toll", "gasstation_small.ppd"]);

            // Prefer base-game German rework 1x1 crossroads (mod_ger_63 / mod_ger_67) on ETS2:
            // both live in base.scs / prefab.sii (zero DLC required) and natively use tr_sem_prof.cr_1x1
            // (tr_sem_mdl.single), which spawns working red/yellow/green traffic lights across ALL EU countries
            // with zero 'sng_r' or 'No suitable semaphore locator' errors!
            prefabCross4 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_63", "/prefab2/cross_temp/ger/ger_r1_x_r1_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r1_x_r1_narrow_tmpl.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "un_14004", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.ppd", "/prefab2/cross_temp/un/un_cross_1-1_x_1-1.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["cross_temp/us", "cross_1-1_x_1-1", "cross"] : ["ger_r1_x_r1_narrow_tmpl", "un_cross_1-1_x_1-1", "cross_1-1_x_1-1", "cross"],
                    excludeKeywords: ["_poc", "port", "gate", "dock", "toll"]);

            prefabCross3 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_67", "/prefab2/cross_temp/ger/ger_r1_x_r1_t_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r1_x_r1_t_narrow_tmpl.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "un_14009", "/prefab2/cross_temp/un/un_cross_1-1_t_1-1.ppd", "/prefab2/cross_temp/un/un_cross_1-1_t_1-1.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["cross_1-1_t_1-1", "fork_1-1_t_1-1"] : ["ger_r1_x_r1_t_narrow_tmpl", "un_cross_1-1_t_1-1", "cross_1-1_t_1-1"],
                    excludeKeywords: ["_poc", "port", "gate", "dock", "toll", "invis", "dirt"]);

            // Base-game Brand Truck Dealer (Node[1] front street entrance, Look=default, Variant=var1 on ETS2)
            if (!isAts)
            {
                (string Tok, string Brand, string Ppd, string Pmd)[] etsDealers =
                [
                    ("dealer20", "volvo", "/prefab2/truck_dealer/volvo/volvo_truck_dealer_small.ppd", "/prefab2/truck_dealer/volvo/volvo_truck_dealer_small.pmd"),
                    ("dealer16", "scania", "/prefab2/truck_dealer/scania/scania_truck_dealer_small.ppd", "/prefab2/truck_dealer/scania/scania_truck_dealer_small.pmd"),
                    ("dealer12", "man", "/prefab2/truck_dealer/man/man_truck_dealer_small.ppd", "/prefab2/truck_dealer/man/man_truck_dealer_small.pmd"),
                    ("dealer24", "mercedes", "/prefab2/truck_dealer/mb/mb_truck_dealer_small.ppd", "/prefab2/truck_dealer/mb/mb_truck_dealer_small.pmd"),
                    ("dealer4", "daf", "/prefab2/truck_dealer/daf/daf_truck_dealer_small.ppd", "/prefab2/truck_dealer/daf/daf_truck_dealer_small.pmd"),
                    ("dealer32", "renault", "/prefab2/truck_dealer/renault/renault_truck_dealer_small.ppd", "/prefab2/truck_dealer/renault/renault_truck_dealer_small.pmd"),
                    ("dealer8", "iveco", "/prefab2/truck_dealer/iveco/iveco_truck_dealer_small.ppd", "/prefab2/truck_dealer/iveco/iveco_truck_dealer_small.pmd"),
                ];
                foreach (var d in etsDealers)
                {
                    prefabDealer = VerifyKnownPrefab(readers, prefabCache, d.Tok, d.Ppd, d.Pmd, true);
                    if (prefabDealer is not null)
                    {
                        dealerBrand = d.Brand;
                        break;
                    }
                }
            }
            else
            {
                prefabDealer = FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    ["kenworth_dealer", "peterbilt_dealer", "volvo_dealer", "freightliner_dealer", "truck_dealer_small", "truck_dealer"],
                    excludeKeywords: ["_poc", "company"]);
                if (prefabDealer is not null)
                {
                    var pLower = prefabDealer.PpdPath.ToLowerInvariant();
                    dealerBrand = pLower.Contains("kenworth") ? "kenworth"
                        : pLower.Contains("peterbilt") ? "peterbilt"
                        : pLower.Contains("freightliner") ? "freightliner"
                        : pLower.Contains("westernstar") ? "westernstar"
                        : pLower.Contains("intnational") || pLower.Contains("international") ? "intnational"
                        : pLower.Contains("mack") ? "mack"
                        : pLower.Contains("volvo") ? "volvo"
                        : null;
                }
            }

            // UK Left-Hand Traffic (LHD) crossroads & roundabout in base.scs for UK/IE/JP/SG/AU regions
            if (!isAts)
            {
                prefabCross4Uk = VerifyKnownPrefab(readers, prefabCache, "259", "/prefab/cross/road1_x_road1_sidewalk_all_4m_uk.ppd", "/prefab/cross/road1_x_road1_sidewalk_all_4m_uk.pmd", true)
                    ?? VerifyKnownPrefab(readers, prefabCache, "24uk", "/prefab/cross/road1_x_road1_uk.ppd", "/prefab/cross/road1_x_road1_uk.pmd", true);
                prefabCross3Uk = VerifyKnownPrefab(readers, prefabCache, "19uk", "/prefab/cross/road1_x_road1_t_sidewalk_all_uk.ppd", "/prefab/cross/road1_x_road1_t_sidewalk_all_uk.pmd", true)
                    ?? VerifyKnownPrefab(readers, prefabCache, "22uk", "/prefab/cross/road1_x_road1_t_uk.ppd", "/prefab/cross/road1_x_road1_t_uk.pmd", true);
                prefabRound2x2Uk = VerifyKnownPrefab(readers, prefabCache, "217", "/prefab/cross/r2xr2_sw_roundabout_uk.ppd", "/prefab/cross/r2xr2_sw_roundabout_uk.pmd", true);
            }

            // Base-game German rework 2x2 multi-lane crossroads (mod_ger_53 / mod_ger_88) on ETS2,
            // or verified US 2x2 / 2x1 / fork multi-lane junctions on ATS
            prefabCross2x2_4 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_53", "/prefab2/cross_temp/ger/ger_r2_x_r2_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r2_x_r2_narrow_tmpl.pmd", !isAts)
                ?? (isAts ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["cross_2-2_x_2-2", "2-2_x_2-2", "r2_x_r2"], excludeKeywords: ["_poc", "dirt", "gate", "toll"]) : null);
            prefabCross2x2_3 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_88", "/prefab2/cross_temp/ger/ger_r2_x_r2_t_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r2_x_r2_t_narrow_tmpl.pmd", !isAts)
                ?? (isAts ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["cross_2-2_t_2-2", "2-2_t_2-2", "r2_x_r2_t"], excludeKeywords: ["_poc", "dirt", "gate", "toll"]) : null);

            // Base-game German rework 2x1 mixed boulevard x side-street junctions & roundabout (mod_ger_49 / 75 / 50):
            // seamlessly bridge 4-lane boulevards (un22) directly into 2-lane streets (un11/un11_nar) with 0 lane mismatches!
            prefabCross2x1_4 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_49", "/prefab2/cross_temp/ger/ger_r2_x_r1_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r2_x_r1_narrow_tmpl.pmd", !isAts)
                ?? (isAts ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["cross_2-2_x_1-1", "2-2_x_1-1", "r2_x_r1"], excludeKeywords: ["_poc", "dirt", "gate", "toll", "_t_"]) : null);
            prefabCross2x1_3 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_75", "/prefab2/cross_temp/ger/ger_r2_x_r1_t_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r2_x_r1_t_narrow_tmpl.pmd", !isAts)
                ?? (isAts ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["cross_2-2_t_1-1", "2-2_t_1-1", "r2_x_r1_t"], excludeKeywords: ["_poc", "dirt", "gate", "toll"]) : null);
            prefabRound2x1_4 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_50", "/prefab2/cross_temp/ger/ger_r2_x_r1_sw_round_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r2_x_r1_sw_round_narrow_tmpl.pmd", !isAts);
            prefabFork2To1 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_8", "/prefab2/fork_temp/ger/ger_fork_r2_x_r1_short_tmpl.ppd", "/prefab2/fork_temp/ger/ger_fork_r2_x_r1_short_tmpl.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "ch_4200y", "/prefab2/fork_temp/ger/ger_fork_r2_x_r1_short_tmpl_v02.ppd", "/prefab2/fork_temp/ger/ger_fork_r2_x_r1_short_tmpl_v02.pmd", !isAts)
                ?? (isAts ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["fork_2-2_x_1-1", "fork_r2_x_r1", "us_fork_2"], excludeKeywords: ["_poc", "dirt"]) : null);

            // Prefer base-game German rework roundabouts with built-in tiled sidewalks & crosswalks!
            prefabRound4 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_65", "/prefab2/cross_temp/ger/ger_r1_x_r1_sw_round_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r1_x_r1_sw_round_narrow_tmpl.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "un_14001", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_x_1-1_40m.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["round_1-1_x_1-1", "roundabout"] : ["ger_r1_x_r1_sw_round_narrow_tmpl", "un_round_1-1_x_1-1", "round_1-1_x_1-1"],
                    excludeKeywords: ["_poc", "port", "gate"]);

            prefabRound2x2_4 = VerifyKnownPrefab(readers, prefabCache, "mod_ger_54", "/prefab2/cross_temp/ger/ger_r2_x_r2_sw_round_narrow_tmpl.ppd", "/prefab2/cross_temp/ger/ger_r2_x_r2_sw_round_narrow_tmpl.pmd", !isAts);

            prefabRound3 = VerifyKnownPrefab(readers, prefabCache, "un_14002", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.ppd", "/prefab2/round_temp/un/un_round_1-1_t_1-1_40m.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["round_1-1_t_1-1", "fork_1-1_t_1-1"] : ["un_round_1-1_t_1-1", "round_1-1_t_1-1"],
                    excludeKeywords: ["_poc", "port", "gate"]);

            // Prefer non-deprecated modern base-game depot at_0j005 (grocery warehouse 01 at, open driveway at Node[1])
            // over deprecated prefab.31 ('XXX_DO_NOT_USE_XXX tradeaux', whose perimeter fence blocks Node[0]!).
            prefabCompany = VerifyKnownPrefab(readers, prefabCache, "at_0j005", "/prefab2/depot/grocery_warehouse/grocery_warehouse_01_at.ppd", "/prefab2/depot/grocery_warehouse/grocery_warehouse_01_at.pmd", !isAts)
                ?? VerifyKnownPrefab(readers, prefabCache, "31", "/prefab/tradeaux_warehouse/tradeaux.ppd", "/prefab/tradeaux_warehouse/tradeaux.pmd", !isAts)
                ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                    isAts ? ["walbert_warehouse", "sellplan", "warehouse"] : ["grocery_warehouse_01_at", "tradeaux_warehouse", "tradeaux", "warehouse"],
                    excludeKeywords: ["_poc", "gate"])
                ?? VerifyKnownPrefab(readers, prefabCache, "wh_01", "/prefab/walbert_warehouse/walbert_warehouse.ppd", "/prefab/walbert_warehouse/walbert_warehouse.pmd", isAts);

            string[] portExclusions = ["/gate", "gate_", "ticket", "toll", "booth", "airport", "support", "construction_dock", "invis_", "cross_temp", "_poc", "/poc", "_uk"];
            prefabPort = isAts
                ? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache, ["ferry_port", "harbor", "harbour", "ferry", "port_"], excludeKeywords: portExclusions)
                : (VerifyKnownPrefab(readers, prefabCache, "191", "/prefab/amsterdam_port/amsterdam_port.ppd", "/prefab/amsterdam_port/amsterdam_port.pmd", true)
                    ?? FindAndVerifyPrefab(readers, orderedPrefabs, prefabCache,
                        ["amsterdam_port", "port_calais", "ferry_port", "port_tyne", "/port/", "/ports/", "harbour", "harbor"],
                        excludeKeywords: portExclusions));

            if (!isAts)
            {
                // Compact base.scs ferry pier prefabs (zero DLC required) for narrow bays and coastal towns
                prefabPortCompact = VerifyKnownPrefab(readers, prefabCache, "dlc_no_39", "/prefab2/ports/ferry1_sc.ppd", "/prefab2/ports/ferry1_sc.pmd", true)
                    ?? VerifyKnownPrefab(readers, prefabCache, "ferry_4f001", "/prefab2/ports/ferry_medium_01_gr.ppd", "/prefab2/ports/ferry_medium_01_gr.pmd", true)
                    ?? prefabPort;

                // Physical bidirectional 2-node inline border checkpoint prefabs (verified in base.scs, zero DLC required!)
                prefabBorder1Lane = VerifyKnownPrefab(readers, prefabCache, "blkw_2x004", "/prefab2/border_crossing/rs/generic/border_r1_01_rs_blkw.ppd", "/prefab2/border_crossing/rs/generic/border_r1_01_rs_blkw.pmd", true)
                    ?? VerifyKnownPrefab(readers, prefabCache, "dlc_balt_153", "/prefab2/border_crossing/border_small_road_01_func_balt.ppd", "/prefab2/border_crossing/border_small_road_01_func_balt.pmd", true);
                prefabBorder2Lane = VerifyKnownPrefab(readers, prefabCache, "de_2x00a", "/prefab2/tollgate/de/tollgate_hw2_01_de.ppd", "/prefab2/tollgate/de/tollgate_hw2_01_de.pmd", true)
                    ?? VerifyKnownPrefab(readers, prefabCache, "blkw_2x002", "/prefab2/border_crossing/hr/generic/border_hw2_01_hr_blkw.ppd", "/prefab2/border_crossing/hr/generic/border_hw2_01_hr_blkw.pmd", true)
                    ?? VerifyKnownPrefab(readers, prefabCache, "94", "/prefab/border/de_at_3/de_at_03.ppd", "/prefab/border/de_at_3/de_at_03.pmd", true);
            }

            // Verify real PMD looks & variants for all candidate + core German rework & universal road looks
            var styleTargets = roadLooks.Take(40)
                .Concat(["ger14", "ger11", "ger29", "ger7", "ger1", "ger4", "ger37", "un33_2m", "un22_2m", "un22", "un11", "un11_nar", "un11_min", "un11_bridge"])
                .Distinct(StringComparer.OrdinalIgnoreCase);
            foreach (var tok in styleTargets)
            {
                if (!roadTemplatePaths.TryGetValue(tok, out var paths)) continue;
                var rightStyle = TryReadPmdStyle(readers, paths.RightPmd, tok);
                var leftStyle = TryReadPmdStyle(readers, paths.LeftPmd, tok);
                if (rightStyle.HasValue)
                {
                    roadStyles[tok] = new VerifiedRoadTemplateStyle(
                        tok,
                        rightStyle.Value.Look,
                        rightStyle.Value.Variant,
                        leftStyle?.Look,
                        leftStyle?.Variant,
                        "0");
                }
            }

            // Verify base-game German rework & universal road edges (sidewalks, curbs, shoulders), roadside lamps/posts, corners & urban props
            if (!isAts)
            {
                if (readers.Any(r => r.EntryExists("road_template/ger/ger_sidewalk_15.pmd") == EntryType.File))
                    edgeGerSidewalk = "ger_sw_3m_a";
                if (readers.Any(r => r.EntryExists("road_template/ger/ger_curb_15.pmd") == EntryType.File))
                    edgeGerCurb = "ger_curb_15";
                if (readers.Any(r => r.EntryExists("road_template/ger/ger_shoulder_15.pmd") == EntryType.File))
                    edgeGerShoulder = "ger_sh_15";
                if (readers.Any(r => r.EntryExists("road_template/ger/ger_sh_asphalt_15.pmd") == EntryType.File))
                    edgeGerShoulderAsphalt = "ger_sh_as_15";
                if (readers.Any(r => r.EntryExists("road_template/ger/ger_drain_15.pmd") == EntryType.File))
                    edgeGerDrain = "ger_drain_15";

                if (readers.Any(r => r.EntryExists("road_template/un/road_edges/un_sidewalk_15.pmd") == EntryType.File))
                {
                    edgeSidewalk = "un_sw_15";
                    edgeSidewalkLook = "t00a_00a";
                }
                if (readers.Any(r => r.EntryExists("road_template/un/road_edges/un_curb_15.pmd") == EntryType.File))
                {
                    edgeCurb = "un_crb_15";
                    edgeCurbLook = "00a";
                }
                if (readers.Any(r => r.EntryExists("road_template/un/road_edges/un_shoulder_15.pmd") == EntryType.File))
                    edgeShoulder = "un_sh_15";
                if (readers.Any(r => r.EntryExists("road_template/un/road_edges/un_shoulder_asp_15.pmd") == EntryType.File))
                    edgeShoulderAsphalt = "un_shasp_15";
                if (readers.Any(r => r.EntryExists("road_template/un/road_edges/un_curb_special.pmd") == EntryType.File))
                    edgeBridgeCurb = "un_crb_spec";

                // Verify base-game urban streetscape props, landmarks, corner blocks, park/playground props,
                // walkway structures (footbridges, underpasses, stairs, tunnel portals), parked cars, furniture & waterfront
                // strictly against BOTH active base-game def.scs model_def entries AND physical .pmd/.pmg files!
                VerifiedModelAsset? TryVerifyCuratedModel(string tok, string path, string cat, float fallbackRad, string styleTag)
                {
                    if (!definedBaseModels.TryGetValue(tok, out var activeDefDesc) || string.IsNullOrWhiteSpace(activeDefDesc))
                        return null;
                    var resolvedDesc = activeDefDesc.Replace('\\', '/');
                    var rel = resolvedDesc.TrimStart('/');
                    var relPmg = Path.ChangeExtension(rel, ".pmg");
                    byte[]? pmdB = null;
                    byte[]? pmgB = null;
                    foreach (var r in baseReaders)
                    {
                        if (pmdB is null && r.EntryExists(rel) == EntryType.File) pmdB = r.Extract(rel)[0];
                        if (pmgB is null && r.EntryExists(relPmg) == EntryType.File) pmgB = r.Extract(relPmg)[0];
                    }
                    if (pmdB is null || pmgB is null) return null;
                    try
                    {
                        var pmd = Model.Load(pmdB, pmgB);
                        var looks = pmd.Looks.Select(l => l.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
                        var vars = pmd.Variants.Select(v => v.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
                        if (looks.Count == 0 || vars.Count == 0) return null;

                        float maxRad = fallbackRad, hM = 4f, wM = fallbackRad * 2f, dM = fallbackRad * 2f;
                        if (pmd.Parts.Count > 0)
                        {
                            float mnX = float.MaxValue, mxX = float.MinValue, mnY = float.MaxValue, mxY = float.MinValue, mnZ = float.MaxValue, mxZ = float.MinValue;
                            float maxAbsX = 0f, maxAbsZ = 0f;
                            var anyV = false;
                            foreach (var pt in pmd.Parts)
                                foreach (var pc in pt.Pieces)
                                    foreach (var v in pc.Vertices)
                                    {
                                        anyV = true;
                                        if (v.Position.X < mnX) mnX = v.Position.X; if (v.Position.X > mxX) mxX = v.Position.X;
                                        if (v.Position.Y < mnY) mnY = v.Position.Y; if (v.Position.Y > mxY) mxY = v.Position.Y;
                                        if (v.Position.Z < mnZ) mnZ = v.Position.Z; if (v.Position.Z > mxZ) mxZ = v.Position.Z;
                                        var ax = MathF.Abs(v.Position.X); var az = MathF.Abs(v.Position.Z);
                                        if (ax > maxAbsX) maxAbsX = ax; if (az > maxAbsZ) maxAbsZ = az;
                                    }
                            if (anyV)
                            {
                                wM = MathF.Max(0.5f, mxX - mnX);
                                hM = MathF.Max(0.5f, mxY - mnY);
                                dM = MathF.Max(0.5f, mxZ - mnZ);
                                maxRad = MathF.Max(0.5f, MathF.Sqrt(maxAbsX * maxAbsX + maxAbsZ * maxAbsZ));
                            }
                        }
                        return new VerifiedModelAsset(tok, resolvedDesc, vars[0], looks[0], cat, maxRad, hM, wM, dM, looks, vars, styleTag);
                    }
                    catch { return null; }
                }

                (string Tok, string Path, string Cat, float Rad)[] knownProps =
                [
                    ("1036", "/model/vegetation/tree/buk_tree_1_high_model.pmd", "tree_street", 4.5f),
                    ("1sc", "/model/vegetation/tree/sc_single_oak_tree.pmd", "tree_park", 8.5f),
                    ("122", "/model/vegetation/tree/single_oak_tree.pmd", "tree_park", 8.5f),
                    ("at_2z000", "/model2/building/bus_tram_stop/bus_tram_stop_01_at.pmd", "bus_stop", 2.8f),
                    ("lux_6w000", "/model2/building/bus_stops/bus_stop_01_lu_lux.pmd", "bus_stop", 2.5f),
                    ("lux_7e000", "/model2/building/bus_stops/bus_stop_01_nl_lux.pmd", "bus_stop", 2.5f),
                    ("lux_5q009", "/model2/building/bus_stops/bus_stop_01_be_lux.pmd", "bus_stop", 2.2f),
                    ("ok_41008", "/asset/props/bench/ok_bench_city_generic.pmd", "bench", 1.0f),
                    ("il_3y005", "/asset/props/street/il_bench_city_02.pmd", "bench", 1.4f),
                    ("il_7c001", "/asset/props/street/il_bench_city.pmd", "bench", 2.0f),
                    ("dlc_balt_605", "/model2/props/street/bench_01_balt.pmd", "bench", 1.2f),
                    ("dlc_balt_606", "/model2/props/street/bench_02_balt.pmd", "bench", 1.2f),
                    ("at_2t003", "/model2/props/street/trash_bin_small_01_at.pmd", "bin", 0.4f),
                    ("3n000", "/asset/props/street/ok_flowerpot_concrete2.pmd", "planter", 0.8f),
                    ("ok_3n00b", "/asset/props/street/ok_flowerpot_concrete.pmd", "planter", 0.5f),
                    ("ok_1000k", "/asset/props/street/ok_flowerpot2.pmd", "planter", 0.8f),
                    ("bi_3n004", "/asset/props/street/flower_pot_01_bi.pmd", "planter", 1.8f),
                    ("ibe_09014", "/model2/props/street/chairs_umbrella_01_ibe.pmd", "cafe", 2.2f),
                    ("rus_2t00p", "/asset/props/street/chairs_plastic_01_rus.pmd", "cafe", 1.0f),
                    ("2t001", "/model2/shop/tourist/tourist_stall_01_blkw.pmd", "kiosk", 2.2f),
                    ("scene_37", "/model2/props/street/fruit_stall_parasol.pmd", "kiosk", 2.0f),
                    ("scene_38", "/model2/props/street/fruit_stall_tent.pmd", "kiosk", 2.8f),
                    ("scene_39", "/model2/props/street/fruit_stall_wooden.pmd", "kiosk", 1.8f),
                    ("blkw_30004", "/model2/props/street/market_stall_01_blkw.pmd", "kiosk", 3.5f),
                    ("blkw_3000h", "/model2/props/street/stall_market_01_blkw.pmd", "kiosk", 3.2f),
                    ("il_79001", "/asset/props/street/il_bicycle.pmd", "bike", 1.2f),
                ];
                foreach (var kp in knownProps)
                {
                    var verified = TryVerifyCuratedModel(kp.Tok, kp.Path, kp.Cat, kp.Rad, "prop");
                    if (verified is not null) urbanProps.Add(verified);
                }

                // Dedicated verified base-game Landmark catalog (churches, castles, towers, monuments, stadiums, stations, civic)
                (string Tok, string Path, string Cat, float Rad)[] knownLandmarks =
                [
                    ("lux_2z009", "/model2/building/church/church_01_be_lux.pmd", "church", 22f),
                    ("lux_2z00b", "/model2/building/church/church_02_be_lux.pmd", "church", 48f),
                    ("de_3q001", "/model2/building/church/church_neogothic_mid_01_de.pmd", "church", 30f),
                    ("de_12009", "/model2/landmark/de/kiel_church_01_de.pmd", "church", 30f),
                    ("de_3p002", "/model2/landmark/de/dusseldorf_church_01_de.pmd", "church", 36f),
                    ("de_3u002", "/model2/landmark/de/dusseldorf_church_02_de.pmd", "church", 29f),
                    ("ch_01005", "/model2/landmark/ch/zurich_church_02_ch.pmd", "church", 39f),
                    ("ch_01006", "/model2/landmark/ch/bern_church_01_ch.pmd", "church", 30f),
                    ("ch_0v003", "/model2/landmark/ch/geneve_church_01_ch.pmd", "church", 20f),
                    ("ch_0v007", "/model2/landmark/ch/zurich_church_01_ch.pmd", "church", 33f),
                    ("ch_2t003", "/model2/landmark/ch/aosta_church_01_ch.pmd", "church", 12f),
                    ("ch_0100b", "/model2/landmark/ch/bern_cathedral_02_ch.pmd", "church", 28f),
                    ("ch_4l002", "/model2/landmark/ch/geneve_cathedral_01_ch.pmd", "church", 37f),
                    ("lux_0o009", "/model2/landmark/nl/groningen_church_01_lux.pmd", "church", 21f),
                    ("lux_4u001", "/model2/landmark/be/roche_chateau_01_lux.pmd", "castle", 68f),
                    ("ch_3r003", "/model2/landmark/ch/messoco_castle_01_ch.pmd", "castle", 68f),
                    ("de_0u004", "/model2/landmark/de/duisburg_townhall_de.pmd", "castle", 48f),
                    ("de_47002", "/model2/landmark/de/hamburg_concert_hall_de.pmd", "castle", 41f),
                    ("lux_32001", "/model2/props/tower_gate_mid_01_lu_lux.pmd", "tower", 9f),
                    ("lux_25002", "/model2/props/tower_rampart_mid_01_lu_lux.pmd", "tower", 12f),
                    ("lux_5q002", "/model2/landmark/lu/luxembourg_watertower_01_lux.pmd", "tower", 12f),
                    ("lux_0b001", "/model2/landmark/lu/luxembourg_tower_01_lux.pmd", "tower", 24f),
                    ("lux_32005", "/model2/landmark/nl/amsterdam_tower_05_lux.pmd", "tower", 34f),
                    ("lux_25003", "/model2/landmark/be/liege_business_tower_01_lux.pmd", "tower", 29f),
                    ("lux_0x006", "/model2/landmark/nl/amsterdam_tower_07_lux.pmd", "tower", 30f),
                    ("lux_0m006", "/model2/building/administration/admin_tower_01_lux.pmd", "tower", 26f),
                    ("245", "/model/panorama/hamburg/tv_tower.pmd", "tower", 28f),
                    ("246", "/model/panorama/duisburg/fernmeldeturm.pmd", "tower", 14f),
                    ("lux_0o003", "/model2/landmark/nl/groningen_museum_arch_01_lux.pmd", "tower", 6f),
                    ("de_1200e", "/model2/landmark/de/duisburg_column_01_de.pmd", "tower", 5f),
                    ("lux_6e002", "/model2/landmark/lu/luxembourg_statue_01_lux.pmd", "monument", 7f),
                    ("lux_0m002", "/model2/landmark/nl/groningen_monument_01_lux.pmd", "monument", 3f),
                    ("lux_6e000", "/model2/landmark/be/liege_round_sculpture_01_lux.pmd", "monument", 5f),
                    ("lux_0m000", "/model2/landmark/nl/groningen_sculpture_01_lux.pmd", "monument", 6f),
                    ("lux_32003", "/model2/landmark/nl/groningen_museum_statue_01_lux.pmd", "monument", 6f),
                    ("lux_4o003", "/model2/landmark/be/liege_memorial_01_lux.pmd", "monument", 22f),
                    ("lux_4o007", "/model2/landmark/nl/ijmuiden_statue_01_lux.pmd", "monument", 1.5f),
                    ("0505b", "/asset/props/street/art/horse_statue.pmd", "monument", 2f),
                    ("05056", "/asset/props/street/art/eagle_statue.pmd", "monument", 3f),
                    ("05007", "/asset/props/street/art/deer_statue.pmd", "monument", 1.5f),
                    ("lux_0o00a", "/model2/landmark/nl/groningen_stadium_02_lux.pmd", "stadium", 63f),
                    ("lux_0b008", "/model2/landmark/be/antwerp/antwerp_stadium_01_lux.pmd", "stadium", 99f),
                    ("de_0p001", "/model2/landmark/de/dusseldorf_arena_01_de.pmd", "stadium", 97f),
                    ("lux_3m005", "/model2/landmark/nl/groningen_railway_station_01_lux.pmd", "station", 18f),
                    ("lux_3m006", "/model2/landmark/nl/groningen_railway_station_02_lux.pmd", "station", 20f),
                    ("lux_3m007", "/model2/landmark/nl/groningen_railway_station_03_lux.pmd", "station", 15f),
                    ("de_2m005", "/model2/landmark/de/kiel_train_station_01_de.pmd", "station", 65f),
                    ("lux_4y002", "/model2/landmark/nl/groningen_museum_complex_04_lux.pmd", "civic", 14f),
                    ("lux_4y003", "/model2/landmark/nl/groningen_museum_complex_03_lux.pmd", "civic", 31f),
                    ("lux_4y004", "/model2/landmark/nl/groningen_museum_complex_01_lux.pmd", "civic", 29f),
                    ("lux_65001", "/model2/landmark/nl/groningen_museum_complex_02_lux.pmd", "civic", 41f),
                    ("lux_0100k", "/model2/landmark/be/antwerp/antwerp_museum_01_lux.pmd", "civic", 45f),
                    ("lux_4l000", "/model2/landmark/lu/luxembourg_theatre_01_lux.pmd", "civic", 58f),
                    ("lux_4l007", "/model2/landmark/be/antwerp_hospital_01_lux.pmd", "civic", 51f),
                    ("de_4l002", "/model2/landmark/de/dortmund_museum_02_de.pmd", "civic", 41f),
                ];
                foreach (var lm in knownLandmarks)
                {
                    var verified = TryVerifyCuratedModel(lm.Tok, lm.Path, lm.Cat, lm.Rad, "landmark");
                    if (verified is not null) landmarks.Add(verified);
                }

                // Dedicated verified base-game L-shaped Corner Buildings for crisp downtown intersections
                (string Tok, string Path, string Style)[] knownCorners =
                [
                    ("de_0k001", "/model2/building/flats/de/block_of_flats_07_corner_de.pmd", "germany"),
                    ("de_25001", "/model2/building/flats/block_of_flats_02_corner_de.pmd", "germany"),
                    ("de_25007", "/model2/building/flats/de/block_of_flats_09_corner_de.pmd", "germany"),
                    ("de_0q001", "/model2/building/flats/block_of_flats_old_02_corner_de.pmd", "germany"),
                    ("de_0q002", "/model2/building/flats/block_of_flats_01_corner_de.pmd", "germany"),
                    ("de_0u002", "/model2/building/flats/block_of_flats_old_01_corner_de.pmd", "germany"),
                    ("de_0x002", "/model2/building/flats/block_of_flats_03_corner_de.pmd", "germany"),
                    ("de_3p004", "/model2/building/flats/de/block_of_flats_08_corner_de.pmd", "germany"),
                    ("at_0f001", "/model2/building/flats/block_of_flats_old_04_corner_at.pmd", "alpine"),
                    ("at_0f002", "/model2/building/flats/block_of_flats_old_01_corner_at.pmd", "alpine"),
                    ("at_0f003", "/model2/building/flats/block_of_flats_old_02_corner_at.pmd", "alpine"),
                    ("at_0f00b", "/model2/building/flats/block_of_flats_03_corner_at.pmd", "alpine"),
                    ("2m002", "/model2/building/flats/block_of_flats_05_corner_at.pmd", "alpine"),
                    ("blkw_25009", "/model2/building/village_close/village_close_19_corner_blkw.pmd", "mediterranean"),
                    ("ibe_0900i", "/model2/building/shop/shop_corner_03_ibe.pmd", "mediterranean"),
                ];
                foreach (var cb in knownCorners)
                {
                    var verified = TryVerifyCuratedModel(cb.Tok, cb.Path, "corner", 14f, cb.Style);
                    if (verified is not null) cornerBuildings.Add(verified);
                }

                // Dedicated verified base-game Park, Playground, Sports Pitch, Fountain & Gazebo models
                (string Tok, string Path, string Cat, float Rad)[] knownParkProps =
                [
                    ("0900c", "/model2/props/street/playground/children_toys_01.pmd", "playground", 7f),
                    ("0900d", "/model2/props/street/playground/children_toys_02.pmd", "playground", 11f),
                    ("0900e", "/model2/props/street/playground/children_toys_03.pmd", "playground", 14f),
                    ("dlc_fr_130", "/model2/props/street/playground/children_01_fr.pmd", "playground", 8.5f),
                    ("dlc_fr_131", "/model2/props/street/playground/children_02_fr.pmd", "playground", 13f),
                    ("dlc_fr_435", "/model2/props/street/playground/toys_house_01_fr.pmd", "playground", 3.5f),
                    ("dlc_fr_436", "/model2/props/street/playground/toys_tube_01_fr.pmd", "playground", 3.8f),
                    ("ibe_09013", "/model2/props/street/playground/playground1_ibe.pmd", "playground", 8.5f),
                    ("rus_2000h", "/model2/props/street/playground/playground_toys_01_rus.pmd", "playground", 2.5f),
                    ("dlc_no_660", "/model2/props/garden/trampoline_01.pmd", "playground", 2.6f),
                    ("dlc_fr_352", "/model2/props/street/playground/basketball_01_fr.pmd", "pitch", 16f),
                    ("dlc_fr_122", "/model2/plaza/tennis_court_1x_fr.pmd", "pitch", 21f),
                    ("dlc_fr_353", "/asset/props/street/football_small_04_fr.pmd", "pitch", 16f),
                    ("shr_02000", "/asset/water/fountain_small_1.pmd", "fountain", 3.0f),
                    ("shr_54000", "/asset/water/fountain_small_2.pmd", "fountain", 3.0f),
                    ("rus_0m005", "/asset/props/garden/summerhouse_01_rus.pmd", "gazebo", 3.5f),
                ];
                foreach (var pp in knownParkProps)
                {
                    var verified = TryVerifyCuratedModel(pp.Tok, pp.Path, pp.Cat, pp.Rad, "park");
                    if (verified is not null) parkProps.Add(verified);
                }

                // Dedicated verified base-game Footbridges, Pedestrian Underpasses/Walkway Tunnels, Stairs, Tunnel Portals & Car Shelters
                (string Tok, string Path, string Cat, float Rad)[] knownWalkwayStructs =
                [
                    ("blkw_0u00b", "/model2/bridge/footbridge_03_blkw.pmd", "footbridge_wide", 16f),
                    ("ibe_0801x", "/model2/bridge/footbridge_stairs_01_blke.pmd", "footbridge_wide", 14f),
                    ("lux_0s001", "/model2/landmark/nl/bad_nieuweschans_footbridge_01_lux.pmd", "footbridge_wide", 22f),
                    ("dlc_fr_147", "/model2/distribution/footbridge_01_fr.pmd", "footbridge_park", 4.5f),
                    ("de_0v007", "/model2/props/street/subway_entrance_01_de.pmd", "underpass", 11.5f),
                    ("de_0v00b", "/model2/props/street/subway_entrance_02_de.pmd", "underpass", 10.8f),
                    ("blkw_0v00i", "/model2/props/street/underpass_01_blkw.pmd", "underpass", 13.5f),
                    ("0101y", "/model2/props/street/stairs_concrete_01_de.pmd", "stairs", 9.8f),
                    ("dlc_balt_565", "/model2/props/street/stairs_balt.pmd", "stairs", 5.5f),
                    ("ch_25002", "/model2/landmark/ch/goschenen_tunnel_entrance_ch.pmd", "tunnel_portal", 30f),
                    ("ch_0y001", "/model2/landmark/ch/airolo_tunnel_entrance_ch.pmd", "tunnel_portal", 37f),
                    ("ch_3r002", "/model2/landmark/fr/montblanc_tunnel_entrance_01_fr.pmd", "tunnel_portal", 32f),
                    ("tx_1e00a", "/asset/building/house/tx_car_shelter_2.pmd", "parking_structure", 5.5f),
                    ("tx_1e00b", "/asset/building/house/tx_car_shelter_3.pmd", "parking_structure", 6.0f),
                    ("lux_6w00d", "/model2/landmark/be/antwerp/antwerp_parking_02_lux.pmd", "parking_structure", 3.5f),
                    ("lux_6w00f", "/model2/landmark/be/antwerp/antwerp_parking_01_lux.pmd", "parking_structure", 7.5f),
                ];
                foreach (var ws in knownWalkwayStructs)
                {
                    var verified = TryVerifyCuratedModel(ws.Tok, ws.Path, ws.Cat, ws.Rad, "walkway");
                    if (verified is not null) walkwayStructures.Add(verified);
                }

                // Verify base-game terrain materials for parks, cobblestone plazas, parking lots, and playground sand
                bool HasTerrainMat(string matPath) => readers.Any(r => r.EntryExists(matPath.TrimStart('/')) == EntryType.File);
                if (HasTerrainMat("/umatlib/legacy/terrain/grass_flowers_main_height.mat")) terrainParkGrass = "77";
                else if (HasTerrainMat("/umatlib/legacy/terrain/grass_green_main_height.mat")) terrainParkGrass = "82";
                if (HasTerrainMat("/umatlib/legacy/terrain/balt/cobblestone_a_balt_height.mat")) terrainCobblestone = "dlc_balt_21";
                else if (HasTerrainMat("/umatlib/legacy/terrain/balkan/cobblestone_01_blke_height.mat")) terrainCobblestone = "dlc_blke_1";
                else if (HasTerrainMat("/umatlib/legacy/terrain/pavement_old_it_height.mat")) terrainCobblestone = "dlc_it_7";
                if (HasTerrainMat("/umatlib/legacy/terrain/asphalt_parklot_base_height.mat")) terrainParkingAsphalt = "blke_7";
                else if (HasTerrainMat("/umatlib/legacy/terrain/asphalt_height.mat")) terrainParkingAsphalt = "6";
                if (HasTerrainMat("/umatlib/legacy/terrain/sand_gravel_tracks_height.mat")) terrainPlaygroundSand = "187";
                else if (HasTerrainMat("/umatlib/legacy/terrain/sand_height.mat")) terrainPlaygroundSand = "3";

                // Verify base-game spline BuildingScheme tokens against BOTH active def/world/building_scheme*.sii
                // definitions AND physical bld_model .pmd files inside opened archives!
                bool HasScheme(string schemeTok, string pmdRelPath) =>
                    (definedBuildingSchemes.Count == 0 || definedBuildingSchemes.Contains(schemeTok))
                    && readers.Any(r => r.EntryExists(pmdRelPath) == EntryType.File);

                if (HasScheme("scheme37", "model/pavement_3m.pmd")) schemeWalkwayPavement = "scheme37";
                if (HasScheme("scheme55", "model/pavement_3m.pmd")) schemeWalkwayHex = "scheme55";
                if (HasScheme("scheme16", "model/hedge.pmd")) schemeParkHedge = "scheme16";
                if (HasScheme("scheme80", "model/hedge.pmd")) schemeFlowerHedge = "scheme80";
                if (HasScheme("dlc_no_44", "model2/vegetation/decorative/hedge_low/hedge_pots_01_sc.pmd"))
                    schemePlanterHedge = "dlc_no_44";
                if (HasScheme("dlc_no_30", "model2/fences/metal/fence_metal_01_conc_sc.pmd"))
                    schemeParkFence = "dlc_no_30";
                if (HasScheme("dlc_no_69", "model2/dirt/parking_1line.pmd"))
                    schemeParkingRow = "dlc_no_69";
                if (HasScheme("dlc_no_146", "model2/distribution/corridor_walkers_01_sc.pmd"))
                    schemeCoveredWalkway = "dlc_no_146";

                // Verify base-game tunnel / crosswalk / parking / walkway signs against BOTH sign*.sii definitions AND PMDs!
                bool HasSign(string signTok, string pmdRelPath) =>
                    (candidateSigns.Count == 0 || candidateSigns.ContainsKey(signTok))
                    && readers.Any(r => r.EntryExists(pmdRelPath) == EntryType.File);

                if (HasSign("157", "model/sign/traffic/de/tunnel_de.pmd")) signTunnelDe = "157";
                if (HasSign("441", "model/sign/traffic/tunnel_uk.pmd")) signTunnelUk = "441";
                if (HasSign("de_3", "model/sign/traffic/de/pedestrian_crossing_de.pmd")) signCrosswalkDe = "de_3";
                if (HasSign("28", "model/sign/traffic/de/parking_de.pmd")) signParkingDe = "28";
                if (HasSign("437", "model/sign/traffic/parking.pmd")) signParkingUk = "437";
                if (HasSign("5g05k", "model/sign/traffic/de/pedestrian_bike_path_de.pmd")) signWalkwayDe = "5g05k";

                // Verify base-game editable dynamic text sign models (sign_templ.s_w_citypart / city_start_b / city_start_g)
                hasEditableStreetSigns = hasSignTemplSii
                    && candidateSigns.TryGetValue("1443", out var s1443) && readers.Any(r => r.EntryExists(s1443.ModelDesc.TrimStart('/')) == EntryType.File)
                    && candidateSigns.TryGetValue("1430", out var s1430) && readers.Any(r => r.EntryExists(s1430.ModelDesc.TrimStart('/')) == EntryType.File)
                    && candidateSigns.TryGetValue("1447", out var s1447) && readers.Any(r => r.EntryExists(s1447.ModelDesc.TrimStart('/')) == EntryType.File);

                // Verify base-game living movers (pedestrians, cyclists, trains, boats) against BOTH mover*.sii & PMDs!
                void CollectVerifiedMovers(string[] tokens, List<string> dest)
                {
                    foreach (var tok in tokens)
                    {
                        if (candidateMovers.TryGetValue(tok, out var desc)
                            && readers.Any(r => r.EntryExists(desc.TrimStart('/')) == EntryType.File))
                        {
                            dest.Add(tok);
                        }
                    }
                }
                CollectVerifiedMovers(
                    ["m_walk_01", "m_walk_02", "m_walk_03", "m_walk_04", "m_walk_05", "m_walk_06", "m_walk_07", "m_walk_08",
                     "w_walk_01", "w_walk_02", "w_walk_03", "w_walk_04", "w_walk_05", "w_walk_06", "stroller", "hotdog_walk"],
                    pedestrianMovers);
                CollectVerifiedMovers(["bic_man_01", "bic_man_02", "bic_man_03", "bic_man_04", "bic_man_05"], cyclistMovers);
                CollectVerifiedMovers(["ps_train", "sp_train", "sp_train_blu", "tgv_train", "ind_train"], trainMovers);
                CollectVerifiedMovers(["yacht_sail1", "yacht_motor1", "barge", "fiboat1", "steamer01"], boatMovers);

                // v0.10.0 Base-verified static parked cars & bikes (zero AI overhead, 100% base*.scs!)
                (string Tok, string Path, float Rad)[] knownParkedCars =
                [
                    ("760", "/model/parked_cars/static/bmw5/car_parked_bmw5.pmd", 2.5f),
                    ("dlc_no_697", "/model/parked_cars/static/audi_a3/car_parked_audi.pmd", 2.3f),
                    ("dlc_no_699", "/model/parked_cars/static/kia_ceed/car_parked_kia.pmd", 2.3f),
                    ("dlc_no_701", "/model/parked_cars/static/ford_transit/car_parked_transit.pmd", 2.9f),
                    ("dlc_no_705", "/model/parked_cars/static/vw_passat_cc/car_parked_vw.pmd", 2.5f),
                    ("dlc_fr_338", "/model/parked_cars/static/tourer/car_parked_tourer.pmd", 2.5f),
                    ("dlc_fr_339", "/model/parked_cars/static/talisman/car_parked_talisman.pmd", 2.4f),
                    ("dlc_fr_340", "/model/parked_cars/static/p3008/car_parked_p3008.pmd", 2.3f),
                    ("1147", "/model/parked_cars/static/duster/car_parked_dacia_duster.pmd", 2.3f),
                    ("dlc_it_393", "/model/parked_bikes/static/parked_bikes.pmd", 1.7f),
                ];
                foreach (var pc in knownParkedCars)
                {
                    var v = TryVerifyCuratedModel(pc.Tok, pc.Path, "parked_car", pc.Rad, "vehicle");
                    if (v is not null) parkedCars.Add(v);
                }

                // v0.10.0 Base-verified modern glass bus shelters, city benches, cafe umbrella tables & planters
                (string Tok, string Path, string Cat, float Rad)[] knownStreetFurniture =
                [
                    ("lux_7e000", "/model2/building/bus_stops/bus_stop_01_nl_lux.pmd", "bus_stop", 2.5f),
                    ("at_2z000", "/model2/building/bus_stops/bus_tram_stop_01_at.pmd", "bus_stop", 2.7f),
                    ("lux_6w000", "/model2/building/bus_stops/bus_stop_01_lu_lux.pmd", "bus_stop", 2.4f),
                    ("ibe_09014", "/model2/props/street/chairs_umbrella_01_ibe.pmd", "cafe", 1.8f),
                    ("ok_41008", "/asset/props/bench/ok_bench_city_generic.pmd", "bench", 1.0f),
                    ("il_3y005", "/asset/props/street/il_bench_city_02.pmd", "bench", 1.4f),
                    ("il_7c001", "/asset/props/street/il_bench_city.pmd", "bench", 2.0f),
                    ("3n000", "/asset/props/street/ok_flowerpot_concrete2.pmd", "planter", 0.8f),
                    ("ok_3n00b", "/asset/props/street/ok_flowerpot_concrete.pmd", "planter", 0.6f),
                    ("bi_3n004", "/asset/props/street/flower_pot_01_bi.pmd", "planter", 1.8f),
                ];
                foreach (var sf in knownStreetFurniture)
                {
                    var v = TryVerifyCuratedModel(sf.Tok, sf.Path, sf.Cat, sf.Rad, "street_furniture");
                    if (v is not null) streetFurnitureModels.Add(v);
                }

                // v0.10.0 Base-verified waterfront boats, barges & cranes + tree grates + alpine horizon ridges
                (string Tok, string Path, string Cat, float Rad)[] knownWaterfront =
                [
                    ("greece_6e006", "/asset/ship/speedboat_01_gr.pmd", "boat", 5.2f),
                    ("blkw_2t008", "/asset/ship/tug_boat_barge_01_blkw.pmd", "barge", 44f),
                    ("blkw_01004", "/prefab/depots/river_port/port_crane_01_blkw.pmd", "crane", 14f),
                    ("il_1500a", "/asset/ship/il_marina_boats_mid.pmd", "marina", 11f),
                ];
                foreach (var wf in knownWaterfront)
                {
                    var v = TryVerifyCuratedModel(wf.Tok, wf.Path, wf.Cat, wf.Rad, "waterfront");
                    if (v is not null) waterfrontProps.Add(v);
                }
                treeGrateModel = TryVerifyCuratedModel("0601p", "/asset/props/street/tree_grate_decal.pmd", "tree_grate", 0.9f, "street_furniture");
                foreach (var (mTok, mPath) in new[] { ("at_2d001", "/asset/hill/alpine_mountain1/alpine_mountain1.pmd"), ("at_2d002", "/asset/hill/alpine_mountain_ridge1/alpine_mountain_ridge1.pmd") })
                {
                    var v = TryVerifyCuratedModel(mTok, mPath, "mountain", 130f, "alpine");
                    if (v is not null) alpineMountainModels.Add(v);
                }

                // v0.10.0 Verify regional base_share.scs 3D tree & tropical palm PMDs (zero DLCs, zero mod payload!)
                (string Group, string[] Paths)[] treeCatalog =
                [
                    ("urban_deciduous", [
                        "/asset/vegetation/deciduous/decorative_tree/decorative_tree_green1.pmd",
                        "/asset/vegetation/deciduous/decorative_tree/decorative_tree_green2.pmd",
                        "/asset/vegetation/deciduous/decorative_tree/decorative_tree_green3.pmd",
                    ]),
                    ("park_deciduous", [
                        "/asset/vegetation/deciduous/birch/birch01.pmd",
                        "/asset/vegetation/deciduous/chestnut/chestnut_1.pmd",
                        "/asset/vegetation/deciduous/european_beech/european_beech_medium03.pmd",
                    ]),
                    ("palm_tropical", [
                        "/asset/vegetation/palms_succulents/date_palm/date_palm_medium02.pmd",
                        "/asset/vegetation/palms_succulents/date_palm/date_palm_medium03.pmd",
                        "/asset/vegetation/palms_succulents/washingtonia_palm/washingtonia_palm_medium01.pmd",
                        "/asset/vegetation/palms_succulents/washingtonia_palm/washingtonia_palm_medium02.pmd",
                        "/asset/vegetation/palms_succulents/banana_tree/banana_tree_large.pmd",
                    ]),
                    ("eucalypt", [
                        "/asset/vegetation/deciduous/eucalypt/eucalypt1_small_ibe.pmd",
                        "/asset/vegetation/deciduous/eucalypt/eucalypt2_small_ibe.pmd",
                    ]),
                    ("med_cypress", [
                        "/asset/vegetation/coniferous/cypress_mediterranean/cypress_decorative_1.pmd",
                        "/asset/vegetation/coniferous/cypress_mediterranean/cypress_mediterranean_fastigiate01.pmd",
                    ]),
                    ("alpine_conifer", [
                        "/asset/vegetation/coniferous/blue_spruce/blue_spruce_medium01_co.pmd",
                        "/asset/vegetation/coniferous/douglas_fir/douglas_fir_medium_01.pmd",
                    ]),
                ];
                foreach (var (grp, paths) in treeCatalog)
                {
                    var okTrees = new List<VerifiedBaseTreeAsset>();
                    foreach (var p in paths)
                    {
                        var rel = p.TrimStart('/');
                        var relPmg = Path.ChangeExtension(rel, ".pmg");
                        byte[]? pmdB = null;
                        byte[]? pmgB = null;
                        foreach (var r in baseReaders)
                        {
                            if (pmdB is null && r.EntryExists(rel) == EntryType.File) pmdB = r.Extract(rel)[0];
                            if (pmgB is null && r.EntryExists(relPmg) == EntryType.File) pmgB = r.Extract(relPmg)[0];
                        }
                        if (pmdB is null || pmgB is null) continue;
                        try
                        {
                            var pmd = Model.Load(pmdB, pmgB);
                            var look = pmd.Looks.Select(l => l.Name.ToString()).FirstOrDefault(s => !string.IsNullOrWhiteSpace(s));
                            var variant = pmd.Variants.Select(v => v.Name.ToString()).FirstOrDefault(s => !string.IsNullOrWhiteSpace(s));
                            if (!string.IsNullOrWhiteSpace(look) && !string.IsNullOrWhiteSpace(variant))
                            {
                                okTrees.Add(new VerifiedBaseTreeAsset(p, look, variant));
                            }
                        }
                        catch { }
                    }
                    if (okTrees.Count > 0) verifiedBaseTreePmds[grp] = okTrees;
                }

                if (readers.Any(r => r.EntryExists("model2/lamp/lamp_05_ger.pmd") == EntryType.File))
                    roadModelLamp = "mod_ger_7";
                if (readers.Any(r => r.EntryExists("model/sign/reflective_post.pmd") == EntryType.File))
                    roadModelDelineator = "219";

                if (readers.Any(r => r.EntryExists("prefab2/corners/ger/ger_r1_x_r1_narrow_tmpl_sw_a.pmd") == EntryType.File))
                    cornerSidewalk = "ger48";
                if (readers.Any(r => r.EntryExists("prefab2/corners/ger/ger_r1_x_r1_narrow_tmpl_curb.pmd") == EntryType.File))
                    cornerCurb = "ger47";
                if (readers.Any(r => r.EntryExists("prefab2/corners/ger/ger_r1_x_r1_narrow_tmpl_sh_asp.pmd") == EntryType.File))
                    cornerShoulder = "ger46";
                if (readers.Any(r => r.EntryExists("prefab2/corners/ger/ger_r2_x_r2_t_narrow_tmpl_curb_narrow.pmd") == EntryType.File))
                    cornerCurb2x2 = "ger142";

                // Symmetric full 3D tunnel bores centered at X=0 (Right.Railings[0]@0)
                if (readers.Any(r => r.EntryExists("model/railing/tunnel/small_road_tunnel.pmd") == EntryType.File))
                    railingTunnel1Lane = "37";
                if (readers.Any(r => r.EntryExists("model/railing/tunnel/city_tunel.pmd") == EntryType.File))
                    railingTunnel2Lane = "28";

                speedSignUrban30 = "482";
                speedSignUrban50 = "34";
                speedSignRural90 = "93";
            }
            else
            {
                railingTunnel1Lane = atsTunnelRailing;
                railingTunnel2Lane = atsTunnelRailing;
                roadModelLamp = atsLampModel;
                roadModelDelineator = atsDelineatorModel;
            }

            // Verify every discovered border & speed sign token's .pmd actually exists in the opened archives
            foreach (var (stok, (mdesc, sname)) in candidateSigns)
            {
                var rel = mdesc.TrimStart('/');
                if (!readers.Any(r => r.EntryExists(rel) == EntryType.File)) continue;
                verifiedSignTokens.Add(stok);
                if (isAts)
                {
                    if (speedSignUrban30 is null && (sname.Contains("speed limit 25", StringComparison.OrdinalIgnoreCase) || sname.Contains("speed limit 30", StringComparison.OrdinalIgnoreCase) || sname.Contains("speed limit 35", StringComparison.OrdinalIgnoreCase)))
                        speedSignUrban30 = stok;
                    if (speedSignUrban50 is null && (sname.Contains("speed limit 45", StringComparison.OrdinalIgnoreCase) || sname.Contains("speed limit 50", StringComparison.OrdinalIgnoreCase)))
                        speedSignUrban50 = stok;
                    if (speedSignRural90 is null && (sname.Contains("speed limit 55", StringComparison.OrdinalIgnoreCase) || sname.Contains("speed limit 65", StringComparison.OrdinalIgnoreCase)))
                        speedSignRural90 = stok;
                }
            }
            // Discover which country IDs actually have universal road line textures (/road_template/un/<iso>/lines_local_difopa.tobj)
            // so non-covered countries (e.g. switzerland/che) don't trigger pink road stripes or [mem server] errors on un* roads!
            foreach (var (cid, iso) in countryIdToIso)
            {
                var relTex = $"road_template/un/{iso}/lines_local_difopa.tobj";
                if (readers.Any(r => r.EntryExists(relTex) == EntryType.File))
                {
                    universalSafeCountryIds.Add(cid);
                }
            }
        }
        finally
        {
            foreach (var r in readers) r.Dispose();
        }

        // On ETS2, prefer the native base.scs German rework road family (ger14 / ger11 / ger29 / ger1 / ger4)
        // with Look="ger_1" so EVERY road, sidewalk (ger_sw_3m_a), curb (ger_curb_15), shoulder (ger_sh_as_15),
        // and junction (mod_ger_63/67/49/75/53/88/65/54/50/8) shares the EXACT same asphalt shader with ZERO seams
        // and ZERO country-specific /road_template/un/<iso>/ dependencies!
        var hasGerRoadFamily = !isAts
            && roadStyles.ContainsKey("ger1")
            && roadStyles.ContainsKey("ger29")
            && !string.IsNullOrWhiteSpace(edgeGerSidewalk);

        var motorway3 = (hasGerRoadFamily && roadStyles.ContainsKey("ger14") ? "ger14" : null)
            ?? roadLooks.FirstOrDefault(r => r.Equals("un33_2m", StringComparison.OrdinalIgnoreCase))
            ?? (isAts ? roadLooks.FirstOrDefault(r => r.Contains("3-3", StringComparison.OrdinalIgnoreCase) || r.Contains("33", StringComparison.OrdinalIgnoreCase) || r.Contains("hw_3", StringComparison.OrdinalIgnoreCase) || r.Contains("frwy_3", StringComparison.OrdinalIgnoreCase)) : null);
        var motorway = (hasGerRoadFamily && roadStyles.ContainsKey("ger11") ? "ger11" : null)
            ?? roadLooks.FirstOrDefault(r => r.Equals("un22_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Equals("un22", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("22_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("2-2", StringComparison.OrdinalIgnoreCase) || r.Contains("hw", StringComparison.OrdinalIgnoreCase) || r.Contains("frwy", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault();
        var boulevard = (hasGerRoadFamily ? "ger29" : null)
            ?? roadLooks.FirstOrDefault(r => r.Equals("un22", StringComparison.OrdinalIgnoreCase))
            ?? (isAts ? roadLooks.FirstOrDefault(r => r.Contains("city_2", StringComparison.OrdinalIgnoreCase) || r.Contains("2-2", StringComparison.OrdinalIgnoreCase) || r.Contains("pri_4", StringComparison.OrdinalIgnoreCase)) : null)
            ?? motorway;
        var primary = (hasGerRoadFamily ? "ger1" : null)
            ?? roadLooks.FirstOrDefault(r => r.Equals("un11", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Equals("un11_2m", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => r.Contains("11_2m", StringComparison.OrdinalIgnoreCase) || r.Contains("us_2", StringComparison.OrdinalIgnoreCase))
            ?? motorway;
        var urban = (hasGerRoadFamily && roadStyles.ContainsKey("ger4") ? "ger4" : null)
            ?? (hasGerRoadFamily ? "ger1" : null)
            ?? roadLooks.FirstOrDefault(r => r.Equals("un11_nar", StringComparison.OrdinalIgnoreCase))
            ?? roadLooks.FirstOrDefault(r => !string.Equals(r, primary, StringComparison.OrdinalIgnoreCase)
                && !string.Equals(r, motorway, StringComparison.OrdinalIgnoreCase)
                && (r.Contains("nar", StringComparison.OrdinalIgnoreCase)
                    || r.Contains("city", StringComparison.OrdinalIgnoreCase)
                    || r.Contains("urban", StringComparison.OrdinalIgnoreCase))
                && !r.Contains("dirt", StringComparison.OrdinalIgnoreCase)
                && !r.Contains("bridge", StringComparison.OrdinalIgnoreCase))
            ?? primary;
        var bridgeLook = primary;

        if (string.Equals(terrainMeadow, terrainGrass, StringComparison.OrdinalIgnoreCase))
        {
            terrainMeadow = isAts ? terrainMeadow : "19";
        }

        if (verifiedCompanyTokens.Count == 0)
        {
            verifiedCompanyTokens.Add(isAts ? "walbert" : "tradeaux");
        }

        // Prefer centered W-beam crash_barrier_nosidecoll (railing.140) and symmetric bridge parapet (railing.13) on ETS2
        var finalGuardrail = (!isAts && hasRailing140) ? "140" : (railingGuardrail ?? (isAts ? null : "140"));
        var finalBridgeRail = (!isAts && hasRailing13) ? "13" : (railingBridge ?? (isAts ? null : "13"));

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
            RailingGuardrail: finalGuardrail,
            RailingBridge: finalBridgeRail,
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
            PrefabGasStation: prefabGasStation,
            PrefabCross3: prefabCross3,
            CompanyTokens: verifiedCompanyTokens,
            LanedRoadLooks: lanedRoadLooks,
            RoadStyles: roadStyles,
            UniversalRoadSafeCountryIds: universalSafeCountryIds.Count > 0 ? universalSafeCountryIds : null,
            RoadMotorway3: motorway3 ?? motorway,
            RoadBoulevard: boulevard,
            PrefabCross2x2_4: prefabCross2x2_4,
            PrefabCross2x2_3: prefabCross2x2_3,
            PrefabRound2x2_4: prefabRound2x2_4,
            PrefabCross2x1_4: prefabCross2x1_4,
            PrefabCross2x1_3: prefabCross2x1_3,
            PrefabRound2x1_4: prefabRound2x1_4,
            PrefabFork2To1: prefabFork2To1,
            EdgeSidewalk: edgeSidewalk,
            EdgeSidewalkLook: edgeSidewalkLook,
            EdgeCurb: edgeCurb,
            EdgeCurbLook: edgeCurbLook,
            EdgeShoulder: edgeShoulder,
            EdgeShoulderAsphalt: edgeShoulderAsphalt,
            EdgeBridgeCurb: edgeBridgeCurb,
            RoadModelLamp: roadModelLamp,
            RoadModelDelineator: roadModelDelineator,
            CornerSidewalk: cornerSidewalk,
            CornerCurb: cornerCurb,
            CornerShoulder: cornerShoulder,
            CornerCurb2x2: cornerCurb2x2,
            PrefabDealer: prefabDealer,
            DealerBrand: dealerBrand,
            RailingTunnel1Lane: railingTunnel1Lane,
            RailingTunnel2Lane: railingTunnel2Lane,
            PrefabCross4Uk: prefabCross4Uk,
            PrefabCross3Uk: prefabCross3Uk,
            PrefabRound2x2Uk: prefabRound2x2Uk,
            VerifiedSignTokens: verifiedSignTokens.Count > 0 ? verifiedSignTokens : null,
            SpeedSignUrban30: speedSignUrban30,
            SpeedSignUrban50: speedSignUrban50,
            SpeedSignRural90: speedSignRural90,
            TerrainDesert: terrainDesert ?? (isAts ? terrainFarmland : "3"),
            TerrainSnow: terrainSnow ?? (isAts ? terrainRock : "11"),
            TerrainUrbanTiles: terrainUrbanTiles ?? terrainUrban ?? terrainGrass,
            EdgeGerSidewalk: edgeGerSidewalk,
            EdgeGerCurb: edgeGerCurb,
            EdgeGerShoulder: edgeGerShoulder,
            EdgeGerShoulderAsphalt: edgeGerShoulderAsphalt,
            EdgeGerDrain: edgeGerDrain,
            PrefabBorder1Lane: prefabBorder1Lane,
            PrefabBorder2Lane: prefabBorder2Lane,
            PrefabPortCompact: prefabPortCompact,
            UrbanProps: urbanProps.Count > 0 ? urbanProps : null,
            Landmarks: landmarks.Count > 0 ? landmarks : null,
            CornerBuildings: cornerBuildings.Count > 0 ? cornerBuildings : null,
            ParkProps: parkProps.Count > 0 ? parkProps : null,
            WalkwayStructures: walkwayStructures.Count > 0 ? walkwayStructures : null,
            RoadDirt: (!isAts && roadStyles.ContainsKey("ger37")) ? "ger37" : null,
            TerrainParkGrass: terrainParkGrass ?? terrainMeadow ?? terrainGrass,
            TerrainCobblestone: terrainCobblestone ?? terrainUrbanTiles ?? terrainUrban,
            TerrainParkingAsphalt: terrainParkingAsphalt ?? terrainUrbanTiles ?? terrainUrban,
            TerrainPlaygroundSand: terrainPlaygroundSand ?? terrainDesert ?? terrainFarmland,
            SchemeWalkwayPavement: schemeWalkwayPavement,
            SchemeWalkwayHex: schemeWalkwayHex,
            SchemeParkHedge: schemeParkHedge,
            SchemeFlowerHedge: schemeFlowerHedge,
            SchemePlanterHedge: schemePlanterHedge,
            SchemeParkFence: schemeParkFence,
            SchemeParkingRow: schemeParkingRow,
            SchemeCoveredWalkway: schemeCoveredWalkway,
            SignTunnelDe: signTunnelDe,
            SignTunnelUk: signTunnelUk,
            SignCrosswalkDe: signCrosswalkDe,
            SignParkingDe: signParkingDe,
            SignParkingUk: signParkingUk,
            SignWalkwayDe: signWalkwayDe,
            DefinedBuildingSchemes: definedBuildingSchemes.Count > 0 ? definedBuildingSchemes : null,
            PedestrianMovers: pedestrianMovers.Count > 0 ? pedestrianMovers : null,
            CyclistMovers: cyclistMovers.Count > 0 ? cyclistMovers : null,
            TrainMovers: trainMovers.Count > 0 ? trainMovers : null,
            BoatMovers: boatMovers.Count > 0 ? boatMovers : null,
            HasEditableStreetSigns: hasEditableStreetSigns,
            ParkedCars: parkedCars.Count > 0 ? parkedCars : null,
            StreetFurnitureModels: streetFurnitureModels.Count > 0 ? streetFurnitureModels : null,
            WaterfrontProps: waterfrontProps.Count > 0 ? waterfrontProps : null,
            TreeGrateModel: treeGrateModel,
            AlpineMountainModels: alpineMountainModels.Count > 0 ? alpineMountainModels : null,
            VerifiedBaseTreePmds: verifiedBaseTreePmds.Count > 0 ? verifiedBaseTreePmds : null);

        var result = new AssetInspectionResult(info, prefabCache);
        InspectionCache[archiveStamp] = result;
        return result;
    }

    private static (string Look, string Variant)? TryReadPmdStyle(List<IHashFsReader> readers, string? pmdPath, string? roadToken = null)
    {
        if (string.IsNullOrWhiteSpace(pmdPath)) return null;
        var rel = pmdPath.TrimStart('/');
        var isGer = roadToken is not null && roadToken.StartsWith("ger", StringComparison.OrdinalIgnoreCase);
        foreach (var reader in readers)
        {
            if (reader.EntryExists(rel) != EntryType.File) continue;
            try
            {
                var pmd = Model.Load(reader.Extract(rel)[0], Array.Empty<byte>());
                if (pmd.Looks.Count == 0 || pmd.Variants.Count == 0) continue;
                var looks = pmd.Looks.Select(l => l.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).ToList();
                var vars = pmd.Variants.Select(v => v.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).ToList();
                if (looks.Count == 0 || vars.Count == 0) continue;
                var look = isGer
                    ? (looks.FirstOrDefault(l => l.Equals("ger_1", StringComparison.OrdinalIgnoreCase))
                        ?? looks.FirstOrDefault(l => l.Equals("default", StringComparison.OrdinalIgnoreCase))
                        ?? looks[0])
                    : (looks.FirstOrDefault(l => l.Equals("asph_new_01", StringComparison.OrdinalIgnoreCase))
                        ?? looks.FirstOrDefault(l => l.Equals("default", StringComparison.OrdinalIgnoreCase))
                        ?? looks[0]);
                var variant = isGer
                    ? (string.Equals(roadToken, "ger4", StringComparison.OrdinalIgnoreCase)
                        ? (vars.FirstOrDefault(v => v.Equals("lane_broken", StringComparison.OrdinalIgnoreCase))
                            ?? vars.FirstOrDefault(v => v.Equals("no_lanes", StringComparison.OrdinalIgnoreCase))
                            ?? vars[0])
                        : string.Equals(roadToken, "ger29", StringComparison.OrdinalIgnoreCase) || string.Equals(roadToken, "ger7", StringComparison.OrdinalIgnoreCase)
                            ? (vars.FirstOrDefault(v => v.Equals("city_de", StringComparison.OrdinalIgnoreCase))
                                ?? vars.FirstOrDefault(v => v.Equals("city", StringComparison.OrdinalIgnoreCase))
                                ?? vars.FirstOrDefault(v => v.Equals("default", StringComparison.OrdinalIgnoreCase))
                                ?? vars[0])
                            : (vars.FirstOrDefault(v => v.Equals("broken_de", StringComparison.OrdinalIgnoreCase))
                                ?? vars.FirstOrDefault(v => v.Equals("default", StringComparison.OrdinalIgnoreCase))
                                ?? vars.FirstOrDefault(v => v.Equals("single_de", StringComparison.OrdinalIgnoreCase))
                                ?? vars[0]))
                    : (vars.FirstOrDefault(v => v.Equals("broken", StringComparison.OrdinalIgnoreCase))
                        ?? vars.FirstOrDefault(v => v.Equals("city", StringComparison.OrdinalIgnoreCase))
                        ?? vars.FirstOrDefault(v => v.Equals("single", StringComparison.OrdinalIgnoreCase))
                        ?? vars.FirstOrDefault(v => v.Equals("default", StringComparison.OrdinalIgnoreCase))
                        ?? vars[0]);
                return (look, variant);
            }
            catch
            {
                // Continue probing remaining archives
            }
        }
        return null;
    }

    private static (List<IHashFsReader> Readers, List<IHashFsReader> BaseReaders) OpenGameArchives(string installPath, string dlcMode = "base")
    {
        var basePaths = ResolveGameArchivePaths(installPath, "base").ToHashSet(StringComparer.OrdinalIgnoreCase);
        var readers = new List<IHashFsReader>();
        var baseReaders = new List<IHashFsReader>();
        foreach (var ap in ResolveGameArchivePaths(installPath, dlcMode))
        {
            try
            {
                var reader = HashFsReader.Open(ap);
                readers.Add(reader);
                if (basePaths.Contains(ap)) baseReaders.Add(reader);
            }
            catch
            {
                // Skip unreadable archive
            }
        }
        return (readers, baseReaders);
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
        if (lower.Contains("supermarket") || lower.Contains("hypermarket") || lower.Contains("market")
            || lower.Contains("shop") || lower.Contains("store") || lower.Contains("mall")
            || lower.Contains("bakery") || lower.Contains("restaurant"))
            return "shop";
        if (lower.Contains("hotel") || lower.Contains("motel") || lower.Contains("inn"))
            return "hotel";
        if (lower.Contains("school") || lower.Contains("hospital") || lower.Contains("clinic")
            || lower.Contains("fire_station") || lower.Contains("police") || lower.Contains("townhall")
            || lower.Contains("civic") || lower.Contains("library"))
            return "civic_school";
        if (lower.Contains("farm") || lower.Contains("barn") || lower.Contains("stable"))
            return "farm";
        if (lower.Contains("factory") || lower.Contains("warehouse") || lower.Contains("hall")
            || lower.Contains("ind") || lower.Contains("logistic") || lower.Contains("garage"))
            return "industrial";
        if (lower.Contains("apart") || lower.Contains("block") || lower.Contains("flat")
            || lower.Contains("tenement") || lower.Contains("pref_"))
            return "apartment";
        if (lower.Contains("office") || lower.Contains("bank") || lower.Contains("city")
            || lower.Contains("admin") || lower.Contains("tower"))
            return "commercial";
        return "house";
    }

    private static string InferBuildingStyleTag(string token, string desc)
    {
        var low = (token + " " + desc).ToLowerInvariant();
        if (low.Contains("_ch") || low.Contains("ch_") || low.Contains("_at") || low.Contains("at_") || low.Contains("alpine") || low.Contains("chalet"))
            return "alpine";
        if (low.Contains("_lux") || low.Contains("lux_") || low.Contains("_nl") || low.Contains("_be"))
            return "benelux";
        if (low.Contains("_de") || low.Contains("de_") || low.Contains("ger_"))
            return "germany";
        if (low.Contains("_sc") || low.Contains("no_") || low.Contains("balt_"))
            return "nordic";
        if (low.Contains("_it") || low.Contains("_fr") || low.Contains("ibe_") || low.Contains("_es"))
            return "mediterranean";
        return "general";
    }

    private static List<VerifiedModelAsset> VerifyBuildingModels(
        List<IHashFsReader> readers,
        List<(string Token, string ModelDesc, int Priority)> candidates)
    {
        var verified = new List<VerifiedModelAsset>();
        var seenTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var categoryCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        const int maxPerCategory = 160;
        const int maxTotal = 700;

        try
        {
            foreach (var (token, desc, _) in candidates)
            {
                if (verified.Count >= maxTotal) break;
                if (!seenTokens.Add(token)) continue;
                var initialCat = CategorizeBuilding(desc);
                if (categoryCounts.TryGetValue(initialCat, out var preCount) && preCount >= maxPerCategory)
                {
                    if (categoryCounts.Count >= 6 && verified.Count >= maxTotal) break;
                    continue;
                }

                var relPmd = desc.TrimStart('/');
                var relPmg = Path.ChangeExtension(relPmd, ".pmg");
                foreach (var reader in readers)
                {
                    if (reader.EntryExists(relPmd) != EntryType.File) continue;
                    try
                    {
                        var pmdBytes = reader.Extract(relPmd)[0];
                        var pmgBytes = reader.EntryExists(relPmg) == EntryType.File
                            ? reader.Extract(relPmg)[0]
                            : Array.Empty<byte>();
                        var pmd = Model.Load(pmdBytes, pmgBytes);
                        var allLooks = pmd.Looks.Select(l => l.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
                        var allVars = pmd.Variants.Select(v => v.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
                        if (allVars.Count > 0 && allLooks.Count > 0)
                        {
                            // Measure real 3D horizontal footprint & height from PMG vertices so cottages match low OSM houses,
                            // tall towers match skyscrapers, and giant macro complexes never clip streets!
                            var maxRadiusM = 12f;
                            var heightM = 10f;
                            var widthM = 12f;
                            var depthM = 10f;
                            if (pmgBytes.Length > 0 && pmd.Parts.Count > 0)
                            {
                                var minX = float.MaxValue;
                                var maxX = float.MinValue;
                                var minY = float.MaxValue;
                                var maxY = float.MinValue;
                                var minZ = float.MaxValue;
                                var maxZ = float.MinValue;
                                var maxAbsX = 0f;
                                var maxAbsZ = 0f;
                                var anyVert = false;
                                foreach (var part in pmd.Parts)
                                {
                                    foreach (var piece in part.Pieces)
                                    {
                                        foreach (var v in piece.Vertices)
                                        {
                                            anyVert = true;
                                            if (v.Position.X < minX) minX = v.Position.X;
                                            if (v.Position.X > maxX) maxX = v.Position.X;
                                            if (v.Position.Y < minY) minY = v.Position.Y;
                                            if (v.Position.Y > maxY) maxY = v.Position.Y;
                                            if (v.Position.Z < minZ) minZ = v.Position.Z;
                                            if (v.Position.Z > maxZ) maxZ = v.Position.Z;
                                            var ax = MathF.Abs(v.Position.X);
                                            var az = MathF.Abs(v.Position.Z);
                                            if (ax > maxAbsX) maxAbsX = ax;
                                            if (az > maxAbsZ) maxAbsZ = az;
                                        }
                                    }
                                }
                                if (anyVert)
                                {
                                    maxRadiusM = MathF.Sqrt(maxAbsX * maxAbsX + maxAbsZ * maxAbsZ);
                                    widthM = MathF.Max(2f, maxX - minX);
                                    depthM = MathF.Max(2f, maxZ - minZ);
                                    heightM = MathF.Max(2.5f, maxY - MathF.Max(0f, minY));
                                    if (maxRadiusM < 2.2f || maxRadiusM > 26f || heightM < 3.2f || heightM > 65f)
                                        break; // Skip tiny props or oversized macro complexes
                                }
                            }

                            // Preserve rich non-generic architectural subtypes (shop, hotel, civic_school, farm, industrial)
                            // while refining generic heights so 25m blocks are never misfiled as detached houses!
                            var cat = initialCat is "shop" or "hotel" or "civic_school" or "farm" or "industrial"
                                ? initialCat
                                : heightM <= 10.5f ? "house"
                                : (initialCat == "commercial" || heightM >= 19f) ? "commercial"
                                : "apartment";
                            var curCatCount = categoryCounts.GetValueOrDefault(cat);
                            if (curCatCount >= maxPerCategory) break;

                            var styleTag = InferBuildingStyleTag(token, desc);
                            verified.Add(new VerifiedModelAsset(
                                token, desc, allVars[0], allLooks[0], cat, maxRadiusM,
                                heightM, widthM, depthM, allLooks, allVars, styleTag));
                            categoryCounts[cat] = curCatCount + 1;
                            break;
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

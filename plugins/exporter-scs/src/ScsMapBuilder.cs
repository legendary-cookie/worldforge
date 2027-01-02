using System.Globalization;
using System.IO.Compression;
using System.Numerics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using TruckLib;
using TruckLib.Models;
using TruckLib.Models.Ppd;
using TruckLib.ScsMap;

namespace WorldForge.ExporterScs;

public sealed record AtlasPartOptions(
    string AtlasWorldName,
    string PartTag,
    int SectorOffsetX,
    int SectorOffsetZ,
    string? DisplayTitle = null);

public sealed record AtlasCorePartSpec(
    [property: System.Text.Json.Serialization.JsonPropertyName("part_tag")] string PartTag,
    [property: System.Text.Json.Serialization.JsonPropertyName("label")] string Label,
    [property: System.Text.Json.Serialization.JsonPropertyName("gateway_ferry_token")] string GatewayFerryToken,
    [property: System.Text.Json.Serialization.JsonPropertyName("gateway_ferry_name")] string GatewayFerryName,
    [property: System.Text.Json.Serialization.JsonPropertyName("origin_lat")] double OriginLat,
    [property: System.Text.Json.Serialization.JsonPropertyName("origin_lon")] double OriginLon,
    [property: System.Text.Json.Serialization.JsonPropertyName("bounds_min_x")] float BoundsMinX,
    [property: System.Text.Json.Serialization.JsonPropertyName("bounds_max_x")] float BoundsMaxX,
    [property: System.Text.Json.Serialization.JsonPropertyName("bounds_min_z")] float BoundsMinZ,
    [property: System.Text.Json.Serialization.JsonPropertyName("bounds_max_z")] float BoundsMaxZ,
    [property: System.Text.Json.Serialization.JsonPropertyName("spawn_position")] float[] SpawnPosition,
    [property: System.Text.Json.Serialization.JsonPropertyName("spawn_rotation")] float[]? SpawnRotation = null);

public sealed record AtlasCoreManifest(
    [property: System.Text.Json.Serialization.JsonPropertyName("atlas_world")] string AtlasWorldName,
    [property: System.Text.Json.Serialization.JsonPropertyName("parts")] List<AtlasCorePartSpec> Parts);

public sealed record AtlasCoreExportResult(
    string ScsArchivePath,
    string StagingDir,
    string AtlasWorldName,
    string GameTarget,
    string Sha256,
    string MetadataPath,
    string ExportId,
    string PackageVersion,
    int PartCount,
    int FerryConnectionCount);

public sealed record ExportResult(
    string ScsArchivePath,
    string StagingDir,
    int RoadCount,
    int BuildingCount,
    int CutPlaneCount,
    string GameTarget = "ets2",
    string Sha256 = "",
    string MetadataPath = "",
    int PatchCount = 0,
    int FerryPortCount = 0,
    int FuelStationCount = 0,
    int AttachedJunctionConnections = 0,
    bool StarterHubConnectedToRoadGraph = false,
    int ConnectedCompanyDepots = 0,
    int SourceBuildingCount = 0,
    int BuildingBudgetPerTile = 0,
    double BuildingRetentionPct = 0.0,
    int RoadsideBuildingCount = 0,
    int LandmarkBuildingCount = 0,
    int CompaniesReachableFromGarage = 0,
    int TotalCompanyDepots = 0,
    bool HasPlayableDeliveryRoute = false,
    string SpawnAnchorType = "",
    float[]? SpawnPosition = null,
    float SpawnGroundClearanceM = 0f,
    int MultilaneRoadCount = 0,
    int SidewalkRoadCount = 0,
    int RailingRoadCount = 0,
    int LampRoadCount = 0,
    int SignCount = 0,
    int BorderCrossingCount = 0,
    int RoundaboutCount = 0,
    int DealerCount = 0,
    int TunnelRoadCount = 0,
    bool IsLeftHandTraffic = false,
    string ExportId = "",
    string PackageVersion = "",
    int BorderCheckpointCount = 0,
    int UniqueBuildingModelCount = 0,
    int UniqueBuildingLookVariantCount = 0,
    int UrbanPropCount = 0,
    int LandmarkModelCount = 0,
    int CornerBuildingCount = 0,
    int ParkAreaCount = 0,
    int PlaygroundPropCount = 0,
    int PitchPropCount = 0,
    int WalkwaySegmentCount = 0,
    int FootbridgeCount = 0,
    int WalkwayTunnelCount = 0,
    int DrivewaySegmentCount = 0,
    int ParkingLotCount = 0,
    int PlazaAreaCount = 0,
    int CrosswalkSignCount = 0,
    int StreetFurnitureCount = 0,
    int TunnelPortalCount = 0,
    int DirtRoadCount = 0,
    int ProceduralBuildingCount = 0,
    int DynamicStreetSignCount = 0,
    int LivingMoverCount = 0,
    bool HomeSpawnAnchored = false,
    int ProceduralBlockCount = 0,
    int GroundBlockCount = 0,
    int SidewalkApronCount = 0,
    int WalkPathSegmentsDraped = 0,
    int ZebraCrosswalkCount = 0,
    int SteppedPartCount = 0,
    int BoulevardTreeCount = 0,
    int ParkedCarCount = 0,
    int NeonSignCount = 0,
    int AwningCount = 0,
    int RoadMarkingCount = 0,
    int SeawallSegmentCount = 0,
    int IconicBridgeCount = 0,
    int HighwayGantryCount = 0,
    int UrbanBlockTileCount = 0,
    int BusBayCount = 0,
    string AtlasWorldName = "",
    string PartTag = "",
    int SectorOffsetX = 0,
    int SectorOffsetZ = 0,
    int[][]? EmittedSectors = null,
    string GatewayFerryToken = "",
    string GatewayFerryName = "",
    float BoundsMinX = 0f,
    float BoundsMaxX = 0f,
    float BoundsMinZ = 0f,
    float BoundsMaxZ = 0f,
    float[]? SpawnRotation = null);

public sealed record GraphReachabilityReport(
    bool StarterHubConnectedToRoadGraph,
    int ReachableRoadsFromGarage,
    int ReachablePrefabsFromGarage,
    int ConnectedCompanyDepots,
    int TotalCompanyDepots,
    int ConnectedFuelStations,
    int TotalFuelStations,
    bool TraversedJunctionToExternalRoad,
    int CompaniesReachableFromGarage = 0,
    bool HasPlayableDeliveryRoute = false,
    int UnassignedCompanyCount = 0,
    int UnassignedGarageCount = 0);

public static class ScsMapBuilder
{
    public const string ExporterVersion = "0.18.0";

    private static readonly UTF8Encoding Utf8NoBom = new(encoderShouldEmitUTF8Identifier: false);

    public static int ResolveBuildingBudget(string perfTier, int? explicitBudget = null)
    {
        if (explicitBudget.HasValue && explicitBudget.Value > 0)
        {
            return Math.Clamp(explicitBudget.Value, 50, 10_000);
        }
        return perfTier switch
        {
            "ultra-light" => 600,
            "high" => 3500,
            "ultra" => 6000,
            _ => 1800,
        };
    }

    private sealed class PlacedJunction(
        Vector2 center,
        Prefab prefab,
        PrefabDescriptor ppd,
        float yaw,
        int[]? nodeLaneCounts = null,
        float armRadius = 20f,
        bool isRoundabout = false)
    {
        public Vector2 Center { get; } = center;
        public Prefab Prefab { get; } = prefab;
        public PrefabDescriptor Descriptor { get; } = ppd;
        public float Yaw { get; } = yaw;
        public int[] NodeLaneCounts { get; } = nodeLaneCounts ?? ComputePrefabNodeLaneCounts(ppd);
        public float ArmRadius { get; } = armRadius;
        public bool IsRoundabout { get; } = isRoundabout;
        public HashSet<ushort> UsedNodes { get; } = [];

        public int GetArmLaneCount(ushort nodeIdx) =>
            nodeIdx < NodeLaneCounts.Length ? NodeLaneCounts[nodeIdx] : 1;
    }

    private sealed record RoadSeg2D(Vector2 A, Vector2 B, bool IsMajor, float HalfWidthM = 4.95f, sbyte ZLayer = 0);
    private sealed record RoadNodeAnchor(Vector3 WorldPos, TileVectorsDto Tile, float OffX, float OffZ, bool IsMajor);
    private sealed record OsmRoadMeta(string RoadClass, bool IsBridge, TileVectorsDto Tile, float OffX, float OffZ, bool IsMajor, int SegIdx, bool IsUrban = false, bool IsTunnel = false, string BridgeStructure = "", string RouteRef = "", string Destination = "", string Name = "", byte Lanes = 2);
    private sealed record CityRecord(string Token, string DisplayName, float X, float Y, float Z, int Priority, TileVectorsDto Tile, float OffX, float OffZ);
    private sealed record FuelCandidate(TileVectorsDto Tile, float OffX, float OffZ, PropDto Prop);
    private sealed record CompanyPlacementRecord(string CompanyToken, string CityToken, string PrefabToken, Vector3 Position);
    private sealed record SpawnPose(
        Vector3 Position,
        Quaternion Rotation,
        string AnchorType,
        float GroundClearanceM,
        ulong? AnchorRoadUid = null,
        float AnchorRoadT = 0.5f,
        float LaneOffsetM = 0f,
        bool FlipDir = false);
    private sealed record StitchedRoadChain(string RoadClass, byte Lanes, float WidthM, sbyte ZLayer, List<double[]> PointsXyz, int Priority, string Surface = "asphalt", string BridgeStructure = "", string RouteRef = "", string Destination = "", string Name = "");
    private sealed record JunctionCandidate(JunctionDto Base, int TwoLaneIncidentCount, int OneLaneIncidentCount, double? MajorAxisAngleRad);

    private sealed class RoadGraphState(
        Map map,
        AssetCatalogInfo assets,
        Dictionary<string, LoadedPrefabData> prefabCache,
        List<Road> createdOsmRoads,
        HashSet<ulong> osmRoadUids,
        Dictionary<ulong, OsmRoadMeta> osmRoadMeta,
        List<PlacedJunction> allPlacedJunctions,
        List<RoadSeg2D> allRoadSegments2D,
        List<(Vector2 Center, float Radius)> reservedZones,
        BoundsTracker bounds,
        string? grassMat,
        string? forestVeg,
        string? guardrailTok,
        string? bridgeRailTok,
        List<TileContext>? tileContexts = null,
        bool isLeftHandTraffic = false)
    {
        public Map Map { get; } = map;
        public AssetCatalogInfo Assets { get; } = assets;
        public bool IsLeftHandTraffic { get; } = isLeftHandTraffic;
        public VerifiedPrefabAsset? Cross4Asset => (IsLeftHandTraffic ? Assets.PrefabCross4Uk : null) ?? Assets.PrefabCross4;
        public Dictionary<string, LoadedPrefabData> PrefabCache { get; } = prefabCache;
        public List<Road> CreatedOsmRoads { get; } = createdOsmRoads;
        public HashSet<ulong> OsmRoadUids { get; } = osmRoadUids;
        public Dictionary<ulong, OsmRoadMeta> OsmRoadMeta { get; } = osmRoadMeta;
        public List<PlacedJunction> AllPlacedJunctions { get; } = allPlacedJunctions;
        public List<RoadSeg2D> AllRoadSegments2D { get; } = allRoadSegments2D;
        public List<(Vector2 Center, float Radius)> ReservedZones { get; } = reservedZones;
        public BoundsTracker Bounds { get; } = bounds;
        public string? GrassMat { get; } = grassMat;
        public string? ForestVeg { get; } = forestVeg;
        public string? GuardrailTok { get; } = guardrailTok;
        public string? BridgeRailTok { get; } = bridgeRailTok;
        public List<TileContext> TileContexts { get; } = tileContexts ?? [];

        public (TileVectorsDto Tile, float OffX, float OffZ) ResolveTileForWorld(
            Vector2 worldPt,
            TileVectorsDto fallbackTile,
            float fallbackOffX,
            float fallbackOffZ)
        {
            foreach (var tc in TileContexts)
            {
                if (worldPt.X >= tc.OffX && worldPt.X <= tc.OffX + 4000f
                    && worldPt.Y >= tc.OffZ && worldPt.Y <= tc.OffZ + 4000f)
                {
                    return (tc.Tile, tc.OffX, tc.OffZ);
                }
            }
            return (fallbackTile, fallbackOffX, fallbackOffZ);
        }
    }

    private sealed record TileContext(
        TileVectorsDto Tile,
        float OffX,
        float OffZ,
        List<RoadSeg2D> RoadSegments2D,
        List<Vector2> BuildingCenters2D);

    private sealed class BoundsTracker
    {
        public float MinX = float.MaxValue;
        public float MaxX = float.MinValue;
        public float MinZ = float.MaxValue;
        public float MaxZ = float.MinValue;

        public void Include(float x, float z)
        {
            if (float.IsNaN(x) || float.IsNaN(z) || float.IsInfinity(x) || float.IsInfinity(z)) return;
            if (x < MinX) MinX = x;
            if (x > MaxX) MaxX = x;
            if (z < MinZ) MinZ = z;
            if (z > MaxZ) MaxZ = z;
        }

        public bool HasPoints => MinX <= MaxX && MinZ <= MaxZ;
    }

    public static ExportResult Export(
        IrDataset ir,
        string outDir,
        string modName,
        string dlcMode,
        string perfTier,
        string gameTarget = "ets2",
        string? gameDir = null,
        bool requireInstalledGame = true,
        int? buildingBudgetPerTile = null,
        AtlasPartOptions? atlasPart = null)
    {
        if (atlasPart is not null)
        {
            var tag = atlasPart.PartTag.Trim().ToLowerInvariant();
            if (tag.Length != 2 || !tag.All(c => (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z')))
                throw new ArgumentException($"Invalid atlas PartTag '{atlasPart.PartTag}' (expected 2-char [0-9a-z])");
            if (string.IsNullOrWhiteSpace(atlasPart.AtlasWorldName)
                || !atlasPart.AtlasWorldName.All(c => (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_'))
                throw new ArgumentException($"Invalid AtlasWorldName '{atlasPart.AtlasWorldName}'");
            atlasPart = atlasPart with { PartTag = tag };
        }
        var partTag = atlasPart?.PartTag;
        var target = GameProbe.NormalizeGameTarget(gameTarget);
        // Normalize high-altitude plateaus & extreme alpine elevations (e.g. Gotthard Alps 1425m, Andes, Denver)
        // into ETS2's safe vertical coordinate envelope [12m, 612m] so the engine NEVER logs
        // "<ERROR> suspicious Y pos!" while preserving 100% of real terrain relief!
        ir = NormalizeElevationsForEngine(ir);
        var inspection = AssetCatalog.InspectWithCache(gameDir, dlcMode, target);
        var assets = inspection.Info;
        var prefabCache = inspection.PrefabCache;
        if (!assets.GameFound)
        {
            if (requireInstalledGame)
            {
                var expectedName = target == "ats" ? "American Truck Simulator" : "Euro Truck Simulator 2";
                throw new InvalidOperationException(
                    $"{expectedName} installation was not found on this PC. Install {target.ToUpperInvariant()} or switch the Truck Sim Target.");
            }
            assets = AssetCatalog.MockForTarget(target);
        }

        var stagingDir = Path.Combine(outDir, $"{modName}_{target}_staging");
        if (Directory.Exists(stagingDir))
        {
            Directory.Delete(stagingDir, recursive: true);
        }
        Directory.CreateDirectory(stagingDir);

        var map = new Map
        {
            NormalScale = ir.Manifest.Scale switch
            {
                "OneToFive" => 5,
                "OneToTen" => 10,
                "OneToNineteen" => 19,
                "OneToFifty" => 50,
                "OneToOneHundred" => 100,
                "OneToTwoHundredFifty" => 250,
                _ => 1,
            },
            CityScale = 1,
        };

        var motorway3Look = assets.RoadMotorway3 ?? assets.RoadMotorway ?? (assets.IsAts ? "us_hw_2" : "ger14");
        var motorwayLook = assets.RoadMotorway ?? (assets.IsAts ? "us_hw_2" : "ger11");
        var boulevardLook = assets.RoadBoulevard ?? (assets.IsAts ? motorwayLook : "ger29");
        var primaryLook = assets.RoadPrimary ?? (assets.IsAts ? motorwayLook : "ger1");
        var urbanLook = assets.RoadUrban ?? primaryLook;
        var grassMat = assets.TerrainGrass ?? (assets.IsAts ? null : "2");
        var meadowMat = assets.TerrainMeadow ?? grassMat;
        var farmlandMat = assets.TerrainFarmland ?? grassMat;
        var rockMat = assets.TerrainRock ?? grassMat;
        var urbanMat = assets.TerrainUrban ?? grassMat;
        var urbanTilesMat = assets.TerrainUrbanTiles ?? urbanMat ?? grassMat;
        var desertMat = assets.TerrainDesert ?? (assets.IsAts ? farmlandMat : "3");
        var snowMat = assets.TerrainSnow ?? (assets.IsAts ? rockMat : "11");
        var waterMat = assets.TerrainWater ?? (assets.IsAts ? null : "7");
        var isAridBiome = IsAridDesertBiome(ir.Manifest.OriginLat, ir.Manifest.OriginLon);
        var defaultRoadEmbankmentMat = isAridBiome ? (desertMat ?? grassMat) : grassMat;
        var forestVeg = assets.VegetationForest;
        var guardrailTok = assets.RailingGuardrail;
        var bridgeRailTok = assets.RailingBridge;
        var bridgeLook = assets.RoadBridge ?? primaryLook;

        var originSwLat = ir.Manifest.OriginSwLat ?? ir.Manifest.OriginLat;
        var originSwLon = ir.Manifest.OriginSwLon ?? ir.Manifest.OriginLon;
        var projectionSpanLonDeg = ir.Manifest.ProjectionSpanLonDeg;

        var isLhdRegion = !assets.IsAts && IsLeftHandDrivingRegion(ir.Manifest.OriginLat, ir.Manifest.OriginLon);
        var resolvedGeoRegion = assets.IsAts
            ? ResolveAtsState(ir.Manifest.OriginLat, ir.Manifest.OriginLon)
            : ResolveEts2Country(ir.Manifest.OriginLat, ir.Manifest.OriginLon);
        var fallbackRegion = assets.IsAts ? "california" : (isLhdRegion ? "uk" : "germany");
        var defaultRegion = ResolveValidRegion(
            isLhdRegion && resolvedGeoRegion == "unknown" ? "uk" : resolvedGeoRegion,
            fallbackRegion,
            assets.CountryIds);
        byte defaultCountryId = 0;
        if (assets.CountryIds is not null)
        {
            assets.CountryIds.TryGetValue(defaultRegion, out defaultCountryId);
        }

        var scaleDiv = Math.Max(1.0, map.NormalScale);

        var buildingCapPerTile = ResolveBuildingBudget(perfTier, buildingBudgetPerTile);
        var roadSegCapPerTile = perfTier switch
        {
            "ultra-light" => 900,
            "high" => 3600,
            "ultra" => 5000,
            _ => 2200,
        };
        var patchGridN = perfTier switch
        {
            "ultra-light" => 16,
            "high" or "ultra" => 28,
            _ => 24,
        };

        var roadCount = 0;
        var buildingCount = 0;
        var sourceBuildingCount = 0;
        var roadsideBuildingCount = 0;
        var landmarkBuildingCount = 0;
        var cutPlaneCount = 0;
        var patchCount = 0;
        var fuelStationCount = 0;
        var attachedJunctionConnections = 0;

        var sumX = 0.0;
        var sumY = 0.0;
        var sumZ = 0.0;
        var ptTotal = 0;

        var bounds = new BoundsTracker();
        var usedCityTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var discoveredCities = new List<CityRecord>();
        var reservedClearZones = new List<(Vector2 Center, float Radius)>();
        var allRoadSegments2D = new List<RoadSeg2D>();
        var allRoadAnchors = new List<RoadNodeAnchor>();
        var allPlacedJunctions = new List<PlacedJunction>();
        var createdOsmRoads = new List<Road>();
        var osmRoadUids = new HashSet<ulong>();
        var osmRoadMeta = new Dictionary<ulong, OsmRoadMeta>();
        var fuelCandidates = new List<FuelCandidate>();
        var tileContexts = new List<TileContext>();

        // PASS 1: Stitch continuous OSM polylines, place multi-way junctions, build connected road network
        foreach (var tile in ir.Tiles)
        {
            sourceBuildingCount += tile.Buildings.Count;
            if (!TryParseTileOffset(tile.TileId, out var tx, out var ty))
                throw new InvalidDataException($"Malformed or non-canonical tile identifier in IR manifest: '{tile.TileId}'");
            var offX = tx * 4000f;
            var offZ = -ty * 4000f;

            var stitchedRoads = StitchTileRoads(tile.Roads);
            var combinedJunctions = BuildJunctionCandidates(tile.Junctions, stitchedRoads, assets.IsAts);
            var placedJunctions = combinedJunctions.Count > 0
                ? PlaceJunctionPrefabs(map, assets, prefabCache, combinedJunctions, tile.Elevation, tile.Landcover, offX, offZ, reservedClearZones, bounds, isLhdRegion)
                : new List<PlacedJunction>();
            allPlacedJunctions.AddRange(placedJunctions);

            var tileRoadSegs2D = new List<RoadSeg2D>();
            var tileMotorwaySegs3D = new List<(Vector3 A, Vector3 B)>();
            var tileRoadSegs = 0;

            var tileCityCenters2D = (tile.EconomyAdmin ?? [])
                .Where(e => e.Kind is "city" or "town" or "suburb")
                .Select(e => new Vector2((float)e.X + offX, (float)e.Y + offZ))
                .ToList();
            var urbanCityRadius = MathF.Max(140f, 650f / (float)scaleDiv);
            var bldUrbanGrid = BuildLocalBuildingCountGrid(tile.Buildings, offX, offZ, cellSize: 32f);

            var orderedRoads = stitchedRoads
                .OrderBy(r => r.Priority)
                .ThenByDescending(r => EstimateRawLength(r.PointsXyz))
                .ToList();

            foreach (var road in orderedRoads)
            {
                if (tileRoadSegs >= roadSegCapPerTile) break;
                if (road.PointsXyz.Count < 2) continue;

                var isMajor = road.RoadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link"
                    or "primary" or "primary_link" or "secondary" or "secondary_link";
                var desiredLook = SelectRoadLookForChain(
                    road, assets.IsAts, motorway3Look, motorwayLook, boulevardLook, primaryLook, urbanLook, bridgeLook, assets.RoadDirt);
                var desiredLanes = GetRoadLaneCount(desiredLook);

                // Adaptive elevation-aware subdivision: keeps flat straightways up to 75m (so junctions/checkpoints
                // splice cleanly), while automatically refining sloped or hillcrest segments down to 30m so roads
                // hug real hills & valleys with ZERO straight-chord floating gaps!
                var pts = SubdividePolyline(road.PointsXyz, offX, offZ, 75f, 3.0f, road.ZLayer == 0 ? tile.Elevation : null, slopedMaxSegLen: 30f);
                if (pts.Count < 2 || PolylineLength(pts) < 20f) continue;

                // Insert split vertices wherever a polyline passes over a placed junction prefab
                // at compatible elevation so cross-streets attach cleanly while elevated overpasses stay grade-separated!
                pts = InsertJunctionSplitPoints(pts, placedJunctions, 26f, road.ZLayer);

                for (var i = 0; i < pts.Count; i++)
                {
                    sumX += pts[i].X;
                    sumY += pts[i].Y;
                    sumZ += pts[i].Z;
                    ptTotal++;
                    bounds.Include(pts[i].X, pts[i].Z);
                    if (i == 0 || i == pts.Count - 1 || i % 3 == 0)
                    {
                        allRoadAnchors.Add(new RoadNodeAnchor(pts[i], tile, offX, offZ, isMajor));
                    }
                    if (i > 0)
                    {
                        var seg2d = new RoadSeg2D(new Vector2(pts[i - 1].X, pts[i - 1].Z), new Vector2(pts[i].X, pts[i].Z), isMajor, 4.95f, road.ZLayer);
                        tileRoadSegs2D.Add(seg2d);
                        allRoadSegments2D.Add(seg2d);
                    }
                }

                Road? seg = null;
                for (var i = 0; i < pts.Count - 1; i++)
                {
                    if (tileRoadSegs >= roadSegCapPerTile) break;
                    var p0 = pts[i];
                    var p1 = pts[i + 1];
                    var segDir2D = new Vector2(p1.X - p0.X, p1.Z - p0.Z);
                    if (segDir2D.LengthSquared() < 4.0f) continue;
                    var segDirNorm = Vector2.Normalize(segDir2D);

                    var activeLanes = seg is not null ? GetRoadLaneCount(seg.RoadType.ToString()) : desiredLanes;
                    var snapMaxVert = road.ZLayer == 0 ? 10.0f : 7.5f;
                    var canSnapStart = seg is null && (road.ZLayer == 0 || i == 0);
                    var canSnapEnd = road.ZLayer == 0 || i + 1 == pts.Count - 1;

                    // Only snap to a free junction arm whose outward direction, lane count, and elevation match!
                    // Elevated bridges/overpasses (ZLayer != 0) ONLY snap at their outer abutments (never interior vertices!).
                    (PlacedJunction Junction, ushort NodeIndex, Vector3 NodePos, int ArmLanes)? snappedStart = null;
                    if (canSnapStart)
                    {
                        snappedStart = TryFindFreeJunctionNode(placedJunctions, p0, 38f, expectedArmOutDir: segDirNorm, requiredLaneCount: desiredLanes, maxVerticalDiff: snapMaxVert);
                        if (!snappedStart.HasValue && desiredLanes == 2 && road.RoadClass is not ("motorway" or "trunk"))
                        {
                            snappedStart = TryFindFreeJunctionNode(placedJunctions, p0, 38f, expectedArmOutDir: segDirNorm, requiredLaneCount: 1, maxVerticalDiff: snapMaxVert);
                        }
                        else if (!snappedStart.HasValue && desiredLanes == 1 && road.RoadClass is "primary" or "primary_link" or "secondary" or "secondary_link" or "tertiary")
                        {
                            snappedStart = TryFindFreeJunctionNode(placedJunctions, p0, 38f, expectedArmOutDir: segDirNorm, requiredLaneCount: 2, maxVerticalDiff: snapMaxVert);
                        }
                    }

                    var segLanes = snappedStart?.ArmLanes ?? activeLanes;
                    (PlacedJunction Junction, ushort NodeIndex, Vector3 NodePos, int ArmLanes)? snappedEnd = null;
                    if (canSnapEnd)
                    {
                        snappedEnd = TryFindFreeJunctionNode(placedJunctions, p1, 38f, expectedArmOutDir: -segDirNorm, requiredLaneCount: segLanes, maxVerticalDiff: snapMaxVert);
                        if (!snappedEnd.HasValue && seg is null && !snappedStart.HasValue && desiredLanes == 2 && road.RoadClass is not ("motorway" or "trunk"))
                        {
                            snappedEnd = TryFindFreeJunctionNode(placedJunctions, p1, 38f, expectedArmOutDir: -segDirNorm, requiredLaneCount: 1, maxVerticalDiff: snapMaxVert);
                            if (snappedEnd.HasValue) segLanes = snappedEnd.Value.ArmLanes;
                        }
                        else if (!snappedEnd.HasValue && seg is null && !snappedStart.HasValue && desiredLanes == 1 && road.RoadClass is "primary" or "primary_link" or "secondary" or "secondary_link" or "tertiary")
                        {
                            snappedEnd = TryFindFreeJunctionNode(placedJunctions, p1, 38f, expectedArmOutDir: -segDirNorm, requiredLaneCount: 2, maxVerticalDiff: snapMaxVert);
                            if (snappedEnd.HasValue) segLanes = snappedEnd.Value.ArmLanes;
                        }
                    }

                    if (snappedStart.HasValue && snappedEnd.HasValue
                        && snappedStart.Value.Junction == snappedEnd.Value.Junction)
                    {
                        seg = null;
                        continue;
                    }

                    // Validate start snap alignment & length (require >= 5m and stricter tangent on roundabouts)
                    if (snappedStart.HasValue)
                    {
                        var outVec = new Vector2(p1.X - snappedStart.Value.NodePos.X, p1.Z - snappedStart.Value.NodePos.Z);
                        var startArmOut = GetJunctionArmOutwardDir(snappedStart.Value.Junction, snappedStart.Value.NodeIndex);
                        var minDotStart = snappedStart.Value.Junction.IsRoundabout ? 0.58f : 0.30f;
                        if (outVec.Length() < 5f || Vector2.Dot(Vector2.Normalize(outVec), startArmOut) < minDotStart)
                        {
                            snappedStart = null;
                            if (segLanes != activeLanes)
                            {
                                segLanes = activeLanes;
                                if (snappedEnd.HasValue && snappedEnd.Value.ArmLanes != segLanes)
                                {
                                    snappedEnd = TryFindFreeJunctionNode(placedJunctions, p1, 38f, expectedArmOutDir: -segDirNorm, requiredLaneCount: segLanes, maxVerticalDiff: snapMaxVert);
                                }
                            }
                        }
                    }

                    var startPos = snappedStart?.NodePos ?? p0;
                    var endPos = p1;

                    // Verify incoming direction compatibility against the live arm outward vector
                    var canAttachEnd = false;
                    if (snappedEnd.HasValue)
                    {
                        var incomingDir = new Vector2(snappedEnd.Value.NodePos.X - startPos.X, snappedEnd.Value.NodePos.Z - startPos.Z);
                        var armOut = GetJunctionArmOutwardDir(snappedEnd.Value.Junction, snappedEnd.Value.NodeIndex);
                        var minDotEnd = snappedEnd.Value.Junction.IsRoundabout ? 0.58f : 0.25f;
                        if (incomingDir.Length() >= 5f && Vector2.Dot(Vector2.Normalize(incomingDir), -armOut) > minDotEnd)
                        {
                            endPos = snappedEnd.Value.NodePos;
                            canAttachEnd = true;
                        }
                        else
                        {
                            // Never emit a detached dead-end road stub pointing 6-18m into the side of an intersection!
                            seg = null;
                            continue;
                        }
                    }

                    // Never draw an unattached surface road segment slicing straight across a roundabout center island
                    // (grade-separated bridges/overpasses > 4.5m above the roundabout pass cleanly overhead!)
                    var segMidY = (startPos.Y + endPos.Y) * 0.5f;
                    if (placedJunctions.Any(pj => pj.IsRoundabout
                        && (!snappedStart.HasValue || snappedStart.Value.Junction != pj)
                        && (!snappedEnd.HasValue || snappedEnd.Value.Junction != pj)
                        && MathF.Abs(segMidY - (pj.Prefab.Nodes.Count > 0 ? pj.Prefab.Nodes[0].Position.Y : segMidY)) <= 4.5f
                        && SegmentDistanceToPoint2D(new Vector2(startPos.X, startPos.Z), new Vector2(endPos.X, endPos.Z), pj.Center) < pj.ArmRadius - 3f))
                    {
                        seg = null;
                        continue;
                    }

                    if (Vector3.Distance(startPos, endPos) < 2.0f) continue;

                    // Select lane-matched road look (0m-median un22 when touching 2-lane junctions, un22_2m/un33_2m on open motorways)
                    var segRoadLook = segLanes switch
                    {
                        3 => motorway3Look,
                        2 => (snappedStart.HasValue || canAttachEnd)
                            ? boulevardLook
                            : (desiredLook == motorwayLook ? motorwayLook : boulevardLook),
                        _ => desiredLanes == 1 ? desiredLook : primaryLook,
                    };

                    // Never draw a surface street slicing at-grade right through a divided motorway's crash barriers!
                    if (road.ZLayer == 0 && !IsDividedMotorwayRoad(segRoadLook) && tileMotorwaySegs3D.Count > 0)
                    {
                        var sA = new Vector2(startPos.X, startPos.Z);
                        var sB = new Vector2(endPos.X, endPos.Z);
                        var midY = (startPos.Y + endPos.Y) * 0.5f;
                        var cutsMotorway = tileMotorwaySegs3D.Any(mw =>
                            MathF.Abs(midY - (mw.A.Y + mw.B.Y) * 0.5f) < 5.5f
                            && SegmentsCross2DStatic(sA, sB, new Vector2(mw.A.X, mw.A.Z), new Vector2(mw.B.X, mw.B.Z)));
                        if (cutsMotorway)
                        {
                            seg = null;
                            continue;
                        }
                    }

                    var attachedStart = false;
                    var reversedFromOrigin = false;
                    if (snappedStart.HasValue)
                    {
                        try
                        {
                            if (snappedStart.Value.NodeIndex == snappedStart.Value.Junction.Prefab.Origin)
                            {
                                // Origin node[0] is IsRed=True pointing INTO the junction, so NEVER call AppendRoad(0, ...)
                                // (which creates a 180-deg backward tangent loop). Instead, walk forward along the remaining
                                // polyline until the next junction or polyline end and build that ENTIRE sub-chain in reverse
                                // flowing continuously into Attach(0, seg.ForwardNode) — eliminating head-to-head BackwardNode splits!
                                var builtSubChain = false;
                                if (!canAttachEnd && !snappedEnd.HasValue && i + 1 < pts.Count - 1)
                                {
                                    var endIdx = i + 1;
                                    (PlacedJunction Junction, ushort NodeIndex, Vector3 NodePos, int ArmLanes)? farEndSnap = null;
                                    var maxExtra = Math.Max(0, roadSegCapPerTile - tileRoadSegs - 1);
                                    while (endIdx < pts.Count - 1 && (endIdx - i) < maxExtra)
                                    {
                                        var pa = pts[endIdx];
                                        var pb = pts[endIdx + 1];
                                        var dv = new Vector2(pb.X - pa.X, pb.Z - pa.Z);
                                        if (dv.LengthSquared() < 4.0f) break;
                                        var dn = Vector2.Normalize(dv);
                                        var farMidY = (pa.Y + pb.Y) * 0.5f;
                                        if (road.ZLayer == 0 && !IsDividedMotorwayRoad(segRoadLook) && tileMotorwaySegs3D.Count > 0)
                                        {
                                            var sA = new Vector2(pa.X, pa.Z);
                                            var sB = new Vector2(pb.X, pb.Z);
                                            if (tileMotorwaySegs3D.Any(mw =>
                                                MathF.Abs(farMidY - (mw.A.Y + mw.B.Y) * 0.5f) < 5.5f
                                                && SegmentsCross2DStatic(sA, sB, new Vector2(mw.A.X, mw.A.Z), new Vector2(mw.B.X, mw.B.Z))))
                                                break;
                                        }
                                        if (placedJunctions.Any(pj => pj.IsRoundabout
                                            && pj != snappedStart.Value.Junction
                                            && MathF.Abs(farMidY - (pj.Prefab.Nodes.Count > 0 ? pj.Prefab.Nodes[0].Position.Y : farMidY)) <= 4.5f
                                            && SegmentDistanceToPoint2D(new Vector2(pa.X, pa.Z), new Vector2(pb.X, pb.Z), pj.Center) < pj.ArmRadius - 3f))
                                            break;

                                        var canSnapFar = road.ZLayer == 0 || endIdx + 1 == pts.Count - 1;
                                        if (canSnapFar)
                                        {
                                            var fs = TryFindFreeJunctionNode(placedJunctions, pb, 38f, expectedArmOutDir: -dn, requiredLaneCount: segLanes, maxVerticalDiff: snapMaxVert);
                                            if (fs.HasValue && fs.Value.Junction != snappedStart.Value.Junction)
                                            {
                                                var inc = new Vector2(fs.Value.NodePos.X - pa.X, fs.Value.NodePos.Z - pa.Z);
                                                var armOut = GetJunctionArmOutwardDir(fs.Value.Junction, fs.Value.NodeIndex);
                                                var minDot = fs.Value.Junction.IsRoundabout ? 0.58f : 0.25f;
                                                if (inc.Length() >= 5f && Vector2.Dot(Vector2.Normalize(inc), -armOut) > minDot
                                                    && fs.Value.NodeIndex != fs.Value.Junction.Prefab.Origin)
                                                {
                                                    farEndSnap = fs;
                                                    endIdx++;
                                                    break;
                                                }
                                                // If next junction is an Origin arm or incompatible angle, stop cleanly before it
                                                break;
                                            }
                                        }
                                        endIdx++;
                                    }

                                    if (endIdx > i + 1)
                                    {
                                        var rawRevPts = new List<Vector3>(endIdx - i + 1);
                                        for (var k = endIdx; k > i; k--)
                                        {
                                            rawRevPts.Add(k == endIdx && farEndSnap.HasValue ? farEndSnap.Value.NodePos : pts[k]);
                                        }
                                        rawRevPts.Add(startPos);

                                        // Filter out near-coincident intermediate vertices (< 5m) so TruckLib Hermite
                                        // PolylineLength.Calculate can NEVER encounter a zero-length degenerate spline!
                                        var revPts = new List<Vector3>(rawRevPts.Count) { rawRevPts[0] };
                                        for (var r = 1; r < rawRevPts.Count - 1; r++)
                                        {
                                            var cur = rawRevPts[r];
                                            if (Vector3.Distance(revPts[^1], cur) >= 5.5f && Vector3.Distance(cur, startPos) >= 5.5f)
                                                revPts.Add(cur);
                                        }
                                        if (Vector3.Distance(revPts[^1], startPos) >= 5.0f)
                                            revPts.Add(startPos);

                                        if (revPts.Count >= 2)
                                        {
                                        var createdRevSegs = new List<Road>(revPts.Count - 1);
                                        try
                                        {
                                            Road revSeg;
                                            var attachedFarEnd = false;
                                            if (farEndSnap.HasValue)
                                            {
                                                revSeg = farEndSnap.Value.Junction.Prefab.AppendRoad(
                                                    farEndSnap.Value.NodeIndex, revPts[1], segRoadLook, 6f, 6f);
                                                attachedFarEnd = true;
                                            }
                                            else
                                            {
                                                revSeg = Road.Add(map, revPts[0], revPts[1], segRoadLook);
                                            }
                                            createdRevSegs.Add(revSeg);
                                            for (var r = 2; r < revPts.Count; r++)
                                            {
                                                revSeg = revSeg.Append(revPts[r]);
                                                revSeg.RoadType = new Token(segRoadLook);
                                                createdRevSegs.Add(revSeg);
                                            }
                                            snappedStart.Value.Junction.Prefab.Attach(snappedStart.Value.NodeIndex, revSeg.ForwardNode);
                                            snappedStart.Value.Junction.UsedNodes.Add(snappedStart.Value.NodeIndex);
                                            attachedJunctionConnections++;
                                            if (attachedFarEnd && farEndSnap.HasValue)
                                            {
                                                farEndSnap.Value.Junction.UsedNodes.Add(farEndSnap.Value.NodeIndex);
                                                attachedJunctionConnections++;
                                            }

                                            foreach (var rs in createdRevSegs)
                                            {
                                                var rMid = (rs.Node.Position + rs.ForwardNode.Position) * 0.5f;
                                                var rUrban = IsUrbanRoadSegment(road.RoadClass, tile.Landcover, rMid.X - offX, rMid.Z - offZ, new Vector2(rMid.X, rMid.Z), tileCityCenters2D, urbanCityRadius, bldUrbanGrid);
                                                ConfigureRoadSegment(rs, road.RoadClass, road.ZLayer > 0, defaultRoadEmbankmentMat, forestVeg, guardrailTok, bridgeRailTok, tileRoadSegs, assets.IsAts, assets, rUrban, isTunnel: road.ZLayer < 0);
                                                AssignRoadCountries(rs, rs.Node.Position, rs.ForwardNode.Position, originSwLat, originSwLon, scaleDiv, assets, defaultCountryId, projectionSpanLonDeg);
                                                createdOsmRoads.Add(rs);
                                                osmRoadUids.Add(rs.Uid);
                                                osmRoadMeta[rs.Uid] = new OsmRoadMeta(road.RoadClass, road.ZLayer > 0, tile, offX, offZ, isMajor, tileRoadSegs, rUrban, road.ZLayer < 0, road.BridgeStructure, road.RouteRef, "", road.Name, road.Lanes);
                                                if (IsDividedMotorwayRoad(segRoadLook))
                                                    tileMotorwaySegs3D.Add((rs.Node.Position, rs.ForwardNode.Position));
                                                roadCount++;
                                                tileRoadSegs++;
                                            }
                                            i = endIdx - 1;
                                            seg = null;
                                            builtSubChain = true;
                                        }
                                        catch
                                        {
                                            for (var d = createdRevSegs.Count - 1; d >= 0; d--)
                                                try { map.Delete(createdRevSegs[d]); } catch { }
                                        }
                                        }
                                    }
                                }

                                if (builtSubChain)
                                    continue;

                                seg = Road.Add(map, endPos, startPos, segRoadLook);
                                snappedStart.Value.Junction.Prefab.Attach(snappedStart.Value.NodeIndex, seg.ForwardNode);
                                snappedStart.Value.Junction.UsedNodes.Add(snappedStart.Value.NodeIndex);
                                attachedJunctionConnections++;
                                attachedStart = true;
                                reversedFromOrigin = true;
                            }
                            else
                            {
                                seg = snappedStart.Value.Junction.Prefab.AppendRoad(
                                    snappedStart.Value.NodeIndex,
                                    endPos,
                                    segRoadLook,
                                    6f,
                                    6f);
                                snappedStart.Value.Junction.UsedNodes.Add(snappedStart.Value.NodeIndex);
                                attachedJunctionConnections++;
                                attachedStart = true;
                            }
                        }
                        catch
                        {
                            var segDir = new Vector2(endPos.X - startPos.X, endPos.Z - startPos.Z);
                            if (segDir.Length() > 22f)
                            {
                                var step = Vector2.Normalize(segDir) * 18f;
                                startPos = new Vector3(startPos.X + step.X, startPos.Y, startPos.Z + step.Y);
                            }
                            seg = Road.Add(map, startPos, endPos, segRoadLook);
                        }
                    }
                    else if (seg is null)
                    {
                        seg = Road.Add(map, startPos, endPos, segRoadLook);
                    }
                    else
                    {
                        seg = seg.Append(endPos);
                        seg.RoadType = new Token(segRoadLook);
                    }

                    var attachedEnd = false;
                    if (canAttachEnd && snappedEnd.HasValue)
                    {
                        try
                        {
                            if (reversedFromOrigin)
                            {
                                // seg goes endPos -> startPos, so endPos is seg.Node!
                                // Only attach seg.Node to non-origin nodes (1..3); origin node[0] rejects Road.Node.
                                // Also guard against collapsing the segment below ETS2's ~2m minimum road length!
                                if (snappedEnd.Value.NodeIndex != snappedEnd.Value.Junction.Prefab.Origin
                                    && Vector3.Distance(seg.ForwardNode.Position, snappedEnd.Value.NodePos) >= 4.5f)
                                {
                                    snappedEnd.Value.Junction.Prefab.Attach(snappedEnd.Value.NodeIndex, seg.Node);
                                    snappedEnd.Value.Junction.UsedNodes.Add(snappedEnd.Value.NodeIndex);
                                    attachedJunctionConnections++;
                                    attachedEnd = true;
                                }
                            }
                            else if (Vector3.Distance(seg.Node.Position, snappedEnd.Value.NodePos) >= 4.5f)
                            {
                                // TruckLib supports Attach(nodeIdx, seg.ForwardNode) on ALL junction nodes (0, 1, 2, 3)!
                                snappedEnd.Value.Junction.Prefab.Attach(snappedEnd.Value.NodeIndex, seg.ForwardNode);
                                snappedEnd.Value.Junction.UsedNodes.Add(snappedEnd.Value.NodeIndex);
                                attachedJunctionConnections++;
                                attachedEnd = true;
                            }
                        }
                        catch
                        {
                            // Keep road segment detached cleanly without aborting remaining polyline
                        }
                    }

                    var mid = (startPos + endPos) * 0.5f;
                    var isUrbanSeg = IsUrbanRoadSegment(road.RoadClass, tile.Landcover, mid.X - offX, mid.Z - offZ, new Vector2(mid.X, mid.Z), tileCityCenters2D, urbanCityRadius, bldUrbanGrid);
                    ConfigureRoadSegment(seg, road.RoadClass, road.ZLayer > 0, defaultRoadEmbankmentMat, forestVeg, guardrailTok, bridgeRailTok, tileRoadSegs, assets.IsAts, assets, isUrbanSeg, isTunnel: road.ZLayer < 0);
                    AssignRoadCountries(seg, seg.Node.Position, seg.ForwardNode.Position, originSwLat, originSwLon, scaleDiv, assets, defaultCountryId, projectionSpanLonDeg);
                    createdOsmRoads.Add(seg);
                    osmRoadUids.Add(seg.Uid);
                    osmRoadMeta[seg.Uid] = new OsmRoadMeta(road.RoadClass, road.ZLayer > 0, tile, offX, offZ, isMajor, tileRoadSegs, isUrbanSeg, road.ZLayer < 0, road.BridgeStructure, road.RouteRef, reversedFromOrigin ? "" : road.Destination, road.Name, road.Lanes);
                    if (IsDividedMotorwayRoad(segRoadLook))
                    {
                        tileMotorwaySegs3D.Add((seg.Node.Position, seg.ForwardNode.Position));
                    }

                    roadCount++;
                    tileRoadSegs++;

                    if (reversedFromOrigin || attachedEnd || (snappedEnd.HasValue && !canAttachEnd))
                    {
                        seg = null;
                        // If we snapped to snappedEnd.Junction one polyline vertex early (approaching its center),
                        // skip the redundant vertex inside the junction so the next segment leaves cleanly from its center!
                        if (attachedEnd && snappedEnd.HasValue && i + 2 < pts.Count)
                        {
                            var nextP = new Vector2(pts[i + 2].X, pts[i + 2].Z);
                            var curP = new Vector2(pts[i + 1].X, pts[i + 1].Z);
                            if (Vector2.DistanceSquared(nextP, snappedEnd.Value.Junction.Center)
                                < Vector2.DistanceSquared(curP, snappedEnd.Value.Junction.Center))
                            {
                                i++;
                            }
                        }
                    }
                    _ = attachedStart;
                }
            }

            if (tile.EconomyAdmin is not null)
            {
                foreach (var ea in tile.EconomyAdmin)
                {
                    if (string.IsNullOrWhiteSpace(ea.Name)) continue;
                    var prio = ea.Kind switch
                    {
                        "city" => 0,
                        "town" => 1,
                        "village" => 2,
                        _ => 3,
                    };
                    var tok = MakeCityToken(ea.Name, ea.Id, usedCityTokens, partTag);
                    var cy = tile.Elevation?.Sample((float)ea.X, (float)ea.Y, 4000f) ?? 0f;
                    var wx = (float)ea.X + offX;
                    var wz = (float)ea.Y + offZ;
                    bounds.Include(wx, wz);
                    discoveredCities.Add(new CityRecord(tok, ea.Name, wx, cy, wz, prio, tile, offX, offZ));
                }
            }

            foreach (var p in tile.Props)
            {
                if (IsFuelOrRestProp(p.Kind))
                {
                    fuelCandidates.Add(new FuelCandidate(tile, offX, offZ, p));
                }
            }

            tileContexts.Add(new TileContext(tile, offX, offZ, tileRoadSegs2D, []));
        }

        // Merge coincident open degree-1 road endpoints to stitch remaining contiguous chains
        // (including opposite-direction seams at bridge abutments, tunnel portals, and multi-tile sector borders!)
        attachedJunctionConnections += MergeNearbyOpenRoadEndpoints(
            map, createdOsmRoads, osmRoadUids, osmRoadMeta,
            ir.Tiles.Count > 1 ? 18.0f : 12.0f,
            assets, defaultRoadEmbankmentMat, forestVeg, guardrailTok, bridgeRailTok,
            originSwLat, originSwLon, scaleDiv, defaultCountryId, projectionSpanLonDeg);

        var avgX = ptTotal > 0 ? (float)(sumX / ptTotal) : 1000f;
        var avgY = ptTotal > 0 ? (float)(sumY / ptTotal) : 0f;
        var avgZ = ptTotal > 0 ? (float)(sumZ / ptTotal) : 1000f;

        var citiesToPlace = discoveredCities
            .OrderBy(c => c.Priority)
            .Take(12)
            .ToList();

        if (citiesToPlace.Count == 0)
        {
            var fallbackTile = ir.Tiles.FirstOrDefault() ?? new TileVectorsDto("t+0000+0000", [], [], []);
            if (!TryParseTileOffset(fallbackTile.TileId, out var ftx, out var fty))
                throw new InvalidDataException($"Malformed or non-canonical tile identifier: '{fallbackTile.TileId}'");
            var fallbackOffX = ftx * 4000f;
            var fallbackOffZ = -fty * 4000f;
            var cityX = avgX;
            var cityY = avgY;
            var cityZ = avgZ;
            if (createdOsmRoads.Count > 0)
            {
                var avg2D = new Vector2(avgX, avgZ);
                var bestD2 = float.MaxValue;
                foreach (var rd in createdOsmRoads)
                {
                    var mid = (rd.Node.Position + rd.ForwardNode.Position) * 0.5f;
                    var d2 = Vector2.DistanceSquared(new Vector2(mid.X, mid.Z), avg2D);
                    if (d2 < bestD2)
                    {
                        bestD2 = d2;
                        cityX = mid.X;
                        cityY = mid.Y;
                        cityZ = mid.Z;
                    }
                }
                foreach (var tc in tileContexts)
                {
                    if (cityX >= tc.OffX && cityX <= tc.OffX + 4000f && cityZ >= tc.OffZ && cityZ <= tc.OffZ + 4000f)
                    {
                        fallbackTile = tc.Tile;
                        fallbackOffX = tc.OffX;
                        fallbackOffZ = tc.OffZ;
                        break;
                    }
                }
            }
            var fallbackTok = MakeCityToken(modName, 1, usedCityTokens, partTag);
            citiesToPlace.Add(new CityRecord(fallbackTok, modName, cityX, cityY, cityZ, 0, fallbackTile, fallbackOffX, fallbackOffZ));
        }

        // Detect optional user-pinned exact address ("Spawn Outside My Home") anchor across tiles!
        Vector2? userHomePos2D = null;
        string? userHomeLabel = null;
        foreach (var tc in tileContexts)
        {
            var hp = tc.Tile.Props.FirstOrDefault(p => string.Equals(p.Kind, "user_home_spawn", StringComparison.OrdinalIgnoreCase));
            if (hp is not null)
            {
                userHomePos2D = new Vector2((float)hp.X + tc.OffX, (float)hp.Z + tc.OffZ);
                userHomeLabel = string.IsNullOrWhiteSpace(hp.Subkind) ? "My Home" : hp.Subkind;
                break;
            }
        }

        var firstCity = citiesToPlace[0];
        var anchorTarget2D = userHomePos2D ?? new Vector2(firstCity.X, firstCity.Z);
        var hubAnchorCity = userHomePos2D.HasValue
            ? firstCity with { X = userHomePos2D.Value.X, Z = userHomePos2D.Value.Y }
            : firstCity;

        var graph = new RoadGraphState(
            map, assets, prefabCache,
            createdOsmRoads, osmRoadUids, osmRoadMeta, allPlacedJunctions,
            allRoadSegments2D, reservedClearZones, bounds,
            grassMat, forestVeg, guardrailTok, bridgeRailTok, tileContexts, isLhdRegion);

        // Select the largest connected surface OSM road component as the playable city backbone (preferring user's Home pin when set!),
        // and immediately fuse nearby road components into it BEFORE placing Starter Hub, Depots & Truck Spawn so mega-CBDs
        // (Singapore Orchard, Sao Paulo Paulista, Tokyo) unlock a full multi-depot surface street network right around home!
        var backbone = FindPlayableBackboneComponent(graph, anchorTarget2D, preferHomeAnchor: userHomePos2D.HasValue);
        if (backbone.Count > 0)
        {
            // Reserve one open 2-lane endpoint if backbone has NO 1-lane roads so pre-bridging NEVER consumes
            // the last usable Starter Hub fork attachment!
            HashSet<ulong>? reservedStarterNodeUids = null;
            var hasOneLane = backbone.Any(uid => graph.Map.MapItems.TryGetValue(uid, out var it) && it is Road r && GetRoadLaneCount(r.RoadType.ToString()) == 1);
            if (!hasOneLane)
            {
                var openTwoLaneNode = backbone
                    .Select(uid => graph.Map.MapItems.TryGetValue(uid, out var it) ? it as Road : null)
                    .Where(r => r is not null && GetRoadLaneCount(r.RoadType.ToString()) == 2)
                    .Select(r =>
                        (r!.ForwardNode.ForwardItem is null && ReferenceEquals(r.ForwardNode.BackwardItem, r)) ? r.ForwardNode
                        : ((r.Node.BackwardItem is null && ReferenceEquals(r.Node.ForwardItem, r)) ? r.Node : null))
                    .FirstOrDefault(n => n is not null);
                if (openTwoLaneNode is not null)
                    reservedStarterNodeUids = [openTwoLaneNode.Uid];
            }

            var preBridge = BridgeNearbyRoadComponents(graph, backbone, primaryLook, boulevardLook, motorway3Look, maxBridges: 140, maxDistM: 360f, reservedStarterNodeUids: reservedStarterNodeUids);
            attachedJunctionConnections += preBridge.Attachments;
            roadCount += preBridge.AddedRoads;
            var seedRoad = backbone.Select(uid => graph.Map.MapItems.TryGetValue(uid, out var it) ? it as Road : null).FirstOrDefault(r => r is not null);
            if (seedRoad is not null)
                backbone = GetConnectedComponentOf(seedRoad);
        }

        // Playable Starter Hub (Crossroad + Garage + Service) spliced into the backbone component
        var hubRes = PlaceStarterHub(graph, hubAnchorCity, primaryLook, urbanLook, boulevardLook, defaultCountryId, backbone);
        attachedJunctionConnections += hubRes.Attachments;
        roadCount += hubRes.AddedRoads;

        // Recompute the exact connected component containing the Starter Garage so ALL Company Depots
        // and Fuel Stations attach to the SAME drivable road network!
        var starterComponent = hubRes.StarterGaragePrefab is not null
            ? GetConnectedComponentOf(hubRes.StarterGaragePrefab)
            : (hubRes.HubJunction is not null ? GetConnectedComponentOf(hubRes.HubJunction.Prefab) : backbone);

        var companyTokens = assets.CompanyTokens is { Count: > 0 }
            ? assets.CompanyTokens
            : (assets.IsAts ? ["walbert", "sellgoods", "eddy"] : ["tradeaux", "stokes", "transinet"]);

        var companyRes = PlaceCompanyDepots(
            graph,
            citiesToPlace,
            usedCityTokens,
            companyTokens,
            primaryLook,
            urbanLook,
            defaultCountryId,
            starterComponent,
            hubRes.HubJunction,
            hubRes.StarterGaragePos,
            partTag);
        attachedJunctionConnections += companyRes.Attachments;
        roadCount += companyRes.AddedRoads;

        // Refresh starterComponent after adding company depots & any arterial connectors
        if (hubRes.StarterGaragePrefab is not null)
        {
            starterComponent = GetConnectedComponentOf(hubRes.StarterGaragePrefab);
        }

        var fuelRes = PlaceFuelStations(graph, fuelCandidates, urbanLook, defaultCountryId, starterComponent);
        fuelStationCount += fuelRes.PlacedCount;
        attachedJunctionConnections += fuelRes.Attachments;
        roadCount += fuelRes.AddedRoads;

        // Place a connected Brand Truck Dealer in the first city so players can buy new trucks in standalone maps!
        var dealerRes = PlaceTruckDealer(graph, firstCity, primaryLook, starterComponent, hubRes.StarterGaragePos);
        var dealerCount = dealerRes.PlacedCount;
        var dealerCityToken = dealerRes.PlacedCount > 0 ? firstCity.Token : null;
        attachedJunctionConnections += dealerRes.Attachments;
        roadCount += dealerRes.AddedRoads;
        if (dealerRes.DealerPos.HasValue)
        {
            if (Vector2.Distance(new Vector2(dealerRes.DealerPos.Value.X, dealerRes.DealerPos.Value.Z), new Vector2(firstCity.X, firstCity.Z)) > 250f)
            {
                var dCa = CityArea.Add(map, dealerRes.DealerPos.Value, firstCity.Token, 450f, 450f);
                dCa.ShowInUi = false;
            }
        }

        // Place CityAreas + intro CameraPoints after hub + company depots so every city, starter garage,
        // and depot is covered and ETS2 career intro finds a valid aerial camera point with 0 errors.
        var shownUiCityCoords = new List<Vector2>();
        foreach (var city in citiesToPlace)
        {
            var cy = SampleElevAtWorld(city.Tile, city.X, city.Z, city.OffX, city.OffZ, city.Y);
            var ca = CityArea.Add(map, new Vector3(city.X, cy, city.Z), city.Token, 650f, 650f);
            var c2 = new Vector2(city.X, city.Z);
            // Hide overlapping neighborhood labels within 450m on the GPS UI map so city names stay crisp!
            if (shownUiCityCoords.Any(p => Vector2.DistanceSquared(p, c2) < 450f * 450f))
            {
                ca.ShowInUi = false;
            }
            else
            {
                shownUiCityCoords.Add(c2);
            }
            var camTarget = city.Token == firstCity.Token && hubRes.StarterGaragePos.HasValue
                ? hubRes.StarterGaragePos.Value + new Vector3(0f, 22f, 0f)
                : new Vector3(city.X, cy + 22f, city.Z);
            CameraPoint.Add(map, camTarget, [new Token("cutscene"), new Token(city.Token)]);
            bounds.Include(city.X, city.Z);
        }
        if (hubRes.StarterGaragePos.HasValue)
        {
            var gPos = hubRes.StarterGaragePos.Value;
            if (Vector2.Distance(new Vector2(gPos.X, gPos.Z), new Vector2(firstCity.X, firstCity.Z)) > 250f)
            {
                var gCa = CityArea.Add(map, gPos, firstCity.Token, 500f, 500f);
                gCa.ShowInUi = false;
            }
        }
        foreach (var cp in companyRes.Placements)
        {
            var ownerCity = citiesToPlace.FirstOrDefault(c => string.Equals(c.Token, cp.CityToken, StringComparison.OrdinalIgnoreCase));
            if (ownerCity is null || Vector2.Distance(new Vector2(cp.Position.X, cp.Position.Z), new Vector2(ownerCity.X, ownerCity.Z)) > 250f)
            {
                var cpCa = CityArea.Add(map, cp.Position, cp.CityToken, 450f, 450f);
                cpCa.ShowInUi = false;
            }
        }

        // Assign default country ID to ALL road nodes AND all prefab nodes (needed so ETS2 spawns country traffic lights!)
        if (defaultCountryId != 0)
        {
            foreach (var rd in map.MapItems.Values.OfType<Road>())
            {
                if (rd.Node.BackwardCountry == 0 && rd.Node.ForwardCountry == 0)
                {
                    rd.Node.BackwardCountry = defaultCountryId;
                    rd.Node.ForwardCountry = defaultCountryId;
                }
                if (rd.ForwardNode.BackwardCountry == 0 && rd.ForwardNode.ForwardCountry == 0)
                {
                    rd.ForwardNode.BackwardCountry = defaultCountryId;
                    rd.ForwardNode.ForwardCountry = defaultCountryId;
                }
            }
            foreach (var pf in map.MapItems.Values.OfType<Prefab>())
            {
                foreach (var n in pf.Nodes)
                {
                    if (n.BackwardCountry == 0) n.BackwardCountry = defaultCountryId;
                    if (n.ForwardCountry == 0) n.ForwardCountry = defaultCountryId;
                }
            }
        }

        var reachability = VerifyStarterHubGraphReachability(map, osmRoadUids);

        // Place maritime Ferry Ports (or in Multi-Part Global Atlas mode, always guarantee a connected
        // International Gateway Ferry Port `p<tag>_gw` so EVERY region links cleanly across sea lanes!)
        var ferryPorts = PlaceFerryPortsIfMaritime(graph, citiesToPlace, urbanLook, defaultCountryId, starterComponent, partTag);
        if (atlasPart is not null && ferryPorts.Count == 0)
        {
            var gw = PlaceAtlasGatewayFerryPort(
                graph, citiesToPlace, urbanLook, defaultCountryId, starterComponent,
                atlasPart.PartTag, atlasPart.DisplayTitle ?? modName);
            if (gw.HasValue)
            {
                ferryPorts.Add(gw.Value);
            }
            else if (assets.GameFound)
            {
                throw new InvalidOperationException(
                    $"Failed to place a connected International Gateway Ferry Port (p{atlasPart.PartTag}_gw) for 1:19 Global Atlas part '{atlasPart.DisplayTitle ?? modName}'; refusing to export a disconnected Atlas part.");
            }
        }

        // Refresh starterComponent, bridge nearby major road components into it, and prune ALL unreachable
        // disconnected road islands so 100% of roads on the map are genuinely linked and drivable!
        if (hubRes.StarterGaragePrefab is not null)
        {
            starterComponent = GetConnectedComponentOf(hubRes.StarterGaragePrefab);
        }
        else if (hubRes.HubJunction is not null)
        {
            starterComponent = GetConnectedComponentOf(hubRes.HubJunction.Prefab);
        }
        var bridgeRes = BridgeNearbyRoadComponents(graph, starterComponent, primaryLook, boulevardLook, motorway3Look, maxBridges: 220, maxDistM: 360f);
        attachedJunctionConnections += bridgeRes.Attachments;
        roadCount += bridgeRes.AddedRoads;

        if (hubRes.StarterGaragePrefab is not null)
            starterComponent = GetConnectedComponentOf(hubRes.StarterGaragePrefab);
        else if (hubRes.HubJunction is not null)
            starterComponent = GetConnectedComponentOf(hubRes.HubJunction.Prefab);

        roadCount -= PruneUnlinkedCrossingOrphanRoads(graph, starterComponent);
        if (roadCount < 0) roadCount = map.MapItems.Values.OfType<Road>().Count();
        reachability = VerifyStarterHubGraphReachability(map, osmRoadUids);

        // Splice physical bidirectional border checkpoint prefabs (blkw_2x004 / de_2x00a) into connected roads
        // crossing international OR intercontinental borders BEFORE signs and conformal terrain!
        var borderCheckpointCount = PlacePhysicalBorderCheckpoints(
            graph, assets, originSwLat, originSwLon, scaleDiv, defaultCountryId, starterComponent, projectionSpanLonDeg);
        if (borderCheckpointCount > 0)
        {
            if (hubRes.StarterGaragePrefab is not null)
                starterComponent = GetConnectedComponentOf(hubRes.StarterGaragePrefab);
            else if (hubRes.HubJunction is not null)
                starterComponent = GetConnectedComponentOf(hubRes.HubJunction.Prefab);
            roadCount = map.MapItems.Values.OfType<Road>().Count();
            reachability = VerifyStarterHubGraphReachability(map, osmRoadUids);
        }

        // v0.18.0 Production Driving Hardening: relax steep longitudinal road grades & vertical crest kinks
        // across all surviving non-prefab road nodes BEFORE spawn selection & terrain conformation!
        var maxRoadGradePct = SmoothMapRoadVerticalGrades(map, osmRoadMeta);

        // Compute final grounded truck spawn pose AFTER all graph mutations (ferries, bridges, pruning,
        // border checkpoints & grade smoothing) so the anchor road UID & spline elevation can never go stale (P1-04)!
        var spawnPose = ComputeSafeTruckSpawn(graph, hubRes.StarterGaragePrefab, hubRes.HubJunction, starterComponent, firstCity, isLhdRegion, userHomePos2D);
        var homeSpawnAnchored = userHomePos2D.HasValue && Vector2.Distance(new Vector2(spawnPose.Position.X, spawnPose.Position.Z), userHomePos2D.Value) <= 220f;
        map.StartPosition = spawnPose.Position;
        map.StartRotation = spawnPose.Rotation;
        reservedClearZones.Add((new Vector2(spawnPose.Position.X, spawnPose.Position.Z), 14f));
        bounds.Include(spawnPose.Position.X, spawnPose.Position.Z);

        // Place roadside EU/US/global border welcome + speed-limit signs and urban/rural speed signs
        // ONLY along surviving connected roads so zero orphan signs ever exist!
        var (placedSignCount, borderCrossingCount) = PlaceBordersAndTrafficSigns(
            map, osmRoadMeta, assets, originSwLat, originSwLon, scaleDiv, bounds, isLhdRegion, projectionSpanLonDeg);

        // Collect FINAL surviving 3D road segments and Hermite-sampled 2D road chords AFTER bridging, checkpoints & pruning so
        // BezierPatch terrain and RoadSpatialIndex follow actual curved road splines with bounded chord error (<= ~0.12m)!
        var finalRoads3D = new List<(Vector3 A, Vector3 B)>();
        var finalRoads2D = new List<RoadSeg2D>();
        foreach (var rd in map.MapItems.Values.OfType<Road>())
        {
            var a = rd.Node.Position;
            var b = rd.ForwardNode.Position;
            var hasMeta = osmRoadMeta.TryGetValue(rd.Uid, out var rm);
            var isElevatedBridge = hasMeta && rm!.IsBridge;
            // Exclude elevated high bridges from dragging terrain up/down underneath, while keeping abutments grounded!
            if (!isElevatedBridge)
                finalRoads3D.Add((a, b));
            var isMaj = hasMeta && rm!.IsMajor;
            var segZLayer = hasMeta ? (rm!.IsBridge ? (sbyte)1 : (rm.IsTunnel ? (sbyte)-1 : (sbyte)0)) : (sbyte)0;
            var halfW = GetRoadHalfWidthM(rd.RoadType.ToString());
            var a2 = new Vector2(a.X, a.Z);
            var b2 = new Vector2(b.X, b.Z);
            // Adaptive Hermite subdivision: guarantees EVERY emitted 2D road chord is <= 10m with <= 0.35m curve sagitta!
            void EmitAdaptiveRoadChords(float t0, Vector2 p0, float t1, Vector2 p1, int depth)
            {
                var tMid = (t0 + t1) * 0.5f;
                var sp3 = EvaluateRoadSpline(rd, tMid).Pos;
                var pMid = new Vector2(sp3.X, sp3.Z);
                var chordLen = Vector2.Distance(p0, p1);
                var midDist = Vector2.Distance(pMid, (p0 + p1) * 0.5f);
                if (depth < 7 && (t1 - t0) > 1e-3f && (chordLen > 10.0f || (chordLen > 3.0f && midDist > 0.35f)))
                {
                    EmitAdaptiveRoadChords(t0, p0, tMid, pMid, depth + 1);
                    EmitAdaptiveRoadChords(tMid, pMid, t1, p1, depth + 1);
                }
                else if (Vector2.DistanceSquared(p0, p1) >= 0.04f)
                {
                    finalRoads2D.Add(new RoadSeg2D(p0, p1, isMaj, halfW, segZLayer));
                }
            }
            EmitAdaptiveRoadChords(0f, a2, 1f, b2, 0);
        }

        var finalPrefabPads = new List<(Vector2 Center, float Radius, float SurfaceY, bool IsYard)>();
        var nonJunctionYardPads = new List<(Vector2 Center, float Radius, float SurfaceY)>();
        var buildingClearZones = new List<(Vector2 Center, float Radius)>();
        // Keep immediate truck spawn footprint clear (caller adds building streetHalfDepth on top of this radius)
        buildingClearZones.Add((new Vector2(spawnPose.Position.X, spawnPose.Position.Z), 10f));
        foreach (var pf in map.MapItems.Values.OfType<Prefab>())
        {
            var pts = new List<Vector3>();
            foreach (var n in pf.Nodes) pts.Add(n.Position);
            foreach (var sl in pf.SlaveItems)
            {
                if (sl is SingleNodeItem sni) pts.Add(sni.Node.Position);
                if (sl is Company comp)
                {
                    foreach (var sp in comp.SpawnPoints)
                    {
                        if (sp.Node is not null)
                        {
                            pts.Add(sp.Node.Position);
                            var sp2 = new Vector2(sp.Node.Position.X, sp.Node.Position.Z);
                            // Keep every trailer Load/Unload bay 100% clear of buildings, props & terrain bumps
                            // so ETS2 [take job] trailer extraction succeeds every single time!
                            buildingClearZones.Add((sp2, 28f));
                            reservedClearZones.Add((sp2, 30f));
                            finalPrefabPads.Add((sp2, 34f, sp.Node.Position.Y, true));
                        }
                    }
                }
            }
            if (pts.Count == 0) continue;
            var cx = pts.Average(p => p.X);
            var cy = pts.Average(p => p.Y);
            var cz = pts.Average(p => p.Z);
            var rawArmR = 16f;
            foreach (var p in pts)
            {
                var d = Vector2.Distance(new Vector2(cx, cz), new Vector2(p.X, p.Z));
                if (d > rawArmR) rawArmR = d;
            }
            var isJunc = IsJunctionPrefabToken(pf.Model.ToString()) && pf.SlaveItems.Count == 0;
            var padR = isJunc ? MathF.Max(28f, rawArmR + 14f) : MathF.Max(52f, MathF.Min(92f, rawArmR + 24f));
            finalPrefabPads.Add((new Vector2(cx, cz), padR, cy, !isJunc));
            if (!isJunc)
            {
                nonJunctionYardPads.Add((new Vector2(cx, cz), padR, cy));
                buildingClearZones.Add((new Vector2(cx, cz), MathF.Max(34f, rawArmR + 14f)));
            }
            else
            {
                // Tight intersection footprint for buildings so urban corner buildings frame tiled sidewalks
                // cleanly (instead of leaving 100m empty grassy wastelands around every crossroad!)
                buildingClearZones.Add((new Vector2(cx, cz), MathF.Max(18f, rawArmR + 3f)));
            }
            reservedClearZones.Add((new Vector2(cx, cz), padR));
        }

        // Prevent road embankment skirts on elevated hillside roads from draping wedges across concrete yards,
        // while ONLY suppressing the side actually facing the yard (never creating floating edges on the outer slope!).
        if (nonJunctionYardPads.Count > 0)
        {
            foreach (var rd in map.MapItems.Values.OfType<Road>())
            {
                if (rd.Left.Terrain.Size == 0 && rd.Right.Terrain.Size == 0) continue;
                var a2 = new Vector2(rd.Node.Position.X, rd.Node.Position.Z);
                var b2 = new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z);
                var midY = (rd.Node.Position.Y + rd.ForwardNode.Position.Y) * 0.5f;
                var dir = b2 - a2;
                if (dir.LengthSquared() < 1e-4f) continue;
                var rightVec = Vector2.Normalize(new Vector2(-dir.Y, dir.X));
                var mid2 = (a2 + b2) * 0.5f;
                var origLeft = rd.Left.Terrain.Size;
                var origRight = rd.Right.Terrain.Size;
                foreach (var pad in nonJunctionYardPads)
                {
                    if (midY < pad.SurfaceY - 0.8f) continue;
                    var dist = SegmentDistanceToPoint2D(a2, b2, pad.Center);
                    if (dist > pad.Radius + 20f) continue;
                    var toPad = pad.Center - mid2;
                    var sideDot = Vector2.Dot(toPad, rightVec);
                    if (MathF.Abs(sideDot) < 8f || dist < pad.Radius)
                    {
                        rd.Left.Terrain.Size = 0;
                        rd.Right.Terrain.Size = 0;
                    }
                    else if (sideDot > 0f)
                    {
                        rd.Right.Terrain.Size = 0;
                    }
                    else
                    {
                        rd.Left.Terrain.Size = 0;
                    }
                }
                if (rd.Left.Terrain.Size != origLeft || rd.Right.Terrain.Size != origRight)
                {
                    Material? prevLMat = rd.Left.Terrain.QuadData.BrushMaterials.Count > 0 ? rd.Left.Terrain.QuadData.BrushMaterials[0] : null;
                    Material? prevRMat = rd.Right.Terrain.QuadData.BrushMaterials.Count > 0 ? rd.Right.Terrain.QuadData.BrushMaterials[0] : null;
                    rd.Recalculate();
                    if (prevLMat.HasValue && rd.Left.Terrain.QuadData.BrushMaterials.Count > 0)
                        rd.Left.Terrain.QuadData.BrushMaterials[0] = prevLMat.Value;
                    if (prevRMat.HasValue && rd.Right.Terrain.QuadData.BrushMaterials.Count > 0)
                        rd.Right.Terrain.QuadData.BrushMaterials[0] = prevRMat.Value;
                }
            }
        }

        // Prevent road terrain embankment skirts (10-22m wide) on parallel, ramp, or acute Y-junction roads
        // from draping concrete/grass wedges across adjacent lower/co-planar road carriageways!
        {
            var allRoads = map.MapItems.Values.OfType<Road>().ToList();
            if (allRoads.Count > 1)
            {
                const float cellM = 80f;
                var grid = new Dictionary<(int, int), List<(Road Rd, Vector2 A, Vector2 B, float HalfW, float MidY)>>();
                var entries = new List<(Road Rd, Vector2 A, Vector2 B, float HalfW, float MidY)>(allRoads.Count);
                foreach (var r in allRoads)
                {
                    var a = new Vector2(r.Node.Position.X, r.Node.Position.Z);
                    var b = new Vector2(r.ForwardNode.Position.X, r.ForwardNode.Position.Z);
                    var hw = GetRoadHalfWidthM(r.RoadType.ToString());
                    var my = (r.Node.Position.Y + r.ForwardNode.Position.Y) * 0.5f;
                    var entry = (r, a, b, hw, my);
                    entries.Add(entry);
                    var minCx = (int)MathF.Floor((MathF.Min(a.X, b.X) - 35f) / cellM);
                    var maxCx = (int)MathF.Floor((MathF.Max(a.X, b.X) + 35f) / cellM);
                    var minCz = (int)MathF.Floor((MathF.Min(a.Y, b.Y) - 35f) / cellM);
                    var maxCz = (int)MathF.Floor((MathF.Max(a.Y, b.Y) + 35f) / cellM);
                    for (var cx = minCx; cx <= maxCx; cx++)
                    for (var cz = minCz; cz <= maxCz; cz++)
                    {
                        if (!grid.TryGetValue((cx, cz), out var bucket))
                        {
                            bucket = [];
                            grid[(cx, cz)] = bucket;
                        }
                        bucket.Add(entry);
                    }
                }

                static Vector2 ClosestPointOnSegment2D(Vector2 p, Vector2 a, Vector2 b)
                {
                    var ab = b - a;
                    var lenSq = ab.LengthSquared();
                    if (lenSq < 1e-6f) return a;
                    var t = Math.Clamp(Vector2.Dot(p - a, ab) / lenSq, 0f, 1f);
                    return a + ab * t;
                }

                var sampleTs = new[] { 0.25f, 0.5f, 0.75f };
                var seenOther = new HashSet<ulong>();
                foreach (var (rd, a2, b2, halfW, midY) in entries)
                {
                    if (rd.Left.Terrain.Size == 0 && rd.Right.Terrain.Size == 0) continue;
                    var dir = b2 - a2;
                    var len = dir.Length();
                    if (len < 1e-3f) continue;
                    var fwd = dir / len;
                    var rightVec = new Vector2(-fwd.Y, fwd.X);

                    var minCx = (int)MathF.Floor((MathF.Min(a2.X, b2.X) - 35f) / cellM);
                    var maxCx = (int)MathF.Floor((MathF.Max(a2.X, b2.X) + 35f) / cellM);
                    var minCz = (int)MathF.Floor((MathF.Min(a2.Y, b2.Y) - 35f) / cellM);
                    var maxCz = (int)MathF.Floor((MathF.Max(a2.Y, b2.Y) + 35f) / cellM);
                    seenOther.Clear();

                    var maxLeft = (float)rd.Left.Terrain.Size;
                    var maxRight = (float)rd.Right.Terrain.Size;

                    for (var cx = minCx; cx <= maxCx; cx++)
                    for (var cz = minCz; cz <= maxCz; cz++)
                    {
                        if (!grid.TryGetValue((cx, cz), out var bucket)) continue;
                        foreach (var other in bucket)
                        {
                            if (other.Rd.Uid == rd.Uid || !seenOther.Add(other.Rd.Uid)) continue;
                            // Skip normal continuous collinear chain neighbors (they join end-to-end, not side-by-side)
                            var sharesNode = other.Rd.Node == rd.Node || other.Rd.Node == rd.ForwardNode
                                || other.Rd.ForwardNode == rd.Node || other.Rd.ForwardNode == rd.ForwardNode;
                            if (sharesNode)
                            {
                                var oDir = other.B - other.A;
                                var oLen = oDir.Length();
                                if (oLen > 1e-3f)
                                {
                                    var cosA = MathF.Abs(Vector2.Dot(fwd, oDir / oLen));
                                    if (cosA > 0.70f) continue; // Smooth end-to-end chain continuation
                                }
                            }
                            // Only clamp if our road is at or above the other road (elevated/co-planar skirt bleeding onto other)
                            if (midY < other.MidY - 1.2f) continue;

                            foreach (var t in sampleTs)
                            {
                                var p = Vector2.Lerp(a2, b2, t);
                                var cp = ClosestPointOnSegment2D(p, other.A, other.B);
                                var delta = cp - p;
                                var dist = delta.Length();
                                var sideDot = Vector2.Dot(delta, rightVec);
                                var avail = dist - halfW - other.HalfW - 1.5f;
                                if (sideDot > 0.5f && avail < maxRight)
                                    maxRight = avail < 10f ? 0f : MathF.Floor(avail / 2f) * 2f;
                                else if (sideDot < -0.5f && avail < maxLeft)
                                    maxLeft = avail < 10f ? 0f : MathF.Floor(avail / 2f) * 2f;
                                else if (MathF.Abs(sideDot) <= 0.5f && dist < halfW + other.HalfW + 4f)
                                {
                                    maxLeft = 0f;
                                    maxRight = 0f;
                                }
                            }
                        }
                    }

                    // Prism3D RoadTerrain requires Size == 0 or >= 10 (even) + rd.Recalculate() so QuadData matches!
                    static float SnapSafeTerrainSize(float desired, float current)
                    {
                        if (desired < 10f) return 0f;
                        var snapped = MathF.Floor(MathF.Min(desired, current) / 2f) * 2f;
                        return snapped < 10f ? 0f : snapped;
                    }
                    var newLeft = SnapSafeTerrainSize(maxLeft, rd.Left.Terrain.Size);
                    var newRight = SnapSafeTerrainSize(maxRight, rd.Right.Terrain.Size);
                    if (newLeft != rd.Left.Terrain.Size || newRight != rd.Right.Terrain.Size)
                    {
                        Material? prevLMat = rd.Left.Terrain.QuadData.BrushMaterials.Count > 0 ? rd.Left.Terrain.QuadData.BrushMaterials[0] : null;
                        Material? prevRMat = rd.Right.Terrain.QuadData.BrushMaterials.Count > 0 ? rd.Right.Terrain.QuadData.BrushMaterials[0] : null;
                        rd.Left.Terrain.Size = newLeft;
                        rd.Right.Terrain.Size = newRight;
                        rd.Recalculate();
                        if (prevLMat.HasValue && rd.Left.Terrain.QuadData.BrushMaterials.Count > 0)
                            rd.Left.Terrain.QuadData.BrushMaterials[0] = prevLMat.Value;
                        if (prevRMat.HasValue && rd.Right.Terrain.QuadData.BrushMaterials.Count > 0)
                            rd.Right.Terrain.QuadData.BrushMaterials[0] = prevRMat.Value;
                    }
                }
            }
        }

        // Build urban focus anchors (cities + starter hub + company depots) for smart building prioritization
        var urbanCenters2D = new List<Vector2>();
        urbanCenters2D.Add(new Vector2(spawnPose.Position.X, spawnPose.Position.Z));
        foreach (var c in citiesToPlace) urbanCenters2D.Add(new Vector2(c.X, c.Z));
        if (hubRes.StarterGaragePos.HasValue)
            urbanCenters2D.Add(new Vector2(hubRes.StarterGaragePos.Value.X, hubRes.StarterGaragePos.Value.Z));
        foreach (var cp in companyRes.Placements)
            urbanCenters2D.Add(new Vector2(cp.Position.X, cp.Position.Z));

        var uniqueBuildingModels = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var uniqueBuildingLookVariants = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var urbanPropCount = 0;
        var landmarkModelCount = 0;
        var cornerBuildingCount = 0;
        var parkAreaCount = 0;
        var playgroundPropCount = 0;
        var pitchPropCount = 0;
        var walkwaySegmentCount = 0;
        var footbridgeCount = 0;
        var walkwayTunnelCount = 0;
        var drivewaySegmentCount = 0;
        var parkingLotCount = 0;
        var plazaAreaCount = 0;
        var crosswalkSignCount = 0;
        var streetFurnitureCount = 0;
        var preferredStyleTag = InferRegionBuildingStyle(ir.Manifest.OriginLat, ir.Manifest.OriginLon);
        var placedJunctionCenters2D = allPlacedJunctions
            .Where(j => map.MapItems.ContainsKey(j.Prefab.Uid))
            .Select(j => j.Center)
            .ToList();
        var spawnPos2D = new Vector2(spawnPose.Position.X, spawnPose.Position.Z);
        var roadZLayerByUid = new Dictionary<ulong, sbyte>(osmRoadMeta.Count);
        foreach (var kv in osmRoadMeta)
            roadZLayerByUid[kv.Key] = kv.Value.IsBridge ? (sbyte)1 : (kv.Value.IsTunnel ? (sbyte)-1 : (sbyte)0);

        // PASS 2: Conformal terrain patches FIRST so buildings sample the EXACT bicubic BezierPatch surface
        // (eliminating floating hillside buildings on steep coastal cliffs!), then exact-footprint procedural
        // custom .pmg/.pmd hero buildings & user's pinned home, real OSM landmarks, prioritized diverse & L-shaped
        // corner buildings, Living City details (parks, playgrounds, pitches, plazas, walkways, footbridges,
        // walkway tunnels, parking lots, driveways, dynamic street/highway signs, living pedestrian/train movers),
        // water sub-patches, and rails.
        var customAssetRegistry = new ProceduralBuildingGenerator.CustomAssetRegistry(
            stagingDir,
            partTag: partTag,
            emitSharedMaterials: atlasPart is null);
        var proceduralBuildingCount = 0;
        var proceduralBlockCount = 0;
        var groundBlockCount = 0;
        var sidewalkApronCount = 0;
        var walkPathSegmentsDraped = 0;
        var zebraCrosswalkCount = 0;
        var steppedPartCount = 0;
        var dynamicStreetSignCount = 0;
        var livingMoverCount = 0;
        var boulevardTreeCount = 0;
        var parkTreeCount = 0;
        var parkedCarCount = 0;
        var neonSignCount = 0;
        var awningCount = 0;
        var roadMarkingCount = 0;
        var seawallSegmentCount = 0;
        var urbanBlockTileCount = 0;
        var busBayCount = 0;
        var aerialGroundQuads = 0;
        var aerialGroundTiles = 0;
        var storefrontFasciaCount = 0;
        var turnLaneArrowCount = 0;
        var tramTrackSegments = 0;
        for (var tileIdx = 0; tileIdx < tileContexts.Count; tileIdx++)
        {
            var ctx = tileContexts[tileIdx];
            var tile = ctx.Tile;
            var offX = ctx.OffX;
            var offZ = ctx.OffZ;

            var tileFinalRoads2D = finalRoads2D.Count > 0 ? finalRoads2D : ctx.RoadSegments2D;
            var tileRoadIndex = new LivingCityBuilder.RoadSpatialIndex(
                tileFinalRoads2D.Select(r => new RoadClearanceSeg(r.A, r.B, r.IsMajor, r.HalfWidthM, r.ZLayer)));

            Func<float, float, float>? sampleConformedSurfaceY = null;
            List<(BezierPatch Patch, float MinX, float MaxX, float MinZ, float MaxZ)>? createdPatches = null;
            if (tile.Elevation is not null)
            {
                var (pCnt, sampler, patches) = BuildTerrainPatches(
                    map, tile.Elevation, tile.Landcover, offX, offZ, patchGridN,
                    finalRoads3D, finalPrefabPads, ctx.BuildingCenters2D,
                    grassMat, meadowMat, farmlandMat, rockMat, urbanTilesMat, forestVeg,
                    desertMat, snowMat, isAridBiome);
                patchCount += pCnt;
                sampleConformedSurfaceY = sampler;
                createdPatches = patches;
                bounds.Include(offX, offZ);
                bounds.Include(offX + 4000f, offZ + 4000f);
            }

            // Place verified base.scs iconic landmarks (churches, castles, stadiums, train stations, monuments)
            // for non-building:part structures first, then extrude EVERY remaining OSM building & stepped 3D
            // building:part into 100% unique block-batched custom .pmg city blocks with reflective glass & night glow!
            var placedLandmarkIds = new HashSet<ulong>();
            if (assets.Landmarks is { Count: > 0 })
            {
                var beforeLmIds = placedLandmarkIds.Count;
                var lmPlaced = LivingCityBuilder.PlaceOsmLandmarks(
                    map, assets, tile, offX, offZ, tileRoadIndex, buildingClearZones, spawnPos2D,
                    placedLandmarkIds, ctx.BuildingCenters2D, uniqueBuildingModels, uniqueBuildingLookVariants,
                    sampleConformedSurfaceY);
                var lmBldCount = placedLandmarkIds.Count - beforeLmIds;
                landmarkModelCount += lmPlaced;
                landmarkBuildingCount += lmBldCount;
                buildingCount += lmBldCount;
            }

            List<PlacedBuildingFootprint> tileCustomFootprints = [];
            var customBuildingsInTile = 0;
            var customBudget = Math.Max(0, buildingCapPerTile - placedLandmarkIds.Count);
            if (tile.Buildings.Count > 0 && customBudget > 0)
            {
                var procRes = ProceduralBuildingGenerator.PlaceBlockBatchedCityBuildings(
                    map, customAssetRegistry, tile, offX, offZ, ir.Manifest.OriginLat, ir.Manifest.OriginLon,
                    tileRoadIndex, buildingClearZones, spawnPos2D, userHomePos2D,
                    placedLandmarkIds, ctx.BuildingCenters2D, uniqueBuildingModels, uniqueBuildingLookVariants,
                    sampleConformedSurfaceY, customBudget);
                customBuildingsInTile = procRes.BuildingsPlaced;
                proceduralBuildingCount += procRes.BuildingsPlaced;
                proceduralBlockCount += procRes.BlockModelsCreated;
                steppedPartCount += procRes.SteppedPartCount;
                neonSignCount += procRes.NeonSignCount;
                awningCount += procRes.AwningCount;
                buildingCount += procRes.BuildingsPlaced;
                roadsideBuildingCount += procRes.RoadsideBuildings;
                landmarkBuildingCount += procRes.LandmarksPlaced;
                tileCustomFootprints = procRes.PlacedFootprints;
            }

            // ZERO generic Bavarian fallback houses when our block-batched custom 3D city covers the tile!
            // Keep PlacePrioritizedBuildings only as a fallback for sparse/synthetic tiles (< 10 custom footprints).
            var remainingBuildingBudget = customBuildingsInTile >= 10
                ? 0
                : Math.Max(0, buildingCapPerTile - placedLandmarkIds.Count);
            if (assets.Buildings.Count > 0 && tile.Buildings.Count > 0 && remainingBuildingBudget > 0)
            {
                var (placedBld, roadsideBld, landmarkBld, cornerBld) = PlacePrioritizedBuildings(
                    map,
                    assets.Buildings,
                    tile,
                    offX,
                    offZ,
                    remainingBuildingBudget,
                    tileFinalRoads2D,
                    urbanCenters2D,
                    buildingClearZones,
                    ctx.BuildingCenters2D,
                    bounds,
                    sampleConformedSurfaceY,
                    preferredStyleTag,
                    uniqueBuildingModels,
                    uniqueBuildingLookVariants,
                    placedLandmarkIds,
                    assets.CornerBuildings,
                    placedJunctionCenters2D);
                buildingCount += placedBld;
                roadsideBuildingCount += roadsideBld;
                landmarkBuildingCount += landmarkBld;
                cornerBuildingCount += cornerBld;
            }

            // v0.18.0 "Street-View Ground & Real Sentinel-2 Aerial": drape non-colliding Sentinel-2 aerial
            // orthophoto blanket, curb-to-building granite sidewalk aprons, 100% complete OSM walk paths,
            // real OSM turn:lanes arrows, embedded urban tram tracks, zebra crosswalks, plazas & seawalls!
            var groundMetrics = CityGroundDecalBuilder.BuildTileGoogleMapsGround(
                map, customAssetRegistry, tile, tileIdx, offX, offZ, tileRoadIndex,
                tileCustomFootprints, buildingClearZones, spawnPos2D,
                sampleConformedSurfaceY, uniqueBuildingModels, uniqueBuildingLookVariants,
                isLeftHandTraffic: isLhdRegion,
                roadZLayerByUid: roadZLayerByUid);
            groundBlockCount += groundMetrics.GroundBlockModelsCreated;
            sidewalkApronCount += groundMetrics.SidewalkApronCount;
            walkPathSegmentsDraped += groundMetrics.WalkPathSegmentsDraped;
            zebraCrosswalkCount += groundMetrics.ZebraCrosswalkCount;
            walkwaySegmentCount += groundMetrics.WalkPathSegmentsDraped;
            plazaAreaCount += groundMetrics.PavedPlazaCount;
            parkingLotCount += groundMetrics.PavedParkingCount;
            pitchPropCount += groundMetrics.SportsCourtCount;
            roadMarkingCount += groundMetrics.RoadMarkingCount;
            seawallSegmentCount += groundMetrics.SeawallSegmentCount;
            urbanBlockTileCount += groundMetrics.UrbanBlockTileCount;
            busBayCount += groundMetrics.BusBayCount;
            aerialGroundQuads += groundMetrics.AerialGroundQuads;
            if (groundMetrics.HasAerialOrthophoto) aerialGroundTiles++;
            turnLaneArrowCount += groundMetrics.TurnLaneArrowCount;
            tramTrackSegments += groundMetrics.TramTrackSegments;

            // v0.18.0 Real Illuminated 3D OSM Storefront Fascia Signs mounted directly onto roadside buildings!
            var (fasciaPlaced, _) = SignAtlasBuilder.BuildTileStorefrontFasciaSigns(
                map, customAssetRegistry, tile, tileIdx, offX, offZ, tileRoadIndex,
                tileCustomFootprints, spawnPos2D, uniqueBuildingModels, uniqueBuildingLookVariants);
            storefrontFasciaCount += fasciaPlaced;

            // v0.10.0 "Photoreal Living Streetscape": regional boulevard curb trees (palms/deciduous/eucalypts/conifers),
            // lush 3D park shade trees, static curb-parked cars, modern glass bus shelters, benches, cafes & waterfront craft!
            var streetLife = LivingCityBuilder.PlaceBoulevardTreesParkedCarsAndStreetLife(
                map, assets, customAssetRegistry, tile, offX, offZ,
                ir.Manifest.OriginLat, ir.Manifest.OriginLon,
                tileRoadIndex, tileCustomFootprints, buildingClearZones, spawnPos2D,
                sampleConformedSurfaceY, uniqueBuildingModels, uniqueBuildingLookVariants);
            boulevardTreeCount += streetLife.BoulevardTreesPlaced;
            parkTreeCount += streetLife.ParkTreesPlaced;
            parkedCarCount += streetLife.ParkedCarsPlaced;
            streetFurnitureCount += streetLife.StreetFurniturePlaced;
            urbanPropCount += streetLife.WaterfrontPropsPlaced;

            if (createdPatches is not null && ctx.BuildingCenters2D.Count > 0)
            {
                foreach (var (patch, minX, maxX, minZ, maxZ) in createdPatches)
                {
                    var bldInPatch = ctx.BuildingCenters2D.Count(b =>
                        b.X >= minX && b.X <= maxX && b.Y >= minZ && b.Y <= maxZ);
                    if (bldInPatch > 0)
                    {
                        patch.Vegetation[0].Density = 0;
                        patch.DetailVegetation = false;
                        // Dense city blocks (>= 4 buildings) get authentic urban concrete paving so Midtown,
                        // Singapore CBD, Shibuya & London never show rural grass strips between curb & skyscrapers;
                        // parks (repainted below) and leafy low-density suburbs (< 4 buildings) keep lush green turf!
                        if (patch.QuadData.BrushMaterials.Count > 0 && !isAridBiome)
                        {
                            var groundMat = bldInPatch >= 4
                                ? (urbanTilesMat ?? assets.TerrainUrban ?? grassMat)
                                : (assets.TerrainParkGrass ?? meadowMat ?? grassMat);
                            if (!string.IsNullOrWhiteSpace(groundMat))
                            {
                                patch.QuadData.BrushMaterials[0] = new Material(groundMat);
                            }
                        }
                    }
                }
            }

            // Build v0.7.0 Living City features: parks, playgrounds, pitches, plazas, walkways, footbridges,
            // walkway tunnels/underpasses, parking lots, building driveways, crosswalks & street furniture!
            var lcMetrics = LivingCityBuilder.BuildTileLivingCityDetails(
                map, assets, tile, offX, offZ, tileRoadIndex, createdPatches,
                buildingClearZones, ctx.BuildingCenters2D, spawnPos2D,
                sampleConformedSurfaceY, isLhdRegion, uniqueBuildingModels, uniqueBuildingLookVariants,
                skipSurfaceWalkwaySplines: groundMetrics.WalkPathSegmentsDraped > 0);
            parkAreaCount += lcMetrics.ParkAreaCount;
            playgroundPropCount += lcMetrics.PlaygroundPropCount;
            pitchPropCount += lcMetrics.PitchPropCount;
            walkwaySegmentCount += lcMetrics.WalkwaySegmentCount;
            footbridgeCount += lcMetrics.FootbridgeCount;
            walkwayTunnelCount += lcMetrics.WalkwayTunnelCount;
            drivewaySegmentCount += lcMetrics.DrivewaySegmentCount;
            parkingLotCount += lcMetrics.ParkingLotCount;
            plazaAreaCount += lcMetrics.PlazaAreaCount;
            crosswalkSignCount += lcMetrics.CrosswalkSignCount;
            streetFurnitureCount += lcMetrics.StreetFurnitureCount;

            // Real OSM street-name, neighborhood, highway direction & Home pin editable signs!
            dynamicStreetSignCount += LivingCityBuilder.PlaceDynamicStreetAndHighwaySigns(
                map, assets, tile, offX, offZ, tileRoadIndex, buildingClearZones,
                spawnPos2D, userHomePos2D, userHomeLabel, sampleConformedSurfaceY, isLhdRegion);

            // Living pedestrians, strollers, cyclists, trains & river/harbor boats!
            livingMoverCount += LivingCityBuilder.PlaceLivingMovers(
                map, assets, tile, offX, offZ, tileRoadIndex, buildingClearZones,
                spawnPos2D, sampleConformedSurfaceY);

            if (assets.UrbanProps is { Count: > 0 })
            {
                urbanPropCount += PlaceUrbanStreetscapeProps(
                    map, assets.UrbanProps, osmRoadMeta, offX, offZ,
                    buildingClearZones, ctx.BuildingCenters2D, tileFinalRoads2D,
                    spawnPos2D,
                    bounds, sampleConformedSurfaceY, isLhdRegion);
            }

            if (tile.Water is not null)
            {
                // Collected and built map-wide below with <= 4 quantized water planes so ETS2 NEVER exceeds
                // its hard 6-plane planar water reflection limit ("Maximum water level count (6) exceeded!")!
            }

            if (tile.Rails is not null)
            {
                BuildRailMapOverlays(map, tile.Rails, offX, offZ);
            }
        }

        // Build all water surfaces across all tiles quantized to <= 4 distinct flat water planes
        // (ETS2 hard-caps simultaneous water planes at 6; keeping <= 4 guarantees 0 water-level errors at 1500m view distance!).
        BuildQuantizedMapWaterFeatures(map, tileContexts, finalRoads2D, waterMat);

        // v0.11.0 Iconic 3D Bridge Superstructures (suspension towers/cables & tied-arch ribs) +
        // 3D Overhead Motorway Gantry Portals + Localized Real-World Depot Welcome Signs!
        var globalRoadIndex = new LivingCityBuilder.RoadSpatialIndex(
            finalRoads2D.Select(r => new RoadClearanceSeg(r.A, r.B, r.IsMajor, r.HalfWidthM)));
        var bridgeRoadUids = osmRoadMeta.Where(kv => kv.Value.IsBridge).Select(kv => kv.Key).ToHashSet();
        var roadBridgeStructures = osmRoadMeta
            .Where(kv => !string.IsNullOrWhiteSpace(kv.Value.BridgeStructure))
            .ToDictionary(kv => kv.Key, kv => kv.Value.BridgeStructure);
        var iconicBridgeCount = ProceduralBuildingGenerator.BuildIconicBridgeSuperstructures(
            map, customAssetRegistry, roadBridgeStructures, bridgeRoadUids, globalRoadIndex,
            uniqueBuildingModels, uniqueBuildingLookVariants);
        var gantryRoadMeta = osmRoadMeta.ToDictionary(
            kv => kv.Key,
            kv => (kv.Value.RouteRef, kv.Value.Destination, kv.Value.Name, (int)kv.Value.Lanes));
        var (highwayGantryCount, _) = SignAtlasBuilder.BuildNamedOverheadHighwayGantries(
            map, customAssetRegistry, globalRoadIndex, gantryRoadMeta,
            resolvedGeoRegion == "unknown" ? defaultRegion : resolvedGeoRegion,
            firstCity.DisplayName, assets.IsAts, spawnPos2D,
            uniqueBuildingModels, uniqueBuildingLookVariants,
            ir.Manifest.OriginLat, ir.Manifest.OriginLon);
        var namedGantryCount = highwayGantryCount;

        // Place localized real-world district logistics welcome signs beside each connected company depot!
        if (assets.HasEditableStreetSigns && !assets.IsAts && companyRes.Placements.Count > 0)
        {
            var cityNameByToken = citiesToPlace.ToDictionary(c => c.Token, c => c.DisplayName, StringComparer.OrdinalIgnoreCase);
            string[] depotSuffixes = ["Logistics", "Freight Hub", "Cargo Depot", "Distribution", "Express"];
            var dIdx = 0;
            foreach (var cp in companyRes.Placements)
            {
                var cDisp = cityNameByToken.TryGetValue(cp.CityToken, out var dn) ? dn : modName;
                var label = SanitizeSiiString($"{cDisp} {depotSuffixes[dIdx++ % depotSuffixes.Length]}");
                if (label.Length > 18) label = label[..18].Trim();
                var signPos = new Vector3(cp.Position.X + 8.5f, cp.Position.Y, cp.Position.Z + 8.5f);
                if (globalRoadIndex.MinEdgeClearance(new Vector2(signPos.X, signPos.Z), 35f) >= 2.4f)
                {
                    var s = TruckLib.ScsMap.Sign.Add(map, signPos, new Token("1443"), "sign_templ.s_w_citypart");
                    s.Collision = false;
                    s.SignOverrides.Add(new TruckLib.ScsMap.SignOverride
                    {
                        Id = 2332557311u,
                        AreaName = new Token("ml4"),
                        Attributes = [new TruckLib.ScsMap.SignOverrideAttribute<string> { Index = 0, Value = label }],
                    });
                    s.ViewDistance = 300;
                    dynamicStreetSignCount++;
                }
            }
        }

        // Add seamless 1500m distant horizon terrain skirt + alpine mountain ridges / treeline framing
        // around the entire map perimeter so the far-away horizon blends naturally with zero empty drop-off!
        patchCount += BuildHorizonSkirtPatches(
            map, tileContexts, assets, customAssetRegistry,
            isAridBiome ? (desertMat ?? grassMat) : (meadowMat ?? grassMat),
            forestVeg, isAridBiome, ir.Manifest.OriginLat, ir.Manifest.OriginLon,
            uniqueBuildingModels);

        // Emit custom procedural building unit definitions (def/world/model.wf_custom.sii) before archiving!
        customAssetRegistry.WriteModelDefsSii();

        // Decorate entrance/exit mouths of every 3D vehicle tunnel chain with tunnel signs & portal headwalls
        var tunnelRoadUids = osmRoadMeta.Where(kv => kv.Value.IsTunnel).Select(kv => kv.Key).ToHashSet();
        var tunnelPortalCount = LivingCityBuilder.PlaceVehicleTunnelPortals(
            map, assets, tunnelRoadUids, isLhdRegion, spawnPos2D);
        placedSignCount = map.MapItems.Values.OfType<TruckLib.ScsMap.Sign>().Count();

        // In Multi-Part 1:19 Global Atlas mode, rigidly translate ALL nodes, start pose, and world bounds
        // into the part's non-overlapping ocean-compressed sector slot right BEFORE KDOP & Map.Save()!
        if (atlasPart is not null && (atlasPart.SectorOffsetX != 0 || atlasPart.SectorOffsetZ != 0))
        {
            var shift = new Vector3(atlasPart.SectorOffsetX * 4000f, 0f, atlasPart.SectorOffsetZ * 4000f);
            TranslateMapRigidly(map, shift);
            map.StartPosition += shift;
            spawnPose = spawnPose with { Position = spawnPose.Position + shift };
            if (bounds.HasPoints)
            {
                bounds.MinX += shift.X;
                bounds.MaxX += shift.X;
                bounds.MinZ += shift.Z;
                bounds.MaxZ += shift.Z;
            }
        }

        // Populate verified road/prefab PMD Looks & Variants AND real 5-axis KDOP bounding volumes
        // on EVERY MapItem (TruckLib defaults Kdop to [1..2] at the origin, which causes ETS2 to frustum-cull
        // and physics-cull the entire world outside (0,0) unless computed before Save!).
        FinalizeMapAppearancesAndKdop(map, assets, prefabCache, defaultCountryId, customAssetRegistry.ModelBounds);

        var targetMapName = atlasPart?.AtlasWorldName ?? modName;
        var mapDir = Path.Combine(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, targetMapName);

        var emittedSectors = CollectEmittedSectorCoords(Path.Combine(mapDir, targetMapName));
        if (atlasPart is not null)
        {
            // Core pack (`wf_earth19_core_ets2.scs`) owns the single shared `.mbd` header and calibrated `def/map_data.sii`
            // so multiple regional `.scs` part packs have 100% disjoint file paths and never overwrite one another!
            var partMbd = Path.Combine(mapDir, $"{targetMapName}.mbd");
            if (File.Exists(partMbd)) File.Delete(partMbd);
        }

        Directory.CreateDirectory(Path.Combine(stagingDir, "def"));
        if (atlasPart is null)
        {
            // Complete standalone calibrated def/map_data.sii for world map & GPS (ETS2 1.62 schema, UTF-8 no BOM)
            File.WriteAllText(
                Path.Combine(stagingDir, "def", "map_data.sii"),
                BuildCalibratedMapDataSii(bounds),
                Utf8NoBom);
        }

        var emittedCompanyPairs = new HashSet<(string Company, string City)>();
        foreach (var cp in companyRes.Placements)
        {
            if (!emittedCompanyPairs.Add((cp.CompanyToken, cp.CityToken))) continue;
            var compEditorDir = Path.Combine(stagingDir, "def", "company", cp.CompanyToken, "editor");
            Directory.CreateDirectory(compEditorDir);
            File.WriteAllText(
                Path.Combine(compEditorDir, $"{cp.CityToken}.sii"),
                $"SiiNunit\n{{\ncompany_def : .{cp.CityToken}\n{{\n\tcity: {cp.CityToken}\n\tprefab: {cp.PrefabToken}\n}}\n}}\n",
                Utf8NoBom);
        }

        if (ferryPorts.Count >= 1)
        {
            var defFerryDir = Path.Combine(stagingDir, "def", "ferry");
            Directory.CreateDirectory(defFerryDir);
            foreach (var fp in ferryPorts)
            {
                var safeFerryName = SanitizeSiiString(fp.DisplayName);
                File.WriteAllText(
                    Path.Combine(stagingDir, "def", $"ferry.{fp.Token}.sii"),
                    $"SiiNunit\n{{\n@include \"ferry/{fp.Token}.sui\"\n}}\n",
                    Utf8NoBom);
                File.WriteAllText(
                    Path.Combine(defFerryDir, $"{fp.Token}.sui"),
                    $"ferry_data: ferry.{fp.Token}\n{{\n\tferry_name: \"{safeFerryName}\"\n\tferry_name_localized: \"{safeFerryName}\"\n}}\n",
                    Utf8NoBom);
            }
            if (ferryPorts.Count == 2)
            {
                var defConnDir = Path.Combine(defFerryDir, "connection");
                Directory.CreateDirectory(defConnDir);
                var (pa, pb) = (ferryPorts[0], ferryPorts[1]);
                // ETS2 requires unit name `conn.<source>.<dest>` (NOT `ferry.conn.<source>.<dest>`)!
                File.WriteAllText(
                    Path.Combine(defConnDir, $"{pa.Token}_{pb.Token}.sii"),
                    $"SiiNunit\n{{\nferry_connection : conn.{pa.Token}.{pb.Token}\n{{\n\tprice: 250\n\ttime: 120\n\tdistance: 40\n}}\n}}\n",
                    Utf8NoBom);
                File.WriteAllText(
                    Path.Combine(defConnDir, $"{pb.Token}_{pa.Token}.sii"),
                    $"SiiNunit\n{{\nferry_connection : conn.{pb.Token}.{pa.Token}\n{{\n\tprice: 250\n\ttime: 120\n\tdistance: 40\n}}\n}}\n",
                    Utf8NoBom);
            }
        }

        var defCityDir = Path.Combine(stagingDir, "def", "city");
        Directory.CreateDirectory(defCityDir);
        var dealerCityTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        if (dealerRes.PlacedCount > 0 && !string.IsNullOrWhiteSpace(dealerCityToken))
        {
            dealerCityTokens.Add(dealerCityToken);
            if (dealerRes.DealerPos.HasValue)
            {
                // Match actual serialized CityArea rectangular footprints containing the dealer prefab (P2-04: exact half-extents)!
                var d2 = new Vector2(dealerRes.DealerPos.Value.X, dealerRes.DealerPos.Value.Z);
                foreach (var ca in map.MapItems.Values.OfType<CityArea>())
                {
                    var halfW = ca.Width * 0.5f;
                    var halfH = ca.Height * 0.5f;
                    if (MathF.Abs(d2.X - ca.Node.Position.X) <= halfW
                        && MathF.Abs(d2.Y - ca.Node.Position.Z) <= halfH)
                    {
                        var tok = ca.Name.ToString();
                        if (!string.IsNullOrWhiteSpace(tok)) dealerCityTokens.Add(tok);
                    }
                }
            }
        }
        foreach (var city in citiesToPlace)
        {
            var safeName = SanitizeSiiString(city.DisplayName);
            var (clat, clon) = ApproxLatLonFromWorld(originSwLat, originSwLon, city.X, city.Z, scaleDiv, projectionSpanLonDeg);
            var rawRegion = assets.IsAts ? ResolveAtsState(clat, clon) : ResolveEts2Country(clat, clon);
            var cityRegion = ResolveValidRegion(rawRegion, defaultRegion, assets.CountryIds);

            var dealerLine = dealerCityTokens.Contains(city.Token)
                && !string.IsNullOrWhiteSpace(assets.DealerBrand)
                ? $"\tvehicle_brands[]: \"{assets.DealerBrand}\"\n"
                : string.Empty;
            File.WriteAllText(
                Path.Combine(stagingDir, "def", $"city.{city.Token}.sii"),
                $"SiiNunit\n{{\n@include \"city/{city.Token}.sui\"\n}}\n",
                Utf8NoBom);
            File.WriteAllText(
                Path.Combine(defCityDir, $"{city.Token}.sui"),
                $"city_data: city.{city.Token}\n{{\n\tcity_name: \"{safeName}\"\n\tcity_name_localized: \"{safeName}\"\n\tcountry: {cityRegion}\n\tpopulation: 250000\n{dealerLine}\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n}}\n",
                Utf8NoBom);
        }

        var exportId = Convert.ToHexString(RandomNumberGenerator.GetBytes(6)).ToLowerInvariant();
        var packageVersion = $"{ExporterVersion}-wf.{exportId}";

        var manifestDisplayName = atlasPart is not null
            ? $"WorldForge 1:19 Atlas [{atlasPart.PartTag.ToUpperInvariant()}]: {SanitizeSiiString(atlasPart.DisplayTitle ?? modName)}"
            : $"WorldForge ({target.ToUpperInvariant()}): {SanitizeSiiString(modName)}";

        File.WriteAllText(
            Path.Combine(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"{packageVersion}\"\n\tdisplay_name: \"{manifestDisplayName}\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Utf8NoBom);

        var hasNonCommercial = ir.Manifest.Attribution.Any(a => a.NonCommercial);
        var hasEoxAerial = aerialGroundTiles > 0 || ir.Manifest.Attribution.Any(a =>
            a.Dataset.Contains("s2maps.eu", StringComparison.OrdinalIgnoreCase)
            || a.Dataset.Contains("Sentinel-2 cloudless", StringComparison.OrdinalIgnoreCase)
            || a.License.Contains("CC BY-NC-SA 4.0", StringComparison.OrdinalIgnoreCase));
        var ncDescNote = hasNonCommercial || hasEoxAerial
            ? "Contains non-commercial EOX Sentinel-2 Cloudless 2024 imagery (CC BY-NC-SA 4.0) — see ATTRIBUTION.txt for full license, modification, and ShareAlike terms.\n"
            : "";
        File.WriteAllText(
            Path.Combine(stagingDir, "description.txt"),
            $"Target Game: {target.ToUpperInvariant()}\nGenerated by WorldForge v{ExporterVersion} (build {exportId}, DLC mode: {dlcMode}, Perf tier: {perfTier}, Building budget: {buildingCapPerTile}/tile).\nIncludes sculpted terrain, road-connected prefabs, starter garage/service, company depots, fuel stations, and real-world roads.\n{ncDescNote}",
            Utf8NoBom);

        var attr = new StringBuilder();
        attr.AppendLine("WorldForge Generated Mod — Dataset Attribution");
        attr.AppendLine("==============================================");
        if (hasNonCommercial || hasEoxAerial)
        {
            attr.AppendLine("WARNING: NON-COMMERCIAL datasets enabled. Do not distribute commercially.");
        }
        foreach (var a in ir.Manifest.Attribution)
        {
            var ncTag = a.NonCommercial ? " [NON-COMMERCIAL]" : "";
            attr.AppendLine($"- {a.Dataset} ({a.License}){ncTag}");
        }
        if (hasEoxAerial)
        {
            if (!ir.Manifest.Attribution.Any(a => a.Dataset.Contains("s2maps.eu", StringComparison.OrdinalIgnoreCase)))
            {
                attr.AppendLine("- Sentinel-2 cloudless - https://s2maps.eu by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2024) (CC BY-NC-SA 4.0) [NON-COMMERCIAL]");
            }
            attr.AppendLine();
            attr.AppendLine("EOX Sentinel-2 Cloudless 2024 — CC BY-NC-SA 4.0 Notice:");
            attr.AppendLine("- Attribution: Sentinel-2 cloudless - https://s2maps.eu by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2024)");
            attr.AppendLine("- License: https://creativecommons.org/licenses/by-nc-sa/4.0/");
            attr.AppendLine("- Modifications by WorldForge: source satellite tiles were cropped, resampled to 512x512, color/brightness-adjusted, micro-grain filtered, and compressed into DXT1 ground textures.");
            attr.AppendLine("- ShareAlike: adapted imagery derivatives must be distributed under the same CC BY-NC-SA 4.0 license (https://creativecommons.org/licenses/by-nc-sa/4.0/) for non-commercial use only.");
        }
        File.WriteAllText(Path.Combine(stagingDir, "ATTRIBUTION.txt"), attr.ToString(), Utf8NoBom);

        Directory.CreateDirectory(outDir);
        var scsPath = Path.Combine(outDir, $"{modName}_{target}.scs");
        var tmpScsPath = Path.Combine(outDir, $"{modName}_{target}.scs.{Guid.NewGuid():N}.tmp");
        using (var zipStream = new FileStream(tmpScsPath, FileMode.Create))
        using (var archive = new ZipArchive(zipStream, ZipArchiveMode.Create))
        {
            foreach (var filePath in Directory.GetFiles(stagingDir, "*", SearchOption.AllDirectories))
            {
                var relPath = Path.GetRelativePath(stagingDir, filePath).Replace('\\', '/');
                archive.CreateEntryFromFile(filePath, relPath, CompressionLevel.NoCompression);
            }
        }
        File.Move(tmpScsPath, scsPath, overwrite: true);

        var retentionPct = sourceBuildingCount > 0
            ? Math.Round(100.0 * buildingCount / sourceBuildingCount, 1)
            : 100.0;
        var spawnArr = new[] { spawnPose.Position.X, spawnPose.Position.Y, spawnPose.Position.Z };
        var spawnRotArr = new[] { spawnPose.Rotation.X, spawnPose.Rotation.Y, spawnPose.Rotation.Z, spawnPose.Rotation.W };
        var gatewayFerryToken = ferryPorts.Count > 0 ? ferryPorts[0].Token : "";
        var gatewayFerryName = ferryPorts.Count > 0 ? ferryPorts[0].DisplayName : "";
        var boundsMinX = bounds.HasPoints ? bounds.MinX : (atlasPart?.SectorOffsetX ?? 0) * 4000f;
        var boundsMaxX = bounds.HasPoints ? bounds.MaxX : boundsMinX + 4000f;
        var boundsMinZ = bounds.HasPoints ? bounds.MinZ : (atlasPart?.SectorOffsetZ ?? 0) * 4000f;
        var boundsMaxZ = bounds.HasPoints ? bounds.MaxZ : boundsMinZ + 4000f;
        var survivingRoads = map.MapItems.Values.OfType<Road>().ToList();
        var multilaneRoadCount = survivingRoads.Count(r => GetRoadLaneCount(r.RoadType.ToString()) >= 2);
        var sidewalkRoadCount = survivingRoads.Count(r =>
            r.Right.RightEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15"
            || r.Right.LeftEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15"
            || r.Left.RightEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15");
        var railingRoadCount = survivingRoads.Count(r =>
            r.Right.Railings.Models.Any(m => !string.IsNullOrWhiteSpace(m.Model.ToString()))
            || r.Left.Railings.Models.Any(m => !string.IsNullOrWhiteSpace(m.Model.ToString())));
        var lampRoadCount = survivingRoads.Count(r =>
            r.Right.Models.Any(m => string.Equals(m.Name.ToString(), assets.RoadModelLamp ?? "mod_ger_7", StringComparison.OrdinalIgnoreCase))
            || r.Left.Models.Any(m => string.Equals(m.Name.ToString(), assets.RoadModelLamp ?? "mod_ger_7", StringComparison.OrdinalIgnoreCase)));
        var roundaboutCount = map.MapItems.Values.OfType<Prefab>().Count(p =>
            p.Model.ToString() is "mod_ger_65" or "mod_ger_54" or "mod_ger_50" or "un_14001" or "un_14002" or "217");
        var tunnelRoadCount = survivingRoads.Count(r =>
            osmRoadMeta.TryGetValue(r.Uid, out var tm) && tm.IsTunnel);
        var dirtRoadCount = survivingRoads.Count(r =>
            string.Equals(r.RoadType.ToString(), assets.RoadDirt ?? "ger37", StringComparison.OrdinalIgnoreCase));

        string sha256Hex;
        using (var fs = File.OpenRead(scsPath))
        {
            sha256Hex = Convert.ToHexString(SHA256.HashData(fs)).ToLowerInvariant();
        }
        var metaPath = Path.Combine(outDir, $"{modName}_{target}.scs.meta.json");
        var metaJson = JsonSerializer.Serialize(new
        {
            project_id = modName,
            game_target = target,
            exporter_version = ExporterVersion,
            export_id = exportId,
            package_version = packageVersion,
            dlc_mode = dlcMode,
            perf_tier = perfTier,
            road_count = roadCount,
            multilane_road_count = multilaneRoadCount,
            sidewalk_road_count = sidewalkRoadCount,
            railing_road_count = railingRoadCount,
            lamp_road_count = lampRoadCount,
            sign_count = placedSignCount,
            border_crossing_count = borderCrossingCount,
            border_checkpoint_count = borderCheckpointCount,
            roundabout_count = roundaboutCount,
            dealer_count = dealerCount,
            tunnel_road_count = tunnelRoadCount,
            dirt_road_count = dirtRoadCount,
            is_left_hand_traffic = isLhdRegion,
            building_count = buildingCount,
            unique_building_model_count = uniqueBuildingModels.Count,
            unique_building_look_variant_count = uniqueBuildingLookVariants.Count,
            urban_prop_count = urbanPropCount + streetFurnitureCount,
            landmark_model_count = landmarkModelCount,
            corner_building_count = cornerBuildingCount,
            park_area_count = parkAreaCount,
            playground_prop_count = playgroundPropCount,
            pitch_prop_count = pitchPropCount,
            walkway_segment_count = walkwaySegmentCount,
            footbridge_count = footbridgeCount,
            walkway_tunnel_count = walkwayTunnelCount,
            driveway_segment_count = drivewaySegmentCount,
            parking_lot_count = parkingLotCount,
            plaza_area_count = plazaAreaCount,
            crosswalk_sign_count = crosswalkSignCount,
            street_furniture_count = streetFurnitureCount,
            tunnel_portal_count = tunnelPortalCount,
            procedural_building_count = proceduralBuildingCount,
            procedural_block_count = proceduralBlockCount,
            ground_block_count = groundBlockCount,
            sidewalk_apron_count = sidewalkApronCount,
            walk_path_segments_draped = walkPathSegmentsDraped,
            zebra_crosswalk_count = zebraCrosswalkCount,
            stepped_part_count = steppedPartCount,
            boulevard_tree_count = boulevardTreeCount + parkTreeCount,
            parked_car_count = parkedCarCount,
            neon_sign_count = neonSignCount,
            awning_count = awningCount,
            road_marking_count = roadMarkingCount,
            seawall_segment_count = seawallSegmentCount,
            iconic_bridge_count = iconicBridgeCount,
            highway_gantry_count = highwayGantryCount,
            named_gantry_count = namedGantryCount,
            storefront_fascia_count = storefrontFasciaCount,
            aerial_ground_tiles = aerialGroundTiles,
            aerial_ground_quads = aerialGroundQuads,
            turn_lane_arrow_count = turnLaneArrowCount,
            tram_track_segments = tramTrackSegments,
            max_road_grade_pct = Math.Round(maxRoadGradePct, 2),
            urban_block_tile_count = urbanBlockTileCount,
            bus_bay_count = busBayCount,
            dynamic_street_sign_count = dynamicStreetSignCount,
            living_mover_count = livingMoverCount,
            home_spawn_anchored = homeSpawnAnchored,
            source_building_count = sourceBuildingCount,
            building_budget_per_tile = buildingCapPerTile,
            building_retention_pct = retentionPct,
            roadside_building_count = roadsideBuildingCount,
            landmark_building_count = landmarkBuildingCount,
            patch_count = patchCount,
            ferry_port_count = ferryPorts.Count,
            fuel_station_count = fuelStationCount,
            attached_junction_connections = attachedJunctionConnections,
            starter_hub_connected_to_road_graph = reachability.StarterHubConnectedToRoadGraph,
            connected_company_depots = reachability.ConnectedCompanyDepots,
            companies_reachable_from_garage = reachability.CompaniesReachableFromGarage,
            total_company_depots = reachability.TotalCompanyDepots,
            has_playable_delivery_route = reachability.HasPlayableDeliveryRoute,
            unassigned_company_count = reachability.UnassignedCompanyCount,
            unassigned_garage_count = reachability.UnassignedGarageCount,
            spawn_anchor_type = spawnPose.AnchorType,
            spawn_position = spawnArr,
            spawn_rotation = spawnRotArr,
            spawn_ground_clearance_m = spawnPose.GroundClearanceM,
            atlas_world_name = atlasPart?.AtlasWorldName ?? "",
            part_tag = atlasPart?.PartTag ?? "",
            sector_offset_x = atlasPart?.SectorOffsetX ?? 0,
            sector_offset_z = atlasPart?.SectorOffsetZ ?? 0,
            emitted_sectors = emittedSectors,
            gateway_ferry_token = gatewayFerryToken,
            gateway_ferry_name = gatewayFerryName,
            bounds_min_x = boundsMinX,
            bounds_max_x = boundsMaxX,
            bounds_min_z = boundsMinZ,
            bounds_max_z = boundsMaxZ,
            certification_status = "unverified_runtime",
            playable_certified = false,
            sha256 = sha256Hex,
            generated_at_utc = DateTime.UtcNow.ToString("O"),
        }, new JsonSerializerOptions { WriteIndented = true });
        File.WriteAllText(metaPath, metaJson, Utf8NoBom);

        return new ExportResult(
            scsPath,
            stagingDir,
            roadCount,
            buildingCount,
            cutPlaneCount,
            target,
            sha256Hex,
            metaPath,
            patchCount,
            ferryPorts.Count,
            fuelStationCount,
            attachedJunctionConnections,
            reachability.StarterHubConnectedToRoadGraph,
            reachability.ConnectedCompanyDepots,
            sourceBuildingCount,
            buildingCapPerTile,
            retentionPct,
            roadsideBuildingCount,
            landmarkBuildingCount,
            reachability.CompaniesReachableFromGarage,
            reachability.TotalCompanyDepots,
            reachability.HasPlayableDeliveryRoute,
            spawnPose.AnchorType,
            spawnArr,
            spawnPose.GroundClearanceM,
            multilaneRoadCount,
            sidewalkRoadCount,
            railingRoadCount,
            lampRoadCount,
            placedSignCount,
            borderCrossingCount,
            roundaboutCount,
            dealerCount,
            tunnelRoadCount,
            isLhdRegion,
            exportId,
            packageVersion,
            borderCheckpointCount,
            uniqueBuildingModels.Count,
            uniqueBuildingLookVariants.Count,
            urbanPropCount + streetFurnitureCount,
            landmarkModelCount,
            cornerBuildingCount,
            parkAreaCount,
            playgroundPropCount,
            pitchPropCount,
            walkwaySegmentCount,
            footbridgeCount,
            walkwayTunnelCount,
            drivewaySegmentCount,
            parkingLotCount,
            plazaAreaCount,
            crosswalkSignCount,
            streetFurnitureCount,
            tunnelPortalCount,
            dirtRoadCount,
            proceduralBuildingCount,
            dynamicStreetSignCount,
            livingMoverCount,
            homeSpawnAnchored,
            proceduralBlockCount,
            groundBlockCount,
            sidewalkApronCount,
            walkPathSegmentsDraped,
            zebraCrosswalkCount,
            steppedPartCount,
            boulevardTreeCount + parkTreeCount,
            parkedCarCount,
            neonSignCount,
            awningCount,
            roadMarkingCount,
            seawallSegmentCount,
            iconicBridgeCount,
            highwayGantryCount,
            urbanBlockTileCount,
            busBayCount,
            atlasPart?.AtlasWorldName ?? "",
            atlasPart?.PartTag ?? "",
            atlasPart?.SectorOffsetX ?? 0,
            atlasPart?.SectorOffsetZ ?? 0,
            emittedSectors,
            gatewayFerryToken,
            gatewayFerryName,
            boundsMinX,
            boundsMaxX,
            boundsMinZ,
            boundsMaxZ,
            spawnRotArr);
    }

    /// <summary>
    /// Builds the lightweight shared Core archive (`{atlasWorld}_core_{target}.scs`) for a
    /// Multi-Part 1:19 Global Atlas: owns the single shared `.mbd` map header, union-calibrated
    /// `def/map_data.sii`, shared 1024px DXT5 PBR wall/roof/night/ground/seawall textures, and
    /// real cross-part ocean ferry connections linking ONLY currently installed parts.
    /// </summary>
    private static bool IsValidAtlasPartTag(string? tag) =>
        !string.IsNullOrEmpty(tag)
        && tag.Length == 2
        && tag.All(c => (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z'));

    private static bool IsValidAtlasGatewayToken(string? token, string partTag) =>
        IsValidAtlasPartTag(partTag)
        && !string.IsNullOrEmpty(token)
        && token.Length >= 5
        && token.Length <= 16
        && token.StartsWith($"p{partTag}_", StringComparison.Ordinal)
        && token.All(c => (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_');

    private static string ResolveContainedCorePath(string rootDirFull, params string[] relSegments)
    {
        var baseFull = Path.GetFullPath(rootDirFull);
        if (!baseFull.EndsWith(Path.DirectorySeparatorChar))
            baseFull += Path.DirectorySeparatorChar;
        var cur = baseFull;
        foreach (var rawSeg in relSegments)
        {
            var seg = Path.GetFileName(rawSeg);
            if (string.IsNullOrWhiteSpace(seg)
                || seg != rawSeg
                || seg is "." or ".."
                || seg.IndexOfAny(['/', '\\', ':', '\0']) >= 0)
            {
                throw new ArgumentException($"Unsafe Core path segment '{rawSeg}'");
            }
            cur = Path.Combine(cur, seg);
        }
        var full = Path.GetFullPath(cur);
        var cmp = OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
        if (!full.StartsWith(baseFull, cmp))
        {
            throw new InvalidOperationException($"Resolved Core output path '{full}' escapes '{baseFull}'");
        }
        return full;
    }

    public static AtlasCoreExportResult ExportAtlasCore(
        AtlasCoreManifest coreManifest,
        string outDir,
        string gameTarget = "ets2")
    {
        var target = GameProbe.NormalizeGameTarget(gameTarget);
        var atlasWorld = coreManifest.AtlasWorldName?.Trim().ToLowerInvariant() ?? "";
        if (string.IsNullOrWhiteSpace(atlasWorld)
            || atlasWorld.Length > 24
            || !atlasWorld.All(c => (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_'))
        {
            throw new ArgumentException($"Invalid atlas_world name '{coreManifest.AtlasWorldName}'");
        }
        if (coreManifest.Parts is null || coreManifest.Parts.Count == 0)
        {
            throw new ArgumentException("AtlasCoreManifest must contain at least one installed part");
        }

        // NEW-P0-01: Validate the ENTIRE Core manifest (tags, gateway token grammar & ownership,
        // uniqueness) BEFORE creating staging directories or writing any file on disk!
        var seenTags = new HashSet<string>(StringComparer.Ordinal);
        var seenGateways = new HashSet<string>(StringComparer.Ordinal);
        foreach (var p in coreManifest.Parts)
        {
            if (!IsValidAtlasPartTag(p.PartTag))
                throw new ArgumentException($"Invalid Atlas part_tag '{p.PartTag}' (expected 2 lowercase alphanumeric chars)");
            if (!seenTags.Add(p.PartTag))
                throw new ArgumentException($"Duplicate Atlas part_tag 'p{p.PartTag}' in Core manifest");
            if (!IsValidAtlasGatewayToken(p.GatewayFerryToken, p.PartTag))
                throw new ArgumentException(
                    $"Invalid or unowned gateway_ferry_token '{p.GatewayFerryToken}' for part 'p{p.PartTag}' (expected 'p{p.PartTag}_<alnum>')");
            if (!seenGateways.Add(p.GatewayFerryToken))
                throw new ArgumentException($"Duplicate gateway_ferry_token '{p.GatewayFerryToken}' in Core manifest");
        }

        var outDirFull = Path.GetFullPath(outDir);
        var stagingName = Path.GetFileName($"{atlasWorld}_core_{target}_staging");
        var stagingDir = ResolveContainedCorePath(outDirFull, stagingName);
        if (Directory.Exists(stagingDir))
        {
            Directory.Delete(stagingDir, recursive: true);
        }
        Directory.CreateDirectory(stagingDir);

        // 1. Emit shared 1024px DXT5 PBR building, roof, night, neon, LED, gantry & ground/seawall materials ONCE
        var sharedReg = new ProceduralBuildingGenerator.CustomAssetRegistry(
            stagingDir, partTag: null, emitSharedMaterials: true);
        sharedReg.EnsureSharedMaterialsWritten();
        CityGroundDecalBuilder.EnsureGroundMaterialsWritten(sharedReg);

        // 2. Emit shared `.mbd` header (`NormalScale = 19`) pointing StartPosition at the first active part's grounded spawn
        var first = coreManifest.Parts[0];
        var startPos = first.SpawnPosition is { Length: >= 3 }
            ? new Vector3(first.SpawnPosition[0], first.SpawnPosition[1], first.SpawnPosition[2])
            : new Vector3(2000f, 15f, 2000f);
        var startRot = first.SpawnRotation is { Length: >= 4 }
            ? new Quaternion(first.SpawnRotation[0], first.SpawnRotation[1], first.SpawnRotation[2], first.SpawnRotation[3])
            : Quaternion.Identity;
        var map = new Map
        {
            NormalScale = 19,
            CityScale = 1,
            StartPosition = startPos,
            StartRotation = startRot,
        };
        var mapDir = ResolveContainedCorePath(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, atlasWorld);
        // Core owns ONLY `{atlasWorld}.mbd` — never any sector files (parts own all sectors!)
        var emptySectorDir = ResolveContainedCorePath(mapDir, atlasWorld);
        if (Directory.Exists(emptySectorDir))
        {
            Directory.Delete(emptySectorDir, recursive: true);
        }

        // 3. Emit union-calibrated def/map_data.sii covering every active part on the ocean-compressed 1:19 grid
        var unionBounds = new BoundsTracker();
        foreach (var p in coreManifest.Parts)
        {
            unionBounds.Include(p.BoundsMinX, p.BoundsMinZ);
            unionBounds.Include(p.BoundsMaxX, p.BoundsMaxZ);
        }
        var defDir = ResolveContainedCorePath(stagingDir, "def");
        Directory.CreateDirectory(defDir);
        File.WriteAllText(
            ResolveContainedCorePath(defDir, "map_data.sii"),
            BuildCalibratedMapDataSii(unionBounds),
            Utf8NoBom);

        // 4. Emit bidirectional cross-part sea ferry connections between validated active gateway ports
        var activePorts = coreManifest.Parts.ToList();
        var ferryConnCount = 0;
        if (activePorts.Count >= 2)
        {
            var connDir = ResolveContainedCorePath(stagingDir, "def", "ferry", "connection");
            Directory.CreateDirectory(connDir);
            var addedPairs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            void EmitLink(AtlasCorePartSpec a, AtlasCorePartSpec b)
            {
                if (string.Equals(a.GatewayFerryToken, b.GatewayFerryToken, StringComparison.OrdinalIgnoreCase)) return;
                var lo = string.CompareOrdinal(a.GatewayFerryToken, b.GatewayFerryToken) < 0 ? a.GatewayFerryToken : b.GatewayFerryToken;
                var hi = lo == a.GatewayFerryToken ? b.GatewayFerryToken : a.GatewayFerryToken;
                if (!addedPairs.Add($"{lo}|{hi}")) return;

                var km = Math.Max(40, (int)Math.Round(HaversineKm(a.OriginLat, a.OriginLon, b.OriginLat, b.OriginLon)));
                var distGame = Math.Clamp(km / 19, 25, 1200);
                var timeMin = Math.Clamp(km / 22, 60, 1440);
                var price = Math.Clamp(km / 8, 180, 2400);

                var abFile = ResolveContainedCorePath(connDir, $"{a.GatewayFerryToken}_{b.GatewayFerryToken}.sii");
                var baFile = ResolveContainedCorePath(connDir, $"{b.GatewayFerryToken}_{a.GatewayFerryToken}.sii");
                File.WriteAllText(
                    abFile,
                    $"SiiNunit\n{{\nferry_connection : conn.{a.GatewayFerryToken}.{b.GatewayFerryToken}\n{{\n\tprice: {price}\n\ttime: {timeMin}\n\tdistance: {distGame}\n}}\n}}\n",
                    Utf8NoBom);
                File.WriteAllText(
                    baFile,
                    $"SiiNunit\n{{\nferry_connection : conn.{b.GatewayFerryToken}.{a.GatewayFerryToken}\n{{\n\tprice: {price}\n\ttime: {timeMin}\n\tdistance: {distGame}\n}}\n}}\n",
                    Utf8NoBom);
                ferryConnCount += 2;
            }

            if (activePorts.Count <= 10)
            {
                for (var i = 0; i < activePorts.Count; i++)
                {
                    for (var j = i + 1; j < activePorts.Count; j++)
                    {
                        EmitLink(activePorts[i], activePorts[j]);
                    }
                }
            }
            else
            {
                // Cyclic global ring guarantees 100% single-component connectivity + nearest 4 neighbors per port
                for (var i = 0; i < activePorts.Count; i++)
                {
                    EmitLink(activePorts[i], activePorts[(i + 1) % activePorts.Count]);
                    var nearest = activePorts
                        .Where((_, idx) => idx != i)
                        .OrderBy(o => HaversineKm(activePorts[i].OriginLat, activePorts[i].OriginLon, o.OriginLat, o.OriginLon))
                        .Take(4);
                    foreach (var nb in nearest)
                    {
                        EmitLink(activePorts[i], nb);
                    }
                }
            }
        }

        // 5. Manifest, description, attribution & atomic zip
        var exportId = Convert.ToHexString(RandomNumberGenerator.GetBytes(6)).ToLowerInvariant();
        var packageVersion = $"{ExporterVersion}-wf.{exportId}";
        var partNames = string.Join(", ", coreManifest.Parts.Select(p => p.Label));
        File.WriteAllText(
            ResolveContainedCorePath(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"{packageVersion}\"\n\tdisplay_name: \"WorldForge 1:19 Global Atlas [CORE — {coreManifest.Parts.Count} Parts]\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Utf8NoBom);
        File.WriteAllText(
            ResolveContainedCorePath(stagingDir, "description.txt"),
            $"WorldForge 1:19 Global Multi-Part Atlas Core Pack ({target.ToUpperInvariant()}, v{ExporterVersion}, build {exportId}).\nShared map header (/map/{atlasWorld}.mbd), union GPS calibration, shared 1024px DXT5 PBR materials, and {ferryConnCount / 2} bidirectional sea ferry routes connecting:\n{partNames}\n",
            Utf8NoBom);
        File.WriteAllText(
            ResolveContainedCorePath(stagingDir, "ATTRIBUTION.txt"),
            "WorldForge 1:19 Global Multi-Part Atlas — Dataset Attribution\n============================================================\n- OpenStreetMap contributors (ODbL 1.0)\n- Copernicus DEM / Mapzen Terrarium Elevation\n- Natural Earth 50m Cultural Vectors (Public Domain)\n",
            Utf8NoBom);

        Directory.CreateDirectory(outDirFull);
        var scsFileName = Path.GetFileName($"{atlasWorld}_core_{target}.scs");
        var scsPath = ResolveContainedCorePath(outDirFull, scsFileName);
        var tmpScsPath = ResolveContainedCorePath(outDirFull, Path.GetFileName($"{scsFileName}.{Guid.NewGuid():N}.tmp"));
        using (var zipStream = new FileStream(tmpScsPath, FileMode.Create))
        using (var archive = new ZipArchive(zipStream, ZipArchiveMode.Create))
        {
            foreach (var filePath in Directory.GetFiles(stagingDir, "*", SearchOption.AllDirectories))
            {
                var relPath = Path.GetRelativePath(stagingDir, filePath).Replace('\\', '/');
                archive.CreateEntryFromFile(filePath, relPath, CompressionLevel.NoCompression);
            }
        }
        File.Move(tmpScsPath, scsPath, overwrite: true);

        string sha256Hex;
        using (var fs = File.OpenRead(scsPath))
        {
            sha256Hex = Convert.ToHexString(SHA256.HashData(fs)).ToLowerInvariant();
        }
        var metaPath = ResolveContainedCorePath(outDirFull, Path.GetFileName($"{scsFileName}.meta.json"));
        var metaJson = JsonSerializer.Serialize(new
        {
            atlas_world = atlasWorld,
            game_target = target,
            exporter_version = ExporterVersion,
            export_id = exportId,
            package_version = packageVersion,
            part_count = coreManifest.Parts.Count,
            ferry_connection_count = ferryConnCount,
            sha256 = sha256Hex,
            generated_at_utc = DateTime.UtcNow.ToString("O"),
        }, new JsonSerializerOptions { WriteIndented = true });
        File.WriteAllText(metaPath, metaJson, Utf8NoBom);

        return new AtlasCoreExportResult(
            scsPath,
            stagingDir,
            atlasWorld,
            target,
            sha256Hex,
            metaPath,
            exportId,
            packageVersion,
            coreManifest.Parts.Count,
            ferryConnCount);
    }

    private static double HaversineKm(double lat1, double lon1, double lat2, double lon2)
    {
        const double r = 6371.0;
        var dLat = (lat2 - lat1) * Math.PI / 180.0;
        var dLon = (lon2 - lon1) * Math.PI / 180.0;
        var a = Math.Sin(dLat * 0.5) * Math.Sin(dLat * 0.5)
            + Math.Cos(lat1 * Math.PI / 180.0) * Math.Cos(lat2 * Math.PI / 180.0)
            * Math.Sin(dLon * 0.5) * Math.Sin(dLon * 0.5);
        return 2.0 * r * Math.Atan2(Math.Sqrt(a), Math.Sqrt(Math.Max(0.0, 1.0 - a)));
    }

    public static void TranslateMapRigidly(Map map, Vector3 shift)
    {
        var seen = new HashSet<INode>(ReferenceEqualityComparer.Instance);
        var orderedNodes = new List<INode>();
        void Collect(INode? n)
        {
            if (n is not null && seen.Add(n))
            {
                orderedNodes.Add(n);
            }
        }
        foreach (var n in map.Nodes.Values) Collect(n);
        foreach (var item in map.MapItems.Values)
        {
            switch (item)
            {
                case SingleNodeItem sni:
                    Collect(sni.Node);
                    break;
                case PolylineItem pli:
                    Collect(pli.Node);
                    Collect(pli.ForwardNode);
                    break;
                case Prefab pf:
                    foreach (var pn in pf.Nodes) Collect(pn);
                    foreach (var sl in pf.SlaveItems)
                    {
                        if (sl is SingleNodeItem ss) Collect(ss.Node);
                        if (sl is Company comp)
                        {
                            foreach (var sp in comp.SpawnPoints) Collect(sp.Node);
                        }
                    }
                    break;
                case PathItem pi:
                    foreach (var pn in pi.Nodes) Collect(pn);
                    break;
                case PolygonItem pg:
                    foreach (var pn in pg.Nodes) Collect(pn);
                    break;
            }
        }

        // Snapshot every node's exact pre-shift Rotation because rigid translation must be rotation-invariant,
        // and moving nodes one-by-one can trigger TruckLib's Node.set_Position mid-shift recalculation while
        // only one endpoint is shifted (which twists rotations and spikes Road.Length -> int32 214748.4m!).
        var origRotations = new Quaternion[orderedNodes.Count];
        for (var i = 0; i < orderedNodes.Count; i++)
        {
            origRotations[i] = orderedNodes[i].Rotation;
        }

        // Translate every node atomically (prefer TruckLib's private `position` backing field when available
        // so zero mid-shift Recalculate side-effects fire; fall back to Position += shift + full restore).
        var posField = typeof(Node).GetField("position", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
        for (var i = 0; i < orderedNodes.Count; i++)
        {
            var n = orderedNodes[i];
            if (posField is not null && n is Node concreteNode)
            {
                posField.SetValue(concreteNode, concreteNode.Position + shift);
            }
            else
            {
                n.Position += shift;
            }
        }

        // Restore exact pre-shift rotations and verify Polyline/Path lengths cleanly once ALL
        // nodes have arrived at their shifted coordinates! Never silently swallow recalculation errors.
        for (var i = 0; i < orderedNodes.Count; i++)
        {
            orderedNodes[i].Rotation = origRotations[i];
        }
        var recalcLenMethod = typeof(PolylineItem).GetMethod(
            "RecalculateLength",
            System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
        foreach (var item in map.MapItems.Values)
        {
            if (item is PolylineItem pli)
            {
                try
                {
                    if (recalcLenMethod is not null) recalcLenMethod.Invoke(pli, null);
                    else pli.Recalculate();
                }
                catch (Exception ex)
                {
                    throw new InvalidOperationException(
                        $"Rigid translation failed to recalculate {item.GetType().Name} UID 0x{item.Uid:X}: {ex.Message}", ex);
                }
                if (!float.IsFinite(pli.Length) || (pli is Road && pli.Length > 999f))
                {
                    throw new InvalidOperationException(
                        $"Rigid translation produced invalid {item.GetType().Name} length {pli.Length} on UID 0x{item.Uid:X}");
                }
            }
            else if (item is Mover mv)
            {
                try
                {
                    mv.Recalculate();
                }
                catch (Exception ex)
                {
                    throw new InvalidOperationException(
                        $"Rigid translation failed to recalculate Mover UID 0x{item.Uid:X}: {ex.Message}", ex);
                }
                if (mv.Lengths.Any(l => !float.IsFinite(l) || l < 0f))
                {
                    throw new InvalidOperationException(
                        $"Rigid translation produced non-finite Mover path length on UID 0x{item.Uid:X}");
                }
            }
        }

        // Rebuild Map.Sectors strictly from the translated node positions so Map.Save() writes ONLY
        // the shifted sectors and drops the original unshifted (0,0) sector keys!
        map.Sectors.Clear();
        foreach (var n in orderedNodes)
        {
            var sc = Map.GetSectorOfCoordinate(n.Position);
            if (!map.Sectors.ContainsKey(sc))
            {
                map.AddSector(sc);
            }
        }
    }

    private static int[][] CollectEmittedSectorCoords(string mapSectorsDir)
    {
        if (!Directory.Exists(mapSectorsDir)) return [];
        var list = new List<int[]>();
        foreach (var f in Directory.GetFiles(mapSectorsDir, "sec*.base"))
        {
            var stem = Path.GetFileNameWithoutExtension(f); // sec+0000+0000
            if (stem.Length >= 13 && stem.StartsWith("sec", StringComparison.OrdinalIgnoreCase))
            {
                var rest = stem[3..];
                var splitIdx = rest.IndexOfAny(['+', '-'], 1);
                if (splitIdx > 0
                    && int.TryParse(rest[..splitIdx], NumberStyles.Integer, CultureInfo.InvariantCulture, out var sx)
                    && int.TryParse(rest[splitIdx..], NumberStyles.Integer, CultureInfo.InvariantCulture, out var sz))
                {
                    list.Add([sx, sz]);
                }
            }
        }
        list.Sort((a, b) => a[0] != b[0] ? a[0].CompareTo(b[0]) : a[1].CompareTo(b[1]));
        return [.. list];
    }

    public static bool IsFuelOrRestProp(string? kind) =>
        string.Equals(kind, "fuel", StringComparison.OrdinalIgnoreCase)
        || string.Equals(kind, "rest_area", StringComparison.OrdinalIgnoreCase)
        || string.Equals(kind, "gas_station", StringComparison.OrdinalIgnoreCase);

    /// <summary>
    /// Computes the right-handed +Y rotation angle (radians) that aligns a TruckLib prefab's node[0]
    /// forward direction onto <paramref name="desiredWorldDir2D"/> (pointing INTO the prefab).
    /// Note: TruckLib's <c>Prefab.Add</c> automatically normalizes <c>ppd.Nodes[0].Direction</c> onto
    /// <c>(0, 0, -1)</c> before applying the passed rotation quaternion, so we must NOT subtract
    /// the raw PPD node[0] angle again (doing so twists non-north prefabs such as Garage 43001 and
    /// Gas Station 59 by 90 degrees sideways).
    /// </summary>
    public static float ComputePrefabYawForNode0(Vector3 localNode0Dir, Vector2 desiredWorldDir2D)
    {
        _ = localNode0Dir;
        var wx = desiredWorldDir2D.X;
        var wz = desiredWorldDir2D.Y;
        if (wx * wx + wz * wz < 1e-6f)
            return 0f;
        return MathF.Atan2(-wx, -wz);
    }

    /// <summary>
    /// Computes the TruckLib `Prefab.Add` yaw such that `GetWorldNodeDirection(ppd, nodeIdx, yaw)`
    /// aligns with `desiredWorldDir2D`, accounting for TruckLib's internal normalization of `Nodes[0]`.
    /// </summary>
    public static float ComputePrefabYawForNode(PrefabDescriptor ppd, ushort nodeIdx, Vector2 desiredWorldDir2D)
    {
        var desiredAngle = ComputePrefabYawForNode0(Vector3.Zero, desiredWorldDir2D);
        if (ppd.Nodes.Count == 0 || nodeIdx == 0 || nodeIdx >= ppd.Nodes.Count)
            return desiredAngle;
        var d0 = ppd.Nodes[0].Direction;
        var dn = ppd.Nodes[nodeIdx].Direction;
        var normAngle = (d0.X * d0.X + d0.Z * d0.Z > 1e-6f) ? MathF.Atan2(-d0.X, -d0.Z) : 0f;
        var localAngle = (dn.X * dn.X + dn.Z * dn.Z > 1e-6f) ? MathF.Atan2(-dn.X, -dn.Z) : 0f;
        return desiredAngle + normAngle - localAngle;
    }

    public static Vector2 GetWorldNodeDirection(PrefabDescriptor ppd, ushort nodeIdx, float yaw)
    {
        if (nodeIdx >= ppd.Nodes.Count) return new Vector2(0f, -1f);
        // Mirror TruckLib's internal normalization that rotates ppd.Nodes[0].Direction onto (0, 0, -1)
        var d0 = ppd.Nodes[0].Direction;
        var normAngle = (d0.X * d0.X + d0.Z * d0.Z > 1e-6f) ? MathF.Atan2(-d0.X, -d0.Z) : 0f;
        var local = ppd.Nodes[nodeIdx].Direction;
        var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw - normAngle);
        var world = Vector3.Transform(local, rot);
        var v = new Vector2(world.X, world.Z);
        return v.LengthSquared() > 1e-6f ? Vector2.Normalize(v) : new Vector2(0f, -1f);
    }

    private static Vector3 ComputeTruckLibLocalNodeOffset(PrefabDescriptor ppd, ushort nodeIdx)
    {
        if (nodeIdx >= ppd.Nodes.Count || ppd.Nodes.Count == 0) return Vector3.Zero;
        var d0 = ppd.Nodes[0].Direction;
        var normAngle = (d0.X * d0.X + d0.Z * d0.Z > 1e-6f) ? MathF.Atan2(-d0.X, -d0.Z) : 0f;
        var normRot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, -normAngle);
        return Vector3.Transform(ppd.Nodes[nodeIdx].Position - ppd.Nodes[0].Position, normRot);
    }

    private static Vector2 GetJunctionArmOutwardDir(PlacedJunction j, ushort nodeIdx)
    {
        if (nodeIdx < j.Prefab.Nodes.Count)
        {
            var nPos = j.Prefab.Nodes[nodeIdx].Position;
            var outVec = new Vector2(nPos.X - j.Center.X, nPos.Z - j.Center.Y);
            if (outVec.LengthSquared() > 1e-2f)
                return Vector2.Normalize(outVec);
        }
        return -GetWorldNodeDirection(j.Descriptor, nodeIdx, j.Yaw);
    }

    private static bool IsDirectionCompatibleForAttach(Vector2 incomingRoadDir, Vector2 nodeWorldForwardDir)
    {
        if (incomingRoadDir.LengthSquared() < 1e-4f || nodeWorldForwardDir.LengthSquared() < 1e-4f)
            return false;
        var inNorm = Vector2.Normalize(incomingRoadDir);
        var nodeNorm = Vector2.Normalize(nodeWorldForwardDir);
        return Vector2.Dot(inNorm, nodeNorm) > 0.25f;
    }

    private static string BuildCalibratedMapDataSii(BoundsTracker bounds)
    {
        var minX = bounds.HasPoints ? bounds.MinX : -2000f;
        var maxX = bounds.HasPoints ? bounds.MaxX : 6000f;
        var minZ = bounds.HasPoints ? bounds.MinZ : -2000f;
        var maxZ = bounds.HasPoints ? bounds.MaxZ : 6000f;

        var cx = (minX + maxX) * 0.5f;
        var cz = (minZ + maxZ) * 0.5f;
        var spanX = MathF.Max(4000f, maxX - minX + 1000f);
        var spanZ = MathF.Max(4000f, maxZ - minZ + 1000f);
        var pad = MathF.Max(5000f, MathF.Max(spanX, spanZ) * 0.6f);

        var camMinX = minX - pad;
        var camMinZ = minZ - pad;
        var camMaxX = maxX + pad;
        var camMaxZ = maxZ + pad;

        static string F(float v) => v.ToString("F1", CultureInfo.InvariantCulture);

        var maxSpan = MathF.Max(spanX, spanZ);
        var z4 = MathF.Max(220f, MathF.Min(maxSpan > 40000f ? 2800f : 900f, maxSpan * 0.08f));
        var z5 = MathF.Max(520f, MathF.Min(maxSpan > 40000f ? 8500f : 2400f, maxSpan * 0.18f));
        var z6 = MathF.Max(1200f, MathF.Min(maxSpan > 40000f ? 24000f : 7000f, maxSpan * 0.42f));
        var z7 = MathF.Max(2600f, MathF.Min(maxSpan > 40000f ? 75000f : 20000f, maxSpan * 0.95f));
        var p4 = MathF.Max(18f, MathF.Min(maxSpan > 40000f ? 180f : 70f, z4 * 0.08f));
        var p5 = MathF.Max(36f, MathF.Min(maxSpan > 40000f ? 450f : 180f, z5 * 0.08f));
        var p6 = MathF.Max(75f, MathF.Min(maxSpan > 40000f ? 1200f : 420f, z6 * 0.08f));
        var p7 = MathF.Max(150f, MathF.Min(maxSpan > 40000f ? 2800f : 950f, z7 * 0.08f));

        return
            "SiiNunit\n{\nmap_data : .map.data {\n"
            + "\troad_color: 0xFF707070\n"
            + "\troad_discovered_color: 0xFF4cc6ff\n"
            + "\tjob_road_color: 0x50353535\n"
            + "\tjob_road_discovered_color: 0xFF2b3436\n"
            + "\tworld_road_color: 0xFF707070\n"
            + "\tworld_road_discovered_color: 0xFF4cc6ff\n"
            + "\tfleet_manager_road_color: 0xFF424242\n"
            + "\tfleet_manager_road_discovered_color: 0xFF424242\n"
            + "\tprefab_color: 0xFF737373\n"
            + "\tprefab_obstacle_color: 0xFF333333\n"
            + "\tprefab_grass_color: 0xFF737373\n"
            + "\tprefab_discovered_color: 0xFF98CAEB\n"
            + "\tprefab_obstacle_discovered_color: 0xFF3ba2e0\n"
            + "\tprefab_grass_discovered_color: 0xFF95CAA9\n"
            + "\toutline_color: 0xFF000000\n"
            + "\tnavigation_color: 0xFF07077C\n"
            + "\tnavigation_current_color: 0xFF0C42DF\n"
            + "\tnavigation_highlight_color: 0xFF0C42DF\n"
            + "\tnavigation_fade_color: 0xFF07077C\n"
            + "\tnavigation_arrow_color: 0xFF06FB11\n"
            + "\tmap_area_color_name[]: \"Road\"\n"
            + "\tmap_area_color[]: 0xFF707070\n"
            + "\tmap_area_discovered_color[]: 0xFF4cc6ff\n"
            + "\tmap_area_color_name[]: \"Light\"\n"
            + "\tmap_area_color[]: 0xFF737373\n"
            + "\tmap_area_discovered_color[]: 0xFF98CAEB\n"
            + "\tmap_area_color_name[]: \"Dark\"\n"
            + "\tmap_area_color[]: 0xFF333333\n"
            + "\tmap_area_discovered_color[]: 0xFF3ba2e0\n"
            + "\tmap_area_color_name[]: \"Green\"\n"
            + "\tmap_area_color[]: 0xFF737373\n"
            + "\tmap_area_discovered_color[]: 0xFF95CAA9\n"
            + "\tzoom_uplift[0]: 50.0\n"
            + "\tzoom_uplift[1]: 220.0\n"
            + "\tzoom_uplift[2]: 900.0\n"
            + "\tzoom_uplift[3]: 3200.0\n"
            + $"\tzoom_uplift[4]: {F(z4)}\n"
            + $"\tzoom_uplift[5]: {F(z5)}\n"
            + $"\tzoom_uplift[6]: {F(z6)}\n"
            + $"\tzoom_uplift[7]: {F(z7)}\n"
            + "\tplayer_size[0]: 15.0\n"
            + "\tplayer_size[1]: 35.0\n"
            + "\tplayer_size[2]: 120.0\n"
            + "\tplayer_size[3]: 500.0\n"
            + $"\tplayer_size[4]: {F(p4)}\n"
            + $"\tplayer_size[5]: {F(p5)}\n"
            + $"\tplayer_size[6]: {F(p6)}\n"
            + $"\tplayer_size[7]: {F(p7)}\n"
            + "\troad_size_factor[0]: 1.0\n"
            + "\troad_size_factor[1]: 1.0\n"
            + "\troad_size_factor[2]: 1.5\n"
            + "\troad_size_factor[3]: 3.0\n"
            + "\troad_size_factor[4]: 1.0\n"
            + "\troad_size_factor[5]: 1.5\n"
            + "\troad_size_factor[6]: 4.5\n"
            + "\troad_size_factor[7]: 8.0\n"
            + "\tfull_detail[0]: true\n"
            + "\tfull_detail[1]: true\n"
            + "\tfull_detail[2]: true\n"
            + "\tfull_detail[3]: true\n"
            + "\tfull_detail[4]: true\n"
            + "\tfull_detail[5]: true\n"
            + "\tfull_detail[6]: false\n"
            + "\tfull_detail[7]: false\n"
            + "\ticon_size[0]: (13.0, 13.0)\n"
            + "\ticon_size[1]: (10.0, 10.0)\n"
            + "\ticon_size[2]: (7.0, 7.0)\n"
            + "\ticon_size[3]: (7.0, 7.0)\n"
            + "\ticon_size[4]: (17.0, 17.0)\n"
            + "\ticon_size[5]: (13.0, 13.0)\n"
            + "\ticon_size[6]: (11.0, 11.0)\n"
            + "\ticon_size[7]: (11.0, 11.0)\n"
            + "\tcity_icon_size[0]: (13.0, 13.0)\n"
            + "\tcity_icon_size[1]: (10.0, 10.0)\n"
            + "\tcity_icon_size[2]: (7.0, 7.0)\n"
            + "\tcity_icon_size[3]: (7.0, 7.0)\n"
            + "\tcity_icon_size[4]: (17.0, 17.0)\n"
            + "\tcity_icon_size[5]: (13.0, 13.0)\n"
            + "\tcity_icon_size[6]: (11.0, 11.0)\n"
            + "\tcity_icon_size[7]: (13.0, 13.0)\n"
            + "\tcompany_icon_size[0]: (32.0, 8.0)\n"
            + "\tcompany_icon_size[1]: (20.0, 5.0)\n"
            + "\tcompany_icon_size[2]: (0.0, 0.0)\n"
            + "\tcompany_icon_size[3]: (0.0, 0.0)\n"
            + "\tcompany_icon_size[4]: (60.0, 15.0)\n"
            + "\tcompany_icon_size[5]: (40.0, 10.0)\n"
            + "\tcompany_icon_size[6]: (16.0, 4.0)\n"
            + "\tcompany_icon_size[7]: (16.0, 4.0)\n"
            + $"\tcamera_limits_min[0]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[1]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[2]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[3]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[4]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[5]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[6]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_min[7]: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tcamera_limits_max[0]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[1]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[2]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[3]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[4]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[5]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[6]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + $"\tcamera_limits_max[7]: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + "\tmap_items_flags[0]: 0xC6C5FFF\n"
            + "\tmap_items_flags[1]: 0xC6C5FFF\n"
            + "\tmap_items_flags[2]: 0xC6C5F7F\n"
            + "\tmap_items_flags[3]: 0xC6C5F7F\n"
            + "\tmap_items_flags[4]: 0xC6C5FAF\n"
            + "\tmap_items_flags[5]: 0xC6C5F27\n"
            + "\tmap_items_flags[6]: 0xC6C5407\n"
            + "\tmap_items_flags[7]: 0xC481402\n"
            + "\tmap_3d_camera_pitch: 40.0\n"
            + $"\tui_map_center: ({F(cx)}, {F(cz)})\n"
            + $"\tui_map_size: ({F(spanX)}, {F(spanZ)})\n"
            + $"\tui_map_camera_min: ({F(camMinX)}, {F(camMinZ)})\n"
            + $"\tui_map_camera_max: ({F(camMaxX)}, {F(camMaxZ)})\n"
            + "\tui_map_always_draw_city: true\n"
            + "\tcity_pin_75_pop: 0.0\n"
            + "\tcity_pin_100_pop: 200000.0\n"
            + "\tcity_pin_150_pop: 8000000.0\n"
            + "\tnavigation_city_penalty: 3.0\n"
            + "\tnavigation_slow_road_penalty: 5.0\n"
            + "}\n}\n";
    }

    private static float SampleElevAtWorld(TileVectorsDto tile, float wx, float wz, float offX, float offZ, float fallbackY) =>
        tile.Elevation?.Sample(wx - offX, wz - offZ, 4000f) ?? fallbackY;

    private static bool IsWaterCell(LandcoverGridDto? landcover, float lx, float lz) =>
        landcover is not null && landcover.Sample(lx, lz, 4000f) == 5;

    private static bool HasWaterNearCity(TileVectorsDto tile, float wx, float wz, float offX, float offZ, float radiusM)
    {
        var lx = wx - offX;
        var lz = wz - offZ;
        if (tile.Water is not null)
        {
            foreach (var w in tile.Water)
            {
                foreach (var pt in w.PointsXy)
                {
                    var dx = (float)pt[0] - lx;
                    var dz = (float)pt[1] - lz;
                    if (dx * dx + dz * dz <= radiusM * radiusM)
                    {
                        return true;
                    }
                }
            }
        }
        if (tile.Landcover is not null)
        {
            for (var dz = -radiusM; dz <= radiusM; dz += 200f)
            {
                for (var dx = -radiusM; dx <= radiusM; dx += 200f)
                {
                    if (tile.Landcover.Sample(lx + dx, lz + dz, 4000f) == 5)
                    {
                        return true;
                    }
                }
            }
        }
        return false;
    }

    private static bool IsInsideAnyClearZone(Vector2 pt, List<(Vector2 Center, float Radius)> zones)
    {
        foreach (var (center, radius) in zones)
        {
            if (Vector2.DistanceSquared(pt, center) < radius * radius) return true;
        }
        return false;
    }

    private static void ReservePrefabClearance(
        List<(Vector2 Center, float Radius)> zones,
        Vector3 node0WorldPos,
        PrefabDescriptor ppd,
        float yaw,
        float radius)
    {
        var centerOffsetLocal = Vector3.Zero;
        if (ppd.Nodes.Count > 0)
        {
            var n0 = ppd.Nodes[0].Position;
            for (var i = 0; i < ppd.Nodes.Count; i++)
            {
                centerOffsetLocal += ppd.Nodes[i].Position - n0;
            }
            centerOffsetLocal /= ppd.Nodes.Count;
        }
        var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        var centerWorld = node0WorldPos + Vector3.Transform(centerOffsetLocal, rot);
        zones.Add((new Vector2(centerWorld.X, centerWorld.Z), MathF.Max(45f, radius)));
        zones.Add((new Vector2(node0WorldPos.X, node0WorldPos.Z), 45f));
    }

    private static (PlacedJunction Junction, ushort NodeIndex, Vector3 NodePos, int ArmLanes)? TryFindFreeJunctionNode(
        List<PlacedJunction> junctions,
        Vector3 pt,
        float snapRadius,
        Vector2? expectedArmOutDir = null,
        int? requiredLaneCount = null,
        float maxVerticalDiff = 4.5f)
    {
        var pt2D = new Vector2(pt.X, pt.Z);
        var bestDist2 = float.MaxValue;
        (PlacedJunction, ushort, Vector3, int)? best = null;
        foreach (var j in junctions)
        {
            var effSnap = MathF.Max(snapRadius, j.ArmRadius + 14f);
            var maxReach = effSnap + j.ArmRadius + 24f;
            if (Vector2.DistanceSquared(j.Center, pt2D) > maxReach * maxReach)
                continue;
            var effSnapSq = effSnap * effSnap;
            for (ushort k = 0; k < j.Prefab.Nodes.Count; k++)
            {
                if (j.UsedNodes.Contains(k)) continue;
                var armLanes = j.GetArmLaneCount(k);
                if (requiredLaneCount.HasValue && armLanes != requiredLaneCount.Value) continue;
                var node = j.Prefab.Nodes[k];
                if (MathF.Abs(node.Position.Y - pt.Y) > maxVerticalDiff) continue;
                // TruckLib initializes every fresh Prefab node with ForwardItem = j.Prefab and BackwardItem = null!
                var isFree = (node.BackwardItem is null && ReferenceEquals(node.ForwardItem, j.Prefab))
                    || (node.ForwardItem is null && ReferenceEquals(node.BackwardItem, j.Prefab));
                if (!isFree) continue;

                if (expectedArmOutDir.HasValue)
                {
                    var armOut = GetJunctionArmOutwardDir(j, k);
                    if (Vector2.Dot(armOut, expectedArmOutDir.Value) < 0.35f) continue;
                }

                var n2D = new Vector2(node.Position.X, node.Position.Z);
                var d2 = Vector2.DistanceSquared(n2D, pt2D);
                if (d2 < effSnapSq && d2 < bestDist2)
                {
                    bestDist2 = d2;
                    best = (j, k, node.Position, armLanes);
                }
            }
        }
        return best;
    }

    private static (Vector2 Anchor, Vector2 RoadPoint, Vector2 RoadNormal)? FindClearAnchorNearRoad(
        Vector2 target,
        TileVectorsDto tile,
        float offX,
        float offZ,
        List<RoadSeg2D> allRoadSegments,
        List<(Vector2 Center, float Radius)> reservedZones,
        float minRoadClearance = 36f,
        float minZoneClearance = 55f)
    {
        // Prefer nearest major road segment within 800m; fall back to any road segment
        RoadSeg2D? bestSeg = null;
        Vector2 bestProj = target;
        var bestDist2 = float.MaxValue;

        foreach (var preferMajor in new[] { true, false })
        {
            foreach (var seg in allRoadSegments)
            {
                if (preferMajor && !seg.IsMajor) continue;
                var ab = seg.B - seg.A;
                var lenSq = ab.LengthSquared();
                if (lenSq < 1e-2f) continue;
                var t = Math.Clamp(Vector2.Dot(target - seg.A, ab) / lenSq, 0f, 1f);
                var proj = seg.A + ab * t;
                var d2 = Vector2.DistanceSquared(target, proj);
                if (d2 < bestDist2)
                {
                    bestDist2 = d2;
                    bestProj = proj;
                    bestSeg = seg;
                }
            }
            if (bestSeg is not null && bestDist2 < 800f * 800f) break;
        }

        if (bestSeg is null) return null;

        var dir = bestSeg.B - bestSeg.A;
        var len = dir.Length();
        if (len < 1e-2f) return null;
        var tangent = dir / len;
        var normal = new Vector2(-tangent.Y, tangent.X);

        float[] offsets = [60f, -60f, 85f, -85f, 115f, -115f];
        float[] shifts = [0f, 55f, -55f, 110f, -110f];

        foreach (var shift in shifts)
        {
            var basePt = bestProj + tangent * shift;
            foreach (var dist in offsets)
            {
                var cand = basePt + normal * dist;
                if (IsWaterCell(tile.Landcover, cand.X - offX, cand.Y - offZ)) continue;
                if (IsNearAnyRoad(cand, allRoadSegments, minRoadClearance)) continue;
                if (reservedZones.Any(z => Vector2.DistanceSquared(cand, z.Center) < (z.Radius + minZoneClearance * 0.5f) * (z.Radius + minZoneClearance * 0.5f)))
                    continue;
                var dirFromRoad = dist >= 0 ? normal : -normal;
                return (cand, basePt, dirFromRoad);
            }
        }

        // Fallback even if near another road as long as not in water or on top of another prefab
        foreach (var dist in offsets)
        {
            var cand = bestProj + normal * dist;
            if (IsWaterCell(tile.Landcover, cand.X - offX, cand.Y - offZ)) continue;
            if (IsInsideAnyClearZone(cand, reservedZones)) continue;
            var dirFromRoad = dist >= 0 ? normal : -normal;
            return (cand, bestProj, dirFromRoad);
        }

        return null;
    }

    private static RoadNodeAnchor? FindNearestRoadAnchor(Vector2 pt, List<RoadNodeAnchor> anchors, float maxDist = 450f)
    {
        RoadNodeAnchor? best = null;
        var bestD2 = maxDist * maxDist;
        foreach (var a in anchors)
        {
            var d2 = Vector2.DistanceSquared(pt, new Vector2(a.WorldPos.X, a.WorldPos.Z));
            if (d2 < bestD2)
            {
                bestD2 = d2;
                best = a;
            }
        }
        return best;
    }

    private static bool IsJunctionPrefabToken(string tok) =>
        tok.StartsWith("un_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("mod_ger_", StringComparison.OrdinalIgnoreCase)
        || tok.StartsWith("ger_", StringComparison.OrdinalIgnoreCase)
        || tok is "259" or "24uk" or "19uk" or "22uk" or "217";

    private static ushort GetCompanyAttachNode(string prefabToken, PrefabDescriptor ppd) =>
        string.Equals(prefabToken, "at_0j005", StringComparison.OrdinalIgnoreCase) && ppd.Nodes.Count >= 2
            ? (ushort)1
            : (ushort)0;

    private static void ReserveCompanyYardClearance(
        List<(Vector2 Center, float Radius)> zones,
        Vector3 node0WorldPos,
        Vector3 entranceWorldPos,
        PrefabDescriptor ppd,
        float yaw,
        float defaultRadius)
    {
        ReservePrefabClearance(zones, node0WorldPos, ppd, yaw, defaultRadius);
        zones.Add((new Vector2(entranceWorldPos.X, entranceWorldPos.Z), 48f));
        if (ppd.SpawnPoints.Count > 0 && ppd.Nodes.Count > 0)
        {
            var d0 = ppd.Nodes[0].Direction;
            var normAngle = (d0.X * d0.X + d0.Z * d0.Z > 1e-6f) ? MathF.Atan2(-d0.X, -d0.Z) : 0f;
            var totalRot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw - normAngle);
            var n0 = ppd.Nodes[0].Position;
            var spSum = Vector3.Zero;
            var worldPts = new List<Vector2>(ppd.SpawnPoints.Count);
            foreach (var sp in ppd.SpawnPoints)
            {
                var wp = node0WorldPos + Vector3.Transform(sp.Position - n0, totalRot);
                spSum += wp;
                worldPts.Add(new Vector2(wp.X, wp.Z));
            }
            var yardCenter = new Vector2(spSum.X / ppd.SpawnPoints.Count, spSum.Z / ppd.SpawnPoints.Count);
            var maxDist = 45f;
            foreach (var wp in worldPts)
            {
                var d = Vector2.Distance(yardCenter, wp) + 22f;
                if (d > maxDist) maxDist = d;
            }
            zones.Add((yardCenter, MathF.Min(95f, maxDist)));
        }
    }

    private static (int Count, Func<float, float, float> SampleSurfaceY, List<(BezierPatch Patch, float MinX, float MaxX, float MinZ, float MaxZ)> Created) BuildTerrainPatches(
        Map map,
        ElevationGridDto elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        int gridN,
        List<(Vector3 A, Vector3 B)> finalRoads3D,
        List<(Vector2 Center, float Radius, float SurfaceY, bool IsYard)> finalPrefabPads,
        List<Vector2> buildingCenters2D,
        string? grassMat,
        string? meadowMat,
        string? farmlandMat,
        string? rockMat,
        string? urbanMat,
        string? forestVeg,
        string? desertMat = null,
        string? snowMat = null,
        bool isAridBiome = false)
    {
        var count = 0;
        var patchSize = 4000f / gridN;
        // Tight conformal road & pad radii coupled with inverse-distance-weighted nearest-road elevation
        // (eliminating the old 90m Min-clamp that dragged hillside road terrain down to nearby valley roads
        // and caused 3-6m floating roads!).
        var roadFlatR = MathF.Max(22f, patchSize * 0.19f);
        var roadBlendR = roadFlatR + 34f;
        var padFlatR = MathF.Max(56f, patchSize * 0.30f);
        var padBlendR = padFlatR + 48f;

        // Spatial grid for fast O(1) road-elevation lookup per Bezier control point
        var cell = MathF.Max(90f, roadBlendR + 10f);
        var roadGrid = new Dictionary<(int, int), List<(Vector3 A, Vector3 B)>>();
        foreach (var seg in finalRoads3D)
        {
            var minCx = (int)MathF.Floor((MathF.Min(seg.A.X, seg.B.X) - roadBlendR) / cell);
            var maxCx = (int)MathF.Floor((MathF.Max(seg.A.X, seg.B.X) + roadBlendR) / cell);
            var minCz = (int)MathF.Floor((MathF.Min(seg.A.Z, seg.B.Z) - roadBlendR) / cell);
            var maxCz = (int)MathF.Floor((MathF.Max(seg.A.Z, seg.B.Z) + roadBlendR) / cell);
            for (var cz = minCz; cz <= maxCz; cz++)
            {
                for (var cx = minCx; cx <= maxCx; cx++)
                {
                    if (!roadGrid.TryGetValue((cx, cz), out var list))
                    {
                        list = [];
                        roadGrid[(cx, cz)] = list;
                    }
                    list.Add(seg);
                }
            }
        }

        static float SmoothStep(float edge0, float edge1, float x)
        {
            var t = Math.Clamp((x - edge0) / MathF.Max(1e-4f, edge1 - edge0), 0f, 1f);
            return t * t * (3f - 2f * t);
        }

        float ConformHeightToRoadsAndPrefabs(Vector2 worldPt, float rawElevY)
        {
            // Support concrete yard pads & junctions tightly at SurfaceY - 0.32m,
            // and conform terrain around roads using inverse-distance-squared weighted road elevation
            // at roadY - 0.24m so hillside roads stay firmly grounded instead of floating over distant valleys!
            float? padTargetY = null;
            var bestPadEdgeDist = float.MaxValue;
            float? insideYardTargetY = null;
            foreach (var pad in finalPrefabPads)
            {
                var d = Vector2.Distance(worldPt, pad.Center);
                var edgeDist = d - pad.Radius;
                if (edgeDist >= padBlendR) continue;
                var targetY = pad.SurfaceY - 0.32f;
                if (pad.IsYard && edgeDist <= 10f)
                {
                    insideYardTargetY = insideYardTargetY.HasValue
                        ? MathF.Min(insideYardTargetY.Value, targetY)
                        : targetY;
                }
                var candY = edgeDist <= padFlatR
                    ? targetY
                    : targetY * (1f - SmoothStep(padFlatR, padBlendR, edgeDist)) + rawElevY * SmoothStep(padFlatR, padBlendR, edgeDist);
                if (edgeDist < bestPadEdgeDist)
                {
                    bestPadEdgeDist = edgeDist;
                    padTargetY = candY;
                }
            }

            var nearestRoadDist = float.MaxValue;
            var roadWeightSum = 0f;
            var roadYWeightedSum = 0f;
            var gcx = (int)MathF.Floor(worldPt.X / cell);
            var gcz = (int)MathF.Floor(worldPt.Y / cell);
            if (roadGrid.TryGetValue((gcx, gcz), out var segs))
            {
                var roadBlendSq = roadBlendR * roadBlendR;
                foreach (var (a, b) in segs)
                {
                    var a2 = new Vector2(a.X, a.Z);
                    var b2 = new Vector2(b.X, b.Z);
                    var ab = b2 - a2;
                    var lenSq = ab.LengthSquared();
                    var t = lenSq > 1e-4f ? Math.Clamp(Vector2.Dot(worldPt - a2, ab) / lenSq, 0f, 1f) : 0f;
                    var proj = a2 + ab * t;
                    var d2 = Vector2.DistanceSquared(worldPt, proj);
                    if (d2 >= roadBlendSq) continue;
                    var d = MathF.Sqrt(d2);
                    if (d < nearestRoadDist) nearestRoadDist = d;
                    var targetY = (a.Y + (b.Y - a.Y) * t) - 0.24f;
                    var w = 1f / (d2 + 16f);
                    roadWeightSum += w;
                    roadYWeightedSum += targetY * w;
                }
            }

            // Inside a yard's concrete footprint away from any crossing street, keep earth tightly beneath the slab
            if (insideYardTargetY.HasValue && nearestRoadDist > 22f)
            {
                return insideYardTargetY.Value;
            }

            float? roadBlendedY = null;
            if (roadWeightSum > 0f && nearestRoadDist < roadBlendR)
            {
                var avgRoadTargetY = roadYWeightedSum / roadWeightSum;
                roadBlendedY = nearestRoadDist <= roadFlatR
                    ? avgRoadTargetY
                    : avgRoadTargetY * (1f - SmoothStep(roadFlatR, roadBlendR, nearestRoadDist))
                      + rawElevY * SmoothStep(roadFlatR, roadBlendR, nearestRoadDist);
            }

            if (padTargetY.HasValue && roadBlendedY.HasValue)
            {
                return bestPadEdgeDist <= nearestRoadDist ? padTargetY.Value : roadBlendedY.Value;
            }
            return roadBlendedY ?? padTargetY ?? rawElevY;
        }

        static float Bernstein3(int idx, float t)
        {
            var u = 1f - t;
            return idx switch
            {
                0 => u * u * u,
                1 => 3f * t * u * u,
                2 => 3f * t * t * u,
                _ => t * t * t,
            };
        }

        static float EvalBezierPatchY(Vector3[,] cps, float u, float v)
        {
            var sum = 0f;
            for (var r = 0; r < 4; r++)
            {
                var bv = Bernstein3(r, v);
                for (var c = 0; c < 4; c++)
                    sum += cps[r, c].Y * bv * Bernstein3(c, u);
            }
            return sum;
        }

        // Build a SINGLE shared (gridN*3+1)x(gridN*3+1) control-point height grid so bicubic clearance relaxation
        // keeps shared patch edges 100% identical across adjacent BezierPatches (zero terrain seams!)
        var cpDim = gridN * 3 + 1;
        var sharedY = new float[cpDim, cpDim];
        var cpStep = patchSize / 3f;
        for (var rz = 0; rz < cpDim; rz++)
        {
            var lz = rz * cpStep;
            for (var cx = 0; cx < cpDim; cx++)
            {
                var lx = cx * cpStep;
                var rawY = elev.Sample(lx, lz, 4000f);
                sharedY[rz, cx] = ConformHeightToRoadsAndPrefabs(new Vector2(offX + lx, offZ + lz), rawY);
            }
        }

        var patchHasRoad = new bool[gridN, gridN];
        // Dual pull-up + push-down bicubic surface conformance over every surface road crossing each patch!
        // Passes 0..2 pull sunken valleys UP under ridge/hillside roads (eliminating 3-10m floating mountain roads!)
        // AND push terrain DOWN where it pokes above asphalt; Pass 3 is push-down ONLY so ZERO terrain ever clips asphalt!
        var cpsTmp = new Vector3[4, 4];
        for (var pass = 0; pass < 4; pass++)
        {
            var allowPullUp = pass < 3;
            var anyAdjusted = false;
            for (var gz = 0; gz < gridN; gz++)
            {
                var worldMinZ = offZ + gz * patchSize;
                var worldMaxZ = worldMinZ + patchSize;
                var minCellZ = (int)MathF.Floor(worldMinZ / cell);
                var maxCellZ = (int)MathF.Floor(worldMaxZ / cell);
                for (var gx = 0; gx < gridN; gx++)
                {
                    var worldMinX = offX + gx * patchSize;
                    var worldMaxX = worldMinX + patchSize;
                    var minCellX = (int)MathF.Floor(worldMinX / cell);
                    var maxCellX = (int)MathF.Floor(worldMaxX / cell);
                    var patchRoads = new List<(Vector3 A, Vector3 B)>();
                    var seenPatchSegs = new HashSet<(float, float, float, float)>();
                    for (var cz = minCellZ; cz <= maxCellZ; cz++)
                    {
                        for (var cx = minCellX; cx <= maxCellX; cx++)
                        {
                            if (!roadGrid.TryGetValue((cx, cz), out var segs)) continue;
                            foreach (var seg in segs)
                            {
                                var sMinX = MathF.Min(seg.A.X, seg.B.X) - 12f;
                                var sMaxX = MathF.Max(seg.A.X, seg.B.X) + 12f;
                                var sMinZ = MathF.Min(seg.A.Z, seg.B.Z) - 12f;
                                var sMaxZ = MathF.Max(seg.A.Z, seg.B.Z) + 12f;
                                if (sMaxX < worldMinX || sMinX > worldMaxX || sMaxZ < worldMinZ || sMinZ > worldMaxZ) continue;
                                if (seenPatchSegs.Add((seg.A.X, seg.A.Z, seg.B.X, seg.B.Z)))
                                    patchRoads.Add(seg);
                            }
                        }
                    }
                    if (patchRoads.Count == 0) continue;
                    patchHasRoad[gz, gx] = true;

                    var r0 = gz * 3;
                    var c0 = gx * 3;
                    for (var r = 0; r < 4; r++)
                        for (var c = 0; c < 4; c++)
                            cpsTmp[r, c] = new Vector3(0f, sharedY[r0 + r, c0 + c], 0f);

                    foreach (var (a, b) in patchRoads)
                    {
                        var segDir2 = new Vector2(b.X - a.X, b.Z - a.Z);
                        var segLen2 = segDir2.Length();
                        var perp = segLen2 > 1e-3f ? new Vector2(-segDir2.Y / segLen2, segDir2.X / segLen2) : new Vector2(1f, 0f);
                        // Sample centerline AND +/-4.5m carriageway edges on final push-down so grass NEVER pokes onto asphalt
                        // without over-depressing steep mountainside slopes outside the road shoulder!
                        ReadOnlySpan<float> lateralOffsets = allowPullUp ? [0f] : [0f, -4.5f, 4.5f];
                        for (var si = 0; si <= 4; si++)
                        {
                            var st = si * 0.25f;
                            var cxBase = a.X + (b.X - a.X) * st;
                            var sy = a.Y + (b.Y - a.Y) * st;
                            var czBase = a.Z + (b.Z - a.Z) * st;
                            foreach (var latOff in lateralOffsets)
                            {
                                var sx = cxBase + perp.X * latOff;
                                var sz = czBase + perp.Y * latOff;
                                if (sx < worldMinX || sx > worldMaxX || sz < worldMinZ || sz > worldMaxZ) continue;
                                var u = Math.Clamp((sx - worldMinX) / patchSize, 0f, 1f);
                                var v = Math.Clamp((sz - worldMinZ) / patchSize, 0f, 1f);
                                var evalY = EvalBezierPatchY(cpsTmp, u, v);
                                var highLimitY = sy - 0.26f;
                                var lowLimitY = sy - 0.60f;
                                float deltaY;
                                if (evalY > highLimitY)
                                {
                                    deltaY = highLimitY - evalY; // negative: push terrain down below asphalt & curbs
                                }
                                else if (allowPullUp && latOff == 0f && evalY < lowLimitY)
                                {
                                    deltaY = (sy - 0.30f) - evalY; // positive: pull sunken valley up under hillside road!
                                }
                                else
                                {
                                    continue;
                                }

                                var wSqSum = 0f;
                                for (var r = 0; r < 4; r++)
                                {
                                    var bv = Bernstein3(r, v);
                                    for (var c = 0; c < 4; c++)
                                    {
                                        var w = bv * Bernstein3(c, u);
                                        wSqSum += w * w;
                                    }
                                }
                                if (wSqSum < 1e-6f) continue;
                                for (var r = 0; r < 4; r++)
                                {
                                    var bv = Bernstein3(r, v);
                                    for (var c = 0; c < 4; c++)
                                    {
                                        var w = bv * Bernstein3(c, u);
                                        if (w > 1e-4f)
                                        {
                                            var ny = sharedY[r0 + r, c0 + c] + deltaY * (w / wSqSum);
                                            sharedY[r0 + r, c0 + c] = ny;
                                            cpsTmp[r, c] = new Vector3(0f, ny, 0f);
                                        }
                                    }
                                }
                                anyAdjusted = true;
                            }
                        }
                    }
                }
            }
            // Always execute the final pass (pass == 3, allowPullUp == false) which samples +/-4.5m carriageway edges!
            if (!anyAdjusted && pass >= 3) break;
        }

        var created = new List<(BezierPatch Patch, float MinX, float MaxX, float MinZ, float MaxZ)>(gridN * gridN);
        for (var gz = 0; gz < gridN; gz++)
        {
            for (var gx = 0; gx < gridN; gx++)
            {
                var localMinX = gx * patchSize;
                var localMinZ = gz * patchSize;
                var pcx = offX + localMinX + patchSize * 0.5f;
                var pcz = offZ + localMinZ + patchSize * 0.5f;
                var r0 = gz * 3;
                var c0 = gx * 3;

                var cps = new Vector3[4, 4];
                var minY = float.MaxValue;
                var maxY = float.MinValue;
                for (var r = 0; r < 4; r++)
                {
                    var lz = localMinZ + (r / 3f) * patchSize;
                    var dz = lz - (localMinZ + patchSize * 0.5f);
                    for (var c = 0; c < 4; c++)
                    {
                        var lx = localMinX + (c / 3f) * patchSize;
                        var dx = lx - (localMinX + patchSize * 0.5f);
                        var y = sharedY[r0 + r, c0 + c];
                        minY = Math.Min(minY, y);
                        maxY = Math.Max(maxY, y);
                        cps[r, c] = new Vector3(dx, y, dz);
                    }
                }

                var patch = BezierPatch.Add(map, new Vector3(pcx, 0f, pcz), cps);
                // TruckLib defaults BezierPatch.ViewDistance to 400m (causing empty void floor beyond 400m!).
                // Set max ETS2 Far view distance (1500m) + TerrainShadows so the distant landscape renders solidly!
                patch.ViewDistance = 1500;
                patch.TerrainShadows = true;
                count++;
                created.Add((patch, offX + localMinX, offX + localMinX + patchSize, offZ + localMinZ, offZ + localMinZ + patchSize));
                var patchCenter = new Vector2(pcx, pcz);
                var overlapsPrefabPad = finalPrefabPads.Any(p =>
                    Vector2.Distance(patchCenter, p.Center) <= p.Radius + patchSize * 0.85f);
                if (overlapsPrefabPad)
                {
                    // Prevent 3D detail-vegetation grass stalks/wildflowers from poking through concrete yards.
                    patch.DetailVegetation = false;
                }
                var hasBuildings = buildingCenters2D.Any(b =>
                    b.X >= offX + localMinX && b.X <= offX + localMinX + patchSize &&
                    b.Y >= offZ + localMinZ && b.Y <= offZ + localMinZ + patchSize);

                var slopeSpan = maxY - minY;
                var lcCode = landcover?.Sample(localMinX + patchSize * 0.5f, localMinZ + patchSize * 0.5f, 4000f) ?? 1;
                // Multi-biome terrain painting: arid desert sand, high alpine snow/steep cliffs (>72m),
                // or lush Alpine/European green meadows & lawns (keep urban blocks lush turf rather than huge grey slabs!).
                var biomeMat = (maxY > 480f && slopeSpan > 35f && !string.IsNullOrWhiteSpace(snowMat)) ? snowMat
                    : slopeSpan > 72f || lcCode == 6 ? rockMat
                    : isAridBiome ? (hasBuildings || lcCode == 4 ? (urbanMat ?? desertMat) : (desertMat ?? rockMat))
                    : lcCode == 4 ? (meadowMat ?? grassMat)
                    : lcCode == 3 || (slopeSpan < 8f && minY < 40f) ? (meadowMat ?? farmlandMat)
                    : ((gx + gz) % 2 == 0 ? grassMat : meadowMat);

                if (!string.IsNullOrWhiteSpace(biomeMat) && patch.QuadData.BrushMaterials.Count > 0)
                {
                    patch.QuadData.BrushMaterials[0] = new Material(biomeMat);
                }

                if (!isAridBiome && !string.IsNullOrWhiteSpace(forestVeg) && !overlapsPrefabPad && !patchHasRoad[gz, gx])
                {
                    if (!hasBuildings && slopeSpan is >= 8f and <= 85f)
                    {
                        patch.Vegetation[0].Name = new Token(forestVeg);
                        patch.Vegetation[0].Density = slopeSpan >= 18f ? (byte)65 : (byte)42;
                        patch.LowPolyVegetation = true;
                    }
                    else if (!hasBuildings && slopeSpan < 8f && lcCode is 1 or 2)
                    {
                        // Light distant grove / hedge trees on flat open countryside so horizons never look flat & barren
                        patch.Vegetation[0].Name = new Token(forestVeg);
                        patch.Vegetation[0].Density = lcCode == 2 ? (byte)55 : (byte)22;
                        patch.LowPolyVegetation = true;
                    }
                }
            }
        }
        float SampleExactBezierSurfaceY(float localX, float localZ)
        {
            var cx = Math.Clamp(localX, 0f, 3999.9f);
            var cz = Math.Clamp(localZ, 0f, 3999.9f);
            var gx = Math.Clamp((int)MathF.Floor(cx / patchSize), 0, gridN - 1);
            var gz = Math.Clamp((int)MathF.Floor(cz / patchSize), 0, gridN - 1);
            var u = Math.Clamp((cx - gx * patchSize) / patchSize, 0f, 1f);
            var v = Math.Clamp((cz - gz * patchSize) / patchSize, 0f, 1f);
            var r0 = gz * 3;
            var c0 = gx * 3;
            var sum = 0f;
            for (var r = 0; r < 4; r++)
            {
                var bv = Bernstein3(r, v);
                for (var c = 0; c < 4; c++)
                    sum += sharedY[r0 + r, c0 + c] * bv * Bernstein3(c, u);
            }
            return sum;
        }
        return (count, SampleExactBezierSurfaceY, created);
    }

    /// <summary>
    /// Builds a seamless 1500m-wide low-tessellation horizon terrain collar surrounding all exported tiles
    /// so players looking toward the horizon NEVER see empty sky floor past the tile edges, while keeping
    /// draw calls negligible (~24 ultra-low-poly patches with ViewDistance=1500 and LowPolyVegetation).
    /// </summary>
    private static int BuildHorizonSkirtPatches(
        Map map,
        List<TileContext> tileContexts,
        AssetCatalogInfo assets,
        ProceduralBuildingGenerator.CustomAssetRegistry registry,
        string? skirtMat,
        string? forestVeg,
        bool isAridBiome,
        double originLat,
        double originLon,
        HashSet<string> outUniqueModels)
    {
        var elevTiles = tileContexts.Where(tc => tc.Tile.Elevation is not null).ToList();
        if (elevTiles.Count == 0) return 0;

        var minX = elevTiles.Min(t => t.OffX);
        var maxX = elevTiles.Max(t => t.OffX + 4000f);
        var minZ = elevTiles.Min(t => t.OffZ);
        var maxZ = elevTiles.Max(t => t.OffZ + 4000f);

        float SampleNearestEdgeY(float wx, float wz)
        {
            var bestD2 = float.MaxValue;
            var bestY = 0f;
            foreach (var tc in elevTiles)
            {
                var cx = Math.Clamp(wx, tc.OffX, tc.OffX + 4000f);
                var cz = Math.Clamp(wz, tc.OffZ, tc.OffZ + 4000f);
                var d2 = (wx - cx) * (wx - cx) + (wz - cz) * (wz - cz);
                if (d2 < bestD2)
                {
                    bestD2 = d2;
                    bestY = tc.Tile.Elevation!.Sample(cx - tc.OffX, cz - tc.OffZ, 4000f);
                }
            }
            return bestY;
        }

        const float skirtW = 1500f;
        const float step = 1000f;
        var count = 0;

        void AddSkirtBand(float x0, float x1, float z0, float z1)
        {
            var nx = Math.Max(1, (int)MathF.Ceiling((x1 - x0) / step));
            var nz = Math.Max(1, (int)MathF.Ceiling((z1 - z0) / step));
            var sx = (x1 - x0) / nx;
            var sz = (z1 - z0) / nz;
            for (var iz = 0; iz < nz; iz++)
            {
                for (var ix = 0; ix < nx; ix++)
                {
                    var bx0 = x0 + ix * sx;
                    var bz0 = z0 + iz * sz;
                    var pcx = bx0 + sx * 0.5f;
                    var pcz = bz0 + sz * 0.5f;
                    var cps = new Vector3[4, 4];
                    for (var r = 0; r < 4; r++)
                    {
                        var wz = bz0 + (r / 3f) * sz;
                        for (var c = 0; c < 4; c++)
                        {
                            var wx = bx0 + (c / 3f) * sx;
                            // Slight -0.4m lip drop at outer edge avoids any z-fighting along tile seams
                            var edgeY = SampleNearestEdgeY(wx, wz) - 0.35f;
                            cps[r, c] = new Vector3(wx - pcx, edgeY, wz - pcz);
                        }
                    }
                    var p = BezierPatch.Add(map, new Vector3(pcx, 0f, pcz), cps);
                    p.ViewDistance = 1500;
                    p.Tesselation = new Tesselation(2, 2);
                    p.Collision = false;
                    p.DetailVegetation = false;
                    p.LowPolyVegetation = true;
                    if (!string.IsNullOrWhiteSpace(skirtMat) && p.QuadData.BrushMaterials.Count > 0)
                    {
                        p.QuadData.BrushMaterials[0] = new Material(skirtMat);
                    }
                    // Keep giant 1000m horizon skirt quads strictly vegetation-free so ETS2's 12,288/quad
                    // vegetation position pool can NEVER overflow!
                    p.Vegetation[0].Name = default;
                    p.Vegetation[0].Density = 0;
                    count++;
                }
            }
        }

        // West, East, North, South + 4 corners forming a complete seamless 360-degree horizon floor
        AddSkirtBand(minX - skirtW, minX, minZ - skirtW, maxZ + skirtW);
        AddSkirtBand(maxX, maxX + skirtW, minZ - skirtW, maxZ + skirtW);
        AddSkirtBand(minX, maxX, minZ - skirtW, minZ);
        AddSkirtBand(minX, maxX, maxZ, maxZ + skirtW);

        // v0.10.0 Natural Horizon Framing: place dramatic base-verified Alpine mountain ridges around
        // high-relief regions OR lush regional perimeter tree silhouettes outside city tile edges!
        var maxRelief = elevTiles.Max(tc =>
        {
            var e = tc.Tile.Elevation!;
            return e.Elevations.Length > 0 ? (e.Elevations.Max() - e.Elevations.Min()) : 0f;
        });
        if (maxRelief >= 65f && assets.AlpineMountainModels is { Count: > 0 })
        {
            var mPool = assets.AlpineMountainModels;
            var ringPts = new List<(float X, float Z, float Yaw)>();
            for (var x = minX + 400f; x <= maxX - 400f; x += 900f)
            {
                ringPts.Add((x, minZ - 420f, 0f));
                ringPts.Add((x, maxZ + 420f, MathF.PI));
            }
            for (var z = minZ + 400f; z <= maxZ - 400f; z += 900f)
            {
                ringPts.Add((minX - 420f, z, MathF.PI * 0.5f));
                ringPts.Add((maxX + 420f, z, -MathF.PI * 0.5f));
            }
            var mIdx = 0;
            foreach (var (mx, mz, myaw) in ringPts)
            {
                var mAsset = mPool[mIdx++ % mPool.Count];
                var ey = SampleNearestEdgeY(mx, mz) - 4.0f;
                var mItem = TruckLib.ScsMap.Model.Add(map, new Vector3(mx, ey, mz), new Token(mAsset.Token), mAsset.Variant, mAsset.Look);
                mItem.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, myaw);
                mItem.Collision = false;
                mItem.ViewDistance = 1500;
                outUniqueModels.Add(mAsset.Token);
            }
        }
        else if (!isAridBiome && assets.VerifiedBaseTreePmds is { Count: > 0 })
        {
            var grp = Math.Abs(originLat) <= 26.5 ? "palm_tropical" : "park_deciduous";
            if (!assets.VerifiedBaseTreePmds.TryGetValue(grp, out var trees) && !assets.VerifiedBaseTreePmds.TryGetValue("park_deciduous", out trees))
                trees = null;
            if (trees is { Count: > 0 })
            {
                var tree = trees[0];
                var tok = registry.RegisterExternalBaseModel("wft", tree.PmdPath);
                if (!string.IsNullOrWhiteSpace(tok))
                {
                    var idx = 0;
                    for (var x = minX + 180f; x <= maxX - 180f; x += 260f)
                    {
                        foreach (var z in new[] { minZ - 140f, maxZ + 140f })
                        {
                            var ey = SampleNearestEdgeY(x, z) - 0.5f;
                            var tm = TruckLib.ScsMap.Model.Add(map, new Vector3(x, ey, z), new Token(tok), tree.Variant, tree.Look);
                            tm.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, (idx++ * 47 % 360) * (MathF.PI / 180f));
                            tm.Collision = false;
                            tm.ViewDistance = 1500;
                        }
                    }
                    for (var z = minZ + 180f; z <= maxZ - 180f; z += 260f)
                    {
                        foreach (var x in new[] { minX - 140f, maxX + 140f })
                        {
                            var ey = SampleNearestEdgeY(x, z) - 0.5f;
                            var tm = TruckLib.ScsMap.Model.Add(map, new Vector3(x, ey, z), new Token(tok), tree.Variant, tree.Look);
                            tm.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, (idx++ * 47 % 360) * (MathF.PI / 180f));
                            tm.Collision = false;
                            tm.ViewDistance = 1500;
                        }
                    }
                    outUniqueModels.Add(tok);
                }
            }
        }
        return count;
    }

    private static bool IsPointInPolygon(Vector2 pt, List<double[]> poly)
    {
        var inside = false;
        for (int i = 0, j = poly.Count - 1; i < poly.Count; j = i++)
        {
            var xi = (float)poly[i][0];
            var yi = (float)poly[i][1];
            var xj = (float)poly[j][0];
            var yj = (float)poly[j][1];
            var intersect = ((yi > pt.Y) != (yj > pt.Y))
                && (pt.X < (xj - xi) * (pt.Y - yi) / ((yj - yi) + 1e-9f) + xi);
            if (intersect) inside = !inside;
        }
        return inside;
    }

    /// <summary>
    /// Normalizes high-altitude plateaus (e.g. Denver, Bogota, Mexico City, NYC DEM offset) and extreme alpine
    /// relief (e.g. Gotthard Alps 1425m) into ETS2's safe vertical coordinate window [12m, 612m] AND sanitizes
    /// any non-finite (NaN / Infinity) elevation samples so ETS2 NEVER triggers "&lt;ERROR&gt; suspicious Y pos!"
    /// or corrupts KDOP/TruckLib geometry. Flat finite lowland maps pass through unchanged (1:1 exact elevation).
    /// </summary>
    private static IrDataset NormalizeElevationsForEngine(IrDataset ir)
    {
        var minY = double.PositiveInfinity;
        var maxY = double.NegativeInfinity;
        var hasNonFinite = false;

        void Observe(double v)
        {
            if (!double.IsFinite(v))
            {
                hasNonFinite = true;
                return;
            }
            if (v < minY) minY = v;
            if (v > maxY) maxY = v;
        }

        foreach (var t in ir.Tiles)
        {
            if (t.Elevation is { Elevations.Length: > 0 })
            {
                foreach (var e in t.Elevation.Elevations) Observe(e);
            }
            foreach (var r in t.Roads)
            {
                foreach (var p in r.PointsXyz)
                {
                    if (p.Length >= 2) Observe(p[1]);
                }
            }
            foreach (var b in t.Buildings) Observe(b.GroundY);
            foreach (var p in t.Props) Observe(p.Y);
            if (t.Junctions is not null)
            {
                foreach (var j in t.Junctions) Observe(j.Y);
            }
            if (t.Rails is not null)
            {
                foreach (var rl in t.Rails)
                {
                    foreach (var p in rl.PointsXyz)
                    {
                        if (p.Length >= 2) Observe(p[1]);
                    }
                }
            }
        }

        var hasAnyFinite = double.IsFinite(minY) && double.IsFinite(maxY) && minY <= maxY;
        const double targetBaseY = 12.0;
        const double maxSafeY = 612.0;
        var needsShift = hasAnyFinite && (minY > 30.0 || minY < -25.0 || maxY > maxSafeY);
        if (!needsShift && !hasNonFinite) return ir;

        var fallbackRaw = hasAnyFinite ? minY : 0.0;
        var relief = hasAnyFinite ? Math.Max(1.0, maxY - minY) : 1.0;
        var maxAllowedRelief = maxSafeY - targetBaseY;
        var yScale = (needsShift && double.IsFinite(relief) && relief > maxAllowedRelief)
            ? (maxAllowedRelief / relief)
            : 1.0;

        double MapYd(double raw)
        {
            var finiteRaw = double.IsFinite(raw) ? raw : fallbackRaw;
            var mapped = needsShift ? (targetBaseY + (finiteRaw - minY) * yScale) : finiteRaw;
            if (!double.IsFinite(mapped)) mapped = targetBaseY;
            return Math.Clamp(mapped, -50.0, 650.0);
        }

        float MapY(float raw) => (float)MapYd(raw);

        var newTiles = new List<TileVectorsDto>(ir.Tiles.Count);
        foreach (var t in ir.Tiles)
        {
            ElevationGridDto? newElev = null;
            if (t.Elevation is not null)
            {
                var arr = new float[t.Elevation.Elevations.Length];
                for (var i = 0; i < arr.Length; i++)
                    arr[i] = MapY(t.Elevation.Elevations[i]);
                newElev = new ElevationGridDto(t.Elevation.Width, t.Elevation.Height, arr);
            }

            var newRoads = t.Roads.Select(r => r with
            {
                PointsXyz = r.PointsXyz.Select(p => p.Length >= 3 ? new[] { p[0], MapYd(p[1]), p[2] } : p).ToList()
            }).ToList();

            var newBuildings = t.Buildings.Select(b => b with { GroundY = MapY(b.GroundY) }).ToList();
            var newProps = t.Props.Select(p => p with { Y = MapYd(p.Y) }).ToList();
            var newJunctions = t.Junctions?.Select(j => j with { Y = MapYd(j.Y) }).ToList();
            var newRails = t.Rails?.Select(rl => rl with
            {
                PointsXyz = rl.PointsXyz.Select(p => p.Length >= 3 ? new[] { p[0], MapYd(p[1]), p[2] } : p).ToList()
            }).ToList();

            newTiles.Add(t with
            {
                Elevation = newElev,
                Roads = newRoads,
                Buildings = newBuildings,
                Props = newProps,
                Junctions = newJunctions,
                Rails = newRails,
            });
        }

        return ir with { Tiles = newTiles };
    }

    private static void BuildQuantizedMapWaterFeatures(
        Map map,
        List<TileContext> tileContexts,
        List<RoadSeg2D> globalFinalRoads2D,
        string? waterMat)
    {
        var pendingBodies = new List<(float BodyMedianY, List<(Vector2 WorldCenter, float CellW, float CellH)> Cells, List<Vector3>? AreaPts)>();
        var pendingLineAreas = new List<List<Vector3>>();

        foreach (var ctx in tileContexts)
        {
            var tile = ctx.Tile;
            if (tile.Water is null || tile.Water.Count == 0) continue;
            var elev = tile.Elevation;
            var offX = ctx.OffX;
            var offZ = ctx.OffZ;
            var roadSegments2D = globalFinalRoads2D.Count > 0 ? globalFinalRoads2D : ctx.RoadSegments2D;
            var placedAreas = 0;
            var placedTilePatches = 0;

            foreach (var w in tile.Water)
            {
                if (placedAreas >= 40) break;
                if (w.IsPolygon && w.PointsXy.Count >= 3)
                {
                    var minX = (float)w.PointsXy.Min(p => p[0]);
                    var maxX = (float)w.PointsXy.Max(p => p[0]);
                    var minZ = (float)w.PointsXy.Min(p => p[1]);
                    var maxZ = (float)w.PointsXy.Max(p => p[1]);
                    var width = maxX - minX;
                    var height = maxZ - minZ;
                    if (width * height < 400f) continue;

                    var wy = (elev?.Sample((minX + maxX) * 0.5f, (minZ + maxZ) * 0.5f, 4000f) ?? 0f) - 0.3f;
                    var bodyCells = new List<(Vector2 WorldCenter, float CellW, float CellH)>();
                    var bodyCellYs = new List<float>();

                    if (!string.IsNullOrWhiteSpace(waterMat) && placedTilePatches < 80)
                    {
                        var nx = Math.Clamp((int)MathF.Ceiling(width / 120f), 1, 6);
                        var nz = Math.Clamp((int)MathF.Ceiling(height / 120f), 1, 6);
                        var cellW = width / nx;
                        var cellH = height / nz;

                        for (var iz = 0; iz < nz && placedTilePatches < 80; iz++)
                        {
                            for (var ix = 0; ix < nx && placedTilePatches < 80; ix++)
                            {
                                var lx = minX + (ix + 0.5f) * cellW;
                                var lz = minZ + (iz + 0.5f) * cellH;
                                if (!IsPointInPolygon(new Vector2(lx, lz), w.PointsXy)) continue;

                                var worldCenter = new Vector2(offX + lx, offZ + lz);
                                if (IsNearAnyRoad(worldCenter, roadSegments2D, 10f)) continue;
                                if (ctx.BuildingCenters2D.Any(b => Vector2.DistanceSquared(b, worldCenter) < 10f * 10f)) continue;

                                var subY = (elev?.Sample(lx, lz, 4000f) ?? wy) - 0.3f;
                                bodyCells.Add((worldCenter, Math.Clamp(cellW, 12f, 200f), Math.Clamp(cellH, 12f, 200f)));
                                bodyCellYs.Add(subY);
                                placedTilePatches++;
                            }
                        }
                    }

                    bodyCellYs.Sort();
                    var bodyMedianY = bodyCellYs.Count > 0 ? bodyCellYs[bodyCellYs.Count / 2] : wy;

                    var step = Math.Max(1, w.PointsXy.Count / 32);
                    var areaPts = w.PointsXy
                        .Where((_, idx) => idx % step == 0)
                        .Take(32)
                        .Select(p => new Vector3((float)p[0] + offX, bodyMedianY, (float)p[1] + offZ))
                        .ToList();
                    pendingBodies.Add((bodyMedianY, bodyCells, areaPts.Count >= 3 ? areaPts : null));
                    placedAreas++;
                }
                else if (!w.IsPolygon && w.PointsXy.Count >= 2)
                {
                    var hw = Math.Clamp(w.WidthM * 0.5f, 4f, 40f);
                    for (var i = 0; i < w.PointsXy.Count - 1 && placedAreas < 40; i++)
                    {
                        var a = new Vector2((float)w.PointsXy[i][0], (float)w.PointsXy[i][1]);
                        var b = new Vector2((float)w.PointsXy[i + 1][0], (float)w.PointsXy[i + 1][1]);
                        var dir = b - a;
                        var len = dir.Length();
                        if (len < 15f) continue;
                        var nrm = new Vector2(-dir.Y, dir.X) / len * hw;
                        var mid = (a + b) * 0.5f;
                        var wy = (elev?.Sample(mid.X, mid.Y, 4000f) ?? 0f) - 0.3f;
                        var quad = new List<Vector3>
                        {
                            new(a.X + nrm.X + offX, wy, a.Y + nrm.Y + offZ),
                            new(a.X - nrm.X + offX, wy, a.Y - nrm.Y + offZ),
                            new(b.X - nrm.X + offX, wy, b.Y - nrm.Y + offZ),
                            new(b.X + nrm.X + offX, wy, b.Y + nrm.Y + offZ),
                        };
                        pendingLineAreas.Add(quad);
                        placedAreas++;
                    }
                }
            }
        }

        // Quantize ALL reflective water bodies across the entire map into at most 4 flat planes!
        // Each water body gets ONE consistent plane (no stepped cells inside a single lake), AND any small
        // mountain pond whose elevation is > 12m from all 4 global planes suppresses its reflective BezierPatch
        // (keeping its flat MapArea at true elevation) so lakes NEVER float or sink tens of meters!
        const float maxWaterSnapDisplacementM = 12f;
        var patchBodies = pendingBodies.Where(b => b.Cells.Count > 0).ToList();
        var planes = new List<float>(4);
        if (patchBodies.Count > 0 && !string.IsNullOrWhiteSpace(waterMat))
        {
            // Weight candidate planes by cell count so major rivers/lakes anchor the 4 reflection planes
            var weightedYs = new List<float>();
            foreach (var body in patchBodies)
            {
                for (var c = 0; c < body.Cells.Count; c++)
                    weightedYs.Add(body.BodyMedianY);
            }
            weightedYs.Sort();
            var span = weightedYs[^1] - weightedYs[0];
            if (span <= 8f)
            {
                planes.Add(MathF.Round(weightedYs[weightedYs.Count / 2] * 2f) * 0.5f);
            }
            else
            {
                for (var k = 0; k < 4; k++)
                {
                    var idx = Math.Clamp((int)((k + 0.5f) / 4f * weightedYs.Count), 0, weightedYs.Count - 1);
                    var q = MathF.Round(weightedYs[idx] * 2f) * 0.5f;
                    if (planes.All(p => MathF.Abs(p - q) >= 1.5f))
                        planes.Add(q);
                }
                if (planes.Count == 0)
                    planes.Add(MathF.Round(weightedYs[weightedYs.Count / 2] * 2f) * 0.5f);
            }
        }

        foreach (var body in pendingBodies)
        {
            float? assignedPlaneY = null;
            if (body.Cells.Count > 0 && planes.Count > 0 && !string.IsNullOrWhiteSpace(waterMat))
            {
                var bestPlane = planes[0];
                var bestD = MathF.Abs(body.BodyMedianY - bestPlane);
                for (var i = 1; i < planes.Count; i++)
                {
                    var d = MathF.Abs(body.BodyMedianY - planes[i]);
                    if (d < bestD) { bestD = d; bestPlane = planes[i]; }
                }
                if (bestD <= maxWaterSnapDisplacementM)
                {
                    assignedPlaneY = bestPlane;
                    foreach (var cell in body.Cells)
                    {
                        var patch = BezierPatch.Add(
                            map,
                            new Vector3(cell.WorldCenter.X, bestPlane, cell.WorldCenter.Y),
                            cell.CellW,
                            cell.CellH);
                        patch.ViewDistance = 1500;
                        patch.DetailVegetation = false;
                        if (patch.QuadData.BrushMaterials.Count > 0)
                        {
                            patch.QuadData.BrushMaterials[0] = new Material(waterMat);
                        }
                    }
                }
            }

            if (body.AreaPts is { Count: >= 3 })
            {
                var finalY = assignedPlaneY ?? body.BodyMedianY;
                var syncedPts = body.AreaPts.Select(p => new Vector3(p.X, finalY, p.Z)).ToList();
                var ma = MapArea.Add(map, syncedPts, MapAreaType.Visual);
                ma.Color = 0xFFCC7722;
            }
        }

        foreach (var pts in pendingLineAreas)
        {
            var ma = MapArea.Add(map, pts, MapAreaType.Visual);
            ma.Color = 0xFFCC7722;
        }
    }

    private static void BuildRailMapOverlays(Map map, List<RailDto> rails, float offX, float offZ)
    {
        var placed = 0;
        const float hw = 2.5f;
        foreach (var rail in rails)
        {
            if (placed >= 40 || rail.PointsXyz.Count < 2) break;
            for (var i = 0; i < rail.PointsXyz.Count - 1 && placed < 40; i++)
            {
                var a = new Vector2((float)rail.PointsXyz[i][0], (float)rail.PointsXyz[i][2]);
                var b = new Vector2((float)rail.PointsXyz[i + 1][0], (float)rail.PointsXyz[i + 1][2]);
                var dir = b - a;
                var len = dir.Length();
                if (len < 20f) continue;
                var nrm = new Vector2(-dir.Y, dir.X) / len * hw;
                var ya = (float)rail.PointsXyz[i][1] + 0.1f;
                var yb = (float)rail.PointsXyz[i + 1][1] + 0.1f;
                var quad = new List<Vector3>
                {
                    new(a.X + nrm.X + offX, ya, a.Y + nrm.Y + offZ),
                    new(a.X - nrm.X + offX, ya, a.Y - nrm.Y + offZ),
                    new(b.X - nrm.X + offX, yb, b.Y - nrm.Y + offZ),
                    new(b.X + nrm.X + offX, yb, b.Y + nrm.Y + offZ),
                };
                var ma = MapArea.Add(map, quad, MapAreaType.Visual);
                ma.Color = 0xFF555555;
                placed++;
            }
        }
    }

    public static GraphReachabilityReport VerifyStarterHubGraphReachability(
        Map map,
        HashSet<ulong>? osmRoadUids = null,
        HashSet<string>? lanedRoadLooks = null)
    {
        var slavePrefabUids = new HashSet<ulong>();
        var garageSeen = new HashSet<ulong>();
        var companySeen = new HashSet<ulong>();
        var fuelSeen = new HashSet<ulong>();
        var garages = new List<Prefab>();
        var companies = new List<Prefab>();
        var fuelStations = new List<Prefab>();
        var unassignedCompanies = 0;
        var unassignedGarages = 0;

        foreach (var item in map.MapItems.Values)
        {
            if (item is Garage g)
            {
                if (string.IsNullOrWhiteSpace(g.CityName.ToString()))
                    unassignedGarages++;
                if (g.Prefab is Prefab gp)
                {
                    slavePrefabUids.Add(gp.Uid);
                    if (garageSeen.Add(gp.Uid)) garages.Add(gp);
                }
            }
            else if (item is Company c)
            {
                if (string.IsNullOrWhiteSpace(c.CompanyName.ToString()) || string.IsNullOrWhiteSpace(c.CityName.ToString()))
                    unassignedCompanies++;
                if (c.Prefab is Prefab cp)
                {
                    slavePrefabUids.Add(cp.Uid);
                    if (companySeen.Add(cp.Uid)) companies.Add(cp);
                }
            }
            else if (item is FuelPump f && f.Prefab is Prefab fp)
            {
                slavePrefabUids.Add(fp.Uid);
                if (fuelSeen.Add(fp.Uid)) fuelStations.Add(fp);
            }
            else if (item is Service s && s.Prefab is Prefab sp)
            {
                slavePrefabUids.Add(sp.Uid);
                if (s.ServiceType == ServiceType.GasStation && fuelSeen.Add(sp.Uid))
                {
                    fuelStations.Add(sp);
                }
            }
        }

        var garConnected = garages.Count > 0;
        var garRoads = 0;
        var garPrefabs = 0;
        var garTraversed = false;
        var garVisitedPrefabs = new HashSet<ulong>();
        var minCompaniesPerGarage = garages.Count > 0 ? int.MaxValue : 0;

        foreach (var gp in garages)
        {
            var (conn, rds, pfs, trav, visited) = CheckPrefabReachesRoadGraph(
                gp, osmRoadUids, slavePrefabUids, lanedRoadLooks);
            garConnected &= conn;
            garRoads += rds;
            garPrefabs += pfs;
            garTraversed |= trav;
            foreach (var uid in visited) garVisitedPrefabs.Add(uid);
            var reachedByThisGarage = companies.Count(cp => visited.Contains(cp.Uid));
            if (reachedByThisGarage < minCompaniesPerGarage) minCompaniesPerGarage = reachedByThisGarage;
        }

        var connectedCompanies = 0;
        var companiesReachableFromGarage = 0;
        foreach (var cp in companies)
        {
            if (CheckPrefabReachesRoadGraph(cp, osmRoadUids, slavePrefabUids, lanedRoadLooks).Connected)
                connectedCompanies++;
            if (garVisitedPrefabs.Contains(cp.Uid))
                companiesReachableFromGarage++;
        }

        var connectedFuel = 0;
        foreach (var fp in fuelStations)
        {
            if (CheckPrefabReachesRoadGraph(fp, osmRoadUids, slavePrefabUids, lanedRoadLooks).Connected)
                connectedFuel++;
        }

        var hasPlayableDeliveryRoute = garConnected
            && minCompaniesPerGarage >= 2
            && companiesReachableFromGarage >= 2
            && unassignedCompanies == 0
            && unassignedGarages == 0;

        return new GraphReachabilityReport(
            garConnected,
            garRoads,
            garPrefabs,
            connectedCompanies,
            companies.Count,
            connectedFuel,
            fuelStations.Count,
            garTraversed,
            companiesReachableFromGarage,
            hasPlayableDeliveryRoute,
            unassignedCompanies,
            unassignedGarages);
    }

    private static (bool Connected, int ReachableRoads, int ReachablePrefabs, bool TraversedJunctionToExternalRoad, HashSet<ulong> VisitedPrefabs)
        CheckPrefabReachesRoadGraph(
            Prefab startPrefab,
            HashSet<ulong>? osmRoadUids,
            HashSet<ulong> slavePrefabUids,
            HashSet<string>? lanedRoadLooks = null)
    {
        var visitedItems = new HashSet<ulong> { startPrefab.Uid };
        var visitedRoads = new HashSet<ulong>();
        var visitedPrefabs = new HashSet<ulong> { startPrefab.Uid };
        var queue = new Queue<(MapItem Item, int JunctionDepth)>();
        queue.Enqueue((startPrefab, 0));

        var hitOsmRoad = false;
        var hitExternalNonStubRoad = false;
        var traversedJunctionToExternalRoad = false;

        while (queue.Count > 0)
        {
            var (cur, depth) = queue.Dequeue();
            if (cur is Prefab pf)
            {
                var nextDepth = pf.Uid == startPrefab.Uid ? depth : depth + 1;
                foreach (var node in pf.Nodes)
                {
                    EnqueueNeighbor(node.ForwardItem, nextDepth);
                    EnqueueNeighbor(node.BackwardItem, nextDepth);
                }
            }
            else if (cur is Road rd)
            {
                var lookStr = rd.RoadType.ToString();
                if (string.Equals(lookStr, "un11_sw", StringComparison.OrdinalIgnoreCase)
                    || (lanedRoadLooks is { Count: > 0 } && !lanedRoadLooks.Contains(lookStr)))
                {
                    continue;
                }

                visitedRoads.Add(rd.Uid);
                if (osmRoadUids is not null && osmRoadUids.Contains(rd.Uid))
                {
                    hitOsmRoad = true;
                    hitExternalNonStubRoad = true;
                    if (depth >= 1)
                        traversedJunctionToExternalRoad = true;
                }
                else if (osmRoadUids is null && !IsDeadEndHubStub(rd, slavePrefabUids))
                {
                    hitExternalNonStubRoad = true;
                    if (depth >= 1)
                        traversedJunctionToExternalRoad = true;
                }

                EnqueueNeighbor(rd.Node.ForwardItem, depth);
                EnqueueNeighbor(rd.Node.BackwardItem, depth);
                EnqueueNeighbor(rd.ForwardNode.ForwardItem, depth);
                EnqueueNeighbor(rd.ForwardNode.BackwardItem, depth);
            }
        }

        var connected = osmRoadUids is not null
            ? hitOsmRoad
            : hitExternalNonStubRoad;

        return (connected, visitedRoads.Count, visitedPrefabs.Count, traversedJunctionToExternalRoad, visitedPrefabs);

        void EnqueueNeighbor(IMapObject? obj, int nextDepth)
        {
            if (obj is not MapItem mi) return;
            if (mi is not Road && mi is not Prefab) return;
            if (!visitedItems.Add(mi.Uid)) return;
            if (mi is Prefab np) visitedPrefabs.Add(np.Uid);
            queue.Enqueue((mi, nextDepth));
        }
    }

    private static bool IsDeadEndHubStub(Road rd, HashSet<ulong> slavePrefabUids)
    {
        var aIsSlave = (rd.Node.ForwardItem is Prefab p1 && slavePrefabUids.Contains(p1.Uid))
            || (rd.Node.BackwardItem is Prefab p2 && slavePrefabUids.Contains(p2.Uid));
        var bIsSlave = (rd.ForwardNode.ForwardItem is Prefab p3 && slavePrefabUids.Contains(p3.Uid))
            || (rd.ForwardNode.BackwardItem is Prefab p4 && slavePrefabUids.Contains(p4.Uid));
        return aIsSlave || bIsSlave;
    }

    private static bool IsJunctionConnectedToOsmRoad(Prefab junction, HashSet<ulong> osmRoadUids)
    {
        var visited = new HashSet<ulong> { junction.Uid };
        var queue = new Queue<MapItem>();
        queue.Enqueue(junction);
        while (queue.Count > 0)
        {
            var cur = queue.Dequeue();
            if (cur is Road rd)
            {
                if (osmRoadUids.Contains(rd.Uid)) return true;
                Enqueue(rd.Node.ForwardItem);
                Enqueue(rd.Node.BackwardItem);
                Enqueue(rd.ForwardNode.ForwardItem);
                Enqueue(rd.ForwardNode.BackwardItem);
            }
            else if (cur is Prefab pf)
            {
                foreach (var n in pf.Nodes)
                {
                    Enqueue(n.ForwardItem);
                    Enqueue(n.BackwardItem);
                }
            }
        }
        return false;

        void Enqueue(IMapObject? obj)
        {
            if (obj is Road or Prefab && obj is MapItem mi && visited.Add(mi.Uid))
                queue.Enqueue(mi);
        }
    }

    private static (int InIdx, int OutIdx, List<ushort> SideNodes)? FindOppositeNodePair(PrefabDescriptor ppd)
    {
        if (ppd.Nodes.Count < 3) return null;
        for (var i = 0; i < ppd.Nodes.Count; i++)
        {
            var di = new Vector2(ppd.Nodes[i].Direction.X, ppd.Nodes[i].Direction.Z);
            if (di.LengthSquared() < 1e-4f) continue;
            di = Vector2.Normalize(di);
            for (var j = 0; j < ppd.Nodes.Count; j++)
            {
                if (j == i) continue;
                var dj = new Vector2(ppd.Nodes[j].Direction.X, ppd.Nodes[j].Direction.Z);
                if (dj.LengthSquared() < 1e-4f) continue;
                dj = Vector2.Normalize(dj);
                if (Vector2.Dot(di, dj) < -0.9f)
                {
                    // Prefer index 0 as InIdx when possible so it matches Origin == 0
                    var inIdx = j == 0 ? j : i;
                    var outIdx = j == 0 ? i : j;
                    var sides = new List<ushort>();
                    for (ushort k = 0; k < ppd.Nodes.Count; k++)
                    {
                        if (k != inIdx && k != outIdx) sides.Add(k);
                    }
                    if (sides.Count >= 1) return (inIdx, outIdx, sides);
                }
            }
        }
        return null;
    }

    private static List<ushort> GetFreeNonOriginNodes(PlacedJunction j, int? requiredLaneCount = null)
    {
        var free = new List<ushort>();
        for (ushort k = 0; k < j.Prefab.Nodes.Count; k++)
        {
            if (k == j.Prefab.Origin || j.Prefab.Nodes[k].IsRed) continue;
            if (j.UsedNodes.Contains(k)) continue;
            if (requiredLaneCount.HasValue && j.GetArmLaneCount(k) != requiredLaneCount.Value) continue;
            var node = j.Prefab.Nodes[k];
            if (node.ForwardItem is Prefab && node.BackwardItem is null)
            {
                free.Add(k);
            }
        }
        return free;
    }

    private static List<(PlacedJunction Junction, List<ushort> FreeArms)> FindConnectedJunctionsWithFreeArms(
        RoadGraphState graph,
        Vector2 target2D,
        float maxDist,
        int minFreeArms,
        HashSet<ulong>? requiredComponent = null,
        List<Vector2>? avoidPositions = null,
        float minAvoidDist = 0f,
        int? requiredLaneCount = 1)
    {
        var matches = new List<(PlacedJunction Junction, List<ushort> FreeArms, float DistSq)>();
        var maxD2 = maxDist * maxDist;

        foreach (var j in graph.AllPlacedJunctions)
        {
            if (j.IsRoundabout) continue;
            if (requiredComponent is { Count: > 0 } && !requiredComponent.Contains(j.Prefab.Uid))
                continue;
            if (avoidPositions is not null && minAvoidDist > 0f
                && avoidPositions.Any(p => Vector2.DistanceSquared(p, j.Center) < minAvoidDist * minAvoidDist))
                continue;
            var d2 = Vector2.DistanceSquared(j.Center, target2D);
            if (d2 >= maxD2) continue;
            var free = GetFreeNonOriginNodes(j, requiredLaneCount);
            if (free.Count < minFreeArms) continue;
            if (!IsJunctionConnectedToOsmRoad(j.Prefab, graph.OsmRoadUids)) continue;
            matches.Add((j, free, d2));
        }

        return matches
            .OrderBy(m => m.DistSq)
            .Select(m => (m.Junction, m.FreeArms))
            .ToList();
    }

    private static (PlacedJunction Junction, List<ushort> FreeArms)? FindConnectedJunctionWithFreeArms(
        RoadGraphState graph,
        Vector2 target2D,
        float maxDist,
        int minFreeArms,
        HashSet<ulong>? requiredComponent = null,
        List<Vector2>? avoidPositions = null,
        float minAvoidDist = 0f,
        int requiredLaneCount = 1)
    {
        var all = FindConnectedJunctionsWithFreeArms(
            graph, target2D, maxDist, minFreeArms, requiredComponent, avoidPositions, minAvoidDist, requiredLaneCount);
        return all.Count > 0 ? all[0] : null;
    }

    private static (Road Road, Vector3 SplitCenter, float SegLen)? FindSplittableRoadSegment(
        RoadGraphState graph,
        Vector2 target2D,
        float minSegLen,
        float halfSpan,
        float maxDist = 600f,
        HashSet<ulong>? requiredComponent = null,
        List<Vector2>? avoidPositions = null,
        float minAvoidDist = 0f)
    {
        float[] junctionClearances = [65f, 40f];
        foreach (var minClear in junctionClearances)
        {
            foreach (var preferMajor in new[] { true, false })
            {
                Road? bestRoad = null;
                Vector3 bestCenter = Vector3.Zero;
                var bestLen = 0f;
                var bestD2 = maxDist * maxDist;

                foreach (var rd in graph.CreatedOsmRoads)
                {
                    if (requiredComponent is { Count: > 0 } && !requiredComponent.Contains(rd.Uid))
                        continue;
                    if (GetRoadLaneCount(rd.RoadType.ToString()) != 1)
                        continue;
                    if (graph.OsmRoadMeta.TryGetValue(rd.Uid, out var rdMeta))
                    {
                        if (rdMeta.IsBridge || rdMeta.IsTunnel) continue;
                        if (preferMajor && !rdMeta.IsMajor) continue;
                    }
                    if (rd.Node.IsCountryBorder || rd.ForwardNode.IsCountryBorder)
                        continue;
                    if (rd.Node.BackwardItem is Prefab pPrev && pPrev.Origin < pPrev.Nodes.Count && ReferenceEquals(pPrev.Nodes[pPrev.Origin], rd.Node))
                        continue;
                    if (rd.ForwardNode.ForwardItem is Prefab pNext && pNext.Origin < pNext.Nodes.Count && ReferenceEquals(pNext.Nodes[pNext.Origin], rd.ForwardNode))
                        continue;

                    var a = rd.Node.Position;
                    var b = rd.ForwardNode.Position;
                    var ab = b - a;
                    var segLen = ab.Length();
                    if (segLen < minSegLen) continue;

                    var a2 = new Vector2(a.X, a.Z);
                    var b2 = new Vector2(b.X, b.Z);
                    var ab2 = b2 - a2;
                    var ab2Sq = ab2.LengthSquared();
                    if (ab2Sq < 1e-2f) continue;

                    var rawT = Vector2.Dot(target2D - a2, ab2) / ab2Sq;
                    var margin = (halfSpan + 8f) / segLen;
                    var minT = Math.Clamp(margin, 0f, 0.5f);
                    var maxT = Math.Clamp(1f - margin, 0.5f, 1f);
                    var t = Math.Clamp(rawT, minT, maxT);

                    var center = Vector3.Lerp(a, b, t);
                    var center2 = new Vector2(center.X, center.Z);

                    if (graph.AllPlacedJunctions.Any(j => Vector2.DistanceSquared(j.Center, center2) < minClear * minClear))
                        continue;
                    if (avoidPositions is not null && minAvoidDist > 0f
                        && avoidPositions.Any(p => Vector2.DistanceSquared(p, center2) < minAvoidDist * minAvoidDist))
                        continue;

                    var d2 = Vector2.DistanceSquared(target2D, center2);
                    if (d2 < bestD2)
                    {
                        bestD2 = d2;
                        bestRoad = rd;
                        bestCenter = center;
                        bestLen = segLen;
                    }
                }

                if (bestRoad is not null)
                    return (bestRoad, bestCenter, bestLen);
            }
        }
        return null;
    }

    private static (PlacedJunction Junction, List<ushort> SideNodes, int Attachments, int AddedRoads)?
        TrySplitRoadWithCrossroad(
            RoadGraphState graph,
            Vector2 desiredCenter2D,
            float maxDist = 600f,
            HashSet<ulong>? requiredComponent = null,
            List<Vector2>? avoidPositions = null,
            float minAvoidDist = 0f)
    {
        var cross4Asset = graph.Cross4Asset;
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, cross4Asset, out var crossPpd, out var crossPmd)
            || crossPpd is null)
            return null;

        var pair = FindOppositeNodePair(crossPpd);
        if (!pair.HasValue) return null;
        var (inIdx, outIdx, sideNodes) = pair.Value;
        if (inIdx != 0) return null; // newly placed prefab has Origin == 0

        var span = Vector3.Distance(crossPpd.Nodes[inIdx].Position, crossPpd.Nodes[outIdx].Position);
        if (span < 5f) return null;
        var halfSpan = span * 0.5f;
        var minSegLen = MathF.Max(span + 16f, 54f);

        var candidate = FindSplittableRoadSegment(graph, desiredCenter2D, minSegLen, halfSpan, maxDist, requiredComponent, avoidPositions, minAvoidDist);
        if (!candidate.HasValue) return null;

        var targetRoad = candidate.Value.Road;
        var splitCenter = candidate.Value.SplitCenter;
        var prevNode = targetRoad.Node;
        var nextNode = targetRoad.ForwardNode;
        var prevPos = prevNode.Position;
        var nextPos = nextNode.Position;

        var hasPrevExternal = prevNode.BackwardItem is not null && !ReferenceEquals(prevNode.BackwardItem, targetRoad);
        var hasNextExternal = nextNode.ForwardItem is not null && !ReferenceEquals(nextNode.ForwardItem, targetRoad);

        // Guard against mutating a prefab's origin node (note: TruckLib sets IsRed=true on ALL attached prefab nodes)
        if (hasPrevExternal && prevNode.BackwardItem is Prefab pp && pp.Origin < pp.Nodes.Count && ReferenceEquals(pp.Nodes[pp.Origin], prevNode)) return null;
        if (hasNextExternal && nextNode.ForwardItem is Prefab np && np.Origin < np.Nodes.Count && ReferenceEquals(np.Nodes[np.Origin], nextNode)) return null;

        var dir2D = new Vector2(nextPos.X - prevPos.X, nextPos.Z - prevPos.Z);
        if (dir2D.LengthSquared() < 1e-4f) return null;
        dir2D = Vector2.Normalize(dir2D);

        var yaw = ComputePrefabYawForNode0(crossPpd.Nodes[inIdx].Direction, dir2D);
        var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        var node0Pos = new Vector3(
            splitCenter.X - dir2D.X * halfSpan,
            splitCenter.Y,
            splitCenter.Z - dir2D.Y * halfSpan);

        var prevLook = targetRoad.RoadType;
        var leftT = targetRoad.Left.Terrain.Size;
        var rightT = targetRoad.Right.Terrain.Size;
        var prevUid = targetRoad.Uid;
        var meta = graph.OsmRoadMeta.TryGetValue(prevUid, out var m) ? m : null;

        // Remove original segment, keeping prevNode & nextNode alive if attached to adjacent items
        graph.Map.Delete(targetRoad);
        graph.CreatedOsmRoads.Remove(targetRoad);
        graph.OsmRoadUids.Remove(prevUid);
        graph.OsmRoadMeta.Remove(prevUid);

        var cross = Prefab.Add(graph.Map, node0Pos, cross4Asset!.Token, crossPpd, crossPmd, rot);
        var placed = new PlacedJunction(new Vector2(splitCenter.X, splitCenter.Z), cross, crossPpd, yaw);
        placed.UsedNodes.Add((ushort)inIdx);
        placed.UsedNodes.Add((ushort)outIdx);

        var segA = Road.Add(graph.Map, prevPos, cross.Nodes[inIdx].Position, prevLook, leftT, rightT);
        cross.Attach((ushort)inIdx, segA.ForwardNode);
        if (!prevNode.IsOrphaned() && prevNode.ForwardItem is null && prevNode.BackwardItem is not null)
        {
            if (prevNode.BackwardItem is Prefab prevPrefab)
            {
                var pIdx = prevPrefab.Nodes.IndexOf(prevNode);
                if (pIdx >= 0) prevPrefab.Attach((ushort)pIdx, segA.Node);
            }
            else
            {
                segA.Node.Merge(prevNode);
            }
        }

        var segB = Road.Add(graph.Map, cross.Nodes[outIdx].Position, nextPos, prevLook, leftT, rightT);
        cross.Attach((ushort)outIdx, segB.Node);
        if (!nextNode.IsOrphaned() && nextNode.BackwardItem is null && nextNode.ForwardItem is not null)
        {
            if (nextNode.ForwardItem is Prefab nextPrefab)
            {
                var nIdx = nextPrefab.Nodes.IndexOf(nextNode);
                if (nIdx >= 0) nextPrefab.Attach((ushort)nIdx, segB.ForwardNode);
            }
            else
            {
                segB.ForwardNode.Merge(nextNode);
            }
        }

        var roadClass = meta?.RoadClass ?? "secondary";
        var isBridge = meta?.IsBridge ?? false;
        var isTunnel = meta?.IsTunnel ?? false;
        var isUrban = meta?.IsUrban ?? true;
        var segIdx = meta?.SegIdx ?? 0;
        ConfigureRoadSegment(segA, roadClass, isBridge, graph.GrassMat, graph.ForestVeg, graph.GuardrailTok, graph.BridgeRailTok, segIdx, graph.Assets.IsAts, graph.Assets, isUrban, isTunnel);
        ConfigureRoadSegment(segB, roadClass, isBridge, graph.GrassMat, graph.ForestVeg, graph.GuardrailTok, graph.BridgeRailTok, segIdx, graph.Assets.IsAts, graph.Assets, isUrban, isTunnel);

        graph.CreatedOsmRoads.Add(segA);
        graph.CreatedOsmRoads.Add(segB);
        graph.OsmRoadUids.Add(segA.Uid);
        graph.OsmRoadUids.Add(segB.Uid);
        if (meta is not null)
        {
            graph.OsmRoadMeta[segA.Uid] = meta;
            graph.OsmRoadMeta[segB.Uid] = meta;
        }

        graph.AllPlacedJunctions.Add(placed);
        ReservePrefabClearance(graph.ReservedZones, node0Pos, crossPpd, yaw, 45f);
        graph.Bounds.Include(splitCenter.X, splitCenter.Z);

        if (requiredComponent is not null)
        {
            requiredComponent.Remove(prevUid);
            requiredComponent.Add(cross.Uid);
            requiredComponent.Add(segA.Uid);
            requiredComponent.Add(segB.Uid);
        }

        // Net delta: 2 junction attachments; -1 deleted road + 2 spliced roads = +1 road
        return (placed, sideNodes, 2, 1);
    }

    private static (INode Node, bool IsForwardEnd, TileVectorsDto? Tile, float OffX, float OffZ)?
        FindNearestOpenOsmRoadNode(
            RoadGraphState graph,
            Vector2 target2D,
            float maxDist = 550f,
            HashSet<ulong>? requiredComponent = null,
            List<Vector2>? avoidPositions = null,
            float minAvoidDist = 0f,
            bool allowAnyLane = false)
    {
        INode? bestNode = null;
        var bestIsFwd = false;
        TileVectorsDto? bestTile = null;
        float bestOffX = 0f, bestOffZ = 0f;
        var bestD2 = maxDist * maxDist;

        foreach (var rd in graph.CreatedOsmRoads)
        {
            if (requiredComponent is { Count: > 0 } && !requiredComponent.Contains(rd.Uid))
                continue;
            if (!allowAnyLane && GetRoadLaneCount(rd.RoadType.ToString()) != 1)
                continue;
            graph.OsmRoadMeta.TryGetValue(rd.Uid, out var meta);

            if (rd.ForwardNode.ForwardItem is null && rd.ForwardNode.BackwardItem is Road)
            {
                var p = rd.ForwardNode.Position;
                var p2 = new Vector2(p.X, p.Z);
                if (avoidPositions is not null && minAvoidDist > 0f
                    && avoidPositions.Any(ap => Vector2.DistanceSquared(ap, p2) < minAvoidDist * minAvoidDist))
                    continue;
                var d2 = Vector2.DistanceSquared(target2D, p2);
                if (d2 < bestD2)
                {
                    bestD2 = d2;
                    bestNode = rd.ForwardNode;
                    bestIsFwd = true;
                    bestTile = meta?.Tile;
                    bestOffX = meta?.OffX ?? 0f;
                    bestOffZ = meta?.OffZ ?? 0f;
                }
            }

            if (rd.Node.BackwardItem is null && rd.Node.ForwardItem is Road)
            {
                var p = rd.Node.Position;
                var p2 = new Vector2(p.X, p.Z);
                if (avoidPositions is not null && minAvoidDist > 0f
                    && avoidPositions.Any(ap => Vector2.DistanceSquared(ap, p2) < minAvoidDist * minAvoidDist))
                    continue;
                var d2 = Vector2.DistanceSquared(target2D, p2);
                if (d2 < bestD2)
                {
                    bestD2 = d2;
                    bestNode = rd.Node;
                    bestIsFwd = false;
                    bestTile = meta?.Tile;
                    bestOffX = meta?.OffX ?? 0f;
                    bestOffZ = meta?.OffZ ?? 0f;
                }
            }
        }

        return bestNode is not null ? (bestNode, bestIsFwd, bestTile, bestOffX, bestOffZ) : null;
    }

    private static (Vector2 LotPos2D, Vector2 OutDir2D)? TryComputeDryLotPosAlongArm(
        RoadGraphState graph,
        PlacedJunction junction,
        ushort armIdx,
        TileVectorsDto? tile,
        float offX,
        float offZ,
        float[] distances,
        bool checkClearZones = true,
        bool strictGroundedOnly = false)
    {
        var armPos = junction.Prefab.Nodes[armIdx].Position;
        var arm2D = new Vector2(armPos.X, armPos.Z);
        var outDir = -GetWorldNodeDirection(junction.Descriptor, armIdx, junction.Yaw);
        if (outDir.LengthSquared() < 1e-4f) outDir = new Vector2(0f, -1f);
        outDir = Vector2.Normalize(outDir);
        var sideDir = new Vector2(-outDir.Y, outDir.X);

        bool IsDryAt(Vector2 pt)
        {
            if (tile is null) return true;
            var (t, ox, oz) = graph.ResolveTileForWorld(pt, tile, offX, offZ);
            return !IsWaterCell(t.Landcover, pt.X - ox, pt.Y - oz);
        }

        float SampleYAt(Vector2 pt)
        {
            if (tile is null) return armPos.Y;
            var (t, ox, oz) = graph.ResolveTileForWorld(pt, tile, offX, offZ);
            return SampleElevAtWorld(t, pt.X, pt.Y, ox, oz, armPos.Y);
        }

        bool IsClearOfUnrelatedRoads(Vector2 entrance2D, Vector2 body2D, float yardY, float minBodyRoadClear, float minEntRoadClear, float maxDropToNearbyRoadM)
        {
            foreach (var rd in graph.Map.MapItems.Values.OfType<Road>())
            {
                var a3 = rd.Node.Position;
                var b3 = rd.ForwardNode.Position;
                var a = new Vector2(a3.X, a3.Z);
                var b = new Vector2(b3.X, b3.Z);
                // Ignore the junction's own immediate connected street segments right at armPos
                if (Vector2.DistanceSquared(a, arm2D) < 30f * 30f || Vector2.DistanceSquared(b, arm2D) < 30f * 30f)
                    continue;
                var dBody = SegmentDistanceToPoint2D(a, b, body2D);
                if (dBody < minBodyRoadClear)
                    return false;
                if (SegmentDistanceToPoint2D(a, b, entrance2D) < minEntRoadClear)
                    return false;
                // Because BezierPatch control points span ~74m, a nearby road > 2m lower will carve terrain down
                // underneath the concrete slab; reject elevated overhangs next to lower valley roads!
                if (dBody < 82f)
                {
                    var minRoadY = MathF.Min(a3.Y, b3.Y);
                    if (yardY - minRoadY > maxDropToNearbyRoadM)
                        return false;
                }
            }
            return true;
        }

        float ComputeYardY(Vector2 entrance2D, Vector2 body2D, float dist)
        {
            if (tile is null) return armPos.Y;
            var entY = SampleYAt(entrance2D);
            var bodyY = SampleYAt(body2D);
            var maxDelta = Math.Clamp(dist * 0.055f, 1.5f, 4.5f);
            return Math.Clamp(MathF.Min(entY, bodyY), armPos.Y - maxDelta, armPos.Y + MathF.Min(2.5f, maxDelta));
        }

        bool IsTerrainSupportedUnderYard(Vector2 entrance2D, Vector2 body2D, float yardY, float maxDropM)
        {
            if (tile is null) return true;
            var minGround = MathF.Min(SampleYAt(entrance2D), SampleYAt(body2D));
            minGround = MathF.Min(minGround, SampleYAt(body2D + outDir * 24f));
            minGround = MathF.Min(minGround, SampleYAt(body2D + sideDir * 24f));
            minGround = MathF.Min(minGround, SampleYAt(body2D - sideDir * 24f));
            return (yardY - minGround) <= maxDropM;
        }

        // Tier 1: Dry, clear of reserved zones AND unrelated streets/lower valley roads, and well-grounded on terrain!
        foreach (var dist in distances)
        {
            var cand = arm2D + outDir * dist;
            var body = cand + outDir * 32f;
            var farEnd = cand + outDir * 54f;
            if (!IsDryAt(cand) || !IsDryAt(body)) continue;
            if (checkClearZones && (IsInsideAnyClearZone(cand, graph.ReservedZones) || IsInsideAnyClearZone(body, graph.ReservedZones))) continue;
            var yardY = ComputeYardY(cand, body, dist);
            if (!IsClearOfUnrelatedRoads(cand, body, yardY, minBodyRoadClear: 42f, minEntRoadClear: 26f, maxDropToNearbyRoadM: 2.0f)) continue;
            if (!IsClearOfUnrelatedRoads(cand, farEnd, yardY, minBodyRoadClear: 34f, minEntRoadClear: 26f, maxDropToNearbyRoadM: 2.0f)) continue;
            if (!IsTerrainSupportedUnderYard(cand, body, yardY, maxDropM: 1.8f)) continue;
            return (cand, outDir);
        }

        if (strictGroundedOnly)
        {
            return null;
        }

        // Tier 2: Relax slope/road clearances slightly while still keeping yards dry and out of reserved zones
        foreach (var dist in distances)
        {
            var cand = arm2D + outDir * dist;
            var body = cand + outDir * 32f;
            if (!IsDryAt(cand) || !IsDryAt(body)) continue;
            if (checkClearZones && IsInsideAnyClearZone(cand, graph.ReservedZones)) continue;
            var yardY = ComputeYardY(cand, body, dist);
            if (!IsClearOfUnrelatedRoads(cand, body, yardY, minBodyRoadClear: 24f, minEntRoadClear: 16f, maxDropToNearbyRoadM: 2.8f)) continue;
            if (!IsTerrainSupportedUnderYard(cand, body, yardY, maxDropM: 2.8f)) continue;
            return (cand, outDir);
        }

        // Tier 3: Dry fallback ignoring tight slopes/reservedZones so starter hubs/depots still stay attached on cliffs
        foreach (var dist in distances)
        {
            var cand = arm2D + outDir * dist;
            if (!IsDryAt(cand)) continue;
            if (checkClearZones && IsInsideAnyClearZone(cand, graph.ReservedZones)) continue;
            return (cand, outDir);
        }

        if (checkClearZones)
        {
            foreach (var dist in distances)
            {
                var cand = arm2D + outDir * dist;
                if (!IsDryAt(cand)) continue;
                return (cand, outDir);
            }
        }

        return null;
    }

    private static bool ConnectChildPrefabToJunctionArm(
        RoadGraphState graph,
        PlacedJunction junction,
        ushort armIdx,
        Prefab childPrefab,
        string accessLook,
        string roadClass,
        out int attachmentsAdded,
        out int roadsAdded,
        ushort childNodeIdx = 0)
    {
        attachmentsAdded = 0;
        roadsAdded = 0;
        if (armIdx == junction.Prefab.Origin || junction.Prefab.Nodes[armIdx].IsRed) return false;
        if (junction.UsedNodes.Contains(armIdx)) return false;
        if (childNodeIdx >= childPrefab.Nodes.Count) return false;

        try
        {
            var conn = junction.Prefab.AppendRoad(armIdx, childPrefab.Nodes[childNodeIdx].Position, accessLook, 12f, 12f);
            ConfigureRoadSegment(conn, roadClass, false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
            childPrefab.Attach(childNodeIdx, conn.ForwardNode);
            junction.UsedNodes.Add(armIdx);

            var linked = childPrefab.Nodes[childNodeIdx].ForwardItem is not null && childPrefab.Nodes[childNodeIdx].BackwardItem is not null;
            if (linked)
            {
                graph.AllRoadSegments2D.Add(new RoadSeg2D(
                    new Vector2(conn.Node.Position.X, conn.Node.Position.Z),
                    new Vector2(conn.ForwardNode.Position.X, conn.ForwardNode.Position.Z),
                    false));
                attachmentsAdded = 2;
                roadsAdded = 1;
                return true;
            }
        }
        catch
        {
            // Caller handles fallback
        }
        return false;
    }

    private static (Prefab Prefab, Vector3 Pos, float Yaw, int Attachments, int AddedRoads)?
        PlaceAndConnectPrefabToOpenRoadNode(
            RoadGraphState graph,
            VerifiedPrefabAsset asset,
            PrefabDescriptor ppd,
            TruckLib.Models.Model? pmd,
            INode openNode,
            bool isForwardEnd,
            TileVectorsDto? tile,
            float offX,
            float offZ,
            float fallbackY,
            string accessLook,
            string roadClass,
            float lotClearanceRadius,
            ushort childNodeIdx = 0)
    {
        var openPos = openNode.Position;
        var outDir = new Vector2(0f, -1f);
        if (isForwardEnd && openNode.BackwardItem is Road br)
        {
            var d = new Vector2(br.ForwardNode.Position.X - br.Node.Position.X, br.ForwardNode.Position.Z - br.Node.Position.Z);
            if (d.LengthSquared() > 1e-4f) outDir = Vector2.Normalize(d);
        }
        else if (!isForwardEnd && openNode.ForwardItem is Road fr)
        {
            var d = new Vector2(fr.Node.Position.X - fr.ForwardNode.Position.X, fr.Node.Position.Z - fr.ForwardNode.Position.Z);
            if (d.LengthSquared() > 1e-4f) outDir = Vector2.Normalize(d);
        }

        if (isForwardEnd)
        {
            // Type A: openNode has BackwardItem=Road, ForwardItem=null.
            // Road goes openNode -> child.Nodes[childNodeIdx], matching both Merge(openNode) and child.Attach(childNodeIdx, conn.ForwardNode)!
            var child2D = new Vector2(openPos.X, openPos.Z) + outDir * 65f;
            var rawY = tile is not null ? SampleElevAtWorld(tile, child2D.X, child2D.Y, offX, offZ, openPos.Y) : openPos.Y;
            var childY = Math.Clamp(rawY, openPos.Y - 2.0f, openPos.Y + 2.0f);
            var entrancePos = new Vector3(child2D.X, childY, child2D.Y);
            var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, outDir) : 0f;
            var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            var childNode0Pos = childNodeIdx > 0 && childNodeIdx < ppd.Nodes.Count
                ? entrancePos - Vector3.Transform(ComputeTruckLibLocalNodeOffset(ppd, childNodeIdx), rot)
                : entrancePos;
            var childPrefab = Prefab.Add(graph.Map, childNode0Pos, asset.Token, ppd, pmd, rot);

            try
            {
                var conn = Road.Add(graph.Map, openPos, childPrefab.Nodes[childNodeIdx].Position, accessLook, 12f, 12f);
                ConfigureRoadSegment(conn, roadClass, false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                conn.Node.Merge(openNode);
                childPrefab.Attach(childNodeIdx, conn.ForwardNode);
                ReserveCompanyYardClearance(graph.ReservedZones, childNode0Pos, entrancePos, ppd, yaw, lotClearanceRadius);
                graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(openPos.X, openPos.Z), child2D, false));
                graph.Bounds.Include(entrancePos.X, entrancePos.Z);
                return (childPrefab, entrancePos, yaw, 2, 1);
            }
            catch
            {
                graph.Map.Delete(childPrefab);
                return null;
            }
        }

        // Type B: openNode has ForwardItem=Road, BackwardItem=null.
        // Pick a matching-lane Cross4 adapter (2-lane Cross2x2_4 when joining a 2-lane road, else 1-lane Cross4)
        // so zero lane-count mismatches ever occur!
        var cross4Asset = GetRoadLaneCount(accessLook) >= 2 && graph.Assets.PrefabCross2x2_4 is not null
            ? graph.Assets.PrefabCross2x2_4
            : graph.Cross4Asset;
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, cross4Asset, out var crossPpd, out var crossPmd)
            || crossPpd is null || crossPpd.Nodes.Count < 4)
            return null;

        var pair = FindOppositeNodePair(crossPpd);
        if (!pair.HasValue || pair.Value.SideNodes.Count == 0) return null;
        var crossOutIdx = (ushort)pair.Value.OutIdx; // non-origin arm facing openNode
        var sideArmIdx = pair.Value.SideNodes[0];    // non-origin side arm for child

        var crossCenter2D = new Vector2(openPos.X, openPos.Z) + outDir * 55f;
        var rawCrossY = tile is not null ? SampleElevAtWorld(tile, crossCenter2D.X, crossCenter2D.Y, offX, offZ, openPos.Y) : openPos.Y;
        var crossY = Math.Clamp(rawCrossY, openPos.Y - 2.0f, openPos.Y + 2.0f);
        var crossYaw = ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, -outDir);
        var crossRot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw);
        var spanHalf = 0.5f * Vector3.Distance(crossPpd.Nodes[pair.Value.InIdx].Position, crossPpd.Nodes[crossOutIdx].Position);
        var crossNode0Pos = new Vector3(crossCenter2D.X + outDir.X * spanHalf, crossY, crossCenter2D.Y + outDir.Y * spanHalf);
        var cross = Prefab.Add(graph.Map, crossNode0Pos, cross4Asset!.Token, crossPpd, crossPmd, crossRot);
        var placedCross = new PlacedJunction(crossCenter2D, cross, crossPpd, crossYaw);

        try
        {
            var bridge = Road.Add(graph.Map, cross.Nodes[crossOutIdx].Position, openPos, accessLook, 12f, 12f);
            ConfigureRoadSegment(bridge, roadClass, false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
            cross.Attach(crossOutIdx, bridge.Node);
            bridge.ForwardNode.Merge(openNode);
            placedCross.UsedNodes.Add(crossOutIdx);
            graph.AllPlacedJunctions.Add(placedCross);
            ReservePrefabClearance(graph.ReservedZones, crossNode0Pos, crossPpd, crossYaw, 45f);
            graph.AllRoadSegments2D.Add(new RoadSeg2D(
                new Vector2(bridge.Node.Position.X, bridge.Node.Position.Z),
                new Vector2(bridge.ForwardNode.Position.X, bridge.ForwardNode.Position.Z),
                false));

            var lot = TryComputeDryLotPosAlongArm(graph, placedCross, sideArmIdx, tile, offX, offZ, [70f, 90f, 55f], checkClearZones: true);
            var sideOutDir = lot?.OutDir2D ?? -GetWorldNodeDirection(crossPpd, sideArmIdx, crossYaw);
            var child2D = lot?.LotPos2D ?? (new Vector2(cross.Nodes[sideArmIdx].Position.X, cross.Nodes[sideArmIdx].Position.Z) + sideOutDir * 70f);
            var rawChildY = tile is not null ? SampleElevAtWorld(tile, child2D.X, child2D.Y, offX, offZ, crossY) : crossY;
            var childY = Math.Clamp(rawChildY, crossY - 2.0f, crossY + 2.0f);
            var entrancePos = new Vector3(child2D.X, childY, child2D.Y);
            var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, sideOutDir) : 0f;
            var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            var childNode0Pos = childNodeIdx > 0 && childNodeIdx < ppd.Nodes.Count
                ? entrancePos - Vector3.Transform(ComputeTruckLibLocalNodeOffset(ppd, childNodeIdx), rot)
                : entrancePos;
            var childPrefab = Prefab.Add(graph.Map, childNode0Pos, asset.Token, ppd, pmd, rot);

            if (ConnectChildPrefabToJunctionArm(graph, placedCross, sideArmIdx, childPrefab, accessLook, roadClass, out var att2, out var rds2, childNodeIdx: childNodeIdx))
            {
                ReserveCompanyYardClearance(graph.ReservedZones, childNode0Pos, entrancePos, ppd, yaw, lotClearanceRadius);
                graph.Bounds.Include(entrancePos.X, entrancePos.Z);
                return (childPrefab, entrancePos, yaw, 2 + att2, 1 + rds2);
            }
            graph.Map.Delete(childPrefab);
        }
        catch
        {
            graph.Map.Delete(cross);
        }
        return null;
    }

    private static void AssignGarageSlaves(Map map, Prefab garPrefab, string cityToken, Vector3 fallbackPos)
    {
        var existing = garPrefab.SlaveItems.OfType<Garage>().ToList();
        if (existing.Count > 0)
        {
            foreach (var g in existing)
            {
                g.CityName = cityToken;
            }
            return;
        }
        // Headless synthetic PPD fallback (when mock PPD has no SpawnPoints)
        var fallback = Garage.Add(map, garPrefab, fallbackPos);
        fallback.CityName = cityToken;
        fallback.IsBuyPoint = true;
    }

    private static void AssignCompanySlaves(Map map, Prefab compPrefab, string companyToken, string cityToken, Vector3 fallbackPos)
    {
        var existing = compPrefab.SlaveItems.OfType<Company>().ToList();
        if (existing.Count > 0)
        {
            var isVerifiedAt0j005 = string.Equals(compPrefab.Model.ToString(), "at_0j005", StringComparison.OrdinalIgnoreCase);
            foreach (var c in existing)
            {
                c.CompanyName = companyToken;
                c.CityName = cityToken;
                // Only apply verified at_0j005 trailer bay lengths matching base ETS2 europe.mbd
                // (never overwrite existing positive length restrictions on other compact prefabs!).
                if (isVerifiedAt0j005)
                {
                    var loadIdx = 0;
                    foreach (var sp in c.SpawnPoints)
                    {
                        if (sp.DepotType == CompanyDepotType.Load && sp.TrailerLength == 0)
                        {
                            sp.TrailerLength = loadIdx == 0 ? (byte)0 : (byte)22;
                            loadIdx++;
                        }
                        else if (sp.DepotType == CompanyDepotType.Unload && sp.Difficulty == CompanyUnloadDifficulty.Easy)
                        {
                            sp.TrailerLength = 0;
                        }
                        else if (sp.DepotType == CompanyDepotType.Unload && sp.TrailerLength == 0)
                        {
                            sp.TrailerLength = 22;
                        }
                    }
                }
            }
            return;
        }
        // Headless synthetic PPD fallback
        var fallback = Company.Add(map, compPrefab, fallbackPos);
        fallback.CompanyName = companyToken;
        fallback.CityName = cityToken;
    }

    private static void EnsureServiceSlaves(Map map, Prefab srvPrefab, Vector3 fallbackPos)
    {
        if (srvPrefab.SlaveItems.OfType<Service>().Any()) return;
        _ = Service.Add(map, srvPrefab, fallbackPos);
    }

    private static void EnsureFuelSlaves(Map map, Prefab gasPrefab, Vector3 fallbackPos)
    {
        if (gasPrefab.SlaveItems.OfType<FuelPump>().Any()
            || gasPrefab.SlaveItems.OfType<Service>().Any(s => s.ServiceType == ServiceType.GasStation))
        {
            return;
        }
        try
        {
            _ = FuelPump.Add(map, gasPrefab, fallbackPos);
        }
        catch
        {
            // Prefab still provides station geometry even if a variant omits a FuelPump hook
        }
    }

    private static string RoadStitchGroup(string roadClass) => roadClass switch
    {
        "motorway" or "motorway_link" or "trunk" or "trunk_link" => "highway",
        "primary" or "primary_link" or "secondary" or "secondary_link" or "tertiary" or "tertiary_link" => "arterial",
        _ => "local",
    };

    private static double EstimateRawLength(List<double[]> pts)
    {
        var len = 0.0;
        for (var i = 1; i < pts.Count; i++)
        {
            var dx = pts[i][0] - pts[i - 1][0];
            var dz = pts[i][2] - pts[i - 1][2];
            len += Math.Sqrt(dx * dx + dz * dz);
        }
        return len;
    }

    private static bool IsUnpavedSurface(string? surface) =>
        surface?.ToLowerInvariant() is "dirt" or "gravel" or "unpaved" or "ground" or "sand" or "mud" or "earth" or "compacted" or "fine_gravel" or "grass";

    /// <summary>
    /// Stitches OSM road polylines that share an exclusive degree-2 endpoint (within 2.5m)
    /// and compatible road tier/layer into continuous multi-segment chains so city streets do not
    /// shatter at left-turn pockets into disconnected 1-segment islands.
    /// </summary>
    private static List<StitchedRoadChain> StitchTileRoads(List<RoadDto> rawRoads)
    {
        var items = new List<(string RoadClass, byte Lanes, float WidthM, string Group, sbyte ZLayer, List<double[]> Pts, double Len, string Surface, string BridgeStruct, string RouteRef, string Destination, string Name)>();
        foreach (var r in rawRoads)
        {
            if (r.PointsXyz.Count < 2) continue;
            var surf = string.IsNullOrWhiteSpace(r.Surface) ? "asphalt" : r.Surface;
            var bStruct = r.BridgeStructure ?? "";
            items.Add((r.Class, r.Lanes, r.WidthM, RoadStitchGroup(r.Class), r.ZLayer, r.PointsXyz, Math.Max(1.0, EstimateRawLength(r.PointsXyz)), surf, bStruct, r.RouteRef ?? "", r.Destination ?? "", r.Name ?? ""));
        }

        if (items.Count <= 1)
        {
            return items.Select(x => new StitchedRoadChain(x.RoadClass, x.Lanes, x.WidthM, x.ZLayer, x.Pts, RoadPriority(x.RoadClass), x.Surface, x.BridgeStruct, x.RouteRef, x.Destination, x.Name)).ToList();
        }

        const double snapTol = 2.5;
        const double snapTolSq = snapTol * snapTol;
        const double cellSize = 5.0;

        static (int Cx, int Cz) Bucket(double x, double z) =>
            ((int)Math.Floor(x / cellSize), (int)Math.Floor(z / cellSize));

        // Index all endpoints (idx, isEnd) in spatial grid
        var grid = new Dictionary<(int, int), List<(int Idx, bool IsEnd, double X, double Y, double Z)>>();
        for (var i = 0; i < items.Count; i++)
        {
            var pts = items[i].Pts;
            AddEndpoint(i, false, pts[0]);
            AddEndpoint(i, true, pts[^1]);
        }

        void AddEndpoint(int idx, bool isEnd, double[] p)
        {
            var key = Bucket(p[0], p[2]);
            if (!grid.TryGetValue(key, out var list))
            {
                list = [];
                grid[key] = list;
            }
            list.Add((idx, isEnd, p[0], p[1], p[2]));
        }

        List<(int Idx, bool IsEnd)> FindNeighbors(int idx, bool isEnd, double[] p)
        {
            var res = new List<(int, bool)>();
            var (cx, cz) = Bucket(p[0], p[2]);
            for (var dz = -1; dz <= 1; dz++)
            {
                for (var dx = -1; dx <= 1; dx++)
                {
                    if (!grid.TryGetValue((cx + dx, cz + dz), out var list)) continue;
                    foreach (var e in list)
                    {
                        if (e.Idx == idx) continue;
                        var ddx = e.X - p[0];
                        var ddz = e.Z - p[2];
                        if (ddx * ddx + ddz * ddz <= snapTolSq && Math.Abs(e.Y - p[1]) <= 3.0)
                        {
                            res.Add((e.Idx, e.IsEnd));
                        }
                    }
                }
            }
            return res;
        }

        // Only stitch exclusive degree-2 endpoints of the same (Group, ZLayer)
        var nextLink = new Dictionary<(int Idx, bool IsEnd), (int Idx, bool IsEnd)>();
        for (var i = 0; i < items.Count; i++)
        {
            var pts = items[i].Pts;
            foreach (var isEnd in new[] { false, true })
            {
                var p = isEnd ? pts[^1] : pts[0];
                var neighbors = FindNeighbors(i, isEnd, p);
                if (neighbors.Count != 1) continue;
                var nb = neighbors[0];
                if (items[nb.Idx].Group != items[i].Group
                    || items[nb.Idx].ZLayer != items[i].ZLayer
                    || IsUnpavedSurface(items[nb.Idx].Surface) != IsUnpavedSurface(items[i].Surface))
                    continue;
                // Check symmetry (neighbor also has degree 1 at that endpoint)
                var nbPts = items[nb.Idx].Pts;
                var nbP = nb.IsEnd ? nbPts[^1] : nbPts[0];
                var rev = FindNeighbors(nb.Idx, nb.IsEnd, nbP);
                if (rev.Count != 1 || rev[0].Idx != i) continue;

                // Reject sharp hairpin reversals
                var pAdj = isEnd ? pts[^2] : pts[1];
                var nbAdj = nb.IsEnd ? nbPts[^2] : nbPts[1];
                var v1 = new Vector2((float)(p[0] - pAdj[0]), (float)(p[2] - pAdj[2]));
                var v2 = new Vector2((float)(nbAdj[0] - nbP[0]), (float)(nbAdj[2] - nbP[2]));
                if (v1.LengthSquared() > 1e-4f && v2.LengthSquared() > 1e-4f
                    && Vector2.Dot(Vector2.Normalize(v1), Vector2.Normalize(v2)) < -0.5f)
                {
                    continue;
                }

                nextLink[(i, isEnd)] = nb;
            }
        }

        var used = new bool[items.Count];
        var stitched = new List<StitchedRoadChain>();

        for (var i = 0; i < items.Count; i++)
        {
            if (used[i]) continue;
            // Start chains from open ends when possible
            var hasStartLink = nextLink.ContainsKey((i, false));
            var hasEndLink = nextLink.ContainsKey((i, true));
            if (hasStartLink && hasEndLink) continue;

            BuildChainFrom(i, startFromEnd: hasStartLink && !hasEndLink);
        }

        // Remaining closed loops
        for (var i = 0; i < items.Count; i++)
        {
            if (!used[i])
            {
                BuildChainFrom(i, startFromEnd: false);
            }
        }

        return stitched;

        void BuildChainFrom(int startIdx, bool startFromEnd)
        {
            var chainPts = new List<double[]>();
            var bestClass = items[startIdx].RoadClass;
            var bestPrio = RoadPriority(bestClass);
            var zLayer = items[startIdx].ZLayer;
            double weightedLanes = 0.0;
            double weightedWidth = 0.0;
            double wideLength = 0.0;
            double unpavedLength = 0.0;
            double totalWeight = 0.0;
            var bestBridgeStruct = items[startIdx].BridgeStruct;
            var bestRouteRef = items[startIdx].RouteRef;
            var bestDestination = startFromEnd ? "" : items[startIdx].Destination;
            var bestName = items[startIdx].Name;

            var curIdx = startIdx;
            var enterAtEnd = startFromEnd;

            while (!used[curIdx])
            {
                used[curIdx] = true;
                var curPts = items[curIdx].Pts;
                var curPrio = RoadPriority(items[curIdx].RoadClass);
                if (curPrio < bestPrio)
                {
                    bestPrio = curPrio;
                    bestClass = items[curIdx].RoadClass;
                }
                if (string.IsNullOrEmpty(bestBridgeStruct) && !string.IsNullOrEmpty(items[curIdx].BridgeStruct))
                {
                    bestBridgeStruct = items[curIdx].BridgeStruct;
                }
                if (string.IsNullOrEmpty(bestRouteRef) && !string.IsNullOrEmpty(items[curIdx].RouteRef))
                {
                    bestRouteRef = items[curIdx].RouteRef;
                }
                // Preserve directional Destination ONLY when traversing the segment in its authored forward direction (P1-08)
                if (!enterAtEnd && string.IsNullOrEmpty(bestDestination) && !string.IsNullOrEmpty(items[curIdx].Destination))
                {
                    bestDestination = items[curIdx].Destination;
                }
                if (string.IsNullOrEmpty(bestName) && !string.IsNullOrEmpty(items[curIdx].Name))
                {
                    bestName = items[curIdx].Name;
                }
                var w = items[curIdx].Len;
                weightedLanes += items[curIdx].Lanes * w;
                weightedWidth += items[curIdx].WidthM * w;
                if (items[curIdx].Lanes >= 4 || items[curIdx].WidthM >= 13.0f) wideLength += w;
                if (IsUnpavedSurface(items[curIdx].Surface)) unpavedLength += w;
                totalWeight += w;

                if (!enterAtEnd)
                {
                    var startK = chainPts.Count == 0 ? 0 : 1;
                    for (var k = startK; k < curPts.Count; k++) chainPts.Add(curPts[k]);
                }
                else
                {
                    var startK = chainPts.Count == 0 ? curPts.Count - 1 : curPts.Count - 2;
                    for (var k = startK; k >= 0; k--) chainPts.Add(curPts[k]);
                }

                var exitIsEnd = !enterAtEnd;
                if (!nextLink.TryGetValue((curIdx, exitIsEnd), out var next) || used[next.Idx])
                    break;
                // Break stitch if the next segment carries a conflicting directional destination (P1-08)
                var nextDest = next.IsEnd ? "" : items[next.Idx].Destination;
                if (!string.IsNullOrEmpty(bestDestination)
                    && !string.IsNullOrEmpty(nextDest)
                    && !string.Equals(bestDestination, nextDest, StringComparison.OrdinalIgnoreCase))
                    break;
                curIdx = next.Idx;
                enterAtEnd = next.IsEnd;
            }

            if (chainPts.Count >= 2)
            {
                var rawAvgLanes = totalWeight > 0 ? weightedLanes / totalWeight : items[startIdx].Lanes;
                var avgWidth = totalWeight > 0 ? (float)(weightedWidth / totalWeight) : items[startIdx].WidthM;
                // Preserve 4-lane boulevard classification when >= 35% of the corridor is 4+ lanes (even with turn-pocket variations)
                var effLanes = (totalWeight > 0 && wideLength / totalWeight >= 0.35 && rawAvgLanes >= 2.8)
                    ? (byte)Math.Max(4, (int)Math.Round(rawAvgLanes))
                    : (byte)Math.Clamp(Math.Round(rawAvgLanes), 1, 8);
                var effSurface = (totalWeight > 0 && unpavedLength / totalWeight >= 0.5) ? "dirt" : "asphalt";
                stitched.Add(new StitchedRoadChain(bestClass, effLanes, avgWidth, zLayer, chainPts, bestPrio, effSurface, bestBridgeStruct, bestRouteRef, bestDestination, bestName));
            }
        }
    }

    /// <summary>
    /// v0.18.0 Production Driving Grade Hardener: iteratively clamps excessive longitudinal slopes
    /// across all surviving non-prefab road nodes (<= 8.5% motorways, <= 11.5% arterials/streets) and
    /// smooths interior vertical crest kinks so loaded trucks climb smoothly without stalling or bouncing.
    /// Returns the maximum surviving longitudinal road grade percentage across ground roads.
    /// </summary>
    private static float SmoothMapRoadVerticalGrades(Map map, Dictionary<ulong, OsmRoadMeta> osmRoadMeta)
    {
        var lockedNodes = new HashSet<ulong>();
        foreach (var pf in map.MapItems.Values.OfType<Prefab>())
            foreach (var n in pf.Nodes)
                lockedNodes.Add(n.Uid);

        var roads = map.MapItems.Values.OfType<Road>().ToList();
        if (roads.Count == 0) return 0f;

        // Build adjacency of non-grade-separated road segments for interior vertical smoothing
        var edges = new List<(Road Rd, float MaxGrade)>(roads.Count);
        foreach (var rd in roads)
        {
            if (osmRoadMeta.TryGetValue(rd.Uid, out var m) && (m.IsBridge || m.IsTunnel)) continue;
            var isMotorway = m is not null && m.RoadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link";
            edges.Add((rd, isMotorway ? 0.085f : 0.115f));
        }

        // 12-pass bidirectional grade relaxation (never displaces locked Prefab nodes!)
        for (var pass = 0; pass < 12; pass++)
        {
            var moved = false;
            foreach (var (rd, maxGrade) in edges)
            {
                var n0 = rd.Node;
                var n1 = rd.ForwardNode;
                var l0 = lockedNodes.Contains(n0.Uid);
                var l1 = lockedNodes.Contains(n1.Uid);
                if (l0 && l1) continue;

                var p0 = n0.Position;
                var p1 = n1.Position;
                var horiz = MathF.Sqrt((p1.X - p0.X) * (p1.X - p0.X) + (p1.Z - p0.Z) * (p1.Z - p0.Z));
                if (horiz < 2.0f) continue;

                var maxDy = horiz * maxGrade;
                var dy = p1.Y - p0.Y;
                if (MathF.Abs(dy) <= maxDy) continue;

                var excess = MathF.Abs(dy) - maxDy;
                var sgn = MathF.Sign(dy);
                if (!l0 && !l1)
                {
                    n0.Position = new Vector3(p0.X, p0.Y + sgn * excess * 0.5f, p0.Z);
                    n1.Position = new Vector3(p1.X, p1.Y - sgn * excess * 0.5f, p1.Z);
                }
                else if (!l0)
                {
                    n0.Position = new Vector3(p0.X, p1.Y - sgn * maxDy, p0.Z);
                }
                else
                {
                    n1.Position = new Vector3(p1.X, p0.Y + sgn * maxDy, p1.Z);
                }
                moved = true;
            }
            if (!moved) break;
        }

        // Measure final max longitudinal grade across all ground road segments
        var maxPct = 0f;
        foreach (var (rd, _) in edges)
        {
            var p0 = rd.Node.Position;
            var p1 = rd.ForwardNode.Position;
            var horiz = MathF.Sqrt((p1.X - p0.X) * (p1.X - p0.X) + (p1.Z - p0.Z) * (p1.Z - p0.Z));
            if (horiz < 3.0f) continue;
            var pct = (MathF.Abs(p1.Y - p0.Y) / horiz) * 100f;
            if (pct > maxPct) maxPct = pct;
        }
        return maxPct;
    }

    private static bool IsTwoLaneBoulevardChain(StitchedRoadChain rd, bool isAts)
    {
        // In OSM, divided motorways/trunks tag lanes per carriageway (lanes=2 => 2+2 = 4-lane divided highway!)
        if (rd.RoadClass is "motorway" or "trunk")
            return rd.Lanes >= 2 || rd.WidthM >= 7.0f;
        if (rd.RoadClass is "primary" or "secondary")
        {
            // Preserve 4-lane boulevard width on ANY elevated bridge span (even 20-24m short bridges!)
            var minLen = rd.ZLayer != 0 ? 0.0 : 120.0;
            return (rd.Lanes >= 4 || rd.WidthM >= 12.5f) && EstimateRawLength(rd.PointsXyz) >= minLen;
        }
        _ = isAts;
        return false;
    }

    /// <summary>
    /// Combines compiler-detected junctions with degree >= 3 stitched road intersections and classifies
    /// each junction's incident 2-lane boulevard vs 1-lane street arms for exact 2x2 / 2x1 / 1x1 matching.
    /// </summary>
    private static List<JunctionCandidate> BuildJunctionCandidates(
        List<JunctionDto>? tileJunctions,
        List<StitchedRoadChain> stitchedRoads,
        bool isAts)
    {
        var raw = new List<JunctionDto>();
        if (tileJunctions is not null)
        {
            raw.AddRange(tileJunctions);
        }

        const double cell = 12.0;
        var clusters = new Dictionary<(int, int), List<(double X, double Y, double Z, double Angle, int Priority)>>();

        void AddEnd(double[] pt, double[] adj, int prio)
        {
            var key = ((int)Math.Round(pt[0] / cell), (int)Math.Round(pt[2] / cell));
            if (!clusters.TryGetValue(key, out var list))
            {
                list = [];
                clusters[key] = list;
            }
            var angle = Math.Atan2(adj[2] - pt[2], adj[0] - pt[0]);
            list.Add((pt[0], pt[1], pt[2], angle, prio));
        }

        foreach (var rd in stitchedRoads)
        {
            if (rd.PointsXyz.Count < 2 || rd.ZLayer != 0) continue;
            AddEnd(rd.PointsXyz[0], rd.PointsXyz[1], rd.Priority);
            AddEnd(rd.PointsXyz[^1], rd.PointsXyz[^2], rd.Priority);
        }
        // Include bridge/viaduct abutments whose endpoints converge in 3D with ground-level road endpoints
        // so 4-way bridge-end intersections (e.g. 4-lane boulevard bridge + cross-street) get exact arm counts!
        foreach (var rd in stitchedRoads)
        {
            if (rd.PointsXyz.Count < 2 || rd.ZLayer == 0) continue;
            foreach (var (endPt, adjPt) in new[] { (rd.PointsXyz[0], rd.PointsXyz[1]), (rd.PointsXyz[^1], rd.PointsXyz[^2]) })
            {
                var key = ((int)Math.Round(endPt[0] / cell), (int)Math.Round(endPt[2] / cell));
                if (clusters.TryGetValue(key, out var existing)
                    && existing.Any(e => Math.Abs(e.Y - endPt[1]) <= 3.5))
                {
                    AddEnd(endPt, adjPt, rd.Priority);
                }
            }
        }

        ulong nextId = 800_000_000;
        foreach (var (_, list) in clusters.OrderBy(kv => kv.Value.Min(e => e.Priority)).ThenByDescending(kv => kv.Value.Count))
        {
            if (list.Count < 3) continue;
            var cx = list.Average(e => e.X);
            var cy = list.Average(e => e.Y);
            var cz = list.Average(e => e.Z);
            if (raw.Any(j => (j.X - cx) * (j.X - cx) + (j.Z - cz) * (j.Z - cz) < 62.0 * 62.0))
                continue;
            var angles = list.Select(e => e.Angle).OrderBy(a => a).Take(4).ToList();
            var kind = list.Count >= 4 ? "FourWay" : "ThreeWay";
            raw.Add(new JunctionDto(nextId++, kind, cx, cy, cz, angles));
        }

        // Also detect T-junctions where one stitched road's start/end meets the INTERIOR of another
        // stitched road (very common in OSM urban street grids!), so side streets snap cleanly into
        // continuous arterials via 3-way T-junctions instead of dead-ending next to them!
        const double tCell = 60.0;
        var segGrid = new Dictionary<(int, int), List<(int RdIdx, double Ax, double Ay, double Az, double Bx, double By, double Bz)>>();
        for (var ri = 0; ri < stitchedRoads.Count; ri++)
        {
            var rd = stitchedRoads[ri];
            if (rd.ZLayer != 0 || rd.PointsXyz.Count < 2) continue;
            for (var si = 0; si < rd.PointsXyz.Count - 1; si++)
            {
                var a = rd.PointsXyz[si];
                var b = rd.PointsXyz[si + 1];
                var minCx = (int)Math.Floor((Math.Min(a[0], b[0]) - 15.0) / tCell);
                var maxCx = (int)Math.Floor((Math.Max(a[0], b[0]) + 15.0) / tCell);
                var minCz = (int)Math.Floor((Math.Min(a[2], b[2]) - 15.0) / tCell);
                var maxCz = (int)Math.Floor((Math.Max(a[2], b[2]) + 15.0) / tCell);
                for (var cz = minCz; cz <= maxCz; cz++)
                {
                    for (var cx = minCx; cx <= maxCx; cx++)
                    {
                        if (!segGrid.TryGetValue((cx, cz), out var slist))
                        {
                            slist = [];
                            segGrid[(cx, cz)] = slist;
                        }
                        slist.Add((ri, a[0], a[1], a[2], b[0], b[1], b[2]));
                    }
                }
            }
        }

        for (var ri = 0; ri < stitchedRoads.Count && raw.Count < 320; ri++)
        {
            var rd = stitchedRoads[ri];
            if (rd.ZLayer != 0 || rd.PointsXyz.Count < 2) continue;
            foreach (var isEnd in new[] { false, true })
            {
                var pt = isEnd ? rd.PointsXyz[^1] : rd.PointsXyz[0];
                var adj = isEnd ? rd.PointsXyz[^2] : rd.PointsXyz[1];
                var gx = (int)Math.Floor(pt[0] / tCell);
                var gz = (int)Math.Floor(pt[2] / tCell);
                if (!segGrid.TryGetValue((gx, gz), out var slist)) continue;

                foreach (var seg in slist)
                {
                    if (seg.RdIdx == ri) continue;
                    var abx = seg.Bx - seg.Ax;
                    var abz = seg.Bz - seg.Az;
                    var lenSq = abx * abx + abz * abz;
                    if (lenSq < 100.0) continue;
                    var t = ((pt[0] - seg.Ax) * abx + (pt[2] - seg.Az) * abz) / lenSq;
                    if (t < 0.08 || t > 0.92) continue;
                    var px = seg.Ax + abx * t;
                    var pz = seg.Az + abz * t;
                    var py = seg.Ay + (seg.By - seg.Ay) * t;
                    var d2 = (pt[0] - px) * (pt[0] - px) + (pt[2] - pz) * (pt[2] - pz);
                    if (d2 > 10.0 * 10.0 || Math.Abs(pt[1] - py) > 3.5) continue;
                    if (raw.Any(j => (j.X - px) * (j.X - px) + (j.Z - pz) * (j.Z - pz) < 62.0 * 62.0))
                        break;

                    var sideAng = Math.Atan2(adj[2] - pt[2], adj[0] - pt[0]);
                    var thruA = Math.Atan2(abz, abx);
                    var thruB = Math.Atan2(-abz, -abx);
                    // Put the side-street stem first so Node[0] of mod_ger_67 aligns with the stem!
                    raw.Add(new JunctionDto(nextId++, "ThreeWay", px, py, pz, [sideAng, thruA, thruB]));
                    break;
                }
            }
        }

        // Classify each junction by counting incident 2-lane boulevards vs 1-lane streets.
        // Aggregate all matching segments per road first so interior polyline vertices (two consecutive
        // segments meeting at j with t=1 and t=0) accurately count as 2 through-arms!
        var classified = new List<JunctionCandidate>(raw.Count);
        foreach (var j in raw)
        {
            var gx = (int)Math.Floor(j.X / tCell);
            var gz = (int)Math.Floor(j.Z / tCell);
            var twoLaneCount = 0;
            var oneLaneCount = 0;
            double? majorAxisAng = null;
            var perRoadHits = new Dictionary<int, List<(double T, double Abx, double Abz, double Dist2)>>();
            var seenCellSegs = new HashSet<(int RdIdx, double Ax, double Az, double Bx, double Bz)>();

            for (var dz = -1; dz <= 1; dz++)
            {
                for (var dx = -1; dx <= 1; dx++)
                {
                    if (!segGrid.TryGetValue((gx + dx, gz + dz), out var slist)) continue;
                    foreach (var seg in slist)
                    {
                        if (!seenCellSegs.Add((seg.RdIdx, seg.Ax, seg.Az, seg.Bx, seg.Bz))) continue;
                        var abx = seg.Bx - seg.Ax;
                        var abz = seg.Bz - seg.Az;
                        var lenSq = abx * abx + abz * abz;
                        if (lenSq < 1e-2) continue;
                        var t = Math.Clamp(((j.X - seg.Ax) * abx + (j.Z - seg.Az) * abz) / lenSq, 0.0, 1.0);
                        var px = seg.Ax + abx * t;
                        var pz = seg.Az + abz * t;
                        var d2 = (j.X - px) * (j.X - px) + (j.Z - pz) * (j.Z - pz);
                        // Use exact junction-cluster radius (12m) so parallel boulevards/motorways 15-22m away
                        // never falsely promote an adjacent 1-lane street intersection to 2x1/2x2!
                        if (d2 > 12.0 * 12.0) continue;

                        if (!perRoadHits.TryGetValue(seg.RdIdx, out var hitList))
                        {
                            hitList = [];
                            perRoadHits[seg.RdIdx] = hitList;
                        }
                        hitList.Add((t, abx, abz, d2));
                    }
                }
            }

            foreach (var (rdIdx, hits) in perRoadHits)
            {
                var chainPts = stitchedRoads[rdIdx].PointsXyz;
                var dStartSq = (j.X - chainPts[0][0]) * (j.X - chainPts[0][0]) + (j.Z - chainPts[0][2]) * (j.Z - chainPts[0][2]);
                var dEndSq = (j.X - chainPts[^1][0]) * (j.X - chainPts[^1][0]) + (j.Z - chainPts[^1][2]) * (j.Z - chainPts[^1][2]);
                // Geometrically exact through-road test: junction lies >= 15m from BOTH polyline endpoints
                // (works uniformly on 500m boulevards with T-junction at 50m AND short 40m dead-end streets!)
                var isThrough = dStartSq >= 15.0 * 15.0 && dEndSq >= 15.0 * 15.0;
                var armWeight = isThrough ? 2 : 1;
                if (IsTwoLaneBoulevardChain(stitchedRoads[rdIdx], isAts))
                {
                    twoLaneCount += armWeight;
                    if (!majorAxisAng.HasValue)
                    {
                        var bestHit = hits.OrderBy(h => h.Dist2).First();
                        majorAxisAng = Math.Atan2(bestHit.Abz, bestHit.Abx);
                    }
                }
                else
                {
                    oneLaneCount += armWeight;
                }
            }
            // Also count elevated bridge endpoints converging in 3D at this junction abutment
            for (var ri = 0; ri < stitchedRoads.Count; ri++)
            {
                var brd = stitchedRoads[ri];
                if (brd.ZLayer == 0 || brd.PointsXyz.Count < 2) continue;
                var matchedEnd = false;
                double bAbx = 0, bAbz = 0;
                foreach (var (ep, ap) in new[] { (brd.PointsXyz[0], brd.PointsXyz[1]), (brd.PointsXyz[^1], brd.PointsXyz[^2]) })
                {
                    var d2 = (j.X - ep[0]) * (j.X - ep[0]) + (j.Z - ep[2]) * (j.Z - ep[2]);
                    if (d2 <= 12.0 * 12.0 && Math.Abs(j.Y - ep[1]) <= 3.5)
                    {
                        matchedEnd = true;
                        bAbx = ap[0] - ep[0];
                        bAbz = ap[2] - ep[2];
                        break;
                    }
                }
                if (!matchedEnd) continue;
                if (IsTwoLaneBoulevardChain(brd, isAts))
                {
                    twoLaneCount += 1;
                    majorAxisAng ??= Math.Atan2(bAbz, bAbx);
                }
                else
                {
                    oneLaneCount += 1;
                }
            }
            classified.Add(new JunctionCandidate(j, twoLaneCount, oneLaneCount, majorAxisAng));
        }

        // Prioritize major arterial / boulevard intersections first so dense street grids remain unified,
        // followed by genuine >=3-arm roundabouts (never letting tiny OSM loops crowd out arterial crossroads!).
        return classified
            .OrderBy(c =>
            {
                if (c.Base.Kind == "Roundabout")
                    return (c.Base.EdgeAnglesRad.Count >= 3 && (c.TwoLaneIncidentCount + c.OneLaneIncidentCount) >= 2) ? 1 : 4;
                if (c.TwoLaneIncidentCount > 0) return 0;
                return c.Base.Kind == "FourWay" ? 2 : 3;
            })
            .ThenByDescending(c => c.TwoLaneIncidentCount + c.OneLaneIncidentCount)
            .ToList();
    }

    private static void AssignRoadCountries(
        Road seg,
        Vector3 startPos,
        Vector3 endPos,
        double originSwLat,
        double originSwLon,
        double scaleDiv,
        AssetCatalogInfo assets,
        byte defaultCountryId,
        double? projectionSpanLonDeg = null)
    {
        if (assets.CountryIds is null || assets.CountryIds.Count == 0) return;

        var (lat0, lon0) = ApproxLatLonFromWorld(originSwLat, originSwLon, startPos.X, startPos.Z, scaleDiv, projectionSpanLonDeg);
        var (lat1, lon1) = ApproxLatLonFromWorld(originSwLat, originSwLon, endPos.X, endPos.Z, scaleDiv, projectionSpanLonDeg);
        var c0 = assets.IsAts ? ResolveAtsState(lat0, lon0) : ResolveEts2Country(lat0, lon0);
        var c1 = assets.IsAts ? ResolveAtsState(lat1, lon1) : ResolveEts2Country(lat1, lon1);

        var id0 = c0 != "unknown" && assets.CountryIds.TryGetValue(c0, out var v0) ? v0 : defaultCountryId;
        var id1 = c1 != "unknown" && assets.CountryIds.TryGetValue(c1, out var v1) ? v1 : id0;
        if (id0 == 0) id0 = id1;
        if (id1 == 0) id1 = id0;

        if (id0 != 0)
        {
            seg.Node.BackwardCountry = id0;
            seg.Node.ForwardCountry = id1;
            seg.ForwardNode.BackwardCountry = id1;
            seg.ForwardNode.ForwardCountry = id1;
            if (id0 != id1)
            {
                seg.Node.IsCountryBorder = true;
            }
        }
    }

    private static int MergeNearbyOpenRoadEndpoints(
        Map map,
        List<Road> roads,
        HashSet<ulong> osmRoadUids,
        Dictionary<ulong, OsmRoadMeta> osmRoadMeta,
        float maxDist,
        AssetCatalogInfo assets,
        string? embankmentMat,
        string? forestVeg,
        string? guardrailTok,
        string? bridgeRailTok,
        double originSwLat,
        double originSwLon,
        double scaleDiv,
        byte defaultCountryId,
        double? projectionSpanLonDeg = null)
    {
        var merged = 0;
        var maxDistSq = maxDist * maxDist;

        // Collect open ForwardNodes (BackwardItem=Road, ForwardItem=null) and open BackwardNodes (ForwardItem=Road, BackwardItem=null)
        var openStarts = new List<(Road Rd, INode Node)>();
        var openEnds = new List<(Road Rd, INode Node)>();

        foreach (var rd in roads)
        {
            if (rd.Node.BackwardItem is null && rd.Node.ForwardItem is Road)
                openStarts.Add((rd, rd.Node));
            if (rd.ForwardNode.ForwardItem is null && rd.ForwardNode.BackwardItem is Road)
                openEnds.Add((rd, rd.ForwardNode));
        }

        foreach (var (endRd, endNode) in openEnds)
        {
            if (endNode.ForwardItem is not null || endNode.IsOrphaned()) continue;
            var ep = endNode.Position;
            var endDir = new Vector2(endRd.ForwardNode.Position.X - endRd.Node.Position.X, endRd.ForwardNode.Position.Z - endRd.Node.Position.Z);
            if (endDir.LengthSquared() < 1e-4f) continue;
            endDir = Vector2.Normalize(endDir);

            var endLanes = GetRoadLaneCount(endRd.RoadType.ToString());
            var endGradeSep = osmRoadMeta.TryGetValue(endRd.Uid, out var eMeta) && (eMeta.IsTunnel || eMeta.IsBridge);
            (Road Rd, INode Node)? best = null;
            var bestD2 = maxDistSq;
            foreach (var cand in openStarts)
            {
                if (cand.Rd.Uid == endRd.Uid) continue;
                if (ReferenceEquals(cand.Rd.ForwardNode, endRd.Node)) continue;
                if (GetRoadLaneCount(cand.Rd.RoadType.ToString()) != endLanes) continue;
                if (cand.Node.BackwardItem is not null || cand.Node.IsOrphaned()) continue;
                var sp = cand.Node.Position;
                var dx = sp.X - ep.X;
                var dz = sp.Z - ep.Z;
                var d2 = dx * dx + dz * dz;
                var startGradeSep = osmRoadMeta.TryGetValue(cand.Rd.Uid, out var sMeta) && (sMeta.IsTunnel || sMeta.IsBridge);
                var maxVertDiff = (endGradeSep != startGradeSep && d2 <= 100f) ? 7.5f : 2.5f;
                if (d2 >= bestD2 || MathF.Abs(sp.Y - ep.Y) > maxVertDiff) continue;
                // Guard against collapsing endRd to near-zero length or flipping its tangent backward on Merge
                // (degenerate Hermite splines cause TruckLib PolylineLength.Calculate to stack-overflow!)
                var newEndVec = new Vector2(sp.X - endRd.Node.Position.X, sp.Z - endRd.Node.Position.Z);
                if (newEndVec.LengthSquared() < 16.0f) continue;
                var startDir = new Vector2(cand.Rd.ForwardNode.Position.X - cand.Rd.Node.Position.X, cand.Rd.ForwardNode.Position.Z - cand.Rd.Node.Position.Z);
                if (startDir.LengthSquared() < 16.0f) continue;
                var startDirNorm = Vector2.Normalize(startDir);
                var newEndDirNorm = Vector2.Normalize(newEndVec);
                if (Vector2.Dot(endDir, startDirNorm) < 0.25f) continue;
                if (Vector2.Dot(newEndDirNorm, startDirNorm) < 0.25f || Vector2.Dot(newEndDirNorm, endDir) < 0.50f) continue;
                bestD2 = d2;
                best = cand;
            }

            if (best.HasValue)
            {
                try
                {
                    best.Value.Node.Merge(endNode);
                    merged++;
                }
                catch
                {
                    // Skip incompatible node merge
                }
            }
        }

        // Pass 2: Stitch opposite-direction collinear open seams (BackwardNode<->BackwardNode or ForwardNode<->ForwardNode)
        // that occur at bridge abutments, tunnel portals, and tile borders after Origin-arm subchain reversal!
        // Only reverses pure free-ended road chains (far end unattached to any prefab) for 100% prefab/Origin safety.
        List<Road>? TryWalkFreeRoadChain(Road seed, bool forward)
        {
            var chain = new List<Road> { seed };
            var seen = new HashSet<ulong> { seed.Uid };
            var cur = seed;
            while (chain.Count < 80)
            {
                var nextObj = forward ? cur.ForwardNode.ForwardItem : cur.Node.BackwardItem;
                if (nextObj is null) return chain;
                if (nextObj is not Road nextRd) return null; // attached to a prefab -> do not reverse!
                if (!seen.Add(nextRd.Uid)) return null;
                chain.Add(nextRd);
                cur = nextRd;
            }
            return null;
        }

        (Road First, Road Last)? TryReversePureChain(List<Road> oldChain, bool wasForwardOrder)
        {
            if (oldChain.Count == 0) return null;
            // Normalize to forward traversal order [seg0 -> seg1 -> ... -> segN-1]
            var ordered = wasForwardOrder ? oldChain : oldChain.AsEnumerable().Reverse().ToList();
            var snaps = ordered.Select(r => (
                A: r.Node.Position,
                B: r.ForwardNode.Position,
                RoadType: r.RoadType.ToString(),
                Meta: osmRoadMeta.TryGetValue(r.Uid, out var rm) ? rm : null
            )).ToList();

            foreach (var r in ordered)
            {
                try { map.Delete(r); } catch { }
                roads.Remove(r);
                osmRoadUids.Remove(r.Uid);
                osmRoadMeta.Remove(r.Uid);
            }

            // Rebuild from last segment's B backwards to first segment's A!
            Road? firstNew = null;
            Road? curNew = null;
            for (var k = snaps.Count - 1; k >= 0; k--)
            {
                var s = snaps[k];
                curNew = curNew is null
                    ? Road.Add(map, s.B, s.A, s.RoadType)
                    : curNew.Append(s.A);
                curNew.RoadType = new Token(s.RoadType);
                firstNew ??= curNew;
                var meta = s.Meta;
                ConfigureRoadSegment(
                    curNew,
                    meta?.RoadClass ?? "secondary",
                    meta?.IsBridge ?? false,
                    embankmentMat,
                    forestVeg,
                    guardrailTok,
                    bridgeRailTok,
                    meta?.SegIdx ?? 0,
                    assets.IsAts,
                    assets,
                    meta?.IsUrban ?? false,
                    isTunnel: meta?.IsTunnel ?? false);
                AssignRoadCountries(curNew, curNew.Node.Position, curNew.ForwardNode.Position, originSwLat, originSwLon, scaleDiv, assets, defaultCountryId, projectionSpanLonDeg);
                roads.Add(curNew);
                osmRoadUids.Add(curNew.Uid);
                // Clear directional Destination when geometry reverses so gantry front-faces never invert (P1-03)
                if (meta is not null) osmRoadMeta[curNew.Uid] = meta with { Destination = "" };
            }
            return firstNew is not null && curNew is not null ? (firstNew, curNew) : null;
        }

        // 2A: BackwardNode <-> BackwardNode (tight 6m seam radius + non-degenerate Hermite checks!)
        var pass2MaxDistSq = MathF.Min(maxDistSq, 6.0f * 6.0f);
        var remStarts = roads.Where(r => r.Node.BackwardItem is null && r.Node.ForwardItem is Road).ToList();
        for (var a = 0; a < remStarts.Count; a++)
        {
            var rA = remStarts[a];
            if (!map.MapItems.ContainsKey(rA.Uid) || rA.Node.BackwardItem is not null || rA.Node.IsOrphaned()) continue;
            var vecA = new Vector2(rA.ForwardNode.Position.X - rA.Node.Position.X, rA.ForwardNode.Position.Z - rA.Node.Position.Z);
            if (vecA.LengthSquared() < 36f) continue;
            var dirA = Vector2.Normalize(vecA);
            var lanesA = GetRoadLaneCount(rA.RoadType.ToString());
            var gradeA = osmRoadMeta.TryGetValue(rA.Uid, out var mA) && (mA.IsBridge || mA.IsTunnel);

            for (var b = a + 1; b < remStarts.Count; b++)
            {
                var rB = remStarts[b];
                if (!map.MapItems.ContainsKey(rB.Uid) || rB.Node.BackwardItem is not null || rB.Node.IsOrphaned()) continue;
                if (GetRoadLaneCount(rB.RoadType.ToString()) != lanesA) continue;
                var dx = rB.Node.Position.X - rA.Node.Position.X;
                var dz = rB.Node.Position.Z - rA.Node.Position.Z;
                var d2 = dx * dx + dz * dz;
                var gradeB = osmRoadMeta.TryGetValue(rB.Uid, out var mB) && (mB.IsBridge || mB.IsTunnel);
                var maxV = (gradeA != gradeB && d2 <= 36f) ? 7.5f : 2.5f;
                if (d2 > pass2MaxDistSq || MathF.Abs(rB.Node.Position.Y - rA.Node.Position.Y) > maxV) continue;

                var vecB = new Vector2(rB.ForwardNode.Position.X - rB.Node.Position.X, rB.ForwardNode.Position.Z - rB.Node.Position.Z);
                if (vecB.LengthSquared() < 36f) continue;
                var dirB = Vector2.Normalize(vecB);
                if (Vector2.Dot(dirA, dirB) > -0.50f) continue; // must flow cleanly opposite ways from the seam!

                var freeB = TryWalkFreeRoadChain(rB, forward: true);
                var freeA = freeB is null ? TryWalkFreeRoadChain(rA, forward: true) : null;
                var toRev = freeB ?? freeA;
                var targetStartNode = freeB is not null ? rA.Node : rB.Node;
                var revSeamSeg = freeB is not null ? rB : rA;
                var revOrigDir = freeB is not null ? dirB : dirA;
                if (toRev is null || toRev.Any(x => ReferenceEquals(x.Node, targetStartNode))) continue;
                // Guard against collapsing or flipping the reversed seam segment on Merge!
                var newRevVec = new Vector2(targetStartNode.Position.X - revSeamSeg.ForwardNode.Position.X, targetStartNode.Position.Z - revSeamSeg.ForwardNode.Position.Z);
                if (newRevVec.LengthSquared() < 36f || Vector2.Dot(Vector2.Normalize(newRevVec), -revOrigDir) < 0.65f) continue;

                var rev = TryReversePureChain(toRev, wasForwardOrder: true);
                if (rev.HasValue)
                {
                    try
                    {
                        targetStartNode.Merge(rev.Value.Last.ForwardNode);
                        merged++;
                    }
                    catch { }
                    break;
                }
            }
        }

        // 2B: ForwardNode <-> ForwardNode
        var remEnds = roads.Where(r => r.ForwardNode.ForwardItem is null && r.ForwardNode.BackwardItem is Road).ToList();
        for (var a = 0; a < remEnds.Count; a++)
        {
            var rA = remEnds[a];
            if (!map.MapItems.ContainsKey(rA.Uid) || rA.ForwardNode.ForwardItem is not null || rA.ForwardNode.IsOrphaned()) continue;
            var vecA = new Vector2(rA.ForwardNode.Position.X - rA.Node.Position.X, rA.ForwardNode.Position.Z - rA.Node.Position.Z);
            if (vecA.LengthSquared() < 36f) continue;
            var dirA = Vector2.Normalize(vecA);
            var lanesA = GetRoadLaneCount(rA.RoadType.ToString());
            var gradeA = osmRoadMeta.TryGetValue(rA.Uid, out var mA) && (mA.IsBridge || mA.IsTunnel);

            for (var b = a + 1; b < remEnds.Count; b++)
            {
                var rB = remEnds[b];
                if (!map.MapItems.ContainsKey(rB.Uid) || rB.ForwardNode.ForwardItem is not null || rB.ForwardNode.IsOrphaned()) continue;
                if (GetRoadLaneCount(rB.RoadType.ToString()) != lanesA) continue;
                var dx = rB.ForwardNode.Position.X - rA.ForwardNode.Position.X;
                var dz = rB.ForwardNode.Position.Z - rA.ForwardNode.Position.Z;
                var d2 = dx * dx + dz * dz;
                var gradeB = osmRoadMeta.TryGetValue(rB.Uid, out var mB) && (mB.IsBridge || mB.IsTunnel);
                var maxV = (gradeA != gradeB && d2 <= 36f) ? 7.5f : 2.5f;
                if (d2 > pass2MaxDistSq || MathF.Abs(rB.ForwardNode.Position.Y - rA.ForwardNode.Position.Y) > maxV) continue;

                var vecB = new Vector2(rB.ForwardNode.Position.X - rB.Node.Position.X, rB.ForwardNode.Position.Z - rB.Node.Position.Z);
                if (vecB.LengthSquared() < 36f) continue;
                var dirB = Vector2.Normalize(vecB);
                if (Vector2.Dot(dirA, dirB) > -0.50f) continue;

                var freeB = TryWalkFreeRoadChain(rB, forward: false);
                var freeA = freeB is null ? TryWalkFreeRoadChain(rA, forward: false) : null;
                var toRev = freeB ?? freeA;
                var targetEndNode = freeB is not null ? rA.ForwardNode : rB.ForwardNode;
                var targetEndSeg = freeB is not null ? rA : rB;
                var targetOrigDir = freeB is not null ? dirA : dirB;
                var revSeamSeg = freeB is not null ? rB : rA;
                if (toRev is null || toRev.Any(x => ReferenceEquals(x.ForwardNode, targetEndNode))) continue;
                // Guard against collapsing or flipping targetEndSeg when merged onto rev.First.Node (at revSeamSeg.ForwardNode)!
                var newEndVec = new Vector2(revSeamSeg.ForwardNode.Position.X - targetEndSeg.Node.Position.X, revSeamSeg.ForwardNode.Position.Z - targetEndSeg.Node.Position.Z);
                if (newEndVec.LengthSquared() < 36f || Vector2.Dot(Vector2.Normalize(newEndVec), targetOrigDir) < 0.65f) continue;

                var rev = TryReversePureChain(toRev, wasForwardOrder: false);
                if (rev.HasValue)
                {
                    try
                    {
                        rev.Value.First.Node.Merge(targetEndNode);
                        merged++;
                    }
                    catch { }
                    break;
                }
            }
        }

        return merged;
    }

    private static HashSet<ulong> GetConnectedComponentOf(MapItem startItem)
    {
        var visited = new HashSet<ulong> { startItem.Uid };
        var q = new Queue<MapItem>();
        q.Enqueue(startItem);

        while (q.Count > 0)
        {
            var cur = q.Dequeue();
            if (cur is Prefab pf)
            {
                foreach (var n in pf.Nodes)
                {
                    Enqueue(n.ForwardItem);
                    Enqueue(n.BackwardItem);
                }
            }
            else if (cur is Road rd)
            {
                Enqueue(rd.Node.ForwardItem);
                Enqueue(rd.Node.BackwardItem);
                Enqueue(rd.ForwardNode.ForwardItem);
                Enqueue(rd.ForwardNode.BackwardItem);
            }
        }

        return visited;

        void Enqueue(IMapObject? obj)
        {
            if (obj is Road or Prefab && obj is MapItem mi && visited.Add(mi.Uid))
                q.Enqueue(mi);
        }
    }

    private static HashSet<ulong> FindPlayableBackboneComponent(
        RoadGraphState graph,
        Vector2 preferNear2D,
        bool preferHomeAnchor = false)
    {
        var globalVisited = new HashSet<ulong>();
        var components = new List<(HashSet<ulong> Items, int RoadCount, int SurfaceRoads, float TotalLen, float SurfaceLen, float MinDist2)>();

        foreach (var rd in graph.CreatedOsmRoads)
        {
            if (globalVisited.Contains(rd.Uid)) continue;
            var comp = GetConnectedComponentOf(rd);
            var roadCount = 0;
            var surfaceRoads = 0;
            var totalLen = 0f;
            var surfaceLen = 0f;
            var minDist2 = float.MaxValue;

            foreach (var uid in comp)
            {
                globalVisited.Add(uid);
                if (graph.Map.MapItems.TryGetValue(uid, out var item) && item is Road r)
                {
                    roadCount++;
                    totalLen += r.Length;
                    var isGradeSep = graph.OsmRoadMeta.TryGetValue(uid, out var rm) && (rm.IsTunnel || rm.IsBridge);
                    if (!isGradeSep)
                    {
                        surfaceRoads++;
                        surfaceLen += r.Length;
                    }
                    var mid = (r.Node.Position + r.ForwardNode.Position) * 0.5f;
                    var d2 = Vector2.DistanceSquared(new Vector2(mid.X, mid.Z), preferNear2D);
                    if (!isGradeSep && d2 < minDist2) minDist2 = d2;
                }
            }
            if (minDist2 == float.MaxValue)
            {
                foreach (var uid in comp)
                {
                    if (graph.Map.MapItems.TryGetValue(uid, out var item) && item is Road r)
                    {
                        var mid = (r.Node.Position + r.ForwardNode.Position) * 0.5f;
                        var d2 = Vector2.DistanceSquared(new Vector2(mid.X, mid.Z), preferNear2D);
                        if (d2 < minDist2) minDist2 = d2;
                    }
                }
            }

            components.Add((comp, roadCount, surfaceRoads, totalLen, surfaceLen, minDist2));
        }

        if (components.Count == 0) return [];

        bool HasOneLaneRoad(HashSet<ulong> comp) =>
            comp.Any(uid => graph.Map.MapItems.TryGetValue(uid, out var it) && it is Road r && GetRoadLaneCount(r.RoadType.ToString()) == 1);

        var hasForkPrefab = AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabFork2To1, out var fp, out _)
            && fp is not null && fp.Nodes.Count >= 2;
        bool CanAttachTwoLaneStarter(HashSet<ulong> comp) =>
            hasForkPrefab && comp.Any(uid => graph.Map.MapItems.TryGetValue(uid, out var it)
                && it is Road r
                && GetRoadLaneCount(r.RoadType.ToString()) == 2
                && ((r.ForwardNode.ForwardItem is null && ReferenceEquals(r.ForwardNode.BackwardItem, r))
                    || (r.Node.BackwardItem is null && ReferenceEquals(r.Node.ForwardItem, r))));

        // When user explicitly pinned "Spawn Outside My Home", lock onto the closest attachable surface street
        // component right around their home address (pre-hub bridging will fuse it with the rest of the city!).
        if (preferHomeAnchor)
        {
            var homeNear = components
                .Where(c => c.SurfaceRoads >= 3 && c.MinDist2 <= 500f * 500f && (HasOneLaneRoad(c.Items) || CanAttachTwoLaneStarter(c.Items)))
                .OrderBy(c => c.MinDist2 <= 180f * 180f ? 0 : 1)
                .ThenByDescending(c => c.SurfaceLen)
                .ThenBy(c => c.MinDist2)
                .FirstOrDefault();
            if (homeNear.Items is not null)
                return homeNear.Items;
        }

        // Prefer surface city street grids over pure underground expressway tunnels!
        float EffectiveLen((HashSet<ulong> Items, int RoadCount, int SurfaceRoads, float TotalLen, float SurfaceLen, float MinDist2) c) =>
            c.SurfaceRoads > 0 ? c.SurfaceLen : c.TotalLen * 0.2f;

        var largestAttachable = components
            .Where(c => HasOneLaneRoad(c.Items) || CanAttachTwoLaneStarter(c.Items))
            .OrderByDescending(EffectiveLen)
            .ThenBy(c => c.MinDist2)
            .FirstOrDefault();

        var substantialNear = components
            .Where(c => c.SurfaceLen >= 500f && c.MinDist2 <= 1800f * 1800f && HasOneLaneRoad(c.Items))
            .OrderByDescending(c => c.SurfaceLen)
            .FirstOrDefault();

        var largestOneLane = components
            .Where(c => HasOneLaneRoad(c.Items))
            .OrderByDescending(EffectiveLen)
            .ThenBy(c => c.MinDist2)
            .FirstOrDefault();

        var bestOneLaneLen = MathF.Max(substantialNear.Items is not null ? substantialNear.SurfaceLen : 0f,
            largestOneLane.Items is not null ? EffectiveLen(largestOneLane) : 0f);
        if (largestAttachable.Items is not null && largestAttachable.SurfaceRoads >= 25 && EffectiveLen(largestAttachable) > bestOneLaneLen * 2.0f)
            return largestAttachable.Items;

        if (substantialNear.Items is not null)
            return substantialNear.Items;

        if (largestOneLane.Items is not null)
            return largestOneLane.Items;

        return (largestAttachable.Items ?? components
            .OrderByDescending(c => c.TotalLen)
            .ThenBy(c => c.MinDist2)
            .First().Items);
    }

    private static (int Attachments, int AddedRoads, Prefab? StarterGaragePrefab, Vector3? StarterGaragePos, PlacedJunction? HubJunction)
        PlaceStarterHub(
            RoadGraphState graph,
            CityRecord firstCity,
            string primaryLook,
            string urbanLook,
            string boulevardLook,
            byte defaultCountryId,
            HashSet<ulong> backbone)
    {
        var attachments = 0;
        var addedRoads = 0;
        Prefab? starterGaragePrefab = null;
        Vector3? starterGaragePos = null;

        var cross4Asset = graph.Cross4Asset;
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, cross4Asset, out var crossPpd, out var crossPmd) || crossPpd is null)
            return (0, 0, null, null, null);
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabGarage, out var garPpd, out var garPmd) || garPpd is null)
            return (0, 0, null, null, null);
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabService, out var srvPpd, out var srvPmd) || srvPpd is null)
            return (0, 0, null, null, null);

        var cityPos2D = new Vector2(firstCity.X, firstCity.Z);
        PlacedJunction? hubJunction = null;
        List<ushort> sideArms = [];

        // Strategy 1: Reuse an existing backbone junction near city center with >= 2 free non-origin 1-lane arms
        // (NEVER jump off the backbone onto a tiny isolated stub — fall through to Strategy 2 splice instead!)
        var existing = FindConnectedJunctionWithFreeArms(graph, cityPos2D, maxDist: 480f, minFreeArms: 2, requiredComponent: backbone);
        if (existing.HasValue)
        {
            hubJunction = existing.Value.Junction;
            sideArms = existing.Value.FreeArms;
        }

        var backboneHasOneLane = backbone.Any(uid => graph.Map.MapItems.TryGetValue(uid, out var it)
            && it is Road r && GetRoadLaneCount(r.RoadType.ToString()) == 1);

        // Strategy 2 (Primary): Split an existing backbone OSM road segment and splice Cross4 directly into the road chain
        if (hubJunction is null && backboneHasOneLane)
        {
            var split = TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 1200f, requiredComponent: backbone)
                ?? TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 50_000f, requiredComponent: backbone);
            if (split.HasValue)
            {
                hubJunction = split.Value.Junction;
                sideArms = split.Value.SideNodes;
                attachments += split.Value.Attachments;
                addedRoads += split.Value.AddedRoads;
            }
        }

        // Strategy 3: Attach Cross4 directly to the nearest open (degree-1) OSM road endpoint INode
        if (hubJunction is null && backboneHasOneLane)
        {
            var open = FindNearestOpenOsmRoadNode(graph, cityPos2D, maxDist: 1200f, requiredComponent: backbone)
                ?? FindNearestOpenOsmRoadNode(graph, cityPos2D, maxDist: 50_000f, requiredComponent: backbone);
            var pair = FindOppositeNodePair(crossPpd);
            if (open.HasValue && pair.HasValue)
            {
                var openPos = open.Value.Node.Position;
                var outDir = new Vector2(0f, -1f);
                if (open.Value.IsForwardEnd && open.Value.Node.BackwardItem is Road br)
                {
                    var d = new Vector2(br.ForwardNode.Position.X - br.Node.Position.X, br.ForwardNode.Position.Z - br.Node.Position.Z);
                    if (d.LengthSquared() > 1e-4f) outDir = Vector2.Normalize(d);
                }
                else if (!open.Value.IsForwardEnd && open.Value.Node.ForwardItem is Road fr)
                {
                    var d = new Vector2(fr.Node.Position.X - fr.ForwardNode.Position.X, fr.Node.Position.Z - fr.ForwardNode.Position.Z);
                    if (d.LengthSquared() > 1e-4f) outDir = Vector2.Normalize(d);
                }

                var hubCenter2D = new Vector2(openPos.X, openPos.Z) + outDir * 55f;
                var (s3Tile, s3OffX, s3OffZ) = graph.ResolveTileForWorld(hubCenter2D, firstCity.Tile, firstCity.OffX, firstCity.OffZ);
                var hubY = SampleElevAtWorld(s3Tile, hubCenter2D.X, hubCenter2D.Y, s3OffX, s3OffZ, openPos.Y);
                var spanHalf = 0.5f * Vector3.Distance(crossPpd.Nodes[pair.Value.InIdx].Position, crossPpd.Nodes[pair.Value.OutIdx].Position);

                var crossYaw = open.Value.IsForwardEnd
                    ? ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, outDir)
                    : ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, -outDir);
                var node0Pos = open.Value.IsForwardEnd
                    ? new Vector3(hubCenter2D.X - outDir.X * spanHalf, hubY, hubCenter2D.Y - outDir.Y * spanHalf)
                    : new Vector3(hubCenter2D.X + outDir.X * spanHalf, hubY, hubCenter2D.Y + outDir.Y * spanHalf);
                var cross = Prefab.Add(
                    graph.Map,
                    node0Pos,
                    cross4Asset!.Token,
                    crossPpd,
                    crossPmd,
                    Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw));
                var placed = new PlacedJunction(hubCenter2D, cross, crossPpd, crossYaw);

                try
                {
                    if (open.Value.IsForwardEnd)
                    {
                        var conn = Road.Add(graph.Map, openPos, cross.Nodes[pair.Value.InIdx].Position, primaryLook, 14f, 14f);
                        ConfigureRoadSegment(conn, "secondary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                        conn.Node.Merge(open.Value.Node);
                        cross.Attach((ushort)pair.Value.InIdx, conn.ForwardNode);
                        placed.UsedNodes.Add((ushort)pair.Value.InIdx);
                        graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(openPos.X, openPos.Z), new Vector2(cross.Nodes[pair.Value.InIdx].Position.X, cross.Nodes[pair.Value.InIdx].Position.Z), false));
                    }
                    else
                    {
                        var conn = Road.Add(graph.Map, cross.Nodes[pair.Value.OutIdx].Position, openPos, primaryLook, 14f, 14f);
                        ConfigureRoadSegment(conn, "secondary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                        cross.Attach((ushort)pair.Value.OutIdx, conn.Node);
                        conn.ForwardNode.Merge(open.Value.Node);
                        placed.UsedNodes.Add((ushort)pair.Value.OutIdx);
                        graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(cross.Nodes[pair.Value.OutIdx].Position.X, cross.Nodes[pair.Value.OutIdx].Position.Z), new Vector2(openPos.X, openPos.Z), false));
                    }

                    graph.AllPlacedJunctions.Add(placed);
                    ReservePrefabClearance(graph.ReservedZones, node0Pos, crossPpd, crossYaw, 45f);
                    graph.Bounds.Include(hubCenter2D.X, hubCenter2D.Y);
                    hubJunction = placed;
                    sideArms = pair.Value.SideNodes;
                    attachments += 2;
                    addedRoads += 1;
                }
                catch
                {
                    graph.Map.Delete(cross);
                }
            }
        }

        // Strategy 4: Multi-lane backbone network (e.g. 2-lane CBD boulevards or motorway-only network)
        // — connect Cross4 into backbone via mod_ger_8 2-to-1 ramp!
        if (hubJunction is null && graph.CreatedOsmRoads.Count > 0
            && AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabFork2To1, out var forkPpd, out var forkPmd)
            && forkPpd is not null && forkPpd.Nodes.Count >= 2)
        {
            var pair = FindOppositeNodePair(crossPpd);
            if (pair.HasValue)
            {
                Road? bestTwoLane = null;
                var bestIsFwd = false;
                var bestD2 = float.MaxValue;
                foreach (var requireBackbone in new[] { true, false })
                {
                    if (bestTwoLane is not null) break;
                    foreach (var rd in graph.CreatedOsmRoads)
                    {
                        if (requireBackbone && backbone.Count > 0 && !backbone.Contains(rd.Uid)) continue;
                        if (GetRoadLaneCount(rd.RoadType.ToString()) != 2) continue;
                        if (rd.ForwardNode.ForwardItem is null && ReferenceEquals(rd.ForwardNode.BackwardItem, rd))
                        {
                            var d2 = Vector2.DistanceSquared(new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z), cityPos2D);
                            if (d2 < bestD2) { bestD2 = d2; bestTwoLane = rd; bestIsFwd = true; }
                        }
                        if (rd.Node.BackwardItem is null && ReferenceEquals(rd.Node.ForwardItem, rd))
                        {
                            var d2 = Vector2.DistanceSquared(new Vector2(rd.Node.Position.X, rd.Node.Position.Z), cityPos2D);
                            if (d2 < bestD2) { bestD2 = d2; bestTwoLane = rd; bestIsFwd = false; }
                        }
                    }
                }
                if (bestTwoLane is not null)
                {
                    var openNode = bestIsFwd ? bestTwoLane.ForwardNode : bestTwoLane.Node;
                    var openPos = openNode.Position;
                    var rawDir = bestIsFwd
                        ? new Vector2(bestTwoLane.ForwardNode.Position.X - bestTwoLane.Node.Position.X, bestTwoLane.ForwardNode.Position.Z - bestTwoLane.Node.Position.Z)
                        : new Vector2(bestTwoLane.Node.Position.X - bestTwoLane.ForwardNode.Position.X, bestTwoLane.Node.Position.Z - bestTwoLane.ForwardNode.Position.Z);
                    var outDir = rawDir.LengthSquared() > 1e-4f ? Vector2.Normalize(rawDir) : new Vector2(0f, -1f);
                    var forkSpan = Vector3.Distance(forkPpd.Nodes[0].Position, forkPpd.Nodes[1].Position);
                    var crossSpanHalf = 0.5f * Vector3.Distance(crossPpd.Nodes[pair.Value.InIdx].Position, crossPpd.Nodes[pair.Value.OutIdx].Position);
                    // mod_ger_8: Node[0] is 1-lane, Node[1] is 2-lane; orient fork so Node[1] faces openPos (-outDir) and Node[0] faces hub (+outDir)
                    var forkYaw = ComputePrefabYawForNode0(forkPpd.Nodes[0].Direction, -outDir);
                    var forkNode0World = new Vector3(openPos.X + outDir.X * (36f + forkSpan), openPos.Y, openPos.Z + outDir.Y * (36f + forkSpan));
                    var hubCenter2D = new Vector2(forkNode0World.X, forkNode0World.Z) + outDir * (38f + crossSpanHalf);
                    var (hubTile, hubOffX, hubOffZ) = graph.ResolveTileForWorld(hubCenter2D, firstCity.Tile, firstCity.OffX, firstCity.OffZ);
                    var hubY = SampleElevAtWorld(hubTile, hubCenter2D.X, hubCenter2D.Y, hubOffX, hubOffZ, openPos.Y);
                    // Orient Cross4 so non-origin OutIdx sits on the NEAR side facing forkPf.Nodes[0] (-outDir),
                    // preventing ramp1 from crossing back through the intersection footprint!
                    var crossYaw = ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, -outDir);
                    var crossNode0Pos = new Vector3(hubCenter2D.X + outDir.X * crossSpanHalf, hubY, hubCenter2D.Y + outDir.Y * crossSpanHalf);

                    Prefab? forkPf = null;
                    Prefab? cross = null;
                    Road? ramp2 = null;
                    Road? ramp1 = null;
                    try
                    {
                        forkPf = Prefab.Add(graph.Map, forkNode0World, graph.Assets.PrefabFork2To1!.Token, forkPpd, forkPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, forkYaw));
                        cross = Prefab.Add(graph.Map, crossNode0Pos, cross4Asset!.Token, crossPpd, crossPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw));
                        if (bestIsFwd)
                        {
                            ramp2 = Road.Add(graph.Map, openPos, forkPf.Nodes[1].Position, boulevardLook, 14f, 14f);
                            ramp2.Node.Merge(openNode);
                            forkPf.Attach(1, ramp2.ForwardNode);
                        }
                        else
                        {
                            ramp2 = forkPf.AppendRoad(1, openPos, boulevardLook, 14f, 14f);
                            ramp2.ForwardNode.Merge(openNode);
                        }
                        ConfigureRoadSegment(ramp2, "motorway_link", false, graph.GrassMat, null, graph.GuardrailTok, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: false);

                        ramp1 = Road.Add(graph.Map, cross.Nodes[pair.Value.OutIdx].Position, forkPf.Nodes[0].Position, primaryLook, 12f, 12f);
                        ConfigureRoadSegment(ramp1, "secondary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                        cross.Attach((ushort)pair.Value.OutIdx, ramp1.Node);
                        forkPf.Attach(0, ramp1.ForwardNode);

                        var placed = new PlacedJunction(hubCenter2D, cross, crossPpd, crossYaw);
                        placed.UsedNodes.Add((ushort)pair.Value.OutIdx);
                        graph.AllPlacedJunctions.Add(placed);
                        graph.CreatedOsmRoads.Add(ramp2);
                        graph.CreatedOsmRoads.Add(ramp1);
                        graph.OsmRoadUids.Add(ramp2.Uid);
                        graph.OsmRoadUids.Add(ramp1.Uid);
                        ReservePrefabClearance(graph.ReservedZones, forkNode0World, forkPpd, forkYaw, forkSpan * 0.5f + 18f);
                        ReservePrefabClearance(graph.ReservedZones, crossNode0Pos, crossPpd, crossYaw, 45f);
                        graph.Bounds.Include(hubCenter2D.X, hubCenter2D.Y);
                        hubJunction = placed;
                        sideArms = pair.Value.SideNodes;
                        attachments += 4;
                        addedRoads += 2;
                    }
                    catch
                    {
                        if (ramp1 is not null) try { graph.Map.Delete(ramp1); } catch { }
                        if (ramp2 is not null) try { graph.Map.Delete(ramp2); } catch { }
                        if (cross is not null) try { graph.Map.Delete(cross); } catch { }
                        if (forkPf is not null) try { graph.Map.Delete(forkPf); } catch { }
                    }
                }
            }
        }

        // Strategy 4b: If a 2-lane backbone failed to attach, retry any attachable 1-lane component
        // so we NEVER return a missing Starter Garage while a usable 1-lane network exists elsewhere!
        if (hubJunction is null)
        {
            var fallbackSplit = TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 50_000f);
            if (fallbackSplit.HasValue)
            {
                hubJunction = fallbackSplit.Value.Junction;
                sideArms = fallbackSplit.Value.SideNodes;
                attachments += fallbackSplit.Value.Attachments;
                addedRoads += fallbackSplit.Value.AddedRoads;
            }
        }

        // Last-resort standalone placement ONLY when the entire dataset genuinely has zero roads;
        // never create a disconnected standalone hub on an unattachable multi-lane-only network!
        if (hubJunction is null)
        {
            if (graph.CreatedOsmRoads.Count > 0)
            {
                return (attachments, addedRoads, null, null, null);
            }
            var hubY = SampleElevAtWorld(firstCity.Tile, cityPos2D.X, cityPos2D.Y, firstCity.OffX, firstCity.OffZ, firstCity.Y);
            var crossPos = new Vector3(cityPos2D.X, hubY, cityPos2D.Y);
            var cross = Prefab.Add(graph.Map, crossPos, cross4Asset!.Token, crossPpd, crossPmd, null);
            hubJunction = new PlacedJunction(cityPos2D, cross, crossPpd, 0f);
            graph.AllPlacedJunctions.Add(hubJunction);
            ReservePrefabClearance(graph.ReservedZones, crossPos, crossPpd, 0f, 45f);
            graph.Bounds.Include(crossPos.X, crossPos.Z);
            sideArms = GetFreeNonOriginNodes(hubJunction);
        }

        // Attach Starter Garage to the first dry, connectable non-origin side arm using laned primaryLook.
        // For garage_medium_01 / garage_small_01 (43001 / 43002), Node[1] at local (0,0) is the
        // front entrance driveway facing straight into the garage bay doors (matching ETS2 europe.mbd),
        // whereas Node[0] is the back side lane behind the fuel pump!
        ushort? usedGarArm = null;
        bool TryAttachStarterGarageOn(PlacedJunction targetJunction, List<ushort> candidateArms, bool allowWaterFallback)
        {
            foreach (var garArm in candidateArms)
            {
                if (targetJunction.UsedNodes.Contains(garArm)) continue;
                var garArmPos = targetJunction.Prefab.Nodes[garArm].Position;
                var garArmY = garArmPos.Y;
                var (armTile, armOffX, armOffZ) = graph.ResolveTileForWorld(
                    new Vector2(garArmPos.X, garArmPos.Z), firstCity.Tile, firstCity.OffX, firstCity.OffZ);
                var garLot = TryComputeDryLotPosAlongArm(
                    graph, targetJunction, garArm, armTile, armOffX, armOffZ, [75f, 95f, 60f, 115f, 50f]);
                Vector2 lotPos2D;
                Vector2 outDir2D;
                if (garLot.HasValue)
                {
                    lotPos2D = garLot.Value.LotPos2D;
                    outDir2D = garLot.Value.OutDir2D;
                }
                else if (allowWaterFallback)
                {
                    outDir2D = -GetWorldNodeDirection(targetJunction.Descriptor, garArm, targetJunction.Yaw);
                    if (outDir2D.LengthSquared() < 1e-4f) outDir2D = new Vector2(0f, -1f);
                    outDir2D = Vector2.Normalize(outDir2D);
                    lotPos2D = new Vector2(garArmPos.X, garArmPos.Z) + outDir2D * 75f;
                }
                else
                {
                    continue;
                }

                var (lotTile, lotOffX, lotOffZ) = graph.ResolveTileForWorld(lotPos2D, armTile, armOffX, armOffZ);
                var rawGarY = SampleElevAtWorld(lotTile, lotPos2D.X, lotPos2D.Y, lotOffX, lotOffZ, garArmY);
                var garBody2D = lotPos2D + outDir2D * 28f;
                var (gbTile, gbOffX, gbOffZ) = graph.ResolveTileForWorld(garBody2D, lotTile, lotOffX, lotOffZ);
                var rawGarBodyY = SampleElevAtWorld(gbTile, garBody2D.X, garBody2D.Y, gbOffX, gbOffZ, rawGarY);
                var garDriveLen = Vector2.Distance(new Vector2(garArmPos.X, garArmPos.Z), lotPos2D);
                var garMaxDelta = Math.Clamp(garDriveLen * 0.055f, 1.5f, 4.5f);
                var garY = Math.Clamp(MathF.Min(rawGarY, rawGarBodyY), garArmY - garMaxDelta, garArmY + MathF.Min(2.5f, garMaxDelta));
                var entranceWorldPos = new Vector3(lotPos2D.X, garY, lotPos2D.Y);
                var useFrontNode1 = garPpd.Nodes.Count >= 2
                    && (string.Equals(graph.Assets.PrefabGarage!.Token, "43001", StringComparison.OrdinalIgnoreCase)
                        || string.Equals(graph.Assets.PrefabGarage!.Token, "43002", StringComparison.OrdinalIgnoreCase));
                ushort garAttachNode = useFrontNode1 ? (ushort)1 : (ushort)0;
                // On 43001/43002 Node[1] faces opposite to Node[0], so Node[0] faces -OutDir2D to aim Node[1] along +OutDir2D!
                var garYaw = garPpd.Nodes.Count > 0
                    ? ComputePrefabYawForNode0(garPpd.Nodes[0].Direction, useFrontNode1 ? -outDir2D : outDir2D)
                    : 0f;
                var garRot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, garYaw);
                var garNode0Pos = useFrontNode1
                    ? entranceWorldPos - Vector3.Transform(ComputeTruckLibLocalNodeOffset(garPpd, 1), garRot)
                    : entranceWorldPos;
                var garPrefab = Prefab.Add(graph.Map, garNode0Pos, graph.Assets.PrefabGarage!.Token, garPpd, garPmd, garRot);

                if (ConnectChildPrefabToJunctionArm(graph, targetJunction, garArm, garPrefab, primaryLook, "secondary", out var attG, out var rdsG, childNodeIdx: garAttachNode))
                {
                    // Assign CityName on ALL existing PPD-generated Garage slave items (both GaragePoint & BuyPoint)!
                    AssignGarageSlaves(graph.Map, garPrefab, firstCity.Token, entranceWorldPos);
                    ReservePrefabClearance(graph.ReservedZones, garNode0Pos, garPpd, garYaw, 65f);
                    graph.ReservedZones.Add((new Vector2(entranceWorldPos.X, entranceWorldPos.Z), 55f));
                    graph.Bounds.Include(entranceWorldPos.X, entranceWorldPos.Z);
                    attachments += attG;
                    addedRoads += rdsG;
                    starterGaragePrefab = garPrefab;
                    starterGaragePos = entranceWorldPos;
                    usedGarArm = garArm;
                    return true;
                }

                graph.Map.Delete(garPrefab);
            }
            return false;
        }

        if (!TryAttachStarterGarageOn(hubJunction, sideArms, allowWaterFallback: false))
        {
            // Strategy 1 junction may sit right against a river/coastline; splice a fresh dry crossroad on the backbone!
            var fallbackSplit = TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 1600f, requiredComponent: backbone)
                ?? TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 50_000f, requiredComponent: backbone);
            if (fallbackSplit.HasValue)
            {
                attachments += fallbackSplit.Value.Attachments;
                addedRoads += fallbackSplit.Value.AddedRoads;
                if (TryAttachStarterGarageOn(fallbackSplit.Value.Junction, fallbackSplit.Value.SideNodes, allowWaterFallback: false)
                    || TryAttachStarterGarageOn(fallbackSplit.Value.Junction, fallbackSplit.Value.SideNodes, allowWaterFallback: true))
                {
                    hubJunction = fallbackSplit.Value.Junction;
                    sideArms = fallbackSplit.Value.SideNodes;
                }
            }
        }
        if (starterGaragePrefab is null)
        {
            TryAttachStarterGarageOn(hubJunction, sideArms, allowWaterFallback: true);
        }

        // Attach Starter Service to the next free non-origin side arm using laned urbanLook.
        // For dlc_it_170 (service_01_it.ppd), Node[1] at (15.0, +31.4) sits flush in the open front guardrail gap!
        foreach (var srvArm in sideArms)
        {
            if (usedGarArm.HasValue && srvArm == usedGarArm.Value) continue;
            if (hubJunction.UsedNodes.Contains(srvArm)) continue;
            var srvArmPos = hubJunction.Prefab.Nodes[srvArm].Position;
            var srvArmY = srvArmPos.Y;
            var (srvArmTile, srvArmOffX, srvArmOffZ) = graph.ResolveTileForWorld(
                new Vector2(srvArmPos.X, srvArmPos.Z), firstCity.Tile, firstCity.OffX, firstCity.OffZ);
            var srvLot = TryComputeDryLotPosAlongArm(
                graph, hubJunction, srvArm, srvArmTile, srvArmOffX, srvArmOffZ, [75f, 95f, 60f, 115f, 50f]);
            if (!srvLot.HasValue) continue;
            var (srvTile, srvOffX, srvOffZ) = graph.ResolveTileForWorld(srvLot.Value.LotPos2D, srvArmTile, srvArmOffX, srvArmOffZ);
            var rawSrvY = SampleElevAtWorld(srvTile, srvLot.Value.LotPos2D.X, srvLot.Value.LotPos2D.Y, srvOffX, srvOffZ, srvArmY);
            var srvBody2D = srvLot.Value.LotPos2D + srvLot.Value.OutDir2D * 24f;
            var (sbTile, sbOffX, sbOffZ) = graph.ResolveTileForWorld(srvBody2D, srvTile, srvOffX, srvOffZ);
            var rawSrvBodyY = SampleElevAtWorld(sbTile, srvBody2D.X, srvBody2D.Y, sbOffX, sbOffZ, rawSrvY);
            var srvDriveLen = Vector2.Distance(new Vector2(srvArmPos.X, srvArmPos.Z), srvLot.Value.LotPos2D);
            var srvMaxDelta = Math.Clamp(srvDriveLen * 0.055f, 1.5f, 4.5f);
            var srvY = Math.Clamp(MathF.Min(rawSrvY, rawSrvBodyY), srvArmY - srvMaxDelta, srvArmY + MathF.Min(2.5f, srvMaxDelta));
            var srvEntrancePos = new Vector3(srvLot.Value.LotPos2D.X, srvY, srvLot.Value.LotPos2D.Y);
            var useSrvNode1 = srvPpd.Nodes.Count >= 2
                && string.Equals(graph.Assets.PrefabService!.Token, "dlc_it_170", StringComparison.OrdinalIgnoreCase);
            ushort srvAttachNode = useSrvNode1 ? (ushort)1 : (ushort)0;
            var srvYaw = srvPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(srvPpd.Nodes[0].Direction, srvLot.Value.OutDir2D) : 0f;
            var srvRot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, srvYaw);
            var srvNode0Pos = useSrvNode1
                ? srvEntrancePos - Vector3.Transform(ComputeTruckLibLocalNodeOffset(srvPpd, 1), srvRot)
                : srvEntrancePos;
            var srvPrefab = Prefab.Add(graph.Map, srvNode0Pos, graph.Assets.PrefabService!.Token, srvPpd, srvPmd, srvRot);

            if (ConnectChildPrefabToJunctionArm(graph, hubJunction, srvArm, srvPrefab, urbanLook, "residential", out var attS, out var rdsS, childNodeIdx: srvAttachNode))
            {
                EnsureServiceSlaves(graph.Map, srvPrefab, srvEntrancePos);
                ReservePrefabClearance(graph.ReservedZones, srvNode0Pos, srvPpd, srvYaw, 52f);
                graph.ReservedZones.Add((new Vector2(srvEntrancePos.X, srvEntrancePos.Z), 45f));
                graph.Bounds.Include(srvEntrancePos.X, srvEntrancePos.Z);
                attachments += attS;
                addedRoads += rdsS;
                break;
            }
            graph.Map.Delete(srvPrefab);
        }

        _ = defaultCountryId;
        return (attachments, addedRoads, starterGaragePrefab, starterGaragePos, hubJunction);
    }

    private static List<PlacedJunction> PlaceJunctionPrefabs(
        Map map,
        AssetCatalogInfo assets,
        Dictionary<string, LoadedPrefabData> prefabCache,
        List<JunctionCandidate> junctions,
        ElevationGridDto? elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        List<(Vector2 Center, float Radius)> reservedZones,
        BoundsTracker bounds,
        bool isLhdRegion = false)
    {
        var placed = new List<PlacedJunction>();
        var count = 0;
        var roundaboutPlaced = 0;
        foreach (var cand in junctions)
        {
            if (count >= 220) break;
            var j = cand.Base;
            var lx = (float)j.X;
            var lz = (float)j.Z;
            if (IsWaterCell(landcover, lx, lz)) continue;

            var pt2D = new Vector2(lx + offX, lz + offZ);
            var isRoundabout = j.Kind == "Roundabout"
                && roundaboutPlaced < 6
                && j.EdgeAnglesRad.Count >= 3
                && (cand.TwoLaneIncidentCount + cand.OneLaneIncidentCount) >= 2;
            if (j.Kind == "Roundabout" && !isRoundabout)
            {
                // Skip cramped micro-roundabout nodes instead of turning them into giant 42m prefabs
                if (j.EdgeAnglesRad.Count < 3) continue;
            }
            var isTwoByTwo = cand.TwoLaneIncidentCount >= 3 && cand.OneLaneIncidentCount == 0;
            var isTwoByOne = !isTwoByTwo && cand.TwoLaneIncidentCount >= 2 && cand.OneLaneIncidentCount >= 1;

            VerifiedPrefabAsset? asset;
            if (isRoundabout)
            {
                asset = isTwoByTwo ? ((isLhdRegion ? assets.PrefabRound2x2Uk : null) ?? assets.PrefabRound2x2_4 ?? assets.PrefabRound4)
                    : isTwoByOne ? (assets.PrefabRound2x1_4 ?? assets.PrefabRound4)
                    : assets.PrefabRound4;
            }
            else if (j.Kind == "ThreeWay")
            {
                asset = isTwoByTwo ? (assets.PrefabCross2x2_3 ?? assets.PrefabCross3 ?? assets.PrefabCross4)
                    : isTwoByOne ? (assets.PrefabCross2x1_3 ?? assets.PrefabCross3 ?? assets.PrefabCross4)
                    : ((isLhdRegion ? assets.PrefabCross3Uk : null) ?? assets.PrefabCross3 ?? assets.PrefabRound3 ?? assets.PrefabCross4);
            }
            else
            {
                asset = isTwoByTwo ? (assets.PrefabCross2x2_4 ?? assets.PrefabCross4)
                    : isTwoByOne ? (assets.PrefabCross2x1_4 ?? assets.PrefabCross4)
                    : ((isLhdRegion ? assets.PrefabCross4Uk : null) ?? assets.PrefabCross4);
            }

            if (!AssetCatalog.TryGetCachedPrefab(prefabCache, asset, out var ppd, out var pmd) || ppd is null) continue;

            var armRadius = ComputePrefabArmRadius(ppd);
            // Enforce radius-aware separation so 36m-42m roundabouts never collide with adjacent crossroads
            if (placed.Any(p =>
                {
                    var minSep = MathF.Max(55f, armRadius + p.ArmRadius + 20f);
                    return Vector2.DistanceSquared(p.Center, pt2D) < minSep * minSep;
                }))
                continue;

            var jy = elev?.Sample(lx, lz, 4000f) ?? (float)j.Y;
            var nodeLaneCounts = ComputePrefabNodeLaneCounts(ppd);
            var yaw = 0f;
            if (ppd.Nodes.Count > 0)
            {
                double? targetNode0OutAng = null;
                // On 2x1 prefabs, align the 2-lane arms precisely along the 4-lane boulevard axis!
                if (isTwoByOne && cand.MajorAxisAngleRad.HasValue && nodeLaneCounts.Length >= 3)
                {
                    var majAng = cand.MajorAxisAngleRad.Value;
                    if (nodeLaneCounts[0] == 2)
                    {
                        // mod_ger_75: n0=(0,-18) [2L], n2=(0,+18) [2L], n1=(+23.2,0) [1L] sits 90 deg CW of n0 outward dir.
                        // Pick majAng vs majAng+PI so n1 points directly toward the 1-lane side street stem!
                        var candidateAng = majAng;
                        if (j.EdgeAnglesRad.Count > 0)
                        {
                            // EdgeAnglesRad may be numerically sorted; select the incident angle closest to perpendicular to majAng!
                            var stemAng = j.EdgeAnglesRad.OrderByDescending(a => Math.Abs(Math.Sin(a - majAng))).First();
                            var stemVec = new Vector2((float)Math.Cos(stemAng), (float)Math.Sin(stemAng));
                            // Outward n1 for n0 outward=a is perpendicular to a; test both orientations via actual yaw
                            var yA = ComputePrefabYawForNode0(ppd.Nodes[0].Direction, new Vector2(-(float)Math.Cos(majAng), -(float)Math.Sin(majAng)));
                            var n1OutA = -GetWorldNodeDirection(ppd, 1, yA);
                            var yB = ComputePrefabYawForNode0(ppd.Nodes[0].Direction, new Vector2((float)Math.Cos(majAng), (float)Math.Sin(majAng)));
                            var n1OutB = -GetWorldNodeDirection(ppd, 1, yB);
                            candidateAng = Vector2.Dot(n1OutB, stemVec) > Vector2.Dot(n1OutA, stemVec) ? majAng + Math.PI : majAng;
                        }
                        targetNode0OutAng = candidateAng;
                    }
                    else
                    {
                        // mod_ger_49 & mod_ger_50: Node[0] = 1-lane and Node[1,3] = 2-lane!
                        targetNode0OutAng = majAng + Math.PI * 0.5;
                    }
                }
                else if (j.EdgeAnglesRad.Count > 0)
                {
                    targetNode0OutAng = j.EdgeAnglesRad[0];
                }

                if (targetNode0OutAng.HasValue)
                {
                    var a0 = (float)targetNode0OutAng.Value;
                    var intoDir = new Vector2(-MathF.Cos(a0), -MathF.Sin(a0));
                    yaw = ComputePrefabYawForNode0(ppd.Nodes[0].Direction, intoDir);
                }
            }
            var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            // Center the prefab on pt2D (TruckLib places Node[0] at pos, which is ~18m-41m off center!)
            var centroidLocal = Vector3.Zero;
            for (var ni = 0; ni < ppd.Nodes.Count; ni++)
                centroidLocal += ComputeTruckLibLocalNodeOffset(ppd, (ushort)ni);
            if (ppd.Nodes.Count > 0) centroidLocal /= ppd.Nodes.Count;
            var centroidWorldOffset = Vector3.Transform(centroidLocal, rot);
            var node0Pos = new Vector3(pt2D.X - centroidWorldOffset.X, jy, pt2D.Y - centroidWorldOffset.Z);

            var prefab = Prefab.Add(map, node0Pos, asset!.Token, ppd, pmd, rot);
            placed.Add(new PlacedJunction(pt2D, prefab, ppd, yaw, nodeLaneCounts, armRadius, isRoundabout));
            ReservePrefabClearance(reservedZones, node0Pos, ppd, yaw, MathF.Max(42f, armRadius + 20f));
            bounds.Include(pt2D.X, pt2D.Y);
            if (isRoundabout) roundaboutPlaced++;
            count++;
        }
        return placed;
    }

    private static List<Vector3> InsertJunctionSplitPoints(
        List<Vector3> pts,
        List<PlacedJunction> junctions,
        float hitRadius,
        sbyte zLayer = 0)
    {
        if (pts.Count < 2 || junctions.Count == 0) return pts;

        // First collapse vertices that fall near a placed junction center at compatible elevation
        // (elevated bridges/overpasses with zLayer != 0 NEVER collapse interior vertices onto ground intersections below!).
        var cleaned = new List<Vector3>(pts.Count + 8);
        for (var i = 0; i < pts.Count; i++)
        {
            var p = pts[i];
            var p2 = new Vector2(p.X, p.Z);
            var isEndpoint = i == 0 || i == pts.Count - 1;
            PlacedJunction? nearJ = null;
            if (zLayer == 0 || isEndpoint)
            {
                var maxVertDiff = zLayer == 0 ? 10.0f : 3.5f;
                var bestD2 = float.MaxValue;
                foreach (var j in junctions)
                {
                    var jY = j.Prefab.Nodes.Count > 0 ? j.Prefab.Nodes[0].Position.Y : p.Y;
                    if (MathF.Abs(p.Y - jY) > maxVertDiff) continue;
                    var collapseR = MathF.Max(26f, j.ArmRadius + 16f);
                    var d2 = Vector2.DistanceSquared(p2, j.Center);
                    if (d2 < collapseR * collapseR && d2 < bestD2)
                    {
                        bestD2 = d2;
                        nearJ = j;
                    }
                }
            }
            var outPt = nearJ is not null ? new Vector3(nearJ.Center.X, p.Y, nearJ.Center.Y) : p;
            if (cleaned.Count == 0 || Vector2.DistanceSquared(new Vector2(cleaned[^1].X, cleaned[^1].Z), new Vector2(outPt.X, outPt.Z)) > 4f)
            {
                cleaned.Add(outPt);
            }
        }
        if (cleaned.Count < 2) return pts;
        if (zLayer != 0) return cleaned;

        var result = new List<Vector3>(cleaned.Count + 8) { cleaned[0] };
        for (var i = 0; i < cleaned.Count - 1; i++)
        {
            var a = cleaned[i];
            var b = cleaned[i + 1];
            var a2 = new Vector2(a.X, a.Z);
            var b2 = new Vector2(b.X, b.Z);
            var ab = b2 - a2;
            var lenSq = ab.LengthSquared();

            if (lenSq > 36f)
            {
                var hits = new List<(float T, Vector3 Pos)>();
                foreach (var j in junctions)
                {
                    var jHitR = MathF.Max(hitRadius, j.ArmRadius + 8f);
                    var t = Vector2.Dot(j.Center - a2, ab) / lenSq;
                    if (t <= 0.05f || t >= 0.95f) continue;
                    var proj = a2 + ab * t;
                    if (Vector2.DistanceSquared(j.Center, proj) <= jHitR * jHitR)
                    {
                        var y = a.Y + (b.Y - a.Y) * t;
                        var jY = j.Prefab.Nodes.Count > 0 ? j.Prefab.Nodes[0].Position.Y : y;
                        if (MathF.Abs(y - jY) > 10.0f) continue;
                        hits.Add((t, new Vector3(j.Center.X, y, j.Center.Y)));
                    }
                }
                if (hits.Count > 0)
                {
                    hits.Sort((x, y) => x.T.CompareTo(y.T));
                    foreach (var h in hits)
                    {
                        if (Vector3.Distance(result[^1], h.Pos) > 16f && Vector3.Distance(h.Pos, b) > 16f)
                        {
                            result.Add(h.Pos);
                        }
                    }
                }
            }
            result.Add(b);
        }
        return result;
    }

    private static (int Attachments, int AddedRoads) BridgeNearbyRoadComponents(
        RoadGraphState graph,
        HashSet<ulong> starterComponent,
        string bridgeRoadLook,
        string boulevardLook,
        string motorway3Look,
        int maxBridges,
        float maxDistM,
        HashSet<ulong>? reservedStarterNodeUids = null)
    {
        var attachments = 0;
        var addedRoads = 0;
        if (starterComponent.Count == 0) return (0, 0);

        static bool SegmentsCross2D(Vector2 a1, Vector2 b1, Vector2 a2, Vector2 b2)
        {
            var d1 = b1 - a1;
            var d2 = b2 - a2;
            var denom = d1.X * d2.Y - d1.Y * d2.X;
            if (MathF.Abs(denom) < 1e-4f) return false;
            var diff = a2 - a1;
            var t = (diff.X * d2.Y - diff.Y * d2.X) / denom;
            var u = (diff.X * d1.Y - diff.Y * d1.X) / denom;
            return t > 0.04f && t < 0.96f && u > 0.04f && u < 0.96f;
        }

        bool WouldBridgeCrossRoadOrYard(Vector2 pA, Vector2 pB, ulong ignoreUid1, ulong ignoreUid2)
        {
            foreach (var r in graph.Map.MapItems.Values.OfType<Road>())
            {
                if (r.Uid == ignoreUid1 || r.Uid == ignoreUid2) continue;
                var ra = new Vector2(r.Node.Position.X, r.Node.Position.Z);
                var rb = new Vector2(r.ForwardNode.Position.X, r.ForwardNode.Position.Z);
                if (SegmentsCross2D(pA, pB, ra, rb)) return true;
            }
            var ab = pB - pA;
            var lenSq = ab.LengthSquared();
            foreach (var pf in graph.Map.MapItems.Values.OfType<Prefab>())
            {
                if (pf.Uid == ignoreUid1 || pf.Uid == ignoreUid2) continue;
                if (pf.Nodes.Count == 0) continue;
                var pc = new Vector2(pf.Nodes.Average(n => n.Position.X), pf.Nodes.Average(n => n.Position.Z));
                var t = lenSq > 1e-4f ? Math.Clamp(Vector2.Dot(pc - pA, ab) / lenSq, 0f, 1f) : 0f;
                var proj = pA + ab * t;
                var minClear = pf.SlaveItems.Count > 0 ? 48f : 26f;
                if (Vector2.DistanceSquared(pc, proj) < minClear * minClear) return true;
            }
            return false;
        }

        for (var iter = 0; iter < maxBridges; iter++)
        {
            // Collect free non-origin junction arms inside starterComponent with exact per-arm lane counts
            var starterArms = new List<(PlacedJunction J, ushort ArmIdx, Vector3 Pos, Vector2 OutDir, int Lanes)>();
            foreach (var j in graph.AllPlacedJunctions)
            {
                if (!starterComponent.Contains(j.Prefab.Uid) || !graph.Map.MapItems.ContainsKey(j.Prefab.Uid)) continue;
                foreach (var armIdx in GetFreeNonOriginNodes(j))
                {
                    var n = j.Prefab.Nodes[armIdx];
                    var isFree = (n.BackwardItem is null && ReferenceEquals(n.ForwardItem, j.Prefab))
                        || (n.ForwardItem is null && ReferenceEquals(n.BackwardItem, j.Prefab));
                    if (!isFree) continue;
                    starterArms.Add((j, armIdx, n.Position, GetJunctionArmOutwardDir(j, armIdx), j.GetArmLaneCount(armIdx)));
                }
            }

            // Find the best nearby lane-compatible non-starter junction free arm or open road endpoint!
            (PlacedJunction? SJ, ushort SArm, INode? SOpenNode, bool SOpenIsFwd, Vector3 SPos, PlacedJunction? TJ, ushort TArm, INode? TNode, Vector3 TPos, int Lanes, float Score)? best = null;

            foreach (var tj in graph.AllPlacedJunctions)
            {
                if (starterComponent.Contains(tj.Prefab.Uid) || !graph.Map.MapItems.ContainsKey(tj.Prefab.Uid)) continue;
                if (!tj.Prefab.Nodes.Any(n => n.BackwardItem is Road || n.ForwardItem is Road)) continue;
                for (ushort tArm = 0; tArm < tj.Prefab.Nodes.Count; tArm++)
                {
                    if (tj.UsedNodes.Contains(tArm)) continue;
                    var tn = tj.Prefab.Nodes[tArm];
                    var isFree = (tn.BackwardItem is null && ReferenceEquals(tn.ForwardItem, tj.Prefab))
                        || (tn.ForwardItem is null && ReferenceEquals(tn.BackwardItem, tj.Prefab));
                    if (!isFree) continue;
                    var tOut = GetJunctionArmOutwardDir(tj, tArm);
                    var tLanes = tj.GetArmLaneCount(tArm);

                    foreach (var sa in starterArms)
                    {
                        if (sa.Lanes != tLanes) continue;
                        var delta = new Vector2(tn.Position.X - sa.Pos.X, tn.Position.Z - sa.Pos.Z);
                        var dist = delta.Length();
                        if (dist < 18f || dist > maxDistM) continue;
                        var dir = delta / dist;
                        if (Vector2.Dot(dir, sa.OutDir) < 0.28f || Vector2.Dot(-dir, tOut) < 0.28f) continue;
                        if (MathF.Abs(tn.Position.Y - sa.Pos.Y) / dist > 0.10f) continue;
                        if (WouldBridgeCrossRoadOrYard(new Vector2(sa.Pos.X, sa.Pos.Z), new Vector2(tn.Position.X, tn.Position.Z), sa.J.Prefab.Uid, tj.Prefab.Uid))
                            continue;
                        var score = 1200f - dist;
                        if (!best.HasValue || score > best.Value.Score)
                        {
                            best = (sa.J, sa.ArmIdx, null, false, sa.Pos, tj, tArm, null, tn.Position, tLanes, score);
                        }
                    }
                }
            }

            // Fallback 1: bridge a starter free junction arm to a lane-matched open backward road node
            if (!best.HasValue && starterArms.Count > 0)
            {
                foreach (var rd in graph.CreatedOsmRoads)
                {
                    if (starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                    if (rd.Node.BackwardItem is not null || rd.Node.ForwardItem is not Road) continue;
                    var rdLanes = GetRoadLaneCount(rd.RoadType.ToString());
                    var tn = rd.Node;
                    var rdDir = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                    if (rdDir.LengthSquared() < 1e-4f) continue;
                    rdDir = Vector2.Normalize(rdDir);

                    foreach (var sa in starterArms)
                    {
                        if (sa.Lanes != rdLanes) continue;
                        var delta = new Vector2(tn.Position.X - sa.Pos.X, tn.Position.Z - sa.Pos.Z);
                        var dist = delta.Length();
                        if (dist < 18f || dist > maxDistM) continue;
                        var dir = delta / dist;
                        if (Vector2.Dot(dir, sa.OutDir) < 0.28f || Vector2.Dot(dir, rdDir) < 0.25f) continue;
                        if (MathF.Abs(tn.Position.Y - sa.Pos.Y) / dist > 0.10f) continue;
                        if (WouldBridgeCrossRoadOrYard(new Vector2(sa.Pos.X, sa.Pos.Z), new Vector2(tn.Position.X, tn.Position.Z), sa.J.Prefab.Uid, rd.Uid))
                            continue;
                        var score = 900f - dist;
                        if (!best.HasValue || score > best.Value.Score)
                        {
                            best = (sa.J, sa.ArmIdx, null, false, sa.Pos, null, 0, tn, tn.Position, rdLanes, score);
                        }
                    }
                }
            }

            // Fallback 2: bridge an open starter ForwardNode directly into a lane-matched non-starter junction arm or open BackwardNode!
            if (!best.HasValue)
            {
                var starterOpenFwd = new List<(Road Rd, INode Node, Vector3 Pos, Vector2 Dir, int Lanes)>();
                foreach (var rd in graph.CreatedOsmRoads)
                {
                    if (!starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                    if (rd.ForwardNode.ForwardItem is not null || rd.ForwardNode.BackwardItem is not Road) continue;
                    if (reservedStarterNodeUids is not null && reservedStarterNodeUids.Contains(rd.ForwardNode.Uid)) continue;
                    var d = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                    if (d.LengthSquared() < 1e-4f) continue;
                    starterOpenFwd.Add((rd, rd.ForwardNode, rd.ForwardNode.Position, Vector2.Normalize(d), GetRoadLaneCount(rd.RoadType.ToString())));
                }

                foreach (var so in starterOpenFwd)
                {
                    foreach (var tj in graph.AllPlacedJunctions)
                    {
                        if (starterComponent.Contains(tj.Prefab.Uid) || !graph.Map.MapItems.ContainsKey(tj.Prefab.Uid)) continue;
                        if (!tj.Prefab.Nodes.Any(n => n.BackwardItem is Road || n.ForwardItem is Road)) continue;
                        for (ushort tArm = 0; tArm < tj.Prefab.Nodes.Count; tArm++)
                        {
                            if (tj.UsedNodes.Contains(tArm)) continue;
                            if (tj.GetArmLaneCount(tArm) != so.Lanes) continue;
                            var tn = tj.Prefab.Nodes[tArm];
                            var isFree = (tn.BackwardItem is null && ReferenceEquals(tn.ForwardItem, tj.Prefab))
                                || (tn.ForwardItem is null && ReferenceEquals(tn.BackwardItem, tj.Prefab));
                            if (!isFree) continue;
                            var tOut = GetJunctionArmOutwardDir(tj, tArm);
                            var delta = new Vector2(tn.Position.X - so.Pos.X, tn.Position.Z - so.Pos.Z);
                            var dist = delta.Length();
                            if (dist < 18f || dist > maxDistM) continue;
                            var dir = delta / dist;
                            if (Vector2.Dot(dir, so.Dir) < 0.30f || Vector2.Dot(-dir, tOut) < 0.28f) continue;
                            if (MathF.Abs(tn.Position.Y - so.Pos.Y) / dist > 0.10f) continue;
                            if (WouldBridgeCrossRoadOrYard(new Vector2(so.Pos.X, so.Pos.Z), new Vector2(tn.Position.X, tn.Position.Z), so.Rd.Uid, tj.Prefab.Uid))
                                continue;
                            var score = 800f - dist;
                            if (!best.HasValue || score > best.Value.Score)
                                best = (null, 0, so.Node, true, so.Pos, tj, tArm, null, tn.Position, so.Lanes, score);
                        }
                    }

                    foreach (var rd in graph.CreatedOsmRoads)
                    {
                        if (starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                        if (rd.Node.BackwardItem is not null || rd.Node.ForwardItem is not Road) continue;
                        if (GetRoadLaneCount(rd.RoadType.ToString()) != so.Lanes) continue;
                        var tn = rd.Node;
                        var rdDir = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                        if (rdDir.LengthSquared() < 1e-4f) continue;
                        rdDir = Vector2.Normalize(rdDir);
                        var delta = new Vector2(tn.Position.X - so.Pos.X, tn.Position.Z - so.Pos.Z);
                        var dist = delta.Length();
                        if (dist < 18f || dist > maxDistM) continue;
                        var dir = delta / dist;
                        if (Vector2.Dot(dir, so.Dir) < 0.30f || Vector2.Dot(dir, rdDir) < 0.30f) continue;
                        if (MathF.Abs(tn.Position.Y - so.Pos.Y) / dist > 0.10f) continue;
                        if (WouldBridgeCrossRoadOrYard(new Vector2(so.Pos.X, so.Pos.Z), new Vector2(tn.Position.X, tn.Position.Z), so.Rd.Uid, rd.Uid))
                            continue;
                        var score = 650f - dist;
                        if (!best.HasValue || score > best.Value.Score)
                            best = (null, 0, so.Node, true, so.Pos, null, 0, tn, tn.Position, so.Lanes, score);
                    }
                }

                // Fallback 2b (Mega-City One-Way CBD Bridging): bridge a lane-matched non-starter open ForwardNode
                // directly INTO a starter open BackwardNode (pulls in one-way avenues pointing toward the starter network!)
                if (!best.HasValue)
                {
                    var starterOpenBwd = new List<(Road Rd, INode Node, Vector3 Pos, Vector2 Dir, int Lanes)>();
                    foreach (var rd in graph.CreatedOsmRoads)
                    {
                        if (!starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                        if (rd.Node.BackwardItem is not null || rd.Node.ForwardItem is not Road) continue;
                        if (reservedStarterNodeUids is not null && reservedStarterNodeUids.Contains(rd.Node.Uid)) continue;
                        var d = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                        if (d.LengthSquared() < 1e-4f) continue;
                        starterOpenBwd.Add((rd, rd.Node, rd.Node.Position, Vector2.Normalize(d), GetRoadLaneCount(rd.RoadType.ToString())));
                    }

                    foreach (var sb in starterOpenBwd)
                    {
                        foreach (var rd in graph.CreatedOsmRoads)
                        {
                            if (starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                            if (rd.ForwardNode.ForwardItem is not null || rd.ForwardNode.BackwardItem is not Road) continue;
                            if (GetRoadLaneCount(rd.RoadType.ToString()) != sb.Lanes) continue;
                            var fn = rd.ForwardNode;
                            var rdDir = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                            if (rdDir.LengthSquared() < 1e-4f) continue;
                            rdDir = Vector2.Normalize(rdDir);
                            var delta = new Vector2(sb.Pos.X - fn.Position.X, sb.Pos.Z - fn.Position.Z);
                            var dist = delta.Length();
                            if (dist < 18f || dist > maxDistM) continue;
                            var dir = delta / dist;
                            if (Vector2.Dot(dir, rdDir) < 0.30f || Vector2.Dot(dir, sb.Dir) < 0.30f) continue;
                            if (MathF.Abs(sb.Pos.Y - fn.Position.Y) / dist > 0.10f) continue;
                            if (WouldBridgeCrossRoadOrYard(new Vector2(fn.Position.X, fn.Position.Z), new Vector2(sb.Pos.X, sb.Pos.Z), rd.Uid, sb.Rd.Uid))
                                continue;
                            var score = 620f - dist;
                            if (!best.HasValue || score > best.Value.Score)
                                best = (null, 0, fn, true, fn.Position, null, 0, sb.Node, sb.Pos, sb.Lanes, score);
                        }
                    }
                }
            }

            if (!best.HasValue)
            {
                // Fallback 3: Cross-lane Highway & CBD Boulevard On-Ramp Bridge via mod_ger_8 (Node[0]=1-lane, Node[1]=2-lane)!
                // Bridges BOTH:
                //  - 1-lane starter arms / open 1-lane road ends -> 2-lane non-starter junction arms OR open 2-lane road starts
                //  - 2-lane starter arms -> 1-lane non-starter free non-origin junction arms
                // This unlocks dense 4-lane CBD avenue grids (e.g. São Paulo, Sydney, Tokyo, New York) from 1-lane starter hubs!
                if (AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabFork2To1, out var forkPpd, out var forkPmd)
                    && forkPpd is not null && forkPpd.Nodes.Count >= 2)
                {
                    var forkSpan = Vector3.Distance(forkPpd.Nodes[0].Position, forkPpd.Nodes[1].Position);
                    var maxCrossDist = MathF.Max(maxDistM, 440f);
                    var bridgedHighway = false;

                    // Case 3A/3B/3D: 1-lane starter side (junction arm OR open ForwardNode) -> 2-lane non-starter (junction arm OR open BackwardNode)
                    var oneLaneStarterArms = starterArms.Where(a => a.Lanes == 1).ToList();
                    var oneLaneStarterOpen = new List<(Road Rd, INode Node, Vector3 Pos, Vector2 OutDir)>();
                    foreach (var rd in graph.CreatedOsmRoads)
                    {
                        if (!starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                        if (GetRoadLaneCount(rd.RoadType.ToString()) != 1) continue;
                        if (rd.ForwardNode.ForwardItem is not null || rd.ForwardNode.BackwardItem is not Road) continue;
                        var d = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                        if (d.LengthSquared() < 1e-4f) continue;
                        oneLaneStarterOpen.Add((rd, rd.ForwardNode, rd.ForwardNode.Position, Vector2.Normalize(d)));
                    }

                    (PlacedJunction? SJ, ushort SArm, INode? SOpen, ulong SUid, Vector3 SPos, PlacedJunction? TJ, ushort TArm, INode? TNode, ulong TUid, Vector3 TPos, float Dist, bool ReverseTwoToOne)? bestRamp = null;

                    void ConsiderOneToTwo(PlacedJunction? sj, ushort sArm, INode? sOpen, ulong sUid, Vector3 sPos, Vector2 sOut,
                        PlacedJunction? tj, ushort tArm, INode? tNode, ulong tUid, Vector3 tPos, Vector2 tInDir)
                    {
                        var delta = new Vector2(tPos.X - sPos.X, tPos.Z - sPos.Z);
                        var dist = delta.Length();
                        if (dist < forkSpan + 32f || dist > maxCrossDist) return;
                        var dir = delta / dist;
                        if (Vector2.Dot(dir, sOut) < 0.22f || Vector2.Dot(dir, tInDir) < 0.20f) return;
                        // Validate actual connector ramp grade excluding the flat transition prefab span!
                        if (MathF.Abs(tPos.Y - sPos.Y) / MathF.Max(16f, dist - forkSpan) > 0.10f) return;
                        if (WouldBridgeCrossRoadOrYard(new Vector2(sPos.X, sPos.Z), new Vector2(tPos.X, tPos.Z), sUid, tUid))
                            return;
                        if (!bestRamp.HasValue || dist < bestRamp.Value.Dist)
                            bestRamp = (sj, sArm, sOpen, sUid, sPos, tj, tArm, tNode, tUid, tPos, dist, false);
                    }

                    // 3A: 1-lane starter arm/open -> 2-lane non-starter FREE junction arm (dense 2x2 CBD grids!)
                    foreach (var tj in graph.AllPlacedJunctions)
                    {
                        if (starterComponent.Contains(tj.Prefab.Uid) || !graph.Map.MapItems.ContainsKey(tj.Prefab.Uid)) continue;
                        if (!tj.Prefab.Nodes.Any(n => n.BackwardItem is Road || n.ForwardItem is Road)) continue;
                        for (ushort tArm = 0; tArm < tj.Prefab.Nodes.Count; tArm++)
                        {
                            if (tj.UsedNodes.Contains(tArm) || tj.GetArmLaneCount(tArm) != 2) continue;
                            var tn = tj.Prefab.Nodes[tArm];
                            var isFree = (tn.BackwardItem is null && ReferenceEquals(tn.ForwardItem, tj.Prefab))
                                || (tn.ForwardItem is null && ReferenceEquals(tn.BackwardItem, tj.Prefab));
                            if (!isFree) continue;
                            var tInDir = -GetJunctionArmOutwardDir(tj, tArm);
                            foreach (var sa in oneLaneStarterArms)
                                ConsiderOneToTwo(sa.J, sa.ArmIdx, null, sa.J.Prefab.Uid, sa.Pos, sa.OutDir, tj, tArm, null, tj.Prefab.Uid, tn.Position, tInDir);
                            foreach (var so in oneLaneStarterOpen)
                                ConsiderOneToTwo(null, 0, so.Node, so.Rd.Uid, so.Pos, so.OutDir, tj, tArm, null, tj.Prefab.Uid, tn.Position, tInDir);
                        }
                    }

                    // 3B: 1-lane starter arm/open -> 2-lane non-starter open BackwardNode (open motorways/boulevards)
                    foreach (var rd in graph.CreatedOsmRoads)
                    {
                        if (starterComponent.Contains(rd.Uid) || !graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
                        if (GetRoadLaneCount(rd.RoadType.ToString()) != 2) continue;
                        if (rd.Node.BackwardItem is not null || rd.Node.ForwardItem is not Road) continue;
                        var tn = rd.Node;
                        var rdDir = new Vector2(rd.ForwardNode.Position.X - rd.Node.Position.X, rd.ForwardNode.Position.Z - rd.Node.Position.Z);
                        if (rdDir.LengthSquared() < 1e-4f) continue;
                        rdDir = Vector2.Normalize(rdDir);
                        foreach (var sa in oneLaneStarterArms)
                            ConsiderOneToTwo(sa.J, sa.ArmIdx, null, sa.J.Prefab.Uid, sa.Pos, sa.OutDir, null, 0, tn, rd.Uid, tn.Position, rdDir);
                        foreach (var so in oneLaneStarterOpen)
                            ConsiderOneToTwo(null, 0, so.Node, so.Rd.Uid, so.Pos, so.OutDir, null, 0, tn, rd.Uid, tn.Position, rdDir);
                    }

                    // 3C: 2-lane starter arm -> 1-lane non-starter FREE non-origin junction arm (reverse taper!)
                    var twoLaneStarterArms = starterArms.Where(a => a.Lanes == 2).ToList();
                    if (!bestRamp.HasValue && twoLaneStarterArms.Count > 0)
                    {
                        foreach (var tj in graph.AllPlacedJunctions)
                        {
                            if (starterComponent.Contains(tj.Prefab.Uid) || !graph.Map.MapItems.ContainsKey(tj.Prefab.Uid)) continue;
                            if (!tj.Prefab.Nodes.Any(n => n.BackwardItem is Road || n.ForwardItem is Road)) continue;
                            foreach (var tArm in GetFreeNonOriginNodes(tj, requiredLaneCount: 1))
                            {
                                var tn = tj.Prefab.Nodes[tArm];
                                var tOut = GetJunctionArmOutwardDir(tj, tArm);
                                foreach (var sa in twoLaneStarterArms)
                                {
                                    var delta = new Vector2(sa.Pos.X - tn.Position.X, sa.Pos.Z - tn.Position.Z);
                                    var dist = delta.Length();
                                    if (dist < forkSpan + 32f || dist > maxCrossDist) continue;
                                    var dir = delta / dist;
                                    if (Vector2.Dot(dir, tOut) < 0.22f || Vector2.Dot(-dir, sa.OutDir) < 0.22f) continue;
                                    if (MathF.Abs(sa.Pos.Y - tn.Position.Y) / dist > 0.10f) continue;
                                    if (WouldBridgeCrossRoadOrYard(new Vector2(sa.Pos.X, sa.Pos.Z), new Vector2(tn.Position.X, tn.Position.Z), sa.J.Prefab.Uid, tj.Prefab.Uid))
                                        continue;
                                    if (!bestRamp.HasValue || dist < bestRamp.Value.Dist)
                                        bestRamp = (sa.J, sa.ArmIdx, null, sa.J.Prefab.Uid, sa.Pos, tj, tArm, null, tj.Prefab.Uid, tn.Position, dist, true);
                                }
                            }
                        }
                    }

                    if (bestRamp.HasValue)
                    {
                        var br = bestRamp.Value;
                        var halfSpan = forkSpan * 0.5f;
                        var mid = (br.SPos + br.TPos) * 0.5f;
                        // For normal 1->2: fork faces SPos -> TPos (Node[0]=1L faces SPos, Node[1]=2L faces TPos).
                        // For reverse 2->1: fork faces TPos -> SPos (Node[0]=1L faces TPos, Node[1]=2L faces SPos).
                        var dir2D = br.ReverseTwoToOne
                            ? Vector2.Normalize(new Vector2(br.SPos.X - br.TPos.X, br.SPos.Z - br.TPos.Z))
                            : Vector2.Normalize(new Vector2(br.TPos.X - br.SPos.X, br.TPos.Z - br.SPos.Z));
                        var forkYaw = ComputePrefabYawForNode0(forkPpd.Nodes[0].Direction, dir2D);
                        var forkNode0Pos = new Vector3(mid.X - dir2D.X * halfSpan, mid.Y, mid.Z - dir2D.Y * halfSpan);
                        var forkPf = Prefab.Add(graph.Map, forkNode0Pos, graph.Assets.PrefabFork2To1!.Token, forkPpd, forkPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, forkYaw));
                        Road? ramp1 = null;
                        Road? ramp2 = null;
                        try
                        {
                            if (!br.ReverseTwoToOne)
                            {
                                if (br.SJ is not null)
                                {
                                    ramp1 = br.SJ.Prefab.AppendRoad(br.SArm, forkPf.Nodes[0].Position, bridgeRoadLook, 12f, 12f);
                                }
                                else
                                {
                                    ramp1 = Road.Add(graph.Map, br.SPos, forkPf.Nodes[0].Position, bridgeRoadLook, 12f, 12f);
                                    ramp1.Node.Merge(br.SOpen!);
                                }
                                ConfigureRoadSegment(ramp1, "primary_link", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                                forkPf.Attach(0, ramp1.ForwardNode);

                                ramp2 = forkPf.AppendRoad(1, br.TPos, boulevardLook, 14f, 14f);
                                ConfigureRoadSegment(ramp2, "primary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                                if (br.TJ is not null)
                                {
                                    br.TJ.Prefab.Attach(br.TArm, ramp2.ForwardNode);
                                    br.TJ.UsedNodes.Add(br.TArm);
                                }
                                else
                                {
                                    br.TNode!.Merge(ramp2.ForwardNode);
                                }
                                if (br.SJ is not null) br.SJ.UsedNodes.Add(br.SArm);
                            }
                            else
                            {
                                // Reverse 2->1: tJ (non-origin 1L arm) -> forkPf.Nodes[0], forkPf.Nodes[1] -> sJ (2L arm)!
                                ramp1 = br.TJ!.Prefab.AppendRoad(br.TArm, forkPf.Nodes[0].Position, bridgeRoadLook, 12f, 12f);
                                ConfigureRoadSegment(ramp1, "primary_link", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                                forkPf.Attach(0, ramp1.ForwardNode);

                                ramp2 = forkPf.AppendRoad(1, br.SPos, boulevardLook, 14f, 14f);
                                ConfigureRoadSegment(ramp2, "primary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                                br.SJ!.Prefab.Attach(br.SArm, ramp2.ForwardNode);
                                br.SJ.UsedNodes.Add(br.SArm);
                                br.TJ.UsedNodes.Add(br.TArm);
                            }

                            graph.CreatedOsmRoads.Add(ramp1);
                            graph.CreatedOsmRoads.Add(ramp2);
                            graph.OsmRoadUids.Add(ramp1.Uid);
                            graph.OsmRoadUids.Add(ramp2.Uid);
                            graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(br.SPos.X, br.SPos.Z), new Vector2(br.TPos.X, br.TPos.Z), true));
                            ReservePrefabClearance(graph.ReservedZones, forkNode0Pos, forkPpd, forkYaw, halfSpan + 16f);
                            attachments += 4;
                            addedRoads += 2;
                            foreach (var uid in GetConnectedComponentOf(ramp1))
                                starterComponent.Add(uid);
                            foreach (var uid in GetConnectedComponentOf(ramp2))
                                starterComponent.Add(uid);
                            bridgedHighway = true;
                        }
                        catch
                        {
                            if (ramp2 is not null) try { graph.Map.Delete(ramp2); } catch { }
                            if (ramp1 is not null) try { graph.Map.Delete(ramp1); } catch { }
                            try { graph.Map.Delete(forkPf); } catch { }
                        }
                    }
                    if (bridgedHighway) continue;
                }
                break;
            }

            var b = best.Value;
            var useLook = b.Lanes switch
            {
                >= 3 => motorway3Look,
                2 => boulevardLook,
                _ => bridgeRoadLook,
            };
            try
            {
                Road conn;
                if (b.SJ is not null)
                {
                    conn = b.SJ.Prefab.AppendRoad(b.SArm, b.TPos, useLook, 14f, 14f);
                    b.SJ.UsedNodes.Add(b.SArm);
                }
                else
                {
                    conn = Road.Add(graph.Map, b.SPos, b.TPos, useLook, 14f, 14f);
                    conn.Node.Merge(b.SOpenNode!);
                }

                ConfigureRoadSegment(conn, "secondary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                if (b.TJ is not null)
                {
                    b.TJ.Prefab.Attach(b.TArm, conn.ForwardNode);
                    b.TJ.UsedNodes.Add(b.TArm);
                }
                else if (b.TNode is not null)
                {
                    b.TNode.Merge(conn.ForwardNode);
                }

                graph.CreatedOsmRoads.Add(conn);
                graph.OsmRoadUids.Add(conn.Uid);
                graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(b.SPos.X, b.SPos.Z), new Vector2(b.TPos.X, b.TPos.Z), false));
                attachments += 2;
                addedRoads++;

                foreach (var uid in GetConnectedComponentOf(conn))
                    starterComponent.Add(uid);
            }
            catch
            {
                if (b.SJ is not null) b.SJ.UsedNodes.Add(b.SArm);
            }
        }

        return (attachments, addedRoads);
    }

    /// <summary>
    /// Removes floating unattached junction prefabs and ALL unreachable disconnected road islands
    /// not connected to the playable Starter Hub component (when the starter component has >= 8 roads),
    /// ensuring 100% of roads on the GPS and World Map are linked and drivable with zero orphan stubs.
    /// </summary>
    private static int PruneUnlinkedCrossingOrphanRoads(RoadGraphState graph, HashSet<ulong> starterComponent)
    {
        var removedRoads = 0;

        // 1. Delete completely unattached floating junction prefabs (0 roads connected, 0 slaves)
        var floatingPrefabs = graph.Map.MapItems.Values.OfType<Prefab>()
            .Where(p => p.SlaveItems.Count == 0
                && IsJunctionPrefabToken(p.Model.ToString())
                && !p.Nodes.Any(n => (n.BackwardItem is Road) || (n.ForwardItem is Road)))
            .ToList();
        foreach (var fp in floatingPrefabs)
        {
            graph.Map.Delete(fp);
        }

        if (starterComponent.Count == 0) return 0;

        var starterRoadCount = starterComponent.Count(uid =>
            graph.Map.MapItems.TryGetValue(uid, out var it) && it is Road);
        // Only prune to the single playable connected component when we have a real starter road network
        if (starterRoadCount < 6) return 0;

        var roadsToDelete = graph.Map.MapItems.Values.OfType<Road>()
            .Where(r => !starterComponent.Contains(r.Uid))
            .ToList();

        foreach (var rd in roadsToDelete)
        {
            if (!graph.Map.MapItems.ContainsKey(rd.Uid)) continue;
            graph.Map.Delete(rd);
            graph.CreatedOsmRoads.Remove(rd);
            graph.OsmRoadUids.Remove(rd.Uid);
            removedRoads++;
        }

        // Delete any non-starter orphan junction or fuel prefabs left behind
        var emptyAfter = graph.Map.MapItems.Values.OfType<Prefab>()
            .Where(p => !starterComponent.Contains(p.Uid)
                && ((p.SlaveItems.Count == 0 && IsJunctionPrefabToken(p.Model.ToString()))
                    || (!p.Nodes.Any(n => n.BackwardItem is Road || n.ForwardItem is Road)
                        && !p.SlaveItems.OfType<Garage>().Any()
                        && !p.SlaveItems.OfType<Company>().Any())))
            .ToList();
        foreach (var ep in emptyAfter)
        {
            graph.Map.Delete(ep);
        }

        return removedRoads;
    }

    /// <summary>
    /// Extends a connected arterial spur from a free non-origin arm of an existing junction
    /// in the starter component to a fresh Cross4 junction, guaranteeing connected company depot
    /// placement even on tiny or short-segment maps.
    /// </summary>
    private static (PlacedJunction Junction, List<ushort> SideNodes, int Attachments, int AddedRoads)?
        TryExtendConnectedSpur(
            RoadGraphState graph,
            HashSet<ulong> starterComponent,
            CityRecord city,
            string spurRoadLook,
            float spurLengthM = 160f)
    {
        var cross4Asset = graph.Cross4Asset;
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, cross4Asset, out var crossPpd, out var crossPmd)
            || crossPpd is null)
            return null;

        var pair = FindOppositeNodePair(crossPpd);
        if (!pair.HasValue || pair.Value.InIdx != 0) return null;

        foreach (var j in graph.AllPlacedJunctions)
        {
            if (starterComponent.Count > 0 && !starterComponent.Contains(j.Prefab.Uid)) continue;
            var freeArms = GetFreeNonOriginNodes(j, requiredLaneCount: 1);
            if (freeArms.Count == 0) continue;

            foreach (var armIdx in freeArms)
            {
                var lot = TryComputeDryLotPosAlongArm(
                    graph, j, armIdx, city.Tile, city.OffX, city.OffZ, [spurLengthM, spurLengthM * 0.75f, spurLengthM * 1.25f], checkClearZones: true);
                if (!lot.HasValue) continue;

                var outDir = lot.Value.OutDir2D;
                var center2D = lot.Value.LotPos2D;
                var cy = SampleElevAtWorld(city.Tile, center2D.X, center2D.Y, city.OffX, city.OffZ, city.Y);
                var spanHalf = 0.5f * Vector3.Distance(crossPpd.Nodes[pair.Value.InIdx].Position, crossPpd.Nodes[pair.Value.OutIdx].Position);
                var crossYaw = ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, outDir);
                var node0Pos = new Vector3(center2D.X - outDir.X * spanHalf, cy, center2D.Y - outDir.Y * spanHalf);
                var cross = Prefab.Add(graph.Map, node0Pos, cross4Asset!.Token, crossPpd, crossPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw));
                var placed = new PlacedJunction(center2D, cross, crossPpd, crossYaw);

                try
                {
                    var spur = j.Prefab.AppendRoad(armIdx, cross.Nodes[pair.Value.InIdx].Position, spurRoadLook, 14f, 14f);
                    ConfigureRoadSegment(spur, "secondary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                    cross.Attach((ushort)pair.Value.InIdx, spur.ForwardNode);
                    j.UsedNodes.Add(armIdx);
                    placed.UsedNodes.Add((ushort)pair.Value.InIdx);

                    graph.AllPlacedJunctions.Add(placed);
                    graph.CreatedOsmRoads.Add(spur);
                    graph.OsmRoadUids.Add(spur.Uid);
                    starterComponent.Add(spur.Uid);
                    starterComponent.Add(cross.Uid);
                    ReservePrefabClearance(graph.ReservedZones, node0Pos, crossPpd, crossYaw, 45f);
                    graph.AllRoadSegments2D.Add(new RoadSeg2D(
                        new Vector2(spur.Node.Position.X, spur.Node.Position.Z),
                        new Vector2(spur.ForwardNode.Position.X, spur.ForwardNode.Position.Z),
                        false));
                    graph.Bounds.Include(center2D.X, center2D.Y);
                    return (placed, pair.Value.SideNodes, 2, 1);
                }
                catch
                {
                    graph.Map.Delete(cross);
                }
            }
        }
        return null;
    }

    private static (PlacedJunction Junction, List<ushort> SideNodes, int Attachments, int AddedRoads)?
        TryExtendTwoToOneTransitionSpur(
            RoadGraphState graph,
            HashSet<ulong> starterComponent,
            CityRecord city,
            string twoLaneLook,
            float spurLengthM = 160f)
    {
        if (GetRoadLaneCount(twoLaneLook) != 2) return null;
        var transAsset = graph.Assets.PrefabCross2x1_3;
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, transAsset, out var transPpd, out var transPmd)
            || transPpd is null)
            return null;

        var pair = FindOppositeNodePair(transPpd);
        if (!pair.HasValue || pair.Value.InIdx != 0) return null;
        var transLanes = ComputePrefabNodeLaneCounts(transPpd);
        if (transLanes.Length <= pair.Value.OutIdx || transLanes[0] != 2) return null;
        var oneLaneSides = pair.Value.SideNodes
            .Where(s => s < transLanes.Length && transLanes[s] == 1)
            .ToList();
        if (oneLaneSides.Count == 0) return null;

        foreach (var j in graph.AllPlacedJunctions)
        {
            if (starterComponent.Count > 0 && !starterComponent.Contains(j.Prefab.Uid)) continue;
            var freeArms = GetFreeNonOriginNodes(j, requiredLaneCount: 2);
            if (freeArms.Count == 0) continue;

            foreach (var armIdx in freeArms)
            {
                var lot = TryComputeDryLotPosAlongArm(
                    graph, j, armIdx, city.Tile, city.OffX, city.OffZ, [spurLengthM, spurLengthM * 0.75f, spurLengthM * 1.25f], checkClearZones: true)
                    ?? TryComputeDryLotPosAlongArm(
                        graph, j, armIdx, city.Tile, city.OffX, city.OffZ, [spurLengthM, spurLengthM * 0.75f, spurLengthM * 1.25f], checkClearZones: false);
                if (!lot.HasValue) continue;

                var outDir = lot.Value.OutDir2D;
                var center2D = lot.Value.LotPos2D;
                var cy = SampleElevAtWorld(city.Tile, center2D.X, center2D.Y, city.OffX, city.OffZ, city.Y);
                var spanHalf = 0.5f * Vector3.Distance(transPpd.Nodes[pair.Value.InIdx].Position, transPpd.Nodes[pair.Value.OutIdx].Position);
                var crossYaw = ComputePrefabYawForNode0(transPpd.Nodes[pair.Value.InIdx].Direction, outDir);
                var node0Pos = new Vector3(center2D.X - outDir.X * spanHalf, cy, center2D.Y - outDir.Y * spanHalf);
                var cross = Prefab.Add(graph.Map, node0Pos, transAsset!.Token, transPpd, transPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw));
                var placed = new PlacedJunction(center2D, cross, transPpd, crossYaw, transLanes);

                try
                {
                    var spur = j.Prefab.AppendRoad(armIdx, cross.Nodes[pair.Value.InIdx].Position, twoLaneLook, 14f, 14f);
                    ConfigureRoadSegment(spur, "primary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                    cross.Attach((ushort)pair.Value.InIdx, spur.ForwardNode);
                    j.UsedNodes.Add(armIdx);
                    placed.UsedNodes.Add((ushort)pair.Value.InIdx);

                    graph.AllPlacedJunctions.Add(placed);
                    graph.CreatedOsmRoads.Add(spur);
                    graph.OsmRoadUids.Add(spur.Uid);
                    starterComponent.Add(spur.Uid);
                    starterComponent.Add(cross.Uid);
                    ReservePrefabClearance(graph.ReservedZones, node0Pos, transPpd, crossYaw, 45f);
                    graph.AllRoadSegments2D.Add(new RoadSeg2D(
                        new Vector2(spur.Node.Position.X, spur.Node.Position.Z),
                        new Vector2(spur.ForwardNode.Position.X, spur.ForwardNode.Position.Z),
                        true));
                    graph.Bounds.Include(center2D.X, center2D.Y);
                    return (placed, oneLaneSides, 2, 1);
                }
                catch
                {
                    graph.Map.Delete(cross);
                }
            }
        }
        return null;
    }

    private static (List<CompanyPlacementRecord> Placements, int Attachments, int AddedRoads) PlaceCompanyDepots(
        RoadGraphState graph,
        List<CityRecord> cities,
        HashSet<string> usedCityTokens,
        List<string> companyTokens,
        string primaryRoadLook,
        string accessRoadLook,
        byte defaultCountryId,
        HashSet<ulong> starterComponent,
        PlacedJunction? hubJunction,
        Vector3? starterGaragePos,
        string? partTag = null)
    {
        var placements = new List<CompanyPlacementRecord>();
        var attachments = 0;
        var addedRoads = 0;

        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabCompany, out var ppd, out var pmd) || ppd is null)
            return (placements, 0, 0);

        var prefabTok = graph.Assets.PrefabCompany!.Token;
        var compAttachNode = GetCompanyAttachNode(prefabTok, ppd);

        (Prefab Prefab, Vector3 EntrancePos, float Yaw) CreateCompanyAtEntrance(Vector2 entrance2D, Vector2 outDir2D, TileVectorsDto tile, float offX, float offZ, Vector3 armPos)
        {
            var (entTile, entOffX, entOffZ) = graph.ResolveTileForWorld(entrance2D, tile, offX, offZ);
            var rawEntY = SampleElevAtWorld(entTile, entrance2D.X, entrance2D.Y, entOffX, entOffZ, armPos.Y);
            var body2D = entrance2D + outDir2D * 32f;
            var (bodyTile, bodyOffX, bodyOffZ) = graph.ResolveTileForWorld(body2D, entTile, entOffX, entOffZ);
            var rawBodyY = SampleElevAtWorld(bodyTile, body2D.X, body2D.Y, bodyOffX, bodyOffZ, rawEntY);
            var drivewayLen = Vector2.Distance(new Vector2(armPos.X, armPos.Z), entrance2D);
            var maxGradeDelta = Math.Clamp(drivewayLen * 0.055f, 1.5f, 4.5f);
            var dy = Math.Clamp(MathF.Min(rawEntY, rawBodyY), armPos.Y - maxGradeDelta, armPos.Y + MathF.Min(2.5f, maxGradeDelta));
            var entrancePos = new Vector3(entrance2D.X, dy, entrance2D.Y);
            var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, outDir2D) : 0f;
            var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            var node0Pos = compAttachNode > 0 && compAttachNode < ppd.Nodes.Count
                ? entrancePos - Vector3.Transform(ComputeTruckLibLocalNodeOffset(ppd, compAttachNode), rot)
                : entrancePos;
            var pf = Prefab.Add(graph.Map, node0Pos, prefabTok, ppd, pmd, rot);
            return (pf, entrancePos, yaw);
        }

        var avoidPositions = new List<Vector2>();
        if (starterGaragePos.HasValue)
            avoidPositions.Add(new Vector2(starterGaragePos.Value.X, starterGaragePos.Value.Z));

        var usedPairs = new HashSet<(string Company, string City)>();
        var targetCount = Math.Clamp(Math.Max(2, cities.Count), 2, 4);

        for (var idx = 0; idx < targetCount; idx++)
        {
            var isSynthSecondCity = idx >= cities.Count;
            var baseCity = idx < cities.Count ? cities[idx] : cities[0];

            // Pick a distinct company token for this city so (company, city) is ALWAYS unique
            var companyToken = companyTokens[idx % companyTokens.Count];
            if (!isSynthSecondCity && usedPairs.Contains((companyToken, baseCity.Token)))
            {
                var alt = companyTokens.FirstOrDefault(t => !usedPairs.Contains((t, baseCity.Token)));
                if (alt is null) continue;
                companyToken = alt;
            }

            // Spread depot #2+ toward the far end of the starter component (>= 1.1km away when available!)
            // so inter-depot routes exceed ETS2's 1 km Freight Market / Quick Job minimum distance threshold!
            Vector2 desired;
            if (idx == 0)
            {
                desired = new Vector2(baseCity.X + 220f, baseCity.Z + 120f);
            }
            else
            {
                // Pick the farthest road midpoint inside starterComponent from all already-placed depots/garage
                Vector2? farthestPt = null;
                var bestMinD2 = -1f;
                foreach (var rd in graph.CreatedOsmRoads)
                {
                    if (starterComponent.Count > 0 && !starterComponent.Contains(rd.Uid)) continue;
                    var mid = (rd.Node.Position + rd.ForwardNode.Position) * 0.5f;
                    var m2 = new Vector2(mid.X, mid.Z);
                    var minD2 = avoidPositions.Count > 0
                        ? avoidPositions.Min(ap => Vector2.DistanceSquared(ap, m2))
                        : Vector2.DistanceSquared(new Vector2(baseCity.X, baseCity.Z), m2);
                    if (minD2 > bestMinD2)
                    {
                        bestMinD2 = minD2;
                        farthestPt = m2;
                    }
                }
                desired = farthestPt ?? (!isSynthSecondCity
                    ? new Vector2(baseCity.X + 160f, baseCity.Z - 140f)
                    : new Vector2(baseCity.X - 360f, baseCity.Z - 260f));
            }

            var minSep = idx == 0 ? 110f : 1050f;
            var placedThis = false;
            Vector3 placedPos = Vector3.Zero;
            Prefab? placedPrefab = null;

            // Option A: Reuse a free non-origin arm on an existing junction inside starterComponent,
            // scanning ALL eligible junctions for a strictly grounded & road-clear yard before falling back!
            var existingCandidates = FindConnectedJunctionsWithFreeArms(graph, desired, maxDist: 900f, minFreeArms: 1, requiredComponent: starterComponent, avoidPositions: avoidPositions, minAvoidDist: minSep);
            if (existingCandidates.Count == 0 && idx > 0)
                existingCandidates = FindConnectedJunctionsWithFreeArms(graph, desired, maxDist: 1600f, minFreeArms: 1, requiredComponent: starterComponent, avoidPositions: avoidPositions, minAvoidDist: 650f);
            if (existingCandidates.Count == 0 && idx == 0)
                existingCandidates = FindConnectedJunctionsWithFreeArms(graph, desired, maxDist: 50_000f, minFreeArms: 1, requiredComponent: starterComponent, avoidPositions: avoidPositions, minAvoidDist: 90f);

            foreach (var (candJunc, candArms) in existingCandidates)
            {
                if (placedThis) break;
                foreach (var armIdx in candArms)
                {
                    var armPos = candJunc.Prefab.Nodes[armIdx].Position;
                    var lot = TryComputeDryLotPosAlongArm(
                        graph, candJunc, armIdx, baseCity.Tile, baseCity.OffX, baseCity.OffZ,
                        [75f, 95f, 115f, 60f],
                        strictGroundedOnly: true);
                    if (!lot.HasValue) continue;
                    var (prefab, pos, yaw) = CreateCompanyAtEntrance(lot.Value.LotPos2D, lot.Value.OutDir2D, baseCity.Tile, baseCity.OffX, baseCity.OffZ, armPos);
                    if (ConnectChildPrefabToJunctionArm(graph, candJunc, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds, childNodeIdx: compAttachNode))
                    {
                        ReserveCompanyYardClearance(graph.ReservedZones, prefab.Nodes[0].Position, pos, ppd, yaw, 60f);
                        graph.Bounds.Include(pos.X, pos.Z);
                        starterComponent.Add(prefab.Uid);
                        placedPrefab = prefab;
                        placedPos = pos;
                        attachments += att;
                        addedRoads += rds;
                        placedThis = true;
                        break;
                    }
                    graph.Map.Delete(prefab);
                }
            }

            // Option B: Split a road segment INSIDE starterComponent with a Cross4 junction and attach depot.
            // Try up to 4 candidate road locations for a strictly grounded, road-clear side arm BEFORE relaxing!
            if (!placedThis)
            {
                var rejectedSplits = new List<Vector2>(avoidPositions);
                (PlacedJunction Junction, List<ushort> SideNodes, int Attachments, int AddedRoads)? fallbackSplit = null;
                for (var attempt = 0; attempt < 4 && !placedThis; attempt++)
                {
                    var split = TrySplitRoadWithCrossroad(graph, desired, maxDist: 1600f, requiredComponent: starterComponent, avoidPositions: rejectedSplits, minAvoidDist: attempt == 0 ? minSep : MathF.Max(minSep, 140f))
                        ?? (idx > 0 ? TrySplitRoadWithCrossroad(graph, desired, maxDist: 50_000f, requiredComponent: starterComponent, avoidPositions: rejectedSplits, minAvoidDist: 650f) : null)
                        ?? TrySplitRoadWithCrossroad(graph, desired, maxDist: 50_000f, requiredComponent: starterComponent, avoidPositions: rejectedSplits, minAvoidDist: 220f)
                        ?? TrySplitRoadWithCrossroad(graph, desired, maxDist: 50_000f, requiredComponent: starterComponent, avoidPositions: rejectedSplits, minAvoidDist: 90f)
                        ?? (attempt == 0 ? TrySplitRoadWithCrossroad(graph, desired, maxDist: 50_000f, requiredComponent: starterComponent) : null);
                    if (!split.HasValue) break;

                    attachments += split.Value.Attachments;
                    addedRoads += split.Value.AddedRoads;
                    fallbackSplit ??= split;

                    foreach (var armIdx in split.Value.SideNodes)
                    {
                        var armPos = split.Value.Junction.Prefab.Nodes[armIdx].Position;
                        var lot = TryComputeDryLotPosAlongArm(
                            graph, split.Value.Junction, armIdx, baseCity.Tile, baseCity.OffX, baseCity.OffZ,
                            [75f, 95f, 115f, 60f],
                            strictGroundedOnly: true);
                        if (!lot.HasValue) continue;
                        var (prefab, pos, yaw) = CreateCompanyAtEntrance(lot.Value.LotPos2D, lot.Value.OutDir2D, baseCity.Tile, baseCity.OffX, baseCity.OffZ, armPos);
                        if (ConnectChildPrefabToJunctionArm(graph, split.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds, childNodeIdx: compAttachNode))
                        {
                            ReserveCompanyYardClearance(graph.ReservedZones, prefab.Nodes[0].Position, pos, ppd, yaw, 60f);
                            graph.Bounds.Include(pos.X, pos.Z);
                            starterComponent.Add(prefab.Uid);
                            placedPrefab = prefab;
                            placedPos = pos;
                            attachments += att;
                            addedRoads += rds;
                            placedThis = true;
                            break;
                        }
                        graph.Map.Delete(prefab);
                    }

                    if (!placedThis)
                    {
                        rejectedSplits.Add(split.Value.Junction.Center);
                    }
                }

                if (!placedThis && fallbackSplit.HasValue)
                {
                    foreach (var armIdx in fallbackSplit.Value.SideNodes)
                    {
                        var armPos = fallbackSplit.Value.Junction.Prefab.Nodes[armIdx].Position;
                        var lot = TryComputeDryLotPosAlongArm(
                            graph, fallbackSplit.Value.Junction, armIdx, baseCity.Tile, baseCity.OffX, baseCity.OffZ,
                            [75f, 95f, 115f, 60f],
                            strictGroundedOnly: false);
                        if (!lot.HasValue) continue;
                        var (prefab, pos, yaw) = CreateCompanyAtEntrance(lot.Value.LotPos2D, lot.Value.OutDir2D, baseCity.Tile, baseCity.OffX, baseCity.OffZ, armPos);
                        if (ConnectChildPrefabToJunctionArm(graph, fallbackSplit.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds, childNodeIdx: compAttachNode))
                        {
                            ReserveCompanyYardClearance(graph.ReservedZones, prefab.Nodes[0].Position, pos, ppd, yaw, 60f);
                            graph.Bounds.Include(pos.X, pos.Z);
                            starterComponent.Add(prefab.Uid);
                            placedPrefab = prefab;
                            placedPos = pos;
                            attachments += att;
                            addedRoads += rds;
                            placedThis = true;
                            break;
                        }
                        graph.Map.Delete(prefab);
                    }
                }
            }

            // Option C: Connect directly to an open (degree-1) road endpoint INSIDE starterComponent
            if (!placedThis)
            {
                var open = FindNearestOpenOsmRoadNode(graph, desired, maxDist: 50_000f, requiredComponent: starterComponent, avoidPositions: avoidPositions, minAvoidDist: 80f)
                    ?? FindNearestOpenOsmRoadNode(graph, desired, maxDist: 50_000f, requiredComponent: starterComponent);
                if (open.HasValue)
                {
                    var res = PlaceAndConnectPrefabToOpenRoadNode(
                        graph, graph.Assets.PrefabCompany!, ppd, pmd,
                        open.Value.Node, open.Value.IsForwardEnd,
                        baseCity.Tile, baseCity.OffX, baseCity.OffZ, baseCity.Y,
                        accessRoadLook, "residential", 60f,
                        childNodeIdx: compAttachNode);
                    if (res.HasValue)
                    {
                        starterComponent.Add(res.Value.Prefab.Uid);
                        placedPrefab = res.Value.Prefab;
                        placedPos = res.Value.Pos;
                        attachments += res.Value.Attachments;
                        addedRoads += res.Value.AddedRoads;
                        placedThis = true;
                    }
                }
            }

            // Option D: Extend a connected arterial spur off the starterComponent (guarantees >= 2 reachable depots!)
            if (!placedThis && placements.Count < 2)
            {
                var spur = TryExtendConnectedSpur(graph, starterComponent, baseCity, primaryRoadLook, spurLengthM: 180f);
                if (spur.HasValue)
                {
                    attachments += spur.Value.Attachments;
                    addedRoads += spur.Value.AddedRoads;
                    foreach (var armIdx in spur.Value.SideNodes)
                    {
                        var armPos = spur.Value.Junction.Prefab.Nodes[armIdx].Position;
                        var lot = TryComputeDryLotPosAlongArm(
                            graph, spur.Value.Junction, armIdx, baseCity.Tile, baseCity.OffX, baseCity.OffZ, [75f, 95f, 60f]);
                        if (!lot.HasValue) continue;
                        var (prefab, pos, yaw) = CreateCompanyAtEntrance(lot.Value.LotPos2D, lot.Value.OutDir2D, baseCity.Tile, baseCity.OffX, baseCity.OffZ, armPos);
                        if (ConnectChildPrefabToJunctionArm(graph, spur.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds, childNodeIdx: compAttachNode))
                        {
                            ReserveCompanyYardClearance(graph.ReservedZones, prefab.Nodes[0].Position, pos, ppd, yaw, 60f);
                            graph.Bounds.Include(pos.X, pos.Z);
                            starterComponent.Add(prefab.Uid);
                            placedPrefab = prefab;
                            placedPos = pos;
                            attachments += att;
                            addedRoads += rds;
                            placedThis = true;
                            break;
                        }
                        graph.Map.Delete(prefab);
                    }
                }
            }

            if (placedThis && placedPrefab is not null)
            {
                var cityTok = baseCity.Token;
                if (isSynthSecondCity)
                {
                    // Create a real secondary industrial district city at Depot #2's location so
                    // single-city selections still get full inter-city Freight Market & Quick Jobs!
                    var synthTok = MakeCityToken($"{baseCity.DisplayName}_ind", (ulong)(9000 + idx), usedCityTokens, partTag);
                    var synthCity = new CityRecord(
                        synthTok,
                        $"{baseCity.DisplayName} Industrial",
                        placedPos.X,
                        placedPos.Y,
                        placedPos.Z,
                        1,
                        baseCity.Tile,
                        baseCity.OffX,
                        baseCity.OffZ);
                    cities.Add(synthCity);
                    cityTok = synthTok;
                }

                // Assign CompanyName + CityName on ALL existing PPD-generated Company slave items!
                AssignCompanySlaves(graph.Map, placedPrefab, companyToken, cityTok, placedPos);
                usedPairs.Add((companyToken, cityTok));
                avoidPositions.Add(new Vector2(placedPos.X, placedPos.Z));
                placements.Add(new CompanyPlacementRecord(companyToken, cityTok, prefabTok, placedPos));
            }
        }

        _ = defaultCountryId;
        _ = hubJunction;
        return (placements, attachments, addedRoads);
    }

    private static (int PlacedCount, int Attachments, int AddedRoads) PlaceFuelStations(
        RoadGraphState graph,
        List<FuelCandidate> candidates,
        string accessRoadLook,
        byte defaultCountryId,
        HashSet<ulong> starterComponent)
    {
        var placedCount = 0;
        var attachments = 0;
        var addedRoads = 0;

        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabGasStation, out var gasPpd, out var gasPmd) || gasPpd is null)
            return (0, 0, 0);

        var perTileCount = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        var placedPositions = new List<Vector2>();

        foreach (var cand in candidates)
        {
            var tileId = cand.Tile.TileId;
            perTileCount.TryGetValue(tileId, out var tCount);
            if (tCount >= 6) continue;

            var lx = (float)cand.Prop.X;
            var lz = (float)cand.Prop.Z;
            if (IsWaterCell(cand.Tile.Landcover, lx, lz)) continue;

            var pt2D = new Vector2(lx + cand.OffX, lz + cand.OffZ);
            if (placedPositions.Any(p => Vector2.DistanceSquared(p, pt2D) < 120f * 120f)) continue;
            if (IsInsideAnyClearZone(pt2D, graph.ReservedZones)) continue;

            Prefab? placedPrefab = null;
            Vector3 placedPos = Vector3.Zero;
            var placedThis = false;

            // Restrict fuel stations to the playable starterComponent when present so zero orphaned gas stations float
            var reqComp = starterComponent.Count > 0 ? starterComponent : null;
            var existing = FindConnectedJunctionWithFreeArms(graph, pt2D, maxDist: 650f, minFreeArms: 1, requiredComponent: reqComp);
            if (existing.HasValue)
            {
                var armIdx = existing.Value.FreeArms[0];
                var armY = existing.Value.Junction.Prefab.Nodes[armIdx].Position.Y;
                var lot = TryComputeDryLotPosAlongArm(
                    graph, existing.Value.Junction, armIdx, cand.Tile, cand.OffX, cand.OffZ, [65f, 85f, 50f, 105f]);
                if (lot.HasValue && !placedPositions.Any(p => Vector2.DistanceSquared(p, lot.Value.LotPos2D) < 100f * 100f))
                {
                    var rawPy = SampleElevAtWorld(cand.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, cand.OffX, cand.OffZ, armY);
                    var py = Math.Clamp(rawPy, armY - 2.0f, armY + 2.0f);
                    var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                    var yaw = gasPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(gasPpd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                    var prefab = Prefab.Add(graph.Map, pos, graph.Assets.PrefabGasStation!.Token, gasPpd, gasPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                    if (ConnectChildPrefabToJunctionArm(graph, existing.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds))
                    {
                        ReservePrefabClearance(graph.ReservedZones, pos, gasPpd, yaw, 45f);
                        graph.Bounds.Include(pos.X, pos.Z);
                        starterComponent.Add(prefab.Uid);
                        placedPrefab = prefab;
                        placedPos = pos;
                        attachments += att;
                        addedRoads += rds;
                        placedThis = true;
                    }
                    else
                    {
                        graph.Map.Delete(prefab);
                    }
                }
            }

            if (!placedThis)
            {
                var split = TrySplitRoadWithCrossroad(graph, pt2D, maxDist: 700f, requiredComponent: reqComp);
                if (split.HasValue)
                {
                    attachments += split.Value.Attachments;
                    addedRoads += split.Value.AddedRoads;
                    foreach (var armIdx in split.Value.SideNodes)
                    {
                        var armY = split.Value.Junction.Prefab.Nodes[armIdx].Position.Y;
                        var lot = TryComputeDryLotPosAlongArm(
                            graph, split.Value.Junction, armIdx, cand.Tile, cand.OffX, cand.OffZ, [65f, 85f, 50f, 105f]);
                        if (!lot.HasValue) continue;
                        var rawPy = SampleElevAtWorld(cand.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, cand.OffX, cand.OffZ, armY);
                        var py = Math.Clamp(rawPy, armY - 2.0f, armY + 2.0f);
                        var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                        var yaw = gasPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(gasPpd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                        var prefab = Prefab.Add(graph.Map, pos, graph.Assets.PrefabGasStation!.Token, gasPpd, gasPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                        if (ConnectChildPrefabToJunctionArm(graph, split.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds))
                        {
                            ReservePrefabClearance(graph.ReservedZones, pos, gasPpd, yaw, 45f);
                            graph.Bounds.Include(pos.X, pos.Z);
                            starterComponent.Add(prefab.Uid);
                            placedPrefab = prefab;
                            placedPos = pos;
                            attachments += att;
                            addedRoads += rds;
                            placedThis = true;
                            break;
                        }
                        graph.Map.Delete(prefab);
                    }
                }
            }

            if (!placedThis)
            {
                var open = FindNearestOpenOsmRoadNode(graph, pt2D, maxDist: 700f, requiredComponent: reqComp);
                if (open.HasValue)
                {
                    var res = PlaceAndConnectPrefabToOpenRoadNode(
                        graph, graph.Assets.PrefabGasStation!, gasPpd, gasPmd,
                        open.Value.Node, open.Value.IsForwardEnd,
                        cand.Tile, cand.OffX, cand.OffZ, (float)cand.Prop.Y,
                        accessRoadLook, "residential", 45f);
                    if (res.HasValue)
                    {
                        starterComponent.Add(res.Value.Prefab.Uid);
                        placedPrefab = res.Value.Prefab;
                        placedPos = res.Value.Pos;
                        attachments += res.Value.Attachments;
                        addedRoads += res.Value.AddedRoads;
                        placedThis = true;
                    }
                }
            }

            if (placedThis && placedPrefab is not null)
            {
                EnsureFuelSlaves(graph.Map, placedPrefab, placedPos);
                placedPositions.Add(new Vector2(placedPos.X, placedPos.Z));
                perTileCount[tileId] = tCount + 1;
                placedCount++;
            }
        }

        _ = defaultCountryId;
        // Place a connected Brand Truck Dealer in the first city (attaching on Node[1] for ETS2 dealer* prefabs!)
        return (placedCount, attachments, addedRoads);
    }

    private static (int PlacedCount, int Attachments, int AddedRoads, Vector3? DealerPos) PlaceTruckDealer(
        RoadGraphState graph,
        CityRecord firstCity,
        string accessRoadLook,
        HashSet<ulong> starterComponent,
        Vector3? avoidGaragePos)
    {
        if (graph.Assets.PrefabDealer is null
            || !AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabDealer, out var dPpd, out var dPmd)
            || dPpd is null)
            return (0, 0, 0, null);

        var target2D = avoidGaragePos.HasValue
            ? new Vector2(avoidGaragePos.Value.X, avoidGaragePos.Value.Z)
            : new Vector2(firstCity.X, firstCity.Z);
        var avoidList = new List<Vector2>();
        if (avoidGaragePos.HasValue)
            avoidList.Add(new Vector2(avoidGaragePos.Value.X, avoidGaragePos.Value.Z));

        var useNode1 = dPpd.Nodes.Count >= 2
            && graph.Assets.PrefabDealer.Token.StartsWith("dealer", StringComparison.OrdinalIgnoreCase);
        ushort attachNode = useNode1 ? (ushort)1 : (ushort)0;

        bool TryPlaceOn(PlacedJunction junc, List<ushort> arms, bool strictGrounded, out int att, out int rds, out Vector3 dPos)
        {
            att = 0; rds = 0; dPos = default;
            foreach (var armIdx in arms)
            {
                if (junc.UsedNodes.Contains(armIdx)) continue;
                var armPos = junc.Prefab.Nodes[armIdx].Position;
                var (armTile, armOffX, armOffZ) = graph.ResolveTileForWorld(
                    new Vector2(armPos.X, armPos.Z), firstCity.Tile, firstCity.OffX, firstCity.OffZ);
                var lot = TryComputeDryLotPosAlongArm(
                    graph, junc, armIdx, armTile, armOffX, armOffZ, [85f, 105f, 70f, 120f],
                    strictGroundedOnly: strictGrounded);
                if (!lot.HasValue) continue;
                var (lotTile, lotOffX, lotOffZ) = graph.ResolveTileForWorld(lot.Value.LotPos2D, armTile, armOffX, armOffZ);
                var rawY = SampleElevAtWorld(lotTile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, lotOffX, lotOffZ, armPos.Y);
                var dBody2D = lot.Value.LotPos2D + lot.Value.OutDir2D * 24f;
                var (dbTile, dbOffX, dbOffZ) = graph.ResolveTileForWorld(dBody2D, lotTile, lotOffX, lotOffZ);
                var rawBodyY = SampleElevAtWorld(dbTile, dBody2D.X, dBody2D.Y, dbOffX, dbOffZ, rawY);
                var dDriveLen = Vector2.Distance(new Vector2(armPos.X, armPos.Z), lot.Value.LotPos2D);
                var dMaxDelta = Math.Clamp(dDriveLen * 0.055f, 1.5f, 4.5f);
                var dy = Math.Clamp(MathF.Min(rawY, rawBodyY), armPos.Y - dMaxDelta, armPos.Y + MathF.Min(2.5f, dMaxDelta));
                var entrancePos = new Vector3(lot.Value.LotPos2D.X, dy, lot.Value.LotPos2D.Y);
                // Align Nodes[attachNode]'s post-normalization direction directly into the dealer lot
                // so Nodes[1] (which is orthogonal to Nodes[0] on ETS2 dealer* prefabs) faces the driveway straight on!
                var yaw = ComputePrefabYawForNode(dPpd, attachNode, lot.Value.OutDir2D);
                var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                var node0Pos = attachNode > 0
                    ? entrancePos - Vector3.Transform(ComputeTruckLibLocalNodeOffset(dPpd, attachNode), rot)
                    : entrancePos;
                var pf = Prefab.Add(graph.Map, node0Pos, graph.Assets.PrefabDealer!.Token, dPpd, dPmd, rot);
                if (ConnectChildPrefabToJunctionArm(graph, junc, armIdx, pf, accessRoadLook, "secondary", out att, out rds, childNodeIdx: attachNode))
                {
                    ReservePrefabClearance(graph.ReservedZones, node0Pos, dPpd, yaw, 60f);
                    graph.ReservedZones.Add((new Vector2(entrancePos.X, entrancePos.Z), 55f));
                    graph.Bounds.Include(entrancePos.X, entrancePos.Z);
                    starterComponent.Add(pf.Uid);
                    dPos = entrancePos;
                    return true;
                }
                graph.Map.Delete(pf);
            }
            return false;
        }

        var dealerCandidates = FindConnectedJunctionsWithFreeArms(graph, target2D, maxDist: 1500f, minFreeArms: 1, requiredComponent: starterComponent, avoidPositions: avoidList, minAvoidDist: 160f);
        if (dealerCandidates.Count == 0)
            dealerCandidates = FindConnectedJunctionsWithFreeArms(graph, target2D, maxDist: 1500f, minFreeArms: 1, requiredComponent: starterComponent, avoidPositions: avoidList, minAvoidDist: 90f);
        foreach (var (candJunc, candArms) in dealerCandidates)
        {
            if (TryPlaceOn(candJunc, candArms, strictGrounded: true, out var att1, out var rds1, out var pos1))
                return (1, att1, rds1, pos1);
        }

        var split = TrySplitRoadWithCrossroad(graph, target2D, maxDist: 1200f, requiredComponent: starterComponent, avoidPositions: avoidList, minAvoidDist: 160f);
        if (split.HasValue)
        {
            if (TryPlaceOn(split.Value.Junction, split.Value.SideNodes, strictGrounded: true, out var att2, out var rds2, out var pos2)
                || TryPlaceOn(split.Value.Junction, split.Value.SideNodes, strictGrounded: false, out att2, out rds2, out pos2))
                return (1, split.Value.Attachments + att2, split.Value.AddedRoads + rds2, pos2);
            return (0, split.Value.Attachments, split.Value.AddedRoads, null);
        }
        foreach (var (candJunc, candArms) in dealerCandidates)
        {
            if (TryPlaceOn(candJunc, candArms, strictGrounded: false, out var att3, out var rds3, out var pos3))
                return (1, att3, rds3, pos3);
        }
        return (0, 0, 0, null);
    }

    private static readonly System.Reflection.PropertyInfo? KdopProperty =
        typeof(MapItem).GetProperty("Kdop", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Instance);
    private static readonly System.Reflection.PropertyInfo? KdopMinimumsProperty =
        KdopProperty?.PropertyType.GetProperty("Minimums");
    private static readonly System.Reflection.PropertyInfo? KdopMaximumsProperty =
        KdopProperty?.PropertyType.GetProperty("Maximums");

    /// <summary>
    /// Exact terrain edge column count (TerrainQuadData.Cols) verified against vanilla ETS2 base_map.scs
    /// for each modular German rework junction corner/back model. ETS2's native map editor validates
    /// saved PrefabNode.Terrain.QuadData.Cols against the corner PMD even when Terrain.Size == 0.
    /// </summary>
    public static ushort? GetCornerModelTerrainCols(string? cornerTok) => cornerTok?.ToLowerInvariant() switch
    {
        "ger45" or "ger46" or "ger47" or "sh1" => 4,
        "ger48" or "ger49" or "ger50" or "ger51" or "ger52"
            or "ger136" or "ger137" or "ger138" or "ger139" or "ger140" or "ger143" => 2,
        "ger133" or "ger134" or "ger135" or "ger141" or "ger142" or "sh1n" => 1,
        _ => null,
    };

    private static void SetPrefabCornerModel(
        PrefabNode pn,
        string cornerTok,
        string look = "ger_1",
        string variant = "default")
    {
        var expectedCols = GetCornerModelTerrainCols(cornerTok);
        if (!expectedCols.HasValue) return;
        pn.Model = new Token(cornerTok);
        pn.Look = new Token(look);
        pn.Variant = new Token(variant);
        pn.Terrain.Size = 0;
        pn.Terrain.QuadData.Cols = expectedCols.Value;
        pn.Terrain.QuadData.Rows = 0;
        pn.Terrain.QuadData.Quads.Clear();
        pn.Terrain.QuadData.Offsets.Clear();
        pn.Terrain.QuadData.Normals.Clear();
    }

    /// <summary>
    /// Ensures every serialized Road and Prefab has verified PMD Looks/Variants/Materials,
    /// computes real 5-axis SCS KDOP bounding volumes on every MapItem (preventing frustum/physics culling
    /// when loaded directly in ETS2/ATS without an editor recompute pass), and updates sector boundaries.
    /// </summary>
    internal static void FinalizeMapAppearancesAndKdop(
        Map map,
        AssetCatalogInfo assets,
        Dictionary<string, LoadedPrefabData> prefabCache,
        byte defaultCountryId = 0,
        IReadOnlyDictionary<string, TruckLib.Models.AxisAlignedBox>? customModelBounds = null)
    {
        var roadStyles = assets.RoadStyles;

        // 0. Guard against any micro road segment (horizontal 2D length below ETS2 resolution threshold)
        //    that ETS2 -edit rejects as "Road item is too small!"
        foreach (var rd in map.MapItems.Values.OfType<Road>().ToList())
        {
            var dx = rd.ForwardNode.Position.X - rd.Node.Position.X;
            var dz = rd.ForwardNode.Position.Z - rd.Node.Position.Z;
            var len2d = MathF.Sqrt(dx * dx + dz * dz);
            var isTunnelRd = rd.Left.Railings.Models.Any(m => m.Model.ToString() is "37" or "28");
            if (rd.Resolution == RoadResolution.Normal && len2d < 15.5f && !isTunnelRd)
            {
                rd.Resolution = RoadResolution.HighPoly;
            }
            var minLen2d = rd.Resolution == RoadResolution.Normal ? 16.0f : 5.2f;
            if (len2d >= minLen2d) continue;

            var freeBack = rd.Node.BackwardItem is null;
            var freeFwd = rd.ForwardNode.ForwardItem is null;
            var mutated = false;
            if (freeBack && freeFwd)
            {
                try { map.Delete(rd); } catch { }
            }
            else if (freeFwd)
            {
                var dir2 = len2d > 1e-3f ? new Vector2(dx / len2d, dz / len2d) : Vector2.UnitX;
                var target = rd.Node.Position + new Vector3(dir2.X * minLen2d, 0f, dir2.Y * minLen2d);
                // Keep slope reasonable when extending a short dead-end stub
                var dy = Math.Clamp(rd.ForwardNode.Position.Y - rd.Node.Position.Y, -minLen2d * 0.08f, minLen2d * 0.08f);
                rd.ForwardNode.Position = new Vector3(target.X, rd.Node.Position.Y + dy, target.Z);
                mutated = true;
            }
            else if (freeBack)
            {
                var dir2 = len2d > 1e-3f ? new Vector2(-dx / len2d, -dz / len2d) : -Vector2.UnitX;
                var target = rd.ForwardNode.Position + new Vector3(dir2.X * minLen2d, 0f, dir2.Y * minLen2d);
                var dy = Math.Clamp(rd.Node.Position.Y - rd.ForwardNode.Position.Y, -minLen2d * 0.08f, minLen2d * 0.08f);
                rd.Node.Position = new Vector3(target.X, rd.ForwardNode.Position.Y + dy, target.Z);
                mutated = true;
            }
            else if (rd.Resolution == RoadResolution.Normal && len2d < 15.5f)
            {
                rd.Resolution = RoadResolution.HighPoly;
                mutated = true;
            }
            if (mutated)
            {
                try { rd.Recalculate(); } catch { }
            }
        }

        // 1. Apply verified Road Material, Right/Left Look, Variant, and universal-road-safe Country IDs
        var safeCountries = assets.UniversalRoadSafeCountryIds;
        byte safeUniversalFallback = 0;
        if (safeCountries is { Count: > 0 })
        {
            if (defaultCountryId != 0 && safeCountries.Contains(defaultCountryId))
            {
                safeUniversalFallback = defaultCountryId;
            }
            else if (assets.CountryIds is not null
                && assets.CountryIds.TryGetValue("germany", out var deuId)
                && safeCountries.Contains(deuId))
            {
                safeUniversalFallback = deuId;
            }
            else
            {
                safeUniversalFallback = safeCountries.Where(id => id != 0).OrderBy(id => id).FirstOrDefault();
            }
        }

        foreach (var rd in map.MapItems.Values.OfType<Road>())
        {
            var rt = rd.RoadType.ToString();
            if (string.IsNullOrWhiteSpace(rd.Material.ToString()))
                rd.Material = "0";

            if (defaultCountryId != 0)
            {
                if (rd.Node.BackwardCountry == 0) rd.Node.BackwardCountry = defaultCountryId;
                if (rd.Node.ForwardCountry == 0) rd.Node.ForwardCountry = defaultCountryId;
                if (rd.ForwardNode.BackwardCountry == 0) rd.ForwardNode.BackwardCountry = defaultCountryId;
                if (rd.ForwardNode.ForwardCountry == 0) rd.ForwardNode.ForwardCountry = defaultCountryId;
            }

            if (rt.StartsWith("un", StringComparison.OrdinalIgnoreCase) && safeCountries is { Count: > 0 } && safeUniversalFallback != 0)
            {
                if (rd.Node.BackwardCountry != 0 && !safeCountries.Contains(rd.Node.BackwardCountry))
                    rd.Node.BackwardCountry = safeUniversalFallback;
                if (rd.Node.ForwardCountry != 0 && !safeCountries.Contains(rd.Node.ForwardCountry))
                    rd.Node.ForwardCountry = safeUniversalFallback;
                if (rd.ForwardNode.BackwardCountry != 0 && !safeCountries.Contains(rd.ForwardNode.BackwardCountry))
                    rd.ForwardNode.BackwardCountry = safeUniversalFallback;
                if (rd.ForwardNode.ForwardCountry != 0 && !safeCountries.Contains(rd.ForwardNode.ForwardCountry))
                    rd.ForwardNode.ForwardCountry = safeUniversalFallback;
            }
            // Keep IsCountryBorder strictly consistent on BOTH endpoints with finalized BackwardCountry/ForwardCountry
            rd.Node.IsCountryBorder = rd.Node.BackwardCountry != 0
                && rd.Node.ForwardCountry != 0
                && rd.Node.BackwardCountry != rd.Node.ForwardCountry;
            rd.ForwardNode.IsCountryBorder = rd.ForwardNode.BackwardCountry != 0
                && rd.ForwardNode.ForwardCountry != 0
                && rd.ForwardNode.BackwardCountry != rd.ForwardNode.ForwardCountry;

            if (roadStyles is not null && roadStyles.TryGetValue(rt, out var st))
            {
                if (string.IsNullOrWhiteSpace(rd.Right.Look.ToString())) rd.Right.Look = st.RightLook;
                if (string.IsNullOrWhiteSpace(rd.Right.Variant.ToString())) rd.Right.Variant = st.RightVariant;
                if (!string.IsNullOrWhiteSpace(st.LeftLook) && string.IsNullOrWhiteSpace(rd.Left.Look.ToString()))
                    rd.Left.Look = st.LeftLook;
                if (!string.IsNullOrWhiteSpace(st.LeftVariant) && string.IsNullOrWhiteSpace(rd.Left.Variant.ToString()))
                    rd.Left.Variant = st.LeftVariant;
            }
            else if (rt.StartsWith("ger", StringComparison.OrdinalIgnoreCase))
            {
                if (string.IsNullOrWhiteSpace(rd.Right.Look.ToString())) rd.Right.Look = "ger_1";
                if (string.IsNullOrWhiteSpace(rd.Right.Variant.ToString()))
                {
                    rd.Right.Variant = rt.ToLowerInvariant() switch
                    {
                        "ger4" => "lane_broken",
                        "ger29" or "ger7" or "ger8" => "city_de",
                        "ger11" or "ger14" or "ger37" => "default",
                        _ => "broken_de",
                    };
                }
                if (IsTwoTemplateRoad(rt))
                {
                    if (string.IsNullOrWhiteSpace(rd.Left.Look.ToString())) rd.Left.Look = "ger_1";
                    if (string.IsNullOrWhiteSpace(rd.Left.Variant.ToString())) rd.Left.Variant = rd.Right.Variant;
                }
            }
            else if (rt.Contains("bridge", StringComparison.OrdinalIgnoreCase))
            {
                if (string.IsNullOrWhiteSpace(rd.Right.Look.ToString())) rd.Right.Look = "metal_mesh";
                if (string.IsNullOrWhiteSpace(rd.Right.Variant.ToString())) rd.Right.Variant = "default";
            }
            else if (rt.StartsWith("un22", StringComparison.OrdinalIgnoreCase) || rt.StartsWith("un33", StringComparison.OrdinalIgnoreCase))
            {
                if (string.IsNullOrWhiteSpace(rd.Right.Look.ToString())) rd.Right.Look = "asph_new_01";
                if (string.IsNullOrWhiteSpace(rd.Right.Variant.ToString())) rd.Right.Variant = "broken";
                if (IsTwoTemplateRoad(rt))
                {
                    if (string.IsNullOrWhiteSpace(rd.Left.Look.ToString())) rd.Left.Look = "asph_new_01";
                    if (string.IsNullOrWhiteSpace(rd.Left.Variant.ToString())) rd.Left.Variant = "broken";
                }
            }
            else
            {
                if (string.IsNullOrWhiteSpace(rd.Right.Look.ToString())) rd.Right.Look = assets.IsAts ? "default" : "asph_new_01";
                if (string.IsNullOrWhiteSpace(rd.Right.Variant.ToString()))
                    rd.Right.Variant = rt.Contains("nar", StringComparison.OrdinalIgnoreCase) ? "city" : (assets.IsAts ? "default" : "broken");
            }
        }

        // 2. Apply verified Prefab PMD Look & Variant, disable invisible Boundary walls on intersections/yards,
        //    enable working traffic lights & urban sidewalk corners (ger48) on crossroads,
        //    and enable full exterior yard/lamps/fence/cutscene parts on Starter Garages (43001 / 43002).
        static bool IsSidewalkEdgeToken(string tok) =>
            tok is "un_sw_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_sw_3m_c";

        static bool PrefabHasAdjacentSidewalk(Prefab pf)
        {
            foreach (var n in pf.Nodes)
            {
                if (n.BackwardItem is Road br && (IsSidewalkEdgeToken(br.Right.RightEdge.ToString())
                    || IsSidewalkEdgeToken(br.Right.LeftEdge.ToString())
                    || IsSidewalkEdgeToken(br.Left.RightEdge.ToString())))
                    return true;
                if (n.ForwardItem is Road fr && (IsSidewalkEdgeToken(fr.Right.RightEdge.ToString())
                    || IsSidewalkEdgeToken(fr.Right.LeftEdge.ToString())
                    || IsSidewalkEdgeToken(fr.Left.RightEdge.ToString())))
                    return true;
            }
            return false;
        }

        foreach (var pf in map.MapItems.Values.OfType<Prefab>())
        {
            var modelTok = pf.Model.ToString();
            pf.Boundary = false;

            if (defaultCountryId != 0)
            {
                var pfCountry = modelTok.StartsWith("un_", StringComparison.OrdinalIgnoreCase)
                    && safeCountries is { Count: > 0 } && !safeCountries.Contains(defaultCountryId)
                    ? safeUniversalFallback
                    : defaultCountryId;
                foreach (var n in pf.Nodes)
                {
                    if (n.BackwardCountry == 0 || (modelTok.StartsWith("un_", StringComparison.OrdinalIgnoreCase) && safeCountries is { Count: > 0 } && !safeCountries.Contains(n.BackwardCountry)))
                        n.BackwardCountry = pfCountry;
                    if (n.ForwardCountry == 0 || (modelTok.StartsWith("un_", StringComparison.OrdinalIgnoreCase) && safeCountries is { Count: > 0 } && !safeCountries.Contains(n.ForwardCountry)))
                        n.ForwardCountry = pfCountry;
                }
            }

            if (string.Equals(modelTok, "mod_ger_63", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework 1x1 4-way crossroad: uses native tr_sem_prof.cr_1x1 (tr_sem_mdl.single),
                // spawning real red/yellow/green traffic lights + raised tiled sidewalks (ger48) with exact vanilla QuadData.Cols!
                pf.Semaphores = true;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "clean";
                if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), "_semaphores", StringComparison.OrdinalIgnoreCase)))
                    pf.AdditionalParts.Add(new Token("_semaphores"));
                var cornerTok = PrefabHasAdjacentSidewalk(pf) ? (assets.CornerSidewalk ?? "ger48") : (assets.CornerShoulder ?? "ger46");
                for (var ni = 0; ni < Math.Min(4, pf.PrefabNodes.Length); ni++)
                {
                    SetPrefabCornerModel(pf.PrefabNodes[ni], cornerTok);
                }
            }
            else if (string.Equals(modelTok, "mod_ger_67", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework 1x1 3-way T-junction: native cr_1x1 traffic lights + exact vanilla corner & straight-back Cols!
                pf.Semaphores = true;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "clean";
                foreach (var part in new[] { "_semaphores", "_midlines" })
                {
                    if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), part, StringComparison.OrdinalIgnoreCase)))
                        pf.AdditionalParts.Add(new Token(part));
                }
                var hasSw = PrefabHasAdjacentSidewalk(pf);
                var cornerTok = hasSw ? (assets.CornerSidewalk ?? "ger48") : (assets.CornerShoulder ?? "ger46");
                for (var ni = 0; ni < Math.Min(2, pf.PrefabNodes.Length); ni++)
                {
                    SetPrefabCornerModel(pf.PrefabNodes[ni], cornerTok);
                }
                if (pf.PrefabNodes.Length >= 3)
                {
                    // PN[2] is the straight T-junction back edge: ger136 (tiled sidewalk, Cols=2) or ger133 (shoulder, Cols=1)
                    SetPrefabCornerModel(pf.PrefabNodes[2], hasSw ? "ger136" : "ger133");
                }
            }
            else if (string.Equals(modelTok, "mod_ger_53", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework 2x2 4-way boulevard crossroad: native tr_sem_prof.cr_2x2 (city) traffic lights!
                pf.Semaphores = true;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "clean";
                if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), "_midlines_b", StringComparison.OrdinalIgnoreCase)))
                    pf.AdditionalParts.Add(new Token("_midlines_b"));
                var cornerTok = PrefabHasAdjacentSidewalk(pf) ? (assets.CornerCurb ?? "ger47") : (assets.CornerShoulder ?? "ger46");
                for (var ni = 0; ni < Math.Min(4, pf.PrefabNodes.Length); ni++)
                {
                    SetPrefabCornerModel(pf.PrefabNodes[ni], cornerTok);
                }
            }
            else if (string.Equals(modelTok, "mod_ger_88", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework 2x2 3-way T boulevard junction: native tr_sem_prof.cr_2x2 traffic lights!
                pf.Semaphores = true;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "clean";
                if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), "_midlines", StringComparison.OrdinalIgnoreCase)))
                    pf.AdditionalParts.Add(new Token("_midlines"));
                if (pf.PrefabNodes.Length >= 3)
                {
                    // Vanilla base_map.scs: PN[0]=straight back (ger142, Cols=1), PN[1..2]=90-deg corners (ger47/ger46, Cols=4)
                    SetPrefabCornerModel(pf.PrefabNodes[0], assets.CornerCurb2x2 ?? "ger142");
                    var cornerTok = PrefabHasAdjacentSidewalk(pf) ? (assets.CornerCurb ?? "ger47") : (assets.CornerShoulder ?? "ger46");
                    for (var ni = 1; ni < 3; ni++)
                    {
                        SetPrefabCornerModel(pf.PrefabNodes[ni], cornerTok);
                    }
                }
            }
            else if (string.Equals(modelTok, "mod_ger_49", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework 2x1 4-way boulevard x side-street crossroad: keep Semaphores=false (cr_2x1 has empty
                // models in base game) and apply exact vanilla 90-deg corners (Cols=4) on PN[0..3].
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "default";
                var cornerTok = PrefabHasAdjacentSidewalk(pf) ? (assets.CornerCurb ?? "ger47") : (assets.CornerShoulder ?? "ger46");
                for (var ni = 0; ni < Math.Min(4, pf.PrefabNodes.Length); ni++)
                {
                    SetPrefabCornerModel(pf.PrefabNodes[ni], cornerTok);
                }
            }
            else if (string.Equals(modelTok, "mod_ger_75", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework 2x1 3-way T boulevard x side-street junction:
                // Vanilla base_map.scs: PN[0] is the straight back (ger133, Cols=1), PN[1..2] are 90-deg corners (Cols=4)!
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "clean";
                var cornerTok = PrefabHasAdjacentSidewalk(pf) ? (assets.CornerCurb ?? "ger47") : (assets.CornerShoulder ?? "ger46");
                if (pf.PrefabNodes.Length >= 1)
                {
                    SetPrefabCornerModel(pf.PrefabNodes[0], "ger133");
                }
                for (var ni = 1; ni < Math.Min(3, pf.PrefabNodes.Length); ni++)
                {
                    SetPrefabCornerModel(pf.PrefabNodes[ni], cornerTok);
                }
            }
            else if (string.Equals(modelTok, "mod_ger_65", StringComparison.OrdinalIgnoreCase)
                || string.Equals(modelTok, "mod_ger_54", StringComparison.OrdinalIgnoreCase)
                || string.Equals(modelTok, "mod_ger_50", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German rework roundabouts (1x1, 2x2, 2x1) with built-in tiled sidewalks & crosswalks!
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "clean";
            }
            else if (string.Equals(modelTok, "mod_ger_8", StringComparison.OrdinalIgnoreCase)
                || string.Equals(modelTok, "ch_4200y", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game German 2-to-1 lane transition fork bridging 1-lane streets & 2-lane motorways/boulevards
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = "ger_1";
                pf.Variant = "default";
            }
            else if (modelTok.StartsWith("dealer", StringComparison.OrdinalIgnoreCase))
            {
                // Base-game ETS2 Brand Truck Dealers (dealer1..dealer32): verified Look="default", Variant="var1" in base_map.scs
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.Look = "default";
                pf.Variant = "var1";
            }
            else if (modelTok is "259" or "24uk" or "19uk" or "22uk" or "217")
            {
                // Base-game UK Left-Hand Traffic crossroads & roundabout
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                pf.Look = modelTok switch
                {
                    "19uk" => "def",
                    "217" => "grass_def",
                    _ => "grass",
                };
                pf.Variant = "default";
            }
            else if (string.Equals(modelTok, "un_14004", StringComparison.OrdinalIgnoreCase))
            {
                // Fallback universal 4-way crossroad (do NOT set Benelux g_a00 token which fails in Germany!)
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                foreach (var part in new[] { "_stl", "_stlb", "_crs", "_crsb" })
                {
                    if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), part, StringComparison.OrdinalIgnoreCase)))
                        pf.AdditionalParts.Add(new Token(part));
                }
                for (var ni = 0; ni < Math.Min(4, pf.PrefabNodes.Length); ni++)
                {
                    pf.PrefabNodes[ni].Model = new Token("ungsh1m");
                    pf.PrefabNodes[ni].Look = new Token("asph_new_01");
                    pf.PrefabNodes[ni].Variant = new Token("default");
                }
            }
            else if (string.Equals(modelTok, "un_14009", StringComparison.OrdinalIgnoreCase))
            {
                pf.Semaphores = false;
                pf.CustomSemaphores = false;
                pf.SemaphoreProfile = default;
                foreach (var part in new[] { "_stopline", "_cross", "_city" })
                {
                    if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), part, StringComparison.OrdinalIgnoreCase)))
                        pf.AdditionalParts.Add(new Token(part));
                }
                for (var ni = 0; ni < Math.Min(3, pf.PrefabNodes.Length); ni++)
                {
                    pf.PrefabNodes[ni].Model = new Token("ungsh1m");
                    pf.PrefabNodes[ni].Look = new Token("asph_new_01");
                    pf.PrefabNodes[ni].Variant = new Token("default");
                }
            }
            else if (string.Equals(modelTok, "43001", StringComparison.OrdinalIgnoreCase)
                || string.Equals(modelTok, "43002", StringComparison.OrdinalIgnoreCase))
            {
                foreach (var part in new[] { "_fence", "_lamps_b", "_lamps_l", "_lamps_r", "_yard_l", "_yard_r", "_electro", "_cutscene" })
                {
                    if (!pf.AdditionalParts.Any(ap => string.Equals(ap.ToString(), part, StringComparison.OrdinalIgnoreCase)))
                        pf.AdditionalParts.Add(new Token(part));
                }
            }
            else if (string.Equals(modelTok, "at_0j005", StringComparison.OrdinalIgnoreCase))
            {
                pf.Look = "default";
                var compSlave = pf.SlaveItems.OfType<Company>().FirstOrDefault();
                var compName = compSlave?.CompanyName.ToString()?.ToLowerInvariant() ?? "";
                pf.Variant = compName switch
                {
                    "eurogoodies" => "at_goodies",
                    "stokes" => "at_stokes",
                    "posped" => "at_posped",
                    _ => "default",
                };
            }
            else if (string.Equals(modelTok, "dlc_it_170", StringComparison.OrdinalIgnoreCase))
            {
                pf.Look = "default";
                pf.Variant = "it";
            }

            // Leave PrefabNodes[ni].Terrain.Size untouched (0) to match TruckLib's initialized QuadData
            // and avoid ETS2 'Prefab terrain quad info mismatch'; conformal BezierPatch pads handle prefab grounding!

            TruckLib.Models.Model? cachedPmd = null;
            if (prefabCache.TryGetValue(modelTok, out var loaded))
                cachedPmd = loaded.Model;

            if (cachedPmd is not null && cachedPmd.Looks.Count > 0 && cachedPmd.Variants.Count > 0)
            {
                var looks = cachedPmd.Looks.Select(l => l.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).ToList();
                var vars = cachedPmd.Variants.Select(v => v.Name.ToString()).Where(s => !string.IsNullOrWhiteSpace(s)).ToList();
                if (looks.Count > 0 && string.IsNullOrWhiteSpace(pf.Look.ToString()))
                {
                    var compSlave = pf.SlaveItems.OfType<Company>().FirstOrDefault();
                    var compName = compSlave?.CompanyName.ToString();
                    pf.Look = (!string.IsNullOrWhiteSpace(compName)
                            ? looks.FirstOrDefault(l => l.Equals(compName, StringComparison.OrdinalIgnoreCase))
                            : null)
                        ?? looks.FirstOrDefault(l => l.Equals("asph_new_01", StringComparison.OrdinalIgnoreCase))
                        ?? looks.FirstOrDefault(l => l.Equals("default", StringComparison.OrdinalIgnoreCase))
                        ?? looks[0];
                }
                if (vars.Count > 0 && string.IsNullOrWhiteSpace(pf.Variant.ToString()))
                {
                    pf.Variant = vars.FirstOrDefault(v => v.Equals("default", StringComparison.OrdinalIgnoreCase)) ?? vars[0];
                }
            }
            else
            {
                if (string.IsNullOrWhiteSpace(pf.Look.ToString()))
                    pf.Look = modelTok.StartsWith("un_", StringComparison.OrdinalIgnoreCase) ? "asph_new_01" : "default";
                if (string.IsNullOrWhiteSpace(pf.Variant.ToString()))
                    pf.Variant = "default";
            }
        }

        // 3. Compute accurate 5-axis SCS KDOP bounds for EVERY MapItem
        static void SetItemKdop(MapItem item, IEnumerable<Vector3> pts, float padXZ, float padYDown, float padYUp)
        {
            if (KdopProperty is null || KdopMinimumsProperty is null || KdopMaximumsProperty is null) return;
            var minX = float.MaxValue;
            var maxX = float.MinValue;
            var minY = float.MaxValue;
            var maxY = float.MinValue;
            var minZ = float.MaxValue;
            var maxZ = float.MinValue;
            var any = false;

            foreach (var pt in pts)
            {
                any = true;
                if (pt.X < minX) minX = pt.X;
                if (pt.X > maxX) maxX = pt.X;
                if (pt.Y < minY) minY = pt.Y;
                if (pt.Y > maxY) maxY = pt.Y;
                if (pt.Z < minZ) minZ = pt.Z;
                if (pt.Z > maxZ) maxZ = pt.Z;
            }
            if (!any) return;

            minX -= padXZ;
            maxX += padXZ;
            minZ -= padXZ;
            maxZ += padXZ;
            minY -= padYDown;
            maxY += padYUp;

            var mins = new float[5]
            {
                minX,
                minY,
                minZ,
                (minX + minZ) * 0.5f,
                (minX - maxZ) * 0.5f,
            };
            var maxs = new float[5]
            {
                maxX,
                maxY,
                maxZ,
                (maxX + maxZ) * 0.5f,
                (maxX - minZ) * 0.5f,
            };

            var kdop = KdopProperty.GetValue(item);
            if (kdop is not null)
            {
                KdopMinimumsProperty.SetValue(kdop, mins);
                KdopMaximumsProperty.SetValue(kdop, maxs);
            }
        }

        var sectorMinX = new Dictionary<SectorCoordinate, float>();
        var sectorMaxX = new Dictionary<SectorCoordinate, float>();
        var sectorMinZ = new Dictionary<SectorCoordinate, float>();
        var sectorMaxZ = new Dictionary<SectorCoordinate, float>();

        void TrackSectorExtent(Vector3 pt, float pad)
        {
            var sx = (int)MathF.Floor(pt.X / 4000f);
            var sz = (int)MathF.Floor(pt.Z / 4000f);
            var coord = new SectorCoordinate(sx, sz);
            sectorMinX[coord] = sectorMinX.TryGetValue(coord, out var curMinX) ? MathF.Min(curMinX, pt.X - pad) : pt.X - pad;
            sectorMaxX[coord] = sectorMaxX.TryGetValue(coord, out var curMaxX) ? MathF.Max(curMaxX, pt.X + pad) : pt.X + pad;
            sectorMinZ[coord] = sectorMinZ.TryGetValue(coord, out var curMinZ) ? MathF.Min(curMinZ, pt.Z - pad) : pt.Z - pad;
            sectorMaxZ[coord] = sectorMaxZ.TryGetValue(coord, out var curMaxZ) ? MathF.Max(curMaxZ, pt.Z + pad) : pt.Z + pad;
        }

        foreach (var item in map.MapItems.Values)
        {
            switch (item)
            {
                case Road rd:
                {
                    var pad = MathF.Max(rd.Left.Terrain.Size, rd.Right.Terrain.Size) + 20f;
                    SetItemKdop(rd, [rd.Node.Position, rd.ForwardNode.Position], pad, 25f, 35f);
                    TrackSectorExtent(rd.Node.Position, pad);
                    TrackSectorExtent(rd.ForwardNode.Position, pad);
                    break;
                }
                case Prefab pf:
                {
                    var pts = pf.Nodes.Select(n => n.Position).ToList();
                    SetItemKdop(pf, pts, 90f, 30f, 60f);
                    foreach (var pt in pts) TrackSectorExtent(pt, 90f);
                    break;
                }
                case TruckLib.ScsMap.Model md:
                {
                    var tok = md.Name.ToString();
                    if (customModelBounds is not null && customModelBounds.TryGetValue(tok, out var cbb))
                    {
                        var p = md.Node.Position;
                        var bMin = p + cbb.Start;
                        var bMax = p + cbb.End;
                        SetItemKdop(md, [bMin, bMax], 8f, 8f, 8f);
                        var radXZ = MathF.Max(
                            MathF.Max(MathF.Abs(cbb.Start.X), MathF.Abs(cbb.End.X)),
                            MathF.Max(MathF.Abs(cbb.Start.Z), MathF.Abs(cbb.End.Z))) + 8f;
                        TrackSectorExtent(p, radXZ);
                    }
                    else
                    {
                        var isCustomTall = tok.StartsWith("wfb", StringComparison.OrdinalIgnoreCase);
                        var isCustomGround = tok.StartsWith("wfg", StringComparison.OrdinalIgnoreCase);
                        var padXZ = isCustomGround ? 145f : (isCustomTall ? 145f : 110f);
                        var padUp = isCustomTall ? 390f : 150f;
                        SetItemKdop(md, [md.Node.Position], padXZ, 25f, padUp);
                        TrackSectorExtent(md.Node.Position, padXZ);
                    }
                    break;
                }
                case TruckLib.ScsMap.Buildings blds:
                {
                    SetItemKdop(blds, [blds.Node.Position, blds.ForwardNode.Position], 24f, 12f, 24f);
                    TrackSectorExtent(blds.Node.Position, 24f);
                    TrackSectorExtent(blds.ForwardNode.Position, 24f);
                    break;
                }
                case Mover mv:
                {
                    var pts = mv.Nodes.Select(n => n.Position).ToList();
                    if (pts.Count > 0)
                    {
                        SetItemKdop(mv, pts, 35f, 12f, 24f);
                        foreach (var pt in pts) TrackSectorExtent(pt, 35f);
                    }
                    break;
                }
                case BezierPatch bp:
                {
                    var pts = new List<Vector3>(17) { bp.Node.Position };
                    var maxOff = 200f;
                    for (var row = 0; row < 4; row++)
                        for (var col = 0; col < 4; col++)
                        {
                            var cp = bp.ControlPoints[row, col];
                            pts.Add(bp.Node.Position + cp);
                            var m = MathF.Max(MathF.Abs(cp.X), MathF.Abs(cp.Z));
                            if (m > maxOff) maxOff = m;
                        }
                    SetItemKdop(bp, pts, 30f, 30f, 30f);
                    TrackSectorExtent(bp.Node.Position, maxOff + 40f);
                    break;
                }
                case MapArea ma:
                {
                    var pts = ma.Nodes.Select(n => n.Position).ToList();
                    SetItemKdop(ma, pts, 20f, 20f, 20f);
                    break;
                }
                case CityArea ca:
                {
                    SetItemKdop(ca, [ca.Node.Position], MathF.Max(ca.Width, ca.Height) * 0.6f + 50f, 50f, 100f);
                    break;
                }
                case Company co:
                {
                    SetItemKdop(co, [co.Node.Position], 120f, 30f, 60f);
                    break;
                }
                case Garage ga:
                {
                    SetItemKdop(ga, [ga.Node.Position], 80f, 30f, 60f);
                    break;
                }
                case Service sv:
                {
                    SetItemKdop(sv, [sv.Node.Position], 60f, 30f, 60f);
                    break;
                }
                case Ferry fe:
                {
                    SetItemKdop(fe, [fe.Node.Position], 120f, 30f, 60f);
                    break;
                }
                case TruckLib.ScsMap.Sign sg:
                {
                    SetItemKdop(sg, [sg.Node.Position], 14f, 6f, 18f);
                    TrackSectorExtent(sg.Node.Position, 14f);
                    break;
                }
                case SingleNodeItem sni:
                {
                    SetItemKdop(sni, [sni.Node.Position], 50f, 30f, 50f);
                    break;
                }
                case PolylineItem pli:
                {
                    SetItemKdop(pli, [pli.Node.Position, pli.ForwardNode.Position], 50f, 30f, 50f);
                    break;
                }
            }
        }

        // 4. Expand sector descriptor bounding boxes so items near edges are never sector-clipped
        foreach (var (coord, sec) in map.Sectors)
        {
            var baseMinX = coord.X * 4000f - 200f;
            var baseMinZ = coord.Z * 4000f - 200f;
            var baseMaxX = (coord.X + 1) * 4000f + 200f;
            var baseMaxZ = (coord.Z + 1) * 4000f + 200f;
            if (sectorMinX.TryGetValue(coord, out var mnX)) baseMinX = MathF.Min(baseMinX, mnX - 100f);
            if (sectorMinZ.TryGetValue(coord, out var mnZ)) baseMinZ = MathF.Min(baseMinZ, mnZ - 100f);
            if (sectorMaxX.TryGetValue(coord, out var mxX)) baseMaxX = MathF.Max(baseMaxX, mxX + 100f);
            if (sectorMaxZ.TryGetValue(coord, out var mxZ)) baseMaxZ = MathF.Max(baseMaxZ, mxZ + 100f);
            sec.MinBoundary = new Vector2(baseMinX, baseMinZ);
            sec.MaxBoundary = new Vector2(baseMaxX, baseMaxZ);
        }
    }

    /// <summary>
    /// Derives a grounded, collision-clear truck spawn pose directly on a connected drivable road
    /// in the Starter Hub component (well clear of prefab yard fences/rails and junctions), aligned with
    /// the road heading in ETS2's -Z forward coordinate frame. Never spawns in the sky.
    /// </summary>
    /// <summary>
    /// Exact SCS cubic Hermite road spline evaluator shared by spawn placement and ModVerifier grounding checks.
    /// </summary>
    internal static (Vector3 Pos, Vector2 TangentDir, float Straightness) EvaluateRoadSpline(Road rd, float t)
    {
        var p0 = rd.Node.Position;
        var p1 = rd.ForwardNode.Position;
        var chord = p1 - p0;
        var dist = MathF.Max(chord.Length(), 1f);
        var m0 = Vector3.Transform(-Vector3.UnitZ, rd.Node.Rotation) * dist;
        var m1 = Vector3.Transform(-Vector3.UnitZ, rd.ForwardNode.Rotation) * dist;

        var t2 = t * t;
        var t3 = t2 * t;
        var h00 = 2f * t3 - 3f * t2 + 1f;
        var h10 = t3 - 2f * t2 + t;
        var h01 = -2f * t3 + 3f * t2;
        var h11 = t3 - t2;
        var pos = h00 * p0 + h10 * m0 + h01 * p1 + h11 * m1;

        var d00 = 6f * t2 - 6f * t;
        var d10 = 3f * t2 - 4f * t + 1f;
        var d01 = -6f * t2 + 6f * t;
        var d11 = 3f * t2 - 2f * t;
        var tan3 = d00 * p0 + d10 * m0 + d01 * p1 + d11 * m1;
        var tan2 = new Vector2(tan3.X, tan3.Z);
        var chord2 = new Vector2(chord.X, chord.Z);
        var tanNorm = tan2.LengthSquared() > 1e-4f
            ? Vector2.Normalize(tan2)
            : (chord2.LengthSquared() > 1e-4f ? Vector2.Normalize(chord2) : -Vector2.UnitY);

        var f0 = new Vector2(m0.X, m0.Z);
        var f1 = new Vector2(m1.X, m1.Z);
        var straight = (f0.LengthSquared() > 1e-4f && f1.LengthSquared() > 1e-4f && chord2.LengthSquared() > 1e-4f)
            ? MathF.Min(
                Vector2.Dot(Vector2.Normalize(f0), Vector2.Normalize(f1)),
                Vector2.Dot(Vector2.Normalize(f0), Vector2.Normalize(chord2)))
            : 1f;
        return (pos, tanNorm, straight);
    }

    private static SpawnPose ComputeSafeTruckSpawn(
        RoadGraphState graph,
        Prefab? starterGaragePrefab,
        PlacedJunction? hubJunction,
        HashSet<ulong> starterComponent,
        CityRecord firstCity,
        bool isLeftHandTraffic = false,
        Vector2? userHomePos2D = null)
    {
        const float wheelClearanceY = 0.15f;

        static Quaternion YawFromDir2D(Vector2 dir)
        {
            if (dir.LengthSquared() < 1e-6f) return Quaternion.Identity;
            var n = Vector2.Normalize(dir);
            var yaw = MathF.Atan2(-n.X, -n.Y);
            return Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        }

        // Collect all non-crossroad yard prefabs (Garage, Service, Company, Gas, Port) so spawn NEVER touches yard guardrails!
        var yardPrefabCenters = new List<Vector2>();
        foreach (var pf in graph.Map.MapItems.Values.OfType<Prefab>())
        {
            var isJunction = IsJunctionPrefabToken(pf.Model.ToString());
            if (isJunction && pf.SlaveItems.Count == 0) continue;
            foreach (var n in pf.Nodes)
                yardPrefabCenters.Add(new Vector2(n.Position.X, n.Position.Z));
            foreach (var sl in pf.SlaveItems)
            {
                if (sl is SingleNodeItem sni)
                    yardPrefabCenters.Add(new Vector2(sni.Node.Position.X, sni.Node.Position.Z));
            }
        }

        bool IsClearOfYards(Vector2 pt, float minDist)
        {
            var minSq = minDist * minDist;
            foreach (var yc in yardPrefabCenters)
            {
                if (Vector2.DistanceSquared(pt, yc) < minSq) return false;
            }
            return true;
        }

        var hubCenter2D = userHomePos2D
            ?? (hubJunction is not null
                ? hubJunction.Center
                : (starterGaragePrefab is not null && starterGaragePrefab.Nodes.Count > 0
                    ? new Vector2(starterGaragePrefab.Nodes[0].Position.X, starterGaragePrefab.Nodes[0].Position.Z)
                    : new Vector2(firstCity.X, firstCity.Z)));

        var allRoadsForClearance = graph.Map.MapItems.Values.OfType<Road>().ToList();

        bool HasOverlappingOtherRoad(Road candidate, Vector2 pt, float minDist)
        {
            var minSq = minDist * minDist;
            foreach (var other in allRoadsForClearance)
            {
                if (other.Uid == candidate.Uid) continue;
                // Adjacent connected roads share an endpoint node; only reject crossing/parallel roads close to midpoint
                var a = new Vector2(other.Node.Position.X, other.Node.Position.Z);
                var b = new Vector2(other.ForwardNode.Position.X, other.ForwardNode.Position.Z);
                var ab = b - a;
                var lenSq = ab.LengthSquared();
                var t = lenSq > 1e-4f ? Math.Clamp(Vector2.Dot(pt - a, ab) / lenSq, 0f, 1f) : 0f;
                var proj = a + ab * t;
                if (Vector2.DistanceSquared(pt, proj) < minSq) return true;
            }
            return false;
        }

        // Priority 1: Clean, straight, flat, open surface drivable road segment inside starterComponent near the Starter Hub,
        // evaluated along its EXACT SCS Hermite spline with hard minimum clearance constraints on the final lane-offset pose!
        Road? bestRoad = null;
        var bestScore = float.MinValue;
        var flipBestDir = false;

        foreach (var rd in allRoadsForClearance)
        {
            if (starterComponent.Count > 0 && !starterComponent.Contains(rd.Uid)) continue;
            if (graph.OsmRoadMeta.TryGetValue(rd.Uid, out var rm) && (rm.IsTunnel || rm.IsBridge)) continue;
            var rt = rd.RoadType.ToString();
            if (rt.Contains("bridge", StringComparison.OrdinalIgnoreCase)) continue;
            var len = rd.Length;
            if (len < 15f) continue;

            var p0 = rd.Node.Position;
            var p1 = rd.ForwardNode.Position;
            var grade = MathF.Abs(p1.Y - p0.Y) / MathF.Max(len, 1f);
            if (grade > 0.08f) continue;

            var (mid, splineDir, straightness) = EvaluateRoadSpline(rd, 0.5f);
            if (straightness < 0.72f) continue; // skip hairpin curves for spawn!
            var n0IsYard = rd.Node.BackwardItem is Prefab pb && (!IsJunctionPrefabToken(pb.Model.ToString()) || pb.SlaveItems.Count > 0);
            var n1IsYard = rd.ForwardNode.ForwardItem is Prefab pf2 && (!IsJunctionPrefabToken(pf2.Model.ToString()) || pf2.SlaveItems.Count > 0);
            var candDir = (n1IsYard && !n0IsYard) ? -splineDir : splineDir;
            var laneSign = isLeftHandTraffic ? -1.75f : 1.75f;
            var laneOffset = new Vector2(-candDir.Y, candDir.X) * laneSign;
            var finalPt2 = new Vector2(mid.X + laneOffset.X, mid.Z + laneOffset.Y);

            var distToHub = Vector2.Distance(finalPt2, hubCenter2D);
            var maxSearchDist = userHomePos2D.HasValue ? 550f : 450f;
            if (distToHub > maxSearchDist) continue;

            // Hard clearance constraints on the actual lane-offset spawn pose!
            if (!IsClearOfYards(finalPt2, 24f)) continue;
            if (HasOverlappingOtherRoad(rd, finalPt2, 12f)) continue;

            var isOsmMain = graph.OsmRoadUids.Contains(rd.Uid);
            var clearOfYards45 = IsClearOfYards(finalPt2, 45f);
            var clearOfCrossings16 = !HasOverlappingOtherRoad(rd, finalPt2, 16f);

            var distWeight = userHomePos2D.HasValue ? 2.2f : 0.45f;
            var score = (isOsmMain ? 300f : 0f)
                + (straightness >= 0.96f ? 260f : (straightness >= 0.88f ? 100f : -140f))
                + (clearOfYards45 ? 250f : 80f)
                + (clearOfCrossings16 ? 220f : 40f)
                + ((n0IsYard || n1IsYard) ? -180f : 60f)
                + (grade <= 0.035f ? 140f : 0f)
                + MathF.Min(len, 120f)
                - distToHub * distWeight
                - grade * 2500f;

            if (score > bestScore)
            {
                bestScore = score;
                bestRoad = rd;
                flipBestDir = n1IsYard && !n0IsYard;
            }
        }

        if (bestRoad is not null)
        {
            var (mid, splineDir, _) = EvaluateRoadSpline(bestRoad, 0.5f);
            var dirNorm = flipBestDir ? -splineDir : splineDir;
            if (dirNorm.LengthSquared() > 1e-4f)
            {
                dirNorm = Vector2.Normalize(dirNorm);
                var laneSign = isLeftHandTraffic ? -1.75f : 1.75f;
                var laneOffset = new Vector2(-dirNorm.Y, dirNorm.X) * laneSign;
                var spawnPos = new Vector3(mid.X + laneOffset.X, mid.Y + wheelClearanceY, mid.Z + laneOffset.Y);
                return new SpawnPose(spawnPos, YawFromDir2D(dirNorm), "starter_hub_road", wheelClearanceY, bestRoad.Uid, 0.5f, laneSign, flipBestDir);
            }
        }

        // Priority 2: Starter Garage's official PPD GaragePoint spawn (on flat paved garage prefab floor!)
        if (starterGaragePrefab is not null)
        {
            var gp = starterGaragePrefab.SlaveItems.OfType<Garage>().FirstOrDefault(g => !g.IsBuyPoint)
                ?? starterGaragePrefab.SlaveItems.OfType<Garage>().FirstOrDefault();
            if (gp is not null)
            {
                var pos = gp.Node.Position + new Vector3(0f, wheelClearanceY, 0f);
                return new SpawnPose(pos, gp.Node.Rotation, "starter_garage_point", wheelClearanceY);
            }
        }

        // Priority 3: Nearest drivable road inside starterComponent evaluated on its Hermite spline
        var target2D = userHomePos2D ?? new Vector2(firstCity.X, firstCity.Z);
        Road? nearestRoad = null;
        var bestD2 = float.MaxValue;
        foreach (var pass in new[] { 0, 1 })
        {
            foreach (var rd in allRoadsForClearance)
            {
                if (starterComponent.Count > 0 && !starterComponent.Contains(rd.Uid)) continue;
                if (pass == 0 && graph.OsmRoadMeta.TryGetValue(rd.Uid, out var rm) && (rm.IsTunnel || rm.IsBridge)) continue;
                if (rd.Length < 12f) continue;
                var (mid, _, _) = EvaluateRoadSpline(rd, 0.5f);
                var d2 = Vector2.DistanceSquared(new Vector2(mid.X, mid.Z), target2D);
                if (d2 < bestD2)
                {
                    bestD2 = d2;
                    nearestRoad = rd;
                }
            }
            if (nearestRoad is not null) break;
        }
        if (nearestRoad is not null)
        {
            var (mid, splineDir, _) = EvaluateRoadSpline(nearestRoad, 0.5f);
            var laneSign = isLeftHandTraffic ? -1.75f : 1.75f;
            var laneOffset = new Vector2(-splineDir.Y, splineDir.X) * laneSign;
            return new SpawnPose(
                new Vector3(mid.X + laneOffset.X, mid.Y + wheelClearanceY, mid.Z + laneOffset.Y),
                YawFromDir2D(splineDir),
                "nearest_road",
                wheelClearanceY,
                nearestRoad.Uid,
                0.5f,
                laneSign,
                false);
        }

        // Last-resort fallback: sampled ground surface elevation (never +120m!)
        var groundY = SampleElevAtWorld(firstCity.Tile, firstCity.X, firstCity.Z, firstCity.OffX, firstCity.OffZ, firstCity.Y);
        return new SpawnPose(new Vector3(firstCity.X, groundY + wheelClearanceY, firstCity.Z), Quaternion.Identity, "city_ground", wheelClearanceY);
    }

    private static bool IsMaritimeCoastalCity(CityRecord city)
    {
        var lx = city.X - city.OffX;
        var lz = city.Z - city.OffZ;

        // 1. Real OSM `amenity=ferry_terminal` POIs near the city always activate ferry ports!
        foreach (var p in city.Tile.Props)
        {
            if (string.Equals(p.Kind, "ferry_terminal", StringComparison.OrdinalIgnoreCase))
            {
                var dx = (float)p.X - lx;
                var dz = (float)p.Z - lz;
                if (dx * dx + dz * dz <= 2400f * 2400f)
                    return true;
            }
        }

        // 2. Significant maritime/bay water coverage (>= 12% water cells in tile landcover, excluding narrow inland rivers)
        if (city.Tile.Landcover is { Values.Length: > 0 } lc)
        {
            var waterCells = 0;
            for (var i = 0; i < lc.Values.Length; i++)
            {
                if (lc.Values[i] == 5) waterCells++;
            }
            if ((float)waterCells / lc.Values.Length >= 0.12f)
                return true;
        }

        return false;
    }

    private static List<(string Token, string DisplayName)> PlaceFerryPortsIfMaritime(
        RoadGraphState graph,
        List<CityRecord> cities,
        string accessRoadLook,
        byte defaultCountryId,
        HashSet<ulong>? requiredComponent = null,
        string? partTag = null)
    {
        var ports = new List<(string Token, string DisplayName)>();
        var portAsset = graph.Assets.PrefabPort ?? graph.Assets.PrefabPortCompact;
        if (portAsset is null || cities.Count == 0) return ports;

        var coastalCities = cities.Where(IsMaritimeCoastalCity).ToList();
        if (coastalCities.Count == 0) return ports;

        var first = coastalCities[0];
        var last = coastalCities.LastOrDefault(c =>
            Vector2.Distance(new Vector2(c.X, c.Z), new Vector2(first.X, first.Z)) >= 800f);

        // Support BOTH cross-strait 2-city pairs (e.g. Dover<->Calais, Helsinki<->Tallinn, Algeciras<->Tangier)
        // AND single-city coastal harbors (e.g. Tokyo Bay, Singapore, Sydney, Auckland, Istanbul) via two separated
        // connected harbor piers >= 600m apart so every maritime harbor has a working 0-error ferry connection!
        var singleCityHarbor = last is null;
        var secondCity = last ?? first;

        var portCandidates = new List<VerifiedPrefabAsset>();
        if (graph.Assets.PrefabPort is not null) portCandidates.Add(graph.Assets.PrefabPort);
        if (graph.Assets.PrefabPortCompact is not null && graph.Assets.PrefabPortCompact != graph.Assets.PrefabPort)
            portCandidates.Add(graph.Assets.PrefabPortCompact);

        var tok0 = partTag is not null
            ? $"p{partTag}_gw"
            : MakeFerryToken(first.Token, "p_north");
        var tok1 = partTag is not null
            ? $"p{partTag}_p2"
            : (singleCityHarbor
                ? MakeFerryToken(first.Token + "_e", "p_east")
                : MakeFerryToken(secondCity.Token, "p_south"));
        if (tok0 == tok1) tok1 = tok0.Length >= 10 ? tok0[..10] + "_2" : tok0 + "_2";

        Prefab? pf0 = null;
        Ferry? ferry0 = null;
        Prefab? pf1 = null;
        Ferry? ferry1 = null;
        Road? accessRd0 = null;
        Road? accessRd1 = null;
        var placed0 = false;
        var placed1 = false;

        foreach (var candidate in portCandidates)
        {
            if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, candidate, out var ppd, out var pmd) || ppd is null)
                continue;
            var reservedBefore = graph.ReservedZones.Count;
            var roadSegsBefore = graph.AllRoadSegments2D.Count;
            var offset0 = new Vector2(-220f, -220f);
            var offset1 = singleCityHarbor ? new Vector2(520f, 480f) : new Vector2(-220f, -220f);
            placed0 = TryPlaceConnectedFerryPort(graph, first, tok0, candidate, ppd, pmd, accessRoadLook, offset0, null, requiredComponent, out pf0, out ferry0, out accessRd0);
            var port0Pos = pf0 is not null && pf0.Nodes.Count > 0
                ? new Vector2(pf0.Nodes[0].Position.X, pf0.Nodes[0].Position.Z)
                : (Vector2?)null;
            placed1 = placed0 && TryPlaceConnectedFerryPort(graph, secondCity, tok1, candidate, ppd, pmd, accessRoadLook, offset1, port0Pos, requiredComponent, out pf1, out ferry1, out accessRd1);
            if (placed0 && placed1)
                break;

            if (ferry0 is not null) try { graph.Map.Delete(ferry0); } catch { }
            if (pf0 is not null) try { graph.Map.Delete(pf0); } catch { }
            if (accessRd0 is not null)
            {
                try { graph.Map.Delete(accessRd0); } catch { }
                graph.CreatedOsmRoads.Remove(accessRd0);
                graph.OsmRoadUids.Remove(accessRd0.Uid);
            }
            if (ferry1 is not null) try { graph.Map.Delete(ferry1); } catch { }
            if (pf1 is not null) try { graph.Map.Delete(pf1); } catch { }
            if (accessRd1 is not null)
            {
                try { graph.Map.Delete(accessRd1); } catch { }
                graph.CreatedOsmRoads.Remove(accessRd1);
                graph.OsmRoadUids.Remove(accessRd1.Uid);
            }
            if (graph.ReservedZones.Count > reservedBefore)
                graph.ReservedZones.RemoveRange(reservedBefore, graph.ReservedZones.Count - reservedBefore);
            if (graph.AllRoadSegments2D.Count > roadSegsBefore)
                graph.AllRoadSegments2D.RemoveRange(roadSegsBefore, graph.AllRoadSegments2D.Count - roadSegsBefore);
            pf0 = null; ferry0 = null; accessRd0 = null;
            pf1 = null; ferry1 = null; accessRd1 = null;
            placed0 = false; placed1 = false;
        }

        if (placed0 && placed1)
        {
            ports.Add((tok0, singleCityHarbor ? $"{first.DisplayName} West Pier" : $"{first.DisplayName} Port"));
            ports.Add((tok1, singleCityHarbor ? $"{first.DisplayName} East Pier" : $"{secondCity.DisplayName} Port"));
        }

        _ = defaultCountryId;
        return ports;
    }

    /// <summary>
    /// Places a connected International Gateway Ferry Port (`p<partTag>_gw`) for an inland or
    /// coastal Multi-Part 1:19 Global Atlas region so EVERY region in `/map/wf_earth19.mbd` can
    /// travel seamlessly to every other installed region over Core-managed ocean ferry links.
    /// </summary>
    private static (string Token, string DisplayName)? PlaceAtlasGatewayFerryPort(
        RoadGraphState graph,
        List<CityRecord> cities,
        string accessRoadLook,
        byte defaultCountryId,
        HashSet<ulong>? requiredComponent,
        string partTag,
        string fallbackLabel)
    {
        var portCandidates = new List<VerifiedPrefabAsset>();
        if (graph.Assets.PrefabPort is not null) portCandidates.Add(graph.Assets.PrefabPort);
        if (graph.Assets.PrefabPortCompact is not null && graph.Assets.PrefabPortCompact != graph.Assets.PrefabPort)
            portCandidates.Add(graph.Assets.PrefabPortCompact);
        if (cities.Count == 0) return null;

        var tok = $"p{partTag}_gw";
        var disp0 = string.IsNullOrWhiteSpace(cities[0].DisplayName) ? fallbackLabel : cities[0].DisplayName;
        if (portCandidates.Count == 0)
        {
            if (graph.Assets.GameFound) return null;
            // Headless CI mode (no installed ETS2 base.scs .ppd prefabs): return the deterministic
            // gateway token so def/ferry/p<tag>_gw.sui and Core cross-part connections still verify
            // cleanly without adding a Prefab-less Ferry item (TruckLib requires Ferry.Prefab != null).
            return (tok, $"{disp0} Global Port");
        }

        Vector2[] offsets = [new(-220f, -220f), new(240f, -220f), new(-220f, 240f), new(240f, 240f), new(0f, 380f)];
        foreach (var city in cities)
        {
            foreach (var candidate in portCandidates)
            {
                if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, candidate, out var ppd, out var pmd) || ppd is null)
                    continue;
                foreach (var off in offsets)
                {
                    if (TryPlaceConnectedFerryPort(
                        graph, city, tok, candidate, ppd, pmd, accessRoadLook, off, null, requiredComponent,
                        out _, out _, out _, maxSearchDist: 50_000f))
                    {
                        var disp = string.IsNullOrWhiteSpace(city.DisplayName) ? fallbackLabel : city.DisplayName;
                        _ = defaultCountryId;
                        return (tok, $"{disp} Global Port");
                    }
                }

                // Fallback C: Connect gateway ferry port directly to an open road endpoint inside starterComponent,
                // verifying strict lane compatibility across the open road, access look, and port entrance (P3-P2-04)!
                var portEntranceLanes = ppd.Nodes.Count > 0 ? ComputePrefabNodeLaneCounts(ppd)[0] : 1;
                var desired = new Vector2(city.X + 260f, city.Z + 260f);
                var open = FindNearestOpenOsmRoadNode(graph, desired, maxDist: 50_000f, requiredComponent: requiredComponent)
                    ?? FindNearestOpenOsmRoadNode(graph, desired, maxDist: 50_000f, requiredComponent: requiredComponent, allowAnyLane: true);
                if (open.HasValue)
                {
                    var openRoad = open.Value.IsForwardEnd
                        ? open.Value.Node.BackwardItem as Road
                        : open.Value.Node.ForwardItem as Road;
                    var openRoadLanes = openRoad is not null ? GetRoadLaneCount(openRoad.RoadType.ToString()) : 1;
                    var matchedAccessLook = openRoadLanes >= 2 && openRoad is not null
                        ? openRoad.RoadType.ToString()
                        : accessRoadLook;
                    if (IsFerryAccessArmCompatible(openRoadLanes, portEntranceLanes, matchedAccessLook))
                    {
                        var res = PlaceAndConnectPrefabToOpenRoadNode(
                            graph, candidate, ppd, pmd,
                            open.Value.Node, open.Value.IsForwardEnd,
                            city.Tile, city.OffX, city.OffZ, city.Y,
                            matchedAccessLook, "residential", 70f);
                        if (res.HasValue)
                        {
                            var pf = res.Value.Prefab;
                            var pos = res.Value.Pos;
                            var ferry = Ferry.Add(graph.Map, pos, new Token(tok));
                            ferry.Prefab = pf;
                            pf.Ferry = ferry;
                            pf.IsFerryEntrance = true;
                            graph.Bounds.Include(pos.X, pos.Z);
                            requiredComponent?.Add(pf.Uid);
                            var disp = string.IsNullOrWhiteSpace(city.DisplayName) ? fallbackLabel : city.DisplayName;
                            return (tok, $"{disp} Global Port");
                        }
                    }
                    else if (openRoadLanes == 2
                        && portEntranceLanes == 1
                        && GetRoadLaneCount(accessRoadLook) == 1
                        && openRoad is not null
                        && graph.Assets.PrefabCross2x1_3 is not null
                        && AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabCross2x1_3, out var transPpd, out var transPmd)
                        && transPpd is not null)
                    {
                        // Fallback C2 (P3-P2-04): When only a 2-lane open road is available for a 1-lane ferry port,
                        // insert a verified 2x1 transition T-junction (mod_ger_75: 2L main <-> 1L side arm) so EVERY
                        // road-to-prefab connection is 100% lane-matched!
                        var transPair = FindOppositeNodePair(transPpd);
                        var transLanes = ComputePrefabNodeLaneCounts(transPpd);
                        if (transPair.HasValue
                            && transPair.Value.InIdx == 0
                            && transLanes.Length > transPair.Value.OutIdx
                            && transLanes[0] == 2
                            && transLanes[transPair.Value.OutIdx] == 2)
                        {
                            var oneLaneSides = transPair.Value.SideNodes
                                .Where(s => s < transLanes.Length && transLanes[s] == 1)
                                .ToList();
                            if (oneLaneSides.Count > 0)
                            {
                                var openNode = open.Value.Node;
                                var openPos = openNode.Position;
                                var twoLaneLook = openRoad.RoadType.ToString();
                                var outDir = new Vector2(0f, -1f);
                                if (open.Value.IsForwardEnd)
                                {
                                    var d = new Vector2(openRoad.ForwardNode.Position.X - openRoad.Node.Position.X, openRoad.ForwardNode.Position.Z - openRoad.Node.Position.Z);
                                    if (d.LengthSquared() > 1e-4f) outDir = Vector2.Normalize(d);
                                }
                                else
                                {
                                    var d = new Vector2(openRoad.Node.Position.X - openRoad.ForwardNode.Position.X, openRoad.Node.Position.Z - openRoad.ForwardNode.Position.Z);
                                    if (d.LengthSquared() > 1e-4f) outDir = Vector2.Normalize(d);
                                }

                                var spanHalf = 0.5f * Vector3.Distance(
                                    transPpd.Nodes[transPair.Value.InIdx].Position,
                                    transPpd.Nodes[transPair.Value.OutIdx].Position);
                                var transCenter2D = new Vector2(openPos.X, openPos.Z) + outDir * (65f + spanHalf);
                                var rawTransY = SampleElevAtWorld(city.Tile, transCenter2D.X, transCenter2D.Y, city.OffX, city.OffZ, openPos.Y);
                                var transY = Math.Clamp(rawTransY, openPos.Y - 2.0f, openPos.Y + 2.0f);
                                var transYaw = open.Value.IsForwardEnd
                                    ? ComputePrefabYawForNode0(transPpd.Nodes[0].Direction, outDir)
                                    : ComputePrefabYawForNode0(transPpd.Nodes[0].Direction, -outDir);
                                var transNode0Pos = open.Value.IsForwardEnd
                                    ? new Vector3(transCenter2D.X - outDir.X * spanHalf, transY, transCenter2D.Y - outDir.Y * spanHalf)
                                    : new Vector3(transCenter2D.X + outDir.X * spanHalf, transY, transCenter2D.Y + outDir.Y * spanHalf);
                                var transPrefab = Prefab.Add(
                                    graph.Map, transNode0Pos, graph.Assets.PrefabCross2x1_3.Token,
                                    transPpd, transPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, transYaw));
                                var placedTrans = new PlacedJunction(transCenter2D, transPrefab, transPpd, transYaw, transLanes);
                                var usedTransArm = open.Value.IsForwardEnd ? (ushort)0 : (ushort)transPair.Value.OutIdx;
                                placedTrans.UsedNodes.Add(usedTransArm);

                                Road? transRoad = null;
                                var attachedPort = false;
                                try
                                {
                                    foreach (var armIdx in oneLaneSides)
                                    {
                                        if (!IsFerryAccessArmCompatible(placedTrans.GetArmLaneCount(armIdx), portEntranceLanes, accessRoadLook))
                                            continue;
                                        var lot = TryComputeDryLotPosAlongArm(graph, placedTrans, armIdx, city.Tile, city.OffX, city.OffZ, [80f, 100f, 65f], strictGroundedOnly: false);
                                        if (!lot.HasValue) continue;

                                        // Connect 2L open road -> 2L transition arm first, then 1L transition arm -> 1L ferry port.
                                        if (transRoad is null)
                                        {
                                            if (open.Value.IsForwardEnd)
                                            {
                                                transRoad = Road.Add(graph.Map, openPos, transPrefab.Nodes[0].Position, twoLaneLook, 12f, 12f);
                                                ConfigureRoadSegment(transRoad, "primary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                                                transRoad.Node.Merge(openNode);
                                                transPrefab.Attach(0, transRoad.ForwardNode);
                                            }
                                            else
                                            {
                                                transRoad = Road.Add(graph.Map, transPrefab.Nodes[usedTransArm].Position, openPos, twoLaneLook, 12f, 12f);
                                                ConfigureRoadSegment(transRoad, "primary", false, graph.GrassMat, null, null, null, 0, graph.Assets.IsAts, graph.Assets, isUrban: true);
                                                transPrefab.Attach(usedTransArm, transRoad.Node);
                                                transRoad.ForwardNode.Merge(openNode);
                                            }
                                        }

                                        var py = SampleElevAtWorld(city.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, city.OffX, city.OffZ, transY);
                                        var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                                        var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                                        var pf = Prefab.Add(graph.Map, pos, candidate.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                                        if (ConnectChildPrefabToJunctionArm(graph, placedTrans, armIdx, pf, accessRoadLook, "residential", out _, out _))
                                        {
                                            graph.AllPlacedJunctions.Add(placedTrans);
                                            graph.CreatedOsmRoads.Add(transRoad);
                                            graph.OsmRoadUids.Add(transRoad.Uid);
                                            graph.AllRoadSegments2D.Add(new RoadSeg2D(
                                                new Vector2(transRoad.Node.Position.X, transRoad.Node.Position.Z),
                                                new Vector2(transRoad.ForwardNode.Position.X, transRoad.ForwardNode.Position.Z),
                                                true));
                                            ReservePrefabClearance(graph.ReservedZones, transNode0Pos, transPpd, transYaw, 45f);
                                            ReservePrefabClearance(graph.ReservedZones, pos, ppd, yaw, 55f);
                                            var ferry = Ferry.Add(graph.Map, pos, new Token(tok));
                                            ferry.Prefab = pf;
                                            pf.Ferry = ferry;
                                            pf.IsFerryEntrance = true;
                                            graph.Bounds.Include(transCenter2D.X, transCenter2D.Y);
                                            graph.Bounds.Include(pos.X, pos.Z);
                                            requiredComponent?.Add(transRoad.Uid);
                                            requiredComponent?.Add(transPrefab.Uid);
                                            requiredComponent?.Add(pf.Uid);
                                            attachedPort = true;
                                            var disp = string.IsNullOrWhiteSpace(city.DisplayName) ? fallbackLabel : city.DisplayName;
                                            return (tok, $"{disp} Global Port");
                                        }
                                        graph.Map.Delete(pf);
                                    }
                                }
                                finally
                                {
                                    if (!attachedPort)
                                    {
                                        if (transRoad is not null) graph.Map.Delete(transRoad);
                                        graph.Map.Delete(transPrefab);
                                    }
                                }
                            }
                        }
                    }
                }

                // Fallback D: Extend a connected spur off starterComponent so even tiny or 2-lane-only regions get a lane-matched gateway port
                if (requiredComponent is not null)
                {
                    var spur = TryExtendConnectedSpur(graph, requiredComponent, city, accessRoadLook, spurLengthM: 180f);
                    if (!spur.HasValue && portEntranceLanes == 1 && GetRoadLaneCount(accessRoadLook) == 1)
                    {
                        var twoLaneSpurLook = graph.Assets.RoadBoulevard ?? graph.Assets.RoadMotorway;
                        if (!string.IsNullOrWhiteSpace(twoLaneSpurLook) && GetRoadLaneCount(twoLaneSpurLook) == 2)
                        {
                            spur = TryExtendTwoToOneTransitionSpur(graph, requiredComponent, city, twoLaneSpurLook, spurLengthM: 180f);
                        }
                    }
                    if (spur.HasValue)
                    {
                        foreach (var armIdx in spur.Value.SideNodes)
                        {
                            if (!IsFerryAccessArmCompatible(spur.Value.Junction.GetArmLaneCount(armIdx), portEntranceLanes, accessRoadLook))
                                continue;
                            var lot = TryComputeDryLotPosAlongArm(graph, spur.Value.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [80f, 100f, 65f], strictGroundedOnly: false);
                            if (!lot.HasValue) continue;
                            var py = SampleElevAtWorld(city.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, city.OffX, city.OffZ, city.Y);
                            var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                            var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                            var pf = Prefab.Add(graph.Map, pos, candidate.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                            if (ConnectChildPrefabToJunctionArm(graph, spur.Value.Junction, armIdx, pf, accessRoadLook, "residential", out _, out _))
                            {
                                var ferry = Ferry.Add(graph.Map, pos, new Token(tok));
                                ferry.Prefab = pf;
                                pf.Ferry = ferry;
                                pf.IsFerryEntrance = true;
                                ReservePrefabClearance(graph.ReservedZones, pos, ppd, yaw, 55f);
                                graph.Bounds.Include(pos.X, pos.Z);
                                requiredComponent.Add(pf.Uid);
                                var disp = string.IsNullOrWhiteSpace(city.DisplayName) ? fallbackLabel : city.DisplayName;
                                return (tok, $"{disp} Global Port");
                            }
                            graph.Map.Delete(pf);
                        }
                    }
                }
            }
        }
        return null;
    }

    private static string MakeFerryToken(string cityToken, string fallback)
    {
        var raw = $"p_{cityToken}";
        if (raw.Length > 12) raw = raw[..12].TrimEnd('_');
        return raw.Length >= 3 ? raw : fallback;
    }

    /// <summary>
    /// Verifies that a junction arm / open road, access road look, and ferry prefab entrance node
    /// all share an identical compatible lane count before attaching a port prefab (P3-P2-04).
    /// </summary>
    public static bool IsFerryAccessArmCompatible(int armLaneCount, int portEntranceLaneCount, string accessRoadLook) =>
        armLaneCount >= 1
        && portEntranceLaneCount >= 1
        && armLaneCount == portEntranceLaneCount
        && GetRoadLaneCount(accessRoadLook) == portEntranceLaneCount;

    private static bool TryPlaceConnectedFerryPort(
        RoadGraphState graph,
        CityRecord city,
        string portToken,
        VerifiedPrefabAsset portAsset,
        PrefabDescriptor ppd,
        TruckLib.Models.Model? pmd,
        string accessRoadLook,
        Vector2 desiredOffset,
        Vector2? avoidPort2D,
        HashSet<ulong>? requiredComponent,
        out Prefab? outPrefab,
        out Ferry? outFerry,
        out Road? outAccessRoad,
        float maxSearchDist = 1600f)
    {
        outPrefab = null;
        outFerry = null;
        outAccessRoad = null;
        var desired = new Vector2(city.X + desiredOffset.X, city.Z + desiredOffset.Y);
        Prefab? portPrefab = null;
        Road? accessRoad = null;
        Vector3 portPos = Vector3.Zero;
        var portEntranceLanes = ppd.Nodes.Count > 0 ? ComputePrefabNodeLaneCounts(ppd)[0] : 1;

        var candidates = FindConnectedJunctionsWithFreeArms(
            graph, desired, maxDist: maxSearchDist, minFreeArms: 1,
            requiredComponent: requiredComponent, requiredLaneCount: portEntranceLanes);
        if (candidates.Count == 0 && maxSearchDist > 2000f)
        {
            // Unrestricted search collects any free arm, then enforces strict entrance-lane compatibility below!
            candidates = FindConnectedJunctionsWithFreeArms(
                graph, desired, maxDist: maxSearchDist, minFreeArms: 1,
                requiredComponent: requiredComponent, requiredLaneCount: null);
        }
        foreach (var cand in candidates)
        {
            if (avoidPort2D.HasValue && Vector2.Distance(cand.Junction.Center, avoidPort2D.Value) < 550f)
                continue;
            foreach (var armIdx in cand.FreeArms)
            {
                var armLanes = cand.Junction.GetArmLaneCount(armIdx);
                var armAccessLook = armLanes >= 2
                    ? (graph.Assets.RoadBoulevard ?? graph.Assets.RoadMotorway ?? accessRoadLook)
                    : accessRoadLook;
                if (!IsFerryAccessArmCompatible(armLanes, portEntranceLanes, armAccessLook))
                    continue;
                var lot = TryComputeDryLotPosAlongArm(graph, cand.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [80f, 100f, 65f], strictGroundedOnly: true)
                    ?? TryComputeDryLotPosAlongArm(graph, cand.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [80f, 100f, 65f], strictGroundedOnly: false);
                if (!lot.HasValue) continue;
                var py = SampleElevAtWorld(city.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, city.OffX, city.OffZ, city.Y);
                var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                var pf = Prefab.Add(graph.Map, pos, portAsset.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                if (ConnectChildPrefabToJunctionArm(graph, cand.Junction, armIdx, pf, armAccessLook, "residential", out _, out _))
                {
                    portPrefab = pf;
                    accessRoad = pf.Nodes.Count > 0
                        ? (pf.Nodes[0].BackwardItem as Road ?? pf.Nodes[0].ForwardItem as Road)
                        : null;
                    portPos = pos;
                    ReservePrefabClearance(graph.ReservedZones, pos, ppd, yaw, 55f);
                    break;
                }
                graph.Map.Delete(pf);
            }
            if (portPrefab is not null) break;
        }

        if (portPrefab is null)
        {
            var split = TrySplitRoadWithCrossroad(graph, desired, maxDist: maxSearchDist, requiredComponent: requiredComponent);
            if (split.HasValue && (!avoidPort2D.HasValue || Vector2.Distance(split.Value.Junction.Center, avoidPort2D.Value) >= 500f))
            {
                foreach (var armIdx in split.Value.SideNodes)
                {
                    if (!IsFerryAccessArmCompatible(split.Value.Junction.GetArmLaneCount(armIdx), portEntranceLanes, accessRoadLook))
                        continue;
                    var lot = TryComputeDryLotPosAlongArm(graph, split.Value.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [80f, 100f, 65f], strictGroundedOnly: true)
                        ?? TryComputeDryLotPosAlongArm(graph, split.Value.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [80f, 100f, 65f], strictGroundedOnly: false);
                    if (!lot.HasValue) continue;
                    var py = SampleElevAtWorld(city.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, city.OffX, city.OffZ, city.Y);
                    var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                    var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                    var pf = Prefab.Add(graph.Map, pos, portAsset.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                    if (ConnectChildPrefabToJunctionArm(graph, split.Value.Junction, armIdx, pf, accessRoadLook, "residential", out _, out _))
                    {
                        portPrefab = pf;
                        accessRoad = pf.Nodes.Count > 0
                            ? (pf.Nodes[0].BackwardItem as Road ?? pf.Nodes[0].ForwardItem as Road)
                            : null;
                        portPos = pos;
                        ReservePrefabClearance(graph.ReservedZones, pos, ppd, yaw, 55f);
                        break;
                    }
                    graph.Map.Delete(pf);
                }
            }
        }

        // Never fall back to placing a detached, roadless ferry port prefab!
        if (portPrefab is null)
        {
            return false;
        }

        var ferry = Ferry.Add(graph.Map, portPos, new Token(portToken));
        ferry.Prefab = portPrefab;
        portPrefab.Ferry = ferry;
        portPrefab.IsFerryEntrance = true;
        graph.Bounds.Include(portPos.X, portPos.Z);
        outPrefab = portPrefab;
        outFerry = ferry;
        outAccessRoad = accessRoad;
        return true;
    }

    /// <summary>
    /// Prioritizes landmarks, roadside buildings along exported streets, urban-center buildings,
    /// and tall/prominent structures up to the configurable per-tile building density budget,
    /// matching measured 3D PMG heights + regional style + 85m spatial anti-cloning + full Look/Variant cycling
    /// and aligning roadside facades cleanly facing their adjacent street.
    /// </summary>
    private static (int Placed, int Roadside, int Landmarks, int CornerCount) PlacePrioritizedBuildings(
        Map map,
        List<VerifiedModelAsset> models,
        TileVectorsDto tile,
        float offX,
        float offZ,
        int budget,
        List<RoadSeg2D> tileRoadSegs,
        List<Vector2> urbanCenters2D,
        List<(Vector2 Center, float Radius)> reservedZones,
        List<Vector2> outBuildingCenters2D,
        BoundsTracker bounds,
        Func<float, float, float>? sampleConformedSurfaceY = null,
        string preferredStyleTag = "general",
        HashSet<string>? outUniqueModels = null,
        HashSet<string>? outUniqueLookVariants = null,
        HashSet<ulong>? skipBuildingIds = null,
        List<VerifiedModelAsset>? cornerBuildings = null,
        List<Vector2>? placedJunctionCenters2D = null)
    {
        if (budget <= 0 || models.Count == 0 || tile.Buildings.Count == 0)
            return (0, 0, 0, 0);

        // Build 100m spatial index of road segments for O(1) roadside distance & alignment queries
        const float roadCell = 100f;
        var roadGrid = new Dictionary<(int, int), List<RoadSeg2D>>();
        foreach (var seg in tileRoadSegs)
        {
            var minCx = (int)MathF.Floor(MathF.Min(seg.A.X, seg.B.X) / roadCell);
            var maxCx = (int)MathF.Floor(MathF.Max(seg.A.X, seg.B.X) / roadCell);
            var minCz = (int)MathF.Floor(MathF.Min(seg.A.Y, seg.B.Y) / roadCell);
            var maxCz = (int)MathF.Floor(MathF.Max(seg.A.Y, seg.B.Y) / roadCell);
            for (var cz = minCz; cz <= maxCz; cz++)
            {
                for (var cx = minCx; cx <= maxCx; cx++)
                {
                    if (!roadGrid.TryGetValue((cx, cz), out var list))
                    {
                        list = [];
                        roadGrid[(cx, cz)] = list;
                    }
                    list.Add(seg);
                }
            }
        }

        (float MinAnyDist, float MinMajorDist, Vector2 NearestDir, float MaxAllowedModelRadius, Vector2 NearestProj) QueryRoadInfo(Vector2 pt)
        {
            var cx = (int)MathF.Floor(pt.X / roadCell);
            var cz = (int)MathF.Floor(pt.Y / roadCell);
            var bestAny2 = float.MaxValue;
            var bestMaj2 = float.MaxValue;
            var bestDir = Vector2.Zero;
            var bestProj = pt;
            var minRoadAllowance = float.MaxValue;
            for (var dz = -1; dz <= 1; dz++)
            {
                for (var dx = -1; dx <= 1; dx++)
                {
                    if (!roadGrid.TryGetValue((cx + dx, cz + dz), out var list)) continue;
                    foreach (var seg in list)
                    {
                        var ab = seg.B - seg.A;
                        var lenSq = ab.LengthSquared();
                        if (lenSq < 1e-4f) continue;
                        var t = Math.Clamp(Vector2.Dot(pt - seg.A, ab) / lenSq, 0f, 1f);
                        var proj = seg.A + ab * t;
                        var d2 = Vector2.DistanceSquared(pt, proj);
                        var dist = MathF.Sqrt(d2);
                        // Conservative clearance against EVERY nearby road's actual carriageway half-width + 3.5m sidewalk/verge
                        var allowance = dist - (seg.HalfWidthM + 3.5f);
                        if (allowance < minRoadAllowance) minRoadAllowance = allowance;
                        if (d2 < bestAny2)
                        {
                            bestAny2 = d2;
                            bestDir = ab / MathF.Sqrt(lenSq);
                            bestProj = proj;
                        }
                        if (seg.IsMajor && d2 < bestMaj2) bestMaj2 = d2;
                    }
                }
            }
            return (
                bestAny2 < float.MaxValue ? MathF.Sqrt(bestAny2) : float.MaxValue,
                bestMaj2 < float.MaxValue ? MathF.Sqrt(bestMaj2) : float.MaxValue,
                bestDir,
                minRoadAllowance,
                bestProj);
        }

        static float FootprintAreaApprox(List<double[]> fp)
        {
            var area = 0.0;
            for (var i = 0; i < fp.Count; i++)
            {
                var a = fp[i];
                var b = fp[(i + 1) % fp.Count];
                area += a[0] * b[1] - b[0] * a[1];
            }
            return (float)(Math.Abs(area) * 0.5);
        }

        var scored = new List<(BuildingDto B, Vector2 Center2D, float Score, bool IsRoadside, float RoadDist, Vector2 RoadDir, float MaxAllowedRadius, Vector2 NearestProj)>(tile.Buildings.Count);
        foreach (var b in tile.Buildings)
        {
            if (skipBuildingIds is not null && skipBuildingIds.Contains(b.Id)) continue;
            if (b.FootprintXy.Count < 3) continue;
            var cx = (float)b.FootprintXy.Average(p => p[0]) + offX;
            var cz = (float)b.FootprintXy.Average(p => p[1]) + offZ;
            var center2D = new Vector2(cx, cz);

            if (IsWaterCell(tile.Landcover, cx - offX, cz - offZ)) continue;

            var (roadDist, majorDist, roadDir, maxRoadRadius, nearestProj) = QueryRoadInfo(center2D);
            var minZoneRadius = float.MaxValue;
            foreach (var z in reservedZones)
            {
                var za = Vector2.Distance(center2D, z.Center) - z.Radius;
                if (za < minZoneRadius) minZoneRadius = za;
            }
            var maxAllowedRadius = MathF.Min(maxRoadRadius, minZoneRadius);
            if (roadDist < 12.5f || maxAllowedRadius < 3.5f) continue;

            var score = 0f;
            var isRoadside = roadDist <= 95f;
            if (b.Landmark) score += 1000f;
            if (majorDist <= 55f) score += 460f;
            else if (majorDist <= 95f) score += 320f;
            else if (roadDist <= 55f) score += 280f;
            else if (roadDist <= 95f) score += 160f;
            else if (roadDist <= 170f) score += 60f;

            if (urbanCenters2D.Count > 0)
            {
                var minUrban2 = float.MaxValue;
                foreach (var uc in urbanCenters2D)
                {
                    var d2 = Vector2.DistanceSquared(center2D, uc);
                    if (d2 < minUrban2) minUrban2 = d2;
                }
                if (minUrban2 <= 280f * 280f) score += 260f;
                else if (minUrban2 <= 650f * 650f) score += 150f;
                else if (minUrban2 <= 1300f * 1300f) score += 70f;
            }

            if (b.HeightM >= 22f) score += 180f;
            else if (b.HeightM >= 14f) score += 110f;
            else if (b.HeightM >= 9f) score += 40f;

            var area = FootprintAreaApprox(b.FootprintXy);
            if (area >= 400f) score += 90f;
            else if (area >= 150f) score += 45f;

            if (b.UseKind is "commercial" or "office" or "retail" or "apartments" or "industrial" or "warehouse")
            {
                score += 65f;
            }

            scored.Add((b, center2D, score, isRoadside, roadDist, roadDir, maxAllowedRadius, nearestProj));
        }

        scored.Sort((a, b) =>
        {
            var cmp = b.Score.CompareTo(a.Score);
            return cmp != 0 ? cmp : a.B.Id.CompareTo(b.B.Id);
        });

        // Spatial grid for building spacing (11.5m for detached homes so real residential streets don't skip
        // neighboring houses, 14m for large blocks) AND 85m anti-cloning!
        const float bldCell = 45f;
        const float houseSpacingSq = 11.5f * 11.5f;
        const float blockSpacingSq = 14f * 14f;
        const float antiCloneDistSq = 85f * 85f;
        var placedGrid = new Dictionary<(int, int), List<(Vector2 Pos, string Token)>>();

        bool CheckNeighborhood(Vector2 pt, bool isSmallHouse, out HashSet<string> nearbyTokens)
        {
            nearbyTokens = [];
            var minSpSq = isSmallHouse ? houseSpacingSq : blockSpacingSq;
            var gx = (int)MathF.Floor(pt.X / bldCell);
            var gz = (int)MathF.Floor(pt.Y / bldCell);
            for (var dz = -2; dz <= 2; dz++)
            {
                for (var dx = -2; dx <= 2; dx++)
                {
                    if (!placedGrid.TryGetValue((gx + dx, gz + dz), out var list)) continue;
                    foreach (var (pos, tok) in list)
                    {
                        var d2 = Vector2.DistanceSquared(pt, pos);
                        if (d2 < minSpSq) return true;
                        if (d2 < antiCloneDistSq) nearbyTokens.Add(tok);
                    }
                }
            }
            return false;
        }

        var placed = 0;
        var roadside = 0;
        var landmarks = 0;
        var cornerCount = 0;

        foreach (var cand in scored)
        {
            if (placed >= budget) break;
            var isSmallHouse = cand.B.HeightM <= 10.5f && cand.B.UseKind is "house" or "detached" or "semidetached_house" or "terrace" or "bungalow" or "residential" or "yes" or null;
            var tooClose = CheckNeighborhood(cand.Center2D, isSmallHouse, out var nearbyTokens);
            if (!cand.B.Landmark && tooClose) continue;

            // Prefer authentic L-shaped European corner blocks at urban street intersections (within 46m of a junction!)
            VerifiedModelAsset? chosen = null;
            var chosenVariant = "default";
            var chosenLook = "default";
            var isCornerSlot = cornerBuildings is { Count: > 0 }
                && placedJunctionCenters2D is { Count: > 0 }
                && cand.B.HeightM >= 9.5f
                && cand.B.UseKind is not ("industrial" or "warehouse" or "factory")
                && placedJunctionCenters2D.Any(jc => Vector2.DistanceSquared(jc, cand.Center2D) <= 46f * 46f);
            if (isCornerSlot)
            {
                var fitCorners = cornerBuildings!.Where(cm => cm.MaxRadiusM <= cand.MaxAllowedRadius).ToList();
                var freshCorners = fitCorners.Where(cm => !nearbyTokens.Contains(cm.Token)).ToList();
                var cPool = freshCorners.Count > 0 ? freshCorners : fitCorners;
                if (cPool.Count > 0)
                {
                    var ch = cand.B.Id * 11400714819323198485UL ^ (ulong)Math.Abs((int)cand.Center2D.X * 73856093);
                    chosen = cPool[(int)(ch % (ulong)cPool.Count)];
                    var cLooks = chosen.AllLooks is { Count: > 0 } ? chosen.AllLooks : [chosen.Look];
                    var cVars = chosen.AllVariants is { Count: > 0 } ? chosen.AllVariants : [chosen.Variant];
                    chosenLook = cLooks[(int)((ch >> 17) % (ulong)cLooks.Count)];
                    chosenVariant = cVars[(int)((ch >> 31) % (ulong)cVars.Count)];
                    cornerCount++;
                }
            }

            if (chosen is null)
            {
                // Pick diverse, height-matched, footprint-aspect-matched, regionally styled building strictly fitting
                // within the conservative yaw-invariant road-width & reserved-zone clearance radius!
                (chosen, chosenVariant, chosenLook) = PickDiverseBuildingModel(
                    models, cand.B, preferredStyleTag, nearbyTokens, cand.MaxAllowedRadius, cand.Center2D);
            }
            if (chosen is null) continue;

            // Enforce conservative model bounding radius against ALL nearby road widths and reserved zones regardless of rotation!
            if (chosen.MaxRadiusM > cand.MaxAllowedRadius) continue;

            // Align roadside buildings cleanly so their LONG windowed front facade faces strictly TOWARD the adjacent
            // street using the building->road normal vector (never a random 180-deg flip that turns storefronts backward)!
            var facadeRotFix = chosen.WidthM > chosen.DepthM * 1.05f ? MathF.PI * 0.5f : 0f;
            float yaw;
            if (cand.RoadDist <= 46f && cand.RoadDir.LengthSquared() > 0.5f)
            {
                var baseYaw = MathF.Atan2(cand.RoadDir.X, cand.RoadDir.Y) + facadeRotFix;
                var toRoad = cand.NearestProj - cand.Center2D;
                if (toRoad.LengthSquared() > 1e-4f)
                {
                    toRoad = Vector2.Normalize(toRoad);
                    // Front facade normal is perpendicular to the long wall axis (+X local when WidthM <= DepthM, +Z local when rotated +PI/2)
                    var frontLocal = chosen.WidthM > chosen.DepthM * 1.05f ? Vector2.UnitY : Vector2.UnitX;
                    var cosY = MathF.Cos(baseYaw);
                    var sinY = MathF.Sin(baseYaw);
                    var frontWorld = new Vector2(frontLocal.X * cosY + frontLocal.Y * sinY, -frontLocal.X * sinY + frontLocal.Y * cosY);
                    yaw = Vector2.Dot(frontWorld, toRoad) >= 0f ? baseYaw : baseYaw + MathF.PI;
                }
                else
                {
                    yaw = baseYaw;
                }
            }
            else
            {
                yaw = ComputeLongestEdgeYaw(cand.B.FootprintXy) + facadeRotFix;
            }

            var lx = cand.Center2D.X - offX;
            var lz = cand.Center2D.Y - offZ;
            float SampleY(float sx, float sz) =>
                sampleConformedSurfaceY is not null
                    ? sampleConformedSurfaceY(sx, sz)
                    : (tile.Elevation?.Sample(sx, sz, 4000f) ?? cand.B.GroundY);
            // Sample center + 4 foundation corners on the EXACT conformed BezierPatch surface and embed
            // foundation tightly at lowest corner so steep coastal/mountain slopes NEVER cause hovering!
            var footR = Math.Clamp(chosen.MaxRadiusM * 0.65f, 3.5f, 14f);
            var gyCenter = SampleY(lx, lz);
            var gyMin = MathF.Min(
                gyCenter,
                MathF.Min(
                    MathF.Min(SampleY(lx - footR, lz - footR), SampleY(lx + footR, lz - footR)),
                    MathF.Min(SampleY(lx - footR, lz + footR), SampleY(lx + footR, lz + footR))));
            var gy = gyMin - 0.50f;
            var model = TruckLib.ScsMap.Model.Add(map, new Vector3(cand.Center2D.X, gy, cand.Center2D.Y), chosen.Token, chosenVariant, chosenLook);
            model.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            // Tiered performance-optimized ViewDistance LOD: iconic landmarks (1500m) & tall skyline towers (1200m)
            // fill the distant horizon cleanly while small residential houses stream in at 500m for locked 60+ FPS!
            model.ViewDistance = cand.B.Landmark ? (ushort)1500
                : (cand.B.HeightM >= 18f || chosen.HeightM >= 18f) ? (ushort)1200
                : (cand.B.HeightM >= 10.5f || chosen.HeightM >= 11f || isCornerSlot) ? (ushort)800
                : (ushort)500;

            var gx = (int)MathF.Floor(cand.Center2D.X / bldCell);
            var gz = (int)MathF.Floor(cand.Center2D.Y / bldCell);
            if (!placedGrid.TryGetValue((gx, gz), out var list))
            {
                list = [];
                placedGrid[(gx, gz)] = list;
            }
            list.Add((cand.Center2D, chosen.Token));
            outBuildingCenters2D.Add(cand.Center2D);
            outUniqueModels?.Add(chosen.Token);
            outUniqueLookVariants?.Add($"{chosen.Token}|{chosenVariant}|{chosenLook}");
            bounds.Include(cand.Center2D.X, cand.Center2D.Y);
            placed++;
            if (cand.IsRoadside) roadside++;
            if (cand.B.Landmark) landmarks++;
        }

        return (placed, roadside, landmarks, cornerCount);
    }

    private static int PlaceUrbanStreetscapeProps(
        Map map,
        List<VerifiedModelAsset> urbanProps,
        Dictionary<ulong, OsmRoadMeta> osmRoadMeta,
        float offX,
        float offZ,
        List<(Vector2 Center, float Radius)> reservedZones,
        List<Vector2> buildingCenters2D,
        List<RoadSeg2D> allRoads2D,
        Vector2 spawnPos2D,
        BoundsTracker bounds,
        Func<float, float, float>? sampleConformedSurfaceY,
        bool isLeftHandTraffic)
    {
        if (urbanProps.Count == 0) return 0;
        var trees = urbanProps.Where(p => p.Category == "tree_street").ToList();
        var busStops = urbanProps.Where(p => p.Category == "bus_stop").ToList();
        var benches = urbanProps.Where(p => p.Category == "bench").ToList();
        var bins = urbanProps.Where(p => p.Category == "bin").ToList();
        var planters = urbanProps.Where(p => p.Category == "planter").ToList();
        var cafes = urbanProps.Where(p => p.Category == "cafe").ToList();
        var kiosks = urbanProps.Where(p => p.Category == "kiosk").ToList();
        var bikes = urbanProps.Where(p => p.Category == "bike").ToList();
        if (trees.Count == 0 && busStops.Count == 0 && benches.Count == 0 && planters.Count == 0) return 0;

        var placedProps = new List<Vector2>();
        var placedCount = 0;
        const int maxPropsPerTile = 420;
        var shoulderSign = isLeftHandTraffic ? -1f : 1f;

        // Spatial grid over ALL roads so NO street tree or bus stop EVER lands on an intersecting/adjacent road!
        const float rCell = 60f;
        var rGrid = new Dictionary<(int, int), List<RoadSeg2D>>();
        foreach (var s in allRoads2D)
        {
            var mnX = (int)MathF.Floor(MathF.Min(s.A.X, s.B.X) / rCell);
            var mxX = (int)MathF.Floor(MathF.Max(s.A.X, s.B.X) / rCell);
            var mnZ = (int)MathF.Floor(MathF.Min(s.A.Y, s.B.Y) / rCell);
            var mxZ = (int)MathF.Floor(MathF.Max(s.A.Y, s.B.Y) / rCell);
            for (var cz = mnZ; cz <= mxZ; cz++)
                for (var cx = mnX; cx <= mxX; cx++)
                {
                    if (!rGrid.TryGetValue((cx, cz), out var l)) { l = []; rGrid[(cx, cz)] = l; }
                    l.Add(s);
                }
        }

        bool TooCloseToAnyRoad(Vector2 pt, float minRoadClear)
        {
            var cx = (int)MathF.Floor(pt.X / rCell);
            var cz = (int)MathF.Floor(pt.Y / rCell);
            for (var dz = -1; dz <= 1; dz++)
                for (var dx = -1; dx <= 1; dx++)
                {
                    if (!rGrid.TryGetValue((cx + dx, cz + dz), out var list)) continue;
                    foreach (var s in list)
                    {
                        if (SegmentDistanceToPoint2D(s.A, s.B, pt) < minRoadClear) return true;
                    }
                }
            return false;
        }

        bool IsClearForProp(Vector2 pt, float padR, float minRoadClear)
        {
            if (pt.X < offX + 10f || pt.X > offX + 3990f || pt.Y < offZ + 10f || pt.Y > offZ + 3990f)
                return false;
            // Never block the truck spawn sightline!
            if (Vector2.DistanceSquared(pt, spawnPos2D) < 14f * 14f) return false;
            if (TooCloseToAnyRoad(pt, minRoadClear)) return false;
            foreach (var z in reservedZones)
            {
                var r = z.Radius + MathF.Max(padR, 3.5f);
                if (Vector2.DistanceSquared(pt, z.Center) < r * r) return false;
            }
            var bldPad = padR <= 2.8f ? 5.5f : 7.5f;
            foreach (var b in buildingCenters2D)
            {
                if (Vector2.DistanceSquared(pt, b) < bldPad * bldPad) return false;
            }
            foreach (var p in placedProps)
            {
                if (Vector2.DistanceSquared(pt, p) < 13f * 13f) return false;
            }
            return true;
        }

        var segCounter = 0;
        foreach (var rd in map.MapItems.Values.OfType<Road>().ToList())
        {
            if (placedCount >= maxPropsPerTile) break;
            if (!osmRoadMeta.TryGetValue(rd.Uid, out var meta) || !meta.IsUrban || meta.IsBridge || meta.IsTunnel)
                continue;
            var a = rd.Node.Position;
            var b = rd.ForwardNode.Position;
            var mid = (a + b) * 0.5f;
            if (mid.X < offX || mid.X > offX + 4000f || mid.Z < offZ || mid.Z > offZ + 4000f) continue;

            var delta = new Vector2(b.X - a.X, b.Z - a.Z);
            var segLen = delta.Length();
            if (segLen < 18f) continue;

            segCounter++;
            var dir = delta / segLen;
            var right = new Vector2(-dir.Y, dir.X) * shoulderSign;
            var halfW = GetRoadHalfWidthM(rd.RoadType.ToString());
            var rightEdge = rd.Right.RightEdge.ToString();
            var hasSidewalkOrCurb = rightEdge is "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15" or "un_sw_15" or "un_crb_15";
            if (!hasSidewalkOrCurb) continue;

            // Alternate bus stops, sidewalk cafes/kiosks, flower planters, bike racks, benches & boulevard trees!
            VerifiedModelAsset? prop = null;
            float latOffset;
            float minRoadClear;
            if (busStops.Count > 0 && meta.IsMajor && segCounter % 8 == 0)
            {
                prop = busStops[segCounter % busStops.Count];
                latOffset = halfW + 3.8f;
                minRoadClear = halfW + 3.2f;
            }
            else if (cafes.Count > 0 && segCounter % 11 == 0)
            {
                prop = cafes[segCounter % cafes.Count];
                latOffset = halfW + 4.4f;
                minRoadClear = halfW + 3.8f;
            }
            else if (kiosks.Count > 0 && segCounter % 13 == 0)
            {
                prop = kiosks[segCounter % kiosks.Count];
                latOffset = halfW + 4.4f;
                minRoadClear = halfW + 3.8f;
            }
            else if (planters.Count > 0 && segCounter % 5 == 0)
            {
                prop = planters[segCounter % planters.Count];
                latOffset = halfW + 2.4f;
                minRoadClear = halfW + 2.0f;
            }
            else if (bikes.Count > 0 && segCounter % 9 == 0)
            {
                prop = bikes[segCounter % bikes.Count];
                latOffset = halfW + 2.8f;
                minRoadClear = halfW + 2.3f;
            }
            else if (benches.Count > 0 && segCounter % 4 == 0)
            {
                prop = benches[segCounter % benches.Count];
                latOffset = halfW + 2.8f;
                minRoadClear = halfW + 2.3f;
            }
            else if (trees.Count > 0)
            {
                prop = trees[segCounter % trees.Count];
                latOffset = halfW + 5.8f; // boulevard shade trees sit right behind the 3m sidewalk (Collision=false)
                minRoadClear = halfW + 5.0f;
            }
            else
            {
                continue;
            }

            var sideMul = (segCounter % 2 == 0) ? 1f : -1f;
            var pos2 = new Vector2(mid.X, mid.Z) + right * (latOffset * sideMul);
            if (!IsClearForProp(pos2, prop.MaxRadiusM, minRoadClear)) continue;

            var gy = sampleConformedSurfaceY is not null
                ? sampleConformedSurfaceY(pos2.X - offX, pos2.Y - offZ)
                : mid.Y;
            // Ground sidewalk props directly at street/sidewalk level if near conformed height
            if (MathF.Abs(gy - mid.Y) < 1.5f) gy = MathF.Min(mid.Y, gy + 0.15f);

            var lookList = prop.AllLooks is { Count: > 0 } ? prop.AllLooks : [prop.Look];
            var varList = prop.AllVariants is { Count: > 0 } ? prop.AllVariants : [prop.Variant];
            var chosenLook = lookList[segCounter % lookList.Count];
            var chosenVar = varList[(segCounter / 3) % varList.Count];

            var mdl = TruckLib.ScsMap.Model.Add(map, new Vector3(pos2.X, gy, pos2.Y), prop.Token, chosenVar, chosenLook);
            var faceYaw = MathF.Atan2(dir.X, dir.Y) + (sideMul < 0 ? MathF.PI : 0f);
            mdl.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, faceYaw);
            mdl.Collision = false; // Zero mirror snagging along sidewalks while remaining 100% visible!
            mdl.ViewDistance = 400;
            placedProps.Add(pos2);
            bounds.Include(pos2.X, pos2.Y);
            placedCount++;

            if (prop.Category == "bus_stop" && bins.Count > 0 && placedCount < maxPropsPerTile)
            {
                var bin = bins[segCounter % bins.Count];
                var binPos2 = pos2 + dir * 3.4f;
                var binMdl = TruckLib.ScsMap.Model.Add(map, new Vector3(binPos2.X, gy, binPos2.Y), bin.Token, bin.Variant, bin.Look);
                binMdl.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, faceYaw);
                binMdl.Collision = false;
                binMdl.ViewDistance = 250;
                placedCount++;
            }
        }

        return placedCount;
    }

    private static string SanitizeSiiString(string raw)
    {
        var sb = new StringBuilder(raw.Length);
        foreach (var ch in raw)
        {
            if (ch >= ' ' && ch != '"' && ch != '\\')
            {
                sb.Append(ch);
            }
        }
        return sb.Length > 0 ? sb.ToString() : "WorldForgeCity";
    }

    private static string MakeCityToken(string name, ulong id, HashSet<string> used, string? partTag = null)
    {
        var prefix = partTag is null ? "wf_" : $"p{partTag}_";
        var sb = new StringBuilder(prefix);
        foreach (var ch in name.ToLowerInvariant())
        {
            if ((ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9'))
                sb.Append(ch);
            else if (sb.Length > prefix.Length && sb[^1] != '_')
                sb.Append('_');
            if (sb.Length >= 10) break;
        }
        var baseTok = sb.ToString().TrimEnd('_');
        if (baseTok.Length <= prefix.Length) baseTok = $"{prefix}c{id % 99999:x5}";
        var candidate = baseTok;
        if (used.Contains(candidate))
        {
            candidate = $"{baseTok[..Math.Min(9, baseTok.Length)]}_{id % 99:D2}";
        }
        used.Add(candidate);
        return candidate;
    }

    private static int RoadPriority(string roadClass) => roadClass switch
    {
        "motorway" or "motorway_link" or "trunk" or "trunk_link" => 0,
        "primary" or "primary_link" => 1,
        "secondary" or "secondary_link" => 2,
        "tertiary" or "tertiary_link" => 3,
        "residential" or "unclassified" or "living_street" => 4,
        _ => 5,
    };

    private static float PolylineLength(List<Vector3> pts)
    {
        var len = 0f;
        for (var i = 1; i < pts.Count; i++)
        {
            len += Vector3.Distance(pts[i - 1], pts[i]);
        }
        return len;
    }

    /// <summary>
    /// Converts WorldForge SCS world `(worldX, worldZ)` back to `(lat, lon)` matching Rust
    /// `LocalProjector::new_for_span` (inverse local Web Mercator for continental/global/polar
    /// spans where `|projectionSpanLonDeg| > 12` or `|originSwLat| > 83`, local metric tangent
    /// plane for compact city/regional maps). Because `Z = 0` is the NORTH edge of tile
    /// `t+0000+0000` and `Z = 4000` is the SOUTH edge, `northM = (4000.0 - worldZ) * scaleDiv`.
    /// </summary>
    public static (double Lat, double Lon) ApproxLatLonFromWorld(
        double originSwLat,
        double originSwLon,
        double worldX,
        double worldZ,
        double scaleDiv,
        double? projectionSpanLonDeg = null)
    {
        var eastM = worldX * scaleDiv;
        var northM = (4000.0 - worldZ) * scaleDiv;
        var spanLon = projectionSpanLonDeg ?? 0.0;
        if (Math.Abs(spanLon) > 12.0 || Math.Abs(originSwLat) > 83.0)
        {
            const double wgs84A = 6_378_137.0;
            const double maxMercatorLat = 85.051_128;
            var clampedLat = Math.Clamp(originSwLat, -maxMercatorLat, maxMercatorLat);
            var clampedLon = Math.Clamp(originSwLon, -180.0, 180.0);
            var originLatRad = clampedLat * Math.PI / 180.0;
            var webX0 = wgs84A * (clampedLon * Math.PI / 180.0);
            var webY0 = wgs84A * Math.Log(Math.Tan(Math.PI / 4.0 + originLatRad * 0.5));
            var webScale = Math.Abs(spanLon) > 90.0
                ? 1.0
                : Math.Max(Math.Cos(originLatRad), 0.1);
            var wx = webX0 + eastM / webScale;
            var wy = webY0 + northM / webScale;
            var lonRaw = (wx / wgs84A) * (180.0 / Math.PI);
            var lonWrapped = (((lonRaw + 180.0) % 360.0) + 360.0) % 360.0 - 180.0;
            var latRad = 2.0 * Math.Atan(Math.Exp(wy / wgs84A)) - Math.PI * 0.5;
            var latClamped = Math.Clamp(latRad * 180.0 / Math.PI, -maxMercatorLat, maxMercatorLat);
            return (latClamped, lonWrapped);
        }
        var lat = originSwLat + northM / 111_320.0;
        var lon = originSwLon + eastM / (111_320.0 * Math.Max(0.1, Math.Cos(originSwLat * Math.PI / 180.0)));
        return (lat, lon);
    }

    /// <summary>
    /// Validates a resolved country/state token against the installed game's `def/country/*.sui`
    /// table so unmapped enclaves (e.g. Liechtenstein) or unowned DLC states never emit broken refs.
    /// </summary>
    public static string ResolveValidRegion(
        string candidate,
        string fallbackRegion,
        Dictionary<string, byte>? countryIds)
    {
        if (countryIds is null || countryIds.Count == 0)
        {
            return candidate == "unknown" ? fallbackRegion : candidate;
        }
        if (candidate != "unknown" && countryIds.ContainsKey(candidate))
        {
            return candidate;
        }
        if (string.Equals(candidate, "liechtenstein", StringComparison.OrdinalIgnoreCase)
            && countryIds.ContainsKey("switzerland"))
        {
            return "switzerland";
        }
        if (countryIds.ContainsKey(fallbackRegion))
        {
            return fallbackRegion;
        }
        return countryIds.Keys.OrderBy(k => k, StringComparer.OrdinalIgnoreCase).First();
    }

    private static double LiechtensteinWestRhineLon(double lat) =>
        lat <= 47.14 ? 9.476 + (lat - 47.05) / 0.09 * 0.024
        : lat <= 47.21 ? 9.500 - (lat - 47.14) / 0.07 * 0.002
        : 9.498 + (lat - 47.21) / 0.04 * 0.024;

    private static double FranceGermanyRhineLon(double lat) =>
        lat <= 48.57 ? 7.59 + (lat - 47.59) / 0.98 * 0.21
        : 7.80 + (lat - 48.57) / 0.40 * 0.43;

    private static double NetherlandsEastBorderLon(double lat) =>
        lat <= 51.40 ? 6.021 + (lat - 50.755) / 0.645 * 0.16
        : lat <= 51.85 ? 6.181 - (lat - 51.40) / 0.45 * 0.18
        : lat <= 52.30 ? 6.001 + (lat - 51.85) / 0.45 * 1.05
        : 7.051 + (lat - 52.30) / 0.90 * 0.15;

    private static double BelgiumEastBorderLon(double lat) =>
        lat <= 50.13 ? 6.14
        : 6.14 - (lat - 50.13) / 0.625 * 0.119; // Vaals tri-border at (50.755, 6.021)

    private static double GermanyPolandBorderLon(double lat) =>
        lat <= 52.35 ? 14.72 - (lat - 51.15) / 1.20 * 0.17
        : 14.55 - (lat - 52.35) / 1.57 * 0.33;

    public static string ResolveEts2Country(double lat, double lon)
    {
        // 1. Liechtenstein (between Rhine west border with Switzerland and Vorarlberg east/NE border with Austria)
        if (lat is >= 47.048 and <= 47.271 && lon is >= 9.470 and <= 9.640)
        {
            var rhineLon = LiechtensteinWestRhineLon(lat);
            var isAustriaSide = (lat >= 47.215 && lon >= 9.566)
                || lat >= 47.248
                || (lat >= 47.190 && lon >= 9.595)
                || lon >= 9.635;
            if (isAustriaSide) return "austria";
            if (lon >= rhineLon) return "liechtenstein";
            return "switzerland";
        }
        // 2. Luxembourg
        if (lat is >= 49.44 and <= 50.19 && lon is >= 5.73 and <= 6.54)
        {
            if (lon > 6.37 && lat < 49.65) return "germany";
            if (lat < 49.48 && lon < 6.37) return "france";
            return "luxembourg";
        }
        // 3. Netherlands (north of 51.35 west of Limburg, dipping to 50.755 in South Limburg to Vaals tri-point 50.755, 6.021)
        var nlSouthLat = lon >= 5.65 ? 50.755 : 51.35;
        if (lat >= nlSouthLat && lat <= 53.56 && lon is >= 3.35 and <= 7.25 && lon < NetherlandsEastBorderLon(lat))
            return "netherlands";
        // 4. Belgium (south of NL, west of DE-BE border; Kelmis/Vaals 50.755, 6.021)
        if (lat is >= 49.50 and <= 51.51 && lon is >= 2.54 and <= 6.41 && lon < BelgiumEastBorderLon(lat))
            return "belgium";
        // 5. Vorarlberg / Austria north of Liechtenstein
        if (lat is >= 47.27 and <= 47.65 && lon is >= 9.53 and <= 10.20) return "austria";
        // 6. Switzerland
        if (lat is >= 45.82 and <= 47.81 && lon is >= 5.95 and <= 10.50)
        {
            if (lat < 45.825 || (lat < 45.95 && lon > 9.10)) return "italy";
            if (lat > 47.30 && lon > 9.65) return "austria";
            if (lat > 47.59 && lon > 7.59 && lat > 47.68) return "germany";
            return "switzerland";
        }
        // 7a. Slovakia (Bratislava / Danube / Carpathians, checked before overlapping Austria/Czech/Poland rectangles)
        if (lat is >= 47.73 and <= 49.61 && lon is >= 16.84 and <= 22.56)
        {
            var maxSkLat = lon < 18.85 ? 49.55 : 49.45;
            if (lat <= maxSkLat && (lon >= 17.16 || lat >= 48.05))
                return "slovakia";
        }
        // 7. Austria
        if (lat is >= 46.37 and <= 49.02 && lon is >= 9.53 and <= 17.16)
        {
            if (lat > 47.65 && lon < 12.90) return "germany";
            return "austria";
        }
        // 8. Denmark
        if (lat is >= 54.82 and <= 57.75 && lon is >= 8.07 and <= 15.19) return "denmark";
        // 9. Czech Republic
        if (lat is >= 48.55 and <= 51.06 && lon is >= 12.09 and <= 18.86)
        {
            if (lon < 12.25 && lat > 50.20) return "germany";
            return "czech";
        }
        // 9b. British Isles (Ireland & United Kingdom) checked BEFORE France using the exact English Channel
        // line matching IsLeftHandDrivingRegion so Brighton/Dover/Plymouth resolve to UK while Calais/Normandy stay France!
        if (lat is >= 51.40 and <= 55.38 && lon is >= -10.50 and <= -5.99)
        {
            if (!(lat >= 54.05 && lon >= -8.15)) return "ireland";
        }
        var ukChannelMinLat = lon > -1.0 ? 50.65 + (lon + 1.0) * 0.16 : 49.85;
        if (lat >= ukChannelMinLat && lat <= 60.85 && lon is >= -8.18 and <= 1.76) return "uk";
        // 10. France (respecting real Rhine river border with DE AND Pyrenees border with ES so Barcelona/Bilbao stay Spain!)
        if (lat is >= 41.33 and <= 51.09 && lon is >= -5.14 and <= 9.60)
        {
            if (lat is >= 41.33 and <= 43.05 && lon is >= 8.50 and <= 9.60) return "france"; // Corsica
            var pyreneesMinLat = lon < -1.78 ? 43.40
                : lon <= 3.30 ? 43.36 - (lon + 1.78) * 0.186
                : 42.30;
            var maxFrLon = lat < 47.59 ? 7.60
                : lat <= 48.97 ? FranceGermanyRhineLon(lat)
                : lat <= 49.47 ? 8.23 - (lat - 48.97) / 0.50 * 1.86
                : 4.85;
            if (lat >= pyreneesMinLat && lon <= maxFrLon) return "france";
        }
        // 11. Germany (respecting Oder-Neisse border with Poland)
        if (lat is >= 47.27 and <= 55.06 && lon is >= 5.87 and <= 15.04)
        {
            if (lat >= 51.15 && lon > GermanyPolandBorderLon(lat)) return "poland";
            return "germany";
        }
        // 12. Iberia: Portugal & Spain
        if (lat is >= 36.96 and <= 42.15 && lon is >= -9.50 and <= -6.19)
        {
            var maxPtLon = lat >= 41.2 ? -6.50 : lat >= 38.0 ? -6.95 : -7.40;
            if (lon <= maxPtLon) return "portugal";
        }
        if (lat is >= 36.00 and <= 43.79 && lon is >= -9.30 and <= 3.33) return "spain";
        // 14. Italy (follow the Adriatic coastline NW->SE so Slovenia/Croatia/Bosnia are never swallowed!)
        if (lat is >= 36.65 and <= 47.09 && lon is >= 6.63 and <= 18.52)
        {
            var maxItLon = lat >= 45.35 ? 13.85
                : lat >= 43.00 ? 13.95
                : lat >= 41.40 ? 16.25
                : 18.52;
            if (lon <= maxItLon) return "italy";
        }
        // 15. Central / Southeast Europe & Balkans
        if (lat is >= 45.42 and <= 46.88 && lon is >= 13.38 and <= 16.61 && (lon < 15.65 || lat >= 46.15))
            return "slovenia";
        if (lat is >= 45.74 and <= 48.59 && lon is >= 16.11 and <= 22.90 && (lat >= 46.20 || lon >= 17.50))
            return "hungary";
        if (lat is >= 42.39 and <= 46.55 && lon is >= 13.49 and <= 19.45)
        {
            if (lat is >= 42.55 and <= 45.27 && lon is >= 15.72 and <= 19.62 && lat < 45.05 && lon > 16.45)
                return "bosnia";
            return "croatia";
        }
        if (lat is >= 41.85 and <= 43.56 && lon is >= 18.43 and <= 20.36) return "montenegro";
        if (lat is >= 39.65 and <= 42.66 && lon is >= 19.26 and <= 21.06) return "albania";
        if (lat is >= 40.85 and <= 42.37 && lon is >= 20.45 and <= 23.04) return "north_macedonia";
        if (lat is >= 42.23 and <= 46.19 && lon is >= 18.84 and <= 23.01) return "serbia";
        if (lat is >= 43.62 and <= 48.26 && lon is >= 20.26 and <= 29.72) return "romania";
        if (lat is >= 41.24 and <= 44.22 && lon is >= 22.36 and <= 28.61) return "bulgaria";
        if (lat is >= 34.80 and <= 41.75 && lon is >= 19.37 and <= 28.25) return "greece";
        if (lat is >= 35.80 and <= 42.10 && lon is >= 26.00 and <= 44.80) return "turkey";
        // 16. Poland & Baltics
        if (lat is >= 49.00 and <= 54.84 && lon is >= 14.12 and <= 24.15) return "poland";
        if (lat is >= 53.90 and <= 56.45 && lon is >= 20.94 and <= 26.84) return "lithuania";
        if (lat is >= 55.67 and <= 58.09 && lon is >= 20.97 and <= 28.24) return "latvia";
        if (lat is >= 57.51 and <= 59.68 && lon is >= 21.77 and <= 28.21) return "estonia";
        // 17. Nordics & Russia
        if (lat is >= 57.96 and <= 71.18 && lon is >= 4.50 and <= 31.17)
        {
            if (lon >= 11.11 && lat < 69.06 && lon > (lat < 61.0 ? 11.9 : 14.5))
                return lon >= 20.55 && lat >= 59.81 ? "finland" : "sweden";
            return "norway";
        }
        if (lat is >= 55.34 and <= 69.06 && lon is >= 11.11 and <= 24.17) return "sweden";
        if (lat is >= 59.81 and <= 70.09 && lon is >= 20.55 and <= 31.59) return "finland";
        if (lat is >= 54.00 and <= 70.00 && lon is >= 27.50 and <= 60.00) return "russia";
        return "unknown";
    }

    public static bool IsLeftHandDrivingRegion(double lat, double lon)
    {
        // British Isles (UK & Ireland), following the English Channel so Calais/Normandy stay RHD
        var ukChannelMinLat = lon > -1.0 ? 50.65 + (lon + 1.0) * 0.16 : 49.85;
        if (lat >= ukChannelMinLat && lat <= 61.00 && lon is >= -10.80 and <= 1.82) return true;
        // Cyprus & Malta
        if (lat is >= 34.55 and <= 35.75 && lon is >= 32.25 and <= 34.65) return true;
        if (lat is >= 35.78 and <= 36.10 && lon is >= 14.15 and <= 14.60) return true;
        // Japan (mainland + Okinawa, keeping Korea & Taiwan RHD!)
        if (lat is >= 30.80 and <= 45.60 && lon is >= 129.40 and <= 146.00) return true;
        if (lat is >= 24.00 and < 30.80 && lon is >= 123.50 and <= 131.50) return true;
        // Singapore, Malaysia, Thailand, Indonesia (keeping Cambodia/Vietnam/Philippines RHD)
        if (lat is >= 1.15 and <= 1.48 && lon is >= 103.58 and <= 104.09) return true;
        if (lat is >= 0.80 and <= 7.40 && lon is >= 99.50 and <= 119.30) return true;
        if (lat is >= 5.60 and <= 20.50 && lon is >= 97.30 and <= 105.60 && !(lat < 14.30 && lon > 102.80)) return true;
        if (lat is >= -11.00 and <= 6.10 && lon is >= 95.00 and <= 141.00) return true;
        // Hong Kong & Macau
        if (lat is >= 22.10 and <= 22.58 && lon is >= 113.50 and <= 114.45) return true;
        // India, Sri Lanka, Pakistan, Bangladesh (keeping Tibet/China RHD)
        if (lat is >= 5.90 and <= 35.50 && lon is >= 68.00 and <= 92.70
            && !(lat > 29.00 && lon > 80.50) && !(lat > 28.00 && lon > 88.50)) return true;
        // Australia & New Zealand
        if (lat is >= -44.00 and <= -10.00 && lon is >= 112.00 and <= 154.50) return true;
        if (lat is >= -47.50 and <= -34.00 && lon is >= 166.00 and <= 179.00) return true;
        // Southern Africa (South Africa, Namibia, Botswana, Zimbabwe, Mozambique)
        if (lat is >= -35.00 and <= -17.00 && lon is >= 11.50 and <= 33.00) return true;
        return false;
    }

    private static double CaliforniaEastLon(double lat)
    {
        if (lat >= 39.0) return -120.0;
        if (lat <= 35.0) return -114.63;
        return -120.0 + ((39.0 - lat) / 4.0) * 5.37;
    }

    /// <summary>
    /// Full North American resolver covering all 50 US states + DC + Canadian border provinces + Mexico.
    /// </summary>
    public static string ResolveAtsState(double lat, double lon)
    {
        // Alaska & Hawaii
        if (lat is >= 51.20 and <= 71.50 && lon is >= -179.20 and <= -129.90) return "alaska";
        if (lat is >= 18.85 and <= 22.30 && lon is >= -160.30 and <= -154.75) return "hawaii";
        // West Coast & Mountain West (Columbia River separates WA/OR; NM bootheel sits west of El Paso)
        var waSouthLat = lon < -122.75 ? 46.24 : (lon < -118.95 ? 45.58 : 46.00);
        if (lat >= waSouthLat && lat <= 49.00 && lon is >= -124.85 and <= -116.92) return "washington";
        if (lat is >= 41.99 and <= 46.29 && lon is >= -124.57 and <= -116.46) return "oregon";
        if (lat is >= 32.53 and <= 42.01 && lon >= -124.48 && lon <= CaliforniaEastLon(lat)) return "california";
        if (lat is >= 35.00 and <= 42.00 && lon > CaliforniaEastLon(lat) && lon <= -114.04) return "nevada";
        if (lat is >= 31.33 and <= 37.00 && lon > Math.Max(-114.82, CaliforniaEastLon(lat)) && lon <= -109.04) return "arizona";
        if (lat is >= 41.99 and <= 49.00 && lon is >= -117.24 and <= -111.04) return "idaho";
        if (lat is >= 37.00 and <= 42.00 && lon is >= -114.05 and <= -109.04) return "utah";
        if (lat is >= 44.36 and <= 49.00 && lon is >= -116.05 and <= -104.04) return "montana";
        if (lat is >= 41.00 and <= 45.01 && lon is >= -111.06 and <= -104.05) return "wyoming";
        if (lat is >= 36.99 and <= 41.00 && lon is >= -109.06 and <= -102.04) return "colorado";
        if ((lat is >= 32.00 and <= 37.00 && lon is >= -109.05 and <= -103.00)
            || (lat is >= 31.33 and < 32.00 && lon is >= -109.05 and <= -106.52))
            return "new_mexico";
        // Great Plains & South-Central
        if (lat is >= 45.93 and <= 49.00 && lon is >= -104.05 and <= -96.55) return "north_dakota";
        if (lat is >= 42.48 and <= 45.94 && lon is >= -104.06 and <= -96.44) return "south_dakota";
        if (lat is >= 40.00 and <= 43.00 && lon is >= -104.05 and <= -95.31) return "nebraska";
        if (lat is >= 37.00 and <= 40.00 && lon is >= -102.05 and <= -94.59) return "kansas";
        if ((lat is >= 33.62 and <= 37.00 && lon is >= -100.00 and <= -94.43)
            || (lat is >= 36.50 and <= 37.00 && lon is >= -103.00 and <= -100.00))
            return "oklahoma";
        if (lat is >= 25.84 and <= 36.50 && lon is >= -106.65 and <= -93.51) return "texas";
        // Midwest
        if (lat is >= 43.50 and <= 49.38 && lon is >= -97.24 and <= -89.49) return "minnesota";
        if (lat is >= 40.37 and <= 43.50 && lon is >= -96.64 and <= -90.14) return "iowa";
        if (lat is >= 36.00 and <= 40.61 && lon is >= -95.77 and <= -89.10) return "missouri";
        if (lat is >= 33.00 and <= 36.50 && lon is >= -94.62 and <= -89.64) return "arkansas";
        if (lat is >= 28.92 and <= 33.02 && lon is >= -94.04 and <= -88.82) return "louisiana";
        if (lat is >= 42.49 and <= 47.08 && lon is >= -92.89 and <= -86.25) return "wisconsin";
        if (lat is >= 36.97 and <= 42.51 && lon is >= -91.51 and <= -87.02) return "illinois";
        if (lat is >= 41.70 and <= 48.30 && lon is >= -90.42 and <= -82.12) return "michigan";
        if (lat is >= 37.77 and <= 41.76 && lon is >= -88.10 and <= -84.78) return "indiana";
        if (lat is >= 38.40 and <= 42.32 && lon is >= -84.82 and <= -80.52) return "ohio";
        // Southeast
        if (lat is >= 36.50 and <= 39.15 && lon is >= -89.57 and <= -81.96) return "kentucky";
        if (lat is >= 34.98 and <= 36.68 && lon is >= -90.31 and <= -81.65) return "tennessee";
        if (lat is >= 30.17 and <= 35.00 && lon is >= -91.65 and <= -88.10) return "mississippi";
        if (lat is >= 30.22 and <= 35.01 && lon is >= -88.47 and <= -84.89) return "alabama";
        if (lat is >= 24.52 and <= 31.00 && lon is >= -87.63 and <= -80.03) return "florida";
        if (lat is >= 30.36 and <= 35.00 && lon is >= -85.61 and <= -80.84) return "georgia";
        if (lat is >= 32.03 and <= 35.22 && lon is >= -83.35 and <= -78.54) return "south_carolina";
        if (lat is >= 33.84 and <= 36.59 && lon is >= -84.32 and <= -75.46) return "north_carolina";
        // Mid-Atlantic & Northeast (respect Potomac River so Baltimore/Annapolis stay Maryland, Arlington/Richmond stay Virginia!)
        if (lat is >= 38.79 and <= 39.00 && lon is >= -77.12 and <= -76.91) return "dc";
        if (lat is >= 37.20 and <= 40.64 && lon is >= -82.64 and <= -77.72) return "west_virginia";
        var maxVaLat = lon > -77.45 ? 38.90 : 39.47;
        if (lat >= 36.54 && lat <= maxVaLat && lon is >= -83.68 and <= -75.24) return "virginia";
        if (lat is >= 37.91 and <= 39.84 && lon is >= -79.49 and <= -75.05)
            return lon >= -75.79 && lat >= 38.45 ? "delaware" : "maryland";
        if (lat is >= 38.93 and <= 41.36 && lon is >= -75.56 and <= -73.89 && lon <= (lat < 40.88 ? -74.02 : -73.92))
            return "new_jersey";
        if (lat is >= 39.72 and <= 42.27 && lon is >= -80.52 and <= -74.69) return "pennsylvania";
        if (lat is >= 41.15 and <= 42.02 && lon is >= -71.86 and <= -71.12) return "rhode_island";
        if (lat is >= 40.98 and <= 42.05 && lon is >= -73.73 and <= -71.79) return "connecticut";
        if (lat is >= 41.24 and <= 42.89 && lon is >= -73.51 and <= -69.93) return "massachusetts";
        if (lat is >= 42.73 and <= 45.02 && lon is >= -73.44 and <= -71.46) return "vermont";
        if (lat is >= 42.70 and <= 45.31 && lon is >= -72.56 and <= -70.61) return "new_hampshire";
        if (lat is >= 43.06 and <= 47.46 && lon is >= -71.08 and <= -66.95) return "maine";
        if (lat is >= 40.50 and <= 45.02 && lon is >= -79.76 and <= -71.86 && (lat <= 43.35 || lon >= -76.50))
            return "new_york";
        // Canada & Mexico border regions
        if (lat is >= 48.30 and <= 60.00 && lon is >= -139.00 and <= -114.05) return "bc";
        if (lat is >= 49.00 and <= 60.00 && lon is >= -114.05 and <= -110.00) return "alberta";
        if (lat is >= 42.00 and <= 56.00 && lon is >= -95.15 and <= -74.34) return "ontario";
        if (lat is >= 45.00 and <= 62.00 && lon is >= -79.76 and <= -57.10) return "quebec";
        if (lat is >= 14.50 and <= 32.72 && lon is >= -117.13 and <= -86.71) return "mexico";
        return "unknown";
    }

    public static int GetRoadLaneCount(string roadType)
    {
        if (string.IsNullOrWhiteSpace(roadType)) return 1;
        var low = roadType.ToLowerInvariant();
        if (low is "ger14" or "ger15" or "ger20" or "ger34"
            || low.Contains("33_")
            || low.Equals("un33_2m")
            || low.Contains("3-3")
            || low.Contains("hw_3")
            || low.Contains("frwy_3"))
            return 3;
        if (low is "ger11" or "ger12" or "ger29" or "ger7" or "ger8" or "ger31" or "ger32"
            || low.Contains("22")
            || low.Contains("2-2")
            || low.Contains("hw_2")
            || low.Contains("frwy_2")
            || low.Contains("city_2")
            || low.Contains("pri_4"))
            return 2;
        return 1;
    }

    public static bool IsTwoTemplateRoad(string roadType)
    {
        if (string.IsNullOrWhiteSpace(roadType)) return false;
        var low = roadType.ToLowerInvariant();
        return low.EndsWith("_2m")
            || low is "ger7" or "ger8" or "ger11" or "ger12" or "ger14" or "ger15" or "ger20" or "ger29" or "ger30" or "ger31" or "ger32";
    }

    public static bool IsDividedMotorwayRoad(string roadType)
    {
        if (string.IsNullOrWhiteSpace(roadType)) return false;
        var low = roadType.ToLowerInvariant();
        return low.EndsWith("_2m")
            || low is "ger11" or "ger12" or "ger14" or "ger15";
    }

    public static float GetRoadHalfWidthM(string roadType) => roadType.ToLowerInvariant() switch
    {
        "un33_2m" or "ger14" or "ger15" => 15.25f,
        "un22_2m" or "ger11" or "ger12" => 10.70f,
        "un22" or "ger29" or "ger7" or "ger8" => 9.25f,
        "ger4" or "ger37" or "un11_nar" => 4.05f,
        "un11_min" => 2.98f,
        "un11_bridge" => 4.75f,
        "ger1" => 4.95f,
        _ => GetRoadLaneCount(roadType) switch
        {
            3 => 15.25f,
            2 => 10.70f,
            _ => 4.95f,
        },
    };

    public static bool IsAridDesertBiome(double lat, double lon)
    {
        // Sahara, Egypt, Arabian Peninsula, Levant arid belt
        if (lat is >= 14.0 and <= 32.5 && lon is >= -16.0 and <= 59.0) return true;
        // Australian arid interior (keeping coastal Sydney/Melbourne/Perth lush)
        if (lat is >= -31.0 and <= -19.0 && lon is >= 115.0 and <= 144.0) return true;
        // US Southwest & Northern Mexico desert (Arizona, Nevada, Sonora)
        if (lat is >= 25.0 and <= 36.8 && lon is >= -116.5 and <= -104.5) return true;
        return false;
    }

    public static string InferRegionBuildingStyle(double lat, double lon)
    {
        if (lat is >= 45.8 and <= 48.2 && lon is >= 5.9 and <= 16.5) return "alpine";
        if (lat is >= 49.4 and <= 53.6 && lon is >= 2.5 and <= 7.2) return "benelux";
        if (lat is >= 47.2 and <= 55.1 && lon is >= 5.8 and <= 15.1) return "germany";
        if (lat is >= 55.3 and <= 71.2 && lon is >= 4.5 and <= 31.6) return "nordic";
        if (lat is >= 35.0 and <= 45.8 && lon is >= -9.5 and <= 28.5) return "mediterranean";
        return "general";
    }

    /// <summary>
    /// Global country & intercontinental border territory resolver covering all 6 inhabited continents
    /// plus real intercontinental borders (Europe<->Asia Istanbul Bosphorus, Africa<->Asia Suez Canal,
    /// Europe<->Africa Gibraltar, US<->CA, US<->MX, SG<->MY, and all European borders).
    /// </summary>
    public static string ResolveBorderTerritory(double lat, double lon)
    {
        // 1. Intercontinental Europe <-> Asia: Istanbul Bosphorus Strait (~29.005 + (lat - 41.00) * 0.28)
        if (lat is >= 40.85 and <= 41.45 && lon is >= 28.40 and <= 29.70)
        {
            var bosphorusLon = 29.005 + (lat - 41.00) * 0.28;
            return lon < bosphorusLon ? "europe_tr" : "asia_tr";
        }
        // 2. Intercontinental Africa <-> Asia: Suez Canal (~32.31E)
        if (lat is >= 29.70 and <= 31.40 && lon is >= 31.60 and <= 33.20)
        {
            return lon < 32.31 ? "africa_eg" : "asia_eg";
        }
        // 3. Intercontinental Europe <-> Africa: Strait of Gibraltar (~35.98N)
        if (lat is >= 35.50 and <= 36.45 && lon is >= -6.30 and <= -4.90)
        {
            return lat >= 35.98 ? "europe_es" : "africa_ma";
        }
        // 4. Asia: Singapore <-> Malaysia (Johor Strait ~1.448N)
        if (lat is >= 1.15 and <= 1.75 && lon is >= 103.50 and <= 104.20)
        {
            return lat <= 1.448 ? "singapore" : "malaysia";
        }
        // 5. North America: US <-> Canada & US <-> Mexico
        if (lat is >= 42.15 and <= 42.55 && lon is >= -83.30 and <= -82.70)
        {
            // Detroit / Windsor River crossing (~42.315N)
            return lat >= 42.315 ? "usa" : "canada";
        }
        if (lat is >= 42.85 and <= 43.35 && lon is >= -79.25 and <= -78.80)
        {
            // Niagara River crossing (~-79.045E)
            return lon <= -79.045 ? "canada" : "usa";
        }
        if (lat is >= 32.35 and <= 32.80 && lon is >= -117.30 and <= -116.70)
        {
            // San Diego / Tijuana (~32.542N)
            return lat >= 32.542 ? "usa" : "mexico";
        }
        if (lat is >= 48.60 and <= 49.40 && lon is >= -123.50 and <= -95.00)
        {
            return lat >= 49.00 ? "canada" : "usa";
        }
        // 6. Europe via ResolveEts2Country
        var eu = ResolveEts2Country(lat, lon);
        if (eu != "unknown") return eu;
        // 7. South America (Brazil / Argentina / Uruguay)
        if (lat is >= -26.0 and <= -25.2 && lon is >= -55.0 and <= -54.0)
            return lat >= -25.595 ? "brazil" : "argentina";
        if (lat is >= -34.0 and <= 5.5 && lon is >= -74.0 and <= -34.5) return "brazil";
        if (lat is >= -55.5 and <= -21.5 && lon is >= -73.5 and <= -53.5) return "argentina";
        // 8. Major global countries
        if (lat is >= 24.0 and <= 46.0 && lon is >= 122.0 and <= 146.0) return "japan";
        if (lat is >= 33.0 and <= 38.6 && lon is >= 124.5 and <= 131.0) return "south_korea";
        if (lat is >= 18.0 and <= 54.0 && lon is >= 73.0 and <= 135.0) return "china";
        if (lat is >= 6.0 and <= 35.5 && lon is >= 68.0 and <= 97.5) return "india";
        if (lat is >= -35.0 and <= -22.0 && lon is >= 16.0 and <= 33.0) return "south_africa";
        if (lat is >= 22.0 and <= 31.8 && lon is >= 24.5 and <= 36.5) return "egypt";
        if (lat is >= -44.0 and <= -10.0 && lon is >= 112.0 and <= 154.5) return "australia";
        if (lat is >= -47.5 and <= -34.0 && lon is >= 166.0 and <= 179.0) return "new_zealand";
        if (lat is >= 14.5 and <= 32.7 && lon is >= -117.2 and <= -86.5) return "mexico";
        if (lat is >= 42.0 and <= 70.0 && lon is >= -141.0 and <= -52.5) return "canada";
        if (lat is >= 24.5 and <= 49.0 && lon is >= -125.0 and <= -66.5) return "usa";
        return "unknown";
    }

    /// <summary>
    /// Splices real connected physical bidirectional border checkpoint prefabs (blkw_2x004 / dlc_balt_153 for 1-lane,
    /// de_2x00a / blkw_2x002 / 94 for 2-lane) directly into drivable backbone roads crossing international or
    /// intercontinental borders (or on their nearest flat land approach when the border line sits on a bridge!).
    /// </summary>
    private static int PlacePhysicalBorderCheckpoints(
        RoadGraphState graph,
        AssetCatalogInfo assets,
        double originSwLat,
        double originSwLon,
        double scaleDiv,
        byte defaultCountryId,
        HashSet<ulong> starterComponent,
        double? projectionSpanLonDeg = null)
    {
        if (assets.IsAts) return 0;
        if (assets.PrefabBorder1Lane is null && assets.PrefabBorder2Lane is null) return 0;

        // 1. Find all border crossing points along connected backbone roads
        var borderPoints = new List<(Vector2 Pos, string FromTerr, string ToTerr)>();
        foreach (var rd in graph.Map.MapItems.Values.OfType<Road>())
        {
            if (starterComponent.Count > 0 && !starterComponent.Contains(rd.Uid)) continue;
            var a = rd.Node.Position;
            var b = rd.ForwardNode.Position;
            var (lat0, lon0) = ApproxLatLonFromWorld(originSwLat, originSwLon, a.X, a.Z, scaleDiv, projectionSpanLonDeg);
            var (lat1, lon1) = ApproxLatLonFromWorld(originSwLat, originSwLon, b.X, b.Z, scaleDiv, projectionSpanLonDeg);
            var t0 = ResolveBorderTerritory(lat0, lon0);
            var t1 = ResolveBorderTerritory(lat1, lon1);
            if (t0 == "unknown" || t1 == "unknown" || string.Equals(t0, t1, StringComparison.OrdinalIgnoreCase))
                continue;
            var mid = new Vector2((a.X + b.X) * 0.5f, (a.Z + b.Z) * 0.5f);
            if (!borderPoints.Any(bp => Vector2.DistanceSquared(bp.Pos, mid) < 300f * 300f))
            {
                borderPoints.Add((mid, t0, t1));
            }
        }
        if (borderPoints.Count == 0) return 0;

        var placedCheckpoints = 0;
        var placedLocations = new List<Vector2>();
        const int maxCheckpointsPerMap = 3;

        foreach (var bp in borderPoints)
        {
            if (placedCheckpoints >= maxCheckpointsPerMap) break;
            if (placedLocations.Any(p => Vector2.DistanceSquared(p, bp.Pos) < 340f * 340f)) continue;

            // Walk contiguous aligned degree-2 road chains near this border so 130m (blkw_2x004) or 225m (de_2x00a)
            // physical border checkpoints splice cleanly even when roads use 38m terrain-hugging subdivision!
            (List<Road> Chain, VerifiedPrefabAsset Asset, PrefabDescriptor Ppd, TruckLib.Models.Model? Pmd, float Span, float Dist)? best = null;
            var allBackboneRoads = graph.Map.MapItems.Values.OfType<Road>()
                .Where(r => (starterComponent.Count == 0 || starterComponent.Contains(r.Uid))
                    && !(graph.OsmRoadMeta.TryGetValue(r.Uid, out var m) && (m.IsBridge || m.IsTunnel)))
                .ToList();

            foreach (var seedRd in allBackboneRoads)
            {
                var seedMid = new Vector2(
                    (seedRd.Node.Position.X + seedRd.ForwardNode.Position.X) * 0.5f,
                    (seedRd.Node.Position.Z + seedRd.ForwardNode.Position.Z) * 0.5f);
                var distToBorder = Vector2.Distance(seedMid, bp.Pos);
                if (distToBorder > 750f) continue;

                var lanes = GetRoadLaneCount(seedRd.RoadType.ToString());
                var asset = lanes == 1 ? assets.PrefabBorder1Lane : (lanes == 2 ? assets.PrefabBorder2Lane : null);
                if (asset is null) continue;
                if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, asset, out var ppd, out var pmd)
                    || ppd is null || ppd.Nodes.Count < 2)
                    continue;
                var span = Vector3.Distance(ppd.Nodes[0].Position, ppd.Nodes[1].Position);
                var minRequiredLen = span + 26f;

                var seedVec = new Vector2(seedRd.ForwardNode.Position.X - seedRd.Node.Position.X, seedRd.ForwardNode.Position.Z - seedRd.Node.Position.Z);
                if (seedVec.LengthSquared() < 16f) continue;
                var seedDir = Vector2.Normalize(seedVec);

                var chain = new List<Road> { seedRd };
                var cur = seedRd;
                while (Vector2.Distance(
                    new Vector2(chain[0].Node.Position.X, chain[0].Node.Position.Z),
                    new Vector2(cur.ForwardNode.Position.X, cur.ForwardNode.Position.Z)) < minRequiredLen
                    && chain.Count < 10)
                {
                    if (cur.ForwardNode.ForwardItem is not Road nextRd) break;
                    if (!ReferenceEquals(nextRd.Node, cur.ForwardNode)) break;
                    if (chain.Contains(nextRd)) break;
                    if (GetRoadLaneCount(nextRd.RoadType.ToString()) != lanes) break;
                    if (graph.OsmRoadMeta.TryGetValue(nextRd.Uid, out var nm) && (nm.IsBridge || nm.IsTunnel)) break;
                    var nv = new Vector2(nextRd.ForwardNode.Position.X - nextRd.Node.Position.X, nextRd.ForwardNode.Position.Z - nextRd.Node.Position.Z);
                    if (nv.LengthSquared() < 9f || Vector2.Dot(Vector2.Normalize(nv), seedDir) < 0.86f) break;
                    chain.Add(nextRd);
                    cur = nextRd;
                }

                var startP = chain[0].Node.Position;
                var endP = chain[^1].ForwardNode.Position;
                var straightLen = Vector2.Distance(new Vector2(startP.X, startP.Z), new Vector2(endP.X, endP.Z));
                if (straightLen < minRequiredLen) continue;
                if (MathF.Abs(endP.Y - startP.Y) / MathF.Max(1f, straightLen) > 0.055f) continue;

                // Require the selected road chain to genuinely cross between two distinct territories
                // (never splice a border checkpoint onto a nearby parallel single-country road!)
                string ResolveChainTerritory(Vector3 pt)
                {
                    var (lt, ln) = ApproxLatLonFromWorld(originSwLat, originSwLon, pt.X, pt.Z, scaleDiv, projectionSpanLonDeg);
                    var terr = ResolveBorderTerritory(lt, ln);
                    if (terr == "unknown") terr = ResolveEts2Country(lt, ln);
                    return terr;
                }
                var terrStart = ResolveChainTerritory(startP);
                var terrEnd = ResolveChainTerritory(endP);
                var chainCrossesTerritory = terrStart != "unknown" && terrEnd != "unknown"
                    && !string.Equals(terrStart, terrEnd, StringComparison.OrdinalIgnoreCase);
                if (!chainCrossesTerritory)
                {
                    foreach (var cr in chain)
                    {
                        var midPt = (cr.Node.Position + cr.ForwardNode.Position) * 0.5f;
                        var tMid = ResolveChainTerritory(midPt);
                        if (tMid != "unknown" && terrStart != "unknown"
                            && !string.Equals(tMid, terrStart, StringComparison.OrdinalIgnoreCase))
                        {
                            chainCrossesTerritory = true;
                            break;
                        }
                    }
                }
                if (!chainCrossesTerritory) continue;

                var chainMid = new Vector2((startP.X + endP.X) * 0.5f, (startP.Z + endP.Z) * 0.5f);
                if (graph.ReservedZones.Any(z => Vector2.Distance(chainMid, z.Center) < z.Radius + span * 0.5f + 18f))
                    continue;
                if (placedLocations.Any(p => Vector2.Distance(chainMid, p) < 320f))
                    continue;

                var chainDist = Vector2.Distance(chainMid, bp.Pos);
                if (!best.HasValue || chainDist < best.Value.Dist)
                {
                    best = (chain, asset, ppd, pmd, span, chainDist);
                }
            }

            if (!best.HasValue) continue;

            if (TrySpliceBorderCheckpointChain(
                graph,
                best.Value.Chain,
                best.Value.Asset,
                best.Value.Ppd,
                best.Value.Pmd,
                best.Value.Span,
                originSwLat,
                originSwLon,
                scaleDiv,
                assets,
                defaultCountryId,
                starterComponent,
                out var placedMid,
                projectionSpanLonDeg: projectionSpanLonDeg))
            {
                placedLocations.Add(placedMid);
                placedCheckpoints++;
            }
        }

        return placedCheckpoints;
    }

    private static bool TrySpliceBorderCheckpointChain(
        RoadGraphState graph,
        List<Road> chainRoads,
        VerifiedPrefabAsset chkAsset,
        PrefabDescriptor chkPpd,
        TruckLib.Models.Model? chkPmd,
        float spanLen,
        double originSwLat,
        double originSwLon,
        double scaleDiv,
        AssetCatalogInfo assets,
        byte defaultCountryId,
        HashSet<ulong> starterComponent,
        out Vector2 placedMid2D,
        Action? onAfterDeleteHookForTest = null,
        double? projectionSpanLonDeg = null)
    {
        placedMid2D = Vector2.Zero;
        if (chainRoads.Count == 0 || chkPpd.Nodes.Count < 2) return false;

        var firstRd = chainRoads[0];
        var lastRd = chainRoads[^1];
        var origStart = firstRd.Node;
        var origEnd = lastRd.ForwardNode;
        var origLook = firstRd.RoadType.ToString();
        var origClass = graph.OsmRoadMeta.TryGetValue(firstRd.Uid, out var om) ? om.RoadClass : "primary";
        var isUrban = om?.IsUrban ?? false;
        var delta = new Vector2(origEnd.Position.X - origStart.Position.X, origEnd.Position.Z - origStart.Position.Z);
        if (delta.LengthSquared() < 1e-4f) return false;
        var dir = Vector2.Normalize(delta);
        var midPos = (origStart.Position + origEnd.Position) * 0.5f;

        // Snapshot complete original chain so ANY exception during checkpoint construction cleanly restores
        // the exact original road segments and connectivity without severing the backbone!
        var prevItem = origStart.BackwardItem;
        var nextItem = origEnd.ForwardItem;
        var startPos = origStart.Position;
        var endPos = origEnd.Position;
        var origSnapshots = chainRoads.Select(r => (
            Start: r.Node.Position,
            End: r.ForwardNode.Position,
            RoadType: r.RoadType.ToString(),
            Meta: graph.OsmRoadMeta.TryGetValue(r.Uid, out var rm) ? rm : null,
            InStarter: starterComponent.Contains(r.Uid)
        )).ToList();

        var yaw = ComputePrefabYawForNode0(chkPpd.Nodes[0].Direction, dir);
        var halfSpan = spanLen * 0.5f;
        var n0World = new Vector3(midPos.X - dir.X * halfSpan, midPos.Y, midPos.Z - dir.Y * halfSpan);

        byte ResolveNodeCountry(Vector3 pt)
        {
            if (assets.CountryIds is null || assets.CountryIds.Count == 0) return defaultCountryId;
            var (lt, ln) = ApproxLatLonFromWorld(originSwLat, originSwLon, pt.X, pt.Z, scaleDiv, projectionSpanLonDeg);
            var c = ResolveEts2Country(lt, ln);
            if (c != "unknown" && assets.CountryIds.TryGetValue(c, out var cid) && cid != 0) return cid;
            return defaultCountryId;
        }

        Prefab? chkPf = null;
        Road? inRd = null;
        Road? outRd = null;
        try
        {
            foreach (var r in chainRoads)
            {
                graph.Map.Delete(r);
                graph.CreatedOsmRoads.Remove(r);
                graph.OsmRoadUids.Remove(r.Uid);
                graph.OsmRoadMeta.Remove(r.Uid);
                starterComponent.Remove(r.Uid);
            }

            onAfterDeleteHookForTest?.Invoke();

            chkPf = Prefab.Add(graph.Map, n0World, chkAsset.Token, chkPpd, chkPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
            chkPf.Boundary = false;
            chkPf.Look = chkAsset.Look;
            chkPf.Variant = chkAsset.Variant;

            var cStart = ResolveNodeCountry(startPos);
            var cEnd = ResolveNodeCountry(endPos);

            // Connect origStart -> chkPf.Nodes[0] (origin node, must attach Road.ForwardNode!)
            inRd = Road.Add(graph.Map, startPos, chkPf.Nodes[0].Position, origLook, 12f, 12f);
            ConfigureRoadSegment(inRd, origClass, false, graph.GrassMat, null, graph.GuardrailTok, null, 0, assets.IsAts, assets, isUrban);
            AssignRoadCountries(inRd, inRd.Node.Position, inRd.ForwardNode.Position, originSwLat, originSwLon, scaleDiv, assets, cStart, projectionSpanLonDeg);
            if (prevItem is not null && origStart.ForwardItem is null)
                inRd.Node.Merge(origStart);
            chkPf.Attach(0, inRd.ForwardNode);

            // Connect chkPf.Nodes[1] -> origEnd (non-origin node, use AppendRoad!)
            outRd = chkPf.AppendRoad(1, endPos, origLook, 12f, 12f);
            ConfigureRoadSegment(outRd, origClass, false, graph.GrassMat, null, graph.GuardrailTok, null, 1, assets.IsAts, assets, isUrban);
            AssignRoadCountries(outRd, outRd.Node.Position, outRd.ForwardNode.Position, originSwLat, originSwLon, scaleDiv, assets, cEnd, projectionSpanLonDeg);
            if (nextItem is not null && origEnd.BackwardItem is null)
                outRd.ForwardNode.Merge(origEnd);

            // Mark the border transition right on the checkpoint entrance node (shared with inRd.ForwardNode!)
            if (cStart != 0 && cEnd != 0)
            {
                chkPf.Nodes[0].BackwardCountry = cStart;
                chkPf.Nodes[0].ForwardCountry = cEnd;
                chkPf.Nodes[0].IsCountryBorder = cStart != cEnd;
                chkPf.Nodes[1].BackwardCountry = cEnd;
                chkPf.Nodes[1].ForwardCountry = cEnd;
                chkPf.Nodes[1].IsCountryBorder = false;
            }

            graph.CreatedOsmRoads.Add(inRd);
            graph.CreatedOsmRoads.Add(outRd);
            graph.OsmRoadUids.Add(inRd.Uid);
            graph.OsmRoadUids.Add(outRd.Uid);
            if (om is not null)
            {
                graph.OsmRoadMeta[inRd.Uid] = om;
                graph.OsmRoadMeta[outRd.Uid] = om;
            }
            starterComponent.Add(chkPf.Uid);
            starterComponent.Add(inRd.Uid);
            starterComponent.Add(outRd.Uid);
            ReservePrefabClearance(graph.ReservedZones, n0World, chkPpd, yaw, halfSpan + 16f);
            graph.Bounds.Include(midPos.X, midPos.Z);
            placedMid2D = new Vector2(midPos.X, midPos.Z);
            return true;
        }
        catch
        {
            if (inRd is not null) try { graph.Map.Delete(inRd); } catch { }
            if (outRd is not null) try { graph.Map.Delete(outRd); } catch { }
            if (chkPf is not null) try { graph.Map.Delete(chkPf); } catch { }

            // Transactional rollback: reconstruct the exact deleted road chain and reconnect its endpoints!
            Road? prevRestored = null;
            for (var i = 0; i < origSnapshots.Count; i++)
            {
                var snap = origSnapshots[i];
                var rClass = snap.Meta?.RoadClass ?? origClass;
                var rUrban = snap.Meta?.IsUrban ?? isUrban;
                var restored = prevRestored is null
                    ? Road.Add(graph.Map, snap.Start, snap.End, snap.RoadType, 12f, 12f)
                    : prevRestored.Append(snap.End);
                ConfigureRoadSegment(restored, rClass, false, graph.GrassMat, null, graph.GuardrailTok, null, i, assets.IsAts, assets, rUrban);
                AssignRoadCountries(restored, restored.Node.Position, restored.ForwardNode.Position, originSwLat, originSwLon, scaleDiv, assets, defaultCountryId, projectionSpanLonDeg);
                if (i == 0 && prevItem is not null && origStart.ForwardItem is null)
                {
                    try { restored.Node.Merge(origStart); } catch { }
                }
                if (i == origSnapshots.Count - 1 && nextItem is not null && origEnd.BackwardItem is null)
                {
                    try { restored.ForwardNode.Merge(origEnd); } catch { }
                }
                graph.CreatedOsmRoads.Add(restored);
                graph.OsmRoadUids.Add(restored.Uid);
                if (snap.Meta is not null) graph.OsmRoadMeta[restored.Uid] = snap.Meta;
                if (snap.InStarter) starterComponent.Add(restored.Uid);
                prevRestored = restored;
            }
            return false;
        }
    }

    internal static (bool Spliced, int FinalRoadCount, bool EndpointsConnected, int CreatedListCount, int StarterSetCount)
        TestBorderCheckpointTransactionalRollback()
    {
        var map = new Map();
        var assets = AssetCatalog.MockForTarget("ets2");
        var r0 = Road.Add(map, new Vector3(0f, 0f, 0f), new Vector3(40f, 0f, 0f), "ger1", 12f, 12f);
        var r1 = r0.Append(new Vector3(80f, 0f, 0f));
        var r2 = r1.Append(new Vector3(120f, 0f, 0f));
        var r3 = r2.Append(new Vector3(160f, 0f, 0f));

        var created = new List<Road> { r0, r1, r2, r3 };
        var uids = new HashSet<ulong> { r0.Uid, r1.Uid, r2.Uid, r3.Uid };
        var starter = new HashSet<ulong> { r0.Uid, r1.Uid, r2.Uid, r3.Uid };
        var meta = new Dictionary<ulong, OsmRoadMeta>();
        var graph = new RoadGraphState(
            map, assets, new Dictionary<string, LoadedPrefabData>(),
            created, uids, meta, [], [], [], new BoundsTracker(),
            grassMat: null, forestVeg: null, guardrailTok: null, bridgeRailTok: null);

        var dummyPpd = new PrefabDescriptor();
        dummyPpd.Nodes.Add(new() { Position = Vector3.Zero, Direction = new Vector3(0f, 0f, -1f) });
        dummyPpd.Nodes.Add(new() { Position = new Vector3(0f, 0f, -30f), Direction = new Vector3(0f, 0f, -1f) });
        var dummyAsset = new VerifiedPrefabAsset("blkw_2x004", "/prefab/border/mock.ppd", "/prefab/border/mock.pmd", "default", "default", 2);

        var spliced = TrySpliceBorderCheckpointChain(
            graph,
            [r1, r2],
            dummyAsset,
            dummyPpd,
            null,
            30f,
            48.57,
            7.80,
            1.0,
            assets,
            defaultCountryId: 1,
            starter,
            out _,
            onAfterDeleteHookForTest: () => throw new InvalidOperationException("Simulated mid-splice failure"));

        // Walk forward from r0.Node all the way to r3.ForwardNode to verify zero severed backbone!
        var cur = r0.Node;
        var reachedEnd = false;
        var steps = 0;
        while (cur is not null && steps++ < 16)
        {
            if (ReferenceEquals(cur, r3.ForwardNode))
            {
                reachedEnd = true;
                break;
            }
            if (cur.ForwardItem is Road nextRd)
                cur = nextRd.ForwardNode;
            else
                break;
        }

        return (spliced, map.MapItems.Values.OfType<Road>().Count(), reachedEnd, created.Count, starter.Count);
    }

    private static int[] ComputePrefabNodeLaneCounts(PrefabDescriptor ppd)
    {
        var counts = new int[ppd.Nodes.Count];
        for (var i = 0; i < ppd.Nodes.Count; i++)
        {
            var n = ppd.Nodes[i];
            var inCount = n.InputLines.Count(x => x != -1);
            var outCount = n.OutputLines.Count(x => x != -1);
            counts[i] = Math.Max(1, Math.Max(inCount, outCount));
        }
        return counts;
    }

    private static float ComputePrefabArmRadius(PrefabDescriptor ppd)
    {
        if (ppd.Nodes.Count == 0) return 20f;
        var cx = ppd.Nodes.Average(n => n.Position.X);
        var cz = ppd.Nodes.Average(n => n.Position.Z);
        var maxR = 16f;
        foreach (var n in ppd.Nodes)
        {
            var d = MathF.Sqrt((n.Position.X - cx) * (n.Position.X - cx) + (n.Position.Z - cz) * (n.Position.Z - cz));
            if (d > maxR) maxR = d;
        }
        return maxR;
    }

    private static bool SegmentsCross2DStatic(Vector2 a1, Vector2 b1, Vector2 a2, Vector2 b2)
    {
        var d1 = b1 - a1;
        var d2 = b2 - a2;
        var denom = d1.X * d2.Y - d1.Y * d2.X;
        if (MathF.Abs(denom) < 1e-4f) return false;
        var diff = a2 - a1;
        var t = (diff.X * d2.Y - diff.Y * d2.X) / denom;
        var u = (diff.X * d1.Y - diff.Y * d1.X) / denom;
        return t > 0.02f && t < 0.98f && u > 0.02f && u < 0.98f;
    }

    private static float SegmentDistanceToPoint2D(Vector2 a, Vector2 b, Vector2 pt)
    {
        var ab = b - a;
        var lsq = ab.LengthSquared();
        var t = lsq > 1e-4f ? Math.Clamp(Vector2.Dot(pt - a, ab) / lsq, 0f, 1f) : 0f;
        return Vector2.Distance(pt, a + ab * t);
    }

    private static string SelectRoadLookForChain(
        StitchedRoadChain road,
        bool isAts,
        string motorway3Look,
        string motorwayLook,
        string boulevardLook,
        string primaryLook,
        string urbanLook,
        string bridgeLook,
        string? dirtLook = null)
    {
        // Unified multi-lane hierarchy across BOTH ETS2 and ATS!
        // In OSM, divided motorways/trunks tag lanes per carriageway (lanes=2 => 2+2 divided motorway!)
        if (road.RoadClass == "motorway" && (road.Lanes >= 5 || road.WidthM >= 18f))
            return motorway3Look;
        if (road.RoadClass is "motorway" or "trunk" && (road.Lanes >= 2 || road.WidthM >= 7.0f))
            return motorwayLook;
        if (IsTwoLaneBoulevardChain(road, isAts))
            return boulevardLook;
        if (road.ZLayer > 0) return bridgeLook;
        if (!isAts && !string.IsNullOrWhiteSpace(dirtLook)
            && road.ZLayer == 0
            && road.Lanes <= 2
            && road.RoadClass is "unclassified" or "residential" or "service" or "track"
            && IsUnpavedSurface(road.Surface))
            return dirtLook;
        return road.RoadClass switch
        {
            "motorway" or "motorway_link" or "trunk" or "trunk_link" => primaryLook,
            "primary" or "primary_link" or "secondary" or "secondary_link" or "tertiary" or "tertiary_link" => primaryLook,
            _ => urbanLook,
        };
    }

    private static Dictionary<(int, int), int> BuildLocalBuildingCountGrid(
        List<BuildingDto> buildings,
        float offX,
        float offZ,
        float cellSize = 70f)
    {
        var grid = new Dictionary<(int, int), int>();
        foreach (var b in buildings)
        {
            if (b.FootprintXy.Count == 0) continue;
            var wx = (float)b.FootprintXy[0][0] + offX;
            var wz = (float)b.FootprintXy[0][1] + offZ;
            var key = ((int)MathF.Floor(wx / cellSize), (int)MathF.Floor(wz / cellSize));
            grid[key] = grid.GetValueOrDefault(key) + 1;
        }
        return grid;
    }

    private static bool IsUrbanRoadSegment(
        string roadClass,
        LandcoverGridDto? landcover,
        float localX,
        float localZ,
        Vector2 worldPt2D,
        List<Vector2> cityCenters2D,
        float urbanCityRadius,
        Dictionary<(int, int), int> bldUrbanGrid)
    {
        if (roadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link") return false;
        if (roadClass is "residential" or "living_street" or "service") return true;
        if (landcover is not null && landcover.Sample(localX, localZ, 4000f) == 4) return true;
        if (cityCenters2D.Any(c => Vector2.DistanceSquared(c, worldPt2D) <= urbanCityRadius * urbanCityRadius)) return true;

        // Check immediate roadside building density (~48m SCS radius around the road midpoint)
        var gx = (int)MathF.Floor(worldPt2D.X / 32f);
        var gz = (int)MathF.Floor(worldPt2D.Y / 32f);
        var nearby = 0;
        for (var dz = -1; dz <= 1; dz++)
            for (var dx = -1; dx <= 1; dx++)
                nearby += bldUrbanGrid.GetValueOrDefault((gx + dx, gz + dz));
        return nearby >= 4;
    }

    private static (string? WelcomeSign, string? SpeedTableSign) GetCountryBorderSigns(string country) =>
        country.ToLowerInvariant() switch
        {
            "germany" => ("279", "283"),
            "austria" => ("278", "282"),
            "switzerland" or "liechtenstein" => ("813", "812"),
            "france" => ("757", "758"),
            "italy" => ("824", "823"),
            "poland" => ("754", "753"),
            "netherlands" => ("756", "755"),
            "belgium" => ("752", "lux_2p001"),
            "czech" => ("827", "826"),
            "slovakia" => ("759", "763"),
            "luxembourg" => ("761", "762"),
            "uk" => (null, "825"),
            "hungary" => ("43dlc", "42dlc"),
            "sweden" => ("1433", "1437"),
            "norway" => ("1434", "1438"),
            "denmark" => ("1435", "1436"),
            "finland" => ("dlc_balt_843", "dlc_balt_845"),
            "estonia" => ("dlc_balt_183", null),
            "latvia" => ("dlc_balt_148", "dlc_balt_149"),
            "lithuania" => ("dlc_balt_106", "dlc_balt_109"),
            "romania" => ("dlc_blke_255", "dlc_blke_151"),
            "bulgaria" => ("dlc_blke_492", "dlc_blke_450"),
            "turkey" => ("dlc_blke_478", "dlc_blke_475"),
            "spain" => ("ibe_14036", null),
            "portugal" => ("ibe_14038", null),
            "slovenia" => ("blkw_370fl", "blkw_370g4"),
            "croatia" => ("blkw_370fm", "blkw_370g6"),
            "serbia" => ("blkw_370pt", "blkw_370g5"),
            "bosnia" => ("blkw_370pk", "blkw_370gb"),
            "montenegro" => ("blkw_370q0", null),
            "albania" => ("370qa", "blkw_370g8"),
            "north_macedonia" => ("blkw_370pq", "blkw_370g9"),
            "russia" => ("dlc_balt_851", "dlc_balt_955"),
            "greece" => ("greece_5g02e", null),
            _ => (null, null),
        };

    private static (int SignCount, int BorderCrossingCount) PlaceBordersAndTrafficSigns(
        Map map,
        Dictionary<ulong, OsmRoadMeta> osmRoadMeta,
        AssetCatalogInfo assets,
        double originSwLat,
        double originSwLon,
        double scaleDiv,
        BoundsTracker bounds,
        bool isLeftHandTraffic = false,
        double? projectionSpanLonDeg = null)
    {
        var placedSignCount = 0;
        var borderCrossingCount = 0;
        var placedBorderSpots = new List<Vector2>();
        var placedSpeedSpots = new List<Vector2>();

        bool IsVerifiedSign(string? tok)
        {
            if (string.IsNullOrWhiteSpace(tok)) return false;
            return assets.VerifiedSignTokens is null || assets.VerifiedSignTokens.Contains(tok);
        }

        var prefabCenters = map.MapItems.Values.OfType<Prefab>()
            .Where(p => p.Nodes.Count > 0)
            .Select(p => new Vector2(p.Nodes.Average(n => n.Position.X), p.Nodes.Average(n => n.Position.Z)))
            .ToList();

        static float SignYawForTravelDir(Vector2 travelDir) =>
            MathF.Atan2(-travelDir.X, -travelDir.Y);

        void AddRoadsideSign(Vector3 pos, Vector2 travelDir, string token)
        {
            var sg = TruckLib.ScsMap.Sign.Add(map, pos, new Token(token));
            sg.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, SignYawForTravelDir(travelDir));
            sg.Collision = false; // Prevent side-mirror snagging on narrow streets while staying 100% visible
            bounds.Include(pos.X, pos.Z);
            placedSignCount++;
        }

        // Side sign multiplier: +1 = right shoulder for RHD, -1 = left shoulder for LHD (UK/JP/SG/AU)
        var shoulderSign = isLeftHandTraffic ? -1f : 1f;

        // Pass A: Real geographic international / state border crossings (only using archive-verified sign tokens!)
        if (!assets.IsAts)
        {
            foreach (var rd in map.MapItems.Values.OfType<Road>().ToList())
            {
                if (osmRoadMeta.TryGetValue(rd.Uid, out var bMeta) && bMeta.IsTunnel) continue;
                var a = rd.Node.Position;
                var b = rd.ForwardNode.Position;
                var delta2D = new Vector2(b.X - a.X, b.Z - a.Z);
                var segLen = delta2D.Length();
                if (segLen < 8f) continue;

                var (lat0, lon0) = ApproxLatLonFromWorld(originSwLat, originSwLon, a.X, a.Z, scaleDiv, projectionSpanLonDeg);
                var (lat1, lon1) = ApproxLatLonFromWorld(originSwLat, originSwLon, b.X, b.Z, scaleDiv, projectionSpanLonDeg);
                var c0 = ResolveBorderTerritory(lat0, lon0);
                var c1 = ResolveBorderTerritory(lat1, lon1);
                if (c0 == "unknown" || c1 == "unknown" || string.Equals(c0, c1, StringComparison.OrdinalIgnoreCase))
                    continue;

                var mid = (a + b) * 0.5f;
                var mid2 = new Vector2(mid.X, mid.Z);
                if (placedBorderSpots.Any(p => Vector2.DistanceSquared(p, mid2) < 35f * 35f))
                    continue;

                var dir = delta2D / segLen;
                var side = new Vector2(-dir.Y, dir.X) * shoulderSign;
                var rt = rd.RoadType.ToString();
                var halfW = GetRoadHalfWidthM(rt);
                var hasSidewalk = rd.Right.RightEdge.ToString() is "un_sw_15" or "ger_sw_3m_a" or "ger_sw_3m_b";
                var signOff = halfW + (hasSidewalk ? 2.4f : 1.5f);

                static string NormalizeSignCountry(string terr) => terr switch
                {
                    "europe_tr" or "asia_tr" => "turkey",
                    "europe_es" => "spain",
                    _ => terr,
                };

                // Travel along +dir entering c1 (fallback to standard international speed-limit table "283" outside EU)
                var (rw1, rs1) = GetCountryBorderSigns(NormalizeSignCountry(c1));
                var w1 = IsVerifiedSign(rw1) ? rw1 : null;
                var s1 = IsVerifiedSign(rs1) ? rs1 : (w1 is null && IsVerifiedSign("283") ? "283" : null);
                if (w1 is not null)
                    AddRoadsideSign(new Vector3(mid.X + side.X * signOff, mid.Y, mid.Z + side.Y * signOff), dir, w1);
                if (s1 is not null && (w1 is null || segLen >= 18f))
                {
                    var p2 = w1 is null ? mid : Vector3.Lerp(a, b, Math.Clamp(0.5f + 9f / segLen, 0.55f, 0.92f));
                    AddRoadsideSign(new Vector3(p2.X + side.X * signOff, p2.Y, p2.Z + side.Y * signOff), dir, s1);
                }

                // Travel along -dir entering c0
                var (rw0, rs0) = GetCountryBorderSigns(NormalizeSignCountry(c0));
                var w0 = IsVerifiedSign(rw0) ? rw0 : null;
                var s0 = IsVerifiedSign(rs0) ? rs0 : (w0 is null && IsVerifiedSign("283") ? "283" : null);
                if (w0 is not null)
                    AddRoadsideSign(new Vector3(mid.X - side.X * signOff, mid.Y, mid.Z - side.Y * signOff), -dir, w0);
                if (s0 is not null && (w0 is null || segLen >= 18f))
                {
                    var p2 = w0 is null ? mid : Vector3.Lerp(a, b, Math.Clamp(0.5f - 9f / segLen, 0.08f, 0.45f));
                    AddRoadsideSign(new Vector3(p2.X - side.X * signOff, p2.Y, p2.Z - side.Y * signOff), -dir, s0);
                }

                if (w1 is not null || s1 is not null || w0 is not null || s0 is not null)
                {
                    placedBorderSpots.Add(mid2);
                    borderCrossingCount++;
                }
            }

            // Also place welcome & speed-limit signs at spliced physical border checkpoint prefabs (whose N0<->N1 span
            // replaces the original border-crossing road segment!) and count them as border crossings.
            foreach (var pf in map.MapItems.Values.OfType<Prefab>().ToList())
            {
                var mTok = pf.Model.ToString();
                if (mTok is not ("blkw_2x004" or "dlc_balt_153" or "de_2x00a" or "blkw_2x002" or "94")) continue;
                if (pf.Nodes.Count < 2) continue;
                var a = pf.Nodes[0].Position;
                var b = pf.Nodes[1].Position;
                var delta2D = new Vector2(b.X - a.X, b.Z - a.Z);
                var span = delta2D.Length();
                if (span < 10f) continue;
                var mid = (a + b) * 0.5f;
                var mid2 = new Vector2(mid.X, mid.Z);
                if (placedBorderSpots.Any(p => Vector2.DistanceSquared(p, mid2) < 40f * 40f)) continue;

                var (lat0, lon0) = ApproxLatLonFromWorld(originSwLat, originSwLon, a.X, a.Z, scaleDiv, projectionSpanLonDeg);
                var (lat1, lon1) = ApproxLatLonFromWorld(originSwLat, originSwLon, b.X, b.Z, scaleDiv, projectionSpanLonDeg);
                var c0 = ResolveBorderTerritory(lat0, lon0);
                var c1 = ResolveBorderTerritory(lat1, lon1);
                var dir = delta2D / span;
                var side = new Vector2(-dir.Y, dir.X) * shoulderSign;
                var signOff = 10.5f;

                static string NormBorderSign(string terr) => terr switch
                {
                    "europe_tr" or "asia_tr" => "turkey",
                    "europe_es" => "spain",
                    _ => terr,
                };
                var (rw1, rs1) = GetCountryBorderSigns(NormBorderSign(c1));
                var w1 = IsVerifiedSign(rw1) ? rw1 : null;
                var s1 = IsVerifiedSign(rs1) ? rs1 : (IsVerifiedSign("283") ? "283" : null);
                if (w1 is not null)
                    AddRoadsideSign(new Vector3(b.X + side.X * signOff, b.Y, b.Z + side.Y * signOff), dir, w1);
                if (s1 is not null)
                    AddRoadsideSign(new Vector3(b.X + dir.X * 6f + side.X * signOff, b.Y, b.Z + dir.Y * 6f + side.Y * signOff), dir, s1);

                var (rw0, rs0) = GetCountryBorderSigns(NormBorderSign(c0));
                var w0 = IsVerifiedSign(rw0) ? rw0 : null;
                var s0 = IsVerifiedSign(rs0) ? rs0 : (IsVerifiedSign("283") ? "283" : null);
                if (w0 is not null)
                    AddRoadsideSign(new Vector3(a.X - side.X * signOff, a.Y, a.Z - side.Y * signOff), -dir, w0);
                if (s0 is not null)
                    AddRoadsideSign(new Vector3(a.X - dir.X * 6f - side.X * signOff, a.Y, a.Z - dir.Y * 6f - side.Y * signOff), -dir, s0);

                placedBorderSpots.Add(mid2);
                borderCrossingCount++;
            }
        }

        // Pass B: Urban / rural / highway speed-limit signs (ETS2 & ATS verified sign tokens!)
        var speed30 = IsVerifiedSign(assets.SpeedSignUrban30) ? assets.SpeedSignUrban30 : (assets.IsAts ? null : "482");
        var speed50 = IsVerifiedSign(assets.SpeedSignUrban50) ? assets.SpeedSignUrban50 : (assets.IsAts ? null : "34");
        var speed90 = IsVerifiedSign(assets.SpeedSignRural90) ? assets.SpeedSignRural90 : (assets.IsAts ? null : "93");
        if (speed30 is null && speed50 is null && speed90 is null)
            return (placedSignCount, borderCrossingCount);

        const int maxSpeedSignPairs = 40;
        var speedPairs = 0;
        var spawn2D = new Vector2(map.StartPosition.X, map.StartPosition.Z);
        foreach (var rd in map.MapItems.Values.OfType<Road>().ToList())
        {
            if (speedPairs >= maxSpeedSignPairs) break;
            var rt = rd.RoadType.ToString();
            if (rt.Contains("bridge", StringComparison.OrdinalIgnoreCase)
                || (osmRoadMeta.TryGetValue(rd.Uid, out var bMeta) && (bMeta.IsBridge || bMeta.IsTunnel)))
                continue;
            var a = rd.Node.Position;
            var b = rd.ForwardNode.Position;
            var delta2D = new Vector2(b.X - a.X, b.Z - a.Z);
            var segLen = delta2D.Length();
            if (segLen < 36f) continue;

            var mid = (a + b) * 0.5f;
            var mid2 = new Vector2(mid.X, mid.Z);
            if (Vector2.DistanceSquared(mid2, spawn2D) < 55f * 55f) continue;
            if (prefabCenters.Any(pc => Vector2.DistanceSquared(pc, mid2) < 48f * 48f)) continue;
            if (placedBorderSpots.Any(bs => Vector2.DistanceSquared(bs, mid2) < 80f * 80f)) continue;
            if (placedSpeedSpots.Any(ss => Vector2.DistanceSquared(ss, mid2) < 260f * 260f)) continue;

            var isUrban = osmRoadMeta.TryGetValue(rd.Uid, out var meta)
                ? meta.IsUrban
                : rd.Right.RightEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15";
            var speedTok = (rt.Contains("nar", StringComparison.OrdinalIgnoreCase) || rt.Equals("ger4", StringComparison.OrdinalIgnoreCase)) && isUrban ? (speed30 ?? speed50 ?? speed90)
                : isUrban ? (speed50 ?? speed30 ?? speed90)
                : (speed90 ?? speed50 ?? speed30);
            if (string.IsNullOrWhiteSpace(speedTok)) continue;

            var dir = delta2D / segLen;
            var side = new Vector2(-dir.Y, dir.X) * shoulderSign;
            var halfW = GetRoadHalfWidthM(rt);
            var hasSidewalk = rd.Right.RightEdge.ToString() is "un_sw_15" or "ger_sw_3m_a" or "ger_sw_3m_b";
            var signOff = halfW + (hasSidewalk ? 2.35f : 1.45f);

            AddRoadsideSign(new Vector3(mid.X + side.X * signOff, mid.Y, mid.Z + side.Y * signOff), dir, speedTok);
            AddRoadsideSign(new Vector3(mid.X - side.X * signOff, mid.Y, mid.Z - side.Y * signOff), -dir, speedTok);
            placedSpeedSpots.Add(mid2);
            speedPairs++;
        }

        return (placedSignCount, borderCrossingCount);
    }

    private static void ConfigureRoadSegment(
        Road seg,
        string roadClass,
        bool isBridge,
        string? grassMat,
        string? forestVeg,
        string? guardrailTok,
        string? bridgeRailTok,
        int segIdx,
        bool isAts = false,
        AssetCatalogInfo? assets = null,
        bool isUrban = false,
        bool isTunnel = false)
    {
        seg.ShowInUiMap = true;
        seg.ViewDistance = (roadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link" or "primary" or "primary_link" || isBridge)
            ? (ushort)1500
            : (ushort)1200;
        // Disable invisible Road.Boundary air-walls on ALL roads (bridges & tunnels use physical railing.13 / 37 / 28 / 140)
        // while keeping Collision=true so road asphalt stays 100% solid.
        seg.Boundary = false;
        seg.Collision = true;

        var rt = seg.RoadType.ToString();
        var isTwoTemplate = IsTwoTemplateRoad(rt);
        var isDividedMotorway = IsDividedMotorwayRoad(rt);
        var isGerRoad = rt.StartsWith("ger", StringComparison.OrdinalIgnoreCase);
        var halfW = GetRoadHalfWidthM(rt);
        var segLen = Vector3.Distance(seg.Node.Position, seg.ForwardNode.Position);
        var grade = segLen > 2f ? MathF.Abs(seg.ForwardNode.Position.Y - seg.Node.Position.Y) / segLen : 0f;
        var isHighway = roadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link";
        var isPrimary = roadClass is "primary" or "primary_link" or "secondary" or "secondary_link";
        var isSteepSlope = !isBridge && !isTunnel && !isUrban && grade > 0.032f;

        if (!isHighway)
        {
            seg.CenterDetailVegetation = false;
            seg.SmoothDetailVegetation = false;
        }
        if (isUrban || isHighway || isPrimary)
        {
            // Keep urban sidewalks, primary arterials & highway guardrail shoulders crisp and weed-free!
            seg.Left.DetailVegetation = false;
            seg.Right.DetailVegetation = false;
        }
        // Solid downward embankment slopes (profile160 "embankment_down" on ETS2) drape smoothly from every
        // surface road shoulder into the tightly conformed BezierPatch terrain — eliminating ALL floating road gaps!
        // Bridges & tunnels use Size=0 so grass never hangs off bridge decks or blocks tunnel portals.
        var terrainSize = (isTunnel || isBridge) ? 0 : (isHighway ? 22 : (isPrimary ? 16 : (isUrban ? 10 : 14)));
        seg.Left.Terrain.Size = terrainSize;
        seg.Right.Terrain.Size = terrainSize;
        if (!isAts && !isBridge && !isTunnel)
        {
            var prof = new Token("profile160");
            seg.Left.Terrain.Profile = prof;
            seg.Right.Terrain.Profile = prof;
        }

        var embankmentMat = ((isUrban || isPrimary) && !isHighway && !string.IsNullOrWhiteSpace(assets?.TerrainUrbanTiles))
            ? assets.TerrainUrbanTiles
            : grassMat;
        if (!string.IsNullOrWhiteSpace(embankmentMat))
        {
            var mat = new Material(embankmentMat);
            seg.Recalculate();
            if (seg.Left.Terrain.QuadData.BrushMaterials.Count > 0)
                seg.Left.Terrain.QuadData.BrushMaterials[0] = mat;
            if (seg.Right.Terrain.QuadData.BrushMaterials.Count > 0)
                seg.Right.Terrain.QuadData.BrushMaterials[0] = mat;
        }

        // 1. Road Looks & Seamless Edges:
        //    - German rework family (ger1/ger4/ger29/ger11/ger14) ALL use Look="ger_1" + ger_sw_3m_a / ger_curb_15 /
        //      ger_sh_as_15 / ger_sh_15 / ger_drain_15 so EVERY road matches mod_ger_* intersections with ZERO seams!
        //    - Universal fallback (un11/un11_nar/un22/un22_2m/un33_2m) uses un_sw_15 / un_crb_15 / un_sh_15.
        if (!isAts && assets is not null && isGerRoad)
        {
            var isDirtRoad = rt.Equals("ger37", StringComparison.OrdinalIgnoreCase);
            var gerLook = new Token("ger_1");
            seg.Right.Look = gerLook;
            if (isDirtRoad)
                seg.Right.Variant = new Token("default");
            else if (rt.Equals("ger1", StringComparison.OrdinalIgnoreCase))
                seg.Right.Variant = new Token(isUrban ? (segIdx % 4 == 0 ? "parking" : (segIdx % 2 == 0 ? "city_de" : "single_de")) : "broken_de");
            else if (rt.Equals("ger4", StringComparison.OrdinalIgnoreCase))
                seg.Right.Variant = new Token(isUrban && segIdx % 3 == 0 ? "parking" : "lane_broken");
            else if (rt.Equals("ger29", StringComparison.OrdinalIgnoreCase) || rt.Equals("ger7", StringComparison.OrdinalIgnoreCase))
                seg.Right.Variant = new Token("city_de");
            else
                seg.Right.Variant = new Token("default");

            if (isTwoTemplate)
            {
                seg.Left.Look = gerLook;
                seg.Left.Variant = seg.Right.Variant;
            }

            if (isDirtRoad)
            {
                var sh = new Token(assets.EdgeGerShoulder ?? "ger_sh_15");
                seg.Right.RightEdge = sh; seg.Right.RightEdgeLook = gerLook;
                seg.Right.LeftEdge = sh; seg.Right.LeftEdgeLook = gerLook;
                seg.Left.RightEdge = default; seg.Left.LeftEdge = default;
            }
            else if ((isBridge || isTunnel) && !isTwoTemplate && halfW <= 6.5f)
            {
                var dr = new Token(assets.EdgeGerDrain ?? assets.EdgeGerCurb ?? "ger_drain_15");
                seg.Right.RightEdge = dr; seg.Right.RightEdgeLook = gerLook;
                seg.Right.LeftEdge = dr; seg.Right.LeftEdgeLook = gerLook;
                seg.Left.RightEdge = default; seg.Left.LeftEdge = default;
            }
            else if (isDividedMotorway)
            {
                var shAsp = new Token(assets.EdgeGerShoulderAsphalt ?? "ger_sh_as_15");
                var shMed = new Token(assets.EdgeGerShoulder ?? "ger_sh_15");
                seg.Right.RightEdge = shAsp; seg.Right.RightEdgeLook = gerLook;
                seg.Right.LeftEdge = shMed; seg.Right.LeftEdgeLook = gerLook;
                seg.Left.RightEdge = shAsp; seg.Left.RightEdgeLook = gerLook;
                seg.Left.LeftEdge = shMed; seg.Left.LeftEdgeLook = gerLook;
            }
            else if (isTwoTemplate)
            {
                // 0m-offset 2+2 city boulevard (ger29/ger7): outer edges on Right.RightEdge & Left.RightEdge ONLY
                // (never populate inner LeftEdge or a curb would slice down the center median!)
                Token outerEdge;
                if (isUrban && !isBridge && !isTunnel && !string.IsNullOrWhiteSpace(assets.EdgeGerSidewalk) && segLen >= 12f)
                    outerEdge = new Token(assets.EdgeGerSidewalk);
                else if (isUrban && !string.IsNullOrWhiteSpace(assets.EdgeGerCurb))
                    outerEdge = new Token(assets.EdgeGerCurb);
                else
                    outerEdge = new Token(assets.EdgeGerShoulderAsphalt ?? "ger_sh_as_15");

                seg.Right.RightEdge = outerEdge; seg.Right.RightEdgeLook = gerLook;
                seg.Left.RightEdge = outerEdge; seg.Left.RightEdgeLook = gerLook;
                seg.Right.LeftEdge = default; seg.Left.LeftEdge = default;
            }
            else if (isUrban && !isHighway)
            {
                var useSidewalk = !string.IsNullOrWhiteSpace(assets.EdgeGerSidewalk)
                    && segLen >= 12f
                    && roadClass is not ("service" or "living_street");
                if (useSidewalk)
                {
                    var sw = new Token(assets.EdgeGerSidewalk!);
                    seg.Right.RightEdge = sw; seg.Right.RightEdgeLook = gerLook;
                    seg.Right.LeftEdge = sw; seg.Right.LeftEdgeLook = gerLook;
                }
                else if (!string.IsNullOrWhiteSpace(assets.EdgeGerCurb))
                {
                    var crb = new Token(assets.EdgeGerCurb);
                    seg.Right.RightEdge = crb; seg.Right.RightEdgeLook = gerLook;
                    seg.Right.LeftEdge = crb; seg.Right.LeftEdgeLook = gerLook;
                }
                seg.Left.RightEdge = default; seg.Left.LeftEdge = default;
            }
            else
            {
                var sh = new Token((isPrimary || isHighway)
                    ? (assets.EdgeGerShoulderAsphalt ?? "ger_sh_as_15")
                    : (assets.EdgeGerShoulder ?? "ger_sh_15"));
                seg.Right.RightEdge = sh; seg.Right.RightEdgeLook = gerLook;
                seg.Right.LeftEdge = sh; seg.Right.LeftEdgeLook = gerLook;
                seg.Left.RightEdge = default; seg.Left.LeftEdge = default;
            }
        }
        else if (!isAts && assets is not null && rt.StartsWith("un", StringComparison.OrdinalIgnoreCase))
        {
            if ((isBridge || isTunnel) && !isTwoTemplate && halfW <= 6.5f)
            {
                if (!string.IsNullOrWhiteSpace(assets.EdgeBridgeCurb))
                {
                    var bc = new Token(assets.EdgeBridgeCurb);
                    seg.Right.RightEdge = bc;
                    seg.Right.LeftEdge = bc;
                }
            }
            else if (isTwoTemplate)
            {
                var sh = new Token(assets.EdgeShoulderAsphalt ?? assets.EdgeShoulder ?? "un_shasp_15");
                var shLook = new Token("asph_new_01");
                seg.Right.RightEdge = sh; seg.Right.RightEdgeLook = shLook;
                seg.Right.LeftEdge = sh; seg.Right.LeftEdgeLook = shLook;
                seg.Left.RightEdge = sh; seg.Left.RightEdgeLook = shLook;
                seg.Left.LeftEdge = sh; seg.Left.LeftEdgeLook = shLook;
            }
            else if (isUrban && !isHighway)
            {
                var useSidewalk = !string.IsNullOrWhiteSpace(assets.EdgeSidewalk)
                    && segLen >= 16f
                    && roadClass is not ("service" or "living_street");
                if (useSidewalk)
                {
                    var sw = new Token(assets.EdgeSidewalk!);
                    var swLook = new Token(assets.EdgeSidewalkLook ?? "t00a_00a");
                    seg.Right.RightEdge = sw; seg.Right.RightEdgeLook = swLook;
                    seg.Right.LeftEdge = sw; seg.Right.LeftEdgeLook = swLook;
                }
                else if (!string.IsNullOrWhiteSpace(assets.EdgeCurb))
                {
                    var crb = new Token(assets.EdgeCurb);
                    var crbLook = new Token(assets.EdgeCurbLook ?? "00a");
                    seg.Right.RightEdge = crb; seg.Right.RightEdgeLook = crbLook;
                    seg.Right.LeftEdge = crb; seg.Right.LeftEdgeLook = crbLook;
                }
                seg.Left.RightEdge = default; seg.Left.LeftEdge = default;
            }
            else if (!string.IsNullOrWhiteSpace(assets.EdgeShoulder))
            {
                var sh = new Token(assets.EdgeShoulder);
                var shLook = new Token("asph_new_01");
                seg.Right.RightEdge = sh; seg.Right.RightEdgeLook = shLook;
                seg.Right.LeftEdge = sh; seg.Right.LeftEdgeLook = shLook;
                seg.Left.RightEdge = default; seg.Left.LeftEdge = default;
            }
        }

        // 2. Railings, 3D Tunnels, Bridges & Crash Barriers (ETS2 & ATS parity!)
        for (var i = 0; i < seg.Left.Railings.Models.Length; i++)
        {
            seg.Left.Railings.Models[i].Model = default;
            seg.Left.Railings.Models[i].Offset = 0f;
        }
        for (var i = 0; i < seg.Right.Railings.Models.Length; i++)
        {
            seg.Right.Railings.Models[i].Model = default;
            seg.Right.Railings.Models[i].Offset = 0f;
        }
        seg.Left.Railings.InvertRailing = false;
        seg.Right.Railings.InvertRailing = false;

        var guardTok = guardrailTok ?? assets?.RailingGuardrail;
        var bridgeTok = bridgeRailTok ?? assets?.RailingBridge;
        var tunnelTok = halfW > 6.5f ? (assets?.RailingTunnel2Lane ?? assets?.RailingTunnel1Lane) : assets?.RailingTunnel1Lane;
        if (isTunnel && !string.IsNullOrWhiteSpace(tunnelTok))
        {
            // Vanilla ETS2 europe.mbd requires RoadResolution.Normal (15m step — TruckLib's HighPoly 5m step hides
            // 15m tunnel arch meshes!) and places symmetric 3D tunnel bores (railing.37 small_road_tunnel / railing.28
            // city_tunel) on Left.Railings.Models[0]@0 so the arch centers over the carriageway!
            seg.Resolution = RoadResolution.Normal;
            seg.Left.Railings.Models[0].Model = new Token(tunnelTok);
            seg.Left.Railings.Models[0].Offset = 0f;
        }
        else if (isBridge && !isTwoTemplate && halfW <= 6.5f && !string.IsNullOrWhiteSpace(bridgeTok))
        {
            // railing.13 (bridge/simple.pmd) is a symmetric 13m full bridge parapet+piers centered at X=0 -> Right[0]@0 ONLY!
            seg.Right.Railings.Models[0].Model = new Token(bridgeTok);
            seg.Right.Railings.Models[0].Offset = 0f;
        }
        else if (!string.IsNullOrWhiteSpace(guardTok) && (isBridge || isDividedMotorway || isHighway || isSteepSlope))
        {
            var rTok = new Token(guardTok);
            var outerOff = halfW + 1.15f;
            seg.Right.Railings.Models[0].Model = rTok;
            seg.Right.Railings.Models[0].Offset = outerOff;
            seg.Left.Railings.Models[0].Model = rTok;
            seg.Left.Railings.Models[0].Offset = outerOff;
            if (isDividedMotorway && seg.Right.Railings.Models.Length > 1 && seg.Left.Railings.Models.Length > 1)
            {
                // Double center-median W-beam crash barrier inside the 2m motorway median!
                seg.Right.Railings.Models[1].Model = rTok;
                seg.Right.Railings.Models[1].Offset = 0.55f;
                seg.Left.Railings.Models[1].Model = rTok;
                seg.Left.Railings.Models[1].Offset = 0.55f;
                seg.Left.Railings.InvertRailing = true;
            }
        }

        // 3. Roadside Repeating Models: staggered urban street lamps or rural/highway reflective delineator posts (ETS2 & ATS!)
        if (seg.Right.Models.Length > 0) seg.Right.Models[0].Name = default;
        if (seg.Left.Models.Length > 0) seg.Left.Models[0].Name = default;

        if (!isBridge && !isTunnel && !rt.Equals("ger37", StringComparison.OrdinalIgnoreCase) && assets is not null)
        {
            if (isUrban && !isHighway && segLen >= 22f && !string.IsNullOrWhiteSpace(assets.RoadModelLamp))
            {
                var rightEdgeStr = seg.Right.RightEdge.ToString();
                var hasSw = !isAts && (rightEdgeStr == assets.EdgeSidewalk || rightEdgeStr == assets.EdgeGerSidewalk);
                var lampOff = halfW + (hasSw ? 1.85f : 0.65f);
                var lampTok = new Token(assets.RoadModelLamp);
                seg.Right.Models[0].Name = lampTok;
                seg.Right.Models[0].Distance = 36f;
                seg.Right.Models[0].Offset = lampOff;
                seg.Right.Models[0].Shift = false;
                seg.Right.Models[0].Flip = false;

                seg.Left.Models[0].Name = lampTok;
                seg.Left.Models[0].Distance = 36f;
                seg.Left.Models[0].Offset = lampOff;
                seg.Left.Models[0].Shift = true;
                seg.Left.Models[0].Flip = false; // SCS Left RoadSide auto-mirrors inward when Flip=false
            }
            else if ((!isUrban || isHighway) && segLen >= 25f && !string.IsNullOrWhiteSpace(assets.RoadModelDelineator))
            {
                var postOff = halfW + 1.15f;
                var postTok = new Token(assets.RoadModelDelineator);
                seg.Right.Models[0].Name = postTok;
                seg.Right.Models[0].Distance = 40f;
                seg.Right.Models[0].Offset = postOff;
                seg.Right.Models[0].Shift = false;
                seg.Right.Models[0].Flip = false;

                seg.Left.Models[0].Name = postTok;
                seg.Left.Models[0].Distance = 40f;
                seg.Left.Models[0].Offset = postOff;
                seg.Left.Models[0].Shift = false;
                seg.Left.Models[0].Flip = false;
            }
        }

        if (!string.IsNullOrWhiteSpace(forestVeg) && !isUrban && (isHighway || isPrimary) && segLen >= 45f && segIdx % 3 == 0)
        {
            var vegTok = new Token(forestVeg);
            seg.Left.Vegetation[0].Name = vegTok;
            seg.Left.Vegetation[0].Density = 55;
            seg.Left.Vegetation[0].From = 24;
            seg.Left.Vegetation[0].To = 52;

            seg.Right.Vegetation[0].Name = vegTok;
            seg.Right.Vegetation[0].Density = 55;
            seg.Right.Vegetation[0].From = 24;
            seg.Right.Vegetation[0].To = 52;
        }
        else
        {
            seg.Left.Vegetation[0].Name = default;
            seg.Left.Vegetation[0].Density = 0;
            seg.Right.Vegetation[0].Name = default;
            seg.Right.Vegetation[0].Density = 0;
        }
    }

    private static List<Vector3> SubdividePolyline(
        List<double[]> raw,
        float offX,
        float offZ,
        float maxSegLen,
        float minSegLen,
        ElevationGridDto? elev = null,
        float slopedMaxSegLen = 30f)
    {
        var result = new List<Vector3>();
        var firstX = (float)raw[0][0] + offX;
        var firstZ = (float)raw[0][2] + offZ;
        var firstY = elev is not null ? elev.Sample(firstX - offX, firstZ - offZ, 4000f) : (float)raw[0][1];
        result.Add(new Vector3(firstX, firstY, firstZ));

        for (var i = 1; i < raw.Count; i++)
        {
            var nx = (float)raw[i][0] + offX;
            var nz = (float)raw[i][2] + offZ;
            var ny = elev is not null ? elev.Sample(nx - offX, nz - offZ, 4000f) : (float)raw[i][1];
            var next = new Vector3(nx, ny, nz);
            var prev = result[^1];
            var dist = Vector3.Distance(prev, next);
            if (dist < minSegLen) continue;

            // Adaptive vertical-profile check: only subdivide down to slopedMaxSegLen (30m) when real terrain
            // changes elevation or curves vertically across the chord, preserving flat 60-75m segments for clean splitting!
            var effectiveMaxLen = maxSegLen;
            if (elev is not null && dist > slopedMaxSegLen)
            {
                var midPt = (prev + next) * 0.5f;
                var midTerrainY = elev.Sample(midPt.X - offX, midPt.Z - offZ, 4000f);
                var chordDev = MathF.Abs(midTerrainY - midPt.Y);
                var elevDelta = MathF.Abs(next.Y - prev.Y);
                if (chordDev > 0.30f || elevDelta > 1.25f)
                {
                    effectiveMaxLen = MathF.Min(maxSegLen, slopedMaxSegLen);
                }
            }

            if (dist > effectiveMaxLen)
            {
                var steps = (int)Math.Ceiling(dist / effectiveMaxLen);
                for (var s = 1; s <= steps; s++)
                {
                    var lerpPt = Vector3.Lerp(prev, next, (float)s / steps);
                    if (elev is not null)
                    {
                        lerpPt.Y = elev.Sample(lerpPt.X - offX, lerpPt.Z - offZ, 4000f);
                    }
                    result.Add(lerpPt);
                }
            }
            else
            {
                result.Add(next);
            }
        }
        return result;
    }

    private static bool IsNearAnyRoad(Vector2 pt, List<RoadSeg2D> segments, float minDist)
    {
        var minDistSq = minDist * minDist;
        foreach (var seg in segments)
        {
            var ab = seg.B - seg.A;
            var lenSq = ab.LengthSquared();
            if (lenSq < 1e-4f) continue;
            var t = Math.Clamp(Vector2.Dot(pt - seg.A, ab) / lenSq, 0f, 1f);
            var proj = seg.A + ab * t;
            if (Vector2.DistanceSquared(pt, proj) < minDistSq) return true;
        }
        return false;
    }

    private static float ComputeLongestEdgeYaw(List<double[]> footprint)
    {
        var bestLenSq = 0.0;
        var bestYaw = 0f;
        for (var i = 0; i < footprint.Count; i++)
        {
            var a = footprint[i];
            var b = footprint[(i + 1) % footprint.Count];
            var dx = b[0] - a[0];
            var dz = b[1] - a[1];
            var lenSq = dx * dx + dz * dz;
            if (lenSq > bestLenSq)
            {
                bestLenSq = lenSq;
                bestYaw = (float)Math.Atan2(dx, dz);
            }
        }
        return bestYaw;
    }

    internal static (VerifiedModelAsset? Asset, string Variant, string Look) PickDiverseBuildingModel(
        List<VerifiedModelAsset> models,
        BuildingDto b,
        string preferredStyleTag,
        HashSet<string> nearbyTokens,
        float maxAllowedRadius,
        Vector2 center2D)
    {
        if (models.Count == 0 || maxAllowedRadius < 3.5f) return (null, "default", "default");
        var useLow = (b.UseKind ?? "").ToLowerInvariant();
        var desiredCat = useLow switch
        {
            "industrial" or "warehouse" or "factory" or "manufacture" or "garage" or "garages" => "industrial",
            "shop" or "retail" or "supermarket" or "kiosk" or "mall" => "shop",
            "hotel" or "motel" or "hostel" => "hotel",
            "school" or "hospital" or "clinic" or "kindergarten" or "college" or "civic" or "public" or "university" => "civic_school",
            "farm" or "farm_auxiliary" or "barn" or "cowshed" or "greenhouse" => "farm",
            "apartments" or "dormitory" or "terrace" => "apartment",
            "commercial" or "office" => "commercial",
            "detached" or "semidetached_house" or "bungalow" or "villa" or "house" or "cabin" or "chalet" => "house",
            _ => b.HeightM >= 18f ? "commercial" : (b.HeightM >= 10.5f ? "apartment" : "house"),
        };

        var targetH = b.HeightM > 2f ? b.HeightM : (desiredCat switch
        {
            "house" => 7.5f,
            "farm" => 7.0f,
            "shop" => 6.5f,
            "apartment" => 14.0f,
            "hotel" => 16.0f,
            "civic_school" => 13.0f,
            "commercial" => 22.0f,
            _ => 11.0f,
        });

        // Filter strictly by conservative yaw-invariant MaxRadiusM against road carriageway widths & reserved zones!
        var fitting = models.Where(m => m.MaxRadiusM <= maxAllowedRadius).ToList();
        if (fitting.Count == 0) return (null, "default", "default");

        var catPool = fitting.Where(m => m.Category == desiredCat).ToList();
        // Graceful subtype fallback before widening to full pool (e.g. shop/hotel/civic_school -> commercial/apartment, farm -> house)
        if (catPool.Count == 0 && desiredCat is "shop" or "hotel" or "civic_school")
            catPool = fitting.Where(m => m.Category is "commercial" or "apartment" or "shop").ToList();
        else if (catPool.Count == 0 && desiredCat == "farm")
            catPool = fitting.Where(m => m.Category is "house" or "industrial").ToList();
        if (catPool.Count == 0) catPool = fitting;

        // Match real OSM height within +/- 45% so charming 2-story homes never become 25m blocks
        var heightPool = catPool.Where(m => MathF.Abs(m.HeightM - targetH) <= MathF.Max(4.5f, targetH * 0.45f)).ToList();
        if (heightPool.Count >= 3) catPool = heightPool;

        // Strongly prefer regional architecture style when multiple regional models exist, while still blending
        // complementary styles to eliminate copy-paste monotony!
        var stylePool = catPool.Where(m =>
            string.Equals(m.StyleTag, preferredStyleTag, StringComparison.OrdinalIgnoreCase)
            || (preferredStyleTag == "general" && m.StyleTag is "germany" or "benelux" or "general")).ToList();
        if (stylePool.Count >= 6 && (b.Id % 5UL) != 0UL)
        {
            catPool = stylePool;
        }

        // Spatial anti-cloning: exclude any model already used within 85m!
        var freshPool = catPool.Where(m => !nearbyTokens.Contains(m.Token)).ToList();
        if (freshPool.Count > 0) catPool = freshPool;

        // Footprint dimension & aspect-ratio matching: narrow houses pick narrow houses, wide blocks pick wide blocks!
        if (catPool.Count >= 4 && b.FootprintXy.Count >= 3)
        {
            var fpW = (float)(b.FootprintXy.Max(p => p[0]) - b.FootprintXy.Min(p => p[0]));
            var fpD = (float)(b.FootprintXy.Max(p => p[1]) - b.FootprintXy.Min(p => p[1]));
            var fpLong = MathF.Max(fpW, fpD);
            var fpShort = MathF.Max(1f, MathF.Min(fpW, fpD));
            var fpAspect = fpLong / fpShort;
            var dimPool = catPool.Where(m =>
            {
                var mLong = MathF.Max(m.WidthM, m.DepthM);
                var mShort = MathF.Max(1f, MathF.Min(m.WidthM, m.DepthM));
                var mAspect = mLong / mShort;
                var aspectOk = MathF.Abs(mAspect - fpAspect) <= MathF.Max(0.75f, fpAspect * 0.45f);
                var sizeOk = MathF.Abs(mLong - fpLong) <= MathF.Max(8f, fpLong * 0.60f);
                return aspectOk && sizeOk;
            }).ToList();
            if (dimPool.Count >= 3)
            {
                catPool = dimPool;
            }
            else
            {
                var aspectPool = catPool.Where(m =>
                {
                    var mLong = MathF.Max(m.WidthM, m.DepthM);
                    var mShort = MathF.Max(1f, MathF.Min(m.WidthM, m.DepthM));
                    var mAspect = mLong / mShort;
                    return MathF.Abs(mAspect - fpAspect) <= MathF.Max(0.75f, fpAspect * 0.45f);
                }).ToList();
                if (aspectPool.Count >= 3) catPool = aspectPool;
            }
        }

        // Real-world OSM wall/roof color & facade material matching against PMD Look names!
        var colorCue = ((b.RoofColor ?? "") + " " + (b.Material ?? "")).ToLowerInvariant();
        string[]? lookKeywords = null;
        if (colorCue.Contains("brick")) lookKeywords = ["brick", "red", "brown"];
        else if (colorCue.Contains("yellow") || colorCue.Contains("ochre") || colorCue.Contains("gold")) lookKeywords = ["yellow", "orcher", "ochre", "beige"];
        else if (colorCue.Contains("red") || colorCue.Contains("maroon") || colorCue.Contains("terracotta")) lookKeywords = ["red", "brick", "pink"];
        else if (colorCue.Contains("blue") || colorCue.Contains("cyan")) lookKeywords = ["blue"];
        else if (colorCue.Contains("green")) lookKeywords = ["green"];
        else if (colorCue.Contains("white") || colorCue.Contains("cream")) lookKeywords = ["white", "light", "beige"];
        else if (colorCue.Contains("beige") || colorCue.Contains("tan") || colorCue.Contains("sand")) lookKeywords = ["beige", "yellow", "light"];
        else if (colorCue.Contains("brown") || colorCue.Contains("wood") || colorCue.Contains("timber")) lookKeywords = ["brown", "wood"];
        else if (colorCue.Contains("grey") || colorCue.Contains("gray") || colorCue.Contains("concrete") || colorCue.Contains("stone")) lookKeywords = ["grey", "gray", "stone", "plaster"];
        else if (colorCue.Contains("orange")) lookKeywords = ["orange", "red", "yellow"];
        else if (colorCue.Contains("plaster")) lookKeywords = ["plaster", "beige", "white"];

        if (lookKeywords is not null)
        {
            var colorModels = catPool.Where(m =>
                (m.AllLooks ?? [m.Look]).Any(lk => lookKeywords.Any(kw => lk.Contains(kw, StringComparison.OrdinalIgnoreCase)))).ToList();
            if (colorModels.Count >= 1) catPool = colorModels;
        }

        // Mix spatial coordinates + building ID with golden-ratio hashing for rich non-repeating neighborhood rhythm
        var h = b.Id * 11400714819323198485UL ^ ((ulong)(Math.Abs((int)center2D.X) * 73856093)) ^ ((ulong)(Math.Abs((int)center2D.Y) * 19349663));
        var chosen = catPool[(int)(h % (ulong)catPool.Count)];

        var looks = chosen.AllLooks is { Count: > 0 } ? chosen.AllLooks : [chosen.Look];
        var vars = chosen.AllVariants is { Count: > 0 } ? chosen.AllVariants : [chosen.Variant];
        string chosenLook;
        if (lookKeywords is not null)
        {
            var matchedLooks = looks.Where(lk => lookKeywords.Any(kw => lk.Contains(kw, StringComparison.OrdinalIgnoreCase))).ToList();
            chosenLook = matchedLooks.Count > 0
                ? matchedLooks[(int)((h >> 17) % (ulong)matchedLooks.Count)]
                : looks[(int)((h >> 17) % (ulong)looks.Count)];
        }
        else
        {
            chosenLook = looks[(int)((h >> 17) % (ulong)looks.Count)];
        }
        var chosenVar = vars[(int)((h >> 31) % (ulong)vars.Count)];
        return (chosen, chosenVar, chosenLook);
    }

    /// <summary>
    /// Strictly validates and parses canonical 4–6 digit WorldForge tile IDs (`t+0000+0000`,
    /// `t+10018-0005`), rejecting malformed IDs, negative zero (`t-0000+0000`), and overpadded
    /// non-canonical aliases (`t+00001+0000`) instead of silently defaulting to `(0, 0)` (P2-D).
    /// </summary>
    internal static bool TryParseTileOffset(string tileId, out int tx, out int ty)
    {
        tx = 0;
        ty = 0;
        if (string.IsNullOrEmpty(tileId) || tileId.Length < 11 || tileId.Length > 15 || tileId[0] != 't')
            return false;
        if (tileId[1] != '+' && tileId[1] != '-')
            return false;
        int sep = -1;
        for (int i = 2; i < tileId.Length; i++)
        {
            char c = tileId[i];
            if (c == '+' || c == '-')
            {
                sep = i;
                break;
            }
            if (c < '0' || c > '9')
                return false;
        }
        if (sep < 0)
            return false;
        int xDigits = sep - 2;
        int yDigits = tileId.Length - (sep + 1);
        if (xDigits < 4 || xDigits > 6 || yDigits < 4 || yDigits > 6)
            return false;
        for (int i = sep + 1; i < tileId.Length; i++)
        {
            if (tileId[i] < '0' || tileId[i] > '9')
                return false;
        }
        if (int.TryParse(tileId.AsSpan(1, sep - 1), System.Globalization.NumberStyles.AllowLeadingSign, System.Globalization.CultureInfo.InvariantCulture, out var parsedX) &&
            int.TryParse(tileId.AsSpan(sep), System.Globalization.NumberStyles.AllowLeadingSign, System.Globalization.CultureInfo.InvariantCulture, out var parsedY))
        {
            if ((parsedX == 0 && tileId[1] == '-') || (parsedY == 0 && tileId[sep] == '-'))
                return false;
            if (Math.Abs(parsedX) > 999_999 || Math.Abs(parsedY) > 999_999)
                return false;
            // Reject non-canonical overpadded aliases like `t+00001+0000`
            string canonical = string.Format(System.Globalization.CultureInfo.InvariantCulture, "t{0:+0000;-0000}{1:+0000;-0000}", parsedX, parsedY);
            if (!string.Equals(canonical, tileId, StringComparison.Ordinal))
                return false;
            tx = parsedX;
            ty = parsedY;
            return true;
        }
        return false;
    }
}

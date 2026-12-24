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
    int ConnectedCompanyDepots = 0);

public sealed record GraphReachabilityReport(
    bool StarterHubConnectedToRoadGraph,
    int ReachableRoadsFromGarage,
    int ReachablePrefabsFromGarage,
    int ConnectedCompanyDepots,
    int TotalCompanyDepots,
    int ConnectedFuelStations,
    int TotalFuelStations,
    bool TraversedJunctionToExternalRoad);

public static class ScsMapBuilder
{
    public const string ExporterVersion = "0.4.0";

    private static readonly UTF8Encoding Utf8NoBom = new(encoderShouldEmitUTF8Identifier: false);

    private sealed class PlacedJunction(Vector2 center, Prefab prefab, PrefabDescriptor ppd, float yaw)
    {
        public Vector2 Center { get; } = center;
        public Prefab Prefab { get; } = prefab;
        public PrefabDescriptor Descriptor { get; } = ppd;
        public float Yaw { get; } = yaw;
        public HashSet<ushort> UsedNodes { get; } = [];
    }

    private sealed record RoadSeg2D(Vector2 A, Vector2 B, bool IsMajor);
    private sealed record RoadNodeAnchor(Vector3 WorldPos, TileVectorsDto Tile, float OffX, float OffZ, bool IsMajor);
    private sealed record OsmRoadMeta(string RoadClass, bool IsBridge, TileVectorsDto Tile, float OffX, float OffZ, bool IsMajor, int SegIdx);
    private sealed record CityRecord(string Token, string DisplayName, float X, float Y, float Z, int Priority, TileVectorsDto Tile, float OffX, float OffZ);
    private sealed record FuelCandidate(TileVectorsDto Tile, float OffX, float OffZ, PropDto Prop);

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
        string? bridgeRailTok)
    {
        public Map Map { get; } = map;
        public AssetCatalogInfo Assets { get; } = assets;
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
        bool requireInstalledGame = true)
    {
        var target = GameProbe.NormalizeGameTarget(gameTarget);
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
                _ => 1,
            },
            CityScale = 1,
        };

        var motorwayLook = assets.RoadMotorway ?? (assets.IsAts ? "us_hw_2" : "un22_2m");
        var primaryLook = assets.RoadPrimary ?? motorwayLook;
        var urbanLook = assets.RoadUrban ?? primaryLook;
        var grassMat = assets.TerrainGrass ?? (assets.IsAts ? null : "2");
        var meadowMat = assets.TerrainMeadow ?? grassMat;
        var farmlandMat = assets.TerrainFarmland ?? grassMat;
        var rockMat = assets.TerrainRock ?? grassMat;
        var urbanMat = assets.TerrainUrban ?? grassMat;
        var waterMat = assets.TerrainWater ?? (assets.IsAts ? null : "7");
        var forestVeg = assets.VegetationForest;
        var guardrailTok = assets.RailingGuardrail;
        var bridgeRailTok = assets.RailingBridge;
        var bridgeLook = assets.RoadBridge ?? primaryLook;

        var originSwLat = ir.Manifest.OriginSwLat ?? ir.Manifest.OriginLat;
        var originSwLon = ir.Manifest.OriginSwLon ?? ir.Manifest.OriginLon;

        var defaultRegion = ResolveValidRegion(
            assets.IsAts
                ? ResolveAtsState(ir.Manifest.OriginLat, ir.Manifest.OriginLon)
                : ResolveEts2Country(ir.Manifest.OriginLat, ir.Manifest.OriginLon),
            assets.IsAts ? "california" : "germany",
            assets.CountryIds);

        var scaleDiv = Math.Max(1.0, map.NormalScale);

        var buildingCapPerTile = perfTier switch
        {
            "ultra-light" => 80,
            "high" => 600,
            _ => 250,
        };
        var roadSegCapPerTile = perfTier switch
        {
            "ultra-light" => 500,
            "high" => 2500,
            _ => 1200,
        };
        var patchGridN = perfTier switch
        {
            "ultra-light" => 8,
            "high" => 16,
            _ => 12,
        };

        var roadCount = 0;
        var buildingCount = 0;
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

        // PASS 1: Junction prefabs, road network, city discovery, & fuel/rest prop collection
        foreach (var tile in ir.Tiles)
        {
            var (tx, ty) = ParseTileOffset(tile.TileId);
            var offX = tx * 4000f;
            var offZ = -ty * 4000f;

            var placedJunctions = tile.Junctions is not null
                ? PlaceJunctionPrefabs(map, assets, prefabCache, tile.Junctions, tile.Elevation, tile.Landcover, offX, offZ, reservedClearZones, bounds)
                : new List<PlacedJunction>();
            allPlacedJunctions.AddRange(placedJunctions);

            var tileRoadSegs2D = new List<RoadSeg2D>();
            var tileRoadSegs = 0;

            var orderedRoads = tile.Roads
                .OrderBy(r => RoadPriority(r.Class))
                .ToList();

            foreach (var road in orderedRoads)
            {
                if (tileRoadSegs >= roadSegCapPerTile) break;
                if (road.PointsXyz.Count < 2) continue;

                var isMajor = road.Class is "motorway" or "motorway_link" or "trunk" or "trunk_link"
                    or "primary" or "primary_link" or "secondary" or "secondary_link";
                var roadLook = road.ZLayer > 0
                    ? bridgeLook
                    : road.Class switch
                    {
                        "motorway" or "motorway_link" or "trunk" or "trunk_link" => motorwayLook,
                        "primary" or "primary_link" or "secondary" or "secondary_link" => primaryLook,
                        _ => urbanLook,
                    };

                var pts = SubdividePolyline(road.PointsXyz, offX, offZ, 250f, 3.0f);
                if (pts.Count < 2 || PolylineLength(pts) < 20f) continue;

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
                        var seg2d = new RoadSeg2D(new Vector2(pts[i - 1].X, pts[i - 1].Z), new Vector2(pts[i].X, pts[i].Z), isMajor);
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

                    var snappedStart = TryFindFreeJunctionNode(placedJunctions, p0, 28f);
                    var snappedEnd = TryFindFreeJunctionNode(placedJunctions, p1, 28f);
                    if (snappedStart.HasValue && snappedEnd.HasValue
                        && snappedStart.Value.Junction == snappedEnd.Value.Junction)
                    {
                        seg = null;
                        continue;
                    }

                    var startPos = snappedStart?.NodePos ?? p0;
                    var endPos = p1;

                    // Check incoming direction compatibility before snapping/attaching to end junction node
                    var canAttachEnd = false;
                    if (snappedEnd.HasValue)
                    {
                        var incomingDir = new Vector2(snappedEnd.Value.NodePos.X - startPos.X, snappedEnd.Value.NodePos.Z - startPos.Z);
                        var nodeWorldDir = GetWorldNodeDirection(snappedEnd.Value.Junction.Descriptor, snappedEnd.Value.NodeIndex, snappedEnd.Value.Junction.Yaw);
                        if (IsDirectionCompatibleForAttach(incomingDir, nodeWorldDir))
                        {
                            endPos = snappedEnd.Value.NodePos;
                            canAttachEnd = true;
                        }
                        else
                        {
                            // Stop safely outside the junction footprint instead of twisting the road
                            var len = incomingDir.Length();
                            if (len > 22f)
                            {
                                var pullBack = (incomingDir / len) * 18f;
                                endPos = new Vector3(snappedEnd.Value.NodePos.X - pullBack.X, p1.Y, snappedEnd.Value.NodePos.Z - pullBack.Y);
                            }
                            else
                            {
                                seg = null;
                                continue;
                            }
                        }
                    }

                    if (Vector3.Distance(startPos, endPos) < 2.0f) continue;

                    var attachedStart = false;
                    if (snappedStart.HasValue)
                    {
                        try
                        {
                            seg = snappedStart.Value.Junction.Prefab.AppendRoad(
                                snappedStart.Value.NodeIndex,
                                endPos,
                                roadLook,
                                8f,
                                8f);
                            snappedStart.Value.Junction.UsedNodes.Add(snappedStart.Value.NodeIndex);
                            attachedJunctionConnections++;
                            attachedStart = true;
                        }
                        catch
                        {
                            // Fallback to standalone road segment so the rest of the polyline survives cleanly
                            var segDir = new Vector2(endPos.X - startPos.X, endPos.Z - startPos.Z);
                            if (segDir.Length() > 22f)
                            {
                                var step = Vector2.Normalize(segDir) * 18f;
                                startPos = new Vector3(startPos.X + step.X, startPos.Y, startPos.Z + step.Y);
                            }
                            seg = Road.Add(map, startPos, endPos, roadLook);
                        }
                    }
                    else if (seg is null)
                    {
                        seg = Road.Add(map, startPos, endPos, roadLook);
                    }
                    else
                    {
                        seg = seg.Append(endPos);
                    }

                    var attachedEnd = false;
                    if (canAttachEnd && snappedEnd.HasValue)
                    {
                        try
                        {
                            snappedEnd.Value.Junction.Prefab.Attach(snappedEnd.Value.NodeIndex, seg.ForwardNode);
                            snappedEnd.Value.Junction.UsedNodes.Add(snappedEnd.Value.NodeIndex);
                            attachedJunctionConnections++;
                            attachedEnd = true;
                        }
                        catch
                        {
                            // Keep road segment detached cleanly without aborting remaining polyline
                        }
                    }

                    ConfigureRoadSegment(seg, road.Class, road.ZLayer > 0, grassMat, forestVeg, guardrailTok, bridgeRailTok, tileRoadSegs);
                    createdOsmRoads.Add(seg);
                    osmRoadUids.Add(seg.Uid);
                    osmRoadMeta[seg.Uid] = new OsmRoadMeta(road.Class, road.ZLayer > 0, tile, offX, offZ, isMajor, tileRoadSegs);

                    if (assets.CountryIds is not null && assets.CountryIds.Count > 0)
                    {
                        var (lat0, lon0) = ApproxLatLonFromWorld(originSwLat, originSwLon, startPos.X, startPos.Z, scaleDiv);
                        var (lat1, lon1) = ApproxLatLonFromWorld(originSwLat, originSwLon, endPos.X, endPos.Z, scaleDiv);
                        var c0 = assets.IsAts ? ResolveAtsState(lat0, lon0) : ResolveEts2Country(lat0, lon0);
                        var c1 = assets.IsAts ? ResolveAtsState(lat1, lon1) : ResolveEts2Country(lat1, lon1);
                        if (c0 != "unknown" && c1 != "unknown" && c0 != c1
                            && assets.CountryIds.TryGetValue(c0, out var id0)
                            && assets.CountryIds.TryGetValue(c1, out var id1))
                        {
                            seg.Node.IsCountryBorder = true;
                            seg.Node.BackwardCountry = id0;
                            seg.Node.ForwardCountry = id1;
                        }
                    }

                    roadCount++;
                    tileRoadSegs++;

                    if (attachedEnd || (snappedEnd.HasValue && !canAttachEnd))
                    {
                        seg = null;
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
                    var tok = MakeCityToken(ea.Name, ea.Id, usedCityTokens);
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
            var (ftx, fty) = ParseTileOffset(fallbackTile.TileId);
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
            var fallbackTok = MakeCityToken(modName, 1, usedCityTokens);
            citiesToPlace.Add(new CityRecord(fallbackTok, modName, cityX, cityY, cityZ, 0, fallbackTile, fallbackOffX, fallbackOffZ));
        }

        var firstCity = citiesToPlace[0];
        var startY = SampleElevAtWorld(firstCity.Tile, firstCity.X, firstCity.Z, firstCity.OffX, firstCity.OffZ, firstCity.Y);
        map.StartPosition = new Vector3(firstCity.X, startY + 120f, firstCity.Z);

        foreach (var city in citiesToPlace)
        {
            var cy = SampleElevAtWorld(city.Tile, city.X, city.Z, city.OffX, city.OffZ, city.Y);
            CityArea.Add(map, new Vector3(city.X, cy, city.Z), city.Token, 350f, 350f);
            bounds.Include(city.X, city.Z);
        }

        var graph = new RoadGraphState(
            map, assets, prefabCache,
            createdOsmRoads, osmRoadUids, osmRoadMeta, allPlacedJunctions,
            allRoadSegments2D, reservedClearZones, bounds,
            grassMat, forestVeg, guardrailTok, bridgeRailTok);

        // Playable Starter Hub spliced/attached directly into the real TruckLib OSM road graph
        var hubRes = PlaceStarterHub(graph, firstCity, primaryLook, urbanLook);
        attachedJunctionConnections += hubRes.Attachments;
        roadCount += hubRes.AddedRoads;

        var companyToken = assets.IsAts ? "walbert" : "tradeaux";
        var companyRes = PlaceCompanyDepots(graph, citiesToPlace, companyToken, urbanLook);
        attachedJunctionConnections += companyRes.Attachments;
        roadCount += companyRes.AddedRoads;

        var fuelRes = PlaceFuelStations(graph, fuelCandidates, urbanLook);
        fuelStationCount += fuelRes.PlacedCount;
        attachedJunctionConnections += fuelRes.Attachments;
        roadCount += fuelRes.AddedRoads;

        var reachability = VerifyStarterHubGraphReachability(map, osmRoadUids);

        // ONLY place Ferry Ports when actual water exists near the cities
        var ferryPorts = PlaceFerryPortsIfCoastal(map, assets, prefabCache, citiesToPlace, reservedClearZones, bounds);

        // PASS 2: Buildings (respecting 45m+ prefab clearance!), smoothed terrain patches, clipped water sub-patches, rails, cut planes
        foreach (var ctx in tileContexts)
        {
            var tile = ctx.Tile;
            var offX = ctx.OffX;
            var offZ = ctx.OffZ;

            if (assets.Buildings.Count > 0)
            {
                var tileBuildings = 0;
                foreach (var b in tile.Buildings)
                {
                    if (tileBuildings >= buildingCapPerTile) break;
                    if (b.FootprintXy.Count < 3) continue;

                    var cx = (float)b.FootprintXy.Average(p => p[0]) + offX;
                    var cz = (float)b.FootprintXy.Average(p => p[1]) + offZ;
                    var center2D = new Vector2(cx, cz);

                    if (IsNearAnyRoad(center2D, ctx.RoadSegments2D, 14.0f)) continue;
                    if (IsInsideAnyClearZone(center2D, reservedClearZones)) continue;
                    if (IsWaterCell(tile.Landcover, cx - offX, cz - offZ)) continue;

                    var yaw = ComputeLongestEdgeYaw(b.FootprintXy);
                    var chosen = PickBuildingModel(assets.Buildings, b);
                    var gy = tile.Elevation?.Sample(cx - offX, cz - offZ, 4000f) ?? b.GroundY;
                    var model = TruckLib.ScsMap.Model.Add(map, new Vector3(cx, gy, cz), chosen.Token, chosen.Variant, chosen.Look);
                    model.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                    model.ViewDistance = b.HeightM >= 14f ? (ushort)1000 : (ushort)500;
                    ctx.BuildingCenters2D.Add(center2D);
                    bounds.Include(cx, cz);
                    tileBuildings++;
                    buildingCount++;
                }
            }

            if (tile.Elevation is not null)
            {
                patchCount += BuildTerrainPatches(
                    map, tile.Elevation, tile.Landcover, offX, offZ, patchGridN,
                    ctx.RoadSegments2D, ctx.BuildingCenters2D,
                    grassMat, meadowMat, farmlandMat, rockMat, urbanMat, forestVeg);
                bounds.Include(offX, offZ);
                bounds.Include(offX + 4000f, offZ + 4000f);
            }

            if (tile.Water is not null)
            {
                BuildWaterFeatures(map, tile.Water, tile.Elevation, offX, offZ, waterMat, ctx.RoadSegments2D, ctx.BuildingCenters2D);
            }

            if (tile.Rails is not null)
            {
                BuildRailMapOverlays(map, tile.Rails, offX, offZ);
            }

            if (tile.Buildings.Count >= 4)
            {
                CutPlane.Add(map, [new Vector3(2000f + offX, 0f, 2000f + offZ), new Vector3(2000f + offX, 0f, 2100f + offZ)], false);
                cutPlaneCount++;
            }
        }

        var mapDir = Path.Combine(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, modName);

        // Complete standalone calibrated def/map_data.sii for world map & GPS (ETS2 1.58 schema, UTF-8 no BOM)
        Directory.CreateDirectory(Path.Combine(stagingDir, "def"));
        File.WriteAllText(
            Path.Combine(stagingDir, "def", "map_data.sii"),
            BuildCalibratedMapDataSii(bounds),
            Utf8NoBom);

        for (var idx = 0; idx < companyRes.Cities.Count; idx++)
        {
            var cityTok = companyRes.Cities[idx];
            var compEditorDir = Path.Combine(stagingDir, "def", "company", companyToken, "editor");
            Directory.CreateDirectory(compEditorDir);
            File.WriteAllText(
                Path.Combine(compEditorDir, $"{cityTok}.sii"),
                $"SiiNunit\n{{\ncompany_def : .wf_c{idx}\n{{\n\tcity: {cityTok}\n\tprefab: {assets.PrefabCompany?.Token ?? "31"}\n}}\n}}\n",
                Utf8NoBom);
        }

        if (ferryPorts.Count == 2)
        {
            var defFerryDir = Path.Combine(stagingDir, "def", "ferry");
            var defConnDir = Path.Combine(defFerryDir, "connection");
            Directory.CreateDirectory(defConnDir);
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
            var (pa, pb) = (ferryPorts[0], ferryPorts[1]);
            File.WriteAllText(
                Path.Combine(defConnDir, $"{pa.Token}_{pb.Token}.sii"),
                $"SiiNunit\n{{\nferry_connection : ferry.conn.{pa.Token}.{pb.Token}\n{{\n\tprice: 250\n\ttime: 120\n\tdistance: 40\n}}\n}}\n",
                Utf8NoBom);
            File.WriteAllText(
                Path.Combine(defConnDir, $"{pb.Token}_{pa.Token}.sii"),
                $"SiiNunit\n{{\nferry_connection : ferry.conn.{pb.Token}.{pa.Token}\n{{\n\tprice: 250\n\ttime: 120\n\tdistance: 40\n}}\n}}\n",
                Utf8NoBom);
        }

        var defCityDir = Path.Combine(stagingDir, "def", "city");
        Directory.CreateDirectory(defCityDir);
        foreach (var city in citiesToPlace)
        {
            var safeName = SanitizeSiiString(city.DisplayName);
            var (clat, clon) = ApproxLatLonFromWorld(originSwLat, originSwLon, city.X, city.Z, scaleDiv);
            var rawRegion = assets.IsAts ? ResolveAtsState(clat, clon) : ResolveEts2Country(clat, clon);
            var cityRegion = ResolveValidRegion(rawRegion, defaultRegion, assets.CountryIds);

            File.WriteAllText(
                Path.Combine(stagingDir, "def", $"city.{city.Token}.sii"),
                $"SiiNunit\n{{\n@include \"city/{city.Token}.sui\"\n}}\n",
                Utf8NoBom);
            File.WriteAllText(
                Path.Combine(defCityDir, $"{city.Token}.sui"),
                $"city_data: city.{city.Token}\n{{\n\tcity_name: \"{safeName}\"\n\tcity_name_localized: \"{safeName}\"\n\tcountry: {cityRegion}\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n}}\n",
                Utf8NoBom);
        }

        File.WriteAllText(
            Path.Combine(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"{ExporterVersion}\"\n\tdisplay_name: \"WorldForge ({target.ToUpperInvariant()}): {SanitizeSiiString(modName)}\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Utf8NoBom);

        File.WriteAllText(
            Path.Combine(stagingDir, "description.txt"),
            $"Target Game: {target.ToUpperInvariant()}\nGenerated by WorldForge v{ExporterVersion} (DLC mode: {dlcMode}, Perf tier: {perfTier}).\nIncludes sculpted terrain, road-connected prefabs, starter garage/service, fuel stations, and real-world roads.\n",
            Utf8NoBom);

        var attr = new StringBuilder();
        attr.AppendLine("WorldForge Generated Mod — Dataset Attribution");
        attr.AppendLine("==============================================");
        if (ir.Manifest.Attribution.Any(a => a.NonCommercial))
        {
            attr.AppendLine("WARNING: NON-COMMERCIAL datasets enabled. Do not distribute commercially.");
        }
        foreach (var a in ir.Manifest.Attribution)
        {
            attr.AppendLine($"- {a.Dataset} ({a.License})");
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
            dlc_mode = dlcMode,
            perf_tier = perfTier,
            road_count = roadCount,
            building_count = buildingCount,
            patch_count = patchCount,
            ferry_port_count = ferryPorts.Count,
            fuel_station_count = fuelStationCount,
            attached_junction_connections = attachedJunctionConnections,
            starter_hub_connected_to_road_graph = reachability.StarterHubConnectedToRoadGraph,
            connected_company_depots = reachability.ConnectedCompanyDepots,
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
            reachability.ConnectedCompanyDepots);
    }

    public static bool IsFuelOrRestProp(string? kind) =>
        string.Equals(kind, "fuel", StringComparison.OrdinalIgnoreCase)
        || string.Equals(kind, "rest_area", StringComparison.OrdinalIgnoreCase)
        || string.Equals(kind, "gas_station", StringComparison.OrdinalIgnoreCase);

    /// <summary>
    /// Computes the right-handed +Y rotation angle (radians) that aligns a prefab PPD's node[0]
    /// local Direction vector onto <paramref name="desiredWorldDir2D"/> (pointing INTO the prefab).
    /// </summary>
    public static float ComputePrefabYawForNode0(Vector3 localNode0Dir, Vector2 desiredWorldDir2D)
    {
        var d0x = localNode0Dir.X;
        var d0z = localNode0Dir.Z;
        var wx = desiredWorldDir2D.X;
        var wz = desiredWorldDir2D.Y;
        if (d0x * d0x + d0z * d0z < 1e-6f || wx * wx + wz * wz < 1e-6f)
            return 0f;
        var desiredAngle = MathF.Atan2(-wx, -wz);
        var localAngle = MathF.Atan2(-d0x, -d0z);
        return desiredAngle - localAngle;
    }

    public static Vector2 GetWorldNodeDirection(PrefabDescriptor ppd, ushort nodeIdx, float yaw)
    {
        if (nodeIdx >= ppd.Nodes.Count) return new Vector2(0f, -1f);
        var local = ppd.Nodes[nodeIdx].Direction;
        var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        var world = Vector3.Transform(local, rot);
        var v = new Vector2(world.X, world.Z);
        return v.LengthSquared() > 1e-6f ? Vector2.Normalize(v) : new Vector2(0f, -1f);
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
            + "\tzoom_uplift[3]: 4000.0\n"
            + "\tzoom_uplift[4]: 1000.0\n"
            + "\tzoom_uplift[5]: 5000.0\n"
            + "\tzoom_uplift[6]: 18500.0\n"
            + "\tzoom_uplift[7]: 45000.0\n"
            + "\tplayer_size[0]: 15.0\n"
            + "\tplayer_size[1]: 35.0\n"
            + "\tplayer_size[2]: 120.0\n"
            + "\tplayer_size[3]: 500.0\n"
            + "\tplayer_size[4]: 90.0\n"
            + "\tplayer_size[5]: 350.0\n"
            + "\tplayer_size[6]: 900.0\n"
            + "\tplayer_size[7]: 2200.0\n"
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

    private static (PlacedJunction Junction, ushort NodeIndex, Vector3 NodePos)? TryFindFreeJunctionNode(
        List<PlacedJunction> junctions,
        Vector3 pt,
        float snapRadius)
    {
        var pt2D = new Vector2(pt.X, pt.Z);
        var bestDist2 = snapRadius * snapRadius;
        (PlacedJunction, ushort, Vector3)? best = null;
        foreach (var j in junctions)
        {
            if (Vector2.DistanceSquared(j.Center, pt2D) > (snapRadius + 45f) * (snapRadius + 45f))
                continue;
            for (ushort k = 0; k < j.Prefab.Nodes.Count; k++)
            {
                if (j.UsedNodes.Contains(k)) continue;
                var node = j.Prefab.Nodes[k];
                if (node.ForwardItem is not null || node.BackwardItem is not null) continue;
                var n2D = new Vector2(node.Position.X, node.Position.Z);
                var d2 = Vector2.DistanceSquared(n2D, pt2D);
                if (d2 < bestDist2)
                {
                    bestDist2 = d2;
                    best = (j, k, node.Position);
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

    private static int BuildTerrainPatches(
        Map map,
        ElevationGridDto elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        int gridN,
        List<RoadSeg2D> roadSegments2D,
        List<Vector2> buildingCenters2D,
        string? grassMat,
        string? meadowMat,
        string? farmlandMat,
        string? rockMat,
        string? urbanMat,
        string? forestVeg)
    {
        var count = 0;
        var patchSize = 4000f / gridN;

        for (var gz = 0; gz < gridN; gz++)
        {
            for (var gx = 0; gx < gridN; gx++)
            {
                var localMinX = gx * patchSize;
                var localMinZ = gz * patchSize;
                var pcx = offX + localMinX + patchSize * 0.5f;
                var pcz = offZ + localMinZ + patchSize * 0.5f;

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
                        var y = elev.Sample(lx, lz, 4000f);
                        // Gentle road-centerline depression (-0.35m within 10m) avoids deep trenches & Z-fighting
                        if (IsNearAnyRoad(new Vector2(offX + lx, offZ + lz), roadSegments2D, 10f))
                        {
                            y -= 0.35f;
                        }
                        minY = Math.Min(minY, y);
                        maxY = Math.Max(maxY, y);
                        cps[r, c] = new Vector3(dx, y, dz);
                    }
                }

                var patch = BezierPatch.Add(map, new Vector3(pcx, 0f, pcz), cps);
                count++;
                var hasBuildings = buildingCenters2D.Any(b =>
                    b.X >= offX + localMinX && b.X <= offX + localMinX + patchSize &&
                    b.Y >= offZ + localMinZ && b.Y <= offZ + localMinZ + patchSize);

                var slopeSpan = maxY - minY;
                var lcCode = landcover?.Sample(localMinX + patchSize * 0.5f, localMinZ + patchSize * 0.5f, 4000f) ?? 1;
                var biomeMat = slopeSpan > 45f || lcCode == 6 ? rockMat
                    : hasBuildings || lcCode == 4 ? urbanMat
                    : lcCode == 3 || (slopeSpan < 8f && minY < 40f) ? farmlandMat
                    : ((gx + gz) % 2 == 0 ? grassMat : meadowMat);

                if (!string.IsNullOrWhiteSpace(biomeMat) && patch.QuadData.BrushMaterials.Count > 0)
                {
                    patch.QuadData.BrushMaterials[0] = new Material(biomeMat);
                }

                if (!string.IsNullOrWhiteSpace(forestVeg) && !hasBuildings && slopeSpan is >= 10f and <= 65f && (gx + gz) % 2 == 0)
                {
                    patch.Vegetation[0].Name = new Token(forestVeg);
                    patch.Vegetation[0].Density = 45;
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

    private static void BuildWaterFeatures(
        Map map,
        List<WaterDto> waterList,
        ElevationGridDto? elev,
        float offX,
        float offZ,
        string? waterMat,
        List<RoadSeg2D> roadSegments2D,
        List<Vector2> buildingCenters2D)
    {
        var placedAreas = 0;
        var placedPatches = 0;
        foreach (var w in waterList)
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

                // Subdivide polygon into clipped sub-patches ONLY where polygon points lie and clear of roads/buildings
                if (!string.IsNullOrWhiteSpace(waterMat) && placedPatches < 80)
                {
                    var nx = Math.Clamp((int)MathF.Ceiling(width / 120f), 1, 6);
                    var nz = Math.Clamp((int)MathF.Ceiling(height / 120f), 1, 6);
                    var cellW = width / nx;
                    var cellH = height / nz;

                    for (var iz = 0; iz < nz && placedPatches < 80; iz++)
                    {
                        for (var ix = 0; ix < nx && placedPatches < 80; ix++)
                        {
                            var lx = minX + (ix + 0.5f) * cellW;
                            var lz = minZ + (iz + 0.5f) * cellH;
                            if (!IsPointInPolygon(new Vector2(lx, lz), w.PointsXy)) continue;

                            var worldCenter = new Vector2(offX + lx, offZ + lz);
                            if (IsNearAnyRoad(worldCenter, roadSegments2D, 10f)) continue;
                            if (buildingCenters2D.Any(b => Vector2.DistanceSquared(b, worldCenter) < 10f * 10f)) continue;

                            var subY = (elev?.Sample(lx, lz, 4000f) ?? wy) - 0.3f;
                            var patch = BezierPatch.Add(
                                map,
                                new Vector3(worldCenter.X, subY, worldCenter.Y),
                                Math.Clamp(cellW, 12f, 200f),
                                Math.Clamp(cellH, 12f, 200f));
                            if (patch.QuadData.BrushMaterials.Count > 0)
                            {
                                patch.QuadData.BrushMaterials[0] = new Material(waterMat);
                            }
                            placedPatches++;
                        }
                    }
                }

                // Accurate polygon MapArea (up to 32 sampled vertices)
                var step = Math.Max(1, w.PointsXy.Count / 32);
                var areaPts = w.PointsXy
                    .Where((_, idx) => idx % step == 0)
                    .Take(32)
                    .Select(p => new Vector3((float)p[0] + offX, wy, (float)p[1] + offZ))
                    .ToList();
                if (areaPts.Count >= 3)
                {
                    var ma = MapArea.Add(map, areaPts, MapAreaType.Visual);
                    ma.Color = 0xFFCC7722;
                }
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
                    var ma = MapArea.Add(map, quad, MapAreaType.Visual);
                    ma.Color = 0xFFCC7722;
                    placedAreas++;
                }
            }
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
        HashSet<ulong>? osmRoadUids = null)
    {
        var slavePrefabUids = new HashSet<ulong>();
        var garageSeen = new HashSet<ulong>();
        var companySeen = new HashSet<ulong>();
        var fuelSeen = new HashSet<ulong>();
        var garages = new List<Prefab>();
        var companies = new List<Prefab>();
        var fuelStations = new List<Prefab>();

        foreach (var item in map.MapItems.Values)
        {
            if (item is Garage g && g.Prefab is Prefab gp)
            {
                slavePrefabUids.Add(gp.Uid);
                if (garageSeen.Add(gp.Uid)) garages.Add(gp);
            }
            else if (item is Company c && c.Prefab is Prefab cp)
            {
                slavePrefabUids.Add(cp.Uid);
                if (companySeen.Add(cp.Uid)) companies.Add(cp);
            }
            else if (item is FuelPump f && f.Prefab is Prefab fp)
            {
                slavePrefabUids.Add(fp.Uid);
                if (fuelSeen.Add(fp.Uid)) fuelStations.Add(fp);
            }
            else if (item is Service s && s.Prefab is Prefab sp)
            {
                slavePrefabUids.Add(sp.Uid);
            }
        }

        var (garConnected, garRoads, garPrefabs, garTraversed) = garages.Count > 0
            ? CheckPrefabReachesRoadGraph(garages[0], osmRoadUids, slavePrefabUids)
            : (false, 0, 0, false);

        var connectedCompanies = 0;
        foreach (var cp in companies)
        {
            if (CheckPrefabReachesRoadGraph(cp, osmRoadUids, slavePrefabUids).Connected)
                connectedCompanies++;
        }

        var connectedFuel = 0;
        foreach (var fp in fuelStations)
        {
            if (CheckPrefabReachesRoadGraph(fp, osmRoadUids, slavePrefabUids).Connected)
                connectedFuel++;
        }

        return new GraphReachabilityReport(
            garConnected,
            garRoads,
            garPrefabs,
            connectedCompanies,
            companies.Count,
            connectedFuel,
            fuelStations.Count,
            garTraversed);
    }

    private static (bool Connected, int ReachableRoads, int ReachablePrefabs, bool TraversedJunctionToExternalRoad)
        CheckPrefabReachesRoadGraph(
            Prefab startPrefab,
            HashSet<ulong>? osmRoadUids,
            HashSet<ulong> slavePrefabUids)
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
                    // After Map.Open deserialization (no osmRoadUids set), prove that this road
                    // is NOT merely a stub dead-ending at a slave hub prefab (Garage/Service/Company/Fuel).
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

        return (connected, visitedRoads.Count, visitedPrefabs.Count, traversedJunctionToExternalRoad);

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

    private static List<ushort> GetFreeNonOriginNodes(PlacedJunction j)
    {
        var free = new List<ushort>();
        for (ushort k = 0; k < j.Prefab.Nodes.Count; k++)
        {
            if (k == j.Prefab.Origin || j.Prefab.Nodes[k].IsRed) continue;
            if (j.UsedNodes.Contains(k)) continue;
            var node = j.Prefab.Nodes[k];
            if (node.ForwardItem is Prefab && node.BackwardItem is null)
            {
                free.Add(k);
            }
        }
        return free;
    }

    private static (PlacedJunction Junction, List<ushort> FreeArms)? FindConnectedJunctionWithFreeArms(
        RoadGraphState graph,
        Vector2 target2D,
        float maxDist,
        int minFreeArms)
    {
        PlacedJunction? bestJ = null;
        List<ushort>? bestArms = null;
        var bestD2 = maxDist * maxDist;

        foreach (var j in graph.AllPlacedJunctions)
        {
            var d2 = Vector2.DistanceSquared(j.Center, target2D);
            if (d2 >= bestD2) continue;
            var free = GetFreeNonOriginNodes(j);
            if (free.Count < minFreeArms) continue;
            if (!IsJunctionConnectedToOsmRoad(j.Prefab, graph.OsmRoadUids)) continue;
            bestD2 = d2;
            bestJ = j;
            bestArms = free;
        }
        return bestJ is not null && bestArms is not null ? (bestJ, bestArms) : null;
    }

    private static (Road Road, Vector3 SplitCenter, float SegLen)? FindSplittableRoadSegment(
        RoadGraphState graph,
        Vector2 target2D,
        float minSegLen,
        float halfSpan,
        float maxDist = 600f)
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
                    if (preferMajor && graph.OsmRoadMeta.TryGetValue(rd.Uid, out var meta) && !meta.IsMajor)
                        continue;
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
            float maxDist = 600f)
    {
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabCross4, out var crossPpd, out var crossPmd)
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

        var candidate = FindSplittableRoadSegment(graph, desiredCenter2D, minSegLen, halfSpan, maxDist);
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

        var cross = Prefab.Add(graph.Map, node0Pos, graph.Assets.PrefabCross4!.Token, crossPpd, crossPmd, rot);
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
        var segIdx = meta?.SegIdx ?? 0;
        ConfigureRoadSegment(segA, roadClass, isBridge, graph.GrassMat, graph.ForestVeg, graph.GuardrailTok, graph.BridgeRailTok, segIdx);
        ConfigureRoadSegment(segB, roadClass, isBridge, graph.GrassMat, graph.ForestVeg, graph.GuardrailTok, graph.BridgeRailTok, segIdx);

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

        // Net delta: 2 junction attachments; -1 deleted road + 2 spliced roads = +1 road
        return (placed, sideNodes, 2, 1);
    }

    private static (INode Node, bool IsForwardEnd, TileVectorsDto? Tile, float OffX, float OffZ)?
        FindNearestOpenOsmRoadNode(
            RoadGraphState graph,
            Vector2 target2D,
            float maxDist = 550f)
    {
        INode? bestNode = null;
        var bestIsFwd = false;
        TileVectorsDto? bestTile = null;
        float bestOffX = 0f, bestOffZ = 0f;
        var bestD2 = maxDist * maxDist;

        foreach (var rd in graph.CreatedOsmRoads)
        {
            graph.OsmRoadMeta.TryGetValue(rd.Uid, out var meta);

            if (rd.ForwardNode.ForwardItem is null && rd.ForwardNode.BackwardItem is Road)
            {
                var p = rd.ForwardNode.Position;
                var d2 = Vector2.DistanceSquared(target2D, new Vector2(p.X, p.Z));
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
                var d2 = Vector2.DistanceSquared(target2D, new Vector2(p.X, p.Z));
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
        bool checkClearZones = true)
    {
        var armPos = junction.Prefab.Nodes[armIdx].Position;
        var outDir = -GetWorldNodeDirection(junction.Descriptor, armIdx, junction.Yaw);
        if (outDir.LengthSquared() < 1e-4f) outDir = new Vector2(0f, -1f);
        outDir = Vector2.Normalize(outDir);

        foreach (var dist in distances)
        {
            var cand = new Vector2(armPos.X, armPos.Z) + outDir * dist;
            if (tile is not null && IsWaterCell(tile.Landcover, cand.X - offX, cand.Y - offZ)) continue;
            if (checkClearZones && IsInsideAnyClearZone(cand, graph.ReservedZones)) continue;
            return (cand, outDir);
        }

        if (checkClearZones)
        {
            // Retry ignoring reservedZones (but still avoiding water) so starter hubs/depots stay attached
            foreach (var dist in distances)
            {
                var cand = new Vector2(armPos.X, armPos.Z) + outDir * dist;
                if (tile is not null && IsWaterCell(tile.Landcover, cand.X - offX, cand.Y - offZ)) continue;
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
        out int roadsAdded)
    {
        attachmentsAdded = 0;
        roadsAdded = 0;
        if (armIdx == junction.Prefab.Origin || junction.Prefab.Nodes[armIdx].IsRed) return false;
        if (junction.UsedNodes.Contains(armIdx)) return false;
        if (childPrefab.Nodes.Count == 0) return false;

        try
        {
            var conn = junction.Prefab.AppendRoad(armIdx, childPrefab.Nodes[0].Position, accessLook, 6f, 6f);
            ConfigureRoadSegment(conn, roadClass, false, graph.GrassMat, null, null, null, 0);
            childPrefab.Attach(0, conn.ForwardNode);
            junction.UsedNodes.Add(armIdx);

            var linked = childPrefab.Nodes[0].ForwardItem is not null && childPrefab.Nodes[0].BackwardItem is not null;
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
            float lotClearanceRadius)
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
            // Road goes openNode -> child.Nodes[0], matching both Merge(openNode) and child.Attach(0, conn.ForwardNode)!
            var child2D = new Vector2(openPos.X, openPos.Z) + outDir * 60f;
            var childY = tile is not null ? SampleElevAtWorld(tile, child2D.X, child2D.Y, offX, offZ, fallbackY) : fallbackY;
            var childPos = new Vector3(child2D.X, childY, child2D.Y);
            var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, outDir) : 0f;
            var rot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            var childPrefab = Prefab.Add(graph.Map, childPos, asset.Token, ppd, pmd, rot);

            try
            {
                var conn = Road.Add(graph.Map, openPos, childPrefab.Nodes[0].Position, accessLook, 6f, 6f);
                ConfigureRoadSegment(conn, roadClass, false, graph.GrassMat, null, null, null, 0);
                conn.Node.Merge(openNode);
                childPrefab.Attach(0, conn.ForwardNode);
                ReservePrefabClearance(graph.ReservedZones, childPos, ppd, yaw, lotClearanceRadius);
                graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(openPos.X, openPos.Z), child2D, false));
                graph.Bounds.Include(childPos.X, childPos.Z);
                return (childPrefab, childPos, yaw, 2, 1);
            }
            catch
            {
                graph.Map.Delete(childPrefab);
                return null;
            }
        }

        // Type B: openNode has ForwardItem=Road, BackwardItem=null.
        // Place a Cross4 adapter whose non-origin node[2] connects to openNode (via Road adapter -> openNode),
        // and attach childPrefab.Nodes[0] to non-origin side arm node[1]!
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabCross4, out var crossPpd, out var crossPmd)
            || crossPpd is null || crossPpd.Nodes.Count < 4)
            return null;

        var pair = FindOppositeNodePair(crossPpd);
        if (!pair.HasValue || pair.Value.SideNodes.Count == 0) return null;
        var crossOutIdx = (ushort)pair.Value.OutIdx; // non-origin arm facing openNode
        var sideArmIdx = pair.Value.SideNodes[0];    // non-origin side arm for child

        var crossCenter2D = new Vector2(openPos.X, openPos.Z) + outDir * 55f;
        var crossY = tile is not null ? SampleElevAtWorld(tile, crossCenter2D.X, crossCenter2D.Y, offX, offZ, fallbackY) : fallbackY;
        var crossYaw = ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, -outDir);
        var crossRot = Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw);
        var spanHalf = 0.5f * Vector3.Distance(crossPpd.Nodes[pair.Value.InIdx].Position, crossPpd.Nodes[crossOutIdx].Position);
        var crossNode0Pos = new Vector3(crossCenter2D.X + outDir.X * spanHalf, crossY, crossCenter2D.Y + outDir.Y * spanHalf);
        var cross = Prefab.Add(graph.Map, crossNode0Pos, graph.Assets.PrefabCross4!.Token, crossPpd, crossPmd, crossRot);
        var placedCross = new PlacedJunction(crossCenter2D, cross, crossPpd, crossYaw);

        try
        {
            var bridge = Road.Add(graph.Map, cross.Nodes[crossOutIdx].Position, openPos, accessLook, 6f, 6f);
            ConfigureRoadSegment(bridge, roadClass, false, graph.GrassMat, null, null, null, 0);
            cross.Attach(crossOutIdx, bridge.Node);
            bridge.ForwardNode.Merge(openNode);
            placedCross.UsedNodes.Add(crossOutIdx);
            graph.AllPlacedJunctions.Add(placedCross);
            ReservePrefabClearance(graph.ReservedZones, crossNode0Pos, crossPpd, crossYaw, 45f);
            graph.AllRoadSegments2D.Add(new RoadSeg2D(
                new Vector2(bridge.Node.Position.X, bridge.Node.Position.Z),
                new Vector2(bridge.ForwardNode.Position.X, bridge.ForwardNode.Position.Z),
                false));

            var lot = TryComputeDryLotPosAlongArm(graph, placedCross, sideArmIdx, tile, offX, offZ, [65f, 85f, 50f], checkClearZones: true);
            var sideOutDir = lot?.OutDir2D ?? -GetWorldNodeDirection(crossPpd, sideArmIdx, crossYaw);
            var child2D = lot?.LotPos2D ?? (new Vector2(cross.Nodes[sideArmIdx].Position.X, cross.Nodes[sideArmIdx].Position.Z) + sideOutDir * 65f);
            var childY = tile is not null ? SampleElevAtWorld(tile, child2D.X, child2D.Y, offX, offZ, crossY) : crossY;
            var childPos = new Vector3(child2D.X, childY, child2D.Y);
            var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, sideOutDir) : 0f;
            var childPrefab = Prefab.Add(graph.Map, childPos, asset.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));

            if (ConnectChildPrefabToJunctionArm(graph, placedCross, sideArmIdx, childPrefab, accessLook, roadClass, out var att2, out var rds2))
            {
                ReservePrefabClearance(graph.ReservedZones, childPos, ppd, yaw, lotClearanceRadius);
                graph.Bounds.Include(childPos.X, childPos.Z);
                return (childPrefab, childPos, yaw, 2 + att2, 1 + rds2);
            }
            graph.Map.Delete(childPrefab);
        }
        catch
        {
            graph.Map.Delete(cross);
        }
        return null;
    }

    private static (int Attachments, int AddedRoads) PlaceStarterHub(
        RoadGraphState graph,
        CityRecord firstCity,
        string primaryLook,
        string urbanLook)
    {
        var attachments = 0;
        var addedRoads = 0;

        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabCross4, out var crossPpd, out var crossPmd) || crossPpd is null)
            return (0, 0);
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabGarage, out var garPpd, out var garPmd) || garPpd is null)
            return (0, 0);
        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabService, out var srvPpd, out var srvPmd) || srvPpd is null)
            return (0, 0);

        var cityPos2D = new Vector2(firstCity.X, firstCity.Z);
        PlacedJunction? hubJunction = null;
        List<ushort> sideArms = [];

        // Strategy 1: Reuse an existing OSM-connected junction near city center with >= 2 free non-origin arms
        var existing = FindConnectedJunctionWithFreeArms(graph, cityPos2D, maxDist: 280f, minFreeArms: 2);
        if (existing.HasValue)
        {
            hubJunction = existing.Value.Junction;
            sideArms = existing.Value.FreeArms;
        }

        // Strategy 2 (Primary): Split an existing OSM road segment and splice Cross4 directly into the road chain
        if (hubJunction is null)
        {
            var split = TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 650f)
                ?? TrySplitRoadWithCrossroad(graph, cityPos2D, maxDist: 50_000f);
            if (split.HasValue)
            {
                hubJunction = split.Value.Junction;
                sideArms = split.Value.SideNodes;
                attachments += split.Value.Attachments;
                addedRoads += split.Value.AddedRoads;
            }
        }

        // Strategy 3: Attach Cross4 directly to the nearest open (degree-1) OSM road endpoint INode
        if (hubJunction is null)
        {
            var open = FindNearestOpenOsmRoadNode(graph, cityPos2D, maxDist: 650f)
                ?? FindNearestOpenOsmRoadNode(graph, cityPos2D, maxDist: 50_000f);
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
                var hubY = SampleElevAtWorld(firstCity.Tile, hubCenter2D.X, hubCenter2D.Y, firstCity.OffX, firstCity.OffZ, openPos.Y);
                var spanHalf = 0.5f * Vector3.Distance(crossPpd.Nodes[pair.Value.InIdx].Position, crossPpd.Nodes[pair.Value.OutIdx].Position);

                // For Type A (openNode is ForwardEnd), incoming road enters cross.Nodes[inIdx] (node 0).
                // For Type B (openNode is BackwardEnd), road leaves cross.Nodes[outIdx] (non-origin node 2) toward openNode.
                var crossYaw = open.Value.IsForwardEnd
                    ? ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, outDir)
                    : ComputePrefabYawForNode0(crossPpd.Nodes[pair.Value.InIdx].Direction, -outDir);
                var node0Pos = open.Value.IsForwardEnd
                    ? new Vector3(hubCenter2D.X - outDir.X * spanHalf, hubY, hubCenter2D.Y - outDir.Y * spanHalf)
                    : new Vector3(hubCenter2D.X + outDir.X * spanHalf, hubY, hubCenter2D.Y + outDir.Y * spanHalf);
                var cross = Prefab.Add(
                    graph.Map,
                    node0Pos,
                    graph.Assets.PrefabCross4!.Token,
                    crossPpd,
                    crossPmd,
                    Quaternion.CreateFromAxisAngle(Vector3.UnitY, crossYaw));
                var placed = new PlacedJunction(hubCenter2D, cross, crossPpd, crossYaw);

                try
                {
                    if (open.Value.IsForwardEnd)
                    {
                        var conn = Road.Add(graph.Map, openPos, cross.Nodes[pair.Value.InIdx].Position, primaryLook, 8f, 8f);
                        ConfigureRoadSegment(conn, "secondary", false, graph.GrassMat, null, null, null, 0);
                        conn.Node.Merge(open.Value.Node);
                        cross.Attach((ushort)pair.Value.InIdx, conn.ForwardNode);
                        placed.UsedNodes.Add((ushort)pair.Value.InIdx);
                        graph.AllRoadSegments2D.Add(new RoadSeg2D(new Vector2(openPos.X, openPos.Z), new Vector2(cross.Nodes[pair.Value.InIdx].Position.X, cross.Nodes[pair.Value.InIdx].Position.Z), false));
                    }
                    else
                    {
                        var conn = Road.Add(graph.Map, cross.Nodes[pair.Value.OutIdx].Position, openPos, primaryLook, 8f, 8f);
                        ConfigureRoadSegment(conn, "secondary", false, graph.GrassMat, null, null, null, 0);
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

        // Last-resort standalone placement only if the entire dataset had zero road items
        if (hubJunction is null)
        {
            var hubY = SampleElevAtWorld(firstCity.Tile, cityPos2D.X, cityPos2D.Y, firstCity.OffX, firstCity.OffZ, firstCity.Y);
            var crossPos = new Vector3(cityPos2D.X, hubY, cityPos2D.Y);
            var cross = Prefab.Add(graph.Map, crossPos, graph.Assets.PrefabCross4!.Token, crossPpd, crossPmd, null);
            hubJunction = new PlacedJunction(cityPos2D, cross, crossPpd, 0f);
            graph.AllPlacedJunctions.Add(hubJunction);
            ReservePrefabClearance(graph.ReservedZones, crossPos, crossPpd, 0f, 45f);
            graph.Bounds.Include(crossPos.X, crossPos.Z);
            sideArms = GetFreeNonOriginNodes(hubJunction);
        }

        // Attach Starter Garage to first free non-origin side arm
        if (sideArms.Count > 0)
        {
            var garArm = sideArms[0];
            var garLot = TryComputeDryLotPosAlongArm(
                graph, hubJunction, garArm, firstCity.Tile, firstCity.OffX, firstCity.OffZ, [75f, 95f, 60f, 115f]);
            if (garLot.HasValue)
            {
                var garY = SampleElevAtWorld(firstCity.Tile, garLot.Value.LotPos2D.X, garLot.Value.LotPos2D.Y, firstCity.OffX, firstCity.OffZ, firstCity.Y);
                var garPos = new Vector3(garLot.Value.LotPos2D.X, garY, garLot.Value.LotPos2D.Y);
                var garYaw = garPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(garPpd.Nodes[0].Direction, garLot.Value.OutDir2D) : 0f;
                var garPrefab = Prefab.Add(graph.Map, garPos, graph.Assets.PrefabGarage!.Token, garPpd, garPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, garYaw));
                var garage = Garage.Add(graph.Map, garPrefab, garPos);
                garage.CityName = firstCity.Token;
                garage.IsBuyPoint = true;
                ReservePrefabClearance(graph.ReservedZones, garPos, garPpd, garYaw, 48f);
                graph.Bounds.Include(garPos.X, garPos.Z);

                if (ConnectChildPrefabToJunctionArm(graph, hubJunction, garArm, garPrefab, urbanLook, "residential", out var attG, out var rdsG))
                {
                    attachments += attG;
                    addedRoads += rdsG;
                }
            }
        }

        // Attach Starter Service to second free non-origin side arm
        if (sideArms.Count > 1)
        {
            var srvArm = sideArms[1];
            var srvLot = TryComputeDryLotPosAlongArm(
                graph, hubJunction, srvArm, firstCity.Tile, firstCity.OffX, firstCity.OffZ, [75f, 95f, 60f, 115f]);
            if (srvLot.HasValue)
            {
                var srvY = SampleElevAtWorld(firstCity.Tile, srvLot.Value.LotPos2D.X, srvLot.Value.LotPos2D.Y, firstCity.OffX, firstCity.OffZ, firstCity.Y);
                var srvPos = new Vector3(srvLot.Value.LotPos2D.X, srvY, srvLot.Value.LotPos2D.Y);
                var srvYaw = srvPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(srvPpd.Nodes[0].Direction, srvLot.Value.OutDir2D) : 0f;
                var srvPrefab = Prefab.Add(graph.Map, srvPos, graph.Assets.PrefabService!.Token, srvPpd, srvPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, srvYaw));
                _ = Service.Add(graph.Map, srvPrefab, srvPos);
                ReservePrefabClearance(graph.ReservedZones, srvPos, srvPpd, srvYaw, 48f);
                graph.Bounds.Include(srvPos.X, srvPos.Z);

                if (ConnectChildPrefabToJunctionArm(graph, hubJunction, srvArm, srvPrefab, urbanLook, "residential", out var attS, out var rdsS))
                {
                    attachments += attS;
                    addedRoads += rdsS;
                }
            }
        }

        return (attachments, addedRoads);
    }

    private static List<PlacedJunction> PlaceJunctionPrefabs(
        Map map,
        AssetCatalogInfo assets,
        Dictionary<string, LoadedPrefabData> prefabCache,
        List<JunctionDto> junctions,
        ElevationGridDto? elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        List<(Vector2 Center, float Radius)> reservedZones,
        BoundsTracker bounds)
    {
        var placed = new List<PlacedJunction>();
        var count = 0;
        foreach (var j in junctions)
        {
            if (count >= 12) break;
            var lx = (float)j.X;
            var lz = (float)j.Z;
            if (IsWaterCell(landcover, lx, lz)) continue;

            var pt2D = new Vector2(lx + offX, lz + offZ);
            if (placed.Any(p => Vector2.DistanceSquared(p.Center, pt2D) < 120f * 120f)) continue;

            var asset = j.Kind switch
            {
                "Roundabout" => assets.PrefabRound4,
                "ThreeWay" => assets.PrefabRound3,
                _ => assets.PrefabCross4,
            };
            if (!AssetCatalog.TryGetCachedPrefab(prefabCache, asset, out var ppd, out var pmd) || ppd is null) continue;

            var jy = elev?.Sample(lx, lz, 4000f) ?? (float)j.Y;
            var yaw = 0f;
            if (j.EdgeAnglesRad.Count > 0 && ppd.Nodes.Count > 0)
            {
                // EdgeAnglesRad is outward angle from junction center; node[0].Direction points INTO prefab
                var a0 = (float)j.EdgeAnglesRad[0];
                var intoDir = new Vector2(-MathF.Cos(a0), -MathF.Sin(a0));
                yaw = ComputePrefabYawForNode0(ppd.Nodes[0].Direction, intoDir);
            }
            var pos = new Vector3(pt2D.X, jy, pt2D.Y);
            var prefab = Prefab.Add(map, pos, asset!.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
            placed.Add(new PlacedJunction(pt2D, prefab, ppd, yaw));
            ReservePrefabClearance(reservedZones, pos, ppd, yaw, 45f);
            bounds.Include(pt2D.X, pt2D.Y);
            count++;
        }
        return placed;
    }

    private static (List<string> Cities, int Attachments, int AddedRoads) PlaceCompanyDepots(
        RoadGraphState graph,
        List<CityRecord> cities,
        string companyToken,
        string accessRoadLook)
    {
        var placed = new List<string>();
        var attachments = 0;
        var addedRoads = 0;

        if (!AssetCatalog.TryGetCachedPrefab(graph.PrefabCache, graph.Assets.PrefabCompany, out var ppd, out var pmd) || ppd is null)
            return (placed, 0, 0);

        foreach (var city in cities.Take(4))
        {
            var desired = new Vector2(city.X + 180f, city.Z + 120f);
            var placedThis = false;

            // Option A: Connect directly to a free non-origin arm on an existing OSM-connected junction
            var existing = FindConnectedJunctionWithFreeArms(graph, desired, maxDist: 360f, minFreeArms: 1);
            if (existing.HasValue)
            {
                var armIdx = existing.Value.FreeArms[0];
                var lot = TryComputeDryLotPosAlongArm(
                    graph, existing.Value.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [70f, 90f, 110f, 55f]);
                if (lot.HasValue)
                {
                    var dy = SampleElevAtWorld(city.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, city.OffX, city.OffZ, city.Y);
                    var pos = new Vector3(lot.Value.LotPos2D.X, dy, lot.Value.LotPos2D.Y);
                    var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                    var prefab = Prefab.Add(graph.Map, pos, graph.Assets.PrefabCompany!.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                    if (ConnectChildPrefabToJunctionArm(graph, existing.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds))
                    {
                        var comp = Company.Add(graph.Map, prefab, pos);
                        comp.CompanyName = companyToken;
                        comp.CityName = city.Token;
                        ReservePrefabClearance(graph.ReservedZones, pos, ppd, yaw, 50f);
                        graph.Bounds.Include(pos.X, pos.Z);
                        placed.Add(city.Token);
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

            // Option B: Split nearest OSM road segment with a Cross4 junction and attach depot to a free side arm
            if (!placedThis)
            {
                var split = TrySplitRoadWithCrossroad(graph, desired, maxDist: 650f)
                    ?? (placed.Count == 0 ? TrySplitRoadWithCrossroad(graph, desired, maxDist: 50_000f) : null);
                if (split.HasValue)
                {
                    attachments += split.Value.Attachments;
                    addedRoads += split.Value.AddedRoads;
                    foreach (var armIdx in split.Value.SideNodes)
                    {
                        var lot = TryComputeDryLotPosAlongArm(
                            graph, split.Value.Junction, armIdx, city.Tile, city.OffX, city.OffZ, [70f, 90f, 110f, 55f]);
                        if (!lot.HasValue) continue;
                        var dy = SampleElevAtWorld(city.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, city.OffX, city.OffZ, city.Y);
                        var pos = new Vector3(lot.Value.LotPos2D.X, dy, lot.Value.LotPos2D.Y);
                        var yaw = ppd.Nodes.Count > 0 ? ComputePrefabYawForNode0(ppd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                        var prefab = Prefab.Add(graph.Map, pos, graph.Assets.PrefabCompany!.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                        if (ConnectChildPrefabToJunctionArm(graph, split.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds))
                        {
                            var comp = Company.Add(graph.Map, prefab, pos);
                            comp.CompanyName = companyToken;
                            comp.CityName = city.Token;
                            ReservePrefabClearance(graph.ReservedZones, pos, ppd, yaw, 50f);
                            graph.Bounds.Include(pos.X, pos.Z);
                            placed.Add(city.Token);
                            attachments += att;
                            addedRoads += rds;
                            placedThis = true;
                            break;
                        }
                        graph.Map.Delete(prefab);
                    }
                }
            }

            // Option C: Connect directly to an open (degree-1) OSM road endpoint INode
            if (!placedThis)
            {
                var open = FindNearestOpenOsmRoadNode(graph, desired, maxDist: 650f)
                    ?? (placed.Count == 0 ? FindNearestOpenOsmRoadNode(graph, desired, maxDist: 50_000f) : null);
                if (open.HasValue)
                {
                    var res = PlaceAndConnectPrefabToOpenRoadNode(
                        graph, graph.Assets.PrefabCompany!, ppd, pmd,
                        open.Value.Node, open.Value.IsForwardEnd,
                        city.Tile, city.OffX, city.OffZ, city.Y,
                        accessRoadLook, "residential", 50f);
                    if (res.HasValue)
                    {
                        var comp = Company.Add(graph.Map, res.Value.Prefab, res.Value.Pos);
                        comp.CompanyName = companyToken;
                        comp.CityName = city.Token;
                        placed.Add(city.Token);
                        attachments += res.Value.Attachments;
                        addedRoads += res.Value.AddedRoads;
                    }
                }
            }
        }
        return (placed, attachments, addedRoads);
    }

    private static (int PlacedCount, int Attachments, int AddedRoads) PlaceFuelStations(
        RoadGraphState graph,
        List<FuelCandidate> candidates,
        string accessRoadLook)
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

            // Option A: Reuse an existing OSM-connected junction's free non-origin arm
            var existing = FindConnectedJunctionWithFreeArms(graph, pt2D, maxDist: 360f, minFreeArms: 1);
            if (existing.HasValue)
            {
                var armIdx = existing.Value.FreeArms[0];
                var lot = TryComputeDryLotPosAlongArm(
                    graph, existing.Value.Junction, armIdx, cand.Tile, cand.OffX, cand.OffZ, [65f, 85f, 50f, 105f]);
                if (lot.HasValue && !placedPositions.Any(p => Vector2.DistanceSquared(p, lot.Value.LotPos2D) < 100f * 100f))
                {
                    var py = SampleElevAtWorld(cand.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, cand.OffX, cand.OffZ, (float)cand.Prop.Y);
                    var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                    var yaw = gasPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(gasPpd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                    var prefab = Prefab.Add(graph.Map, pos, graph.Assets.PrefabGasStation!.Token, gasPpd, gasPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                    if (ConnectChildPrefabToJunctionArm(graph, existing.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds))
                    {
                        ReservePrefabClearance(graph.ReservedZones, pos, gasPpd, yaw, 45f);
                        graph.Bounds.Include(pos.X, pos.Z);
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

            // Option B: Split nearest OSM road segment with a Cross4 junction and connect to a free side arm
            if (!placedThis)
            {
                var split = TrySplitRoadWithCrossroad(graph, pt2D, maxDist: 550f);
                if (split.HasValue)
                {
                    attachments += split.Value.Attachments;
                    addedRoads += split.Value.AddedRoads;
                    foreach (var armIdx in split.Value.SideNodes)
                    {
                        var lot = TryComputeDryLotPosAlongArm(
                            graph, split.Value.Junction, armIdx, cand.Tile, cand.OffX, cand.OffZ, [65f, 85f, 50f, 105f]);
                        if (!lot.HasValue) continue;
                        var py = SampleElevAtWorld(cand.Tile, lot.Value.LotPos2D.X, lot.Value.LotPos2D.Y, cand.OffX, cand.OffZ, (float)cand.Prop.Y);
                        var pos = new Vector3(lot.Value.LotPos2D.X, py, lot.Value.LotPos2D.Y);
                        var yaw = gasPpd.Nodes.Count > 0 ? ComputePrefabYawForNode0(gasPpd.Nodes[0].Direction, lot.Value.OutDir2D) : 0f;
                        var prefab = Prefab.Add(graph.Map, pos, graph.Assets.PrefabGasStation!.Token, gasPpd, gasPmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
                        if (ConnectChildPrefabToJunctionArm(graph, split.Value.Junction, armIdx, prefab, accessRoadLook, "residential", out var att, out var rds))
                        {
                            ReservePrefabClearance(graph.ReservedZones, pos, gasPpd, yaw, 45f);
                            graph.Bounds.Include(pos.X, pos.Z);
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

            // Option C: Connect directly to nearest open (degree-1) OSM road endpoint INode
            if (!placedThis)
            {
                var open = FindNearestOpenOsmRoadNode(graph, pt2D, maxDist: 550f);
                if (open.HasValue)
                {
                    var res = PlaceAndConnectPrefabToOpenRoadNode(
                        graph, graph.Assets.PrefabGasStation!, gasPpd, gasPmd,
                        open.Value.Node, open.Value.IsForwardEnd,
                        cand.Tile, cand.OffX, cand.OffZ, (float)cand.Prop.Y,
                        accessRoadLook, "residential", 45f);
                    if (res.HasValue)
                    {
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
                try
                {
                    _ = FuelPump.Add(graph.Map, placedPrefab, placedPos);
                }
                catch
                {
                    // Prefab still provides station geometry even if a variant omits a FuelPump hook
                }
                placedPositions.Add(new Vector2(placedPos.X, placedPos.Z));
                perTileCount[tileId] = tCount + 1;
                placedCount++;
            }
        }

        return (placedCount, attachments, addedRoads);
    }

    private static List<(string Token, string DisplayName)> PlaceFerryPortsIfCoastal(
        Map map,
        AssetCatalogInfo assets,
        Dictionary<string, LoadedPrefabData> prefabCache,
        List<CityRecord> cities,
        List<(Vector2 Center, float Radius)> reservedZones,
        BoundsTracker bounds)
    {
        var ports = new List<(string Token, string DisplayName)>();
        if (assets.PrefabPort is null || cities.Count < 2) return ports;
        // Require actual water near BOTH endpoints so landlocked Zurich/Liechtenstein NEVER get ferry ports!
        var first = cities[0];
        var last = cities[^1];
        if (!HasWaterNearCity(first.Tile, first.X, first.Z, first.OffX, first.OffZ, 1200f)
            || !HasWaterNearCity(last.Tile, last.X, last.Z, last.OffX, last.OffZ, 1200f))
        {
            return ports;
        }
        if (!AssetCatalog.TryGetCachedPrefab(prefabCache, assets.PrefabPort, out var ppd, out var pmd) || ppd is null)
            return ports;

        var p0X = first.X - 240f;
        var p0Z = first.Z - 240f;
        var p0Y = SampleElevAtWorld(first.Tile, p0X, p0Z, first.OffX, first.OffZ, first.Y);
        var p0Pos = new Vector3(p0X, p0Y, p0Z);

        var p1X = last.X + 240f;
        var p1Z = last.Z + 240f;
        var p1Y = SampleElevAtWorld(last.Tile, p1X, p1Z, last.OffX, last.OffZ, last.Y);
        var p1Pos = new Vector3(p1X, p1Y, p1Z);

        var tok0 = $"p_{first.Token}";
        var tok1 = $"p_{last.Token}";
        if (tok0.Length > 12) tok0 = tok0[..12];
        if (tok1.Length > 12) tok1 = tok1[..12];
        if (tok0 == tok1) tok1 = "p_south";

        var prefab0 = Prefab.Add(map, p0Pos, assets.PrefabPort.Token, ppd, pmd, null);
        var ferry0 = Ferry.Add(map, p0Pos, new Token(tok0));
        ferry0.Prefab = prefab0;
        prefab0.Ferry = ferry0;
        prefab0.IsFerryEntrance = true;
        ReservePrefabClearance(reservedZones, p0Pos, ppd, 0f, 55f);
        bounds.Include(p0Pos.X, p0Pos.Z);
        ports.Add((tok0, $"{first.DisplayName} Port"));

        var prefab1 = Prefab.Add(map, p1Pos, assets.PrefabPort.Token, ppd, pmd, null);
        var ferry1 = Ferry.Add(map, p1Pos, new Token(tok1));
        ferry1.Prefab = prefab1;
        prefab1.Ferry = ferry1;
        prefab1.IsFerryEntrance = true;
        ReservePrefabClearance(reservedZones, p1Pos, ppd, 0f, 55f);
        bounds.Include(p1Pos.X, p1Pos.Z);
        ports.Add((tok1, $"{last.DisplayName} Port"));

        return ports;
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

    private static string MakeCityToken(string name, ulong id, HashSet<string> used)
    {
        var sb = new StringBuilder("wf_");
        foreach (var ch in name.ToLowerInvariant())
        {
            if ((ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9'))
                sb.Append(ch);
            else if (sb.Length > 3 && sb[^1] != '_')
                sb.Append('_');
            if (sb.Length >= 10) break;
        }
        var baseTok = sb.ToString().TrimEnd('_');
        if (baseTok.Length <= 3) baseTok = $"wf_c{id % 999999:x6}";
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
    /// Converts WorldForge SCS world `(worldX, worldZ)` back to approximate `(lat, lon)` using
    /// the real SW corner of tile `t+0000+0000`. Because `Z = 0` is the NORTH edge of tile
    /// `t+0000+0000` and `Z = 4000` is the SOUTH edge, `northM = (4000.0 - worldZ) * scaleDiv`.
    /// </summary>
    public static (double Lat, double Lon) ApproxLatLonFromWorld(
        double originSwLat,
        double originSwLon,
        double worldX,
        double worldZ,
        double scaleDiv)
    {
        var eastM = worldX * scaleDiv;
        var northM = (4000.0 - worldZ) * scaleDiv;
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

    public static string ResolveEts2Country(double lat, double lon)
    {
        if (lat is >= 47.048 and <= 47.271 && lon is >= 9.475 and <= 9.636
            && !(lat >= 47.14 && lon < 9.495))
            return "liechtenstein";
        if (lat is >= 49.44 and <= 50.19 && lon is >= 5.73 and <= 6.54) return "luxembourg";
        if (lat is >= 47.27 and <= 47.65 && lon is >= 9.53 and <= 10.20) return "austria";
        if (lat is >= 49.50 and <= 51.51 && lon is >= 2.54 and <= 6.41) return "belgium";
        if (lat is >= 50.75 and <= 53.56 && lon is >= 3.35 and <= 7.23) return "netherlands";
        if (lat is >= 45.82 and <= 47.81 && lon is >= 5.95 and <= 10.50)
        {
            if (lat < 45.825 || (lat < 45.95 && lon > 9.10)) return "italy";
            if (lat > 47.30 && lon > 9.65) return "austria";
            return "switzerland";
        }
        if (lat is >= 46.37 and <= 49.02 && lon is >= 9.53 and <= 17.16) return "austria";
        if (lat is >= 54.56 and <= 57.75 && lon is >= 8.07 and <= 15.19) return "denmark";
        if (lat is >= 48.55 and <= 51.06 && lon is >= 12.09 and <= 18.86) return "czech";
        if (lat is >= 41.33 and <= 51.09 && lon is >= -5.14 and <= 8.23) return "france";
        if (lat is >= 47.27 and <= 55.06 && lon is >= 5.87 and <= 15.04) return "germany";
        if (lat is >= 36.65 and <= 47.09 && lon is >= 6.63 and <= 18.52) return "italy";
        if (lat is >= 49.96 and <= 60.85 && lon is >= -8.18 and <= 1.76) return "uk";
        if (lat is >= 36.00 and <= 43.79 && lon is >= -9.30 and <= 3.33) return "spain";
        if (lat is >= 49.00 and <= 54.84 && lon is >= 14.12 and <= 24.15) return "poland";
        if (lat is >= 57.96 and <= 71.18 && lon is >= 4.50 and <= 31.17) return "norway";
        if (lat is >= 55.34 and <= 69.06 && lon is >= 11.11 and <= 24.17) return "sweden";
        if (lat is >= 59.81 and <= 70.09 && lon is >= 20.55 and <= 31.59) return "finland";
        return "unknown";
    }

    private static double CaliforniaEastLon(double lat)
    {
        if (lat >= 39.0) return -120.0;
        if (lat <= 35.0) return -114.63;
        return -120.0 + ((39.0 - lat) / 4.0) * 5.37;
    }

    public static string ResolveAtsState(double lat, double lon)
    {
        if (lat is >= 41.99 and <= 46.29 && lon is >= -124.57 and <= -116.46) return "oregon";
        if (lat is >= 45.54 and <= 49.00 && lon is >= -124.85 and <= -116.92) return "washington";
        if (lat is >= 32.53 and <= 42.01 && lon >= -124.48 && lon <= CaliforniaEastLon(lat)) return "california";
        if (lat is >= 35.00 and <= 42.00 && lon > CaliforniaEastLon(lat) && lon <= -114.04) return "nevada";
        if (lat is >= 31.33 and <= 37.00 && lon > Math.Max(-114.82, CaliforniaEastLon(lat)) && lon <= -109.04) return "arizona";
        if (lat is >= 41.99 and <= 49.00 && lon is >= -117.24 and <= -111.04) return "idaho";
        if (lat is >= 37.00 and <= 42.00 && lon is >= -114.05 and <= -109.04) return "utah";
        if (lat is >= 44.36 and <= 49.00 && lon is >= -116.05 and <= -104.04) return "montana";
        if (lat is >= 41.00 and <= 45.01 && lon is >= -111.06 and <= -104.05) return "wyoming";
        if (lat is >= 36.99 and <= 41.00 && lon is >= -109.06 and <= -102.04) return "colorado";
        if ((lat is >= 33.62 and <= 37.00 && lon is >= -100.00 and <= -94.43)
            || (lat is >= 36.50 and <= 37.00 && lon is >= -103.00 and <= -100.00))
            return "oklahoma";
        if (lat is >= 31.78 and <= 37.00 && lon is >= -109.05 and <= -103.00) return "new_mexico";
        if (lat is >= 25.84 and <= 36.50 && lon is >= -106.65 and <= -93.51) return "texas";
        if (lat is >= 37.00 and <= 40.00 && lon is >= -102.05 and <= -94.59) return "kansas";
        if (lat is >= 40.00 and <= 43.00 && lon is >= -104.05 and <= -95.31) return "nebraska";
        if (lat is >= 24.52 and <= 31.00 && lon is >= -87.63 and <= -80.03) return "florida";
        return "unknown";
    }

    private static void ConfigureRoadSegment(
        Road seg,
        string roadClass,
        bool isBridge,
        string? grassMat,
        string? forestVeg,
        string? guardrailTok,
        string? bridgeRailTok,
        int segIdx)
    {
        seg.ShowInUiMap = true;
        seg.ViewDistance = 1200;
        var isHighway = roadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link";
        var isPrimary = roadClass is "primary" or "primary_link" or "secondary" or "secondary_link";
        // Reduced terrain wing widths minimize Z-fighting on dense urban streets
        var terrainSize = isHighway ? 25 : (isPrimary ? 12 : 6);
        seg.Left.Terrain.Size = terrainSize;
        seg.Right.Terrain.Size = terrainSize;

        if (!string.IsNullOrWhiteSpace(grassMat))
        {
            var mat = new Material(grassMat);
            seg.Recalculate();
            if (seg.Left.Terrain.QuadData.BrushMaterials.Count > 0)
                seg.Left.Terrain.QuadData.BrushMaterials[0] = mat;
            if (seg.Right.Terrain.QuadData.BrushMaterials.Count > 0)
                seg.Right.Terrain.QuadData.BrushMaterials[0] = mat;
        }

        var rail = isBridge ? bridgeRailTok : (isHighway ? guardrailTok : null);
        if (!string.IsNullOrWhiteSpace(rail))
        {
            var rTok = new Token(rail);
            if (seg.Left.Railings.Models.Length > 0) seg.Left.Railings.Models[0].Model = rTok;
            if (seg.Right.Railings.Models.Length > 0) seg.Right.Railings.Models[0].Model = rTok;
        }
        else
        {
            if (seg.Left.Railings.Models.Length > 0) seg.Left.Railings.Models[0].Model = default;
            if (seg.Right.Railings.Models.Length > 0) seg.Right.Railings.Models[0].Model = default;
        }

        if (!string.IsNullOrWhiteSpace(forestVeg) && (isHighway || isPrimary) && segIdx % 3 == 0)
        {
            var vegTok = new Token(forestVeg);
            seg.Left.Vegetation[0].Name = vegTok;
            seg.Left.Vegetation[0].Density = 60;
            seg.Left.Vegetation[0].From = 14;
            seg.Left.Vegetation[0].To = 38;

            seg.Right.Vegetation[0].Name = vegTok;
            seg.Right.Vegetation[0].Density = 60;
            seg.Right.Vegetation[0].From = 14;
            seg.Right.Vegetation[0].To = 38;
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
        float minSegLen)
    {
        var result = new List<Vector3>();
        var first = new Vector3((float)raw[0][0] + offX, (float)raw[0][1], (float)raw[0][2] + offZ);
        result.Add(first);

        for (var i = 1; i < raw.Count; i++)
        {
            var next = new Vector3((float)raw[i][0] + offX, (float)raw[i][1], (float)raw[i][2] + offZ);
            var prev = result[^1];
            var dist = Vector3.Distance(prev, next);
            if (dist < minSegLen) continue;
            if (dist > maxSegLen)
            {
                var steps = (int)Math.Ceiling(dist / maxSegLen);
                for (var s = 1; s <= steps; s++)
                {
                    result.Add(Vector3.Lerp(prev, next, (float)s / steps));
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

    private static VerifiedModelAsset PickBuildingModel(List<VerifiedModelAsset> models, BuildingDto b)
    {
        var desiredCat = "house";
        if (b.UseKind is "industrial" or "warehouse" or "factory")
            desiredCat = "industrial";
        else if (b.HeightM >= 14f || b.UseKind is "apartments" or "commercial" or "office" or "retail")
            desiredCat = b.UseKind is "commercial" or "office" or "retail" ? "commercial" : "apartment";

        var pool = models.Where(m => m.Category == desiredCat).ToList();
        if (pool.Count == 0) pool = models;
        var idx = (int)(b.Id % (ulong)pool.Count);
        return pool[idx];
    }

    private static (int tx, int ty) ParseTileOffset(string tileId)
    {
        if (tileId.Length >= 11 && tileId[0] == 't')
        {
            if (int.TryParse(tileId.AsSpan(1, 5), out var tx) &&
                int.TryParse(tileId.AsSpan(6, 5), out var ty))
            {
                return (tx, ty);
            }
        }
        return (0, 0);
    }
}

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
    int FerryPortCount = 0);

public static class ScsMapBuilder
{
    public const string ExporterVersion = "0.3.3";

    private sealed class PlacedJunction(Vector2 center, Prefab prefab)
    {
        public Vector2 Center { get; } = center;
        public Prefab Prefab { get; } = prefab;
        public HashSet<ushort> UsedNodes { get; } = [];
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
        var assets = AssetCatalog.Inspect(gameDir, dlcMode, target);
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
        var grassMat = assets.TerrainGrass ?? (assets.IsAts ? null : "share_5");
        var meadowMat = assets.TerrainMeadow ?? grassMat;
        var farmlandMat = assets.TerrainFarmland ?? grassMat;
        var rockMat = assets.TerrainRock ?? grassMat;
        var urbanMat = assets.TerrainUrban ?? grassMat;
        var waterMat = assets.TerrainWater ?? (assets.IsAts ? null : "wtr_tran_15");
        var forestVeg = assets.VegetationForest;
        var guardrailTok = assets.RailingGuardrail;
        var bridgeRailTok = assets.RailingBridge;
        var bridgeLook = assets.RoadBridge ?? primaryLook;

        // Use real SW geographic origin of tile t+0000+0000 when available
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

        var sumX = 0.0;
        var sumY = 0.0;
        var sumZ = 0.0;
        var ptTotal = 0;

        var usedCityTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var discoveredCities = new List<(string Token, string DisplayName, float X, float Y, float Z, int Priority, TileVectorsDto Tile, float OffX, float OffZ)>();

        foreach (var tile in ir.Tiles)
        {
            var (tx, ty) = ParseTileOffset(tile.TileId);
            var offX = tx * 4000f;
            var offZ = -ty * 4000f;

            // Place junction prefabs first so nearby road endpoints snap to their control nodes
            var placedJunctions = tile.Junctions is not null
                ? PlaceJunctionPrefabs(map, assets, tile.Junctions, tile.Elevation, tile.Landcover, offX, offZ, gameDir, target)
                : new List<PlacedJunction>();

            var roadSegments2D = new List<(Vector2 A, Vector2 B)>();
            var tileRoadSegs = 0;

            var orderedRoads = tile.Roads
                .OrderBy(r => RoadPriority(r.Class))
                .ToList();

            foreach (var road in orderedRoads)
            {
                if (tileRoadSegs >= roadSegCapPerTile) break;
                if (road.PointsXyz.Count < 2) continue;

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
                    if (i > 0)
                    {
                        roadSegments2D.Add((new Vector2(pts[i - 1].X, pts[i - 1].Z), new Vector2(pts[i].X, pts[i].Z)));
                    }
                }

                Road? seg = null;
                for (var i = 0; i < pts.Count - 1; i++)
                {
                    if (tileRoadSegs >= roadSegCapPerTile) break;
                    var p0 = pts[i];
                    var p1 = pts[i + 1];

                    // Snap & ATTACH directly to an unoccupied prefab control node using TruckLib AppendRoad
                    var snappedStart = TryFindFreeJunctionNode(placedJunctions, p0, 26f);
                    var snappedEnd = TryFindFreeJunctionNode(placedJunctions, p1, 26f);
                    if (snappedStart.HasValue && snappedEnd.HasValue
                        && snappedStart.Value.Junction == snappedEnd.Value.Junction)
                    {
                        seg = null;
                        continue;
                    }

                    var startPos = snappedStart?.NodePos ?? p0;
                    var endPos = snappedEnd?.NodePos ?? p1;
                    if (Vector3.Distance(startPos, endPos) < 2.0f) continue;

                    if (snappedStart.HasValue)
                    {
                        seg = snappedStart.Value.Junction.Prefab.AppendRoad(
                            snappedStart.Value.NodeIndex,
                            endPos,
                            roadLook,
                            10f,
                            10f);
                        snappedStart.Value.Junction.UsedNodes.Add(snappedStart.Value.NodeIndex);
                    }
                    else if (seg is null)
                    {
                        seg = Road.Add(map, startPos, endPos, roadLook);
                    }
                    else
                    {
                        seg = seg.Append(endPos);
                    }

                    if (snappedEnd.HasValue)
                    {
                        try
                        {
                            snappedEnd.Value.Junction.Prefab.Attach(snappedEnd.Value.NodeIndex, seg.ForwardNode);
                            snappedEnd.Value.Junction.UsedNodes.Add(snappedEnd.Value.NodeIndex);
                        }
                        catch
                        {
                            // Prefab node may reject reverse attachment orientation
                        }
                    }

                    ConfigureRoadSegment(seg, road.Class, road.ZLayer > 0, grassMat, forestVeg, guardrailTok, bridgeRailTok, tileRoadSegs);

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

                    if (snappedEnd.HasValue)
                    {
                        seg = null;
                    }
                }
            }

            var buildingCenters2D = new List<Vector2>();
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

                    if (IsNearAnyRoad(center2D, roadSegments2D, 14.0f)) continue;
                    if (IsWaterCell(tile.Landcover, cx - offX, cz - offZ)) continue;

                    var yaw = ComputeLongestEdgeYaw(b.FootprintXy);
                    var chosen = PickBuildingModel(assets.Buildings, b);
                    var gy = tile.Elevation?.Sample(cx - offX, cz - offZ, 4000f) ?? b.GroundY;
                    var model = TruckLib.ScsMap.Model.Add(map, new Vector3(cx, gy, cz), chosen.Token, chosen.Variant, chosen.Look);
                    model.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                    model.ViewDistance = b.HeightM >= 14f ? (ushort)1000 : (ushort)500;
                    buildingCenters2D.Add(center2D);
                    tileBuildings++;
                    buildingCount++;
                }
            }

            // Gap-free full-sector 3D sculpted landscape scaled by perfTier (8/12/16)
            if (tile.Elevation is not null)
            {
                patchCount += BuildTerrainPatches(
                    map, tile.Elevation, tile.Landcover, offX, offZ, patchGridN,
                    roadSegments2D, buildingCenters2D,
                    grassMat, meadowMat, farmlandMat, rockMat, urbanMat, forestVeg);
            }

            // Real water polygons AND linear rivers (water strips + blue GPS MapArea)
            if (tile.Water is not null)
            {
                BuildWaterFeatures(map, tile.Water, tile.Elevation, offX, offZ, waterMat);
            }

            // Render rails as thin visual MapArea corridors so railways remain visible on GPS/map
            if (tile.Rails is not null)
            {
                BuildRailMapOverlays(map, tile.Rails, offX, offZ);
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
                    discoveredCities.Add((tok, ea.Name, (float)ea.X + offX, cy, (float)ea.Y + offZ, prio, tile, offX, offZ));
                }
            }

            if (tile.Buildings.Count >= 4)
            {
                CutPlane.Add(map, [new Vector3(2000f + offX, 0f, 2000f + offZ), new Vector3(2000f + offX, 0f, 2100f + offZ)], false);
                cutPlaneCount++;
            }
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
            var fallbackTok = MakeCityToken(modName, 1, usedCityTokens);
            citiesToPlace.Add((fallbackTok, modName, avgX, avgY, avgZ, 0, fallbackTile, ftx * 4000f, -fty * 4000f));
        }

        var firstCity = citiesToPlace[0];
        var startY = SampleElevAtWorld(firstCity.Tile, firstCity.X, firstCity.Z, firstCity.OffX, firstCity.OffZ, firstCity.Y);
        map.StartPosition = new Vector3(firstCity.X, startY + 120f, firstCity.Z);

        foreach (var city in citiesToPlace)
        {
            var cy = SampleElevAtWorld(city.Tile, city.X, city.Z, city.OffX, city.OffZ, city.Y);
            CityArea.Add(map, new Vector3(city.X, cy, city.Z), city.Token, 350f, 350f);
        }

        // Playable Starter Hub (Crossroad + Garage + Service + Company Depots)
        PlaceStarterHub(map, assets, firstCity.Token, firstCity.X, firstCity.Z, firstCity.Tile, firstCity.OffX, firstCity.OffZ, primaryLook, gameDir, target);
        var companyToken = assets.IsAts ? "walbert" : "tradeaux";
        var companyCities = PlaceCompanyDepots(map, assets, citiesToPlace, companyToken, gameDir, target);

        // ONLY place Ferry Ports when actual water exists near the cities
        var ferryPorts = PlaceFerryPortsIfCoastal(map, assets, citiesToPlace, gameDir, target);

        var mapDir = Path.Combine(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, modName);

        // Complete standalone def/map_data.sii for world map & GPS
        Directory.CreateDirectory(Path.Combine(stagingDir, "def"));
        File.WriteAllText(
            Path.Combine(stagingDir, "def", "map_data.sii"),
            "SiiNunit\n{\nmap_data : .map.data\n{\n\tcamera_limits_min: (-500000.0, -500000.0)\n\tcamera_limits_max: (500000.0, 500000.0)\n\tcamera_limits_max_dist: 50000.0\n\tui_map_center: (0.0, 0.0)\n\tui_map_size: (100000.0, 100000.0)\n\tui_map_camera_min: (-50000.0, -50000.0)\n\tui_map_camera_max: (50000.0, 50000.0)\n\tmap_item_color[]: 0xFF444444\n\tzoom_uplift[]: 50.0\n\tzoom_uplift[]: 220.0\n\tzoom_uplift[]: 900.0\n\tzoom_uplift[]: 4000.0\n}\n}\n",
            Encoding.UTF8);

        for (var idx = 0; idx < companyCities.Count; idx++)
        {
            var cityTok = companyCities[idx];
            var compEditorDir = Path.Combine(stagingDir, "def", "company", companyToken, "editor");
            Directory.CreateDirectory(compEditorDir);
            // Guaranteed unique unit name (.wf_c{idx}) across all cities
            File.WriteAllText(
                Path.Combine(compEditorDir, $"{cityTok}.sii"),
                $"SiiNunit\n{{\ncompany_def : .wf_c{idx}\n{{\n\tcity: {cityTok}\n\tprefab: {assets.PrefabCompany?.Token ?? "31"}\n}}\n}}\n",
                Encoding.UTF8);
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
                    Encoding.UTF8);
                File.WriteAllText(
                    Path.Combine(defFerryDir, $"{fp.Token}.sui"),
                    $"ferry_data: ferry.{fp.Token}\n{{\n\tferry_name: \"{safeFerryName}\"\n\tferry_name_localized: \"{safeFerryName}\"\n}}\n",
                    Encoding.UTF8);
            }
            var (pa, pb) = (ferryPorts[0], ferryPorts[1]);
            File.WriteAllText(
                Path.Combine(defConnDir, $"{pa.Token}_{pb.Token}.sii"),
                $"SiiNunit\n{{\nferry_connection : ferry.conn.{pa.Token}.{pb.Token}\n{{\n\tprice: 250\n\ttime: 120\n\tdistance: 40\n}}\n}}\n",
                Encoding.UTF8);
            File.WriteAllText(
                Path.Combine(defConnDir, $"{pb.Token}_{pa.Token}.sii"),
                $"SiiNunit\n{{\nferry_connection : ferry.conn.{pb.Token}.{pa.Token}\n{{\n\tprice: 250\n\ttime: 120\n\tdistance: 40\n}}\n}}\n",
                Encoding.UTF8);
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
                Encoding.UTF8);
            File.WriteAllText(
                Path.Combine(defCityDir, $"{city.Token}.sui"),
                $"city_data: city.{city.Token}\n{{\n\tcity_name: \"{safeName}\"\n\tcity_name_localized: \"{safeName}\"\n\tcountry: {cityRegion}\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n}}\n",
                Encoding.UTF8);
        }

        File.WriteAllText(
            Path.Combine(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"{ExporterVersion}\"\n\tdisplay_name: \"WorldForge ({target.ToUpperInvariant()}): {SanitizeSiiString(modName)}\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Encoding.UTF8);

        File.WriteAllText(
            Path.Combine(stagingDir, "description.txt"),
            $"Target Game: {target.ToUpperInvariant()}\nGenerated by WorldForge v{ExporterVersion} (DLC mode: {dlcMode}, Perf tier: {perfTier}).\nIncludes sculpted terrain, prefabs, starter garage/service, and real-world roads.\n",
            Encoding.UTF8);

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
        File.WriteAllText(Path.Combine(stagingDir, "ATTRIBUTION.txt"), attr.ToString(), Encoding.UTF8);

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
            sha256 = sha256Hex,
            generated_at_utc = DateTime.UtcNow.ToString("O"),
        }, new JsonSerializerOptions { WriteIndented = true });
        File.WriteAllText(metaPath, metaJson, Encoding.UTF8);

        return new ExportResult(scsPath, stagingDir, roadCount, buildingCount, cutPlaneCount, target, sha256Hex, metaPath, patchCount, ferryPorts.Count);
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
            if (Vector2.DistanceSquared(j.Center, pt2D) > (snapRadius + 40f) * (snapRadius + 40f))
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

    private static int BuildTerrainPatches(
        Map map,
        ElevationGridDto elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        int gridN,
        List<(Vector2 A, Vector2 B)> roadSegments2D,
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
                        if (IsNearAnyRoad(new Vector2(offX + lx, offZ + lz), roadSegments2D, 28f))
                        {
                            y -= 1.5f;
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

    private static void BuildWaterFeatures(
        Map map,
        List<WaterDto> waterList,
        ElevationGridDto? elev,
        float offX,
        float offZ,
        string? waterMat)
    {
        var placed = 0;
        foreach (var w in waterList)
        {
            if (placed >= 40) break;
            if (w.IsPolygon && w.PointsXy.Count >= 3)
            {
                var minX = (float)w.PointsXy.Min(p => p[0]);
                var maxX = (float)w.PointsXy.Max(p => p[0]);
                var minZ = (float)w.PointsXy.Min(p => p[1]);
                var maxZ = (float)w.PointsXy.Max(p => p[1]);
                var width = maxX - minX;
                var height = maxZ - minZ;
                if (width * height < 400f) continue;

                var cx = offX + (minX + maxX) * 0.5f;
                var cz = offZ + (minZ + maxZ) * 0.5f;
                var wy = (elev?.Sample((minX + maxX) * 0.5f, (minZ + maxZ) * 0.5f, 4000f) ?? 0f) - 0.3f;

                if (!string.IsNullOrWhiteSpace(waterMat))
                {
                    var patch = BezierPatch.Add(map, new Vector3(cx, wy, cz), Math.Clamp(width, 20f, 800f), Math.Clamp(height, 20f, 800f));
                    if (patch.QuadData.BrushMaterials.Count > 0)
                    {
                        patch.QuadData.BrushMaterials[0] = new Material(waterMat);
                    }
                }

                var areaPts = w.PointsXy
                    .Where((_, idx) => idx % Math.Max(1, w.PointsXy.Count / 8) == 0)
                    .Take(8)
                    .Select(p => new Vector3((float)p[0] + offX, wy, (float)p[1] + offZ))
                    .ToList();
                if (areaPts.Count >= 3)
                {
                    var ma = MapArea.Add(map, areaPts, MapAreaType.Visual);
                    ma.Color = 0xFFCC7722;
                }
                placed++;
            }
            else if (!w.IsPolygon && w.PointsXy.Count >= 2)
            {
                // Linear river strip rendered as water GPS ribbon + surface patch along mid-segment
                var hw = Math.Clamp(w.WidthM * 0.5f, 4f, 40f);
                for (var i = 0; i < w.PointsXy.Count - 1 && placed < 40; i++)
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
                    placed++;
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

    private static void PlaceStarterHub(
        Map map,
        AssetCatalogInfo assets,
        string cityToken,
        float cx,
        float cz,
        TileVectorsDto tile,
        float offX,
        float offZ,
        string roadLook,
        string? gameDir,
        string gameTarget)
    {
        if (assets.PrefabCross4 is null || assets.PrefabGarage is null || assets.PrefabService is null) return;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabCross4, gameTarget, out var crossPpd, out var crossPmd) || crossPpd is null || crossPmd is null) return;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabGarage, gameTarget, out var garPpd, out var garPmd) || garPpd is null || garPmd is null) return;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabService, gameTarget, out var srvPpd, out var srvPmd) || srvPpd is null || srvPmd is null) return;

        var centerY = SampleElevAtWorld(tile, cx, cz, offX, offZ, 0f);
        var center = new Vector3(cx, centerY, cz);
        var cross = Prefab.Add(map, center, assets.PrefabCross4.Token, crossPpd, crossPmd, null);

        var garX = cx + 95f;
        var garZ = cz;
        var garY = SampleElevAtWorld(tile, garX, garZ, offX, offZ, centerY);
        var garPos = new Vector3(garX, garY, garZ);
        if (!IsWaterCell(tile.Landcover, garX - offX, garZ - offZ))
        {
            var garPrefab = Prefab.Add(map, garPos, assets.PrefabGarage.Token, garPpd, garPmd, null);
            var garage = Garage.Add(map, garPrefab, garPos);
            garage.CityName = cityToken;
            garage.IsBuyPoint = true;
            if (cross.Nodes.Count > 1 && garPrefab.Nodes.Count > 0)
            {
                var conn = cross.AppendRoad(1, garPrefab.Nodes[0].Position, roadLook, 10f, 10f);
                try { garPrefab.Attach(0, conn.ForwardNode); } catch { /* orientation mismatch */ }
            }
        }

        var srvX = cx - 95f;
        var srvZ = cz;
        var srvY = SampleElevAtWorld(tile, srvX, srvZ, offX, offZ, centerY);
        var srvPos = new Vector3(srvX, srvY, srvZ);
        if (!IsWaterCell(tile.Landcover, srvX - offX, srvZ - offZ))
        {
            var srvPrefab = Prefab.Add(map, srvPos, assets.PrefabService.Token, srvPpd, srvPmd, null);
            _ = Service.Add(map, srvPrefab, srvPos);
            if (cross.Nodes.Count > 0 && srvPrefab.Nodes.Count > 0)
            {
                var conn = cross.AppendRoad(0, srvPrefab.Nodes[0].Position, roadLook, 10f, 10f);
                try { srvPrefab.Attach(0, conn.ForwardNode); } catch { /* orientation mismatch */ }
            }
        }
    }

    private static List<PlacedJunction> PlaceJunctionPrefabs(
        Map map,
        AssetCatalogInfo assets,
        List<JunctionDto> junctions,
        ElevationGridDto? elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        string? gameDir,
        string gameTarget)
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
            if (asset is null) continue;
            if (!AssetCatalog.TryLoadPrefabFiles(gameDir, asset, gameTarget, out var ppd, out var pmd) || ppd is null || pmd is null) continue;

            var jy = elev?.Sample(lx, lz, 4000f) ?? (float)j.Y;
            var yaw = j.EdgeAnglesRad.Count > 0 ? (float)j.EdgeAnglesRad[0] : 0f;
            var prefab = Prefab.Add(map, new Vector3(pt2D.X, jy, pt2D.Y), asset.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
            placed.Add(new PlacedJunction(pt2D, prefab));
            count++;
        }
        return placed;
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

    private static List<string> PlaceCompanyDepots(
        Map map,
        AssetCatalogInfo assets,
        List<(string Token, string DisplayName, float X, float Y, float Z, int Priority, TileVectorsDto Tile, float OffX, float OffZ)> cities,
        string companyToken,
        string? gameDir,
        string gameTarget)
    {
        var placed = new List<string>();
        if (assets.PrefabCompany is null) return placed;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabCompany, gameTarget, out var ppd, out var pmd) || ppd is null || pmd is null)
            return placed;

        foreach (var city in cities.Take(4))
        {
            var dx = city.X + 180f;
            var dz = city.Z + 120f;
            if (IsWaterCell(city.Tile.Landcover, dx - city.OffX, dz - city.OffZ)) continue;
            var dy = SampleElevAtWorld(city.Tile, dx, dz, city.OffX, city.OffZ, city.Y);
            var pos = new Vector3(dx, dy, dz);
            var prefab = Prefab.Add(map, pos, assets.PrefabCompany.Token, ppd, pmd, null);
            var comp = Company.Add(map, prefab, pos);
            comp.CompanyName = companyToken;
            comp.CityName = city.Token;
            placed.Add(city.Token);
        }
        return placed;
    }

    private static List<(string Token, string DisplayName)> PlaceFerryPortsIfCoastal(
        Map map,
        AssetCatalogInfo assets,
        List<(string Token, string DisplayName, float X, float Y, float Z, int Priority, TileVectorsDto Tile, float OffX, float OffZ)> cities,
        string? gameDir,
        string gameTarget)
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
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabPort, gameTarget, out var ppd, out var pmd) || ppd is null || pmd is null)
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
        ports.Add((tok0, $"{first.DisplayName} Port"));

        var prefab1 = Prefab.Add(map, p1Pos, assets.PrefabPort.Token, ppd, pmd, null);
        var ferry1 = Ferry.Add(map, p1Pos, new Token(tok1));
        ferry1.Prefab = prefab1;
        prefab1.Ferry = ferry1;
        prefab1.IsFerryEntrance = true;
        ports.Add((tok1, $"{last.DisplayName} Port"));

        return ports;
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

    /// <summary>
    /// Tightened European country resolver ordered from enclaves/microstates to larger neighbors
    /// so Switzerland does NOT swallow Liechtenstein, Milan, or Vorarlberg, while preserving
    /// Chiasso (Ticino) and Buchs SG inside Switzerland.
    /// </summary>
    public static string ResolveEts2Country(double lat, double lon)
    {
        // Liechtenstein sits east of the Rhine (excluding Buchs SG at 47.17, 9.48)
        if (lat is >= 47.048 and <= 47.271 && lon is >= 9.475 and <= 9.636
            && !(lat >= 47.14 && lon < 9.495))
            return "liechtenstein";
        if (lat is >= 49.44 and <= 50.19 && lon is >= 5.73 and <= 6.54) return "luxembourg";
        if (lat is >= 47.27 and <= 47.65 && lon is >= 9.53 and <= 10.20) return "austria"; // Vorarlberg
        if (lat is >= 49.50 and <= 51.51 && lon is >= 2.54 and <= 6.41) return "belgium";
        if (lat is >= 50.75 and <= 53.56 && lon is >= 3.35 and <= 7.23) return "netherlands";
        if (lat is >= 45.82 and <= 47.81 && lon is >= 5.95 and <= 10.50)
        {
            // Exclude Lombardy/Milan while keeping Chiasso (45.83, 9.03) in Switzerland
            if (lat < 45.825 || (lat < 45.95 && lon > 9.10)) return "italy";
            // Exclude western Vorarlberg north-east of Rhine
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

    /// <summary>
    /// Coarse US state resolver for ATS with diagonal California/Nevada/Arizona border,
    /// Oregon/Washington Columbia line, and Oklahoma/Texas Red River separation.
    /// </summary>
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
        // Oklahoma before Texas so OKC (35.47, -97.52) is never swallowed by Texas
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
        var isMajor = isHighway || roadClass is "primary" or "primary_link" or "secondary" or "secondary_link";
        var terrainSize = isMajor ? 40 : 10;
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

        if (!string.IsNullOrWhiteSpace(forestVeg) && isMajor && segIdx % 3 == 0)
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

    private static bool IsNearAnyRoad(Vector2 pt, List<(Vector2 A, Vector2 B)> segments, float minDist)
    {
        var minDistSq = minDist * minDist;
        foreach (var (a, b) in segments)
        {
            var ab = b - a;
            var lenSq = ab.LengthSquared();
            if (lenSq < 1e-4f) continue;
            var t = Math.Clamp(Vector2.Dot(pt - a, ab) / lenSq, 0f, 1f);
            var proj = a + ab * t;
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

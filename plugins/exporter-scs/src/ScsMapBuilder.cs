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
    string MetadataPath = "");

public static class ScsMapBuilder
{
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

        var motorwayLook = assets.RoadMotorway ?? "un22_2m";
        var primaryLook = assets.RoadPrimary ?? "un11_2m";
        var urbanLook = assets.RoadUrban ?? primaryLook;
        var grassMat = assets.TerrainGrass ?? "share_5";
        var meadowMat = assets.TerrainMeadow ?? grassMat;
        var farmlandMat = assets.TerrainFarmland ?? grassMat;
        var rockMat = assets.TerrainRock ?? grassMat;
        var urbanMat = assets.TerrainUrban ?? grassMat;
        var waterMat = assets.TerrainWater ?? "wtr_tran_15";
        var forestVeg = assets.VegetationForest;
        var guardrailTok = assets.RailingGuardrail;
        var bridgeRailTok = assets.RailingBridge;
        var bridgeLook = assets.RoadBridge ?? primaryLook;
        var resolvedCountry = ResolveEts2Country(ir.Manifest.OriginLat, ir.Manifest.OriginLon);
        var ets2Country = assets.IsAts
            ? "california"
            : (resolvedCountry == "unknown" ? "germany" : resolvedCountry);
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

        var roadCount = 0;
        var buildingCount = 0;
        var cutPlaneCount = 0;

        var sumX = 0.0;
        var sumY = 0.0;
        var sumZ = 0.0;
        var ptTotal = 0;

        var usedCityTokens = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var discoveredCities = new List<(string Token, string DisplayName, float X, float Y, float Z, int Priority)>();
        TileVectorsDto? firstTileWithElev = null;

        foreach (var tile in ir.Tiles)
        {
            firstTileWithElev ??= tile;
            var (tx, ty) = ParseTileOffset(tile.TileId);
            var offX = tx * 4000f;
            var offZ = -ty * 4000f;

            // Place junction prefabs first so road splines clear their 20m footprint
            var junctionCenters = tile.Junctions is not null
                ? PlaceJunctionPrefabs(map, assets, tile.Junctions, tile.Elevation, offX, offZ, gameDir, target)
                : new List<Vector2>();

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
                    var mid = new Vector2((pts[i].X + pts[i + 1].X) * 0.5f, (pts[i].Z + pts[i + 1].Z) * 0.5f);
                    if (junctionCenters.Any(jc => Vector2.DistanceSquared(jc, mid) < 20f * 20f))
                    {
                        seg = null;
                        continue;
                    }
                    if (seg is null)
                    {
                        seg = Road.Add(map, pts[i], pts[i + 1], roadLook);
                    }
                    else
                    {
                        seg = seg.Append(pts[i + 1]);
                    }
                    ConfigureRoadSegment(seg, road.Class, road.ZLayer > 0, grassMat, forestVeg, guardrailTok, bridgeRailTok, tileRoadSegs);
                    if (!assets.IsAts && assets.CountryIds is not null && assets.CountryIds.Count > 0)
                    {
                        var (lat0, lon0) = ApproxLatLon(ir.Manifest.OriginLat, ir.Manifest.OriginLon, pts[i].X * scaleDiv, -pts[i].Z * scaleDiv);
                        var (lat1, lon1) = ApproxLatLon(ir.Manifest.OriginLat, ir.Manifest.OriginLon, pts[i + 1].X * scaleDiv, -pts[i + 1].Z * scaleDiv);
                        var c0 = ResolveEts2Country(lat0, lon0);
                        var c1 = ResolveEts2Country(lat1, lon1);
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

                    var yaw = ComputeLongestEdgeYaw(b.FootprintXy);
                    var chosen = PickBuildingModel(assets.Buildings, b);
                    var model = TruckLib.ScsMap.Model.Add(map, new Vector3(cx, b.GroundY, cz), chosen.Token, chosen.Variant, chosen.Look);
                    model.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                    model.ViewDistance = b.HeightM >= 14f ? (ushort)1000 : (ushort)500;
                    buildingCenters2D.Add(center2D);
                    tileBuildings++;
                    buildingCount++;
                }
            }

            // Gap-free full-sector 3D sculpted landscape (8x8 BezierPatch grid per 4km tile)
            if (tile.Elevation is not null)
            {
                BuildTerrainPatches(
                    map, tile.Elevation, tile.Landcover, offX, offZ,
                    roadSegments2D, buildingCenters2D,
                    grassMat, meadowMat, farmlandMat, rockMat, urbanMat, forestVeg);
            }

            // Real water polygons (BezierPatch water surface + blue GPS MapArea)
            if (tile.Water is not null)
            {
                BuildWaterFeatures(map, tile.Water, tile.Elevation, offX, offZ, waterMat);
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
                    discoveredCities.Add((tok, ea.Name, (float)ea.X + offX, cy, (float)ea.Y + offZ, prio));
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
            var fallbackTok = MakeCityToken(modName, 1, usedCityTokens);
            citiesToPlace.Add((fallbackTok, modName, avgX, avgY, avgZ, 0));
        }

        var firstCity = citiesToPlace[0];
        map.StartPosition = new Vector3(firstCity.X, firstCity.Y + 120f, firstCity.Z);

        foreach (var city in citiesToPlace)
        {
            CityArea.Add(map, new Vector3(city.X, city.Y, city.Z), city.Token, 350f, 350f);
        }

        // Playable Starter Hub (Crossroad + Garage + Service + Company Depots + Ferry Ports)
        PlaceStarterHub(map, assets, firstCity.Token, new Vector3(firstCity.X, firstCity.Y, firstCity.Z), primaryLook, gameDir, target);
        var companyToken = assets.IsAts ? "walbert" : "tradeaux";
        var companyCities = PlaceCompanyDepots(map, assets, citiesToPlace, companyToken, gameDir, target);
        var ferryPorts = PlaceFerryPorts(map, assets, citiesToPlace, new Vector3(avgX, avgY, avgZ), gameDir, target);

        var mapDir = Path.Combine(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, modName);

        // Mandatory standalone def/map_data.sii for world map & GPS
        Directory.CreateDirectory(Path.Combine(stagingDir, "def"));
        File.WriteAllText(
            Path.Combine(stagingDir, "def", "map_data.sii"),
            "SiiNunit\n{\nmap_data : .map.data\n{\n\tcamera_limits_min: (-500000.0, -500000.0)\n\tcamera_limits_max: (500000.0, 500000.0)\n\tui_map_center: (0.0, 0.0)\n\tui_map_size: (100000.0, 100000.0)\n\tui_map_camera_min: (-50000.0, -50000.0)\n\tui_map_camera_max: (50000.0, 50000.0)\n}\n}\n",
            Encoding.UTF8);

        foreach (var cityTok in companyCities)
        {
            var compEditorDir = Path.Combine(stagingDir, "def", "company", companyToken, "editor");
            Directory.CreateDirectory(compEditorDir);
            File.WriteAllText(
                Path.Combine(compEditorDir, $"{cityTok}.sii"),
                $"SiiNunit\n{{\ncompany_def : .{(cityTok.Length > 8 ? cityTok[..8] : cityTok)}\n{{\n\tcity: {cityTok}\n\tprefab: {assets.PrefabCompany?.Token ?? "31"}\n}}\n}}\n",
                Encoding.UTF8);
        }

        if (ferryPorts.Count == 2)
        {
            var defFerryDir = Path.Combine(stagingDir, "def", "ferry");
            var defConnDir = Path.Combine(defFerryDir, "connection");
            Directory.CreateDirectory(defConnDir);
            foreach (var fp in ferryPorts)
            {
                File.WriteAllText(
                    Path.Combine(stagingDir, "def", $"ferry.{fp.Token}.sii"),
                    $"SiiNunit\n{{\n@include \"ferry/{fp.Token}.sui\"\n}}\n",
                    Encoding.UTF8);
                File.WriteAllText(
                    Path.Combine(defFerryDir, $"{fp.Token}.sui"),
                    $"ferry_data: ferry.{fp.Token}\n{{\n\tferry_name: \"{fp.DisplayName}\"\n\tferry_name_localized: \"{fp.DisplayName}\"\n}}\n",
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
            File.WriteAllText(
                Path.Combine(stagingDir, "def", $"city.{city.Token}.sii"),
                $"SiiNunit\n{{\n@include \"city/{city.Token}.sui\"\n}}\n",
                Encoding.UTF8);
            File.WriteAllText(
                Path.Combine(defCityDir, $"{city.Token}.sui"),
                $"city_data: city.{city.Token}\n{{\n\tcity_name: \"{safeName}\"\n\tcity_name_localized: \"{safeName}\"\n\tcountry: {ets2Country}\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n}}\n",
                Encoding.UTF8);
        }

        File.WriteAllText(
            Path.Combine(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"0.3.1\"\n\tdisplay_name: \"WorldForge ({target.ToUpperInvariant()}): {modName}\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Encoding.UTF8);

        File.WriteAllText(
            Path.Combine(stagingDir, "description.txt"),
            $"Target Game: {target.ToUpperInvariant()}\nGenerated by WorldForge v0.3.1 (DLC mode: {dlcMode}, Perf tier: {perfTier}).\nIncludes sculpted terrain, prefabs, starter garage/service, and real-world roads.\n",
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
        var tmpScsPath = Path.Combine(outDir, $"{modName}_{target}.scs.tmp");
        if (File.Exists(tmpScsPath))
        {
            File.Delete(tmpScsPath);
        }
        using (var zipStream = new FileStream(tmpScsPath, FileMode.Create))
        using (var archive = new ZipArchive(zipStream, ZipArchiveMode.Create))
        {
            foreach (var filePath in Directory.GetFiles(stagingDir, "*", SearchOption.AllDirectories))
            {
                var relPath = Path.GetRelativePath(stagingDir, filePath).Replace('\\', '/');
                archive.CreateEntryFromFile(filePath, relPath, CompressionLevel.NoCompression);
            }
        }
        if (File.Exists(scsPath))
        {
            File.Delete(scsPath);
        }
        File.Move(tmpScsPath, scsPath);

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
            exporter_version = "0.3.1",
            dlc_mode = dlcMode,
            perf_tier = perfTier,
            road_count = roadCount,
            building_count = buildingCount,
            sha256 = sha256Hex,
            generated_at_utc = DateTime.UtcNow.ToString("O"),
        }, new JsonSerializerOptions { WriteIndented = true });
        File.WriteAllText(metaPath, metaJson, Encoding.UTF8);

        return new ExportResult(scsPath, stagingDir, roadCount, buildingCount, cutPlaneCount, target, sha256Hex, metaPath);
    }

    private static void BuildTerrainPatches(
        Map map,
        ElevationGridDto elev,
        LandcoverGridDto? landcover,
        float offX,
        float offZ,
        List<(Vector2 A, Vector2 B)> roadSegments2D,
        List<Vector2> buildingCenters2D,
        string grassMat,
        string meadowMat,
        string farmlandMat,
        string rockMat,
        string urbanMat,
        string? forestVeg)
    {
        const int gridN = 8;
        const float patchSize = 4000f / gridN; // 500m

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
                var hasBuildings = buildingCenters2D.Any(b =>
                    b.X >= offX + localMinX && b.X <= offX + localMinX + patchSize &&
                    b.Y >= offZ + localMinZ && b.Y <= offZ + localMinZ + patchSize);

                var slopeSpan = maxY - minY;
                var lcCode = landcover?.Sample(localMinX + patchSize * 0.5f, localMinZ + patchSize * 0.5f, 4000f) ?? 1;
                var biomeMat = slopeSpan > 45f || lcCode == 6 ? rockMat
                    : hasBuildings || lcCode == 4 ? urbanMat
                    : lcCode == 3 || (slopeSpan < 8f && minY < 40f) ? farmlandMat
                    : ((gx + gz) % 2 == 0 ? grassMat : meadowMat);

                if (patch.QuadData.BrushMaterials.Count > 0)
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
    }

    private static void BuildWaterFeatures(
        Map map,
        List<WaterDto> waterList,
        ElevationGridDto? elev,
        float offX,
        float offZ,
        string waterMat)
    {
        var placed = 0;
        foreach (var w in waterList)
        {
            if (placed >= 30) break;
            if (!w.IsPolygon || w.PointsXy.Count < 3) continue;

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

            var patch = BezierPatch.Add(map, new Vector3(cx, wy, cz), Math.Clamp(width, 20f, 800f), Math.Clamp(height, 20f, 800f));
            if (patch.QuadData.BrushMaterials.Count > 0)
            {
                patch.QuadData.BrushMaterials[0] = new Material(waterMat);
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
    }

    private static void PlaceStarterHub(
        Map map,
        AssetCatalogInfo assets,
        string cityToken,
        Vector3 center,
        string roadLook,
        string? gameDir,
        string gameTarget)
    {
        if (assets.PrefabCross4 is null || assets.PrefabGarage is null || assets.PrefabService is null) return;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabCross4, gameTarget, out var crossPpd, out var crossPmd) || crossPpd is null || crossPmd is null) return;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabGarage, gameTarget, out var garPpd, out var garPmd) || garPpd is null || garPmd is null) return;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabService, gameTarget, out var srvPpd, out var srvPmd) || srvPpd is null || srvPmd is null) return;

        var cross = Prefab.Add(map, center, assets.PrefabCross4.Token, crossPpd, crossPmd, null);
        if (cross.Nodes.Count > 0)
        {
            cross.AppendRoad(0, center + new Vector3(0f, 0f, -60f), roadLook, 10f, 10f);
        }

        var garPos = center + new Vector3(95f, 0f, 0f);
        var garPrefab = Prefab.Add(map, garPos, assets.PrefabGarage.Token, garPpd, garPmd, null);
        var garage = Garage.Add(map, garPrefab, garPos);
        garage.CityName = cityToken;
        garage.IsBuyPoint = true;

        var srvPos = center + new Vector3(-95f, 0f, 0f);
        var srvPrefab = Prefab.Add(map, srvPos, assets.PrefabService.Token, srvPpd, srvPmd, null);
        _ = Service.Add(map, srvPrefab, srvPos);
    }

    private static List<Vector2> PlaceJunctionPrefabs(
        Map map,
        AssetCatalogInfo assets,
        List<JunctionDto> junctions,
        ElevationGridDto? elev,
        float offX,
        float offZ,
        string? gameDir,
        string gameTarget)
    {
        var placedPts = new List<Vector2>();
        var count = 0;
        foreach (var j in junctions)
        {
            if (count >= 12) break;
            var pt2D = new Vector2((float)j.X + offX, (float)j.Z + offZ);
            if (placedPts.Any(p => Vector2.DistanceSquared(p, pt2D) < 120f * 120f)) continue;

            var asset = j.Kind switch
            {
                "Roundabout" => assets.PrefabRound4,
                "ThreeWay" => assets.PrefabRound3,
                _ => assets.PrefabCross4,
            };
            if (asset is null) continue;
            if (!AssetCatalog.TryLoadPrefabFiles(gameDir, asset, gameTarget, out var ppd, out var pmd) || ppd is null || pmd is null) continue;

            var jy = elev?.Sample((float)j.X, (float)j.Z, 4000f) ?? (float)j.Y;
            var yaw = j.EdgeAnglesRad.Count > 0 ? (float)j.EdgeAnglesRad[0] : 0f;
            _ = Prefab.Add(map, new Vector3(pt2D.X, jy, pt2D.Y), asset.Token, ppd, pmd, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));
            placedPts.Add(pt2D);
            count++;
        }
        return placedPts;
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
        List<(string Token, string DisplayName, float X, float Y, float Z, int Priority)> cities,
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
            var pos = new Vector3(city.X + 180f, city.Y, city.Z + 120f);
            var prefab = Prefab.Add(map, pos, assets.PrefabCompany.Token, ppd, pmd, null);
            var comp = Company.Add(map, prefab, pos);
            comp.CompanyName = companyToken;
            comp.CityName = city.Token;
            placed.Add(city.Token);
        }
        return placed;
    }

    private static List<(string Token, string DisplayName)> PlaceFerryPorts(
        Map map,
        AssetCatalogInfo assets,
        List<(string Token, string DisplayName, float X, float Y, float Z, int Priority)> cities,
        Vector3 fallbackCenter,
        string? gameDir,
        string gameTarget)
    {
        var ports = new List<(string Token, string DisplayName)>();
        if (assets.PrefabPort is null) return ports;
        if (!AssetCatalog.TryLoadPrefabFiles(gameDir, assets.PrefabPort, gameTarget, out var ppd, out var pmd) || ppd is null || pmd is null)
            return ports;

        var p0Pos = cities.Count > 0 ? new Vector3(cities[0].X - 240f, cities[0].Y, cities[0].Z - 240f) : fallbackCenter + new Vector3(-240f, 0f, -240f);
        var p1Pos = cities.Count > 1 ? new Vector3(cities[^1].X + 240f, cities[^1].Y, cities[^1].Z + 240f) : fallbackCenter + new Vector3(240f, 0f, 240f);

        var tok0 = cities.Count > 0 ? $"p_{cities[0].Token}" : "p_north";
        var tok1 = cities.Count > 1 ? $"p_{cities[^1].Token}" : "p_south";
        if (tok0.Length > 12) tok0 = tok0[..12];
        if (tok1.Length > 12) tok1 = tok1[..12];
        if (tok0 == tok1) tok1 = "p_south";

        _ = Prefab.Add(map, p0Pos, assets.PrefabPort.Token, ppd, pmd, null);
        ports.Add((tok0, cities.Count > 0 ? $"{cities[0].DisplayName} Port" : "North Port"));

        _ = Prefab.Add(map, p1Pos, assets.PrefabPort.Token, ppd, pmd, null);
        ports.Add((tok1, cities.Count > 1 ? $"{cities[^1].DisplayName} Port" : "South Port"));

        return ports;
    }

    private static (double Lat, double Lon) ApproxLatLon(double originLat, double originLon, double eastM, double northM)
    {
        var lat = originLat + northM / 111_320.0;
        var lon = originLon + eastM / (111_320.0 * Math.Max(0.1, Math.Cos(originLat * Math.PI / 180.0)));
        return (lat, lon);
    }

    /// <summary>
    /// Coarse European country resolver ordered from smaller enclaves/countries to larger neighbors
    /// so cities like Brussels or Luxembourg are not swallowed by neighboring bounding boxes.
    /// Returns "unknown" outside covered European bounds.
    /// </summary>
    public static string ResolveEts2Country(double lat, double lon)
    {
        if (lat is >= 49.44 and <= 50.19 && lon is >= 5.73 and <= 6.54) return "luxembourg";
        if (lat is >= 49.50 and <= 51.51 && lon is >= 2.54 and <= 6.41) return "belgium";
        if (lat is >= 50.75 and <= 53.56 && lon is >= 3.35 and <= 7.23) return "netherlands";
        if (lat is >= 45.82 and <= 47.81 && lon is >= 5.95 and <= 10.50) return "switzerland";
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

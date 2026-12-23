using System.IO.Compression;
using System.Numerics;
using System.Text;
using TruckLib;
using TruckLib.ScsMap;

namespace WorldForge.ExporterScs;

public sealed record ExportResult(
    string ScsArchivePath,
    string StagingDir,
    int RoadCount,
    int BuildingCount,
    int CutPlaneCount);

public static class ScsMapBuilder
{
    public static ExportResult Export(
        IrDataset ir,
        string outDir,
        string modName,
        string dlcMode,
        string perfTier)
    {
        var stagingDir = Path.Combine(outDir, $"{modName}_staging");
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

        var assets = AssetCatalog.Inspect(null);
        var motorwayLook = assets.RoadMotorway ?? "un22_2m";
        var primaryLook = assets.RoadPrimary ?? "un11_2m";
        var urbanLook = assets.RoadUrban ?? primaryLook;
        var grassMat = assets.TerrainGrass;
        var forestVeg = assets.VegetationForest;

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

        var discoveredCities = new List<(string Token, string DisplayName, float X, float Y, float Z, int Priority)>();

        foreach (var tile in ir.Tiles)
        {
            var (tx, ty) = ParseTileOffset(tile.TileId);
            var offX = tx * 4000f;
            var offZ = -ty * 4000f;

            var roadSegments2D = new List<(Vector2 A, Vector2 B)>();
            var tileRoadSegs = 0;

            var orderedRoads = tile.Roads
                .OrderBy(r => RoadPriority(r.Class))
                .ToList();

            foreach (var road in orderedRoads)
            {
                if (tileRoadSegs >= roadSegCapPerTile) break;
                if (road.PointsXyz.Count < 2)
                {
                    continue;
                }

                var roadLook = road.Class switch
                {
                    "motorway" or "motorway_link" or "trunk" or "trunk_link" => motorwayLook,
                    "primary" or "primary_link" or "secondary" or "secondary_link" => primaryLook,
                    _ => urbanLook,
                };

                var pts = SubdividePolyline(road.PointsXyz, offX, offZ, 250f, 3.0f);
                if (pts.Count < 2)
                {
                    continue;
                }
                if (PolylineLength(pts) < 20f)
                {
                    continue;
                }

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

                var seg = Road.Add(map, pts[0], pts[1], roadLook);
                ConfigureRoadSegment(seg, road.Class, grassMat, forestVeg, tileRoadSegs);
                roadCount++;
                tileRoadSegs++;

                for (var i = 2; i < pts.Count; i++)
                {
                    if (tileRoadSegs >= roadSegCapPerTile) break;
                    seg = seg.Append(pts[i]);
                    ConfigureRoadSegment(seg, road.Class, grassMat, forestVeg, tileRoadSegs);
                    roadCount++;
                    tileRoadSegs++;
                }
            }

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

                    if (IsNearAnyRoad(center2D, roadSegments2D, 14.0f))
                    {
                        continue;
                    }

                    var yaw = ComputeLongestEdgeYaw(b.FootprintXy);
                    var chosen = PickBuildingModel(assets.Buildings, b);
                    var model = Model.Add(map, new Vector3(cx, b.GroundY, cz), chosen.Token, chosen.Variant, chosen.Look);
                    model.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                    tileBuildings++;
                    buildingCount++;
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
                        _ => 2,
                    };
                    var tok = MakeCityToken(ea.Name);
                    if (!discoveredCities.Any(c => c.Token == tok))
                    {
                        discoveredCities.Add((tok, ea.Name, (float)ea.X + offX, 0f, (float)ea.Y + offZ, prio));
                    }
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
            var fallbackTok = MakeCityToken(modName);
            citiesToPlace.Add((fallbackTok, modName, avgX, avgY, avgZ, 0));
        }

        var firstCity = citiesToPlace[0];
        map.StartPosition = new Vector3(firstCity.X, firstCity.Y + 120f, firstCity.Z);

        foreach (var city in citiesToPlace)
        {
            CityArea.Add(map, new Vector3(city.X, city.Y, city.Z), city.Token, 350f, 350f);
        }

        var mapDir = Path.Combine(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, modName);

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
                $"city_data: city.{city.Token}\n{{\n\tcity_name: \"{safeName}\"\n\tcity_name_localized: \"{safeName}\"\n\tcountry: germany\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n}}\n",
                Encoding.UTF8);
        }

        File.WriteAllText(
            Path.Combine(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"1.0.0\"\n\tdisplay_name: \"WorldForge: {modName}\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Encoding.UTF8);

        File.WriteAllText(
            Path.Combine(stagingDir, "description.txt"),
            $"Generated by WorldForge (DLC mode: {dlcMode}, Perf tier: {perfTier}).\nRun 'eurotrucks2.exe -edit {modName}' -> 'edit_build' -> 'edit_save' before driving.\n",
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
        var scsPath = Path.Combine(outDir, $"{modName}.scs");
        if (File.Exists(scsPath))
        {
            File.Delete(scsPath);
        }
        using (var zipStream = new FileStream(scsPath, FileMode.Create))
        using (var archive = new ZipArchive(zipStream, ZipArchiveMode.Create))
        {
            foreach (var filePath in Directory.GetFiles(stagingDir, "*", SearchOption.AllDirectories))
            {
                var relPath = Path.GetRelativePath(stagingDir, filePath).Replace('\\', '/');
                archive.CreateEntryFromFile(filePath, relPath, CompressionLevel.NoCompression);
            }
        }

        return new ExportResult(scsPath, stagingDir, roadCount, buildingCount, cutPlaneCount);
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

    private static string MakeCityToken(string name)
    {
        var sb = new StringBuilder("wf_");
        foreach (var ch in name.ToLowerInvariant())
        {
            if ((ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9'))
                sb.Append(ch);
            else if (sb.Length > 3 && sb[^1] != '_')
                sb.Append('_');
            if (sb.Length >= 12) break;
        }
        var tok = sb.ToString().TrimEnd('_');
        return tok.Length <= 3 ? "wf_city" : tok;
    }

    private static void ConfigureRoadSegment(Road seg, string roadClass, string? grassMat, string? forestVeg, int segIdx)
    {
        seg.ShowInUiMap = true;
        var isMajor = roadClass is "motorway" or "motorway_link" or "trunk" or "trunk_link"
            or "primary" or "primary_link" or "secondary" or "secondary_link";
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
            if (dist < minSegLen)
            {
                continue;
            }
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
            if (Vector2.DistanceSquared(pt, proj) < minDistSq)
            {
                return true;
            }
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

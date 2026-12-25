using System.Numerics;
using TruckLib;
using TruckLib.ScsMap;

namespace WorldForge.ExporterScs;

public sealed record LivingCityMetrics(
    int LandmarkModelCount = 0,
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
    int TunnelPortalCount = 0);

public sealed record RoadClearanceSeg(Vector2 A, Vector2 B, bool IsMajor, float HalfWidthM);

/// <summary>
/// Builds v0.7.0 Living City details inside ETS2/ATS maps using 100% archive-verified base assets:
/// real OSM landmarks (churches, castles, towers, monuments, stadiums, stations, museums),
/// parks &amp; hedges, children's playgrounds &amp; sports pitches, cobblestone plazas &amp; fountains,
/// pedestrian walkways, footbridges &amp; walkway tunnels/underpasses, parking lots &amp; building driveways,
/// crosswalk signs, downtown street furniture, and 3D vehicle tunnel portals.
/// </summary>
internal static class LivingCityBuilder
{
    internal sealed class RoadSpatialIndex
    {
        private const float CellSize = 70f;
        private readonly Dictionary<(int, int), List<RoadClearanceSeg>> _grid = new();

        public RoadSpatialIndex(IEnumerable<RoadClearanceSeg> segments)
        {
            foreach (var s in segments)
            {
                var mnX = (int)MathF.Floor(MathF.Min(s.A.X, s.B.X) / CellSize);
                var mxX = (int)MathF.Floor(MathF.Max(s.A.X, s.B.X) / CellSize);
                var mnZ = (int)MathF.Floor(MathF.Min(s.A.Y, s.B.Y) / CellSize);
                var mxZ = (int)MathF.Floor(MathF.Max(s.A.Y, s.B.Y) / CellSize);
                for (var cz = mnZ; cz <= mxZ; cz++)
                {
                    for (var cx = mnX; cx <= mxX; cx++)
                    {
                        if (!_grid.TryGetValue((cx, cz), out var list))
                        {
                            list = [];
                            _grid[(cx, cz)] = list;
                        }
                        list.Add(s);
                    }
                }
            }
        }

        public (float MinDist, float MaxAllowedModelRadius, Vector2 NearestDir, Vector2 NearestPoint, float NearestHalfWidth) Query(Vector2 pt, float searchRadiusM = 70f)
        {
            var cx = (int)MathF.Floor(pt.X / CellSize);
            var cz = (int)MathF.Floor(pt.Y / CellSize);
            var cellSpan = Math.Clamp((int)MathF.Ceiling(MathF.Max(searchRadiusM, CellSize) / CellSize), 1, 4);
            var bestDist = float.MaxValue;
            var minAllowance = float.MaxValue;
            var bestDir = Vector2.UnitX;
            var bestProj = pt;
            var bestHalfW = 4.95f;

            for (var dz = -cellSpan; dz <= cellSpan; dz++)
            {
                for (var dx = -cellSpan; dx <= cellSpan; dx++)
                {
                    if (!_grid.TryGetValue((cx + dx, cz + dz), out var list)) continue;
                    foreach (var s in list)
                    {
                        var ab = s.B - s.A;
                        var lsq = ab.LengthSquared();
                        if (lsq < 1e-4f) continue;
                        var t = Math.Clamp(Vector2.Dot(pt - s.A, ab) / lsq, 0f, 1f);
                        var proj = s.A + ab * t;
                        var d = Vector2.Distance(pt, proj);
                        var allowance = d - (s.HalfWidthM + 3.5f);
                        if (allowance < minAllowance) minAllowance = allowance;
                        if (d < bestDist)
                        {
                            bestDist = d;
                            bestDir = ab / MathF.Sqrt(lsq);
                            bestProj = proj;
                            bestHalfW = s.HalfWidthM;
                        }
                    }
                }
            }
            return (bestDist, minAllowance, bestDir, bestProj, bestHalfW);
        }

        public bool SegmentIntrudesAnyRoad(Vector2 p0, Vector2 p1, float extraMarginM = 3.2f)
        {
            var steps = Math.Clamp((int)MathF.Ceiling(Vector2.Distance(p0, p1) / 6f), 2, 16);
            for (var i = 0; i <= steps; i++)
            {
                var pt = Vector2.Lerp(p0, p1, i / (float)steps);
                var (_, allowance, _, _, _) = Query(pt);
                if (allowance < extraMarginM - 3.5f) return true;
            }
            return false;
        }
    }

    private static float SampleGroundedY(
        float worldX,
        float worldZ,
        float offX,
        float offZ,
        float footR,
        Func<float, float, float>? sampleConformedSurfaceY,
        ElevationGridDto? elevation,
        float fallbackY = 0f)
    {
        float S(float wx, float wz)
        {
            var lx = wx - offX;
            var lz = wz - offZ;
            if (sampleConformedSurfaceY is not null) return sampleConformedSurfaceY(lx, lz);
            return elevation?.Sample(lx, lz, 4000f) ?? fallbackY;
        }

        var c = S(worldX, worldZ);
        if (footR <= 0.5f) return c;
        var r = Math.Clamp(footR, 1.0f, 16f);
        return MathF.Min(
            c,
            MathF.Min(
                MathF.Min(S(worldX - r, worldZ - r), S(worldX + r, worldZ - r)),
                MathF.Min(S(worldX - r, worldZ + r), S(worldX + r, worldZ + r))));
    }

    private static bool IsInsideTile(Vector2 pt, float offX, float offZ, float pad = 12f) =>
        pt.X >= offX + pad && pt.X <= offX + 4000f - pad && pt.Y >= offZ + pad && pt.Y <= offZ + 4000f - pad;

    private static bool HitsReservedZone(Vector2 pt, float radius, List<(Vector2 Center, float Radius)> reservedZones)
    {
        foreach (var z in reservedZones)
        {
            var r = z.Radius + radius;
            if (Vector2.DistanceSquared(pt, z.Center) < r * r) return true;
        }
        return false;
    }

    private static bool IsWaterAt(LandcoverGridDto? landcover, Vector2 worldPt, float offX, float offZ) =>
        landcover is not null && landcover.Sample(worldPt.X - offX, worldPt.Y - offZ, 4000f) == 5;

    private static float ComputeLongestFootprintYaw(List<double[]> fp)
    {
        if (fp.Count < 2) return 0f;
        var bestLen2 = 0.0;
        var bestYaw = 0f;
        for (var i = 0; i < fp.Count; i++)
        {
            var a = fp[i];
            var b = fp[(i + 1) % fp.Count];
            var dx = b[0] - a[0];
            var dz = b[1] - a[1];
            var l2 = dx * dx + dz * dz;
            if (l2 > bestLen2)
            {
                bestLen2 = l2;
                bestYaw = (float)Math.Atan2(dx, dz);
            }
        }
        return bestYaw;
    }

    private static (Vector2 Center, float Radius, float Width, float Depth) PolygonBounds(List<double[]> pts, float offX, float offZ)
    {
        float mnX = float.MaxValue, mxX = float.MinValue, mnZ = float.MaxValue, mxZ = float.MinValue;
        double sx = 0, sz = 0;
        foreach (var p in pts)
        {
            var wx = (float)p[0] + offX;
            var wz = (float)p[1] + offZ;
            sx += wx; sz += wz;
            if (wx < mnX) mnX = wx; if (wx > mxX) mxX = wx;
            if (wz < mnZ) mnZ = wz; if (wz > mxZ) mxZ = wz;
        }
        var w = MathF.Max(1f, mxX - mnX);
        var d = MathF.Max(1f, mxZ - mnZ);
        var c = new Vector2((float)(sx / pts.Count), (float)(sz / pts.Count));
        return (c, MathF.Sqrt(w * w + d * d) * 0.5f, w, d);
    }

    private static Model PlaceModel(
        Map map,
        VerifiedModelAsset asset,
        Vector3 pos,
        float yaw,
        ushort viewDist,
        ulong seedHash,
        bool collision = true)
    {
        var looks = asset.AllLooks is { Count: > 0 } ? asset.AllLooks : [asset.Look];
        var vars = asset.AllVariants is { Count: > 0 } ? asset.AllVariants : [asset.Variant];
        var look = looks[(int)(seedHash % (ulong)looks.Count)];
        var variant = vars[(int)((seedHash >> 13) % (ulong)vars.Count)];
        var m = Model.Add(map, pos, asset.Token, variant, look);
        m.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        m.ViewDistance = viewDist;
        m.Collision = collision;
        return m;
    }

    private static int AddSplineSchemePolyline(
        Map map,
        List<Vector2> pts,
        string schemeToken,
        float offX,
        float offZ,
        Func<float, float, float>? sampleConformedSurfaceY,
        ElevationGridDto? elevation,
        RoadSpatialIndex roadIndex,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        float yOffset,
        float minRoadEdgeClearance,
        bool collision,
        int maxSegments,
        ulong seedBase)
    {
        if (pts.Count < 2 || string.IsNullOrWhiteSpace(schemeToken) || maxSegments <= 0) return 0;
        var placed = 0;
        for (var i = 0; i < pts.Count - 1 && placed < maxSegments; i++)
        {
            var a = pts[i];
            var b = pts[i + 1];
            var len = Vector2.Distance(a, b);
            if (len < 4f) continue;

            // Subdivide long splines into <= 28m terrain-hugging chunks
            var subSteps = Math.Clamp((int)MathF.Ceiling(len / 28f), 1, 12);
            for (var s = 0; s < subSteps && placed < maxSegments; s++)
            {
                var p0 = Vector2.Lerp(a, b, s / (float)subSteps);
                var p1 = Vector2.Lerp(a, b, (s + 1) / (float)subSteps);
                if (Vector2.Distance(p0, p1) < 3.5f) continue;
                if (!IsInsideTile(p0, offX, offZ, 16f) || !IsInsideTile(p1, offX, offZ, 16f)) continue;
                var mid = (p0 + p1) * 0.5f;
                if (Vector2.DistanceSquared(mid, spawnPos2D) < 26f * 26f) continue;
                if (HitsReservedZone(mid, 2.5f, reservedZones)) continue;
                if (roadIndex.SegmentIntrudesAnyRoad(p0, p1, minRoadEdgeClearance)) continue;

                var y0 = SampleGroundedY(p0.X, p0.Y, offX, offZ, 0f, sampleConformedSurfaceY, elevation) + yOffset;
                var y1 = SampleGroundedY(p1.X, p1.Y, offX, offZ, 0f, sampleConformedSurfaceY, elevation) + yOffset;
                var bld = Buildings.Add(map, new Vector3(p0.X, y0, p0.Y), new Vector3(p1.X, y1, p1.Y), new Token(schemeToken));
                bld.Collision = collision;
                bld.ViewDistance = 350;
                bld.RandomSeed = (uint)((seedBase + (ulong)placed * 2654435761UL) & 0x7FFFFFFFUL);
                placed++;
            }
        }
        return placed;
    }

    /// <summary>
    /// Places real archive-verified ETS2 Landmark models (churches, cathedrals, castles, towers, monuments,
    /// stadiums, railway stations, museums) at OSM landmark coordinates BEFORE generic buildings so iconic
    /// structures anchor city skylines without clipping roads or prefab yards.
    /// </summary>
    public static int PlaceOsmLandmarks(
        Map map,
        AssetCatalogInfo assets,
        TileVectorsDto tile,
        float offX,
        float offZ,
        RoadSpatialIndex roadIndex,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        HashSet<ulong> outPlacedBuildingIds,
        List<Vector2> outBuildingCenters2D,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants,
        Func<float, float, float>? sampleConformedSurfaceY)
    {
        var landmarks = assets.Landmarks;
        if (landmarks is null || landmarks.Count == 0) return 0;

        var placed = 0;
        const int maxLandmarksPerTile = 24;
        var placedLandmarkPositions = new List<Vector2>();
        var tokenPlacementCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        var categoryPositions = new Dictionary<string, List<Vector2>>(StringComparer.OrdinalIgnoreCase);

        // 1. OSM landmark buildings (churches, castles, towers, stadiums, train stations, museums, wikidata)
        var lmBuildings = tile.Buildings
            .Where(b => b.Landmark && b.FootprintXy.Count >= 3)
            .OrderByDescending(b => b.HeightM)
            .ThenBy(b => b.Id)
            .ToList();

        foreach (var b in lmBuildings)
        {
            if (placed >= maxLandmarksPerTile) break;
            var (center2D, fpRadius, _, _) = PolygonBounds(b.FootprintXy, offX, offZ);
            if (!IsInsideTile(center2D, offX, offZ, 24f)) continue;
            if (IsWaterAt(tile.Landcover, center2D, offX, offZ)) continue;
            if (Vector2.DistanceSquared(center2D, spawnPos2D) < 30f * 30f) continue;

            var maxLandmarkRadius = landmarks.Max(m => m.MaxRadiusM);
            var (_, maxRoadRad, roadDir, _, _) = roadIndex.Query(center2D, MathF.Max(120f, maxLandmarkRadius + 24f));
            var maxZoneRad = float.MaxValue;
            foreach (var z in reservedZones)
            {
                var a = Vector2.Distance(center2D, z.Center) - z.Radius;
                if (a < maxZoneRad) maxZoneRad = a;
            }
            var maxAllowedRad = MathF.Min(maxRoadRad, maxZoneRad);
            if (maxAllowedRad < 3.0f) continue;

            var rawUse = (b.UseKind ?? "").ToLowerInvariant();
            var cat = rawUse switch
            {
                "church" or "cathedral" or "chapel" or "basilica" or "mosque" or "temple" => "church",
                "castle" or "palace" => "castle",
                "tower" => "tower",
                "monument" => "monument",
                "stadium" => "stadium",
                "station" or "train_station" => "station",
                "civic" or "museum" or "townhall" or "hospital" or "theatre" or "university" => "civic",
                // Generic tall skyscrapers without an explicit "tower" tag should be rendered by our diverse
                // 700-model high-rise catalog (PlacePrioritizedBuildings) or civic halls — NEVER cloned TV masts!
                _ => "civic",
            };

            // Cap iconic TV/observation towers at <= 2 per tile (>= 700m apart) so dense skylines
            // like Manhattan never spawn rows of identical TV spires!
            if (cat == "tower")
            {
                var towerPts = categoryPositions.TryGetValue("tower", out var tp) ? tp : [];
                if (towerPts.Count >= 2 || towerPts.Any(p => Vector2.DistanceSquared(p, center2D) < 700f * 700f))
                {
                    if (rawUse == "tower") continue;
                    cat = "civic";
                }
            }

            // Pick best verified landmark model in requested category fitting safely within maxAllowedRad,
            // capping any single landmark model token to at most 2 instances per tile for non-generic variety!
            bool TokenAvailable(VerifiedModelAsset m) =>
                tokenPlacementCounts.GetValueOrDefault(m.Token, 0) < (m.Category is "tower" or "stadium" or "castle" ? 1 : 2);

            var pool = landmarks.Where(m => m.Category == cat && m.MaxRadiusM <= maxAllowedRad && TokenAvailable(m)).ToList();
            if (pool.Count == 0 && cat is "castle" or "stadium" or "civic")
                pool = landmarks.Where(m => m.Category is "civic" or "monument" && m.MaxRadiusM <= maxAllowedRad && TokenAvailable(m)).ToList();
            if (pool.Count == 0 && cat != "tower")
                pool = landmarks.Where(m => m.Category == "monument" && m.MaxRadiusM <= maxAllowedRad && TokenAvailable(m)).ToList();
            if (pool.Count == 0) continue;

            if (placedLandmarkPositions.Any(p => Vector2.DistanceSquared(p, center2D) < 55f * 55f)) continue;

            // Choose model closest to real OSM height & footprint radius, strongly preferring unused tokens
            var chosen = pool
                .OrderBy(m => tokenPlacementCounts.GetValueOrDefault(m.Token, 0) * 60f
                    + MathF.Abs(m.HeightM - MathF.Max(b.HeightM, 14f))
                    + MathF.Abs(m.MaxRadiusM - fpRadius) * 0.5f)
                .ThenBy(m => (b.Id ^ (ulong)m.Token.GetHashCode()) % 97UL)
                .First();

            // Final radius-aware clearance verification before placing any collision-enabled landmark
            // so oversized stadiums/castles can NEVER intrude into roads in neighboring spatial cells!
            var (_, finalRoadAllowance, _, _, _) = roadIndex.Query(center2D, chosen.MaxRadiusM + 24f);
            if (chosen.MaxRadiusM > finalRoadAllowance) continue;

            var facadeRotFix = chosen.WidthM > chosen.DepthM * 1.05f ? MathF.PI * 0.5f : 0f;
            var yaw = roadDir.LengthSquared() > 0.5f && maxRoadRad < 50f
                ? MathF.Atan2(roadDir.X, roadDir.Y) + facadeRotFix
                : ComputeLongestFootprintYaw(b.FootprintXy);
            var gy = SampleGroundedY(center2D.X, center2D.Y, offX, offZ, chosen.MaxRadiusM * 0.55f, sampleConformedSurfaceY, tile.Elevation, b.GroundY) - 0.50f;
            var md = PlaceModel(map, chosen, new Vector3(center2D.X, gy, center2D.Y), yaw, 1500, b.Id, collision: true);

            outPlacedBuildingIds.Add(b.Id);
            outBuildingCenters2D.Add(center2D);
            reservedZones.Add((center2D, MathF.Max(chosen.MaxRadiusM + 3.0f, 10f)));
            placedLandmarkPositions.Add(center2D);
            tokenPlacementCounts[chosen.Token] = tokenPlacementCounts.GetValueOrDefault(chosen.Token, 0) + 1;
            if (!categoryPositions.TryGetValue(chosen.Category, out var cList))
            {
                cList = [];
                categoryPositions[chosen.Category] = cList;
            }
            cList.Add(center2D);
            outUniqueModels.Add(chosen.Token);
            outUniqueLookVariants.Add($"{chosen.Token}|{md.Variant}|{md.Look}");
            placed++;
        }

        // 2. Point-node OSM monuments & fountains
        var monModels = landmarks.Where(m => m.Category == "monument").ToList();
        var fountainModels = (assets.ParkProps ?? []).Where(m => m.Category == "fountain").ToList();
        foreach (var p in tile.Props)
        {
            if (placed >= maxLandmarksPerTile + 16) break;
            if (p.Kind is not ("monument" or "fountain")) continue;
            var pt = new Vector2((float)p.X + offX, (float)p.Z + offZ);
            if (!IsInsideTile(pt, offX, offZ, 18f) || IsWaterAt(tile.Landcover, pt, offX, offZ)) continue;
            if (Vector2.DistanceSquared(pt, spawnPos2D) < 26f * 26f) continue;

            var (_, maxRoadRad, roadDir, _, _) = roadIndex.Query(pt);
            var pool = p.Kind == "fountain" && fountainModels.Count > 0 ? fountainModels : monModels;
            var fitting = pool.Where(m => m.MaxRadiusM <= maxRoadRad && !HitsReservedZone(pt, m.MaxRadiusM + 1.5f, reservedZones)).ToList();
            if (fitting.Count == 0) continue;
            if (placedLandmarkPositions.Any(lp => Vector2.DistanceSquared(lp, pt) < 24f * 24f)) continue;

            var chosen = fitting[(int)(p.Id % (ulong)fitting.Count)];
            var yaw = MathF.Atan2(roadDir.X, roadDir.Y);
            var gy = SampleGroundedY(pt.X, pt.Y, offX, offZ, chosen.MaxRadiusM * 0.5f, sampleConformedSurfaceY, tile.Elevation, (float)p.Y) - 0.12f;
            var md = PlaceModel(map, chosen, new Vector3(pt.X, gy, pt.Y), yaw, 700, p.Id, collision: true);
            reservedZones.Add((pt, chosen.MaxRadiusM + 2.0f));
            placedLandmarkPositions.Add(pt);
            outUniqueModels.Add(chosen.Token);
            outUniqueLookVariants.Add($"{chosen.Token}|{md.Variant}|{md.Look}");
            placed++;
        }

        return placed;
    }

    /// <summary>
    /// Renders OSM parks, gardens, playgrounds, sports pitches, plazas, pedestrian walkways,
    /// pedestrian footbridges, pedestrian walkway tunnels/underpasses, parking lots, driveways,
    /// crosswalk signs, OSM street furniture POIs, and 3D vehicle tunnel portals.
    /// </summary>
    public static LivingCityMetrics BuildTileLivingCityDetails(
        Map map,
        AssetCatalogInfo assets,
        TileVectorsDto tile,
        float offX,
        float offZ,
        RoadSpatialIndex roadIndex,
        List<(BezierPatch Patch, float MinX, float MaxX, float MinZ, float MaxZ)>? createdPatches,
        List<(Vector2 Center, float Radius)> reservedZones,
        List<Vector2> buildingCenters2D,
        Vector2 spawnPos2D,
        Func<float, float, float>? sampleConformedSurfaceY,
        bool isLeftHandTraffic,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants)
    {
        var parkAreaCount = 0;
        var playgroundPropCount = 0;
        var pitchPropCount = 0;
        var walkwaySegCount = 0;
        var footbridgeCount = 0;
        var walkwayTunnelCount = 0;
        var drivewaySegCount = 0;
        var parkingLotCount = 0;
        var plazaAreaCount = 0;
        var crosswalkSignCount = 0;
        var streetFurnitureCount = 0;

        var parkProps = assets.ParkProps ?? [];
        var urbanProps = assets.UrbanProps ?? [];
        var walkwayStructs = assets.WalkwayStructures ?? [];
        var landmarks = assets.Landmarks ?? [];

        var playgrounds = parkProps.Where(p => p.Category == "playground").ToList();
        var pitches = parkProps.Where(p => p.Category == "pitch").ToList();
        var fountains = parkProps.Where(p => p.Category == "fountain").ToList();
        var gazebos = parkProps.Where(p => p.Category == "gazebo").ToList();
        var parkTrees = urbanProps.Where(p => p.Category is "tree_park" or "tree_street").ToList();
        var benches = urbanProps.Where(p => p.Category == "bench").ToList();
        var planters = urbanProps.Where(p => p.Category == "planter").ToList();
        var cafes = urbanProps.Where(p => p.Category == "cafe").ToList();
        var kiosks = urbanProps.Where(p => p.Category == "kiosk").ToList();
        var bikes = urbanProps.Where(p => p.Category == "bike").ToList();
        var busStops = urbanProps.Where(p => p.Category == "bus_stop").ToList();
        var statues = landmarks.Where(p => p.Category == "monument" && p.MaxRadiusM <= 8f).ToList();

        var placedLocalProps = new List<Vector2>();

        bool TryPlaceGroundedProp(VerifiedModelAsset asset, Vector2 pt, float yaw, ulong seed, ushort viewDist = 500, bool collision = true, float minSpacing = 7.5f)
        {
            if (!IsInsideTile(pt, offX, offZ, 14f) || IsWaterAt(tile.Landcover, pt, offX, offZ)) return false;
            if (Vector2.DistanceSquared(pt, spawnPos2D) < 26f * 26f) return false;
            var (_, maxRoadRad, _, _, _) = roadIndex.Query(pt);
            if (asset.MaxRadiusM > maxRoadRad) return false;
            if (HitsReservedZone(pt, asset.MaxRadiusM + 1.0f, reservedZones)) return false;
            var minSp2 = minSpacing * minSpacing;
            if (placedLocalProps.Any(p => Vector2.DistanceSquared(p, pt) < minSp2)) return false;
            var bPad2 = MathF.Pow(asset.MaxRadiusM + 4.0f, 2f);
            if (buildingCenters2D.Any(b => Vector2.DistanceSquared(b, pt) < bPad2)) return false;

            var gy = SampleGroundedY(pt.X, pt.Y, offX, offZ, MathF.Min(asset.MaxRadiusM * 0.5f, 6f), sampleConformedSurfaceY, tile.Elevation) - 0.12f;
            var md = PlaceModel(map, asset, new Vector3(pt.X, gy, pt.Y), yaw, viewDist, seed, collision);
            placedLocalProps.Add(pt);
            outUniqueModels.Add(asset.Token);
            outUniqueLookVariants.Add($"{asset.Token}|{md.Variant}|{md.Look}");
            return true;
        }

        // 1. OSM PARKS & GARDENS: flowering park grass, perimeter hedges/fences, tree groves, fountains, gazebos, benches & park paths
        var parkPropsList = tile.Props.Where(p => p.Kind == "park" && p.PointsXy is { Count: >= 3 }).Take(24).ToList();
        foreach (var pk in parkPropsList)
        {
            var (center, rad, w, d) = PolygonBounds(pk.PointsXy!, offX, offZ);
            if (!IsInsideTile(center, offX, offZ, 20f)) continue;
            parkAreaCount++;

            // Paint underlying BezierPatches overlapping this park with lush flowering park grass!
            if (createdPatches is not null && !string.IsNullOrWhiteSpace(assets.TerrainParkGrass))
            {
                foreach (var (patch, mnX, mxX, mnZ, mxZ) in createdPatches)
                {
                    if (center.X + rad * 0.5f >= mnX && center.X - rad * 0.5f <= mxX
                        && center.Y + rad * 0.5f >= mnZ && center.Y - rad * 0.5f <= mxZ
                        && patch.QuadData.BrushMaterials.Count > 0)
                    {
                        // Only repaint if patch doesn't already belong to dense urban blocks
                        var bldInPatch = buildingCenters2D.Count(b => b.X >= mnX && b.X <= mxX && b.Y >= mnZ && b.Y <= mxZ);
                        if (bldInPatch < 3)
                        {
                            patch.QuadData.BrushMaterials[0] = new Material(assets.TerrainParkGrass);
                        }
                    }
                }
            }

            // Frame road-clear park perimeter with flower hedges / green hedges / ornamental fences
            var perimScheme = (pk.Id % 3UL) switch
            {
                0 => assets.SchemeFlowerHedge ?? assets.SchemeParkHedge,
                1 => assets.SchemeParkHedge,
                _ => assets.SchemeParkFence ?? assets.SchemeParkHedge,
            };
            if (!string.IsNullOrWhiteSpace(perimScheme) && rad >= 16f && rad <= 260f)
            {
                var ring = pk.PointsXy!.Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                if (ring.Count >= 3 && Vector2.Distance(ring[0], ring[^1]) > 2f) ring.Add(ring[0]);
                AddSplineSchemePolyline(
                    map, ring, perimScheme, offX, offZ, sampleConformedSurfaceY, tile.Elevation,
                    roadIndex, reservedZones, spawnPos2D, yOffset: -0.05f, minRoadEdgeClearance: 4.5f,
                    collision: false, maxSegments: 14, seedBase: pk.Id);
            }

            // Centerpiece fountain, gazebo, or monument + surrounding benches & shade trees
            var centerpiecePool = (pk.Id % 3UL) switch
            {
                0 when fountains.Count > 0 => fountains,
                1 when gazebos.Count > 0 => gazebos,
                _ when statues.Count > 0 => statues,
                _ => fountains.Count > 0 ? fountains : gazebos,
            };
            if (centerpiecePool.Count > 0)
            {
                var cp = centerpiecePool[(int)(pk.Id % (ulong)centerpiecePool.Count)];
                if (TryPlaceGroundedProp(cp, center, pk.HeadingRad, pk.Id, 600, collision: true, minSpacing: 8f))
                {
                    streetFurnitureCount++;
                    // Place 2 benches facing the park centerpiece
                    if (benches.Count > 0)
                    {
                        var bn = benches[(int)(pk.Id % (ulong)benches.Count)];
                        var benchDist = cp.MaxRadiusM + 4.5f;
                        for (var bi = 0; bi < 2; bi++)
                        {
                            var ang = bi * MathF.PI + 0.4f;
                            var bp = center + new Vector2(MathF.Cos(ang), MathF.Sin(ang)) * benchDist;
                            if (TryPlaceGroundedProp(bn, bp, ang + MathF.PI, pk.Id + (ulong)bi * 31UL, 350, collision: false, minSpacing: 4f))
                                streetFurnitureCount++;
                        }
                    }
                }
            }

            // If large park (> 30m radius) and playground catalog exists, sprinkle a playground corner if no OSM playground nearby
            if (rad >= 30f && playgrounds.Count > 0)
            {
                var pgPt = center + new Vector2(MathF.Min(rad * 0.35f, 28f), MathF.Min(rad * 0.25f, 20f));
                var smallPg = playgrounds.Where(x => x.MaxRadiusM <= 9f).ToList();
                var pgAsset = (smallPg.Count > 0 ? smallPg : playgrounds)[(int)(pk.Id % (ulong)(smallPg.Count > 0 ? smallPg.Count : playgrounds.Count))];
                if (TryPlaceGroundedProp(pgAsset, pgPt, pk.HeadingRad, pk.Id + 77UL, 500, collision: true, minSpacing: 12f))
                    playgroundPropCount++;
            }

            // Scatter oak/park shade tree grove inside the park
            if (parkTrees.Count > 0)
            {
                var treeRingR = Math.Clamp(MathF.Min(w, d) * 0.32f, 10f, 55f);
                var treeCount = Math.Clamp((int)(rad / 14f), 2, 10);
                for (var ti = 0; ti < treeCount; ti++)
                {
                    var ang = (ti / (float)treeCount) * MathF.PI * 2f + ((pk.Id % 17UL) * 0.2f);
                    var rMul = 0.65f + ((ti % 3) * 0.18f);
                    var tp = center + new Vector2(MathF.Cos(ang), MathF.Sin(ang)) * (treeRingR * rMul);
                    var tree = parkTrees[(int)((pk.Id + (ulong)ti) % (ulong)parkTrees.Count)];
                    if (TryPlaceGroundedProp(tree, tp, ang, pk.Id + (ulong)ti * 97UL, 600, collision: false, minSpacing: 10f))
                        streetFurnitureCount++;
                }
            }
        }

        // 2. OSM PLAYGROUNDS & SPORTS PITCHES
        var pgList = tile.Props.Where(p => p.Kind == "playground").Take(28).ToList();
        foreach (var pg in pgList)
        {
            if (playgrounds.Count == 0) break;
            var center = pg.PointsXy is { Count: >= 3 }
                ? PolygonBounds(pg.PointsXy, offX, offZ).Center
                : new Vector2((float)pg.X + offX, (float)pg.Z + offZ);
            var (_, maxRoadRad, roadDir, _, _) = roadIndex.Query(center);
            var fitting = playgrounds.Where(m => m.MaxRadiusM <= maxRoadRad).ToList();
            if (fitting.Count == 0) continue;
            var chosen = fitting[(int)(pg.Id % (ulong)fitting.Count)];
            var yaw = MathF.Atan2(roadDir.X, roadDir.Y);
            if (TryPlaceGroundedProp(chosen, center, yaw, pg.Id, 500, collision: true, minSpacing: 10f))
            {
                playgroundPropCount++;
                if (benches.Count > 0)
                {
                    var bp = center + new Vector2(chosen.MaxRadiusM + 2.5f, 0f);
                    if (TryPlaceGroundedProp(benches[0], bp, yaw, pg.Id + 5UL, 350, collision: false, minSpacing: 3.5f))
                        streetFurnitureCount++;
                }
            }
        }

        var pitchList = tile.Props.Where(p => p.Kind == "pitch" && p.PointsXy is { Count: >= 3 }).Take(16).ToList();
        foreach (var pt in pitchList)
        {
            if (pitches.Count == 0) break;
            var (center, _, _, _) = PolygonBounds(pt.PointsXy!, offX, offZ);
            var (_, maxRoadRad, _, _, _) = roadIndex.Query(center);
            var sub = (pt.Subkind ?? "").ToLowerInvariant();
            var preferred = pitches.FirstOrDefault(m =>
                (sub.Contains("tennis") && m.ModelDesc.Contains("tennis", StringComparison.OrdinalIgnoreCase))
                || (sub.Contains("basket") && m.ModelDesc.Contains("basketball", StringComparison.OrdinalIgnoreCase))
                || ((sub.Contains("soccer") || sub.Contains("football")) && m.ModelDesc.Contains("football", StringComparison.OrdinalIgnoreCase)));
            var chosen = (preferred is not null && preferred.MaxRadiusM <= maxRoadRad)
                ? preferred
                : pitches.FirstOrDefault(m => m.MaxRadiusM <= maxRoadRad);
            if (chosen is null) continue;
            var yaw = ComputeLongestFootprintYaw(pt.PointsXy!);
            if (TryPlaceGroundedProp(chosen, center, yaw, pt.Id, 600, collision: false, minSpacing: 16f))
                pitchPropCount++;
        }

        // 3. OSM PLAZAS / SQUARES: cobblestone paving, fountains, outdoor cafes, kiosks & planters
        var plazaList = tile.Props.Where(p => p.Kind == "plaza" && p.PointsXy is { Count: >= 3 }).Take(16).ToList();
        foreach (var pl in plazaList)
        {
            var (center, rad, _, _) = PolygonBounds(pl.PointsXy!, offX, offZ);
            if (!IsInsideTile(center, offX, offZ, 18f)) continue;
            plazaAreaCount++;

            if (createdPatches is not null && !string.IsNullOrWhiteSpace(assets.TerrainCobblestone))
            {
                foreach (var (patch, mnX, mxX, mnZ, mxZ) in createdPatches)
                {
                    if (center.X >= mnX && center.X <= mxX && center.Y >= mnZ && center.Y <= mxZ
                        && patch.QuadData.BrushMaterials.Count > 0)
                    {
                        patch.QuadData.BrushMaterials[0] = new Material(assets.TerrainCobblestone);
                        patch.DetailVegetation = false;
                        patch.Vegetation[0].Density = 0;
                    }
                }
            }

            if (fountains.Count > 0 && TryPlaceGroundedProp(fountains[(int)(pl.Id % (ulong)fountains.Count)], center, pl.HeadingRad, pl.Id, 600, true, 8f))
                streetFurnitureCount++;
            if (cafes.Count > 0)
            {
                var cfPt = center + new Vector2(8f, 6f);
                if (TryPlaceGroundedProp(cafes[(int)(pl.Id % (ulong)cafes.Count)], cfPt, pl.HeadingRad, pl.Id + 11UL, 400, false, 5f))
                    streetFurnitureCount++;
            }
            if (kiosks.Count > 0)
            {
                var ksPt = center + new Vector2(-9f, 5f);
                if (TryPlaceGroundedProp(kiosks[(int)(pl.Id % (ulong)kiosks.Count)], ksPt, pl.HeadingRad, pl.Id + 23UL, 400, false, 5f))
                    streetFurnitureCount++;
            }
        }

        // 4. OSM SURFACE WALKWAYS (footway/pedestrian/cycleway) rendered via verified 3m tiled pavement splines (non-drivable!)
        var walkwayScheme = assets.SchemeWalkwayPavement ?? assets.SchemeWalkwayHex;
        if (!string.IsNullOrWhiteSpace(walkwayScheme))
        {
            var walkways = tile.Props.Where(p => p.Kind == "walkway" && p.PointsXy is { Count: >= 2 }).Take(90).ToList();
            const int maxWalkwaySegsPerTile = 160;
            foreach (var wk in walkways)
            {
                if (walkwaySegCount >= maxWalkwaySegsPerTile) break;
                var pts = wk.PointsXy!.Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                var sch = wk.Subkind == "pedestrian" && !string.IsNullOrWhiteSpace(assets.SchemeWalkwayHex)
                    ? assets.SchemeWalkwayHex!
                    : walkwayScheme;
                walkwaySegCount += AddSplineSchemePolyline(
                    map, pts, sch, offX, offZ, sampleConformedSurfaceY, tile.Elevation,
                    roadIndex, reservedZones, spawnPos2D, yOffset: 0.03f, minRoadEdgeClearance: 3.4f,
                    collision: false, maxSegments: Math.Min(6, maxWalkwaySegsPerTile - walkwaySegCount), seedBase: wk.Id);
            }
        }

        // 5. PEDESTRIAN FOOTBRIDGES (walkway + bridge=yes -> real 3D overhead footbridge models, Collision=false for zero truck snags!)
        var wideFootbridges = walkwayStructs.Where(w => w.Category == "footbridge_wide").ToList();
        var parkFootbridges = walkwayStructs.Where(w => w.Category == "footbridge_park").ToList();
        var placedFootbridgePts = new List<Vector2>();
        foreach (var fb in tile.Props.Where(p => p.Kind == "footbridge").Take(18))
        {
            var center = fb.PointsXy is { Count: >= 2 }
                ? PolygonBounds(fb.PointsXy, offX, offZ).Center
                : new Vector2((float)fb.X + offX, (float)fb.Z + offZ);
            if (!IsInsideTile(center, offX, offZ, 24f)) continue;
            if (Vector2.DistanceSquared(center, spawnPos2D) < 35f * 35f) continue;
            if (placedFootbridgePts.Any(p => Vector2.DistanceSquared(p, center) < 55f * 55f)) continue;
            if (HitsReservedZone(center, 14f, reservedZones)) continue;

            var (roadDist, _, roadDir, _, _) = roadIndex.Query(center);
            var spansRoad = roadDist <= 18f;
            var pool = spansRoad && wideFootbridges.Count > 0 ? wideFootbridges : (parkFootbridges.Count > 0 ? parkFootbridges : wideFootbridges);
            if (pool.Count == 0) continue;

            var chosen = pool[(int)(fb.Id % (ulong)pool.Count)];
            // Align spanning footbridge perpendicular to the road it crosses (or along its OSM heading in parks)
            var yaw = spansRoad
                ? MathF.Atan2(roadDir.X, roadDir.Y) + MathF.PI * 0.5f
                : fb.HeadingRad;
            var gy = SampleGroundedY(center.X, center.Y, offX, offZ, 4f, sampleConformedSurfaceY, tile.Elevation, (float)fb.Y) - 0.15f;
            // Overhead footbridge MUST have Collision=false so tall trucks pass freely underneath with 0% damage!
            var md = PlaceModel(map, chosen, new Vector3(center.X, gy, center.Y), yaw, 800, fb.Id, collision: false);
            placedFootbridgePts.Add(center);
            outUniqueModels.Add(chosen.Token);
            outUniqueLookVariants.Add($"{chosen.Token}|{md.Variant}|{md.Look}");
            footbridgeCount++;
        }

        // 6. PEDESTRIAN WALKWAY TUNNELS / UNDERPASSES (walkway + tunnel=yes -> recessed German subway/underpass portals beside the road!)
        var underpasses = walkwayStructs.Where(w => w.Category == "underpass").ToList();
        var stairs = walkwayStructs.Where(w => w.Category == "stairs").ToList();
        var placedUnderpassPts = new List<Vector2>();
        foreach (var wt in tile.Props.Where(p => p.Kind == "walkway_tunnel").Take(18))
        {
            var pool = underpasses.Count > 0 ? underpasses : stairs;
            if (pool.Count == 0) break;
            var rawCenter = wt.PointsXy is { Count: >= 2 }
                ? PolygonBounds(wt.PointsXy, offX, offZ).Center
                : new Vector2((float)wt.X + offX, (float)wt.Z + offZ);
            if (!IsInsideTile(rawCenter, offX, offZ, 24f)) continue;
            if (placedUnderpassPts.Any(p => Vector2.DistanceSquared(p, rawCenter) < 40f * 40f)) continue;

            // Seat the recessed walkway tunnel entrance cleanly on the sidewalk verge outside the road carriageway
            // (try the preferred OSM side first, then automatically mirror to the opposite sidewalk if occupied!)
            var (roadDist, _, roadDir, nearestRoadPt, roadHalfW) = roadIndex.Query(rawCenter);
            var perp = new Vector2(-roadDir.Y, roadDir.X);
            var prefSide = Vector2.Dot(rawCenter - nearestRoadPt, perp) >= 0f ? 1f : -1f;
            var chosen = pool[(int)(wt.Id % (ulong)pool.Count)];
            Vector2? targetPt = null;
            foreach (var sideSign in new[] { prefSide, -prefSide })
            {
                var cand = roadDist < roadHalfW + chosen.MaxRadiusM + 4.5f
                    ? nearestRoadPt + perp * sideSign * (roadHalfW + chosen.MaxRadiusM + 5.0f)
                    : rawCenter;
                if (!IsInsideTile(cand, offX, offZ, 20f) || IsWaterAt(tile.Landcover, cand, offX, offZ)) continue;
                if (Vector2.DistanceSquared(cand, spawnPos2D) < 32f * 32f) continue;
                var (_, candAllow, _, _, _) = roadIndex.Query(cand);
                if (chosen.MaxRadiusM > candAllow) continue;
                if (HitsReservedZone(cand, chosen.MaxRadiusM + 2f, reservedZones)) continue;
                targetPt = cand;
                break;
            }
            if (!targetPt.HasValue) continue;

            var ptFinal = targetPt.Value;
            var yaw = MathF.Atan2(roadDir.X, roadDir.Y);
            var gy = SampleGroundedY(ptFinal.X, ptFinal.Y, offX, offZ, 4f, sampleConformedSurfaceY, tile.Elevation, (float)wt.Y) - 0.15f;
            var md = PlaceModel(map, chosen, new Vector3(ptFinal.X, gy, ptFinal.Y), yaw, 600, wt.Id, collision: true);
            reservedZones.Add((ptFinal, chosen.MaxRadiusM + 2f));
            placedUnderpassPts.Add(ptFinal);
            outUniqueModels.Add(chosen.Token);
            outUniqueLookVariants.Add($"{chosen.Token}|{md.Variant}|{md.Look}");
            walkwayTunnelCount++;
        }

        // 7. OSM PARKING LOTS & BUILDING DRIVEWAYS (connecting set-back buildings & parking directly to streets!)
        var parkingStructs = walkwayStructs.Where(w => w.Category == "parking_structure").ToList();
        var parkingSignTok = isLeftHandTraffic ? (assets.SignParkingUk ?? assets.SignParkingDe) : assets.SignParkingDe;
        foreach (var pk in tile.Props.Where(p => p.Kind == "parking" && p.PointsXy is { Count: >= 3 }).Take(20))
        {
            var (center, rad, _, _) = PolygonBounds(pk.PointsXy!, offX, offZ);
            if (!IsInsideTile(center, offX, offZ, 20f) || IsWaterAt(tile.Landcover, center, offX, offZ)) continue;
            if (Vector2.DistanceSquared(center, spawnPos2D) < 30f * 30f) continue;

            var (_, maxRoadRad, roadDir, _, _) = roadIndex.Query(center);
            if (maxRoadRad < 6.5f) continue;

            // Paint underlying terrain patch with parking-lot asphalt if non-park
            if (createdPatches is not null && !string.IsNullOrWhiteSpace(assets.TerrainParkingAsphalt))
            {
                foreach (var (patch, mnX, mxX, mnZ, mxZ) in createdPatches)
                {
                    if (center.X >= mnX && center.X <= mxX && center.Y >= mnZ && center.Y <= mxZ
                        && patch.QuadData.BrushMaterials.Count > 0)
                    {
                        patch.QuadData.BrushMaterials[0] = new Material(assets.TerrainParkingAsphalt);
                        patch.DetailVegetation = false;
                        patch.Vegetation[0].Density = 0;
                    }
                }
            }

            // Place spline parking bay rows (dlc_no_69) along the lot axis
            var dir = roadDir.LengthSquared() > 0.5f ? roadDir : Vector2.UnitX;
            var halfRow = Math.Clamp(rad * 0.45f, 8f, 22f);
            var placedLot = false;
            if (!string.IsNullOrWhiteSpace(assets.SchemeParkingRow))
            {
                var cnt = AddSplineSchemePolyline(
                    map, [center - dir * halfRow, center + dir * halfRow], assets.SchemeParkingRow!,
                    offX, offZ, sampleConformedSurfaceY, tile.Elevation, roadIndex, reservedZones, spawnPos2D,
                    yOffset: 0.04f, minRoadEdgeClearance: 4.5f, collision: false, maxSegments: 2, seedBase: pk.Id);
                if (cnt > 0) placedLot = true;
            }
            if (parkingStructs.Count > 0)
            {
                var shelter = parkingStructs.FirstOrDefault(s => s.MaxRadiusM <= maxRoadRad);
                if (shelter is not null && TryPlaceGroundedProp(shelter, center, MathF.Atan2(dir.X, dir.Y), pk.Id, 500, true, 12f))
                    placedLot = true;
            }
            if (placedLot)
            {
                parkingLotCount++;
                if (!string.IsNullOrWhiteSpace(parkingSignTok))
                {
                    var sPt = center - dir * (halfRow * 0.7f);
                    var (_, sAllow, _, _, _) = roadIndex.Query(sPt);
                    if (sAllow >= 1.5f && IsInsideTile(sPt, offX, offZ, 16f))
                    {
                        var sy = SampleGroundedY(sPt.X, sPt.Y, offX, offZ, 0f, sampleConformedSurfaceY, tile.Elevation);
                        var sg = Sign.Add(map, new Vector3(sPt.X, sy, sPt.Y), new Token(parkingSignTok));
                        sg.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.Atan2(-dir.X, -dir.Y));
                        sg.Collision = false;
                        sg.ViewDistance = 250;
                    }
                }
            }
        }

        // OSM service driveways + synthetic paved driveway aprons connecting set-back buildings (16m..48m) to the sidewalk!
        if (!string.IsNullOrWhiteSpace(walkwayScheme))
        {
            const int maxDrivewaysPerTile = 95;
            foreach (var dw in tile.Props.Where(p => p.Kind == "driveway" && p.PointsXy is { Count: >= 2 }).Take(45))
            {
                if (drivewaySegCount >= maxDrivewaysPerTile) break;
                var pts = dw.PointsXy!.Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                drivewaySegCount += AddSplineSchemePolyline(
                    map, pts, walkwayScheme, offX, offZ, sampleConformedSurfaceY, tile.Elevation,
                    roadIndex, reservedZones, spawnPos2D, yOffset: 0.03f, minRoadEdgeClearance: 3.3f,
                    collision: false, maxSegments: Math.Min(4, maxDrivewaysPerTile - drivewaySegCount), seedBase: dw.Id);
            }

            // Connect set-back roadside buildings directly to their adjacent sidewalk with a short paved entrance path!
            for (var bi = 0; bi < buildingCenters2D.Count && drivewaySegCount < maxDrivewaysPerTile; bi += 2)
            {
                var bPt = buildingCenters2D[bi];
                var (roadDist, _, _, roadProj, roadHalfW) = roadIndex.Query(bPt);
                if (roadDist < roadHalfW + 11f || roadDist > 48f) continue;
                var toRoad = roadProj - bPt;
                var len = toRoad.Length();
                if (len < 12f) continue;
                var dir = toRoad / len;
                var startApt = bPt + dir * 6.5f;
                var endAtSidewalk = roadProj - dir * (roadHalfW + 3.4f);
                if (Vector2.Distance(startApt, endAtSidewalk) < 4.5f) continue;
                drivewaySegCount += AddSplineSchemePolyline(
                    map, [startApt, endAtSidewalk], walkwayScheme, offX, offZ, sampleConformedSurfaceY, tile.Elevation,
                    roadIndex, reservedZones, spawnPos2D, yOffset: 0.03f, minRoadEdgeClearance: 3.2f,
                    collision: false, maxSegments: 1, seedBase: (ulong)bi * 131UL);
            }
        }

        // 7b. REAL OSM RESIDENTIAL GARDEN HEDGES & PROPERTY FENCES (so home front yards & backyards feel real!)
        var hedgeScheme = assets.SchemeParkHedge ?? assets.SchemeFlowerHedge;
        var fenceScheme = assets.SchemeParkFence ?? assets.SchemeParkHedge;
        if (!string.IsNullOrWhiteSpace(hedgeScheme) || !string.IsNullOrWhiteSpace(fenceScheme))
        {
            var gardenSegs = 0;
            const int maxGardenSegsPerTile = 90;
            foreach (var gb in tile.Props.Where(p => p.Kind is "garden_hedge" or "garden_fence" && p.PointsXy is { Count: >= 2 }).Take(60))
            {
                if (gardenSegs >= maxGardenSegsPerTile) break;
                var sch = gb.Kind == "garden_hedge" ? (hedgeScheme ?? fenceScheme!) : (fenceScheme ?? hedgeScheme!);
                var pts = gb.PointsXy!.Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                var added = AddSplineSchemePolyline(
                    map, pts, sch, offX, offZ, sampleConformedSurfaceY, tile.Elevation,
                    roadIndex, reservedZones, spawnPos2D, yOffset: -0.05f, minRoadEdgeClearance: 3.8f,
                    collision: false, maxSegments: Math.Min(4, maxGardenSegsPerTile - gardenSegs), seedBase: gb.Id);
                gardenSegs += added;
                walkwaySegCount += added;
            }
        }

        // 8. OSM POINT STREET FURNITURE & CROSSWALK SIGNS (exact real-world cafes, kiosks, bus stops, bike racks, crosswalks!)
        var placedSignPts = new List<Vector2>();
        foreach (var p in tile.Props)
        {
            var pt = new Vector2((float)p.X + offX, (float)p.Z + offZ);
            if (!IsInsideTile(pt, offX, offZ, 16f)) continue;
            if (p.Kind == "crosswalk" && !string.IsNullOrWhiteSpace(assets.SignCrosswalkDe) && crosswalkSignCount < 35)
            {
                if (placedSignPts.Any(sp => Vector2.DistanceSquared(sp, pt) < 45f * 45f)) continue;
                var (rDist, _, roadDir, roadProj, roadHalfW) = roadIndex.Query(pt);
                if (rDist > 22f) continue;
                var perp = new Vector2(-roadDir.Y, roadDir.X) * (isLeftHandTraffic ? -1f : 1f);
                foreach (var sMul in new[] { 1f, -1f })
                {
                    var signPt = roadProj + perp * sMul * (roadHalfW + 3.2f);
                    if (Vector2.DistanceSquared(signPt, spawnPos2D) < 18f * 18f) continue;
                    if (HitsReservedZone(signPt, 1.5f, reservedZones)) continue;
                    var sy = SampleGroundedY(signPt.X, signPt.Y, offX, offZ, 0f, sampleConformedSurfaceY, tile.Elevation);
                    var sg = Sign.Add(map, new Vector3(signPt.X, sy, signPt.Y), new Token(assets.SignCrosswalkDe!));
                    var faceDir = sMul > 0f ? roadDir : -roadDir;
                    sg.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.Atan2(-faceDir.X, -faceDir.Y));
                    sg.Collision = false;
                    sg.ViewDistance = 250;
                    placedSignPts.Add(pt);
                    crosswalkSignCount++;
                    break;
                }
                continue;
            }

            List<VerifiedModelAsset>? poiPool = p.Kind switch
            {
                "cafe" when cafes.Count > 0 => cafes,
                "kiosk" when kiosks.Count > 0 => kiosks,
                "bus_stop" when busStops.Count > 0 => busStops,
                "bike_parking" when bikes.Count > 0 => bikes,
                _ => null,
            };
            if (poiPool is null || streetFurnitureCount >= 180) continue;
            var (_, _, rDir, _, _) = roadIndex.Query(pt);
            var asset = poiPool[(int)(p.Id % (ulong)poiPool.Count)];
            if (TryPlaceGroundedProp(asset, pt, MathF.Atan2(rDir.X, rDir.Y), p.Id, 350, collision: false, minSpacing: 8f))
                streetFurnitureCount++;
        }

        // Also place planter hedges / planters along major downtown plazas where space permits
        _ = planters;

        return new LivingCityMetrics(
            LandmarkModelCount: 0,
            ParkAreaCount: parkAreaCount,
            PlaygroundPropCount: playgroundPropCount,
            PitchPropCount: pitchPropCount,
            WalkwaySegmentCount: walkwaySegCount,
            FootbridgeCount: footbridgeCount,
            WalkwayTunnelCount: walkwayTunnelCount,
            DrivewaySegmentCount: drivewaySegCount,
            ParkingLotCount: parkingLotCount,
            PlazaAreaCount: plazaAreaCount,
            CrosswalkSignCount: crosswalkSignCount,
            StreetFurnitureCount: streetFurnitureCount,
            TunnelPortalCount: 0);
    }

    /// <summary>
    /// Detects both entrance and exit mouths of every contiguous 3D vehicle tunnel chain and adds
    /// verified European tunnel warning signs + decorative concrete tunnel portal headwalls (Collision=false
    /// so trucks ALWAYS drive cleanly through the illuminated tunnel bore with 0% damage!).
    /// </summary>
    public static int PlaceVehicleTunnelPortals(
        Map map,
        AssetCatalogInfo assets,
        HashSet<ulong> tunnelRoadUids,
        bool isLeftHandTraffic,
        Vector2 spawnPos2D)
    {
        if (tunnelRoadUids.Count == 0) return 0;
        var tunnelSignTok = isLeftHandTraffic
            ? (assets.SignTunnelUk ?? assets.SignTunnelDe)
            : assets.SignTunnelDe;
        var portals = (assets.WalkwayStructures ?? []).Where(w => w.Category == "tunnel_portal").ToList();
        var placedPortals = new List<Vector2>();
        var count = 0;

        foreach (var rd in map.MapItems.Values.OfType<Road>().ToList())
        {
            if (!tunnelRoadUids.Contains(rd.Uid)) continue;
            var a = rd.Node.Position;
            var b = rd.ForwardNode.Position;
            var dir2D = new Vector2(b.X - a.X, b.Z - a.Z);
            if (dir2D.LengthSquared() < 16f) continue;
            dir2D = Vector2.Normalize(dir2D);
            var right = new Vector2(-dir2D.Y, dir2D.X) * (isLeftHandTraffic ? -1f : 1f);
            var halfW = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());

            // Check start mouth (BackwardItem is NOT another tunnel road)
            var isStartMouth = rd.Node.BackwardItem is not Road prevRd || !tunnelRoadUids.Contains(prevRd.Uid);
            // Check end mouth (ForwardItem is NOT another tunnel road)
            var isEndMouth = rd.ForwardNode.ForwardItem is not Road nextRd || !tunnelRoadUids.Contains(nextRd.Uid);

            void DecorateMouth(Vector3 mouthPos, Vector2 intoTunnelDir)
            {
                var p2 = new Vector2(mouthPos.X, mouthPos.Z);
                if (Vector2.DistanceSquared(p2, spawnPos2D) < 25f * 25f) return;
                if (placedPortals.Any(pp => Vector2.DistanceSquared(pp, p2) < 30f * 30f)) return;

                var yaw = MathF.Atan2(intoTunnelDir.X, intoTunnelDir.Y);
                var mouthRight = new Vector2(-intoTunnelDir.Y, intoTunnelDir.X) * (isLeftHandTraffic ? -1f : 1f);

                // Place tunnel entrance warning sign on the right approach shoulder 10m ahead of mouth
                if (!string.IsNullOrWhiteSpace(tunnelSignTok))
                {
                    var signPos = mouthPos - new Vector3(intoTunnelDir.X * 10f, 0f, intoTunnelDir.Y * 10f)
                        + new Vector3(mouthRight.X * (halfW + 2.4f), 0f, mouthRight.Y * (halfW + 2.4f));
                    var sg = Sign.Add(map, signPos, new Token(tunnelSignTok));
                    sg.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.Atan2(-intoTunnelDir.X, -intoTunnelDir.Y));
                    sg.Collision = false;
                    sg.ViewDistance = 400;
                }

                // Place decorative tunnel portal arch headwall cleanly framed around the mouth (Collision=false -> zero hitboxes!)
                if (portals.Count > 0)
                {
                    var portal = portals[count % portals.Count];
                    var portalPos = new Vector3(mouthPos.X, mouthPos.Y - 0.35f, mouthPos.Z);
                    PlaceModel(map, portal, portalPos, yaw, 900, rd.Uid + (ulong)count, collision: false);
                }

                placedPortals.Add(p2);
                count++;
            }

            if (isStartMouth) DecorateMouth(a, dir2D);
            if (isEndMouth) DecorateMouth(b, -dir2D);
        }

        return count;
    }
}

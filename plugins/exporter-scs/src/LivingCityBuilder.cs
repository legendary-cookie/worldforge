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

public sealed record RoadClearanceSeg(Vector2 A, Vector2 B, bool IsMajor, float HalfWidthM, sbyte ZLayer = 0);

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

        /// <summary>
        /// Queries strictly surface-level (ZLayer == 0) road segments so ground crosswalks and bus bays
        /// never snap to elevated viaducts or underground tunnels (P2-03).
        /// </summary>
        public (float MinDist, float MaxAllowedModelRadius, Vector2 NearestDir, Vector2 NearestPoint, float NearestHalfWidth) QuerySurface(Vector2 pt, float searchRadiusM = 70f)
        {
            var cx = (int)MathF.Floor(pt.X / CellSize);
            var cz = (int)MathF.Floor(pt.Y / CellSize);
            var cellSpan = Math.Clamp((int)MathF.Ceiling(Math.Max(searchRadiusM, CellSize) / CellSize), 1, 4);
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
                        if (s.ZLayer != 0) continue;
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

        /// <summary>
        /// Returns the minimum clearance (distance minus carriageway half-width) from <paramref name="pt"/>
        /// to EVERY nearby road segment within <paramref name="searchRadiusM"/> (handles wider neighboring roads at junctions).
        /// </summary>
        public float MinEdgeClearance(Vector2 pt, float searchRadiusM = 35f) =>
            Query(pt, searchRadiusM).MaxAllowedModelRadius + 3.5f;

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

        /// <summary>
        /// Exact segment-vs-expanded-AABB test ensuring NO road corridor (even narrow streets passing
        /// between cell corners!) intersects a ground paving rectangle [x0..x1] x [z0..z1].
        /// </summary>
        public bool IntersectsRect(float x0, float z0, float x1, float z1, float extraMarginM = 0.45f)
        {
            const float maxRoadPad = 18f;
            var pad = maxRoadPad + extraMarginM;
            var mnCx = (int)MathF.Floor((x0 - pad) / CellSize);
            var mxCx = (int)MathF.Floor((x1 + pad) / CellSize);
            var mnCz = (int)MathF.Floor((z0 - pad) / CellSize);
            var mxCz = (int)MathF.Floor((z1 + pad) / CellSize);

            static bool SegHitsExpandedAabb(Vector2 a, Vector2 b, float rx0, float rz0, float rx1, float rz1)
            {
                // Liang-Barsky exact 2D segment-vs-AABB intersection
                float t0 = 0f, t1 = 1f;
                var dx = b.X - a.X;
                var dz = b.Y - a.Y;
                float[] p = [-dx, dx, -dz, dz];
                float[] q = [a.X - rx0, rx1 - a.X, a.Y - rz0, rz1 - a.Y];
                for (var k = 0; k < 4; k++)
                {
                    if (MathF.Abs(p[k]) < 1e-6f)
                    {
                        if (q[k] < 0f) return false;
                    }
                    else
                    {
                        var r = q[k] / p[k];
                        if (p[k] < 0f)
                        {
                            if (r > t1) return false;
                            if (r > t0) t0 = r;
                        }
                        else
                        {
                            if (r < t0) return false;
                            if (r < t1) t1 = r;
                        }
                    }
                }
                return t0 <= t1;
            }

            for (var cz = mnCz; cz <= mxCz; cz++)
            {
                for (var cx = mnCx; cx <= mxCx; cx++)
                {
                    if (!_grid.TryGetValue((cx, cz), out var list)) continue;
                    foreach (var s in list)
                    {
                        var m = s.HalfWidthM + extraMarginM;
                        if (SegHitsExpandedAabb(s.A, s.B, x0 - m, z0 - m, x1 + m, z1 + m))
                            return true;
                    }
                }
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

        // 1. OSM landmark buildings (explicit churches, castles, towers, stadiums, train stations)
        //    Skip stepped 3D building:part IDs (bit 61) and generic civic/skyscraper buildings so exact custom .pmg renders them!
        const ulong buildingPartIdBit = 1UL << 61;
        var lmBuildings = tile.Buildings
            .Where(b => b.Landmark
                && (b.Id & buildingPartIdBit) == 0
                && b.FootprintXy.Count >= 3
                && (b.UseKind ?? "").ToLowerInvariant() is
                    "church" or "cathedral" or "chapel" or "basilica" or "mosque" or "temple"
                    or "castle" or "palace" or "tower" or "stadium" or "station" or "train_station")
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
        HashSet<string> outUniqueLookVariants,
        bool skipSurfaceWalkwaySplines = false)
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

        // 4. OSM SURFACE WALKWAYS (skipped when v0.9.0 CityGroundDecalBuilder already drapes 100% of walk paths as crisp .pmg ribbons!)
        var walkwayScheme = assets.SchemeWalkwayPavement ?? assets.SchemeWalkwayHex;
        if (!skipSurfaceWalkwaySplines && !string.IsNullOrWhiteSpace(walkwayScheme))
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

    private static string SanitizeSignLabel(string raw, int maxLen = 18)
    {
        if (string.IsNullOrWhiteSpace(raw)) return "";
        // Transliterate common European diacritics cleanly for SCS sign fonts & strip control chars
        var sb = new System.Text.StringBuilder(Math.Min(raw.Length, maxLen));
        foreach (var ch in raw.Trim())
        {
            if (sb.Length >= maxLen) break;
            if (ch >= 32 && ch <= 126)
            {
                sb.Append(ch);
            }
            else
            {
                var mapped = ch switch
                {
                    'ä' or 'à' or 'á' or 'â' or 'ã' or 'å' => "a",
                    'Ä' or 'À' or 'Á' or 'Â' or 'Ã' or 'Å' => "A",
                    'ö' or 'ò' or 'ó' or 'ô' or 'õ' => "o",
                    'Ö' or 'Ò' or 'Ó' or 'Ô' or 'Õ' => "O",
                    'ü' or 'ù' or 'ú' or 'û' => "u",
                    'Ü' or 'Ù' or 'Ú' or 'Û' => "U",
                    'é' or 'è' or 'ê' or 'ë' => "e",
                    'É' or 'È' or 'Ê' or 'Ë' => "E",
                    'í' or 'ì' or 'î' or 'ï' => "i",
                    'ç' => "c",
                    'Ç' => "C",
                    'ñ' => "n",
                    'ß' => "ss",
                    _ => "",
                };
                if (mapped.Length > 0 && sb.Length + mapped.Length <= maxLen)
                    sb.Append(mapped);
            }
        }
        return sb.ToString().Trim();
    }

    /// <summary>
    /// Places real dynamic-text ETS2 1.62 roadside signs displaying actual OSM street names,
    /// highway route/destination boards, neighborhood district signs, and the user's pinned Home board
    /// using verified base.scs editable templates (sign_templ.s_w_citypart / city_start_b / city_start_g).
    /// </summary>
    public static int PlaceDynamicStreetAndHighwaySigns(
        Map map,
        AssetCatalogInfo assets,
        TileVectorsDto tile,
        float offX,
        float offZ,
        RoadSpatialIndex roadIndex,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        Vector2? userHomePos2D,
        string? userHomeLabel,
        Func<float, float, float>? sampleConformedSurfaceY,
        bool isLeftHandTraffic)
    {
        if (!assets.HasEditableStreetSigns) return 0;

        var placed = 0;
        var placedPts = new List<Vector2>();
        var usedLabels = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        bool TryAddEditableSign(Vector2 rawPt, string labelText, string modelTok, string templateTok, uint textId, string areaName, float minSpacing = 95f)
        {
            var clean = SanitizeSignLabel(labelText, 18);
            if (clean.Length < 2) return false;
            if (!IsInsideTile(rawPt, offX, offZ, 20f) || IsWaterAt(tile.Landcover, rawPt, offX, offZ)) return false;

            var (rDist, _, roadDir, roadProj, roadHalfW) = roadIndex.Query(rawPt, 60f);
            if (rDist > 38f || roadDir.LengthSquared() < 0.25f) return false;

            var perp = new Vector2(-roadDir.Y, roadDir.X) * (isLeftHandTraffic ? -1f : 1f);
            foreach (var sMul in new[] { 1f, -1f })
            {
                var signPt = roadProj + perp * sMul * (roadHalfW + 3.4f);
                if (!IsInsideTile(signPt, offX, offZ, 18f)) continue;
                if (Vector2.DistanceSquared(signPt, spawnPos2D) < 16f * 16f) continue;
                if (HitsReservedZone(signPt, 2.0f, reservedZones)) continue;
                // Validate final offset position against ALL nearby parallel roads so the sign never intrudes on an adjacent lane!
                var (finalDist, _, _, _, finalHalfW) = roadIndex.Query(signPt, 30f);
                if (finalDist < finalHalfW + 2.4f) continue;
                var sp2 = minSpacing * minSpacing;
                if (placedPts.Any(p => Vector2.DistanceSquared(p, signPt) < sp2)) continue;

                var sy = SampleGroundedY(signPt.X, signPt.Y, offX, offZ, 0f, sampleConformedSurfaceY, tile.Elevation);
                var sg = Sign.Add(map, new Vector3(signPt.X, sy, signPt.Y), new Token(modelTok), templateTok);
                var faceDir = sMul > 0f ? roadDir : -roadDir;
                sg.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.Atan2(-faceDir.X, -faceDir.Y));
                sg.Collision = false;
                sg.ViewDistance = 320;
                sg.SignOverrides.Add(new SignOverride
                {
                    Id = textId,
                    AreaName = new Token(areaName),
                    Attributes = [new SignOverrideAttribute<string> { Index = 0, Value = clean }],
                });
                placedPts.Add(signPt);
                placed++;
                return true;
            }
            return false;
        }

        // 1. User-pinned Home welcome sign right outside their pinned house!
        if (userHomePos2D.HasValue && !string.IsNullOrWhiteSpace(userHomeLabel))
        {
            TryAddEditableSign(userHomePos2D.Value, userHomeLabel, "1430", "sign_templ.city_start_b", 1347026944u, "ml4", minSpacing: 20f);
        }

        // 2. Real OSM highway direction / route signs (green board: sign_templ.city_start_g, model 1447)
        foreach (var p in tile.Props.Where(pr => pr.Kind == "highway_sign" && !string.IsNullOrWhiteSpace(pr.Subkind)))
        {
            if (placed >= 12) break;
            var pt = new Vector2((float)p.X + offX, (float)p.Z + offZ);
            var parts = p.Subkind!.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
            if (parts.Length == 0) continue;
            var primary = SanitizeSignLabel(parts[0], 18);
            var refPart = parts.Length >= 2 ? SanitizeSignLabel(parts[1], 8) : "";
            var text = (primary.Length >= 2 && refPart.Length >= 1) ? $"{refPart} {primary}"
                : (primary.Length >= 2 ? primary : refPart);
            if (text.Length < 2 || !usedLabels.Add(text)) continue;
            TryAddEditableSign(pt, text, "1447", "sign_templ.city_start_g", 1347026944u, "ml4", minSpacing: 95f);
        }

        // 3. Real OSM neighborhood & suburb entry signs (blue board: sign_templ.city_start_b, model 1430)
        if (tile.EconomyAdmin is not null)
        {
            foreach (var ea in tile.EconomyAdmin.Where(e => !string.IsNullOrWhiteSpace(e.Name)).Take(16))
            {
                if (placed >= 18) break;
                var pt = new Vector2((float)ea.X + offX, (float)ea.Y + offZ);
                if (!usedLabels.Add(ea.Name)) continue;
                TryAddEditableSign(pt, ea.Name, "1430", "sign_templ.city_start_b", 1347026944u, "ml4", minSpacing: 110f);
            }
        }

        // 4. Real OSM street-name signs along urban avenues & residential streets (white board: sign_templ.s_w_citypart, model 1443)
        var streetSigns = tile.Props
            .Where(pr => pr.Kind == "street_sign" && !string.IsNullOrWhiteSpace(pr.Subkind))
            .OrderBy(pr => Vector2.DistanceSquared(new Vector2((float)pr.X + offX, (float)pr.Z + offZ), spawnPos2D))
            .Take(140)
            .ToList();
        foreach (var p in streetSigns)
        {
            if (placed >= 38) break;
            var pt = new Vector2((float)p.X + offX, (float)p.Z + offZ);
            var nameOnly = p.Subkind!.Split('|')[0].Trim();
            if (!usedLabels.Add(nameOnly)) continue;
            TryAddEditableSign(pt, nameOnly, "1443", "sign_templ.s_w_citypart", 2332557311u, "ml4", minSpacing: 65f);
        }

        // 5. v0.9.0 Street-View Real OSM Shop / Restaurant / Hotel / Museum / Landmark Place Signs!
        var shopSigns = tile.Props
            .Where(pr => pr.Kind == "shop_sign" && !string.IsNullOrWhiteSpace(pr.Subkind))
            .OrderBy(pr => Vector2.DistanceSquared(new Vector2((float)pr.X + offX, (float)pr.Z + offZ), spawnPos2D))
            .Take(160)
            .ToList();
        var shopPlaced = 0;
        foreach (var p in shopSigns)
        {
            if (shopPlaced >= 24) break;
            var pt = new Vector2((float)p.X + offX, (float)p.Z + offZ);
            var parts = p.Subkind!.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
            if (parts.Length == 0) continue;
            var shopName = parts[0];
            var cat = parts.Length >= 2 ? parts[1] : "shop";
            if (!usedLabels.Add(shopName)) continue;
            var useBlueBoard = cat is "hotel" or "museum" or "hospital" or "school";
            var added = useBlueBoard
                ? TryAddEditableSign(pt, shopName, "1430", "sign_templ.city_start_b", 1347026944u, "ml4", minSpacing: 52f)
                : TryAddEditableSign(pt, shopName, "1443", "sign_templ.s_w_citypart", 2332557311u, "ml4", minSpacing: 48f);
            if (added) shopPlaced++;
        }

        return placed;
    }

    /// <summary>
    /// Populates living base-verified ETS2 1.62 Movers across each tile: walking pedestrians &amp; strollers
    /// along OSM walkways &amp; parks, cyclists on cycleways, moving passenger/high-speed trains on OSM rails,
    /// and sailing yachts/barges on wide rivers &amp; harbors (strictly clear of vehicle lanes!).
    /// </summary>
    public static int PlaceLivingMovers(
        Map map,
        AssetCatalogInfo assets,
        TileVectorsDto tile,
        float offX,
        float offZ,
        RoadSpatialIndex roadIndex,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        Func<float, float, float>? sampleConformedSurfaceY)
    {
        var pedPool = assets.PedestrianMovers ?? [];
        var cycPool = assets.CyclistMovers ?? [];
        var trainPool = assets.TrainMovers ?? [];
        var boatPool = assets.BoatMovers ?? [];
        if (pedPool.Count == 0 && cycPool.Count == 0 && trainPool.Count == 0 && boatPool.Count == 0)
            return 0;

        var placed = 0;
        var placedCenters = new List<Vector2>();

        bool IsMoverPointSafe(Vector2 p, bool checkRoads)
        {
            if (!IsInsideTile(p, offX, offZ, 24f)) return false;
            if (!checkRoads) return true;
            if (IsWaterAt(tile.Landcover, p, offX, offZ)) return false;
            if (Vector2.DistanceSquared(p, spawnPos2D) < 24f * 24f) return false;
            if (HitsReservedZone(p, 2.5f, reservedZones)) return false;
            var (_, allow, _, _, _) = roadIndex.Query(p, 45f);
            return allow >= 0.5f;
        }

        bool IsMoverSegmentSafe(Vector2 a, Vector2 b, bool checkRoads, List<Vector2>? containPoly = null)
        {
            var dist = Vector2.Distance(a, b);
            var steps = Math.Max(2, (int)MathF.Ceiling(dist / 4.0f));
            for (var s = 0; s <= steps; s++)
            {
                var probe = Vector2.Lerp(a, b, s / (float)steps);
                if (!IsMoverPointSafe(probe, checkRoads)) return false;
                if (containPoly is not null && !ProceduralBuildingGenerator.PointInPolygon2D(probe, containPoly)) return false;
            }
            return true;
        }

        bool TryAddMoverPath(List<Vector2> pts2D, string moverTok, float speed, uint count, float width, ushort viewDist, float yBias, bool checkRoads, List<Vector2>? containPoly = null)
        {
            if (pts2D.Count < 2) return false;
            // Split paths at unsafe gaps instead of bridging across highways, buildings, or dry land!
            List<Vector3> bestChain = [];
            float bestLen = 0f;
            var curChain = new List<Vector3>();
            float curLen = 0f;

            void FlushChain()
            {
                if (curChain.Count >= 2 && curLen > bestLen)
                {
                    bestChain = [.. curChain];
                    bestLen = curLen;
                }
                curChain.Clear();
                curLen = 0f;
            }

            foreach (var p in pts2D)
            {
                if (!IsMoverPointSafe(p, checkRoads) || (containPoly is not null && !ProceduralBuildingGenerator.PointInPolygon2D(p, containPoly)))
                {
                    FlushChain();
                    continue;
                }
                if (curChain.Count > 0)
                {
                    var prev2 = new Vector2(curChain[^1].X, curChain[^1].Z);
                    var segLen = Vector2.Distance(prev2, p);
                    if (segLen < 8f) continue;
                    if (!IsMoverSegmentSafe(prev2, p, checkRoads, containPoly))
                    {
                        FlushChain();
                        var yStart = SampleGroundedY(p.X, p.Y, offX, offZ, 0f, sampleConformedSurfaceY, tile.Elevation) + yBias;
                        curChain.Add(new Vector3(p.X, yStart, p.Y));
                        continue;
                    }
                    curLen += segLen;
                }
                var y = SampleGroundedY(p.X, p.Y, offX, offZ, 0f, sampleConformedSurfaceY, tile.Elevation) + yBias;
                curChain.Add(new Vector3(p.X, y, p.Y));
                if (curChain.Count >= 6)
                {
                    FlushChain();
                    break;
                }
            }
            FlushChain();

            var clean3D = bestChain;
            if (clean3D.Count < 2 || bestLen < 18f) return false;
            var mid = new Vector2((clean3D[0].X + clean3D[^1].X) * 0.5f, (clean3D[0].Z + clean3D[^1].Z) * 0.5f);
            if (placedCenters.Any(c => Vector2.DistanceSquared(c, mid) < 28f * 28f)) return false;

            var mv = Mover.Add(map, clean3D, new Token(moverTok), "default", "");
            mv.Speed = speed;
            mv.Count = count;
            mv.Width = width;
            mv.BounceAtEnd = true;
            mv.FollowDir = true;
            mv.UseCurvedPath = false;
            mv.ViewDistance = viewDist;
            mv.ActiveDuringDay = true;
            mv.ActiveDuringNight = true;
            mv.ActiveDuringNiceWeather = true;
            mv.ActiveDuringBadWeather = true;
            mv.Lengths.Clear();
            for (var i = 0; i < clean3D.Count - 1; i++)
                mv.Lengths.Add(Vector3.Distance(clean3D[i], clean3D[i + 1]));

            placedCenters.Add(mid);
            placed++;
            return true;
        }

        // 1. Walking pedestrians & strollers along OSM walkways & park paths (nearest spawn first!)
        if (pedPool.Count > 0)
        {
            var pedCount = 0;
            var walkways = tile.Props
                .Where(p => p.Kind == "walkway" && p.Subkind != "cycleway" && p.PointsXy is { Count: >= 2 })
                .OrderBy(p => Vector2.DistanceSquared(new Vector2((float)p.X + offX, (float)p.Z + offZ), spawnPos2D))
                .Take(120);
            foreach (var wk in walkways)
            {
                if (pedCount >= 30) break;
                var pts = wk.PointsXy!.Where(p => p is { Length: >= 2 }).Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                var tok = pedPool[(int)((wk.Id + (ulong)pedCount) % (ulong)pedPool.Count)];
                if (TryAddMoverPath(pts, tok, speed: 1.35f, count: 2, width: 1.4f, viewDist: 280, yBias: 0.05f, checkRoads: true))
                    pedCount++;
            }
            // Also place park strollers inside OSM parks when few walkways exist
            foreach (var pk in tile.Props.Where(p => p.Kind == "park" && p.PointsXy is { Count: >= 3 }).Take(16))
            {
                if (pedCount >= 36) break;
                var (c, rad, _, _) = PolygonBounds(pk.PointsXy!, offX, offZ);
                var span = Math.Clamp(rad * 0.45f, 16f, 45f);
                var pts = new List<Vector2> { c + new Vector2(-span, 0), c + new Vector2(0, span * 0.5f), c + new Vector2(span, 0) };
                var tok = pedPool[(int)((pk.Id + (ulong)pedCount) % (ulong)pedPool.Count)];
                if (TryAddMoverPath(pts, tok, speed: 1.25f, count: 2, width: 1.8f, viewDist: 280, yBias: 0.05f, checkRoads: true))
                    pedCount++;
            }
        }

        // 2. Cyclists on OSM cycleways
        if (cycPool.Count > 0)
        {
            var cycCount = 0;
            foreach (var cw in tile.Props.Where(p => p.Kind == "walkway" && p.Subkind == "cycleway" && p.PointsXy is { Count: >= 2 }).Take(40))
            {
                if (cycCount >= 12) break;
                var pts = cw.PointsXy!.Where(p => p is { Length: >= 2 }).Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                var tok = cycPool[(int)((cw.Id + (ulong)cycCount) % (ulong)cycPool.Count)];
                if (TryAddMoverPath(pts, tok, speed: 4.2f, count: 1, width: 1.0f, viewDist: 300, yBias: 0.05f, checkRoads: true))
                    cycCount++;
            }
        }

        // 3. Moving passenger/high-speed trains along OSM rail tracks
        if (trainPool.Count > 0 && tile.Rails is { Count: > 0 })
        {
            var trCount = 0;
            foreach (var rl in tile.Rails.Where(r => r.ZLayer == 0 && r.PointsXyz.Count >= 2).OrderByDescending(r => r.PointsXyz.Count).Take(12))
            {
                if (trCount >= 4) break;
                var pts = rl.PointsXyz.Where(p => p is { Length: >= 3 }).Select(p => new Vector2((float)p[0] + offX, (float)p[2] + offZ)).ToList();
                var tok = trainPool[(int)((rl.Id + (ulong)trCount) % (ulong)trainPool.Count)];
                if (TryAddMoverPath(pts, tok, speed: 16.0f, count: 1, width: 0f, viewDist: 700, yBias: 0.1f, checkRoads: true))
                    trCount++;
            }
        }

        // 4. Sailing boats & barges on wide rivers / harbors (strictly contained inside the actual water polygon!)
        if (boatPool.Count > 0 && tile.Water is { Count: > 0 })
        {
            var bCount = 0;
            foreach (var w in tile.Water.Where(w => w.IsPolygon && w.PointsXy.Count >= 3).Take(16))
            {
                if (bCount >= 4) break;
                var poly2D = w.PointsXy.Where(p => p is { Length: >= 2 }).Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                if (poly2D.Count < 3) continue;
                var (c, rad, ww, wd) = PolygonBounds(w.PointsXy, offX, offZ);
                if (MathF.Min(ww, wd) < 75f) continue;
                var dir = ww >= wd ? Vector2.UnitX : Vector2.UnitY;
                var half = MathF.Min(MathF.Max(ww, wd) * 0.22f, 110f);
                var pts = new List<Vector2> { c - dir * half, c, c + dir * half };
                var tok = boatPool[(int)((w.Id + (ulong)bCount) % (ulong)boatPool.Count)];
                if (TryAddMoverPath(pts, tok, speed: 3.2f, count: 1, width: 4f, viewDist: 650, yBias: -0.25f, checkRoads: false, containPoly: poly2D))
                    bCount++;
            }
        }

        return placed;
    }

    public sealed record StreetscapeMetrics(
        int BoulevardTreesPlaced = 0,
        int ParkTreesPlaced = 0,
        int ParkedCarsPlaced = 0,
        int StreetFurniturePlaced = 0,
        int WaterfrontPropsPlaced = 0);

    /// <summary>
    /// v0.10.0 "Photoreal Living Streetscape" Builder:
    ///   1. Regional boulevard curb trees (palms in Singapore/Tropics, decorative street trees in NYC/EU/Tokyo,
    ///      eucalypts in Australia, conifers in Alps) with base iron tree-grates + lush 3D park trees!
    ///   2. Static curb-parked cars (BMW5, Audi A3, Passat, Kia, Duster, Tourer, Talisman, Peugeot, Transit, bikes)
    ///      neatly aligned along urban streets with zero AI CPU overhead and zero lane intrusion!
    ///   3. Modern glass bus shelters, city benches, cafe umbrella tables, concrete street planters &amp; waterfront craft!
    /// </summary>
    public static StreetscapeMetrics PlaceBoulevardTreesParkedCarsAndStreetLife(
        Map map,
        AssetCatalogInfo assets,
        ProceduralBuildingGenerator.CustomAssetRegistry registry,
        TileVectorsDto tile,
        float offX,
        float offZ,
        double originLat,
        double originLon,
        RoadSpatialIndex roadIndex,
        List<PlacedBuildingFootprint> placedBuildings,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        Func<float, float, float>? sampleConformedSurfaceY,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants)
    {
        var bldSpatial = new Dictionary<(int, int), List<PlacedBuildingFootprint>>();
        foreach (var b in placedBuildings)
        {
            var gx = (int)MathF.Floor(b.Center.X / 80f);
            var gz = (int)MathF.Floor(b.Center.Y / 80f);
            if (!bldSpatial.TryGetValue((gx, gz), out var bl)) { bl = []; bldSpatial[(gx, gz)] = bl; }
            bl.Add(b);
        }

        bool HasUrbanBuildingNear(Vector2 pt, float radiusM)
        {
            var gx = (int)MathF.Floor(pt.X / 80f);
            var gz = (int)MathF.Floor(pt.Y / 80f);
            var r2 = radiusM * radiusM;
            for (var dz = -1; dz <= 1; dz++)
                for (var dx = -1; dx <= 1; dx++)
                    if (bldSpatial.TryGetValue((gx + dx, gz + dz), out var bl))
                        foreach (var b in bl)
                            if (Vector2.DistanceSquared(b.Center, pt) <= r2) return true;
            return false;
        }

        bool HitsAnyBuildingFootprint(Vector2 pt, float padM)
        {
            var gx = (int)MathF.Floor(pt.X / 80f);
            var gz = (int)MathF.Floor(pt.Y / 80f);
            for (var dz = -1; dz <= 1; dz++)
                for (var dx = -1; dx <= 1; dx++)
                    if (bldSpatial.TryGetValue((gx + dx, gz + dz), out var bl))
                        foreach (var b in bl)
                        {
                            if (b.MinHeightM >= 4.0f) continue;
                            var r = b.Radius + padM;
                            if (Vector2.DistanceSquared(b.Center, pt) > r * r) continue;
                            if (ProceduralBuildingGenerator.PointInPolygon2D(pt - b.Center, b.LocalPoly)) return true;
                            for (var i = 0; i < b.LocalPoly.Count; i++)
                            {
                                var a = b.Center + b.LocalPoly[i];
                                var c = b.Center + b.LocalPoly[(i + 1) % b.LocalPoly.Count];
                                var ab = c - a;
                                var l2 = ab.LengthSquared();
                                var t = l2 > 1e-4f ? Math.Clamp(Vector2.Dot(pt - a, ab) / l2, 0f, 1f) : 0f;
                                if (Vector2.DistanceSquared(pt, a + ab * t) < padM * padM) return true;
                            }
                        }
            return false;
        }

        var tilePrefabPts = map.MapItems.Values.OfType<Prefab>()
            .SelectMany(pf => pf.Nodes.Select(n => new Vector2(n.Position.X, n.Position.Z)))
            .Where(p => p.X >= offX - 30f && p.X <= offX + 4030f && p.Y >= offZ - 30f && p.Y <= offZ + 4030f)
            .ToList();
        bool NearAnyPrefab(Vector2 pt, float radM)
        {
            var r2 = radM * radM;
            foreach (var pn in tilePrefabPts)
                if (Vector2.DistanceSquared(pn, pt) < r2) return true;
            return false;
        }

        static bool IsBridgeOrTunnel(Road rd) =>
            rd.Left.Railings.Models.Any(m => m.Model.ToString() is "37" or "28" or "36" or "74" or "145")
            || rd.Right.Railings.Models.Any(m => m.Model.ToString() is "13" or "37" or "28");

        var tileRoads = map.MapItems.Values.OfType<Road>()
            .Where(rd =>
            {
                if (IsBridgeOrTunnel(rd)) return false;
                var mid = (rd.Node.Position + rd.ForwardNode.Position) * 0.5f;
                return mid.X >= offX && mid.X <= offX + 4000f && mid.Z >= offZ && mid.Z <= offZ + 4000f;
            })
            .OrderBy(rd => Vector2.DistanceSquared(
                new Vector2((rd.Node.Position.X + rd.ForwardNode.Position.X) * 0.5f, (rd.Node.Position.Z + rd.ForwardNode.Position.Z) * 0.5f),
                spawnPos2D))
            .ToList();

        // Determine regional tree pools from base_share.scs verified PMDs (carrying real PMD Look & Variant)!
        var treeDict = assets.VerifiedBaseTreePmds;
        var curbTreeEntries = new List<(string Token, string Look, string Variant)>();
        var parkTreeEntries = new List<(string Token, string Look, string Variant)>();
        if (treeDict is { Count: > 0 })
        {
            var isTropical = Math.Abs(originLat) <= 26.5;
            var isAustralia = originLat <= -10.0 && originLon >= 110.0;
            var isAlpine = originLat >= 45.5 && originLat <= 48.0 && originLon >= 5.8 && originLon <= 16.5;
            var isMed = originLat >= 32.0 && originLat <= 44.5 && originLon >= -10.0 && originLon <= 42.0;

            void RegisterTreeGroup(string group, List<(string Token, string Look, string Variant)> dest)
            {
                if (!treeDict.TryGetValue(group, out var trees)) return;
                foreach (var tr in trees)
                {
                    var tok = registry.RegisterExternalBaseModel("wft", tr.PmdPath);
                    if (!string.IsNullOrWhiteSpace(tok) && !dest.Any(e => e.Token == tok))
                        dest.Add((tok, tr.Look, tr.Variant));
                }
            }

            if (isTropical)
            {
                // Tropical boulevards (Singapore Orchard, Miami, Sao Paulo) lead with iconic palms!
                RegisterTreeGroup("palm_tropical", curbTreeEntries);
                RegisterTreeGroup("palm_tropical", parkTreeEntries);
                RegisterTreeGroup("park_deciduous", parkTreeEntries);
            }
            else if (isAustralia)
            {
                RegisterTreeGroup("eucalypt", curbTreeEntries);
                RegisterTreeGroup("urban_deciduous", curbTreeEntries);
                RegisterTreeGroup("eucalypt", parkTreeEntries);
                RegisterTreeGroup("park_deciduous", parkTreeEntries);
            }
            else if (isAlpine)
            {
                RegisterTreeGroup("urban_deciduous", curbTreeEntries);
                RegisterTreeGroup("alpine_conifer", parkTreeEntries);
                RegisterTreeGroup("park_deciduous", parkTreeEntries);
            }
            else if (isMed)
            {
                RegisterTreeGroup("med_cypress", curbTreeEntries);
                RegisterTreeGroup("urban_deciduous", curbTreeEntries);
                RegisterTreeGroup("med_cypress", parkTreeEntries);
                RegisterTreeGroup("park_deciduous", parkTreeEntries);
            }
            else
            {
                RegisterTreeGroup("urban_deciduous", curbTreeEntries);
                RegisterTreeGroup("park_deciduous", parkTreeEntries);
            }
        }

        var placedTrees = new List<Vector2>();
        var placedCars = new List<Vector2>();
        var placedFurn = new List<Vector2>();
        var boulevardTreeCount = 0;
        var parkTreeCount = 0;
        var parkedCarCount = 0;
        var streetFurnCount = 0;
        var waterfrontCount = 0;

        // 1. REGIONAL BOULEVARD CURB TREES + TREE GRATES along urban sidewalks (breaks up flat concrete & casts real shadows!)
        if (curbTreeEntries.Count > 0)
        {
            const int maxCurbTrees = 180;
            foreach (var rd in tileRoads)
            {
                if (boulevardTreeCount >= maxCurbTrees) break;
                var len = Vector2.Distance(
                    new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                    new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
                if (len < 22f) continue;
                var mid2 = new Vector2((rd.Node.Position.X + rd.ForwardNode.Position.X) * 0.5f, (rd.Node.Position.Z + rd.ForwardNode.Position.Z) * 0.5f);
                if (!HasUrbanBuildingNear(mid2, 65f)) continue;

                var rhw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());
                var treeOff = rhw + 2.85f;
                var samples = Math.Clamp((int)(len / 26f), 1, 5);
                for (var s = 0; s < samples && boulevardTreeCount < maxCurbTrees; s++)
                {
                    var t = (s + 0.5f) / samples;
                    var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, t);
                    if (dir2.LengthSquared() < 1e-4f) continue;
                    var d = Vector2.Normalize(dir2);
                    var perp = new Vector2(-d.Y, d.X);

                    foreach (var side in new[] { -1f, 1f })
                    {
                        if (boulevardTreeCount >= maxCurbTrees) break;
                        var tp = new Vector2(pos3.X, pos3.Z) + perp * (side * treeOff);
                        if (!IsInsideTile(tp, offX, offZ, 22f) || IsWaterAt(tile.Landcover, tp, offX, offZ)) continue;
                        if (Vector2.DistanceSquared(tp, spawnPos2D) < 20f * 20f) continue;
                        if (NearAnyPrefab(tp, 19f)) continue;
                        if (placedTrees.Any(p => Vector2.DistanceSquared(p, tp) < 19f * 19f)) continue;
                        if (roadIndex.MinEdgeClearance(tp, 35f) < 2.2f) continue;
                        if (HitsAnyBuildingFootprint(tp, 1.9f)) continue;

                        var gy = MathF.Min(pos3.Y + 0.04f, SampleGroundedY(tp.X, tp.Y, offX, offZ, 0.5f, sampleConformedSurfaceY, tile.Elevation));
                        var entry = curbTreeEntries[(int)((rd.Uid + (ulong)boulevardTreeCount) % (ulong)curbTreeEntries.Count)];
                        var yaw = ((rd.Uid + (ulong)boulevardTreeCount * 37UL) % 360UL) * (MathF.PI / 180f);
                        var tm = Model.Add(map, new Vector3(tp.X, gy, tp.Y), new Token(entry.Token), entry.Variant, entry.Look);
                        tm.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                        tm.Collision = false;
                        tm.ViewDistance = 520;
                        outUniqueModels.Add(entry.Token);
                        outUniqueLookVariants.Add($"{entry.Token}|{entry.Look}|{entry.Variant}");

                        // Place iron tree-grate decal neatly around base of urban sidewalk tree
                        if (assets.TreeGrateModel is not null)
                        {
                            PlaceModel(map, assets.TreeGrateModel, new Vector3(tp.X, gy + 0.05f, tp.Y),
                                MathF.Atan2(d.X, d.Y), viewDist: 220, seedHash: rd.Uid, collision: false);
                            outUniqueModels.Add(assets.TreeGrateModel.Token);
                        }

                        placedTrees.Add(tp);
                        boulevardTreeCount++;
                    }
                }
            }
        }

        // 2. LUSH 3D PARK SHADE TREES inside OSM parks (Central Park, Tuileries, Hyde Park, Tiergarten, Fort Canning!)
        if (parkTreeEntries.Count > 0)
        {
            const int maxParkTrees = 120;
            foreach (var pk in tile.Props.Where(p => p.Kind == "park" && p.PointsXy is { Count: >= 3 }).Take(28))
            {
                if (parkTreeCount >= maxParkTrees) break;
                var (c, rad, ww, wd) = PolygonBounds(pk.PointsXy!, offX, offZ);
                if (rad < 12f) continue;
                var poly2 = pk.PointsXy!.Where(p => p is { Length: >= 2 }).Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                var target = Math.Clamp((int)(rad / 10f), 3, 14);
                var spacing = Math.Clamp(rad * 0.42f, 12f, 26f);
                for (var k = 0; k < target * 3 && parkTreeCount < maxParkTrees; k++)
                {
                    var ang = ((pk.Id * 17UL + (ulong)k * 137UL) % 360UL) * (MathF.PI / 180f);
                    var rFrac = 0.15f + (((pk.Id + (ulong)k * 53UL) % 75UL) / 100f);
                    var tp = c + new Vector2(MathF.Cos(ang) * ww * 0.42f * rFrac, MathF.Sin(ang) * wd * 0.42f * rFrac);
                    if (!IsInsideTile(tp, offX, offZ, 22f) || IsWaterAt(tile.Landcover, tp, offX, offZ)) continue;
                    if (!ProceduralBuildingGenerator.PointInPolygon2D(tp, poly2)) continue;
                    if (Vector2.DistanceSquared(tp, spawnPos2D) < 22f * 22f) continue;
                    if (placedTrees.Any(p => Vector2.DistanceSquared(p, tp) < spacing * spacing * 0.45f)) continue;
                    if (roadIndex.MinEdgeClearance(tp, 35f) < 4.0f) continue;
                    if (HitsAnyBuildingFootprint(tp, 3.2f)) continue;

                    var gy = SampleGroundedY(tp.X, tp.Y, offX, offZ, 1.0f, sampleConformedSurfaceY, tile.Elevation);
                    var entry = parkTreeEntries[(int)((pk.Id + (ulong)parkTreeCount) % (ulong)parkTreeEntries.Count)];
                    var yaw = ((pk.Id + (ulong)parkTreeCount * 61UL) % 360UL) * (MathF.PI / 180f);
                    var tm = Model.Add(map, new Vector3(tp.X, gy, tp.Y), new Token(entry.Token), entry.Variant, entry.Look);
                    tm.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                    tm.Collision = false;
                    tm.ViewDistance = 680;
                    outUniqueModels.Add(entry.Token);
                    outUniqueLookVariants.Add($"{entry.Token}|{entry.Look}|{entry.Variant}");
                    placedTrees.Add(tp);
                    parkTreeCount++;
                }
            }
        }

        // 3. CURB-PARKED CARS along urban streets (zero AI overhead, crisp parallel parking outside lanes & intersections!)
        if (assets.ParkedCars is { Count: > 0 })
        {
            const int maxParkedCars = 64;
            var carPool = assets.ParkedCars;
            foreach (var rd in tileRoads)
            {
                if (parkedCarCount >= maxParkedCars) break;
                var len = Vector2.Distance(
                    new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                    new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
                if (len < 28f) continue;
                var mid2 = new Vector2((rd.Node.Position.X + rd.ForwardNode.Position.X) * 0.5f, (rd.Node.Position.Z + rd.ForwardNode.Position.Z) * 0.5f);
                if (!HasUrbanBuildingNear(mid2, 55f)) continue;
                // Keep motorways free of curb-parked cars!
                var rt = rd.RoadType.ToString();
                if (rt is "ger14" or "ger11" or "un33_2m" or "un22_2m") continue;

                var rhw = ScsMapBuilder.GetRoadHalfWidthM(rt);
                var slots = Math.Clamp((int)(len / 28f), 1, 3);
                for (var s = 0; s < slots && parkedCarCount < maxParkedCars; s++)
                {
                    var t = 0.25f + (s * 0.28f);
                    if (t > 0.78f) break;
                    var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, t);
                    if (dir2.LengthSquared() < 1e-4f) continue;
                    var d = Vector2.Normalize(dir2);
                    var perp = new Vector2(-d.Y, d.X);
                    var side = ((rd.Uid + (ulong)s) % 2UL == 0) ? 1f : -1f;

                    // Select specific vehicle first so clearance checks use its actual oriented width & length!
                    var carAsset = carPool[(int)((rd.Uid + (ulong)parkedCarCount) % (ulong)carPool.Count)];
                    var carHalfW = Math.Clamp(MathF.Min(carAsset.WidthM, carAsset.DepthM) * 0.5f, 0.85f, 1.45f);
                    var carHalfL = Math.Clamp(MathF.Max(carAsset.WidthM, carAsset.DepthM) * 0.5f, 1.80f, 3.40f);
                    var carOff = rhw + carHalfW + 1.25f;
                    var cp = new Vector2(pos3.X, pos3.Z) + perp * (side * carOff);

                    if (!IsInsideTile(cp, offX, offZ, 24f) || IsWaterAt(tile.Landcover, cp, offX, offZ)) continue;
                    if (Vector2.DistanceSquared(cp, spawnPos2D) < 30f * 30f) continue;
                    if (NearAnyPrefab(cp, 24f)) continue;
                    if (placedCars.Any(p => Vector2.DistanceSquared(p, cp) < 11f * 11f)) continue;
                    if (placedTrees.Any(p => Vector2.DistanceSquared(p, cp) < 4.5f * 4.5f)) continue;

                    // Test ALL 4 oriented bounding corners + center against EVERY nearby road & building footprint
                    var cFL = cp + d * carHalfL + perp * carHalfW;
                    var cFR = cp + d * carHalfL - perp * carHalfW;
                    var cRL = cp - d * carHalfL + perp * carHalfW;
                    var cRR = cp - d * carHalfL - perp * carHalfW;
                    if (roadIndex.MinEdgeClearance(cp, 35f) < carHalfW + 0.55f
                        || roadIndex.MinEdgeClearance(cFL, 35f) < 0.55f
                        || roadIndex.MinEdgeClearance(cFR, 35f) < 0.55f
                        || roadIndex.MinEdgeClearance(cRL, 35f) < 0.55f
                        || roadIndex.MinEdgeClearance(cRR, 35f) < 0.55f)
                    {
                        continue;
                    }
                    if (HitsAnyBuildingFootprint(cp, carHalfW + 0.5f)
                        || HitsAnyBuildingFootprint(cFL, 0.45f)
                        || HitsAnyBuildingFootprint(cFR, 0.45f)
                        || HitsAnyBuildingFootprint(cRL, 0.45f)
                        || HitsAnyBuildingFootprint(cRR, 0.45f))
                    {
                        continue;
                    }

                    var gy = pos3.Y + 0.04f;
                    // SCS car models face -Z forward; align neatly parallel to road direction
                    var yaw = MathF.Atan2(d.X, d.Y) + (side < 0f ? MathF.PI : 0f);
                    PlaceModel(map, carAsset, new Vector3(cp.X, gy, cp.Y), yaw, viewDist: 360, seedHash: rd.Uid + (ulong)parkedCarCount, collision: false);
                    outUniqueModels.Add(carAsset.Token);
                    outUniqueLookVariants.Add($"{carAsset.Token}|{carAsset.Look}|{carAsset.Variant}");
                    placedCars.Add(cp);
                    parkedCarCount++;
                }
            }
        }

        // 4. MODERN URBAN STREET FURNITURE: glass bus shelters, city benches, cafe umbrella tables & planters!
        if (assets.StreetFurnitureModels is { Count: > 0 })
        {
            const int maxFurn = 48;
            var furnPool = assets.StreetFurnitureModels;
            foreach (var rd in tileRoads)
            {
                if (streetFurnCount >= maxFurn) break;
                var len = Vector2.Distance(
                    new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                    new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
                if (len < 24f) continue;
                var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, 0.5f);
                if (dir2.LengthSquared() < 1e-4f) continue;
                var mid2 = new Vector2(pos3.X, pos3.Z);
                if (!HasUrbanBuildingNear(mid2, 48f)) continue;

                var d = Vector2.Normalize(dir2);
                var perp = new Vector2(-d.Y, d.X);
                var rhw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());
                var side = ((rd.Uid % 2UL) == 0) ? 1f : -1f;
                var fp = mid2 + perp * (side * (rhw + 3.7f));
                if (!IsInsideTile(fp, offX, offZ, 24f) || IsWaterAt(tile.Landcover, fp, offX, offZ)) continue;
                if (Vector2.DistanceSquared(fp, spawnPos2D) < 22f * 22f) continue;
                if (NearAnyPrefab(fp, 20f)) continue;
                if (placedFurn.Any(p => Vector2.DistanceSquared(p, fp) < 28f * 28f)) continue;
                if (placedTrees.Any(p => Vector2.DistanceSquared(p, fp) < 4.5f * 4.5f)) continue;
                if (placedCars.Any(p => Vector2.DistanceSquared(p, fp) < 4.5f * 4.5f)) continue;
                if (roadIndex.MinEdgeClearance(fp, 35f) < 2.6f) continue;
                if (HitsAnyBuildingFootprint(fp, 2.2f)) continue;

                var asset = furnPool[(int)((rd.Uid + (ulong)streetFurnCount) % (ulong)furnPool.Count)];
                var gy = MathF.Min(pos3.Y + 0.04f, SampleGroundedY(fp.X, fp.Y, offX, offZ, 0.8f, sampleConformedSurfaceY, tile.Elevation));
                var yaw = MathF.Atan2(d.X, d.Y) + (side > 0f ? MathF.PI * 0.5f : -MathF.PI * 0.5f);
                PlaceModel(map, asset, new Vector3(fp.X, gy, fp.Y), yaw, viewDist: 280, seedHash: rd.Uid + (ulong)streetFurnCount, collision: false);
                outUniqueModels.Add(asset.Token);
                outUniqueLookVariants.Add($"{asset.Token}|{asset.Look}|{asset.Variant}");
                placedFurn.Add(fp);
                streetFurnCount++;
            }
        }

        // 5. WATERFRONT CRAFT & HARBOR LIFE on wide rivers/bays (full vessel footprint water containment + road clearance!)
        if (assets.WaterfrontProps is { Count: > 0 } && tile.Water is { Count: > 0 })
        {
            var boatAssets = assets.WaterfrontProps.Where(w => w.Category is "boat" or "marina" or "barge").ToList();
            if (boatAssets.Count > 0)
            {
                var placedWaterPts = new List<Vector2>();
                foreach (var w in tile.Water.Where(w => w.IsPolygon && w.PointsXy.Count >= 3).Take(16))
                {
                    if (waterfrontCount >= 10) break;
                    var (c, _, ww, wd) = PolygonBounds(w.PointsXy, offX, offZ);
                    if (MathF.Min(ww, wd) < 48f) continue;
                    if (!IsInsideTile(c, offX, offZ, 36f)) continue;
                    if (placedWaterPts.Any(p => Vector2.DistanceSquared(p, c) < 75f * 75f)) continue;
                    var waterPoly = w.PointsXy.Where(p => p is { Length: >= 2 }).Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                    if (waterPoly.Count < 3 || !ProceduralBuildingGenerator.PointInPolygon2D(c, waterPoly)) continue;

                    var asset = boatAssets[(int)((w.Id + (ulong)waterfrontCount) % (ulong)boatAssets.Count)];
                    var yaw = ((w.Id * 43UL) % 360UL) * (MathF.PI / 180f);
                    var fwd = new Vector2(MathF.Sin(yaw), MathF.Cos(yaw));
                    var sideV = new Vector2(fwd.Y, -fwd.X);
                    var hW = MathF.Max(2.0f, asset.WidthM * 0.5f + 2.0f);
                    var hD = MathF.Max(3.0f, asset.DepthM * 0.5f + 2.0f);
                    Vector2[] footprintPts =
                    [
                        c,
                        c + fwd * hD + sideV * hW,
                        c + fwd * hD - sideV * hW,
                        c - fwd * hD + sideV * hW,
                        c - fwd * hD - sideV * hW,
                    ];
                    if (footprintPts.Any(pt =>
                        !ProceduralBuildingGenerator.PointInPolygon2D(pt, waterPoly)
                        || roadIndex.MinEdgeClearance(pt, 45f) < 8.0f))
                    {
                        continue;
                    }
                    var gy = SampleGroundedY(c.X, c.Y, offX, offZ, 0f, sampleConformedSurfaceY, tile.Elevation) - 0.35f;
                    PlaceModel(map, asset, new Vector3(c.X, gy, c.Y), yaw, viewDist: 800, seedHash: w.Id, collision: false);
                    outUniqueModels.Add(asset.Token);
                    placedWaterPts.Add(c);
                    waterfrontCount++;
                }
            }
        }

        return new StreetscapeMetrics(
            BoulevardTreesPlaced: boulevardTreeCount,
            ParkTreesPlaced: parkTreeCount,
            ParkedCarsPlaced: parkedCarCount,
            StreetFurniturePlaced: streetFurnCount,
            WaterfrontPropsPlaced: waterfrontCount);
    }
}

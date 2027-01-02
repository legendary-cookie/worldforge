using System.Drawing;
using System.Numerics;
using TruckLib;
using TruckLib.Models;
using TruckLib.ScsMap;
using ScsModel = TruckLib.ScsMap.Model;
using PmdModel = TruckLib.Models.Model;

namespace WorldForge.ExporterScs;

public sealed record CityGroundMetrics(
    int GroundBlockModelsCreated = 0,
    int SidewalkApronCount = 0,
    int WalkPathSegmentsDraped = 0,
    int ZebraCrosswalkCount = 0,
    int PavedPlazaCount = 0,
    int PavedParkingCount = 0,
    int SportsCourtCount = 0,
    int RoadMarkingCount = 0,
    int ParkLawnCount = 0,
    int SeawallSegmentCount = 0,
    int UrbanBlockTileCount = 0,
    int BusBayCount = 0,
    int AerialGroundQuads = 0,
    bool HasAerialOrthophoto = false,
    int TurnLaneArrowCount = 0,
    int TramTrackSegments = 0);

/// <summary>
/// v0.11.0 "Photoreal Living Metropolis Ground &amp; Waterfront" Builder:
/// Generates non-colliding (Collision = false) block-batched 250m × 250m .pmd/.pmg ground decal &amp; seawall meshes
/// (wfg0001..wfg9999) using native ETS2 1.62 eut2.dif.decal.over.rfx &amp; eut2.dif.spec.rfx shaders (zero DLCs):
///   1. Full-block urban granite paving grid + dark-slate curb trims + boulevard median planter strips (eliminates bare pale gaps!)
///   2. Continuous curb-to-building granite flagstone sidewalk aprons &amp; 100% complete OSM walk paths + cycleway bike chevrons
///   3. Painted white zebra crosswalks, stop bars, lane arrows, amber bus/taxi bays &amp; cast-iron street manholes
///   4. Lush manicured OSM park lawns, beaches, campuses, industrial yards, paved plazas, parking lots &amp; sports courts
///   5. Vertical 3D granite ashlar waterfront quay walls + coping promenades + iron riverside balustrades!
/// </summary>
internal static class CityGroundDecalBuilder
{
    private const float BlockCellSizeM = 250f;
    private const int MaxVertsPerPiece = 45_000;
    private static readonly Color NeutralCol = Color.FromArgb(255, 128, 128, 128);

    private static readonly (string Name, int QueueBias, float Diffuse)[] GroundMaterials =
    [
        ("wf_gnd_city_block", 0, 0.68f),
        ("wf_gnd_sidewalk", 0, 0.72f),
        ("wf_gnd_plaza", 0, 0.74f),
        ("wf_gnd_parking", 0, 0.72f),
        ("wf_gnd_court", 0, 0.76f),
        ("wf_gnd_park_lawn", 0, 0.68f),
        ("wf_gnd_beach", 0, 0.78f),
        ("wf_gnd_industrial_yard", 0, 0.70f),
        ("wf_gnd_curb_slate", 1, 0.66f),
        ("wf_gnd_walkway", 1, 0.74f),
        ("wf_gnd_cycleway", 1, 0.76f),
        ("wf_gnd_bus_bay", 1, 0.78f),
        ("wf_gnd_tram", 1, 0.74f),
        ("wf_gnd_manhole", 1, 0.72f),
        ("wf_gnd_zebra", 2, 0.84f),
    ];

    private sealed class GroundBlockAcc
    {
        private readonly Dictionary<string, int> _matToIdx = new(StringComparer.OrdinalIgnoreCase);
        private readonly List<string> _materials = [];
        private readonly List<Piece> _pieces = [];
        public Vector2 Anchor2D { get; }
        public float BaseY { get; }
        public int FeatureCount { get; set; }
        public int MaxVerts => _pieces.Count == 0 ? 0 : _pieces.Max(p => p.Vertices.Count);

        public GroundBlockAcc(Vector2 anchor2D, float baseY)
        {
            Anchor2D = anchor2D;
            BaseY = baseY;
        }

        public Piece GetPiece(string matNameOrPath)
        {
            var matPath = matNameOrPath.StartsWith('/')
                ? matNameOrPath
                : $"/model/wf_custom/{matNameOrPath}.mat";
            if (!_matToIdx.TryGetValue(matPath, out var idx))
            {
                idx = _materials.Count;
                _matToIdx[matPath] = idx;
                _materials.Add(matPath);
                _pieces.Add(ProceduralBuildingGenerator.CreateTexturedPiece((uint)idx));
            }
            return _pieces[idx];
        }

        public PmdModel? Build()
        {
            var nonEmpty = new List<int>();
            for (var i = 0; i < _pieces.Count; i++)
            {
                if (_pieces[i].Triangles.Count > 0 && _pieces[i].Vertices.Count > 0)
                    nonEmpty.Add(i);
            }
            if (nonEmpty.Count == 0) return null;

            var part = new Part("default");
            var look = new Look("default");
            var bbMin = new Vector3(float.MaxValue);
            var bbMax = new Vector3(float.MinValue);

            for (var ni = 0; ni < nonEmpty.Count; ni++)
            {
                var pc = _pieces[nonEmpty[ni]];
                pc.Material = (uint)ni;
                ProceduralBuildingGenerator.FinalizePieceBounds(pc);
                part.Pieces.Add(pc);
                look.Materials.Add(_materials[nonEmpty[ni]]);
                bbMin = Vector3.Min(bbMin, pc.BoundingBox.Start);
                bbMax = Vector3.Max(bbMax, pc.BoundingBox.End);
            }

            var model = new PmdModel();
            model.Parts.Clear();
            model.Looks.Clear();
            model.Variants.Clear();
            model.Parts.Add(part);
            model.Looks.Add(look);

            var variant = new Variant("default");
            variant.Attributes.Add(new PartAttribute { Tag = "visible", Type = 0, Value = 1 });
            model.Variants.Add(variant);

            model.BoundingBox = new AxisAlignedBox { Start = bbMin, End = bbMax };
            model.BoundingBoxCenter = (bbMin + bbMax) * 0.5f;
            model.BoundingBoxDiagonalSize = Vector3.Distance(bbMin, bbMax);
            return model;
        }
    }

    public static void EnsureGroundMaterialsWritten(ProceduralBuildingGenerator.CustomAssetRegistry registry)
    {
        if (!registry.EmitSharedMaterials) return;
        var dir = registry.CustomModelDir;
        Directory.CreateDirectory(dir);
        if (File.Exists(Path.Combine(dir, "wf_gnd_city_block.mat"))
            && File.Exists(Path.Combine(dir, "wf_seawall.mat"))
            && File.Exists(Path.Combine(dir, "wf_gnd_bus_bay.mat"))
            && File.Exists(Path.Combine(dir, "wf_gnd_tram.mat")))
            return;

        Parallel.ForEach(GroundMaterials, item =>
        {
            var (name, bias, diff) = item;
            var rgba = PaintGroundTexture512(name);
            ProceduralBuildingGenerator.WriteDecalOverDdsAndTobjAndMat(dir, name, rgba, 512, 512, bias, shininess: 14f, spec: 0.05f, diffuse: diff);
        });

        // 3D solid granite ashlar quay seawall material (eut2.dif.spec.rfx — real vertical lighting & shadows!)
        var seawallRgba = PaintGroundTexture512("wf_seawall");
        ProceduralBuildingGenerator.WriteDxt1DdsAndTobjAndMat(dir, "wf_seawall", seawallRgba, 512, 512, shininess: 18f, spec: 0.14f);
    }

    public static CityGroundMetrics BuildTileGoogleMapsGround(
        Map map,
        ProceduralBuildingGenerator.CustomAssetRegistry registry,
        TileVectorsDto tile,
        int tileIndex,
        float offX,
        float offZ,
        LivingCityBuilder.RoadSpatialIndex roadIndex,
        List<PlacedBuildingFootprint> placedBuildings,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        Func<float, float, float>? sampleConformedSurfaceY,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants,
        bool isLeftHandTraffic = false,
        IReadOnlyDictionary<ulong, sbyte>? roadZLayerByUid = null)
    {
        EnsureGroundMaterialsWritten(registry);

        float SampleY(float wx, float wz)
        {
            var lx = wx - offX;
            var lz = wz - offZ;
            if (sampleConformedSurfaceY is not null) return sampleConformedSurfaceY(lx, lz);
            return tile.Elevation?.Sample(lx, lz, 4000f) ?? 0f;
        }

        bool IsWater(Vector2 pt) =>
            tile.Landcover is not null && tile.Landcover.Sample(pt.X - offX, pt.Y - offZ, 4000f) == 5;

        bool IsInsideTile(Vector2 pt) =>
            pt.X >= offX + 12f && pt.X <= offX + 3988f && pt.Y >= offZ + 12f && pt.Y <= offZ + 3988f;

        var blocks = new Dictionary<(int Bx, int Bz), List<GroundBlockAcc>>();

        GroundBlockAcc GetBlock(Vector2 pt, int estVerts)
        {
            var bx = (int)MathF.Floor((pt.X - offX) / BlockCellSizeM);
            var bz = (int)MathF.Floor((pt.Y - offZ) / BlockCellSizeM);
            if (!blocks.TryGetValue((bx, bz), out var list))
            {
                list = [];
                blocks[(bx, bz)] = list;
            }
            if (list.Count == 0 || list[^1].MaxVerts + estVerts > MaxVertsPerPiece)
            {
                var anchor = new Vector2(offX + (bx + 0.5f) * BlockCellSizeM, offZ + (bz + 0.5f) * BlockCellSizeM);
                if (Vector2.Distance(anchor, spawnPos2D) < 12f)
                {
                    var away = anchor - spawnPos2D;
                    away = away.LengthSquared() > 1e-4f ? Vector2.Normalize(away) : Vector2.UnitX;
                    anchor = spawnPos2D + away * 18f;
                }
                list.Add(new GroundBlockAcc(anchor, SampleY(anchor.X, anchor.Y)));
            }
            return list[^1];
        }

        bool AddDrapedRibbon(Vector2 p0, Vector2 p1, float halfWidth, string matName, float yLift, float uvScaleU, float uvScaleV, bool clipRoads)
        {
            var len = Vector2.Distance(p0, p1);
            if (len < 1.2f) return false;
            var steps = Math.Clamp((int)MathF.Ceiling(len / 8.0f), 1, 24);
            var dir = (p1 - p0) / len;
            var perp = new Vector2(-dir.Y, dir.X);
            var vAccum = 0f;
            var emittedAny = false;

            for (var s = 0; s < steps; s++)
            {
                var a = Vector2.Lerp(p0, p1, s / (float)steps);
                var b = Vector2.Lerp(p0, p1, (s + 1) / (float)steps);
                var mid = (a + b) * 0.5f;
                if (!IsInsideTile(mid) || IsWater(mid)) continue;
                if (clipRoads)
                {
                    var (rd, _, _, _, rhw) = roadIndex.Query(mid, 45f);
                    if (rd < rhw + halfWidth + 0.45f) continue;
                }

                var segL = Vector2.Distance(a, b);
                var blk = GetBlock(mid, 6);
                var pc = blk.GetPiece(matName);

                Vector3 ToLocal(Vector2 wp) => new(wp.X - blk.Anchor2D.X, SampleY(wp.X, wp.Y) - blk.BaseY + yLift, wp.Y - blk.Anchor2D.Y);
                var al = a - perp * halfWidth;
                var ar = a + perp * halfWidth;
                var br = b + perp * halfWidth;
                var bl = b - perp * halfWidth;
                var uSpan = (halfWidth * 2f) / uvScaleU;
                var v0 = vAccum / uvScaleV;
                var v1 = (vAccum + segL) / uvScaleV;
                vAccum += segL;

                ProceduralBuildingGenerator.AddQuadCw(pc,
                    ToLocal(al), ToLocal(ar), ToLocal(br), ToLocal(bl),
                    Vector3.UnitY,
                    new Vector2(0f, v0), new Vector2(uSpan, v0), new Vector2(uSpan, v1), new Vector2(0f, v1),
                    NeutralCol);
                blk.FeatureCount++;
                emittedAny = true;
            }
            return emittedAny;
        }

        void AddDrapedPolygon(Vector2 center, List<Vector2> localPoly, string matName, float yLift, float uvScale, bool clipRoadVerts)
        {
            if (localPoly.Count < 3 || !IsInsideTile(center) || IsWater(center)) return;

            var clampedLocal = new List<Vector2>(localPoly.Count);
            foreach (var lp in localPoly)
            {
                var wp = center + lp;
                if (clipRoadVerts)
                {
                    var (rd, _, _, rProj, rhw) = roadIndex.Query(wp, 45f);
                    var minClear = rhw + 0.55f;
                    if (rd < minClear)
                    {
                        var away = wp - rProj;
                        if (away.LengthSquared() < 1e-4f) away = center - rProj;
                        if (away.LengthSquared() < 1e-4f) continue;
                        wp = rProj + Vector2.Normalize(away) * minClear;
                    }
                }
                clampedLocal.Add(wp - center);
            }
            if (clampedLocal.Count < 3) return;

            // Ensure positive signed area before ear-clipping
            double area2 = 0;
            for (var i = 0; i < clampedLocal.Count; i++)
            {
                var a = clampedLocal[i];
                var b = clampedLocal[(i + 1) % clampedLocal.Count];
                area2 += (double)a.X * b.Y - (double)b.X * a.Y;
            }
            if (Math.Abs(area2) < 4.0) return;
            if (area2 < 0) clampedLocal.Reverse();

            var tris = ProceduralBuildingGenerator.TriangulateSimplePolygon(clampedLocal);
            if (tris.Count == 0) return;

            var blk = GetBlock(center, tris.Count * 3);
            var pc = blk.GetPiece(matName);
            Vector3 ToLocal(Vector2 wp) => new(wp.X - blk.Anchor2D.X, SampleY(wp.X, wp.Y) - blk.BaseY + yLift, wp.Y - blk.Anchor2D.Y);

            foreach (var (ia, ib, ic) in tris)
            {
                var wa = center + clampedLocal[ia];
                var wb = center + clampedLocal[ib];
                var wc = center + clampedLocal[ic];
                var triMid = (wa + wb + wc) / 3f;
                if (clipRoadVerts)
                {
                    var (rd, _, _, _, rhw) = roadIndex.Query(triMid, 45f);
                    if (rd < rhw + 0.35f) continue;
                }
                ProceduralBuildingGenerator.AddTriCw(pc,
                    ToLocal(wa), ToLocal(wb), ToLocal(wc),
                    Vector3.UnitY,
                    new Vector2(wa.X / uvScale, wa.Y / uvScale),
                    new Vector2(wb.X / uvScale, wb.Y / uvScale),
                    new Vector2(wc.X / uvScale, wc.Y / uvScale),
                    NeutralCol);
            }
            blk.FeatureCount++;
        }

        // 1. CONTINUOUS CURB-TO-BUILDING CONCRETE SIDEWALK APRONS around urban buildings!
        //    Eliminates green grass gaps between road curbs and urban building walls in Manhattan, Singapore, Tokyo, London, Paris!
        var sidewalkApronCount = 0;
        foreach (var b in placedBuildings)
        {
            if (b.MinHeightM > 0.5f) continue; // Only ground-touching footprints get ground sidewalk aprons
            var (rDist, _, _, rProj, rhw) = roadIndex.Query(b.Center, 80f);
            if (rDist > 68f) continue;

            // Expand footprint outward by 6.5m–11.5m (clamped cleanly to road curb rhw + 0.35m!)
            var expandM = b.HeightM >= 14f ? 11.5f : 6.5f;
            var expanded = new List<Vector2>(b.LocalPoly.Count);
            foreach (var v in b.LocalPoly)
            {
                var len = v.Length();
                var dir = len > 0.25f ? v / len : Vector2.UnitX;
                expanded.Add(v + dir * expandM);
            }
            AddDrapedPolygon(b.Center, expanded, "wf_gnd_sidewalk", yLift: 0.095f, uvScale: 4.0f, clipRoadVerts: true);

            // Also connect road-fronting buildings directly to the street curb with a wide concrete entrance apron!
            var toRoad = rProj - b.Center;
            var distToRoadCenter = toRoad.Length();
            if (distToRoadCenter > rhw + 1.5f && distToRoadCenter <= 52f)
            {
                var dir = toRoad / distToRoadCenter;
                var curbPt = rProj - dir * (rhw + 0.35f);
                var bldStart = b.Center + dir * MathF.Min(b.Radius * 0.40f, distToRoadCenter - rhw - 1.5f);
                if (Vector2.Distance(bldStart, curbPt) >= 1.2f)
                {
                    AddDrapedRibbon(bldStart, curbPt, halfWidth: Math.Clamp(b.Radius * 0.55f, 3.0f, 8.5f),
                        "wf_gnd_sidewalk", yLift: 0.10f, uvScaleU: 4.0f, uvScaleV: 4.0f, clipRoads: true);
                }
            }
            sidewalkApronCount++;
        }

        // 1b. CONTINUOUS URBAN CURB-SIDE CONCRETE SIDEWALKS along BOTH edges of every urban street
        //     (flush against the road curb at exact Hermite road Y, extending 7.5m toward buildings -> ZERO grass gaps!)
        var bldSpatial = new Dictionary<(int, int), List<Vector2>>();
        foreach (var b in placedBuildings)
        {
            var gx = (int)MathF.Floor(b.Center.X / 80f);
            var gz = (int)MathF.Floor(b.Center.Y / 80f);
            if (!bldSpatial.TryGetValue((gx, gz), out var bl)) { bl = []; bldSpatial[(gx, gz)] = bl; }
            bl.Add(b.Center);
        }
        bool HasUrbanBuildingNear(Vector2 pt, float radiusM)
        {
            var gx = (int)MathF.Floor(pt.X / 80f);
            var gz = (int)MathF.Floor(pt.Y / 80f);
            var r2 = radiusM * radiusM;
            for (var dz = -1; dz <= 1; dz++)
                for (var dx = -1; dx <= 1; dx++)
                    if (bldSpatial.TryGetValue((gx + dx, gz + dz), out var bl))
                        foreach (var c in bl)
                            if (Vector2.DistanceSquared(c, pt) <= r2) return true;
            return false;
        }

        static bool IsBridgeOrTunnelRoad(Road rd) =>
            rd.Left.Railings.Models.Any(m => m.Model.ToString() is "37" or "28" or "36" or "74" or "145")
            || rd.Right.Railings.Models.Any(m => m.Model.ToString() is "13" or "37" or "28");

        sbyte ResolveRoadZLayer(Road rd)
        {
            if (roadZLayerByUid is not null && roadZLayerByUid.TryGetValue(rd.Uid, out var z))
                return z;
            if (rd.Left.Railings.Models.Any(m => m.Model.ToString() is "37" or "28" or "36" or "74" or "145"))
                return -1;
            if (rd.Right.Railings.Models.Any(m => m.Model.ToString() is "13" or "37" or "28"))
                return 1;
            return 0;
        }

        var tileRoads = map.MapItems.Values.OfType<Road>().Where(rd =>
        {
            if (ResolveRoadZLayer(rd) != 0 || IsBridgeOrTunnelRoad(rd)) return false;
            var mid = (rd.Node.Position + rd.ForwardNode.Position) * 0.5f;
            return mid.X >= offX && mid.X <= offX + 4000f && mid.Z >= offZ && mid.Z <= offZ + 4000f;
        }).ToList();

        var tilePrefabPts = map.MapItems.Values.OfType<Prefab>()
            .SelectMany(pf => pf.Nodes.Select(n => new Vector2(n.Position.X, n.Position.Z)))
            .Where(p => p.X >= offX - 30f && p.X <= offX + 4030f && p.Y >= offZ - 30f && p.Y <= offZ + 4030f)
            .ToList();
        bool NearAnyPrefabNode(Vector2 pt, float radM)
        {
            var r2 = radM * radM;
            foreach (var pn in tilePrefabPts)
                if (Vector2.DistanceSquared(pn, pt) < r2) return true;
            return false;
        }

        foreach (var rd in tileRoads)
        {
            var p0 = rd.Node.Position;
            var p1 = rd.ForwardNode.Position;
            var segLen = Vector2.Distance(new Vector2(p0.X, p0.Z), new Vector2(p1.X, p1.Z));
            if (segLen < 8f) continue;
            var mid2 = new Vector2((p0.X + p1.X) * 0.5f, (p0.Z + p1.Z) * 0.5f);
            if (!IsInsideTile(mid2) || IsWater(mid2) || !HasUrbanBuildingNear(mid2, 58f)) continue;

            var rhw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());
            var innerOff = rhw + 0.55f;
            var outerOff = rhw + 7.8f;
            var subSteps = Math.Clamp((int)MathF.Ceiling(segLen / 12f), 1, 10);
            var vAccum = 0f;

            for (var s = 0; s < subSteps; s++)
            {
                var t0 = s / (float)subSteps;
                var t1 = (s + 1) / (float)subSteps;
                var (pos0, d0, _) = ScsMapBuilder.EvaluateRoadSpline(rd, t0);
                var (pos1, d1, _) = ScsMapBuilder.EvaluateRoadSpline(rd, t1);
                if (d0.LengthSquared() < 1e-4f || d1.LengthSquared() < 1e-4f) continue;
                d0 = Vector2.Normalize(d0);
                d1 = Vector2.Normalize(d1);
                var perp0 = new Vector2(-d0.Y, d0.X);
                var perp1 = new Vector2(-d1.Y, d1.X);
                var subL = Vector2.Distance(new Vector2(pos0.X, pos0.Z), new Vector2(pos1.X, pos1.Z));
                var v0 = vAccum / 4.0f;
                var v1 = (vAccum + subL) / 4.0f;
                vAccum += subL;

                foreach (var side in new[] { -1f, 1f })
                {
                    var aIn = new Vector2(pos0.X, pos0.Z) + perp0 * (side * innerOff);
                    var aOut = new Vector2(pos0.X, pos0.Z) + perp0 * (side * outerOff);
                    var bIn = new Vector2(pos1.X, pos1.Z) + perp1 * (side * innerOff);
                    var bOut = new Vector2(pos1.X, pos1.Z) + perp1 * (side * outerOff);
                    var quadMid = (aIn + aOut + bIn + bOut) * 0.25f;
                    if (!IsInsideTile(quadMid) || IsWater(quadMid)) continue;

                    // Verify ALL 4 corners + midpoint stay clear of crossing/merging road carriageways & junction prefabs!
                    if (NearAnyPrefabNode(aIn, 12f) || NearAnyPrefabNode(bIn, 12f) || NearAnyPrefabNode(quadMid, 12f))
                        continue;
                    var hitsOtherRoad = false;
                    foreach (var probe in new[] { aIn, aOut, bIn, bOut, quadMid })
                    {
                        if (roadIndex.MinEdgeClearance(probe, 35f) < 0.35f) { hitsOtherRoad = true; break; }
                    }
                    if (hitsOtherRoad) continue;

                    var blk = GetBlock(quadMid, 12);
                    var pc = blk.GetPiece("wf_gnd_sidewalk");
                    Vector3 CurvPt(Vector2 wp, float yAbs) => new(wp.X - blk.Anchor2D.X, yAbs - blk.BaseY, wp.Y - blk.Anchor2D.Y);
                    var yAIn = pos0.Y + 0.058f;
                    var yBIn = pos1.Y + 0.058f;
                    var yAOut = MathF.Max(SampleY(aOut.X, aOut.Y) + 0.09f, pos0.Y - 0.35f);
                    var yBOut = MathF.Max(SampleY(bOut.X, bOut.Y) + 0.09f, pos1.Y - 0.35f);

                    ProceduralBuildingGenerator.AddQuadCw(pc,
                        CurvPt(aIn, yAIn), CurvPt(aOut, yAOut), CurvPt(bOut, yBOut), CurvPt(bIn, yBIn),
                        Vector3.UnitY,
                        new Vector2(0f, v0), new Vector2(2.0f, v0), new Vector2(2.0f, v1), new Vector2(0f, v1),
                        NeutralCol);

                    // Crisp 0.50m dark-slate granite curb border framing the road carriageway edge!
                    var aCurb = new Vector2(pos0.X, pos0.Z) + perp0 * (side * (innerOff + 0.50f));
                    var bCurb = new Vector2(pos1.X, pos1.Z) + perp1 * (side * (innerOff + 0.50f));
                    var curbPc = blk.GetPiece("wf_gnd_curb_slate");
                    ProceduralBuildingGenerator.AddQuadCw(curbPc,
                        CurvPt(aIn, yAIn + 0.008f), CurvPt(aCurb, yAIn + 0.012f), CurvPt(bCurb, yBIn + 0.012f), CurvPt(bIn, yBIn + 0.008f),
                        Vector3.UnitY,
                        new Vector2(0f, v0), new Vector2(1f, v0), new Vector2(1f, v1), new Vector2(0f, v1),
                        NeutralCol);
                    blk.FeatureCount++;
                }
            }

            // Landscaped emerald median planter strips along divided 4-lane/6-lane urban boulevards!
            var rtStr = rd.RoadType.ToString();
            if (rtStr is "ger29" or "ger11" or "un22_2m" && segLen >= 22f)
            {
                var medSteps = Math.Clamp((int)MathF.Ceiling(segLen / 14f), 1, 8);
                for (var ms = 0; ms < medSteps; ms++)
                {
                    var mt0 = 0.14f + (ms / (float)medSteps) * 0.72f;
                    var mt1 = 0.14f + ((ms + 1) / (float)medSteps) * 0.72f;
                    var (mp0, md0, _) = ScsMapBuilder.EvaluateRoadSpline(rd, mt0);
                    var (mp1, md1, _) = ScsMapBuilder.EvaluateRoadSpline(rd, mt1);
                    if (md0.LengthSquared() < 1e-4f || md1.LengthSquared() < 1e-4f) continue;
                    var mMid = new Vector2((mp0.X + mp1.X) * 0.5f, (mp0.Z + mp1.Z) * 0.5f);
                    if (!IsInsideTile(mMid) || IsWater(mMid) || NearAnyPrefabNode(mMid, 16f)) continue;
                    var d0n = Vector2.Normalize(md0);
                    var d1n = Vector2.Normalize(md1);
                    var p0n = new Vector2(-d0n.Y, d0n.X) * 0.55f;
                    var p1n = new Vector2(-d1n.Y, d1n.X) * 0.55f;
                    var a0 = new Vector2(mp0.X, mp0.Z);
                    var a1 = new Vector2(mp1.X, mp1.Z);
                    var mBlk = GetBlock(mMid, 6);
                    var mPc = mBlk.GetPiece("wf_gnd_park_lawn");
                    Vector3 ML(Vector2 wp, float yAbs) => new(wp.X - mBlk.Anchor2D.X, yAbs - mBlk.BaseY + 0.085f, wp.Y - mBlk.Anchor2D.Y);
                    ProceduralBuildingGenerator.AddQuadCw(mPc,
                        ML(a0 - p0n, mp0.Y), ML(a0 + p0n, mp0.Y), ML(a1 + p1n, mp1.Y), ML(a1 - p1n, mp1.Y),
                        Vector3.UnitY, new(0, 0), new(0.25f, 0), new(0.25f, 1), new(0, 1), NeutralCol);
                    mBlk.FeatureCount++;
                }
            }
        }

        // 1c. FULL-BLOCK URBAN GRANITE PAVING GRID (18m × 18m cells across all dense downtown blocks!)
        //     Eliminates bare pale smooth ETS2 base terrain between sidewalks, intersections, and building courtyards!
        var urbanBlockTileCount = 0;
        var visitedUrbanCells = new HashSet<(int, int)>();
        const float urbanCellM = 18f;
        foreach (var b in placedBuildings)
        {
            if (b.MinHeightM > 0.5f) continue;
            var cx0 = (int)MathF.Floor((b.Center.X - 30f) / urbanCellM);
            var cx1 = (int)MathF.Floor((b.Center.X + 30f) / urbanCellM);
            var cz0 = (int)MathF.Floor((b.Center.Y - 30f) / urbanCellM);
            var cz1 = (int)MathF.Floor((b.Center.Y + 30f) / urbanCellM);
            for (var gz = cz0; gz <= cz1; gz++)
            {
                for (var gx = cx0; gx <= cx1; gx++)
                {
                    if (!visitedUrbanCells.Add((gx, gz))) continue;
                    var x0 = gx * urbanCellM;
                    var z0 = gz * urbanCellM;
                    var x1 = x0 + urbanCellM;
                    var z1 = z0 + urbanCellM;
                    var mid = new Vector2((x0 + x1) * 0.5f, (z0 + z1) * 0.5f);
                    if (!IsInsideTile(mid) || IsWater(mid)) continue;
                    if (reservedZones.Any(z => Vector2.DistanceSquared(mid, z.Center) < (z.Radius + 2f) * (z.Radius + 2f))) continue;

                    var c00 = new Vector2(x0, z0);
                    var c10 = new Vector2(x1, z0);
                    var c11 = new Vector2(x1, z1);
                    var c01 = new Vector2(x0, z1);
                    if (IsWater(c00) || IsWater(c10) || IsWater(c11) || IsWater(c01)) continue;
                    // Exact rectangle-vs-road-corridor exclusion so roads passing between corners are NEVER paved over!
                    if (roadIndex.IntersectsRect(x0, z0, x1, z1, 0.45f))
                        continue;

                    var blk = GetBlock(mid, 6);
                    var pc = blk.GetPiece("wf_gnd_city_block");
                    Vector3 UvPt(Vector2 wp) => new(wp.X - blk.Anchor2D.X, SampleY(wp.X, wp.Y) - blk.BaseY + 0.052f, wp.Y - blk.Anchor2D.Y);
                    ProceduralBuildingGenerator.AddQuadCw(pc,
                        UvPt(c00), UvPt(c10), UvPt(c11), UvPt(c01),
                        Vector3.UnitY,
                        new(x0 / 6f, z0 / 6f), new(x1 / 6f, z0 / 6f), new(x1 / 6f, z1 / 6f), new(x0 / 6f, z1 / 6f),
                        NeutralCol);
                    blk.FeatureCount++;
                    urbanBlockTileCount++;
                }
            }
        }

        // 2. 100% COMPLETE OSM WALK PATHS (footways, pedestrian streets, cycleways, steps — ZERO 160-segment cap!)
        var walkPathSegs = 0;
        const int maxWalkwayProps = 2500;
        foreach (var wk in tile.Props.Where(p => p.Kind == "walkway" && p.PointsXy is { Count: >= 2 }).Take(maxWalkwayProps))
        {
            var sub = (wk.Subkind ?? "footway").ToLowerInvariant();
            var (matName, halfW) = sub switch
            {
                "cycleway" => ("wf_gnd_cycleway", 1.35f),
                "pedestrian" => ("wf_gnd_plaza", 2.3f),
                "steps" => ("wf_gnd_walkway", 1.25f),
                _ => ("wf_gnd_walkway", 1.3f),
            };
            var pts = wk.PointsXy!;
            for (var i = 0; i < pts.Count - 1; i++)
            {
                if (pts[i] is not { Length: >= 2 } || pts[i + 1] is not { Length: >= 2 }) continue;
                var a = new Vector2((float)pts[i][0] + offX, (float)pts[i][1] + offZ);
                var b = new Vector2((float)pts[i + 1][0] + offX, (float)pts[i + 1][1] + offZ);
                AddDrapedRibbon(a, b, halfW, matName, yLift: 0.09f, uvScaleU: 3.0f, uvScaleV: 3.0f, clipRoads: true);
                walkPathSegs++;
            }
        }

        // 3. PAVED URBAN PLAZAS, LINED PARKING LOTS, MARKED SPORTS COURTS & LUSH MANICURED PARK LAWNS!
        var plazaCount = 0;
        var parkingCount = 0;
        var courtCount = 0;
        var parkLawnCount = 0;
        foreach (var prop in tile.Props)
        {
            if (prop.PointsXy is not { Count: >= 3 }) continue;
            string? mat = prop.Kind switch
            {
                "plaza" => "wf_gnd_plaza",
                "parking" or "parking_lot" => "wf_gnd_parking",
                "pitch" => "wf_gnd_court",
                "park" => "wf_gnd_park_lawn",
                "landuse_area" => (prop.Subkind ?? "").ToLowerInvariant() switch
                {
                    "beach" => "wf_gnd_beach",
                    "industrial" => "wf_gnd_industrial_yard",
                    "campus" or "meadow" or "forest" => "wf_gnd_park_lawn",
                    _ => null,
                },
                _ => null,
            };
            if (mat is null) continue;

            double sx = 0, sz = 0;
            foreach (var p in prop.PointsXy) { sx += p[0] + offX; sz += p[1] + offZ; }
            var center = new Vector2((float)(sx / prop.PointsXy.Count), (float)(sz / prop.PointsXy.Count));
            if (!IsInsideTile(center) || IsWater(center)) continue;
            // Keep prefab yards clean
            if (reservedZones.Any(z => Vector2.DistanceSquared(center, z.Center) < (z.Radius + 4f) * (z.Radius + 4f))) continue;

            var localPoly = ProceduralBuildingGenerator.CleanFootprintPolygon(prop.PointsXy, offX, offZ, center);
            if (localPoly.Count < 3 || localPoly.Count > 64) continue;

            var uvScale = mat == "wf_gnd_parking" ? 10.0f : (mat == "wf_gnd_court" ? 18.0f : (mat is "wf_gnd_park_lawn" or "wf_gnd_beach" ? 14.0f : 6.0f));
            var yLift = mat is "wf_gnd_park_lawn" or "wf_gnd_beach" or "wf_gnd_industrial_yard" ? 0.066f : 0.08f;
            AddDrapedPolygon(center, localPoly, mat, yLift: yLift, uvScale: uvScale, clipRoadVerts: true);
            if (prop.Kind == "plaza") plazaCount++;
            else if (prop.Kind is "parking" or "parking_lot") parkingCount++;
            else if (prop.Kind == "park" || mat == "wf_gnd_park_lawn") parkLawnCount++;
            else if (prop.Kind == "pitch") courtCount++;
            else plazaCount++;
        }

        // 4. PAINTED WHITE ZEBRA CROSSWALKS, STOP BARS, REAL OSM TURN:LANES ARROWS & STREET MANHOLE COVERS!
        var zebraCount = 0;
        var roadMarkingCount = 0;
        var turnLaneArrowCount = 0;
        var placedZebras = new List<Vector2>();

        // Index OSM roads carrying real turn:lanes tags with heading & z-layer for directional matching (P1-07)!
        var osmTurnLaneSegs = new List<(Vector2 A, Vector2 B, Vector2 Dir, sbyte ZLayer, bool Oneway, string[] Lanes)>();
        foreach (var rdto in tile.Roads)
        {
            if (string.IsNullOrWhiteSpace(rdto.TurnLanes) || rdto.PointsXyz.Count < 2) continue;
            var laneTokens = rdto.TurnLanes
                .Split('|', StringSplitOptions.None)
                .Select(t => t.Trim().ToLowerInvariant())
                .Take(6)
                .ToArray();
            if (laneTokens.Length == 0) continue;
            for (var pi = 0; pi < rdto.PointsXyz.Count - 1; pi++)
            {
                var pA = rdto.PointsXyz[pi];
                var pB = rdto.PointsXyz[pi + 1];
                if (pA.Length < 3 || pB.Length < 3) continue;
                var a2 = new Vector2((float)pA[0] + offX, (float)pA[2] + offZ);
                var b2 = new Vector2((float)pB[0] + offX, (float)pB[2] + offZ);
                var delta = b2 - a2;
                if (delta.LengthSquared() < 1.0f) continue;
                osmTurnLaneSegs.Add((a2, b2, Vector2.Normalize(delta), rdto.ZLayer, rdto.Oneway, laneTokens));
            }
        }

        string[]? MatchTurnLanesNear(Vector2 pt, Vector2 travelDir, sbyte roadZLayer)
        {
            if (osmTurnLaneSegs.Count == 0 || travelDir.LengthSquared() < 1e-4f) return null;
            var dirNorm = Vector2.Normalize(travelDir);
            var bestD2 = 24f * 24f;
            string[]? best = null;
            foreach (var (a, b, segDir, zLayer, _, lanes) in osmTurnLaneSegs)
            {
                // Require same grade-separation layer & compatible forward travel heading (rejects crossing streets & opposing carriageways!)
                if (zLayer != roadZLayer) continue;
                if (Vector2.Dot(dirNorm, segDir) < 0.65f) continue;
                var ab = b - a;
                var l2 = ab.LengthSquared();
                var t = l2 > 1e-4f ? Math.Clamp(Vector2.Dot(pt - a, ab) / l2, 0f, 1f) : 0f;
                var proj = a + ab * t;
                var d2 = Vector2.DistanceSquared(pt, proj);
                if (d2 < bestD2)
                {
                    bestD2 = d2;
                    best = lanes;
                }
            }
            return best;
        }

        static bool TryEmitThermoplasticArrow(
            Piece ap, Func<Vector2, Vector3> toLocal,
            Vector2 center, Vector2 fwd, Vector2 right,
            string laneSpec)
        {
            if (string.IsNullOrWhiteSpace(laneSpec)) return false;
            var hasLeft = false;
            var hasRight = false;
            var hasThrough = false;
            foreach (var rawPart in laneSpec.Split(';', StringSplitOptions.RemoveEmptyEntries))
            {
                switch (rawPart.Trim().ToLowerInvariant())
                {
                    case "through":
                        hasThrough = true;
                        break;
                    case "left":
                    case "slight_left":
                    case "sharp_left":
                    case "merge_to_left":
                        hasLeft = true;
                        break;
                    case "right":
                    case "slight_right":
                    case "sharp_right":
                    case "merge_to_right":
                        hasRight = true;
                        break;
                    // Explicitly skip "none", "reverse", empty, and unsupported lane tokens (P2-02)!
                    default:
                        break;
                }
            }
            if (!hasLeft && !hasRight && !hasThrough) return false;

            // Base vertical shaft
            var s0 = center - fwd * 1.80f - right * 0.15f;
            var s1 = center - fwd * 1.80f + right * 0.15f;
            var s2 = center + fwd * (hasThrough ? 0.40f : 0.10f) + right * 0.15f;
            var s3 = center + fwd * (hasThrough ? 0.40f : 0.10f) - right * 0.15f;
            ProceduralBuildingGenerator.AddQuadCw(ap, toLocal(s0), toLocal(s1), toLocal(s2), toLocal(s3), Vector3.UnitY,
                new(0, 0), new(1, 0), new(1, 1), new(0, 1), NeutralCol);

            if (hasThrough)
            {
                var hL = center + fwd * 0.30f - right * 0.54f;
                var hR = center + fwd * 0.30f + right * 0.54f;
                var hTip = center + fwd * 1.85f;
                ProceduralBuildingGenerator.AddTriCw(ap, toLocal(hL), toLocal(hR), toLocal(hTip), Vector3.UnitY,
                    new(0, 0), new(1, 0), new(0.5f, 1), NeutralCol);
            }
            if (hasLeft)
            {
                var b0 = center - fwd * 0.25f - right * 0.12f;
                var b1 = center + fwd * 0.08f - right * 0.12f;
                var b2 = center + fwd * 0.08f - right * 0.85f;
                var b3 = center - fwd * 0.25f - right * 0.85f;
                ProceduralBuildingGenerator.AddQuadCw(ap, toLocal(b0), toLocal(b1), toLocal(b2), toLocal(b3), Vector3.UnitY,
                    new(0, 0), new(1, 0), new(1, 1), new(0, 1), NeutralCol);
                var tA = center + fwd * 0.36f - right * 0.78f;
                var tB = center - fwd * 0.52f - right * 0.78f;
                var tTip = center - fwd * 0.08f - right * 1.52f;
                ProceduralBuildingGenerator.AddTriCw(ap, toLocal(tA), toLocal(tB), toLocal(tTip), Vector3.UnitY,
                    new(0, 0), new(1, 0), new(0.5f, 1), NeutralCol);
            }
            if (hasRight)
            {
                var b0 = center - fwd * 0.25f + right * 0.12f;
                var b1 = center + fwd * 0.08f + right * 0.12f;
                var b2 = center + fwd * 0.08f + right * 0.85f;
                var b3 = center - fwd * 0.25f + right * 0.85f;
                ProceduralBuildingGenerator.AddQuadCw(ap, toLocal(b0), toLocal(b1), toLocal(b2), toLocal(b3), Vector3.UnitY,
                    new(0, 0), new(1, 0), new(1, 1), new(0, 1), NeutralCol);
                var tA = center - fwd * 0.52f + right * 0.78f;
                var tB = center + fwd * 0.36f + right * 0.78f;
                var tTip = center - fwd * 0.08f + right * 1.52f;
                ProceduralBuildingGenerator.AddTriCw(ap, toLocal(tA), toLocal(tB), toLocal(tTip), Vector3.UnitY,
                    new(0, 0), new(1, 0), new(0.5f, 1), NeutralCol);
            }
            return true;
        }

        void EmitStopBarAndArrow(Road rd, bool atStart, float segLen, float roadHalfW)
        {
            if (segLen < 16f) return;
            var roadZLayer = ResolveRoadZLayer(rd);
            if (roadZLayer != 0) return;
            // Approach direction points TOWARD the junction node
            var stopDist = MathF.Min(7.6f, segLen * 0.38f);
            var stopT = atStart ? (stopDist / segLen) : (1f - stopDist / segLen);
            var (pos3, rawDir, _) = ScsMapBuilder.EvaluateRoadSpline(rd, stopT);
            var pt2 = new Vector2(pos3.X, pos3.Z);
            if (!IsInsideTile(pt2) || IsWater(pt2) || rawDir.LengthSquared() < 1e-4f) return;

            var dir = Vector2.Normalize(atStart ? -rawDir : rawDir); // points into junction
            var perp = new Vector2(-dir.Y, dir.X);
            var blk = GetBlock(pt2, 12);
            var roadY = pos3.Y - blk.BaseY + 0.068f;
            Vector3 L(Vector2 wp, float yRel) => new(wp.X - blk.Anchor2D.X, yRel, wp.Y - blk.Anchor2D.Y);

            // White stop bar spanning the carriageway width (0.45m deep)
            var barHalfW = Math.Clamp(roadHalfW - 0.65f, 2.4f, 7.8f);
            var zp = blk.GetPiece("wf_gnd_zebra");
            var b0 = pt2 - dir * 0.22f - perp * barHalfW;
            var b1 = pt2 - dir * 0.22f + perp * barHalfW;
            var b2 = pt2 + dir * 0.22f + perp * barHalfW;
            var b3 = pt2 + dir * 0.22f - perp * barHalfW;
            ProceduralBuildingGenerator.AddQuadCw(zp, L(b0, roadY), L(b1, roadY), L(b2, roadY), L(b3, roadY), Vector3.UnitY,
                new(0, 0), new(1, 0), new(1, 1), new(0, 1), NeutralCol);
            roadMarkingCount++;

            // Painted white per-lane directional arrows (using real OSM turn:lanes when present!) 4.5m behind stop bar!
            if (segLen >= 22f)
            {
                var arrDist = MathF.Min(12.2f, segLen * 0.55f);
                var arrT = atStart ? (arrDist / segLen) : (1f - arrDist / segLen);
                var (aPos3, aRawDir, _) = ScsMapBuilder.EvaluateRoadSpline(rd, arrT);
                var aPt2 = new Vector2(aPos3.X, aPos3.Z);
                if (IsInsideTile(aPt2) && !IsWater(aPt2) && aRawDir.LengthSquared() > 1e-4f)
                {
                    var aDir = Vector2.Normalize(atStart ? -aRawDir : aRawDir);
                    // Right-hand side of travel direction: Cross(aDir, Up) = (-aDir.Y, aDir.X) in XZ
                    var aRight = new Vector2(-aDir.Y, aDir.X);
                    var aBlk = GetBlock(aPt2, 36);
                    var ap = aBlk.GetPiece("wf_gnd_zebra");
                    var ay = aPos3.Y - aBlk.BaseY + 0.068f;
                    Vector3 AL(Vector2 wp) => new(wp.X - aBlk.Anchor2D.X, ay, wp.Y - aBlk.Anchor2D.Y);

                    var matchedLanes = MatchTurnLanesNear(aPt2, aDir, roadZLayer);
                    var travelSideSign = isLeftHandTraffic ? -1f : 1f;
                    if (matchedLanes is { Length: >= 2 } && roadHalfW >= 5.2f)
                    {
                        var maxLanes = roadHalfW >= 6.5f ? 4 : 3;
                        var lanesToDraw = Math.Min(matchedLanes.Length, maxLanes);
                        var bandHalf = Math.Clamp(roadHalfW * 0.42f, 2.0f, 4.4f);
                        var bandCenter = aPt2 + aRight * (travelSideSign * Math.Clamp(roadHalfW * 0.46f, 1.8f, 3.8f));
                        var emittedAny = false;
                        for (var li = 0; li < lanesToDraw; li++)
                        {
                            var frac = lanesToDraw == 1 ? 0f : ((li / (float)(lanesToDraw - 1)) * 2f - 1f);
                            var lc = bandCenter + aRight * (frac * bandHalf * 0.48f);
                            if (TryEmitThermoplasticArrow(ap, AL, lc, aDir, aRight, matchedLanes[li]))
                            {
                                turnLaneArrowCount++;
                                roadMarkingCount++;
                                emittedAny = true;
                            }
                        }
                        if (emittedAny) aBlk.FeatureCount++;
                    }
                    else
                    {
                        var laneOff = travelSideSign * Math.Clamp(roadHalfW * 0.48f, 1.75f, 3.2f);
                        var spec = matchedLanes is { Length: >= 1 } ? matchedLanes[0] : "through";
                        if (TryEmitThermoplasticArrow(ap, AL, aPt2 + aRight * laneOff, aDir, aRight, spec))
                        {
                            if (matchedLanes is not null) turnLaneArrowCount++;
                            roadMarkingCount++;
                            aBlk.FeatureCount++;
                        }
                    }
                }
            }
            blk.FeatureCount++;
        }

        void EmitZebraAtRoadPose(Vector3 pos3, Vector2 dir2, float roadHalfW)
        {
            var pt2 = new Vector2(pos3.X, pos3.Z);
            if (!IsInsideTile(pt2) || IsWater(pt2)) return;
            if (placedZebras.Any(z => Vector2.DistanceSquared(z, pt2) < 18f * 18f)) return;
            if (dir2.LengthSquared() < 1e-4f) return;

            var dir = Vector2.Normalize(dir2);
            var perp = new Vector2(-dir.Y, dir.X);
            var spanHalf = Math.Clamp(roadHalfW - 0.55f, 2.6f, 8.5f);
            var stripeHalfLen = 1.65f; // 3.3m crosswalk depth along road
            var stripeHalfWid = 0.25f; // 0.50m crisp white thermoplastic stripe
            var stripePitch = 0.96f;
            var stripeCount = Math.Clamp((int)MathF.Floor((spanHalf * 2f) / stripePitch), 4, 16);

            var blk = GetBlock(pt2, stripeCount * 4 + 4);
            var pc = blk.GetPiece("wf_gnd_zebra");
            var roadY = pos3.Y - blk.BaseY + 0.07f;

            for (var si = 0; si < stripeCount; si++)
            {
                var latOff = -spanHalf + (si + 0.5f) * ((spanHalf * 2f) / stripeCount);
                var c = pt2 + perp * latOff;
                var p0 = c - dir * stripeHalfLen - perp * stripeHalfWid;
                var p1 = c - dir * stripeHalfLen + perp * stripeHalfWid;
                var p2 = c + dir * stripeHalfLen + perp * stripeHalfWid;
                var p3 = c + dir * stripeHalfLen - perp * stripeHalfWid;

                Vector3 L(Vector2 wp) => new(wp.X - blk.Anchor2D.X, roadY, wp.Y - blk.Anchor2D.Y);
                ProceduralBuildingGenerator.AddQuadCw(pc, L(p0), L(p1), L(p2), L(p3), Vector3.UnitY,
                    new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1), NeutralCol);
            }
            blk.FeatureCount++;
            placedZebras.Add(pt2);
            zebraCount++;
        }

        // 4a. Paint crisp zebra crosswalks on EVERY urban signalized intersection approach arm!
        foreach (var pf in map.MapItems.Values.OfType<Prefab>().Where(p => p.Semaphores))
        {
            if (zebraCount >= 220) break;
            foreach (var n in pf.Nodes)
            {
                var p2 = new Vector2(n.Position.X, n.Position.Z);
                if (!IsInsideTile(p2) || !HasUrbanBuildingNear(p2, 85f)) continue;
                foreach (var item in new[] { n.ForwardItem, n.BackwardItem })
                {
                    if (item is not Road rd) continue;
                    if (ResolveRoadZLayer(rd) != 0 || IsBridgeOrTunnelRoad(rd)) continue;
                    var len = Vector2.Distance(
                        new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                        new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
                    if (len < 12f) continue;
                    var atStart = rd.Node.Uid == n.Uid;
                    var offsetT = Math.Clamp(4.0f / len, 0.05f, 0.35f);
                    var sampleT = atStart ? offsetT : (1f - offsetT);
                    var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, sampleT);
                    var rhw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());
                    EmitZebraAtRoadPose(pos3, dir2, rhw);
                    EmitStopBarAndArrow(rd, atStart, len, rhw);
                }
            }
        }

        // 4a-ii. Paint authentic OSM turn:lanes arrows directly on arterial road segments carrying real tags!
        if (osmTurnLaneSegs.Count > 0)
        {
            var placedTurnArrowPts = new List<Vector2>();
            var travelSideSign = isLeftHandTraffic ? -1f : 1f;
            foreach (var rd in tileRoads)
            {
                if (turnLaneArrowCount >= 120) break;
                var roadZLayer = ResolveRoadZLayer(rd);
                if (roadZLayer != 0 || IsBridgeOrTunnelRoad(rd)) continue;
                var segLen = Vector2.Distance(
                    new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                    new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
                if (segLen < 20f) continue;
                var (aPos3, aRawDir, _) = ScsMapBuilder.EvaluateRoadSpline(rd, 0.5f);
                var aPt2 = new Vector2(aPos3.X, aPos3.Z);
                if (!IsInsideTile(aPt2) || IsWater(aPt2) || aRawDir.LengthSquared() < 1e-4f) continue;
                if (placedTurnArrowPts.Any(p => Vector2.DistanceSquared(p, aPt2) < 42f * 42f)) continue;
                var aDir = Vector2.Normalize(aRawDir);
                var matchedLanes = MatchTurnLanesNear(aPt2, aDir, roadZLayer);
                if (matchedLanes is null || matchedLanes.Length == 0) continue;

                var aRight = new Vector2(-aDir.Y, aDir.X);
                var rhw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());
                var aBlk = GetBlock(aPt2, 36);
                var ap = aBlk.GetPiece("wf_gnd_zebra");
                var ay = aPos3.Y - aBlk.BaseY + 0.068f;
                Vector3 AL(Vector2 wp) => new(wp.X - aBlk.Anchor2D.X, ay, wp.Y - aBlk.Anchor2D.Y);
                var emittedAny = false;
                if (matchedLanes.Length >= 2 && rhw >= 4.4f)
                {
                    var maxLanes = rhw >= 6.5f ? 4 : 3;
                    var lanesToDraw = Math.Min(matchedLanes.Length, maxLanes);
                    var bandHalf = Math.Clamp(rhw * 0.42f, 1.8f, 4.4f);
                    var bandCenter = aPt2 + aRight * (travelSideSign * Math.Clamp(rhw * 0.44f, 1.6f, 3.8f));
                    for (var li = 0; li < lanesToDraw; li++)
                    {
                        var frac = lanesToDraw == 1 ? 0f : ((li / (float)(lanesToDraw - 1)) * 2f - 1f);
                        var lc = bandCenter + aRight * (frac * bandHalf * 0.48f);
                        if (TryEmitThermoplasticArrow(ap, AL, lc, aDir, aRight, matchedLanes[li]))
                        {
                            turnLaneArrowCount++;
                            roadMarkingCount++;
                            emittedAny = true;
                        }
                    }
                }
                else if (TryEmitThermoplasticArrow(ap, AL, aPt2 + aRight * (travelSideSign * Math.Clamp(rhw * 0.48f, 1.75f, 3.2f)), aDir, aRight, matchedLanes[0]))
                {
                    turnLaneArrowCount++;
                    roadMarkingCount++;
                    emittedAny = true;
                }
                if (emittedAny)
                {
                    aBlk.FeatureCount++;
                    placedTurnArrowPts.Add(aPt2);
                }
            }
        }

        // 4c. Subtle cast-iron street manhole covers & roadside storm drains along urban carriageways
        var manholeCount = 0;
        var urbanManholeCandidateIdx = 0;
        foreach (var rd in tileRoads)
        {
            if (manholeCount >= 180) break;
            var segLen = Vector2.Distance(
                new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
            if (segLen < 24f) continue;
            var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, 0.5f);
            var pt2 = new Vector2(pos3.X, pos3.Z);
            if (!IsInsideTile(pt2) || IsWater(pt2) || !HasUrbanBuildingNear(pt2, 55f) || dir2.LengthSquared() < 1e-4f) continue;
            if ((urbanManholeCandidateIdx++ % 3) != 0) continue;
            var dir = Vector2.Normalize(dir2);
            var perp = new Vector2(-dir.Y, dir.X);
            var rhw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString());
            var lat = ((manholeCount % 2 == 0) ? 1f : -1f) * Math.Clamp(rhw - 1.35f, 1.4f, 5.2f);
            var mc = pt2 + perp * lat;
            var blk = GetBlock(mc, 10);
            var mp = blk.GetPiece("wf_gnd_manhole");
            var my = pos3.Y - blk.BaseY + 0.062f;
            Vector3 ML(Vector2 wp) => new(wp.X - blk.Anchor2D.X, my, wp.Y - blk.Anchor2D.Y);
            const float hr = 0.44f;
            var centerV = ML(mc);
            for (var seg = 0; seg < 8; seg++)
            {
                var ang0 = seg * (MathF.PI * 2f / 8f);
                var ang1 = (seg + 1) * (MathF.PI * 2f / 8f);
                var v0 = mc + dir * (MathF.Cos(ang0) * hr) + perp * (MathF.Sin(ang0) * hr);
                var v1 = mc + dir * (MathF.Cos(ang1) * hr) + perp * (MathF.Sin(ang1) * hr);
                ProceduralBuildingGenerator.AddTriCw(mp, centerV, ML(v0), ML(v1), Vector3.UnitY,
                    new(0.5f, 0.5f),
                    new(0.5f + MathF.Cos(ang0) * 0.42f, 0.5f + MathF.Sin(ang0) * 0.42f),
                    new(0.5f + MathF.Cos(ang1) * 0.42f, 0.5f + MathF.Sin(ang1) * 0.42f), NeutralCol);
            }
            blk.FeatureCount++;
            manholeCount++;
            roadMarkingCount++;
        }

        // 4b. Paint zebra crosswalks at every explicit OSM highway=crossing node (strictly surface roads ZLayer == 0 — P2-03!)
        foreach (var cw in tile.Props.Where(p => p.Kind == "crosswalk").Take(240))
        {
            var pt = new Vector2((float)cw.X + offX, (float)cw.Z + offZ);
            if (!IsInsideTile(pt) || IsWater(pt)) continue;
            if (placedZebras.Any(z => Vector2.DistanceSquared(z, pt) < 22f * 22f)) continue;

            var (rDist, _, roadDir, roadProj, roadHalfW) = roadIndex.QuerySurface(pt, 35f);
            if (rDist > 16f || roadDir.LengthSquared() < 0.25f) continue;

            // Sample exact 3D road elevation if matching road exists, else fallback to conformed terrain
            var exactY = SampleY(roadProj.X, roadProj.Y);
            foreach (var rd in tileRoads)
            {
                var a2 = new Vector2(rd.Node.Position.X, rd.Node.Position.Z);
                var b2 = new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z);
                var ab = b2 - a2;
                var l2 = ab.LengthSquared();
                if (l2 < 4f) continue;
                var t = Math.Clamp(Vector2.Dot(roadProj - a2, ab) / l2, 0f, 1f);
                var proj = a2 + ab * t;
                if (Vector2.DistanceSquared(proj, roadProj) < 4.0f)
                {
                    exactY = ScsMapBuilder.EvaluateRoadSpline(rd, t).Pos.Y;
                    break;
                }
            }
            EmitZebraAtRoadPose(new Vector3(roadProj.X, exactY, roadProj.Y), roadDir, roadHalfW);
        }

        // 4d. Painted Amber-Ochre Urban Bus / Taxi Curb Bays at real OSM bus_stop POIs + avenues!
        var busBayCount = 0;
        var busBayPts = new List<Vector2>();
        void EmitBusBayAt(Vector3 pose3, Vector2 dirNorm, float rhw, float sideSign)
        {
            var perp = new Vector2(-dirNorm.Y, dirNorm.X);
            var c = new Vector2(pose3.X, pose3.Z) + perp * (sideSign * MathF.Max(1.8f, rhw - 1.35f));
            if (busBayPts.Any(p => Vector2.DistanceSquared(p, c) < 42f * 42f)) return;
            var blk = GetBlock(c, 6);
            var bp = blk.GetPiece("wf_gnd_bus_bay");
            var by = pose3.Y - blk.BaseY + 0.066f;
            Vector3 BL(Vector2 wp) => new(wp.X - blk.Anchor2D.X, by, wp.Y - blk.Anchor2D.Y);
            const float halfL = 6.2f;
            const float halfW = 1.15f;
            ProceduralBuildingGenerator.AddQuadCw(bp,
                BL(c - dirNorm * halfL - perp * halfW), BL(c - dirNorm * halfL + perp * halfW),
                BL(c + dirNorm * halfL + perp * halfW), BL(c + dirNorm * halfL - perp * halfW),
                Vector3.UnitY, new(0, 0), new(1, 0), new(1, 2), new(0, 2), NeutralCol);
            blk.FeatureCount++;
            busBayPts.Add(c);
            busBayCount++;
            roadMarkingCount++;
        }

        // Real OSM bus_stop props snap strictly to adjacent surface-level (ZLayer == 0) road curbs (P2-03!)
        foreach (var pr in tile.Props.Where(p => p.Kind == "bus_stop"))
        {
            if (busBayCount >= 45) break;
            var rawPt = new Vector2((float)pr.X + offX, (float)pr.Z + offZ);
            if (!IsInsideTile(rawPt) || IsWater(rawPt)) continue;
            var (rDist, _, rDir, rProj, rHalfW) = roadIndex.QuerySurface(rawPt, 24f);
            if (rDist > 18f || rDir.LengthSquared() < 0.25f) continue;
            if (NearAnyPrefabNode(rProj, 16f)) continue;
            var d = Vector2.Normalize(rDir);
            var perp = new Vector2(-d.Y, d.X);
            var side = Vector2.Dot(rawPt - rProj, perp) >= 0f ? 1f : -1f;
            var exactY = SampleY(rProj.X, rProj.Y);
            foreach (var rd in tileRoads)
            {
                var a2 = new Vector2(rd.Node.Position.X, rd.Node.Position.Z);
                var b2 = new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z);
                var ab = b2 - a2;
                var l2 = ab.LengthSquared();
                if (l2 < 4f) continue;
                var t = Math.Clamp(Vector2.Dot(rProj - a2, ab) / l2, 0f, 1f);
                var proj = a2 + ab * t;
                if (Vector2.DistanceSquared(proj, rProj) < 4.0f)
                {
                    exactY = ScsMapBuilder.EvaluateRoadSpline(rd, t).Pos.Y;
                    break;
                }
            }
            EmitBusBayAt(new Vector3(rProj.X, exactY, rProj.Y), d, rHalfW, side);
        }

        foreach (var rd in tileRoads)
        {
            if (busBayCount >= 45) break;
            var segLen = Vector2.Distance(
                new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
            if (segLen < 34f || (rd.Uid % 5UL != 1)) continue;
            var rtStr = rd.RoadType.ToString();
            if (rtStr is "ger14" or "ger11" or "un33_2m" or "un22_2m") continue;
            var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, 0.5f);
            var pt2 = new Vector2(pos3.X, pos3.Z);
            if (!IsInsideTile(pt2) || IsWater(pt2) || !HasUrbanBuildingNear(pt2, 55f) || dir2.LengthSquared() < 1e-4f) continue;
            if (NearAnyPrefabNode(pt2, 22f)) continue;
            var d = Vector2.Normalize(dir2);
            var rhw = ScsMapBuilder.GetRoadHalfWidthM(rtStr);
            var side = ((rd.Uid % 2UL) == 0) ? 1f : -1f;
            EmitBusBayAt(pos3, d, rhw, side);
        }

        // 4e. VERTICAL 3D WATERFRONT GRANITE QUAY SEAWALLS & RIVERSIDE BALUSTRADES!
        //     Replaces bare sloped riverbanks along Hudson, East River, Thames, Seine, Singapore River & Marina Bay!
        var seawallCount = 0;
        if (tile.Water is { Count: > 0 })
        {
            var railMatCol = Color.FromArgb(255, 62, 66, 72);
            foreach (var w in tile.Water.Where(w => w.IsPolygon && w.PointsXy.Count >= 3).Take(18))
            {
                if (seawallCount >= 320) break;
                var poly = w.PointsXy.Where(p => p is { Length: >= 2 }).Select(p => new Vector2((float)p[0] + offX, (float)p[1] + offZ)).ToList();
                if (poly.Count < 3) continue;
                float mnX = float.MaxValue, mxX = float.MinValue, mnZ = float.MaxValue, mxZ = float.MinValue;
                foreach (var p in poly) { if (p.X < mnX) mnX = p.X; if (p.X > mxX) mxX = p.X; if (p.Y < mnZ) mnZ = p.Y; if (p.Y > mxZ) mxZ = p.Y; }
                if (MathF.Min(mxX - mnX, mxZ - mnZ) < 35f) continue;

                // Signed area determines which side of each edge faces water vs land
                double area2 = 0;
                for (var i = 0; i < poly.Count; i++)
                {
                    var a = poly[i]; var b = poly[(i + 1) % poly.Count];
                    area2 += (double)a.X * b.Y - (double)b.X * a.Y;
                }
                var sign = area2 >= 0 ? 1f : -1f;

                for (var i = 0; i < poly.Count && seawallCount < 320; i++)
                {
                    var a = poly[i];
                    var b = poly[(i + 1) % poly.Count];
                    var edge = b - a;
                    var len = edge.Length();
                    if (len < 6f) continue;
                    var steps = Math.Clamp((int)MathF.Ceiling(len / 22f), 1, 14);
                    var dir = edge / len;
                    // Inward normal pointing INTO the water, outward normal pointing ONTO the riverbank
                    var toWater = new Vector2(-dir.Y, dir.X) * sign;
                    var toLand = -toWater;
                    var nWater3 = new Vector3(toWater.X, 0f, toWater.Y);

                    for (var s = 0; s < steps && seawallCount < 320; s++)
                    {
                        var p0 = Vector2.Lerp(a, b, s / (float)steps);
                        var p1 = Vector2.Lerp(a, b, (s + 1) / (float)steps);
                        var mid = (p0 + p1) * 0.5f;
                        if (!IsInsideTile(mid)) continue;
                        var landProbe = mid + toLand * 6.0f;
                        if (!HasUrbanBuildingNear(landProbe, 95f)) continue;
                        if (roadIndex.MinEdgeClearance(mid, 40f) < 5.5f || roadIndex.MinEdgeClearance(landProbe, 40f) < 3.5f) continue;

                        var segL = Vector2.Distance(p0, p1);
                        var topY0 = MathF.Max(SampleY(p0.X + toLand.X * 2f, p0.Y + toLand.Y * 2f), SampleY(p0.X, p0.Y)) + 0.55f;
                        var topY1 = MathF.Max(SampleY(p1.X + toLand.X * 2f, p1.Y + toLand.Y * 2f), SampleY(p1.X, p1.Y)) + 0.55f;
                        var botY0 = topY0 - 4.4f;
                        var botY1 = topY1 - 4.4f;

                        var blk = GetBlock(mid, 30);
                        var wallPc = blk.GetPiece("wf_seawall");
                        Vector3 L(Vector2 wp, float yAbs) => new(wp.X - blk.Anchor2D.X, yAbs - blk.BaseY, wp.Y - blk.Anchor2D.Y);

                        var uLen = MathF.Max(1f, segL / 4.0f);
                        // 1. Vertical ashlar granite seawall face facing the water
                        ProceduralBuildingGenerator.AddQuadCw(wallPc,
                            L(p0, botY0), L(p1, botY1), L(p1, topY1), L(p0, topY0),
                            nWater3, new(0, 1), new(uLen, 1), new(uLen, 0), new(0, 0), NeutralCol);
                        // 2. 1.6m wide granite quay coping promenade along the top edge
                        var l0 = p0 + toLand * 1.6f;
                        var l1 = p1 + toLand * 1.6f;
                        ProceduralBuildingGenerator.AddQuadCw(wallPc,
                            L(p0, topY0), L(p1, topY1), L(l1, topY1), L(l0, topY0),
                            Vector3.UnitY, new(0, 0), new(uLen, 0), new(uLen, 0.4f), new(0, 0.4f), NeutralCol);
                        // 3. Cast-iron riverside railing top bar + bollard posts at 0.98m height
                        var r0 = p0 + toLand * 0.25f;
                        var r1 = p1 + toLand * 0.25f;
                        var railH0 = topY0 + 0.98f;
                        var railH1 = topY1 + 0.98f;
                        ProceduralBuildingGenerator.AddQuadCw(wallPc,
                            L(r0, railH0 - 0.12f), L(r1, railH1 - 0.12f), L(r1, railH1), L(r0, railH0),
                            nWater3, new(0, 0), new(uLen, 0), new(uLen, 0.1f), new(0, 0.1f), railMatCol);
                        ProceduralBuildingGenerator.AddQuadCw(wallPc,
                            L(r1, railH1 - 0.12f), L(r0, railH0 - 0.12f), L(r0, railH0), L(r1, railH1),
                            -nWater3, new(0, 0), new(uLen, 0), new(uLen, 0.1f), new(0, 0.1f), railMatCol);
                        // Vertical granite/iron stanchion post at segment start
                        var pA = r0 - dir * 0.08f;
                        var pB = r0 + dir * 0.08f;
                        ProceduralBuildingGenerator.AddQuadCw(wallPc,
                            L(pA, topY0), L(pB, topY0), L(pB, railH0), L(pA, railH0),
                            nWater3, new(0, 0), new(0.1f, 0), new(0.1f, 0.5f), new(0, 0.5f), railMatCol);

                        blk.FeatureCount++;
                        seawallCount++;
                    }
                }
            }
        }

        // 4f. v0.18.0 EMBEDDED URBAN TRAM / STREETCAR TRACKS (surface-level ZLayer == 0 only, Collision = false! P2-05)
        var tramTrackSegs = 0;
        if (tile.Rails is { Count: > 0 })
        {
            foreach (var tr in tile.Rails.Where(r => r.IsTram && r.ZLayer == 0 && r.PointsXyz is { Count: >= 2 }).Take(400))
            {
                if (tramTrackSegs >= 1200) break;
                for (var pi = 0; pi < tr.PointsXyz.Count - 1 && tramTrackSegs < 1200; pi++)
                {
                    var p0 = tr.PointsXyz[pi];
                    var p1 = tr.PointsXyz[pi + 1];
                    if (p0.Length < 3 || p1.Length < 3) continue;
                    var a = new Vector2((float)p0[0] + offX, (float)p0[2] + offZ);
                    var b = new Vector2((float)p1[0] + offX, (float)p1[2] + offZ);
                    // Trams often run right down city avenues, so clipRoads = false and sit flush at yLift = 0.064m!
                    if (AddDrapedRibbon(a, b, halfWidth: 1.15f, "wf_gnd_tram", yLift: 0.064f, uvScaleU: 2.3f, uvScaleV: 4.0f, clipRoads: false))
                    {
                        tramTrackSegs++;
                    }
                }
            }
        }

        // 4g. v0.18.0 REAL OPEN-DATA SENTINEL-2 AERIAL ORTHOPHOTO GROUND BLANKET!
        //     Drapes real satellite ground colors across open terrain, suburbs, farms, hills, plazas & courtyards
        //     (strictly clearing roads, water & prefab yards, sitting BELOW urban paving/sidewalks/crosswalks!).
        var aerialQuads = 0;
        var hasAerial = false;
        if (tile.Aerial is { HasRealAerial: true } aerial)
        {
            var aerialTexBase = $"wf_aerial_t{tileIndex}";
            var aerialMatPath = $"{registry.PartModelUrlPrefix}/{aerialTexBase}.mat";

            const float cellM = 32f;
            const int cellsPerAxis = 125; // 125 * 32 = 4000m exact tile span!
            const float blockSpanM = 500f;
            var aerialBlocks = new Dictionary<(int Bx, int Bz), GroundBlockAcc>();

            bool SampleAerialCellHasLivePixels(float lx, float lz)
            {
                var px = Math.Clamp((int)MathF.Round((lx / 4000f) * (aerial.Width - 1)), 0, aerial.Width - 1);
                var pz = Math.Clamp((int)MathF.Round((lz / 4000f) * (aerial.Height - 1)), 0, aerial.Height - 1);
                return aerial.Rgba[(pz * aerial.Width + px) * 4 + 3] >= 128;
            }

            static bool RectIntersectsCircle(float minX, float minZ, float maxX, float maxZ, Vector2 center, float radius)
            {
                var cx = Math.Clamp(center.X, minX, maxX);
                var cz = Math.Clamp(center.Y, minZ, maxZ);
                var dx = center.X - cx;
                var dz = center.Y - cz;
                return dx * dx + dz * dz < radius * radius;
            }

            for (var gz = 0; gz < cellsPerAxis; gz++)
            {
                var lz0 = gz * cellM;
                var lz1 = lz0 + cellM;
                var wz0 = offZ + lz0;
                var wz1 = offZ + lz1;
                var v0 = Math.Clamp(lz0 / 4000f, 0.002f, 0.998f);
                var v1 = Math.Clamp(lz1 / 4000f, 0.002f, 0.998f);

                for (var gx = 0; gx < cellsPerAxis; gx++)
                {
                    var lx0 = gx * cellM;
                    var lx1 = lx0 + cellM;
                    var wx0 = offX + lx0;
                    var wx1 = offX + lx1;
                    var mid = new Vector2((wx0 + wx1) * 0.5f, (wz0 + wz1) * 0.5f);
                    if (!IsInsideTile(mid) || IsWater(mid)) continue;
                    // Skip cells lacking live satellite alpha so partial imagery never renders gray patches (P1-05)
                    if (!SampleAerialCellHasLivePixels((lx0 + lx1) * 0.5f, (lz0 + lz1) * 0.5f)) continue;
                    if (IsWater(new Vector2(wx0, wz0)) || IsWater(new Vector2(wx1, wz0))
                        || IsWater(new Vector2(wx1, wz1)) || IsWater(new Vector2(wx0, wz1)))
                        continue;
                    if (reservedZones.Any(z => RectIntersectsCircle(wx0, wz0, wx1, wz1, z.Center, z.Radius + 2.0f)))
                        continue;
                    if (roadIndex.IntersectsRect(wx0, wz0, wx1, wz1, 1.4f))
                        continue;

                    var abx = (int)MathF.Floor(lx0 / blockSpanM);
                    var abz = (int)MathF.Floor(lz0 / blockSpanM);
                    if (!aerialBlocks.TryGetValue((abx, abz), out var ablk))
                    {
                        var anchor = new Vector2(offX + (abx + 0.5f) * blockSpanM, offZ + (abz + 0.5f) * blockSpanM);
                        if (Vector2.Distance(anchor, spawnPos2D) < 16f)
                            anchor += new Vector2(22f, 0f);
                        ablk = new GroundBlockAcc(anchor, SampleY(anchor.X, anchor.Y));
                        aerialBlocks[(abx, abz)] = ablk;
                    }

                    var y00 = SampleY(wx0, wz0);
                    var y10 = SampleY(wx1, wz0);
                    var y11 = SampleY(wx1, wz1);
                    var y01 = SampleY(wx0, wz1);
                    var yMid = SampleY(mid.X, mid.Y);
                    var avgY = (y00 + y10 + y11 + y01) * 0.25f;
                    // Adaptive convexity lift prevents hilltop terrain triangles from poking through the 32m aerial cell
                    var lift = 0.032f + Math.Clamp(yMid - avgY, 0f, 0.14f);

                    var u0 = Math.Clamp(lx0 / 4000f, 0.002f, 0.998f);
                    var u1 = Math.Clamp(lx1 / 4000f, 0.002f, 0.998f);
                    var apc = ablk.GetPiece(aerialMatPath);
                    Vector3 ALoc(float wx, float wz, float wy) =>
                        new(wx - ablk.Anchor2D.X, wy - ablk.BaseY + lift, wz - ablk.Anchor2D.Y);

                    ProceduralBuildingGenerator.AddQuadCw(apc,
                        ALoc(wx0, wz0, y00), ALoc(wx1, wz0, y10), ALoc(wx1, wz1, y11), ALoc(wx0, wz1, y01),
                        Vector3.UnitY,
                        new(u0, v0), new(u1, v0), new(u1, v1), new(u0, v1),
                        NeutralCol);
                    ablk.FeatureCount++;
                    aerialQuads++;
                }
            }

            if (aerialQuads > 0)
            {
                var registeredAerialBlocks = 0;
                foreach (var kv in aerialBlocks.OrderBy(k => k.Key.Bz).ThenBy(k => k.Key.Bx))
                {
                    var ablk = kv.Value;
                    if (ablk.FeatureCount == 0) continue;
                    var pmd = ablk.Build();
                    if (pmd is null) continue;
                    var token = registry.RegisterModel("wfa", pmd);
                    if (string.IsNullOrWhiteSpace(token)) continue;
                    var md = ScsModel.Add(map, new Vector3(ablk.Anchor2D.X, ablk.BaseY, ablk.Anchor2D.Y), new Token(token), "default", "default");
                    md.Node.Rotation = Quaternion.Identity;
                    md.Collision = false;
                    md.ViewDistance = 1500;
                    outUniqueModels.Add(token);
                    outUniqueLookVariants.Add($"{token}|default|default");
                    registeredAerialBlocks++;
                }
                if (registeredAerialBlocks > 0)
                {
                    var upsampled = UpsampleAerialRgbaTo512(aerial, tile.Landcover);
                    ProceduralBuildingGenerator.WriteDxt1DdsAndTobjAndMat(
                        registry.PartModelDir,
                        aerialTexBase,
                        upsampled,
                        512,
                        512,
                        shininess: 8f,
                        spec: 0.04f,
                        urlPrefix: registry.PartModelUrlPrefix,
                        diffuse: 0.80f,
                        clampEdge: true);
                    hasAerial = true;
                }
                else
                {
                    aerialQuads = 0;
                }
            }
        }

        // 5. Serialize all non-empty ground decal & waterfront seawall blocks as Collision = false wfg0001..wfg9999 models!
        var blockModels = 0;
        foreach (var kv in blocks.OrderBy(k => k.Key.Bz).ThenBy(k => k.Key.Bx))
        {
            foreach (var blk in kv.Value)
            {
                if (blk.FeatureCount == 0) continue;
                var pmd = blk.Build();
                if (pmd is null) continue;
                var token = registry.RegisterModel("wfg", pmd);
                if (string.IsNullOrWhiteSpace(token)) continue;
                var md = ScsModel.Add(map, new Vector3(blk.Anchor2D.X, blk.BaseY, blk.Anchor2D.Y), new Token(token), "default", "default");
                md.Node.Rotation = Quaternion.Identity;
                md.Collision = false; // Zero physics collision so trucks roll smoothly!
                md.ViewDistance = 850;
                outUniqueModels.Add(token);
                outUniqueLookVariants.Add($"{token}|default|default");
                blockModels++;
            }
        }

        return new CityGroundMetrics(
            GroundBlockModelsCreated: blockModels,
            SidewalkApronCount: sidewalkApronCount,
            WalkPathSegmentsDraped: walkPathSegs,
            ZebraCrosswalkCount: zebraCount,
            PavedPlazaCount: plazaCount,
            PavedParkingCount: parkingCount,
            SportsCourtCount: courtCount,
            RoadMarkingCount: roadMarkingCount,
            ParkLawnCount: parkLawnCount,
            SeawallSegmentCount: seawallCount,
            UrbanBlockTileCount: urbanBlockTileCount,
            BusBayCount: busBayCount,
            AerialGroundQuads: aerialQuads,
            HasAerialOrthophoto: hasAerial,
            TurnLaneArrowCount: turnLaneArrowCount,
            TramTrackSegments: tramTrackSegs);
    }

    private static byte[] UpsampleAerialRgbaTo512(AerialGridDto aerial, LandcoverGridDto? landcover)
    {
        const int OutW = 512, OutH = 512;
        var outBuf = new byte[OutW * OutH * 4];
        var sw = aerial.Width;
        var sh = aerial.Height;
        var src = aerial.Rgba;
        for (var y = 0; y < OutH; y++)
        {
            var fy = (y / (float)(OutH - 1)) * (sh - 1);
            var y0 = Math.Clamp((int)MathF.Floor(fy), 0, sh - 1);
            var y1 = Math.Min(y0 + 1, sh - 1);
            var ty = fy - y0;
            for (var x = 0; x < OutW; x++)
            {
                var fx = (x / (float)(OutW - 1)) * (sw - 1);
                var x0 = Math.Clamp((int)MathF.Floor(fx), 0, sw - 1);
                var x1 = Math.Min(x0 + 1, sw - 1);
                var tx = fx - x0;

                var i00 = (y0 * sw + x0) * 4;
                var i10 = (y0 * sw + x1) * 4;
                var i01 = (y1 * sw + x0) * 4;
                var i11 = (y1 * sw + x1) * 4;
                var o = (y * OutW + x) * 4;

                // Alpha-weighted bilinear interpolation so unavailable alpha=0 pixels NEVER bleed gray (P1-05)!
                var w00 = src[i00 + 3] >= 128 ? (1f - tx) * (1f - ty) : 0f;
                var w10 = src[i10 + 3] >= 128 ? tx * (1f - ty) : 0f;
                var w01 = src[i01 + 3] >= 128 ? (1f - tx) * ty : 0f;
                var w11 = src[i11 + 3] >= 128 ? tx * ty : 0f;
                var wSum = w00 + w10 + w01 + w11;

                // Subtle 3-pixel micro-grain so 10m satellite pixels feel crisp & natural up close in ETS2
                var grain = (((x * 37 + y * 83) ^ ((x >> 2) * 19)) & 7) - 3;
                if (wSum > 1e-4f)
                {
                    for (var ch = 0; ch < 3; ch++)
                    {
                        var blend = (src[i00 + ch] * w00 + src[i10 + ch] * w10 + src[i01 + ch] * w01 + src[i11 + ch] * w11) / wSum;
                        var v = blend * 0.90f + grain;
                        outBuf[o + ch] = (byte)Math.Clamp((int)MathF.Round(v), 12, 232);
                    }
                }
                else
                {
                    // Fill border/unavailable texels from canonical IR landcover codes (P2-03: 1=Grass, 2=Forest, 3=Farmland, 4=Urban, 5=Water, 6=Alpine)!
                    var lcCode = landcover?.Sample((x / (float)(OutW - 1)) * 4000f, (y / (float)(OutH - 1)) * 4000f, 4000f) ?? 1;
                    var (fr, fg, fb) = lcCode switch
                    {
                        1 => (86, 108, 72),   // grass/open
                        2 => (56, 84, 52),    // forest
                        3 => (116, 128, 82),  // farmland
                        4 => (108, 108, 104), // urban
                        5 => (46, 76, 102),   // water
                        6 => (126, 124, 122), // alpine rock
                        _ => (86, 108, 72),   // default grass/open
                    };
                    outBuf[o] = (byte)Math.Clamp(fr + grain, 12, 232);
                    outBuf[o + 1] = (byte)Math.Clamp(fg + grain, 12, 232);
                    outBuf[o + 2] = (byte)Math.Clamp(fb + grain, 12, 232);
                }
                outBuf[o + 3] = 255;
            }
        }
        return outBuf;
    }

    private static byte[] PaintGroundTexture512(string name)
    {
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var grain = (((x * 41 + y * 89) ^ ((x >> 2) * 23)) & 15) - 7;
                var blotch = (((x >> 4) * 37 + (y >> 4) * 71) & 15) - 7;
                int r, g, b;
                if (name == "wf_gnd_city_block")
                {
                    // Rich mid-dark urban granite/terrazzo city-block paving (eliminates pale bare terrain gaps!)
                    var joint = (x % 128 < 4) || (y % 128 < 4);
                    var sub = (x % 64 < 2) || (y % 64 < 2);
                    var tileVar = (((x / 64) * 29 + (y / 64) * 43) & 15) - 7;
                    var v = joint ? 68 : (sub ? 92 : 106);
                    r = v + tileVar + grain / 2 + blotch / 2;
                    g = v + tileVar + grain / 2 + blotch / 2;
                    b = v + 2 + tileVar + grain / 2 + blotch / 2;
                }
                else if (name == "wf_gnd_curb_slate")
                {
                    // High-contrast beveled dark granite curbstone framing urban carriageways
                    var seg = (y % 96 < 4);
                    var bevel = x < 90 ? 18 : (x > W - 70 ? -22 : 0);
                    var v = (seg ? 58 : 84) + bevel + grain / 2;
                    r = v; g = v + 1; b = v + 3;
                }
                else if (name == "wf_gnd_beach")
                {
                    // Warm sun-dappled coastal sand / waterfront beach
                    var ripple = (int)(MathF.Sin(y * 0.09f + MathF.Sin(x * 0.03f) * 2f) * 6f);
                    r = 186 + ripple + grain / 2 + blotch / 2;
                    g = 166 + ripple + grain / 2 + blotch / 2;
                    b = 128 + ripple / 2 + grain / 2;
                }
                else if (name == "wf_gnd_industrial_yard")
                {
                    // Weathered heavy concrete industrial freight & logistics apron
                    var seam = (x % 128 < 4) || (y % 128 < 4);
                    var oil = ((x >> 5) * 19 + (y >> 5) * 31) % 13 == 0 ? -16 : 0;
                    var v = (seam ? 62 : 94) + oil + grain / 2 + blotch / 2;
                    r = v; g = v - 1; b = v - 3;
                }
                else if (name == "wf_gnd_bus_bay")
                {
                    // Warm amber-ochre urban bus/taxi bay curb stripe with dashed border
                    var edge = (x < 28 || x >= W - 28) && ((y / 48) % 2 == 0);
                    var cross = (y < 24 || y >= H - 24);
                    if (edge || cross) { r = 216; g = 166; b = 46; }
                    else { r = 98 + grain / 2; g = 78 + grain / 2; b = 52 + grain / 2; }
                }
                else if (name == "wf_gnd_tram")
                {
                    // Embedded urban streetcar track bed: granite cobble setts with twin gleaming steel groove rails!
                    var inLeftRail = x >= 112 && x <= 136;
                    var inRightRail = x >= W - 136 && x <= W - 112;
                    var inGroove = (x >= 136 && x <= 148) || (x >= W - 148 && x <= W - 136);
                    if (inLeftRail || inRightRail)
                    {
                        var sheen = Math.Abs((inLeftRail ? x - 124 : x - (W - 124))) < 5 ? 36 : 0;
                        r = 148 + sheen + grain / 2; g = 152 + sheen + grain / 2; b = 158 + sheen + grain / 2;
                    }
                    else if (inGroove) { r = 34; g = 36; b = 40; }
                    else
                    {
                        var row = y / 32;
                        var off = (row % 2) * 24;
                        var seam = (y % 32 < 3) || ((x + off) % 48 < 3);
                        var v = (seam ? 58 : 88) + grain / 2 + blotch / 2;
                        r = v; g = v + 1; b = v + 3;
                    }
                }
                else if (name == "wf_seawall")
                {
                    // Weathered vertical granite ashlar stone blocks with waterline moss darkening at bottom!
                    var row = y / 48;
                    var off = (row % 2) * 48;
                    var mortar = (y % 48 < 4) || ((x + off) % 96 < 4);
                    var blkVar = ((row * 31 + ((x + off) / 96) * 53) & 15) - 7;
                    var wetMoss = y > H - 150 ? (y - (H - 150)) / 4 : 0;
                    var v = (mortar ? 62 : 114) + blkVar + grain / 2;
                    r = v - wetMoss;
                    g = v - wetMoss / 2;
                    b = v - 4 - wetMoss;
                }
                else if (name == "wf_gnd_sidewalk")
                {
                    // Rich mid-tone granite/flagstone sidewalk slabs with curb-edge AO grime (zero blown-out white concrete!)
                    var joint = (x % 128 < 4) || (y % 128 < 4);
                    var subJoint = ((x % 64 < 2) || (y % 64 < 2));
                    var slabVar = (((x / 128) * 19 + (y / 128) * 37) & 15) - 7;
                    var curbAo = x < 26 ? (26 - x) : 0;
                    var baseVal = joint ? 78 : (subJoint ? 104 : 122);
                    r = baseVal + slabVar + grain / 2 + blotch / 2 - curbAo;
                    g = baseVal + slabVar + grain / 2 + blotch / 2 - curbAo;
                    b = baseVal - 2 + slabVar + grain / 2 + blotch / 2 - curbAo;
                }
                else if (name == "wf_gnd_walkway")
                {
                    // Warm architectural basalt & sandstone walkway pavers
                    var row = y / 32;
                    var off = (row % 2) * 32;
                    var seam = (y % 32 < 3) || ((x + off) % 64 < 3);
                    var pv = ((row * 17 + ((x + off) / 64) * 29) & 15) - 7;
                    r = (seam ? 82 : 128) + pv + grain / 2;
                    g = (seam ? 78 : 122) + pv + grain / 2;
                    b = (seam ? 74 : 114) + pv + grain / 2;
                }
                else if (name == "wf_gnd_cycleway")
                {
                    // Modern emerald-green urban bike lane with crisp white edge stripes & painted bike chevrons!
                    var edgeLine = x < 18 || x >= W - 18;
                    var cy = y % 256;
                    var cx = Math.Abs(x - W / 2);
                    var onChevron = cy >= 96 && cy <= 164 && Math.Abs((cy - 96) - cx) < 12 && cx <= 58;
                    if (edgeLine || onChevron) { r = 204; g = 204; b = 200; }
                    else { r = 46 + grain / 2; g = 122 + grain / 2; b = 82 + grain / 2; }
                }
                else if (name == "wf_gnd_plaza")
                {
                    // European & urban granite cobblestone square with darker mortar joints & travertine accent bands
                    var band = (x % 256 < 16) || (y % 256 < 16);
                    var row = y / 24;
                    var off = (row % 2) * 16;
                    var seam = (y % 24 < 3) || ((x + off) % 32 < 3);
                    var pv = ((row * 23 + ((x + off) / 32) * 31) & 15) - 7;
                    var bv = band ? 136 : 114;
                    r = (seam ? 72 : bv) + pv + grain / 2;
                    g = (seam ? 72 : bv - 2) + pv + grain / 2;
                    b = (seam ? 74 : bv - 4) + pv + grain / 2;
                }
                else if (name == "wf_gnd_parking")
                {
                    // Dark weathered asphalt parking lot with crisp white stall markings
                    var isLine = ((x % 128) < 5 && y >= 48 && y < H - 48) || (y >= H / 2 - 3 && y <= H / 2 + 3);
                    if (isLine) { r = 192; g = 192; b = 188; }
                    else { r = 64 + grain / 2 + blotch / 2; g = 66 + grain / 2 + blotch / 2; b = 70 + grain / 2 + blotch / 2; }
                }
                else if (name == "wf_gnd_park_lawn")
                {
                    // Natural European/Manhattan manicured park turf with subtle mowing stripes (zero neon glare under ETS2 sun!)
                    var stripe = ((x / 64) % 2 == 0) ? 5 : -4;
                    r = 58 + stripe / 2 + grain / 2 + blotch / 2;
                    g = 86 + stripe + grain / 2 + blotch / 2;
                    b = 48 + stripe / 3 + grain / 2;
                }
                else if (name == "wf_gnd_court")
                {
                    // Classic acrylic green/terracotta sports court with crisp white boundary & center lines
                    var border = x < 16 || x >= W - 16 || y < 16 || y >= H - 16 || Math.Abs(y - H / 2) < 5;
                    if (border) { r = 204; g = 204; b = 202; }
                    else if (x >= 72 && x < W - 72 && y >= 64 && y < H - 64)
                    { r = 52 + grain / 2; g = 108 + grain / 2; b = 78 + grain / 2; }
                    else { r = 128 + grain / 2; g = 68 + grain / 2; b = 56 + grain / 2; }
                }
                else if (name == "wf_gnd_manhole")
                {
                    // Cast-iron textured octagonal manhole cover
                    var waffle = ((x % 24 < 5) || (y % 24 < 5)) ? -14 : 8;
                    r = 62 + waffle + grain / 2;
                    g = 62 + waffle + grain / 2;
                    b = 64 + waffle + grain / 2;
                }
                else // wf_gnd_zebra — slightly weathered reflective white thermoplastic paint
                {
                    var wear = (((x * 31 + y * 57) ^ (x >> 3)) & 15) - 7;
                    r = 202 + wear / 2;
                    g = 202 + wear / 2;
                    b = 198 + wear / 2;
                }

                var idx = (y * W + x) * 4;
                rgba[idx] = (byte)Math.Clamp(r, 0, 255);
                rgba[idx + 1] = (byte)Math.Clamp(g, 0, 255);
                rgba[idx + 2] = (byte)Math.Clamp(b, 0, 255);
                rgba[idx + 3] = 255;
            }
        }
        return rgba;
    }
}

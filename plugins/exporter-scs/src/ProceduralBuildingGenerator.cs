using System.Drawing;
using System.Globalization;
using System.Numerics;
using System.Text;
using TruckLib;
using TruckLib.Models;
using TruckLib.ScsMap;
using ScsModel = TruckLib.ScsMap.Model;
using PmdModel = TruckLib.Models.Model;

namespace WorldForge.ExporterScs;

/// <summary>
/// Generates 100% native SCS binary 3D building assets (.pmd + .pmg via TruckLib.Models, .mat using
/// base ETS2 eut2.dif.spec.rfx, .tobj via TruckLib.Models.Tobj, and mipmapped DXT1/BC1 .dds textures)
/// directly from real OSM building polygons, exact heights, roof shapes (gabled, hipped, pyramidal,
/// flat+parapet+penthouse), regional architectural facade packs (Asian HDB/shophouse, US glass/brick,
/// European Haussmann/Gründerzeit, Alpine chalet, Tropical/Mediterranean, Suburban Home, Civic Stone,
/// Industrial), and real OSM wall/roof color vertex tinting — zero paid DLCs required!
/// </summary>
internal static class ProceduralBuildingGenerator
{
    private static readonly string[] WallPackNames =
    [
        "asian_hdb",
        "asian_shop",
        "us_glass",
        "us_brick",
        "eu_classic",
        "alpine",
        "tropical",
        "home_suburb",
        "civic_stone",
        "industrial",
    ];

    private static readonly string[] RoofPackNames =
    [
        "roof_terracotta",
        "roof_slate",
        "roof_flat",
        "roof_copper",
    ];

    public sealed class CustomAssetRegistry
    {
        private readonly string _customModelDir;
        private readonly string _defWorldDir;
        private readonly List<(string Token, string ModelDesc)> _registeredModels = [];
        private bool _materialsWritten;
        private int _nextId = 1;

        public CustomAssetRegistry(string stagingDir)
        {
            _customModelDir = Path.Combine(stagingDir, "model", "wf_custom");
            _defWorldDir = Path.Combine(stagingDir, "def", "world");
        }

        public int GeneratedModelCount => _registeredModels.Count;
        public HashSet<string> RegisteredTokens => _registeredModels.Select(r => r.Token).ToHashSet(StringComparer.OrdinalIgnoreCase);

        public void EnsureSharedMaterialsWritten()
        {
            if (_materialsWritten) return;
            Directory.CreateDirectory(_customModelDir);
            foreach (var name in WallPackNames)
            {
                var rgba = PaintWallTexture512(name);
                WriteDxt1DdsAndTobjAndMat(_customModelDir, $"wf_{name}", rgba, 512, 512, shininess: name == "us_glass" ? 64f : 14f, spec: name == "us_glass" ? 0.35f : 0.10f);
            }
            foreach (var name in RoofPackNames)
            {
                var rgba = PaintRoofTexture512(name);
                WriteDxt1DdsAndTobjAndMat(_customModelDir, $"wf_{name}", rgba, 512, 512, shininess: name == "roof_copper" ? 28f : 10f, spec: name == "roof_copper" ? 0.18f : 0.08f);
            }
            _materialsWritten = true;
        }

        public string? EmitBuildingModel(
            List<Vector2> localPoly,
            float heightM,
            string roofShape,
            string wallPack,
            string roofPack,
            Color wallTint,
            Color roofTint)
        {
            if (localPoly.Count < 3 || _nextId > 9999) return null;
            EnsureSharedMaterialsWritten();

            var token = $"wfb{_nextId:D4}";
            var wallMat = $"/model/wf_custom/wf_{wallPack}.mat";
            var roofMat = $"/model/wf_custom/wf_{roofPack}.mat";

            var pmd = BuildExtrudedBuildingPmd(localPoly, heightM, roofShape, wallMat, roofMat, wallTint, roofTint);
            if (pmd is null) return null;

            pmd.Save(_customModelDir, token);
            var desc = $"/model/wf_custom/{token}.pmd";
            _registeredModels.Add((token, desc));
            _nextId++;
            return token;
        }

        public void WriteModelDefsSii()
        {
            if (_registeredModels.Count == 0) return;
            Directory.CreateDirectory(_defWorldDir);
            var sb = new StringBuilder();
            sb.AppendLine("SiiNunit");
            sb.AppendLine("{");
            foreach (var (tok, desc) in _registeredModels)
            {
                sb.AppendLine($"model_def : model.{tok}");
                sb.AppendLine("{");
                sb.AppendLine($"\tmodel_desc: \"{desc}\"");
                sb.AppendLine("}");
                sb.AppendLine();
            }
            sb.AppendLine("}");
            File.WriteAllText(Path.Combine(_defWorldDir, "model.wf_custom.sii"), sb.ToString(), new UTF8Encoding(false));
        }
    }

    public static string ResolveRegionalArchitecturalZone(double lat, double lon)
    {
        // East & Southeast Asia (Singapore, Japan, Korea, China, Taiwan, HK, Malaysia, Thailand, Indonesia, Vietnam, India)
        if (lon >= 68.0 && lon <= 150.0 && lat >= -12.0 && lat <= 52.0) return "asia";
        // Alpine core (Switzerland, Austria, Liechtenstein, Dolomites/Tyrol)
        if (lat >= 45.5 && lat <= 48.0 && lon >= 5.8 && lon <= 16.5) return "alpine";
        // North America & UK / Ireland / Australia / NZ
        if ((lon <= -50.0 && lat >= 24.0)
            || (lat >= 49.8 && lat <= 61.0 && lon >= -10.5 && lon <= 2.0)
            || (lat <= -10.0 && lon >= 110.0)) return "anglo_na";
        // Latin America, Mediterranean, Middle East, Africa
        if (lat < 43.5 && (lon < 68.0 || lon < -30.0)) return "tropical_med";
        return "europe";
    }

    public static (string WallPack, string RoofPack) SelectPacksForBuilding(
        BuildingDto b,
        string regionZone,
        bool isPinnedHome)
    {
        var use = (b.UseKind ?? "").ToLowerInvariant();
        var mat = (b.Material ?? "").ToLowerInvariant();
        var h = Math.Clamp(b.HeightM > 1f ? b.HeightM : b.Floors * 3.1f, 4f, 180f);

        string wall;
        if (isPinnedHome || use is "detached" or "semidetached_house" or "house" or "bungalow" or "villa" or "farm" or "cabin" or "terrace")
        {
            wall = regionZone == "alpine" ? "alpine"
                : (mat.Contains("brick") ? "us_brick" : "home_suburb");
        }
        else if (use is "church" or "cathedral" or "chapel" or "museum" or "townhall" or "civic" or "palace" or "castle" or "station" or "train_station" or "university" or "theatre")
        {
            wall = "civic_stone";
        }
        else if (use is "industrial" or "warehouse" or "factory" or "hangar" or "manufacture")
        {
            wall = "industrial";
        }
        else if (mat.Contains("glass") || (h >= 34f && regionZone is "anglo_na" or "asia"))
        {
            wall = regionZone == "asia" && use is "apartments" or "residential" ? "asian_hdb" : "us_glass";
        }
        else if (mat.Contains("brick"))
        {
            wall = "us_brick";
        }
        else if (regionZone == "asia")
        {
            wall = h >= 18f ? "asian_hdb" : "asian_shop";
        }
        else if (regionZone == "alpine")
        {
            wall = h <= 14f ? "alpine" : "eu_classic";
        }
        else if (regionZone == "tropical_med")
        {
            wall = h >= 36f ? "us_glass" : "tropical";
        }
        else if (regionZone == "anglo_na")
        {
            wall = h >= 26f ? "us_glass" : "us_brick";
        }
        else
        {
            wall = use is "shop" or "retail" or "commercial" or "hotel" or "office" && h >= 26f ? "us_glass" : "eu_classic";
        }

        string roof;
        if (use is "church" or "cathedral" or "museum" or "palace" or "castle" || (b.RoofColor ?? "").Contains("green", StringComparison.OrdinalIgnoreCase))
            roof = "roof_copper";
        else if (h >= 19f || (b.RoofShape ?? "").Equals("flat", StringComparison.OrdinalIgnoreCase) && h >= 14f)
            roof = "roof_flat";
        else if (regionZone is "europe" or "tropical_med" or "asia" && wall is not ("us_glass" or "industrial"))
            roof = (b.Id % 3 == 0) ? "roof_slate" : "roof_terracotta";
        else
            roof = "roof_slate";

        return (wall, roof);
    }

    public static (int Placed, int Roadside, int Landmarks) PlaceProceduralHeroBuildings(
        Map map,
        CustomAssetRegistry registry,
        TileVectorsDto tile,
        float offX,
        float offZ,
        double originLat,
        double originLon,
        LivingCityBuilder.RoadSpatialIndex roadIndex,
        List<(Vector2 Center, float Radius)> reservedZones,
        Vector2 spawnPos2D,
        Vector2? userHomePos2D,
        HashSet<ulong> placedBuildingIds,
        List<Vector2> outBuildingCenters2D,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants,
        Func<float, float, float>? sampleConformedSurfaceY,
        int maxHeroBuildingsPerTile = 80)
    {
        if (tile.Buildings.Count == 0 || maxHeroBuildingsPerTile <= 0) return (0, 0, 0);

        var regionZone = ResolveRegionalArchitecturalZone(originLat, originLon);
        var placed = 0;
        var roadside = 0;
        var landmarks = 0;

        // Score candidate buildings: pinned home FIRST, then iconic skyline towers, real-color/named roadside
        // houses & landmarks along the starter corridor and main streets!
        var candidates = new List<(BuildingDto B, Vector2 Center, float Radius, float DistToRoad, bool IsHome, float Score)>();
        foreach (var b in tile.Buildings)
        {
            if (placedBuildingIds.Contains(b.Id)) continue;
            if (b.FootprintXy.Count < 3 || b.FootprintXy.Count > 48) continue;

            float mnX = float.MaxValue, mxX = float.MinValue, mnZ = float.MaxValue, mxZ = float.MinValue;
            double sx = 0, sz = 0;
            var validCoords = true;
            foreach (var p in b.FootprintXy)
            {
                if (p is null || p.Length < 2 || !double.IsFinite(p[0]) || !double.IsFinite(p[1])) { validCoords = false; break; }
                var wx = (float)p[0] + offX;
                var wz = (float)p[1] + offZ;
                sx += wx; sz += wz;
                if (wx < mnX) mnX = wx; if (wx > mxX) mxX = wx;
                if (wz < mnZ) mnZ = wz; if (wz > mxZ) mxZ = wz;
            }
            if (!validCoords) continue;

            var w = mxX - mnX;
            var d = mxZ - mnZ;
            if (w < 4.5f || d < 4.5f || w > 95f || d > 95f) continue;
            var center = new Vector2((float)(sx / b.FootprintXy.Count), (float)(sz / b.FootprintXy.Count));
            if (center.X < offX + 24f || center.X > offX + 3976f || center.Y < offZ + 24f || center.Y > offZ + 3976f) continue;
            if (tile.Landcover is not null && tile.Landcover.Sample(center.X - offX, center.Y - offZ, 4000f) == 5) continue;

            var rad = MathF.Sqrt(w * w + d * d) * 0.5f;
            var isHome = userHomePos2D.HasValue && Vector2.Distance(center, userHomePos2D.Value) <= MathF.Max(rad + 25f, 45f);
            var (roadDist, _, _, _, _) = roadIndex.Query(center, MathF.Max(80f, rad + 20f));
            if (!isHome && roadDist > 68f) continue;

            var h = Math.Clamp(b.HeightM > 1f ? b.HeightM : b.Floors * 3.1f, 4f, 160f);
            var distSpawn = Vector2.Distance(center, spawnPos2D);
            var hasOsmStyle = !string.IsNullOrWhiteSpace(b.RoofColor) || !string.IsNullOrWhiteSpace(b.Material)
                || !string.Equals(b.RoofShape, "flat", StringComparison.OrdinalIgnoreCase);

            var score = (isHome ? 10_000f : 0f)
                + (b.Landmark ? 180f : 0f)
                + (h >= 28f ? 140f + MathF.Min(h, 120f) : h * 1.4f)
                + (distSpawn <= 320f ? 260f - distSpawn * 0.65f : 0f)
                + (roadDist <= 28f ? 110f : 30f)
                + (hasOsmStyle ? 65f : 0f)
                + (regionZone is "asia" or "anglo_na" or "tropical_med" ? 45f : 0f);

            candidates.Add((b, center, rad, roadDist, isHome, score));
        }

        var placedCustomFootprints = new List<(Vector2 Center, float HalfSpan)>();
        foreach (var cand in candidates.OrderByDescending(c => c.Score))
        {
            if (placed >= maxHeroBuildingsPerTile) break;
            var b = cand.B;
            var center = cand.Center;

            // Clean local polygon centered at (0, 0) in SCS (X, Z)
            var localPoly = CleanFootprintPolygon(b.FootprintXy, offX, offZ, center);
            if (localPoly.Count < 3) continue;

            // Strict exact polygon-to-circle clearance against spawn & reserved prefab yards / trailer bays!
            if (PolygonDistanceToPoint2D(center, localPoly, spawnPos2D) < 10.0f) continue;
            var hitsReserved = false;
            foreach (var rz in reservedZones)
            {
                if (PolygonDistanceToPoint2D(center, localPoly, rz.Center) < rz.Radius + 1.5f)
                {
                    hitsReserved = true;
                    break;
                }
            }
            if (hitsReserved) continue;

            // Tight neighbor clearance against already-placed custom procedural buildings (allows real dense city blocks!)
            var candSpan = cand.Radius * 0.65f;
            var hitsCustom = false;
            foreach (var other in placedCustomFootprints)
            {
                var mr = other.HalfSpan + candSpan + 1.0f;
                if (Vector2.DistanceSquared(center, other.Center) < mr * mr) { hitsCustom = true; break; }
            }
            if (hitsCustom) continue;

            // Dense <= 4m perimeter edge sampling AND polygon-interior road containment check so long warehouse
            // walls can NEVER slice across a carriageway or trap a road inside a colliding building!
            var hitsRoad = false;
            var (_, centerAllow, _, centerProj, _) = roadIndex.Query(center, cand.Radius + 18f);
            if (centerAllow < 0.8f || PointInPolygon2D(centerProj - center, localPoly))
                hitsRoad = true;

            for (var i = 0; !hitsRoad && i < localPoly.Count; i++)
            {
                var pA = center + localPoly[i];
                var pB = center + localPoly[(i + 1) % localPoly.Count];
                var edgeLen = Vector2.Distance(pA, pB);
                var steps = Math.Max(2, (int)MathF.Ceiling(edgeLen / 4.0f));
                for (var s = 0; s <= steps; s++)
                {
                    var probe = Vector2.Lerp(pA, pB, s / (float)steps);
                    var (_, allow, _, _, _) = roadIndex.Query(probe, 45f);
                    if (allow < 0.8f) { hitsRoad = true; break; }
                }
            }
            if (hitsRoad) continue;

            var heightM = Math.Clamp(b.HeightM > 1f ? b.HeightM : b.Floors * 3.1f, 4.2f, 150f);
            var roofShape = ResolveEffectiveRoofShape(b, heightM, localPoly.Count, regionZone);
            var (wallPack, roofPack) = SelectPacksForBuilding(b, regionZone, cand.IsHome);
            var wallTint = ResolveOsmTint(b.RoofColor, isRoof: false, b.Id);
            var roofTint = ResolveOsmTint(b.RoofColor, isRoof: true, b.Id);

            var token = registry.EmitBuildingModel(localPoly, heightM, roofShape, wallPack, roofPack, wallTint, roofTint);
            if (string.IsNullOrWhiteSpace(token)) continue;

            // Ground at minimum of center & perimeter corners so sloped terrain never leaves floating corners!
            var gy = SampleFootprintMinY(center, localPoly, offX, offZ, sampleConformedSurfaceY, tile.Elevation, b.GroundY);
            var md = ScsModel.Add(map, new Vector3(center.X, gy, center.Y), new Token(token), "default", "default");
            md.Node.Rotation = Quaternion.Identity;
            md.Collision = true;
            md.ViewDistance = heightM >= 28f || b.Landmark ? (ushort)1500
                : heightM >= 16f ? (ushort)1200
                : heightM >= 10f ? (ushort)800
                : (ushort)550;

            placedBuildingIds.Add(b.Id);
            outBuildingCenters2D.Add(center);
            placedCustomFootprints.Add((center, candSpan));
            reservedZones.Add((center, candSpan));
            outUniqueModels.Add(token);
            outUniqueLookVariants.Add($"{token}|default|default");
            placed++;
            if (cand.DistToRoad <= 95f) roadside++;
            if (b.Landmark) landmarks++;
        }

        return (placed, roadside, landmarks);
    }

    private static float SampleFootprintMinY(
        Vector2 center,
        List<Vector2> localPoly,
        float offX,
        float offZ,
        Func<float, float, float>? sampleConformedSurfaceY,
        ElevationGridDto? elevation,
        float fallbackY)
    {
        float S(float wx, float wz)
        {
            var lx = wx - offX;
            var lz = wz - offZ;
            if (sampleConformedSurfaceY is not null) return sampleConformedSurfaceY(lx, lz);
            return elevation?.Sample(lx, lz, 4000f) ?? fallbackY;
        }

        var minY = S(center.X, center.Y);
        foreach (var lp in localPoly)
        {
            var y = S(center.X + lp.X, center.Y + lp.Y);
            if (y < minY) minY = y;
        }
        return minY;
    }

    private static string ResolveEffectiveRoofShape(BuildingDto b, float heightM, int vertCount, string regionZone)
    {
        var raw = (b.RoofShape ?? "").Trim().ToLowerInvariant();
        if (raw is "gabled" or "gable" or "pitched") return "gabled";
        if (raw is "hipped" or "half-hipped" or "mansard") return "hipped";
        if (raw is "pyramidal" or "dome" or "onion" or "cone" or "tent") return "pyramidal";
        if (raw == "flat" && heightM >= 13f) return "flat";

        var use = (b.UseKind ?? "").ToLowerInvariant();
        if (use is "church" or "cathedral" or "chapel" or "tower") return "pyramidal";
        if (heightM <= 11.5f && vertCount is >= 3 and <= 8 && use is not ("industrial" or "warehouse" or "commercial" or "supermarket" or "office"))
        {
            return regionZone == "alpine" ? "gabled" : ((b.Id % 2 == 0) ? "gabled" : "hipped");
        }
        return "flat";
    }

    private static Color ResolveOsmTint(string? combinedColor, bool isRoof, ulong seedId)
    {
        // In SCS eut2.dif.spec.rfx, Vertex.Color (128, 128, 128) = neutral 1.0x multiplier!
        const int neutral = 128;
        if (!string.IsNullOrWhiteSpace(combinedColor))
        {
            var prefix = isRoof ? "roof:" : "wall:";
            string? val = null;
            foreach (var part in combinedColor.Split('|', StringSplitOptions.RemoveEmptyEntries))
            {
                if (part.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                {
                    val = part[prefix.Length..].Trim().ToLowerInvariant();
                    break;
                }
            }
            if (val is null && !combinedColor.Contains(':')) val = combinedColor.Trim().ToLowerInvariant();
            if (!string.IsNullOrWhiteSpace(val))
            {
                var parsed = ParseCssOrNamedColor(val);
                if (parsed.HasValue)
                {
                    // Gentle tint blend around neutral 128 so textures stay natural, never blown out or pitch-black!
                    var c = parsed.Value;
                    int Blend(byte ch) => Math.Clamp((int)MathF.Round(neutral * 0.52f + (ch / 255f) * 142f * 0.48f), 78, 168);
                    return Color.FromArgb(255, Blend(c.R), Blend(c.G), Blend(c.B));
                }
            }
        }

        // Subtle deterministic warmth/coolness variation per building so adjacent homes never look flatly identical
        var delta = (int)(seedId % 17UL) - 8;
        var r = Math.Clamp(neutral + delta, 114, 144);
        var g = Math.Clamp(neutral + (delta * 2) / 3, 114, 142);
        var b = Math.Clamp(neutral - delta / 2, 114, 142);
        return Color.FromArgb(255, r, g, b);
    }

    private static Color? ParseCssOrNamedColor(string raw)
    {
        if (raw.StartsWith('#') && raw.Length == 7
            && byte.TryParse(raw.AsSpan(1, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var hr)
            && byte.TryParse(raw.AsSpan(3, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var hg)
            && byte.TryParse(raw.AsSpan(5, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var hb))
        {
            return Color.FromArgb(255, hr, hg, hb);
        }
        return raw switch
        {
            "white" or "ivory" or "snow" => Color.FromArgb(255, 244, 242, 236),
            "beige" or "cream" or "sand" or "tan" or "ochre" => Color.FromArgb(255, 234, 216, 182),
            "yellow" or "gold" => Color.FromArgb(255, 238, 212, 128),
            "orange" or "terracotta" or "salmon" or "coral" => Color.FromArgb(255, 224, 152, 108),
            "red" or "brick" or "maroon" or "crimson" => Color.FromArgb(255, 188, 96, 82),
            "pink" or "rose" => Color.FromArgb(255, 232, 184, 188),
            "brown" or "chocolate" or "umber" => Color.FromArgb(255, 154, 116, 88),
            "green" or "olive" or "sage" or "mint" => Color.FromArgb(255, 162, 198, 164),
            "blue" or "lightblue" or "cyan" or "teal" => Color.FromArgb(255, 158, 192, 224),
            "grey" or "gray" or "silver" or "lightgrey" => Color.FromArgb(255, 186, 190, 194),
            "darkgrey" or "darkgray" or "charcoal" or "slate" or "black" => Color.FromArgb(255, 116, 120, 128),
            _ => null,
        };
    }

    private static List<Vector2> CleanFootprintPolygon(List<double[]> raw, float offX, float offZ, Vector2 center)
    {
        var pts = new List<Vector2>(raw.Count);
        foreach (var p in raw)
        {
            var v = new Vector2((float)p[0] + offX - center.X, (float)p[1] + offZ - center.Y);
            if (pts.Count == 0 || Vector2.DistanceSquared(pts[^1], v) >= 0.25f)
                pts.Add(v);
        }
        if (pts.Count >= 2 && Vector2.DistanceSquared(pts[0], pts[^1]) < 0.25f)
            pts.RemoveAt(pts.Count - 1);
        if (pts.Count < 3) return [];

        // Enforce screen-clockwise winding in (X right, Z south/down): signedArea2 > 0 means
        // edge A->B has interior to its RIGHT (i.e. Up x (B-A) points strictly OUTWARD!).
        double area2 = 0;
        for (var i = 0; i < pts.Count; i++)
        {
            var a = pts[i];
            var b = pts[(i + 1) % pts.Count];
            area2 += (double)a.X * b.Y - (double)b.X * a.Y;
        }
        if (Math.Abs(area2) < 6.0) return [];
        if (area2 < 0) pts.Reverse();
        return pts;
    }

    public static PmdModel? BuildExtrudedBuildingPmd(
        List<Vector2> poly,
        float heightM,
        string roofShape,
        string wallMatPath,
        string roofMatPath,
        Color wallTint,
        Color roofTint)
    {
        if (poly.Count < 3) return null;

        const float baseDrop = -1.1f; // anchor below ground on sloped hills so buildings NEVER float!
        var wallPiece = CreateTexturedPiece(materialIdx: 0);
        var roofPiece = CreateTexturedPiece(materialIdx: 1);

        // Helper enforcing exact SCS CW front-face winding: Cross(B - A, C - A) · outwardNormal < 0!
        static void AddTri(Piece pc, Vector3 p0, Vector3 p1, Vector3 p2, Vector3 normal, Vector2 uv0, Vector2 uv1, Vector2 uv2, Color col)
        {
            if (pc.Vertices.Count + 3 > ushort.MaxValue) return;
            var n = normal.LengthSquared() > 1e-6f ? Vector3.Normalize(normal) : Vector3.UnitY;
            var cross = Vector3.Cross(p1 - p0, p2 - p0);
            if (cross.LengthSquared() < 1e-8f) return;
            var flip = Vector3.Dot(cross, n) > 0f;

            var i0 = (ushort)pc.Vertices.Count;
            pc.Vertices.Add(MakeVert(p0, n, uv0, col));
            pc.Vertices.Add(MakeVert(flip ? p2 : p1, n, flip ? uv2 : uv1, col));
            pc.Vertices.Add(MakeVert(flip ? p1 : p2, n, flip ? uv1 : uv2, col));
            pc.Triangles.Add(new Triangle(i0, (ushort)(i0 + 1), (ushort)(i0 + 2)));
        }

        static void AddQuad(Piece pc, Vector3 bl, Vector3 br, Vector3 tr, Vector3 tl, Vector3 normal, Vector2 uvBl, Vector2 uvBr, Vector2 uvTr, Vector2 uvTl, Color col)
        {
            AddTri(pc, bl, br, tr, normal, uvBl, uvBr, uvTr, col);
            AddTri(pc, bl, tr, tl, normal, uvBl, uvTr, uvTl, col);
        }

        // 1. Extrude perimeter walls around exact real-world OSM polygon with continuous horizontal UV
        // accumulation so curved towers / rotundas & multi-vertex facades NEVER suffer vertical-stripe stretching!
        var vStories = MathF.Max(1f, heightM / 3.2f);
        var uAccum = 0f;
        for (var i = 0; i < poly.Count; i++)
        {
            var a = poly[i];
            var b = poly[(i + 1) % poly.Count];
            var edge = b - a;
            var edgeLen = edge.Length();
            if (edgeLen < 0.25f) continue;

            // For area2 > 0 in (X right, Z down), outward normal is (edge.Y, 0, -edge.X) normalized!
            var outN = Vector3.Normalize(new Vector3(edge.Y, 0f, -edge.X));
            var bl = new Vector3(a.X, baseDrop, a.Y);
            var br = new Vector3(b.X, baseDrop, b.Y);
            var tr = new Vector3(b.X, heightM, b.Y);
            var tl = new Vector3(a.X, heightM, a.Y);

            // Continuous horizontal tiling every 9.0m (reset cleanly on sharp > 45 deg corners >= 6m long)
            var u0 = edgeLen >= 6.0f ? 0f : uAccum;
            var u1 = edgeLen >= 6.0f ? MathF.Max(0.5f, MathF.Round(edgeLen / 4.5f) * 0.5f) : (uAccum + edgeLen / 9.0f);
            uAccum = (uAccum + edgeLen / 9.0f) % 1.0f;

            var vBot = 1.0f;
            // Allow repeating V (< 0) via AddrV=Repeat so tall 30-150m skyscrapers tile crisp multi-story windows!
            var vTop = 1.0f - (vStories / 4.0f);
            AddQuad(wallPiece, bl, br, tr, tl, outN,
                new Vector2(u0, vBot), new Vector2(u1, vBot), new Vector2(u1, vTop), new Vector2(u0, vTop), wallTint);
        }

        // 2. Build real 3D roof matching OSM roof:shape!
        var builtPitched = false;
        if (roofShape is "gabled" or "hipped" && poly.Count == 4)
        {
            // Find the longer pair of opposite edges so the ridge runs naturally along the building length!
            var e01 = Vector2.Distance(poly[0], poly[1]);
            var e12 = Vector2.Distance(poly[1], poly[2]);
            Vector2 p0, p1, p2, p3;
            if (e01 >= e12)
            {
                p0 = poly[0]; p1 = poly[1]; p2 = poly[2]; p3 = poly[3];
            }
            else
            {
                p0 = poly[1]; p1 = poly[2]; p2 = poly[3]; p3 = poly[0];
            }
            var spanLen = 0.5f * (Vector2.Distance(p0, p1) + Vector2.Distance(p3, p2));
            var spanWid = 0.5f * (Vector2.Distance(p1, p2) + Vector2.Distance(p3, p0));
            if (spanLen >= 3f && spanWid >= 3f)
            {
                var ridgeH = Math.Clamp(spanWid * 0.28f, 1.6f, 5.2f);
                var endA = (p0 + p3) * 0.5f;
                var endB = (p1 + p2) * 0.5f;
                var inset = roofShape == "hipped" ? MathF.Min(0.24f, spanWid / (2.4f * spanLen)) : 0f;
                var rA2 = Vector2.Lerp(endA, endB, inset);
                var rB2 = Vector2.Lerp(endB, endA, inset);
                var rA = new Vector3(rA2.X, heightM + ridgeH, rA2.Y);
                var rB = new Vector3(rB2.X, heightM + ridgeH, rB2.Y);
                var v0 = new Vector3(p0.X, heightM, p0.Y);
                var v1 = new Vector3(p1.X, heightM, p1.Y);
                var v2 = new Vector3(p2.X, heightM, p2.Y);
                var v3 = new Vector3(p3.X, heightM, p3.Y);

                // Side slope 1: v0 -> v1 -> rB -> rA
                var n1 = ComputeUpwardNormal(v0, v1, rA);
                AddQuad(roofPiece, v0, v1, rB, rA, n1,
                    new Vector2(0, 0), new Vector2(spanLen / 4f, 0), new Vector2(spanLen / 4f, spanWid / 5f), new Vector2(0, spanWid / 5f), roofTint);
                // Side slope 2: v2 -> v3 -> rA -> rB
                var n2 = ComputeUpwardNormal(v2, v3, rB);
                AddQuad(roofPiece, v2, v3, rA, rB, n2,
                    new Vector2(0, 0), new Vector2(spanLen / 4f, 0), new Vector2(spanLen / 4f, spanWid / 5f), new Vector2(0, spanWid / 5f), roofTint);

                if (roofShape == "hipped")
                {
                    var n3 = ComputeUpwardNormal(v3, v0, rA);
                    var n4 = ComputeUpwardNormal(v1, v2, rB);
                    AddTri(roofPiece, v3, v0, rA, n3, new Vector2(0, 0), new Vector2(spanWid / 4f, 0), new Vector2(spanWid / 8f, spanWid / 5f), roofTint);
                    AddTri(roofPiece, v1, v2, rB, n4, new Vector2(0, 0), new Vector2(spanWid / 4f, 0), new Vector2(spanWid / 8f, spanWid / 5f), roofTint);
                }
                else
                {
                    // Gable triangular end walls
                    var gN1 = Vector3.Normalize(new Vector3(p0.Y - p3.Y, 0f, -(p0.X - p3.X)));
                    var gN2 = Vector3.Normalize(new Vector3(p2.Y - p1.Y, 0f, -(p2.X - p1.X)));
                    AddTri(wallPiece, v3, v0, rA, gN1, new Vector2(0, 0.5f), new Vector2(spanWid / 8f, 0.5f), new Vector2(spanWid / 16f, 0.1f), wallTint);
                    AddTri(wallPiece, v1, v2, rB, gN2, new Vector2(0, 0.5f), new Vector2(spanWid / 8f, 0.5f), new Vector2(spanWid / 16f, 0.1f), wallTint);
                }
                builtPitched = true;
            }
        }
        else if (roofShape == "pyramidal" && PointInPolygon2D(Vector2.Zero, poly))
        {
            var maxR = poly.Max(p => p.Length());
            var peakH = Math.Clamp(maxR * 0.45f, 2.2f, 10.5f);
            var apex = new Vector3(0f, heightM + peakH, 0f);
            for (var i = 0; i < poly.Count; i++)
            {
                var a = new Vector3(poly[i].X, heightM, poly[i].Y);
                var b = new Vector3(poly[(i + 1) % poly.Count].X, heightM, poly[(i + 1) % poly.Count].Y);
                var n = ComputeUpwardNormal(a, b, apex);
                AddTri(roofPiece, a, b, apex, n, new Vector2(0, 0), new Vector2(Vector3.Distance(a, b) / 4f, 0), new Vector2(0.5f, peakH / 4f), roofTint);
            }
            builtPitched = true;
        }

        if (!builtPitched)
        {
            // Flat roof with strict ear-clipping triangulation + architectural parapet lip + rooftop mechanical box!
            var tris = TriangulateSimplePolygon(poly);
            if (tris.Count == 0) return null;
            foreach (var (ia, ib, ic) in tris)
            {
                var a = new Vector3(poly[ia].X, heightM, poly[ia].Y);
                var b = new Vector3(poly[ib].X, heightM, poly[ib].Y);
                var c = new Vector3(poly[ic].X, heightM, poly[ic].Y);
                AddTri(roofPiece, a, b, c, Vector3.UnitY,
                    new Vector2(a.X / 8f, a.Z / 8f), new Vector2(b.X / 8f, b.Z / 8f), new Vector2(c.X / 8f, c.Z / 8f), roofTint);
            }

            // Parapet cornice lip (+0.65m around perimeter)
            var paraH = heightM + 0.65f;
            for (var i = 0; i < poly.Count; i++)
            {
                var a = poly[i];
                var b = poly[(i + 1) % poly.Count];
                var edge = b - a;
                var len = edge.Length();
                if (len < 0.25f) continue;
                var outN = Vector3.Normalize(new Vector3(edge.Y, 0f, -edge.X));
                AddQuad(roofPiece,
                    new Vector3(a.X, heightM, a.Y), new Vector3(b.X, heightM, b.Y),
                    new Vector3(b.X, paraH, b.Y), new Vector3(a.X, paraH, a.Y),
                    outN, new Vector2(0, 0), new Vector2(len / 6f, 0), new Vector2(len / 6f, 0.2f), new Vector2(0, 0.2f), roofTint);
            }

            // Rooftop mechanical / elevator penthouse box on taller urban buildings (>= 14m) ONLY when centroid is strictly inside the footprint!
            if (heightM >= 14f && PointInPolygon2D(Vector2.Zero, poly))
            {
                var edgeDist = PolygonEdgeDistanceToOrigin(poly);
                var boxHalf = Math.Clamp(edgeDist * 0.42f, 0f, 4.8f);
                var boxH = Math.Clamp(heightM * 0.08f, 2.0f, 3.6f);
                if (boxHalf >= 1.5f)
                {
                    AddBox(roofPiece, new Vector3(0f, heightM, 0f), boxHalf, boxH, boxHalf, roofTint, AddQuad);
                }
            }
        }

        if (wallPiece.Triangles.Count == 0 || roofPiece.Triangles.Count == 0) return null;
        FinalizePieceBounds(wallPiece);
        FinalizePieceBounds(roofPiece);

        var part = new Part("default");
        part.Pieces.Add(wallPiece);
        part.Pieces.Add(roofPiece);

        // TruckLib.Models.Model() initializes default empty Looks/Variants/Parts — clear them first so
        // MaterialCount = Looks[0].Materials.Count == 2 and the PMD header/offsets serialize cleanly!
        var model = new PmdModel();
        model.Parts.Clear();
        model.Looks.Clear();
        model.Variants.Clear();
        model.Parts.Add(part);

        var look = new Look("default");
        look.Materials.Add(wallMatPath);
        look.Materials.Add(roofMatPath);
        model.Looks.Add(look);

        var variant = new Variant("default");
        variant.Attributes.Add(new PartAttribute { Tag = "visible", Type = 0, Value = 1 });
        model.Variants.Add(variant);

        var bbMin = Vector3.Min(wallPiece.BoundingBox.Start, roofPiece.BoundingBox.Start);
        var bbMax = Vector3.Max(wallPiece.BoundingBox.End, roofPiece.BoundingBox.End);
        model.BoundingBox = new AxisAlignedBox { Start = bbMin, End = bbMax };
        model.BoundingBoxCenter = (bbMin + bbMax) * 0.5f;
        model.BoundingBoxDiagonalSize = Vector3.Distance(bbMin, bbMax);
        return model;
    }

    private static void AddBox(
        Piece pc,
        Vector3 baseCenter,
        float hx,
        float height,
        float hz,
        Color col,
        Action<Piece, Vector3, Vector3, Vector3, Vector3, Vector3, Vector2, Vector2, Vector2, Vector2, Color> addQuad)
    {
        var y0 = baseCenter.Y;
        var y1 = y0 + height;
        var x0 = baseCenter.X - hx; var x1 = baseCenter.X + hx;
        var z0 = baseCenter.Z - hz; var z1 = baseCenter.Z + hz;
        var uv0 = new Vector2(0, 0); var uv1 = new Vector2(1, 0); var uv2 = new Vector2(1, 1); var uv3 = new Vector2(0, 1);
        addQuad(pc, new(x0, y0, z0), new(x1, y0, z0), new(x1, y1, z0), new(x0, y1, z0), -Vector3.UnitZ, uv0, uv1, uv2, uv3, col);
        addQuad(pc, new(x1, y0, z1), new(x0, y0, z1), new(x0, y1, z1), new(x1, y1, z1), Vector3.UnitZ, uv0, uv1, uv2, uv3, col);
        addQuad(pc, new(x1, y0, z0), new(x1, y0, z1), new(x1, y1, z1), new(x1, y1, z0), Vector3.UnitX, uv0, uv1, uv2, uv3, col);
        addQuad(pc, new(x0, y0, z1), new(x0, y0, z0), new(x0, y1, z0), new(x0, y1, z1), -Vector3.UnitX, uv0, uv1, uv2, uv3, col);
        addQuad(pc, new(x0, y1, z0), new(x1, y1, z0), new(x1, y1, z1), new(x0, y1, z1), Vector3.UnitY, uv0, uv1, uv2, uv3, col);
    }

    private static Vector3 ComputeUpwardNormal(Vector3 a, Vector3 b, Vector3 c)
    {
        var n = Vector3.Cross(b - a, c - a);
        if (n.LengthSquared() < 1e-6f) return Vector3.UnitY;
        n = Vector3.Normalize(n);
        return n.Y < 0f ? -n : n;
    }

    private static Piece CreateTexturedPiece(uint materialIdx) => new()
    {
        Material = materialIdx,
        UseTextureCoordinates = true,
        TextureCoordinateWidth = 1,
        TextureCoordinateMask = 0xFFFFFFF0u,
        UseTangents = false,
        UseSecondaryColor = false,
        UseBoneIndexes = false,
        UseBoneWeights = false,
    };

    private static Vertex MakeVert(Vector3 pos, Vector3 nrm, Vector2 uv, Color col) =>
        new(pos, nrm)
        {
            Color = col,
            TextureCoordinates = [uv],
        };

    private static void FinalizePieceBounds(Piece pc)
    {
        var mn = new Vector3(float.MaxValue);
        var mx = new Vector3(float.MinValue);
        foreach (var v in pc.Vertices)
        {
            mn = Vector3.Min(mn, v.Position);
            mx = Vector3.Max(mx, v.Position);
        }
        pc.BoundingBox = new AxisAlignedBox { Start = mn, End = mx };
        pc.BoundingBoxCenter = (mn + mx) * 0.5f;
        pc.BoundingBoxDiagonalSize = Vector3.Distance(mn, mx);
    }

    /// <summary>
    /// Simple ear-clipping triangulator for concave &amp; convex 2D footprints (clockwise screen coords, area2 &gt; 0).
    /// </summary>
    private static List<(int A, int B, int C)> TriangulateSimplePolygon(List<Vector2> poly)
    {
        var result = new List<(int, int, int)>(Math.Max(1, poly.Count - 2));
        if (poly.Count < 3) return result;
        if (poly.Count == 3) { result.Add((0, 1, 2)); return result; }

        var idx = Enumerable.Range(0, poly.Count).ToList();
        var guard = poly.Count * poly.Count;
        while (idx.Count > 3 && guard-- > 0)
        {
            var clipped = false;
            for (var i = 0; i < idx.Count; i++)
            {
                var prev = idx[(i - 1 + idx.Count) % idx.Count];
                var curr = idx[i];
                var next = idx[(i + 1) % idx.Count];
                var a = poly[prev];
                var b = poly[curr];
                var c = poly[next];
                var cross = (b.X - a.X) * (c.Y - a.Y) - (b.Y - a.Y) * (c.X - a.X);
                if (cross <= 1e-4f) continue;

                var anyInside = false;
                for (var j = 0; j < idx.Count; j++)
                {
                    var test = idx[j];
                    if (test == prev || test == curr || test == next) continue;
                    if (PointInTriangle2D(poly[test], a, b, c)) { anyInside = true; break; }
                }
                if (anyInside) continue;

                result.Add((prev, curr, next));
                idx.RemoveAt(i);
                clipped = true;
                break;
            }
            if (!clipped) break;
        }
        if (idx.Count == 3)
        {
            result.Add((idx[0], idx[1], idx[2]));
        }
        // Reject partial/failed triangulations (e.g. self-intersecting OSM footprints) instead of emitting roof holes or exterior fans!
        if (result.Count != poly.Count - 2)
        {
            return [];
        }
        return result;
    }

    internal static bool PointInPolygon2D(Vector2 pt, List<Vector2> poly)
    {
        var inside = false;
        for (int i = 0, j = poly.Count - 1; i < poly.Count; j = i++)
        {
            var pi = poly[i];
            var pj = poly[j];
            var intersect = ((pi.Y > pt.Y) != (pj.Y > pt.Y))
                && (pt.X < (pj.X - pi.X) * (pt.Y - pi.Y) / (pj.Y - pi.Y + 1e-9f) + pi.X);
            if (intersect) inside = !inside;
        }
        return inside;
    }

    private static float PolygonEdgeDistanceToOrigin(List<Vector2> poly)
    {
        var minDist = float.MaxValue;
        for (var i = 0; i < poly.Count; i++)
        {
            var a = poly[i];
            var b = poly[(i + 1) % poly.Count];
            var ab = b - a;
            var l2 = ab.LengthSquared();
            var t = l2 > 1e-6f ? Math.Clamp(Vector2.Dot(-a, ab) / l2, 0f, 1f) : 0f;
            var d = Vector2.Distance(Vector2.Zero, a + ab * t);
            if (d < minDist) minDist = d;
        }
        return minDist == float.MaxValue ? 0f : minDist;
    }

    private static float PolygonDistanceToPoint2D(Vector2 center, List<Vector2> localPoly, Vector2 worldPt)
    {
        var rel = worldPt - center;
        if (PointInPolygon2D(rel, localPoly)) return 0f;
        var minDist = float.MaxValue;
        for (var i = 0; i < localPoly.Count; i++)
        {
            var a = localPoly[i];
            var b = localPoly[(i + 1) % localPoly.Count];
            var ab = b - a;
            var l2 = ab.LengthSquared();
            var t = l2 > 1e-6f ? Math.Clamp(Vector2.Dot(rel - a, ab) / l2, 0f, 1f) : 0f;
            var d = Vector2.Distance(rel, a + ab * t);
            if (d < minDist) minDist = d;
        }
        return minDist;
    }

    private static bool PointInTriangle2D(Vector2 p, Vector2 a, Vector2 b, Vector2 c)
    {
        static float Sign(Vector2 p1, Vector2 p2, Vector2 p3) =>
            (p1.X - p3.X) * (p2.Y - p3.Y) - (p2.X - p3.X) * (p1.Y - p3.Y);
        var d1 = Sign(p, a, b);
        var d2 = Sign(p, b, c);
        var d3 = Sign(p, c, a);
        var hasNeg = (d1 < 0) || (d2 < 0) || (d3 < 0);
        var hasPos = (d1 > 0) || (d2 > 0) || (d3 > 0);
        return !(hasNeg && hasPos);
    }

    // ==================== PROCEDURAL ARCHITECTURAL TEXTURE PAINTERS & DXT1 DDS ENCODER ====================

    private static byte[] PaintWallTexture512(string pack)
    {
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];

        // HDR-calibrated architectural wall palettes (sRGB 145..188 prevents noon-sun blowout under ETS2 1.62 bloom!)
        var (baseR, baseG, baseB, trimR, trimG, trimB, glassR, glassG, glassB, rows, cols) = pack switch
        {
            "asian_hdb"   => (186, 184, 176, 132, 138, 144, 52, 72, 88, 4, 6),
            "asian_shop"  => (192, 174, 148, 108, 78, 58, 48, 62, 74, 4, 5),
            "us_glass"    => (64, 88, 114, 42, 50, 60, 88, 122, 156, 5, 8),
            "us_brick"    => (152, 82, 66, 182, 170, 152, 46, 58, 72, 4, 5),
            "eu_classic"  => (184, 170, 148, 148, 136, 116, 46, 58, 72, 4, 5),
            "alpine"      => (154, 108, 68, 96, 64, 38, 46, 56, 68, 4, 4),
            "tropical"    => (194, 176, 152, 162, 118, 86, 50, 64, 76, 4, 5),
            "home_suburb" => (188, 184, 176, 118, 98, 82, 56, 78, 100, 4, 4),
            "civic_stone" => (174, 168, 156, 142, 136, 122, 48, 60, 74, 4, 5),
            _             => (146, 152, 158, 108, 114, 122, 54, 68, 82, 4, 6),
        };

        var rowH = H / rows;
        var colW = W / cols;

        for (var y = 0; y < H; y++)
        {
            var storyFromTop = y / rowH;
            var isGroundFloor = storyFromTop == rows - 1;
            var ly = y % rowH;
            var noiseRow = ((y * 73) ^ (y >> 2)) & 7;

            for (var x = 0; x < W; x++)
            {
                var colIdx = x / colW;
                var lx = x % colW;
                var grain = (((x * 37 + y * 91) ^ ((x >> 2) * 17)) & 15) - 7;

                int r = baseR + grain / 2;
                int g = baseG + grain / 2;
                int b = baseB + grain / 2;

                // Subtle brick / stone ashlar / siding / corrugated steel surface pattern
                if (pack == "us_brick")
                {
                    var brickRow = y / 10;
                    var offset = (brickRow % 2) * 14;
                    var isMortar = (y % 10 == 0) || ((x + offset) % 28 == 0);
                    if (isMortar) { r = 192; g = 186; b = 174; }
                    else { var bv = ((brickRow * 13 + (x + offset) / 28 * 29) & 15) - 7; r += bv; g += bv / 2; }
                }
                else if (pack == "alpine")
                {
                    if (isGroundFloor) { r = 188 + grain; g = 184 + grain; b = 176 + grain; } // stone ground base
                    else if (y % 12 == 0) { r -= 26; g -= 20; b -= 14; } // horizontal timber planks
                }
                else if (pack == "civic_stone" || pack == "eu_classic")
                {
                    if (isGroundFloor && y % 16 < 2) { r -= 20; g -= 20; b -= 18; } // rusticated stone base
                    if (ly < 6) { r = trimR; g = trimG; b = trimB; } // string-course cornice
                }
                else if (pack == "industrial")
                {
                    if ((x % 12) < 4) { r -= 14; g -= 14; b -= 12; } // corrugated vertical ribs
                    if (isGroundFloor && ly > rowH / 2) { r = 138; g = 140; b = 144; } // concrete dado
                }
                else if (pack == "asian_hdb" || pack == "tropical")
                {
                    if (ly < 9 || ly > rowH - 7) { r = trimR; g = trimG; b = trimB; } // horizontal floor slabs
                }
                else if (pack == "home_suburb")
                {
                    if (y % 14 == 0) { r -= 12; g -= 12; b -= 10; } // crisp clapboard siding lines
                }

                // Windows, mullions, balconies, and welcoming ground-floor doors / storefronts
                var winPadX = pack == "us_glass" ? 4 : (pack == "asian_hdb" ? 10 : 18);
                var winTop = pack == "us_glass" ? 6 : 22;
                var winBot = isGroundFloor && pack is "home_suburb" or "asian_shop" or "eu_classic" or "us_brick"
                    ? rowH - 4
                    : rowH - (pack == "us_glass" ? 8 : 22);

                var isFrontDoor = isGroundFloor && colIdx == cols / 2 && pack is "home_suburb" or "us_brick" or "alpine" or "eu_classic";
                if (isFrontDoor && lx >= colW / 2 - 18 && lx <= colW / 2 + 18 && ly >= 26)
                {
                    if (ly <= 32 || lx <= colW / 2 - 14 || lx >= colW / 2 + 14)
                    { r = trimR; g = trimG; b = trimB; } // door frame & lintel
                    else
                    { r = 112; g = 74; b = 52; } // warm wooden front entry door
                    if (ly >= 42 && ly <= 64 && Math.Abs(lx - colW / 2) <= 9)
                    { r = 186; g = 204; b = 216; } // upper door glass panel
                }
                else if (lx >= winPadX && lx < colW - winPadX && ly >= winTop && ly < winBot)
                {
                    // Outer frame & window sill
                    var onFrame = lx < winPadX + 4 || lx >= colW - winPadX - 4 || ly < winTop + 4 || ly >= winBot - 5;
                    var onMullion = Math.Abs(lx - colW / 2) <= 1 || Math.Abs(ly - (winTop + winBot) / 2) <= 1;
                    if (onFrame || onMullion)
                    {
                        r = trimR - 18; g = trimG - 18; b = trimB - 16;
                    }
                    else
                    {
                        // Interior window reflection + subtle warm lit rooms / curtains
                        var cellSeed = (storyFromTop * 19 + colIdx * 37) % 11;
                        var skyGrad = (ly - winTop) * 28 / Math.Max(1, winBot - winTop);
                        if (cellSeed is 2 or 6 or 9)
                        {
                            // Warm softly lit room / curtains
                            r = glassR + 72 - skyGrad / 2;
                            g = glassG + 58 - skyGrad / 2;
                            b = glassB + 18;
                        }
                        else
                        {
                            r = glassR + skyGrad + noiseRow;
                            g = glassG + skyGrad + noiseRow;
                            b = glassB + skyGrad + 10 + noiseRow;
                        }
                        // Ground-floor awning / storefront band on shops
                        if (isGroundFloor && pack is "asian_shop" or "eu_classic" && ly < winTop + 16)
                        {
                            var stripe = ((x / 12) % 2) == 0;
                            r = stripe ? 176 : 232; g = stripe ? 58 : 226; b = stripe ? 52 : 212;
                        }
                    }
                }
                else if (pack is "eu_classic" or "asian_hdb" or "tropical" && !isGroundFloor
                    && lx >= winPadX - 4 && lx < colW - winPadX + 4 && ly >= winBot - 16 && ly < winBot + 4 && (lx % 6 < 2 || ly < winBot - 13))
                {
                    // Balcony balustrade / wrought-iron Juliet railing
                    r = 68; g = 72; b = 78;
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

    private static byte[] PaintRoofTexture512(string pack)
    {
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var grain = (((x * 53 + y * 97) ^ ((x >> 3) * 31)) & 15) - 7;
                int r, g, b;
                if (pack == "roof_terracotta")
                {
                    var tileRow = y / 16;
                    var tileCol = (x + (tileRow % 2) * 8) / 16;
                    var tv = ((tileRow * 17 + tileCol * 31) & 15) - 7;
                    var seam = (y % 16 < 2) || ((x + (tileRow % 2) * 8) % 16 < 2);
                    r = (seam ? 132 : 186) + tv + grain / 2;
                    g = (seam ? 66 : 94) + tv / 2 + grain / 2;
                    b = (seam ? 48 : 64) + grain / 2;
                }
                else if (pack == "roof_slate")
                {
                    var tileRow = y / 18;
                    var off = (tileRow % 2) * 12;
                    var seam = (y % 18 < 2) || ((x + off) % 24 < 2);
                    var tv = ((tileRow * 23 + (x + off) / 24 * 19) & 15) - 7;
                    r = (seam ? 54 : 78) + tv / 2 + grain / 2;
                    g = (seam ? 58 : 84) + tv / 2 + grain / 2;
                    b = (seam ? 66 : 94) + tv / 2 + grain / 2;
                }
                else if (pack == "roof_copper")
                {
                    var rib = (x % 32) < 3;
                    r = (rib ? 64 : 84) + grain;
                    g = (rib ? 104 : 126) + grain;
                    b = (rib ? 92 : 114) + grain;
                }
                else // roof_flat
                {
                    var grid = (x % 64 < 2) || (y % 64 < 2);
                    r = (grid ? 116 : 136) + grain;
                    g = (grid ? 118 : 138) + grain;
                    b = (grid ? 120 : 140) + grain;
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

    private static void WriteDxt1DdsAndTobjAndMat(string dir, string baseName, byte[] rgba, int width, int height, float shininess, float spec)
    {
        var ddsPath = Path.Combine(dir, $"{baseName}.dds");
        var tobjPath = Path.Combine(dir, $"{baseName}.tobj");
        var matPath = Path.Combine(dir, $"{baseName}.mat");

        WriteMipmappedDxt1Dds(ddsPath, rgba, width, height);

        var tobj = new Tobj
        {
            Type = TobjType.Map2D,
            MagFilter = TobjFilter.Default,
            MinFilter = TobjFilter.Default,
            MipFilter = TobjMipFilter.Default,
            AddrU = TobjAddr.Repeat,
            AddrV = TobjAddr.Repeat,
            AddrW = TobjAddr.ClampToEdge,
            Compress = true,
            Anisotropic = true,
            ColorSpace = TobjColorSpace.Srgb,
            TexturePath = $"/model/wf_custom/{baseName}.dds",
            Unknown4 = 1,
            Unknown10 = 1,
        };
        tobj.Save(tobjPath);

        var mat = string.Format(
            CultureInfo.InvariantCulture,
            "effect : \"eut2.dif.spec.rfx\" {{\n" +
            "\tadditional_ambient : 0.000000\n" +
            "\tdiffuse : {{ 0.820000 , 0.820000 , 0.820000 }}\n" +
            "\treflection : 0.000000\n" +
            "\tshininess : {0:F6}\n" +
            "\tspecular : {{ {1:F6} , {1:F6} , {1:F6} }}\n" +
            "\ttexture : \"texture_base\" {{\n" +
            "\t\tsource : \"/model/wf_custom/{2}.tobj\"\n" +
            "\t\tsampler : default\n" +
            "\t}}\n" +
            "}}\n",
            shininess, spec, baseName);
        File.WriteAllText(matPath, mat, new UTF8Encoding(false));
    }

    private static void WriteMipmappedDxt1Dds(string path, byte[] topRgba, int w, int h)
    {
        var mips = new List<(int W, int H, byte[] Rgba)> { (w, h, topRgba) };
        var curW = w;
        var curH = h;
        var cur = topRgba;
        while (curW > 1 || curH > 1)
        {
            var nw = Math.Max(1, curW / 2);
            var nh = Math.Max(1, curH / 2);
            var next = new byte[nw * nh * 4];
            for (var y = 0; y < nh; y++)
            {
                for (var x = 0; x < nw; x++)
                {
                    int sr = 0, sg = 0, sb = 0, cnt = 0;
                    for (var dy = 0; dy < 2; dy++)
                    {
                        var sy = Math.Min(curH - 1, y * 2 + dy);
                        for (var dx = 0; dx < 2; dx++)
                        {
                            var sx = Math.Min(curW - 1, x * 2 + dx);
                            var si = (sy * curW + sx) * 4;
                            sr += cur[si]; sg += cur[si + 1]; sb += cur[si + 2]; cnt++;
                        }
                    }
                    var di = (y * nw + x) * 4;
                    next[di] = (byte)(sr / cnt);
                    next[di + 1] = (byte)(sg / cnt);
                    next[di + 2] = (byte)(sb / cnt);
                    next[di + 3] = 255;
                }
            }
            mips.Add((nw, nh, next));
            curW = nw; curH = nh; cur = next;
        }

        using var fs = File.Create(path);
        using var bw = new BinaryWriter(fs);

        // 128-byte standard DDS header (DXT1 / BC1)
        bw.Write(Encoding.ASCII.GetBytes("DDS "));
        bw.Write(124u); // dwSize
        bw.Write(0x000A1007u); // DDSD_CAPS | HEIGHT | WIDTH | PIXELFORMAT | MIPMAPCOUNT | LINEARSIZE
        bw.Write((uint)h);
        bw.Write((uint)w);
        bw.Write((uint)(Math.Max(1, (w + 3) / 4) * Math.Max(1, (h + 3) / 4) * 8)); // pitchOrLinearSize
        bw.Write(0u); // dwDepth
        bw.Write((uint)mips.Count); // dwMipMapCount
        for (var i = 0; i < 11; i++) bw.Write(0u); // dwReserved1[11]
        // DDS_PIXELFORMAT (32 bytes)
        bw.Write(32u); // dwSize
        bw.Write(0x4u); // DDPF_FOURCC
        bw.Write(Encoding.ASCII.GetBytes("DXT1"));
        bw.Write(0u); bw.Write(0u); bw.Write(0u); bw.Write(0u); bw.Write(0u);
        // dwCaps..dwReserved2 (20 bytes)
        bw.Write(0x00401008u); // DDSCAPS_COMPLEX | DDSCAPS_MIPMAP | DDSCAPS_TEXTURE
        bw.Write(0u); bw.Write(0u); bw.Write(0u); bw.Write(0u);

        foreach (var (mw, mh, mrgba) in mips)
        {
            EncodeDxt1Level(bw, mrgba, mw, mh);
        }
    }

    private static void EncodeDxt1Level(BinaryWriter bw, byte[] rgba, int w, int h)
    {
        var blocksX = Math.Max(1, (w + 3) / 4);
        var blocksY = Math.Max(1, (h + 3) / 4);
        Span<int> br = stackalloc int[16];
        Span<int> bg = stackalloc int[16];
        Span<int> bb = stackalloc int[16];

        for (var by = 0; by < blocksY; by++)
        {
            for (var bx = 0; bx < blocksX; bx++)
            {
                int minR = 255, minG = 255, minB = 255;
                int maxR = 0, maxG = 0, maxB = 0;
                for (var py = 0; py < 4; py++)
                {
                    var sy = Math.Min(h - 1, by * 4 + py);
                    for (var px = 0; px < 4; px++)
                    {
                        var sx = Math.Min(w - 1, bx * 4 + px);
                        var si = (sy * w + sx) * 4;
                        var r = rgba[si]; var g = rgba[si + 1]; var b = rgba[si + 2];
                        var k = py * 4 + px;
                        br[k] = r; bg[k] = g; bb[k] = b;
                        if (r < minR) minR = r; if (g < minG) minG = g; if (b < minB) minB = b;
                        if (r > maxR) maxR = r; if (g > maxG) maxG = g; if (b > maxB) maxB = b;
                    }
                }

                // Slight bounding-box inset improves DXT1 color smoothness across gradients
                var insR = (maxR - minR) >> 4;
                var insG = (maxG - minG) >> 4;
                var insB = (maxB - minB) >> 4;
                maxR = Math.Max(0, maxR - insR); maxG = Math.Max(0, maxG - insG); maxB = Math.Max(0, maxB - insB);
                minR = Math.Min(255, minR + insR); minG = Math.Min(255, minG + insG); minB = Math.Min(255, minB + insB);

                var c0 = PackRgb565(maxR, maxG, maxB);
                var c1 = PackRgb565(minR, minG, minB);
                if (c0 < c1) (c0, c1) = (c1, c0);
                if (c0 == c1)
                {
                    // Ensure 4-color opaque DXT1 mode (c0 > c1) or uniform color0
                    bw.Write(c0);
                    bw.Write(c1);
                    bw.Write(0u);
                    continue;
                }

                UnpackRgb565(c0, out var p0r, out var p0g, out var p0b);
                UnpackRgb565(c1, out var p1r, out var p1g, out var p1b);
                var p2r = (2 * p0r + p1r) / 3; var p2g = (2 * p0g + p1g) / 3; var p2b = (2 * p0b + p1b) / 3;
                var p3r = (p0r + 2 * p1r) / 3; var p3g = (p0g + 2 * p1g) / 3; var p3b = (p0b + 2 * p1b) / 3;

                uint bits = 0;
                for (var k = 0; k < 16; k++)
                {
                    var d0 = DistSq(br[k], bg[k], bb[k], p0r, p0g, p0b);
                    var d1 = DistSq(br[k], bg[k], bb[k], p1r, p1g, p1b);
                    var d2 = DistSq(br[k], bg[k], bb[k], p2r, p2g, p2b);
                    var d3 = DistSq(br[k], bg[k], bb[k], p3r, p3g, p3b);
                    uint best = 0;
                    var bestD = d0;
                    if (d1 < bestD) { bestD = d1; best = 1; }
                    if (d2 < bestD) { bestD = d2; best = 2; }
                    if (d3 < bestD) { best = 3; }
                    bits |= best << (k * 2);
                }
                bw.Write(c0);
                bw.Write(c1);
                bw.Write(bits);
            }
        }
    }

    private static ushort PackRgb565(int r, int g, int b) =>
        (ushort)(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));

    private static void UnpackRgb565(ushort c, out int r, out int g, out int b)
    {
        r = ((c >> 11) & 31) * 255 / 31;
        g = ((c >> 5) & 63) * 255 / 63;
        b = (c & 31) * 255 / 31;
    }

    private static int DistSq(int r0, int g0, int b0, int r1, int g1, int b1)
    {
        var dr = r0 - r1; var dg = g0 - g1; var db = b0 - b1;
        return dr * dr + dg * dg + db * db;
    }
}

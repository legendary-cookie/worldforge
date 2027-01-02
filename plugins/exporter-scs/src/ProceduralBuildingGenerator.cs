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

public sealed record PlacedBuildingFootprint(
    Vector2 Center,
    List<Vector2> LocalPoly,
    float Radius,
    float GroundY,
    float MinHeightM,
    float HeightM,
    string UseKind,
    bool IsRoadside,
    string? BuildingName = null);

public sealed record ProceduralCityResult(
    int BuildingsPlaced,
    int BlockModelsCreated,
    int RoadsideBuildings,
    int LandmarksPlaced,
    int SteppedPartCount,
    int NightLitBuildingCount,
    List<PlacedBuildingFootprint> PlacedFootprints,
    int NeonSignCount = 0,
    int AwningCount = 0,
    int PilotiBuildingCount = 0);

/// <summary>
/// v0.10.0 "Photoreal Cityscape" Block-Batched 100% Unique Real-World City Engine:
/// Generates native SCS binary 3D building blocks (.pmd + .pmg via TruckLib.Models, UseTangents = false):
///   - 1024x1024 DXT5 (BC3) Albedo + per-pixel Specular-Mask Alpha (matte masonry vs glossy glass)
///   - Native ETS2 1.62 eut2.dif.spec.rfx &amp; eut2.dif.spec.add.env.rfx (Fresnel sky reflections)
///   - Baked vertex Ambient Occlusion (AO) ground contact shadows at wall bases
///   - Real 3D relief batched per 180m block: shopfront awnings, cornice ledges, residential balconies,
///     structural piloti columns under overhanging building:parts, Art Deco/modern crowns &amp; spires,
///     NYC rooftop water towers, HVAC units, vertical neon/LED signs, and crimson skyscraper aviation beacons!
/// </summary>
internal static class ProceduralBuildingGenerator
{
    private const ulong BuildingPartIdBit = 1UL << 61;
    private const float BlockCellSizeM = 180f;
    private const int MaxVertsPerPiece = 45_000;

    private static readonly string[] WallPackNames =
    [
        "asian_hdb",
        "asian_shop",
        "us_glass",
        "us_modern_office",
        "us_brownstone",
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

    private const string NightWindowMatName = "wf_windows_night";
    private const string NeonSignMatName = "wf_neon_sign";
    private const string BillboardLedMatName = "wf_billboard_led";
    private const string GantrySignMatName = "wf_gantry_sign";
    private const string BeaconRedMatName = "wf_beacon_red";
    private const string AwningMatName = "wf_awning";
    private const string TrimMetalMatName = "wf_trim_metal";

    public sealed class CustomAssetRegistry
    {
        private readonly string _customModelDir;
        private readonly string _partModelDir;
        private readonly string _partModelUrlPrefix;
        private readonly string? _partTag;
        private readonly bool _emitSharedMaterials;
        private readonly string _defWorldDir;
        private readonly List<(string Token, string ModelDesc)> _registeredModels = [];
        private readonly Dictionary<string, string> _externalDescToToken = new(StringComparer.OrdinalIgnoreCase);
        private readonly Dictionary<string, int> _nextIdByPrefix = new(StringComparer.OrdinalIgnoreCase);
        private readonly Dictionary<string, AxisAlignedBox> _modelBounds = new(StringComparer.OrdinalIgnoreCase);
        private bool _materialsWritten;

        public CustomAssetRegistry(string stagingDir, string? partTag = null, bool emitSharedMaterials = true)
        {
            if (partTag is not null)
            {
                partTag = partTag.Trim().ToLowerInvariant();
                if (partTag.Length != 2 || !partTag.All(c => (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z')))
                {
                    throw new ArgumentException($"Invalid atlas partTag '{partTag}': expected exact 2-char lowercase base-36 token [0-9a-z]{{2}}", nameof(partTag));
                }
            }
            _partTag = partTag;
            _emitSharedMaterials = emitSharedMaterials;
            _customModelDir = Path.Combine(stagingDir, "model", "wf_custom");
            _partModelDir = partTag is null
                ? _customModelDir
                : Path.Combine(_customModelDir, $"p{partTag}");
            _partModelUrlPrefix = partTag is null
                ? "/model/wf_custom"
                : $"/model/wf_custom/p{partTag}";
            _defWorldDir = Path.Combine(stagingDir, "def", "world");
        }

        public string CustomModelDir => _customModelDir;
        public string PartModelDir => _partModelDir;
        public string PartModelUrlPrefix => _partModelUrlPrefix;
        public string? PartTag => _partTag;
        public bool EmitSharedMaterials => _emitSharedMaterials;
        public int GeneratedModelCount => _registeredModels.Count;
        public HashSet<string> RegisteredTokens => _registeredModels.Select(r => r.Token).ToHashSet(StringComparer.OrdinalIgnoreCase);
        public IReadOnlyDictionary<string, AxisAlignedBox> ModelBounds => _modelBounds;

        public void EnsureSharedMaterialsWritten()
        {
            if (!_emitSharedMaterials || _materialsWritten) return;
            Directory.CreateDirectory(_customModelDir);

            // Parallelize 1024x1024 PBR DXT5 (BC3 Albedo + Alpha Specular Mask) encoding across CPU cores!
            // Uses UseTangents=false + native eut2.dif.spec.rfx / eut2.dif.spec.add.env.rfx (100% TruckLib 0.5.4 PMG safe!)
            Parallel.ForEach(WallPackNames, name =>
            {
                var (rgba, _) = PaintWallTexture1024(name);
                if (name is "us_glass" or "us_modern_office")
                {
                    WriteReflectiveDxt5DdsAndTobjAndMat(
                        _customModelDir,
                        $"wf_{name}",
                        rgba, 1024, 1024,
                        envFactor: name == "us_glass" ? 0.62f : 0.34f,
                        shininess: name == "us_glass" ? 72f : 44f,
                        spec: name == "us_glass" ? 0.62f : 0.38f);
                }
                else
                {
                    WriteDxt5DdsAndTobjAndMat(
                        _customModelDir,
                        $"wf_{name}",
                        rgba, 1024, 1024,
                        shininess: 32f,
                        spec: 0.36f);
                }
            });

            Parallel.ForEach(RoofPackNames, name =>
            {
                var (rgba, _) = PaintRoofTexture512(name);
                WriteDxt5DdsAndTobjAndMat(
                    _customModelDir,
                    $"wf_{name}",
                    rgba, 512, 512,
                    shininess: name == "roof_copper" ? 36f : 16f,
                    spec: name == "roof_copper" ? 0.32f : 0.14f);
            });

            // Trim / Architectural concrete & brushed steel (piloti columns, cornices, HVAC, frames, spires)
            var (trimRgba, _) = PaintTrimMetalTexture512();
            WriteDxt5DdsAndTobjAndMat(_customModelDir, TrimMetalMatName, trimRgba, 512, 512, shininess: 28f, spec: 0.24f);

            // Striped canvas shopfront awning texture (vertex-colored for regional canopy hues)
            var (awnRgba, _) = PaintAwningTexture512();
            WriteDxt5DdsAndTobjAndMat(_customModelDir, AwningMatName, awnRgba, 512, 512, shininess: 10f, spec: 0.08f);

            // Dusk/Night additive illuminated windows (1024x1024 warm offices + apartments + lit shopfronts!)
            var nightRgba = PaintNightWindowsTexture1024();
            WriteNightLightmapDdsAndTobjAndMat(_customModelDir, NightWindowMatName, nightRgba, 1024, 1024, luminanceOutput: 44f);

            // Dusk/Night vertical neon & LED commercial signage (Times Sq / Shibuya / Orchard Rd!)
            var neonRgba = PaintNeonSignTexture512();
            WriteNightLightmapDdsAndTobjAndMat(_customModelDir, NeonSignMatName, neonRgba, 512, 512, luminanceOutput: 68f);

            // Dusk/Night Times Sq / Shibuya rooftop mega-LED billboard screens (1024x512 glowing commercial media!)
            var billboardRgba = PaintBillboardLedTexture1024();
            WriteNightLightmapDdsAndTobjAndMat(_customModelDir, BillboardLedMatName, billboardRgba, 1024, 512, luminanceOutput: 76f);

            // Overhead motorway directional gantry sign face (1024x512 DXT5 crisp highway shields & lane arrows!)
            var gantryRgba = PaintGantrySignTexture1024();
            WriteDxt5DdsAndTobjAndMat(_customModelDir, GantrySignMatName, gantryRgba, 1024, 512, shininess: 22f, spec: 0.22f);

            // Crimson skyscraper aviation obstruction beacon (eut2.lightmap.night.rfx)
            var beaconRgba = PaintBeaconRedTexture64();
            WriteNightLightmapDdsAndTobjAndMat(_customModelDir, BeaconRedMatName, beaconRgba, 64, 64, luminanceOutput: 95f);

            _materialsWritten = true;
        }

        private static string FormatModelToken(string prefix, int seq)
        {
            if (seq <= 9999) return $"{prefix}{seq:D4}";
            const string digits = "0123456789abcdefghijklmnopqrstuvwxyz";
            Span<char> buf = stackalloc char[5];
            var v = (uint)(seq - 10000);
            for (var i = 4; i >= 0; i--)
            {
                buf[i] = digits[(int)(v % 36u)];
                v /= 36u;
            }
            return $"{prefix}{new string(buf)}";
        }

        public string? RegisterModel(string prefix, PmdModel pmd)
        {
            var next = _nextIdByPrefix.GetValueOrDefault(prefix, 1);
            if (next >= 60_000_000) return null;
            Directory.CreateDirectory(_partModelDir);
            var effectivePrefix = _partTag is null ? prefix : $"{prefix}{_partTag}";
            var token = FormatModelToken(effectivePrefix, next);
            pmd.Save(_partModelDir, token);
            var desc = $"{_partModelUrlPrefix}/{token}.pmd";
            _registeredModels.Add((token, desc));
            _modelBounds[token] = pmd.BoundingBox;
            _nextIdByPrefix[prefix] = next + 1;
            return token;
        }

        /// <summary>
        /// Registers a verified base-game .pmd path (e.g. base_share.scs /asset/vegetation/... tree/palm models)
        /// under a deduplicated custom model token in def/world/model.wf_custom.sii (or model.wf_pXX.sii) with zero extra archive payload!
        /// </summary>
        public string? RegisterExternalBaseModel(string prefix, string basePmdPath, AxisAlignedBox? knownBounds = null)
        {
            var norm = basePmdPath.Replace('\\', '/').Trim();
            if (!IsSafeBaseVegetationPmdPath(norm))
                return null;

            if (_externalDescToToken.TryGetValue(norm, out var existing))
                return existing;

            var next = _nextIdByPrefix.GetValueOrDefault(prefix, 1);
            if (next >= 9999) return null;
            var effectivePrefix = _partTag is null ? prefix : $"{prefix}{_partTag}";
            var token = FormatModelToken(effectivePrefix, next);
            _registeredModels.Add((token, norm));
            _externalDescToToken[norm] = token;
            if (knownBounds is not null) _modelBounds[token] = knownBounds;
            _nextIdByPrefix[prefix] = next + 1;
            return token;
        }

        public static bool IsSafeBaseVegetationPmdPath(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) return false;
            if (!path.StartsWith("/asset/vegetation/", StringComparison.OrdinalIgnoreCase)
                || !path.EndsWith(".pmd", StringComparison.OrdinalIgnoreCase))
                return false;
            if (path.Contains("..", StringComparison.Ordinal) || path.Contains("//", StringComparison.Ordinal))
                return false;
            foreach (var ch in path)
            {
                var ok = (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z')
                    || (ch >= '0' && ch <= '9') || ch is '/' or '_' or '-' or '.';
                if (!ok) return false;
            }
            var parts = path.TrimStart('/').Split('/');
            return parts.Length >= 3 && parts.All(p => p.Length > 0 && p != "." && p != "..");
        }

        public string? EmitBuildingModel(
            List<Vector2> localPoly,
            float heightM,
            string roofShape,
            string wallPack,
            string roofPack,
            Color wallTint,
            Color roofTint,
            float minHeightM = 0f,
            bool emitNightGlow = true)
        {
            if (localPoly.Count < 3) return null;
            EnsureSharedMaterialsWritten();

            var wallMat = $"/model/wf_custom/wf_{wallPack}.mat";
            var roofMat = $"/model/wf_custom/wf_{roofPack}.mat";
            var pmd = BuildExtrudedBuildingPmd(localPoly, heightM, roofShape, wallMat, roofMat, wallTint, roofTint, minHeightM, emitNightGlow);
            if (pmd is null) return null;

            return RegisterModel("wfb", pmd);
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
            var defFileName = _partTag is null ? "model.wf_custom.sii" : $"model.wf_p{_partTag}.sii";
            File.WriteAllText(Path.Combine(_defWorldDir, defFileName), sb.ToString(), new UTF8Encoding(false));
        }
    }

    public static string ResolveRegionalArchitecturalZone(double lat, double lon)
    {
        if (lon >= 68.0 && lon <= 150.0 && lat >= -12.0 && lat <= 52.0) return "asia";
        if (lat >= 45.5 && lat <= 48.0 && lon >= 5.8 && lon <= 16.5) return "alpine";
        if ((lon <= -50.0 && lat >= 24.0)
            || (lat >= 49.8 && lat <= 61.0 && lon >= -10.5 && lon <= 2.0)
            || (lat <= -10.0 && lon >= 110.0)) return "anglo_na";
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
        var h = Math.Clamp(b.HeightM > 1f ? b.HeightM : b.Floors * 3.1f, 4f, 380f);

        string wall;
        if (isPinnedHome || use is "detached" or "semidetached_house" or "house" or "bungalow" or "villa" or "farm" or "cabin")
        {
            wall = regionZone == "alpine" ? "alpine"
                : (mat.Contains("brick") ? "us_brick" : "home_suburb");
        }
        else if (use is "church" or "cathedral" or "chapel" or "museum" or "townhall" or "civic" or "palace" or "castle" or "station" or "train_station" or "university" or "theatre")
        {
            wall = "civic_stone";
        }
        else if (use is "industrial" or "warehouse" or "factory" or "hangar" or "manufacture" or "garage" or "garages" or "shed")
        {
            wall = "industrial";
        }
        else if (mat.Contains("glass") || mat.Contains("mirror_glass"))
        {
            wall = "us_glass";
        }
        else if (mat.Contains("brick"))
        {
            wall = "us_brick";
        }
        else if (mat.Contains("stone") || mat.Contains("limestone") || mat.Contains("sandstone") || mat.Contains("concrete"))
        {
            wall = regionZone == "anglo_na"
                ? (h >= 24f ? "us_modern_office" : "us_brownstone")
                : (regionZone == "asia" ? "asian_hdb" : "eu_classic");
        }
        else if (regionZone == "asia")
        {
            if (h >= 42f && use is not ("apartments" or "residential")) wall = "us_glass";
            else if (h >= 16f) wall = (b.Id % 4 == 0 && h >= 28f) ? "us_modern_office" : "asian_hdb";
            else wall = "asian_shop";
        }
        else if (regionZone == "alpine")
        {
            wall = h <= 14f ? "alpine" : "eu_classic";
        }
        else if (regionZone == "tropical_med")
        {
            wall = h >= 36f ? ((b.Id % 2 == 0) ? "us_glass" : "us_modern_office") : "tropical";
        }
        else if (regionZone == "anglo_na")
        {
            if (h >= 48f) wall = (b.Id % 3 == 0) ? "us_modern_office" : "us_glass";
            else if (h >= 24f) wall = (b.Id % 3) switch { 0 => "us_glass", 1 => "us_modern_office", _ => "us_brick" };
            else if (use is "terrace" or "apartments" or "residential" or "yes") wall = (b.Id % 3) switch { 0 => "us_brownstone", 1 => "us_brick", _ => "us_modern_office" };
            else wall = (b.Id % 2 == 0) ? "us_brick" : "us_brownstone";
        }
        else
        {
            wall = h >= 32f && use is "shop" or "retail" or "commercial" or "hotel" or "office"
                ? ((b.Id % 2 == 0) ? "us_glass" : "us_modern_office")
                : "eu_classic";
        }

        string roof;
        if (use is "church" or "cathedral" or "museum" or "palace" or "castle" || (b.RoofColor ?? "").Contains("green", StringComparison.OrdinalIgnoreCase))
            roof = "roof_copper";
        else if (h >= 16f || ((b.RoofShape ?? "").Equals("flat", StringComparison.OrdinalIgnoreCase) && h >= 11f))
            roof = "roof_flat";
        else if (regionZone is "europe" or "tropical_med" or "asia" && wall is not ("us_glass" or "us_modern_office" or "industrial"))
            roof = (b.Id % 3 == 0) ? "roof_slate" : "roof_terracotta";
        else
            roof = "roof_slate";

        return (wall, roof);
    }

    private sealed class BlockMeshBuilder
    {
        private readonly Dictionary<string, int> _matToIdx = new(StringComparer.OrdinalIgnoreCase);
        private readonly List<string> _materials = [];
        private readonly List<Piece> _pieces = [];

        public int BuildingCount { get; set; }
        public float MaxHeightM { get; set; }
        public bool HasLandmark { get; set; }
        public int MaxPieceVertexCount => _pieces.Count == 0 ? 0 : _pieces.Max(p => p.Vertices.Count);

        public Piece GetOrAddPiece(string matPath, bool useTangents = false)
        {
            if (!_matToIdx.TryGetValue(matPath, out var idx))
            {
                idx = _materials.Count;
                _matToIdx[matPath] = idx;
                _materials.Add(matPath);
                _pieces.Add(CreateTexturedPiece((uint)idx, useTangents: false));
            }
            return _pieces[idx];
        }

        public bool CanFit(int estimatedNewVerts) =>
            MaxPieceVertexCount + estimatedNewVerts <= MaxVertsPerPiece && _materials.Count <= 32;

        public PmdModel? Build()
        {
            var nonEmptyIndices = new List<int>();
            for (var i = 0; i < _pieces.Count; i++)
            {
                if (_pieces[i].Triangles.Count > 0 && _pieces[i].Vertices.Count > 0)
                    nonEmptyIndices.Add(i);
            }
            if (nonEmptyIndices.Count == 0) return null;

            var part = new Part("default");
            var look = new Look("default");
            var bbMin = new Vector3(float.MaxValue);
            var bbMax = new Vector3(float.MinValue);

            for (var newMatIdx = 0; newMatIdx < nonEmptyIndices.Count; newMatIdx++)
            {
                var origIdx = nonEmptyIndices[newMatIdx];
                var pc = _pieces[origIdx];
                pc.Material = (uint)newMatIdx;
                FinalizePieceBounds(pc);
                part.Pieces.Add(pc);
                look.Materials.Add(_materials[origIdx]);
                bbMin = Vector3.Min(bbMin, pc.BoundingBox.Start);
                bbMax = Vector3.Max(bbMax, pc.BoundingBox.End);
            }

            // ALWAYS clear TruckLib defaults so Looks[0].Materials.Count matches exact piece materials!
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

    private sealed record CandidateBuilding(
        BuildingDto B,
        Vector2 Center,
        List<Vector2> LocalPoly,
        float Radius,
        float DistToRoad,
        Vector2 NearestRoadPoint,
        float NearestRoadHalfW,
        float GroundY,
        float MinHeightM,
        float HeightM,
        bool IsHome,
        bool IsPart,
        float Score);

    /// <summary>
    /// v0.10.0 Photoreal Block-Batched City Builder: extrudes EVERY eligible real OSM building &amp; stepped 3D
    /// building:part (up to maxBuildingsPerTile) into 180m × 180m multi-material .pmd/.pmg city blocks with
    /// 1024px PBR normal-mapped walls, specular glass reflections, baked ground AO, piloti support columns,
    /// shopfront awnings, balconies, cornice ledges, crowns/spires/water towers, warm night windows &amp; neon signs!
    /// </summary>
    public static ProceduralCityResult PlaceBlockBatchedCityBuildings(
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
        int maxBuildingsPerTile = 2400)
    {
        if (tile.Buildings.Count == 0 || maxBuildingsPerTile <= 0)
            return new ProceduralCityResult(0, 0, 0, 0, 0, 0, []);

        registry.EnsureSharedMaterialsWritten();
        var regionZone = ResolveRegionalArchitecturalZone(originLat, originLon);

        // 1. Score & validate ALL candidate OSM buildings and 3D building:parts in this tile
        var candidates = new List<CandidateBuilding>(Math.Min(tile.Buildings.Count, 8000));
        foreach (var b in tile.Buildings)
        {
            if (placedBuildingIds.Contains(b.Id)) continue;
            if (b.FootprintXy.Count < 3 || b.FootprintXy.Count > 96) continue;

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
            if (w < 3.0f || d < 3.0f || w > 180f || d > 180f) continue;
            var center = new Vector2((float)(sx / b.FootprintXy.Count), (float)(sz / b.FootprintXy.Count));
            if (center.X < offX + 18f || center.X > offX + 3982f || center.Y < offZ + 18f || center.Y > offZ + 3982f) continue;
            if (tile.Landcover is not null && tile.Landcover.Sample(center.X - offX, center.Y - offZ, 4000f) == 5) continue;

            var localPoly = CleanFootprintPolygon(b.FootprintXy, offX, offZ, center);
            if (localPoly.Count < 3) continue;

            var rad = MathF.Sqrt(w * w + d * d) * 0.5f;
            var isPart = (b.Id & BuildingPartIdBit) != 0;
            var heightM = Math.Clamp(b.HeightM > 1f ? b.HeightM : b.Floors * 3.1f, 3.6f, 380f);
            var minHeightM = Math.Clamp(b.MinHeightM, 0f, MathF.Max(0f, heightM - 1.5f));
            var isElevatedTier = minHeightM >= 5.5f;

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

            var (roadDist, centerAllow, _, centerProj, centerRhw) = roadIndex.Query(center, MathF.Max(80f, rad + 20f));
            var isHome = userHomePos2D.HasValue && Vector2.Distance(center, userHomePos2D.Value) <= MathF.Max(rad + 25f, 45f);

            if (!isElevatedTier)
            {
                var hitsRoad = centerAllow < 0.75f || (roadDist < float.MaxValue && PointInPolygon2D(centerProj - center, localPoly));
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
                        if (allow < 0.75f) { hitsRoad = true; break; }
                    }
                }
                if (hitsRoad) continue;
            }

            var gy = SampleFootprintMinY(center, localPoly, offX, offZ, sampleConformedSurfaceY, tile.Elevation, b.GroundY);
            var distSpawn = Vector2.Distance(center, spawnPos2D);
            var hasOsmStyle = !string.IsNullOrWhiteSpace(b.RoofColor) || !string.IsNullOrWhiteSpace(b.Material)
                || !string.Equals(b.RoofShape, "flat", StringComparison.OrdinalIgnoreCase);

            var score = (isHome ? 20_000f : 0f)
                + (distSpawn <= 520f ? 950f - distSpawn * 1.45f : 0f)
                + (roadDist <= 34f ? 220f : roadDist <= 85f ? 90f : 15f)
                + (b.Landmark ? 220f : 0f)
                + (heightM >= 28f ? 180f + MathF.Min(heightM, 180f) : heightM * 1.6f)
                + (isPart ? 110f : 0f)
                + (hasOsmStyle ? 55f : 0f);

            candidates.Add(new CandidateBuilding(b, center, localPoly, rad, roadDist, centerProj, centerRhw, gy, minHeightM, heightM, isHome, isPart, score));
        }

        if (candidates.Count == 0)
            return new ProceduralCityResult(0, 0, 0, 0, 0, 0, []);

        var selected = candidates
            .OrderByDescending(c => c.Score)
            .Take(maxBuildingsPerTile)
            .ToList();

        var blocks = new Dictionary<(int Bx, int Bz), List<CandidateBuilding>>();
        foreach (var cand in selected)
        {
            var bx = (int)MathF.Floor((cand.Center.X - offX) / BlockCellSizeM);
            var bz = (int)MathF.Floor((cand.Center.Y - offZ) / BlockCellSizeM);
            if (!blocks.TryGetValue((bx, bz), out var list))
            {
                list = [];
                blocks[(bx, bz)] = list;
            }
            list.Add(cand);
        }

        var totalBuildings = 0;
        var totalBlocks = 0;
        var totalRoadside = 0;
        var totalLandmarks = 0;
        var totalStepped = 0;
        var totalNightLit = 0;
        var totalNeonSigns = 0;
        var totalAwnings = 0;
        var totalPiloti = 0;
        var placedFootprints = new List<PlacedBuildingFootprint>(selected.Count);
        var deferredReservedZones = new List<(Vector2 Center, float Radius)>(selected.Count);

        foreach (var kv in blocks.OrderBy(k => k.Key.Bz).ThenBy(k => k.Key.Bx))
        {
            var blockList = kv.Value;
            if (blockList.Count == 0) continue;

            var blockCenter = new Vector2(
                blockList.Average(c => c.Center.X),
                blockList.Average(c => c.Center.Y));
            if (Vector2.Distance(blockCenter, spawnPos2D) < 12f)
            {
                var away = blockCenter - spawnPos2D;
                away = away.LengthSquared() > 1e-4f ? Vector2.Normalize(away) : Vector2.UnitX;
                blockCenter = spawnPos2D + away * 18f;
            }
            var blockBaseY = blockList.Min(c => c.GroundY);

            var builder = new BlockMeshBuilder();
            var pendingCommits = new List<(CandidateBuilding Cand, string StyleTag, bool EmitNight, int Neons, int Awnings, bool HasPiloti)>();

            void FlushBlock()
            {
                if (builder.BuildingCount == 0)
                {
                    pendingCommits.Clear();
                    return;
                }
                var pmd = builder.Build();
                if (pmd is not null)
                {
                    var token = registry.RegisterModel("wfb", pmd);
                    if (!string.IsNullOrWhiteSpace(token))
                    {
                        var md = ScsModel.Add(map, new Vector3(blockCenter.X, blockBaseY, blockCenter.Y), new Token(token), "default", "default");
                        md.Node.Rotation = Quaternion.Identity;
                        md.Collision = true;
                        md.ViewDistance = builder.MaxHeightM >= 35f || builder.HasLandmark ? (ushort)1500
                            : builder.MaxHeightM >= 16f ? (ushort)1200
                            : (ushort)900;
                        outUniqueModels.Add(token);
                        outUniqueLookVariants.Add($"{token}|default|default");
                        totalBlocks++;

                        foreach (var (pcand, styleTag, emitNight, neons, awnings, hasPiloti) in pendingCommits)
                        {
                            outUniqueLookVariants.Add(styleTag);
                            placedBuildingIds.Add(pcand.B.Id);
                            outBuildingCenters2D.Add(pcand.Center);
                            deferredReservedZones.Add((pcand.Center, MathF.Min(pcand.Radius * 0.55f, 12f)));
                            placedFootprints.Add(new PlacedBuildingFootprint(
                                pcand.Center, pcand.LocalPoly, pcand.Radius, pcand.GroundY, pcand.MinHeightM, pcand.HeightM,
                                pcand.B.UseKind ?? "yes", pcand.DistToRoad <= 45f, pcand.B.Name));

                            totalBuildings++;
                            if (pcand.DistToRoad <= 95f) totalRoadside++;
                            if (pcand.B.Landmark) totalLandmarks++;
                            if (pcand.IsPart || pcand.MinHeightM > 0.5f) totalStepped++;
                            if (emitNight) totalNightLit++;
                            totalNeonSigns += neons;
                            totalAwnings += awnings;
                            if (hasPiloti) totalPiloti++;
                        }
                    }
                }
                pendingCommits.Clear();
                builder = new BlockMeshBuilder();
            }

            foreach (var cand in blockList)
            {
                var estVerts = cand.LocalPoly.Count * 28 + 140;
                if (builder.BuildingCount > 0 && !builder.CanFit(estVerts))
                {
                    FlushBlock();
                }

                var roofShape = ResolveEffectiveRoofShape(cand.B, cand.HeightM, cand.LocalPoly.Count, regionZone);
                var (wallPack, roofPack) = SelectPacksForBuilding(cand.B, regionZone, cand.IsHome);
                var wallTint = ResolveOsmTint(cand.B.RoofColor, isRoof: false, cand.B.Id);
                var roofTint = ResolveOsmTint(cand.B.RoofColor, isRoof: true, cand.B.Id);

                var wallMat = $"/model/wf_custom/wf_{wallPack}.mat";
                var roofMat = $"/model/wf_custom/wf_{roofPack}.mat";
                var trimMat = $"/model/wf_custom/{TrimMetalMatName}.mat";
                var awningMat = $"/model/wf_custom/{AwningMatName}.mat";
                var emitNight = cand.HeightM >= 5.5f && wallPack != "industrial";

                var wallPiece = builder.GetOrAddPiece(wallMat);
                var roofPiece = builder.GetOrAddPiece(roofMat);
                var trimPiece = builder.GetOrAddPiece(trimMat);
                var awningPiece = builder.GetOrAddPiece(awningMat);
                var nightPiece = emitNight ? builder.GetOrAddPiece($"/model/wf_custom/{NightWindowMatName}.mat") : null;
                var neonPiece = emitNight ? builder.GetOrAddPiece($"/model/wf_custom/{NeonSignMatName}.mat") : null;
                var billboardPiece = emitNight && cand.HeightM >= 18f && cand.DistToRoad <= 48f
                    ? builder.GetOrAddPiece($"/model/wf_custom/{BillboardLedMatName}.mat") : null;
                var beaconPiece = cand.HeightM >= 80f ? builder.GetOrAddPiece($"/model/wf_custom/{BeaconRedMatName}.mat") : null;

                var offsetInBlock = new Vector3(
                    cand.Center.X - blockCenter.X,
                    cand.GroundY - blockBaseY,
                    cand.Center.Y - blockCenter.Y);

                var (added, neonsAdded, awningsAdded, hasPiloti) = AppendBuildingToPieces(
                    wallPiece,
                    roofPiece,
                    trimPiece,
                    awningPiece,
                    nightPiece,
                    neonPiece,
                    billboardPiece,
                    beaconPiece,
                    cand.LocalPoly,
                    offsetInBlock,
                    cand.Center,
                    cand.DistToRoad,
                    cand.NearestRoadPoint,
                    roadIndex,
                    cand.MinHeightM,
                    cand.HeightM,
                    roofShape,
                    wallPack,
                    regionZone,
                    wallTint,
                    roofTint,
                    cand.B.Id);

                if (!added) continue;

                builder.BuildingCount++;
                if (cand.HeightM > builder.MaxHeightM) builder.MaxHeightM = cand.HeightM;
                if (cand.B.Landmark) builder.HasLandmark = true;
                pendingCommits.Add((cand, $"wfb_style|{wallPack}|{roofPack}|{roofShape}", emitNight, neonsAdded, awningsAdded, hasPiloti));
            }

            FlushBlock();
        }

        reservedZones.AddRange(deferredReservedZones);

        return new ProceduralCityResult(
            totalBuildings,
            totalBlocks,
            totalRoadside,
            totalLandmarks,
            totalStepped,
            totalNightLit,
            placedFootprints,
            totalNeonSigns,
            totalAwnings,
            totalPiloti);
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
        var res = PlaceBlockBatchedCityBuildings(
            map, registry, tile, offX, offZ, originLat, originLon,
            roadIndex, reservedZones, spawnPos2D, userHomePos2D,
            placedBuildingIds, outBuildingCenters2D, outUniqueModels, outUniqueLookVariants,
            sampleConformedSurfaceY, maxHeroBuildingsPerTile);
        return (res.BuildingsPlaced, res.RoadsideBuildings, res.LandmarksPlaced);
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
        if (raw is "dome" or "half-dome") return "dome";
        if (raw is "onion") return "onion";
        if (raw is "round" or "vault" or "arched" or "barrel") return "vault";
        if (raw is "skillion" or "lean_to" or "mono-pitch") return "skillion";
        if (raw is "pyramidal" or "cone" or "tent") return "pyramidal";
        if (raw == "flat" && heightM >= 11f) return "flat";

        var use = (b.UseKind ?? "").ToLowerInvariant();
        if (use is "mosque" or "temple" or "museum" or "opera" or "theatre") return "dome";
        if (use is "station" or "train_station" or "stadium") return "vault";
        if (use is "church" or "cathedral" or "chapel" or "tower") return "pyramidal";
        if (b.MinHeightM < 0.5f && heightM <= 11.5f && vertCount is >= 3 and <= 8
            && use is not ("industrial" or "warehouse" or "commercial" or "supermarket" or "office" or "apartments"))
        {
            return regionZone == "alpine" ? "gabled" : ((b.Id % 2 == 0) ? "gabled" : "hipped");
        }
        return "flat";
    }

    private static Color ResolveOsmTint(string? combinedColor, bool isRoof, ulong seedId)
    {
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
                    var c = parsed.Value;
                    int Blend(byte ch) => Math.Clamp((int)MathF.Round(neutral * 0.50f + (ch / 255f) * 144f * 0.50f), 76, 170);
                    return Color.FromArgb(255, Blend(c.R), Blend(c.G), Blend(c.B));
                }
            }
        }

        var delta = (int)(seedId % 25UL) - 12;
        var r = Math.Clamp(neutral + delta, 108, 148);
        var g = Math.Clamp(neutral + (delta * 2) / 3, 108, 144);
        var b = Math.Clamp(neutral - delta / 2, 108, 146);
        return Color.FromArgb(255, r, g, b);
    }

    private static Color ScaleColor(Color c, float factor) =>
        Color.FromArgb(
            c.A,
            Math.Clamp((int)MathF.Round(c.R * factor), 0, 255),
            Math.Clamp((int)MathF.Round(c.G * factor), 0, 255),
            Math.Clamp((int)MathF.Round(c.B * factor), 0, 255));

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

    internal static List<Vector2> CleanFootprintPolygon(List<double[]> raw, float offX, float offZ, Vector2 center)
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

        double area2 = 0;
        for (var i = 0; i < pts.Count; i++)
        {
            var a = pts[i];
            var b = pts[(i + 1) % pts.Count];
            area2 += (double)a.X * b.Y - (double)b.X * a.Y;
        }
        if (Math.Abs(area2) < 4.5) return [];
        if (area2 < 0) pts.Reverse();
        return pts;
    }

    internal static void AddTriCw(Piece pc, Vector3 p0, Vector3 p1, Vector3 p2, Vector3 normal, Vector2 uv0, Vector2 uv1, Vector2 uv2, Color col)
        => AddTriCwCols(pc, p0, p1, p2, normal, uv0, uv1, uv2, col, col, col);

    private static void AddTriCwCols(
        Piece pc,
        Vector3 p0, Vector3 p1, Vector3 p2,
        Vector3 normal,
        Vector2 uv0, Vector2 uv1, Vector2 uv2,
        Color c0, Color c1, Color c2)
    {
        if (pc.Vertices.Count + 3 > ushort.MaxValue) return;
        var n = normal.LengthSquared() > 1e-6f ? Vector3.Normalize(normal) : Vector3.UnitY;
        var cross = Vector3.Cross(p1 - p0, p2 - p0);
        if (cross.LengthSquared() < 1e-8f) return;
        var flip = Vector3.Dot(cross, n) > 0f;

        var va = p0; var vb = flip ? p2 : p1; var vc = flip ? p1 : p2;
        var uva = uv0; var uvb = flip ? uv2 : uv1; var uvc = flip ? uv1 : uv2;
        var ca = c0; var cb = flip ? c2 : c1; var cc = flip ? c1 : c2;

        var i0 = (ushort)pc.Vertices.Count;
        pc.Vertices.Add(MakeVert(va, n, uva, ca));
        pc.Vertices.Add(MakeVert(vb, n, uvb, cb));
        pc.Vertices.Add(MakeVert(vc, n, uvc, cc));
        pc.Triangles.Add(new Triangle(i0, (ushort)(i0 + 1), (ushort)(i0 + 2)));
    }

    internal static void AddQuadCw(Piece pc, Vector3 bl, Vector3 br, Vector3 tr, Vector3 tl, Vector3 normal, Vector2 uvBl, Vector2 uvBr, Vector2 uvTr, Vector2 uvTl, Color col)
        => AddQuadCwCols(pc, bl, br, tr, tl, normal, uvBl, uvBr, uvTr, uvTl, col, col, col, col);

    private static void AddQuadCwCols(
        Piece pc,
        Vector3 bl, Vector3 br, Vector3 tr, Vector3 tl,
        Vector3 normal,
        Vector2 uvBl, Vector2 uvBr, Vector2 uvTr, Vector2 uvTl,
        Color cBl, Color cBr, Color cTr, Color cTl)
    {
        AddTriCwCols(pc, bl, br, tr, normal, uvBl, uvBr, uvTr, cBl, cBr, cTr);
        AddTriCwCols(pc, bl, tr, tl, normal, uvBl, uvTr, uvTl, cBl, cTr, cTl);
    }

    private static readonly Color[] AwningPalette =
    [
        Color.FromArgb(255, 68, 118, 86),   // Forest / bistro green
        Color.FromArgb(255, 146, 68, 72),   // Burgundy / terracotta awning
        Color.FromArgb(255, 66, 88, 128),   // Classic navy blue
        Color.FromArgb(255, 136, 124, 108), // Warm linen canvas
        Color.FromArgb(255, 76, 82, 88),    // Charcoal architectural canopy
    ];

    private static (bool Added, int NeonsAdded, int AwningsAdded, bool HasPiloti) AppendBuildingToPieces(
        Piece wallPiece,
        Piece roofPiece,
        Piece trimPiece,
        Piece awningPiece,
        Piece? nightPiece,
        Piece? neonPiece,
        Piece? billboardPiece,
        Piece? beaconPiece,
        List<Vector2> poly,
        Vector3 offset,
        Vector2 worldCenter,
        float distToRoad,
        Vector2 nearestRoadPt,
        LivingCityBuilder.RoadSpatialIndex? roadIndex,
        float minHeightM,
        float heightM,
        string roofShape,
        string wallPack,
        string regionZone,
        Color wallTint,
        Color roofTint,
        ulong seedId)
    {
        if (poly.Count < 3) return (false, 0, 0, false);

        var isElevatedPart = minHeightM > 0.5f;
        var baseY = isElevatedPart ? (minHeightM - 0.15f) : -1.2f;
        var topY = MathF.Max(baseY + 1.5f, heightM);
        var spanH = MathF.Max(1.5f, topY - MathF.Max(0f, minHeightM));
        var startWallTris = wallPiece.Triangles.Count;
        var startRoofTris = roofPiece.Triangles.Count;

        var vStories = MathF.Max(1f, spanH / 3.2f);
        var uAccum = 0f;
        var nightSeedU = ((seedId % 7UL) * 0.17f);
        var nightCol = Color.FromArgb(255, 128, 128, 128);
        var trimCol = Color.FromArgb(255, 124, 126, 130);
        var aoBaseTint = ScaleColor(wallTint, 0.56f); // Ground contact Ambient Occlusion shadow!
        var topLitTint = ScaleColor(wallTint, 1.04f);

        var toRoad2D = nearestRoadPt - worldCenter;
        var hasRoadDir = distToRoad < 65f && toRoad2D.LengthSquared() > 1e-2f;
        if (hasRoadDir) toRoad2D = Vector2.Normalize(toRoad2D);

        var awningsAdded = 0;
        var neonsAdded = 0;
        var balconiesAdded = 0;
        var wantsAwnings = !isElevatedPart && distToRoad <= 42f && topY >= 6.0f && topY <= 48f
            && wallPack is "us_brownstone" or "us_brick" or "eu_classic" or "asian_shop" or "tropical" or "us_modern_office";
        var wantsBalconies = !isElevatedPart && topY >= 14f && topY <= 95f && poly.Count <= 12
            && wallPack is "asian_hdb" or "eu_classic" or "tropical" or "us_brownstone";
        var wantsNeon = neonPiece is not null && !isElevatedPart && distToRoad <= 40f && topY >= 11f
            && wallPack is "asian_shop" or "us_glass" or "us_modern_office" or "us_brick" or "us_brownstone" or "eu_classic" or "tropical"
            && ((regionZone == "asia" ? (seedId % 3UL == 0) : (seedId % 5UL == 0)));
        var awningTint = AwningPalette[(int)(seedId % (ulong)AwningPalette.Length)];

        // 1. Extrude perimeter walls with baked ground-contact AO + continuous UVs + 3D relief!
        for (var i = 0; i < poly.Count; i++)
        {
            var a = poly[i];
            var b = poly[(i + 1) % poly.Count];
            var edge = b - a;
            var edgeLen = edge.Length();
            if (edgeLen < 0.25f) continue;

            var outN = Vector3.Normalize(new Vector3(edge.Y, 0f, -edge.X));
            var outN2D = new Vector2(outN.X, outN.Z);
            var u0 = edgeLen >= 6.0f ? 0f : uAccum;
            var u1 = edgeLen >= 6.0f ? MathF.Max(0.5f, MathF.Round(edgeLen / 4.5f) * 0.5f) : (uAccum + edgeLen / 9.0f);
            uAccum = (uAccum + edgeLen / 9.0f) % 1.0f;

            var vBot = 1.0f;
            var vTop = 1.0f - (vStories / 4.0f);

            // Split ground-touching walls at y = 3.5m for baked ground-contact Ambient Occlusion shadow!
            if (!isElevatedPart && topY > 4.2f)
            {
                var aoSplitY = 3.5f;
                var frac = (aoSplitY - baseY) / (topY - baseY);
                var vMid = vBot + (vTop - vBot) * frac;
                var bl = offset + new Vector3(a.X, baseY, a.Y);
                var br = offset + new Vector3(b.X, baseY, b.Y);
                var ml = offset + new Vector3(a.X, aoSplitY, a.Y);
                var mr = offset + new Vector3(b.X, aoSplitY, b.Y);
                var tr = offset + new Vector3(b.X, topY, b.Y);
                var tl = offset + new Vector3(a.X, topY, a.Y);

                AddQuadCwCols(wallPiece, bl, br, mr, ml, outN,
                    new Vector2(u0, vBot), new Vector2(u1, vBot), new Vector2(u1, vMid), new Vector2(u0, vMid),
                    aoBaseTint, aoBaseTint, wallTint, wallTint);
                AddQuadCwCols(wallPiece, ml, mr, tr, tl, outN,
                    new Vector2(u0, vMid), new Vector2(u1, vMid), new Vector2(u1, vTop), new Vector2(u0, vTop),
                    wallTint, wallTint, topLitTint, topLitTint);
            }
            else
            {
                var bl = offset + new Vector3(a.X, baseY, a.Y);
                var br = offset + new Vector3(b.X, baseY, b.Y);
                var tr = offset + new Vector3(b.X, topY, b.Y);
                var tl = offset + new Vector3(a.X, topY, a.Y);
                var lowC = isElevatedPart ? ScaleColor(wallTint, 0.86f) : aoBaseTint;
                AddQuadCwCols(wallPiece, bl, br, tr, tl, outN,
                    new Vector2(u0, vBot), new Vector2(u1, vBot), new Vector2(u1, vTop), new Vector2(u0, vTop),
                    lowC, lowC, topLitTint, topLitTint);
            }

            // Warm dusk/night glowing window overlay (+0.038m outward, includes warmly lit shopfronts!)
            if (nightPiece is not null && edgeLen >= 2.2f)
            {
                var nBaseY = MathF.Max(baseY, isElevatedPart ? minHeightM : 1.0f);
                if (topY - nBaseY >= 2.4f)
                {
                    var nOff = outN * 0.038f;
                    var nbl = offset + new Vector3(a.X, nBaseY, a.Y) + nOff;
                    var nbr = offset + new Vector3(b.X, nBaseY, b.Y) + nOff;
                    var ntr = offset + new Vector3(b.X, topY - 0.3f, b.Y) + nOff;
                    var ntl = offset + new Vector3(a.X, topY - 0.3f, a.Y) + nOff;
                    var nvStories = MathF.Max(1f, (topY - 0.3f - nBaseY) / 3.2f);
                    AddQuadCw(nightPiece, nbl, nbr, ntr, ntl, outN,
                        new Vector2(u0 + nightSeedU, 1.0f),
                        new Vector2(u1 + nightSeedU, 1.0f),
                        new Vector2(u1 + nightSeedU, 1.0f - nvStories / 4.0f),
                        new Vector2(u0 + nightSeedU, 1.0f - nvStories / 4.0f),
                        nightCol);
                }
            }

            var facesRoad = hasRoadDir && Vector2.Dot(outN2D, toRoad2D) > 0.32f;

            // 1a. 3D Ground-Floor Shopfront Awning / Canopy on street-facing commercial edges (full footprint road clearance!)
            if (wantsAwnings && facesRoad && awningsAdded < 2 && edgeLen >= 6.5f)
            {
                var insetT = MathF.Min(0.14f, 1.0f / edgeLen);
                var pa = Vector2.Lerp(a, b, insetT);
                var pb = Vector2.Lerp(a, b, 1f - insetT);
                var proj2 = outN2D * 1.45f;
                var frontA2 = worldCenter + pa + proj2;
                var frontM2 = worldCenter + (pa + pb) * 0.5f + proj2;
                var frontB2 = worldCenter + pb + proj2;
                var clearOfRoad = roadIndex is null
                    || (roadIndex.MinEdgeClearance(frontA2, 35f) >= 0.85f
                        && roadIndex.MinEdgeClearance(frontM2, 35f) >= 0.85f
                        && roadIndex.MinEdgeClearance(frontB2, 35f) >= 0.85f);
                if (clearOfRoad)
                {
                    var proj = outN * 1.35f;
                    var backA = offset + new Vector3(pa.X, 3.85f, pa.Y);
                    var backB = offset + new Vector3(pb.X, 3.85f, pb.Y);
                    var frontB = offset + new Vector3(pb.X, 3.25f, pb.Y) + proj;
                    var frontA = offset + new Vector3(pa.X, 3.25f, pa.Y) + proj;
                    var valB = frontB - new Vector3(0f, 0.28f, 0f);
                    var valA = frontA - new Vector3(0f, 0.28f, 0f);
                    var uAwn = MathF.Max(1f, Vector2.Distance(pa, pb) / 2.2f);
                    var slopeN = Vector3.Normalize(outN * 0.45f + Vector3.UnitY);

                    AddQuadCw(awningPiece, frontA, frontB, backB, backA, slopeN,
                        new Vector2(0, 1), new Vector2(uAwn, 1), new Vector2(uAwn, 0), new Vector2(0, 0), awningTint);
                    AddQuadCw(awningPiece, valA, valB, frontB, frontA, outN,
                        new Vector2(0, 1), new Vector2(uAwn, 1), new Vector2(uAwn, 0.78f), new Vector2(0, 0.78f), ScaleColor(awningTint, 0.85f));
                    AddQuadCw(awningPiece, backA, backB, frontB, frontA, -slopeN,
                        new Vector2(0, 0), new Vector2(uAwn, 0), new Vector2(uAwn, 1), new Vector2(0, 1), ScaleColor(awningTint, 0.55f));
                    awningsAdded++;
                }
            }

            // 1b. 3D Protruding Balconies on residential/apartment street facades (full outer edge road clearance!)
            if (wantsBalconies && facesRoad && balconiesAdded < 1 && edgeLen >= 8.0f)
            {
                var dir2 = edge / edgeLen;
                var balW = MathF.Min(edgeLen * 0.42f, 4.4f);
                var mid2 = (a + b) * 0.5f;
                var pL = mid2 - dir2 * (balW * 0.5f);
                var pR = mid2 + dir2 * (balW * 0.5f);
                var proj2 = outN2D * 0.95f;
                var clearOfRoad = roadIndex is null
                    || (roadIndex.MinEdgeClearance(worldCenter + pL + proj2, 35f) >= 0.85f
                        && roadIndex.MinEdgeClearance(worldCenter + mid2 + proj2, 35f) >= 0.85f
                        && roadIndex.MinEdgeClearance(worldCenter + pR + proj2, 35f) >= 0.85f);
                if (clearOfRoad)
                {
                    var dir3 = new Vector3(dir2.X, 0f, dir2.Y);
                    var depth = outN * 0.85f;
                    var floors = Math.Min(4, (int)((topY - 6.5f) / 6.4f));
                    for (var fl = 0; fl < floors; fl++)
                    {
                        var by = 6.4f + fl * 6.4f;
                        if (by + 1.4f >= topY) break;
                        // Concrete slab + front parapet rail
                        var bL0 = offset + new Vector3(pL.X, by, pL.Y);
                        var bR0 = offset + new Vector3(pR.X, by, pR.Y);
                        var fL0 = bL0 + depth;
                        var fR0 = bR0 + depth;
                        var fL1 = fL0 + new Vector3(0f, 1.05f, 0f);
                        var fR1 = fR0 + new Vector3(0f, 1.05f, 0f);
                        var bL1 = bL0 + new Vector3(0f, 1.05f, 0f);
                        var bR1 = bR0 + new Vector3(0f, 1.05f, 0f);
                        AddQuadCw(trimPiece, fL0, fR0, fR1, fL1, outN,
                            new Vector2(0, 0), new Vector2(balW / 2f, 0), new Vector2(balW / 2f, 0.5f), new Vector2(0, 0.5f), trimCol);
                        AddQuadCw(trimPiece, bL0, bR0, fR0, fL0, -Vector3.UnitY,
                            new Vector2(0, 0), new Vector2(balW / 2f, 0), new Vector2(balW / 2f, 0.4f), new Vector2(0, 0.4f), ScaleColor(trimCol, 0.72f));
                        AddQuadCw(trimPiece, bL0, fL0, fL1, bL1, -dir3,
                            new Vector2(0, 0), new Vector2(0.4f, 0), new Vector2(0.4f, 0.5f), new Vector2(0, 0.5f), trimCol);
                        AddQuadCw(trimPiece, fR0, bR0, bR1, fR1, dir3,
                            new Vector2(0, 0), new Vector2(0.4f, 0), new Vector2(0.4f, 0.5f), new Vector2(0, 0.5f), trimCol);
                    }
                    balconiesAdded++;
                }
            }

            // 1c. Vertical Glowing Neon / Commercial LED Blade Sign (dusk/night city atmosphere!)
            if (wantsNeon && facesRoad && neonsAdded < 1 && edgeLen >= 7.5f && neonPiece is not null)
            {
                var dir2 = edge / edgeLen;
                var signBase2D = Vector2.Lerp(a, b, 0.22f);
                var signOuterWorld = worldCenter + signBase2D + outN2D * 1.15f;
                var signOuterL = signOuterWorld + dir2 * 0.18f;
                var signOuterR = signOuterWorld - dir2 * 0.18f;
                var clearOfRoad = roadIndex is null
                    || (roadIndex.MinEdgeClearance(signOuterWorld, 35f) >= 0.85f
                        && roadIndex.MinEdgeClearance(signOuterL, 35f) >= 0.85f
                        && roadIndex.MinEdgeClearance(signOuterR, 35f) >= 0.85f);
                if (clearOfRoad)
                {
                    var sideN = new Vector3(dir2.X, 0f, dir2.Y);
                    var sY0 = 5.2f;
                    var sY1 = MathF.Min(topY - 1.2f, sY0 + Math.Clamp(topY * 0.28f, 3.6f, 8.2f));
                    if (sY1 - sY0 >= 3.2f)
                    {
                        var halfT = sideN * 0.14f;
                        var inPt = offset + new Vector3(signBase2D.X, 0f, signBase2D.Y) + outN * 0.18f;
                        var outPt = inPt + outN * 0.92f;
                        var stripCol = (int)(seedId % 4UL);
                        var nu0 = stripCol * 0.25f + 0.02f;
                        var nu1 = (stripCol + 1) * 0.25f - 0.02f;

                        // Dark daytime frame + glowing neon blade faces on BOTH sides perpendicular to street!
                        var pIn0A = inPt + new Vector3(0, sY0, 0) + halfT;
                        var pOut0A = outPt + new Vector3(0, sY0, 0) + halfT;
                        var pOut1A = outPt + new Vector3(0, sY1, 0) + halfT;
                        var pIn1A = inPt + new Vector3(0, sY1, 0) + halfT;

                        var pIn0B = inPt + new Vector3(0, sY0, 0) - halfT;
                        var pOut0B = outPt + new Vector3(0, sY0, 0) - halfT;
                        var pOut1B = outPt + new Vector3(0, sY1, 0) - halfT;
                        var pIn1B = inPt + new Vector3(0, sY1, 0) - halfT;

                        var darkFrame = Color.FromArgb(255, 62, 66, 74);
                        AddQuadCw(trimPiece, pIn0A, pOut0A, pOut1A, pIn1A, sideN, new(0, 0), new(1, 0), new(1, 1), new(0, 1), darkFrame);
                        AddQuadCw(trimPiece, pOut0B, pIn0B, pIn1B, pOut1B, -sideN, new(0, 0), new(1, 0), new(1, 1), new(0, 1), darkFrame);
                        AddQuadCw(trimPiece, pOut0A, pOut0B, pOut1B, pOut1A, outN, new(0, 0), new(0.2f, 0), new(0.2f, 1), new(0, 1), darkFrame);

                        var glowShift = sideN * 0.03f;
                        AddQuadCw(neonPiece, pIn0A + glowShift, pOut0A + glowShift, pOut1A + glowShift, pIn1A + glowShift, sideN,
                            new Vector2(nu0, 1), new Vector2(nu1, 1), new Vector2(nu1, 0), new Vector2(nu0, 0), nightCol);
                        AddQuadCw(neonPiece, pOut0B - glowShift, pIn0B - glowShift, pIn1B - glowShift, pOut1B - glowShift, -sideN,
                            new Vector2(nu0, 1), new Vector2(nu1, 1), new Vector2(nu1, 0), new Vector2(nu0, 0), nightCol);
                        neonsAdded++;
                    }
                }
            }
        }

        // 2. Cap underside AND add 3D structural piloti support columns under elevated building:parts!
        //    Eliminates floating cantilevered slabs in Singapore Orchard / Manhattan / Tokyo!
        var hasPiloti = false;
        if (minHeightM >= 2.5f)
        {
            var underTris = TriangulateSimplePolygon(poly);
            foreach (var (ia, ib, ic) in underTris)
            {
                var a = offset + new Vector3(poly[ia].X, baseY, poly[ia].Y);
                var b = offset + new Vector3(poly[ib].X, baseY, poly[ib].Y);
                var c = offset + new Vector3(poly[ic].X, baseY, poly[ic].Y);
                AddTriCw(trimPiece, a, b, c, -Vector3.UnitY,
                    new Vector2(poly[ia].X / 8f, poly[ia].Y / 8f),
                    new Vector2(poly[ib].X / 8f, poly[ib].Y / 8f),
                    new Vector2(poly[ic].X / 8f, poly[ic].Y / 8f), ScaleColor(trimCol, 0.72f));
            }

            // Place up to 4 sturdy structural support columns inset inside the cantilevered slab down to ground
            // (checking all 4 column footprint corners against every nearby road so skybridges stay clear over streets!)
            var step = Math.Max(1, poly.Count / 4);
            var colsPlaced = 0;
            for (var i = 0; i < poly.Count && colsPlaced < 4; i += step)
            {
                var v = poly[i];
                var vLen = v.Length();
                var insetV = vLen > 2.2f ? v * ((vLen - 1.2f) / vLen) : Vector2.Zero;
                var colWorld = worldCenter + insetV;
                if (roadIndex is not null && (
                    roadIndex.MinEdgeClearance(colWorld, 35f) < 1.8f
                    || roadIndex.MinEdgeClearance(colWorld + new Vector2(0.6f, 0.6f), 35f) < 1.25f
                    || roadIndex.MinEdgeClearance(colWorld + new Vector2(-0.6f, 0.6f), 35f) < 1.25f
                    || roadIndex.MinEdgeClearance(colWorld + new Vector2(0.6f, -0.6f), 35f) < 1.25f
                    || roadIndex.MinEdgeClearance(colWorld + new Vector2(-0.6f, -0.6f), 35f) < 1.25f))
                {
                    continue;
                }
                AddBox(trimPiece, offset + new Vector3(insetV.X, -1.2f, insetV.Y), 0.55f, baseY + 1.35f, 0.55f, ScaleColor(trimCol, 0.85f), AddQuadCw);
                colsPlaced++;
                hasPiloti = true;
            }
        }

        // 3. Real 3D roof matching OSM roof:shape + 3D Cornices, Crowns, Spires, Water Towers & Aviation Beacons!
        var builtPitched = false;
        if (roofShape is "gabled" or "hipped" && poly.Count == 4)
        {
            var e01 = Vector2.Distance(poly[0], poly[1]);
            var e12 = Vector2.Distance(poly[1], poly[2]);
            Vector2 p0, p1, p2, p3;
            if (e01 >= e12) { p0 = poly[0]; p1 = poly[1]; p2 = poly[2]; p3 = poly[3]; }
            else { p0 = poly[1]; p1 = poly[2]; p2 = poly[3]; p3 = poly[0]; }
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
                var rA = offset + new Vector3(rA2.X, topY + ridgeH, rA2.Y);
                var rB = offset + new Vector3(rB2.X, topY + ridgeH, rB2.Y);
                var v0 = offset + new Vector3(p0.X, topY, p0.Y);
                var v1 = offset + new Vector3(p1.X, topY, p1.Y);
                var v2 = offset + new Vector3(p2.X, topY, p2.Y);
                var v3 = offset + new Vector3(p3.X, topY, p3.Y);

                var n1 = ComputeUpwardNormal(v0, v1, rA);
                AddQuadCw(roofPiece, v0, v1, rB, rA, n1,
                    new Vector2(0, 0), new Vector2(spanLen / 4f, 0), new Vector2(spanLen / 4f, spanWid / 5f), new Vector2(0, spanWid / 5f), roofTint);
                var n2 = ComputeUpwardNormal(v2, v3, rB);
                AddQuadCw(roofPiece, v2, v3, rA, rB, n2,
                    new Vector2(0, 0), new Vector2(spanLen / 4f, 0), new Vector2(spanLen / 4f, spanWid / 5f), new Vector2(0, spanWid / 5f), roofTint);

                if (roofShape == "hipped")
                {
                    var n3 = ComputeUpwardNormal(v3, v0, rA);
                    var n4 = ComputeUpwardNormal(v1, v2, rB);
                    AddTriCw(roofPiece, v3, v0, rA, n3, new Vector2(0, 0), new Vector2(spanWid / 4f, 0), new Vector2(spanWid / 8f, spanWid / 5f), roofTint);
                    AddTriCw(roofPiece, v1, v2, rB, n4, new Vector2(0, 0), new Vector2(spanWid / 4f, 0), new Vector2(spanWid / 8f, spanWid / 5f), roofTint);
                }
                else
                {
                    var gN1 = Vector3.Normalize(new Vector3(p0.Y - p3.Y, 0f, -(p0.X - p3.X)));
                    var gN2 = Vector3.Normalize(new Vector3(p2.Y - p1.Y, 0f, -(p2.X - p1.X)));
                    AddTriCw(wallPiece, v3, v0, rA, gN1, new Vector2(0, 0.5f), new Vector2(spanWid / 8f, 0.5f), new Vector2(spanWid / 16f, 0.1f), wallTint);
                    AddTriCw(wallPiece, v1, v2, rB, gN2, new Vector2(0, 0.5f), new Vector2(spanWid / 8f, 0.5f), new Vector2(spanWid / 16f, 0.1f), wallTint);
                }
                // Classic residential brick chimney on pitched roofs
                if (spanLen >= 6f && (seedId % 2UL == 0))
                {
                    var chPos = Vector3.Lerp(rA, rB, 0.25f) + new Vector3(0f, -0.5f, 0f);
                    AddBox(trimPiece, chPos, 0.42f, 1.6f, 0.42f, Color.FromArgb(255, 138, 102, 92), AddQuadCw);
                }
                builtPitched = true;
            }
        }
        else if (roofShape == "skillion" && poly.Count == 4)
        {
            var e01 = Vector2.Distance(poly[0], poly[1]);
            var e12 = Vector2.Distance(poly[1], poly[2]);
            Vector2 p0, p1, p2, p3;
            if (e01 >= e12) { p0 = poly[0]; p1 = poly[1]; p2 = poly[2]; p3 = poly[3]; }
            else { p0 = poly[1]; p1 = poly[2]; p2 = poly[3]; p3 = poly[0]; }
            var spanLen = 0.5f * (Vector2.Distance(p0, p1) + Vector2.Distance(p3, p2));
            var spanWid = 0.5f * (Vector2.Distance(p1, p2) + Vector2.Distance(p3, p0));
            if (spanLen >= 3f && spanWid >= 3f)
            {
                var rise = Math.Clamp(spanWid * 0.22f, 1.4f, 4.5f);
                var v0 = offset + new Vector3(p0.X, topY, p0.Y);
                var v1 = offset + new Vector3(p1.X, topY, p1.Y);
                var v2 = offset + new Vector3(p2.X, topY + rise, p2.Y);
                var v3 = offset + new Vector3(p3.X, topY + rise, p3.Y);
                var v2b = offset + new Vector3(p2.X, topY, p2.Y);
                var v3b = offset + new Vector3(p3.X, topY, p3.Y);
                AddQuadCw(roofPiece, v0, v1, v2, v3, ComputeUpwardNormal(v0, v1, v2),
                    new(0, 0), new(spanLen / 4f, 0), new(spanLen / 4f, spanWid / 4f), new(0, spanWid / 4f), roofTint);
                var backN = Vector3.Normalize(new Vector3(p3.Y - p2.Y, 0f, -(p3.X - p2.X)));
                AddQuadCw(wallPiece, v2b, v3b, v3, v2, backN, new(0, 1), new(spanLen / 6f, 1), new(spanLen / 6f, 0.5f), new(0, 0.5f), wallTint);
                var gN1 = Vector3.Normalize(new Vector3(p0.Y - p3.Y, 0f, -(p0.X - p3.X)));
                var gN2 = Vector3.Normalize(new Vector3(p2.Y - p1.Y, 0f, -(p2.X - p1.X)));
                AddTriCw(wallPiece, v3b, v0, v3, gN1, new(0, 1), new(spanWid / 6f, 1), new(0, 0.5f), wallTint);
                AddTriCw(wallPiece, v1, v2b, v2, gN2, new(0, 1), new(spanWid / 6f, 1), new(spanWid / 6f, 0.5f), wallTint);
                builtPitched = true;
            }
        }
        else if (roofShape == "vault" && poly.Count == 4)
        {
            var e01 = Vector2.Distance(poly[0], poly[1]);
            var e12 = Vector2.Distance(poly[1], poly[2]);
            Vector2 p0, p1, p2, p3;
            if (e01 >= e12) { p0 = poly[0]; p1 = poly[1]; p2 = poly[2]; p3 = poly[3]; }
            else { p0 = poly[1]; p1 = poly[2]; p2 = poly[3]; p3 = poly[0]; }
            var spanLen = 0.5f * (Vector2.Distance(p0, p1) + Vector2.Distance(p3, p2));
            var spanWid = 0.5f * (Vector2.Distance(p1, p2) + Vector2.Distance(p3, p0));
            if (spanLen >= 4f && spanWid >= 4f)
            {
                var archH = Math.Clamp(spanWid * 0.32f, 2.0f, 8.5f);
                const int segs = 6;
                for (var si = 0; si < segs; si++)
                {
                    var t0 = si / (float)segs;
                    var t1 = (si + 1) / (float)segs;
                    var y0 = topY + MathF.Sin(t0 * MathF.PI) * archH;
                    var y1 = topY + MathF.Sin(t1 * MathF.PI) * archH;
                    var a0 = Vector2.Lerp(p0, p3, t0);
                    var b0 = Vector2.Lerp(p1, p2, t0);
                    var a1 = Vector2.Lerp(p0, p3, t1);
                    var b1 = Vector2.Lerp(p1, p2, t1);
                    var va0 = offset + new Vector3(a0.X, y0, a0.Y);
                    var vb0 = offset + new Vector3(b0.X, y0, b0.Y);
                    var vb1 = offset + new Vector3(b1.X, y1, b1.Y);
                    var va1 = offset + new Vector3(a1.X, y1, a1.Y);
                    AddQuadCw(roofPiece, va0, vb0, vb1, va1, ComputeUpwardNormal(va0, vb0, va1),
                        new(0, t0 * 2f), new(spanLen / 5f, t0 * 2f), new(spanLen / 5f, t1 * 2f), new(0, t1 * 2f), roofTint);
                }
                // Close both barrel-vault gable ends with recessed architectural wall triangles
                var cA = offset + new Vector3((p0.X + p3.X) * 0.5f, topY, (p0.Y + p3.Y) * 0.5f);
                var cB = offset + new Vector3((p1.X + p2.X) * 0.5f, topY, (p1.Y + p2.Y) * 0.5f);
                var endN1 = Vector3.Normalize(new Vector3(p0.Y - p3.Y, 0f, -(p0.X - p3.X)));
                var endN2 = -endN1;
                for (var si = 0; si < segs; si++)
                {
                    var t0 = si / (float)segs; var t1 = (si + 1) / (float)segs;
                    var y0 = topY + MathF.Sin(t0 * MathF.PI) * archH;
                    var y1 = topY + MathF.Sin(t1 * MathF.PI) * archH;
                    var a0 = Vector2.Lerp(p0, p3, t0); var a1 = Vector2.Lerp(p0, p3, t1);
                    var b0 = Vector2.Lerp(p1, p2, t0); var b1 = Vector2.Lerp(p1, p2, t1);
                    AddTriCw(wallPiece, cA, offset + new Vector3(a0.X, y0, a0.Y), offset + new Vector3(a1.X, y1, a1.Y), endN1, new(0.5f, 1), new(t0, 0.3f), new(t1, 0.3f), wallTint);
                    AddTriCw(wallPiece, cB, offset + new Vector3(b1.X, y1, b1.Y), offset + new Vector3(b0.X, y0, b0.Y), endN2, new(0.5f, 1), new(t1, 0.3f), new(t0, 0.3f), wallTint);
                }
                builtPitched = true;
            }
        }
        else if (roofShape is "dome" or "onion" && PointInPolygon2D(Vector2.Zero, poly))
        {
            // Flat base deck + 8-sided multi-ring geodesic hemisphere/onion dome + cupola lantern!
            var baseTris = TriangulateSimplePolygon(poly);
            foreach (var (ia, ib, ic) in baseTris)
            {
                AddTriCw(roofPiece,
                    offset + new Vector3(poly[ia].X, topY, poly[ia].Y),
                    offset + new Vector3(poly[ib].X, topY, poly[ib].Y),
                    offset + new Vector3(poly[ic].X, topY, poly[ic].Y),
                    Vector3.UnitY,
                    new(poly[ia].X / 8f, poly[ia].Y / 8f), new(poly[ib].X / 8f, poly[ib].Y / 8f), new(poly[ic].X / 8f, poly[ic].Y / 8f), roofTint);
            }
            var domeR = Math.Clamp(PolygonEdgeDistanceToOrigin(poly) * 0.82f, 2.5f, 16.0f);
            var domeH = roofShape == "onion" ? domeR * 1.35f : domeR * 0.92f;
            const int sides = 8;
            const int rings = 4;
            float[] rProf = roofShape == "onion" ? [0.85f, 1.06f, 0.72f, 0.24f, 0.0f] : [1.0f, 0.90f, 0.66f, 0.32f, 0.0f];
            float[] hProf = [0.0f, 0.28f, 0.58f, 0.84f, 1.0f];
            var domeTint = roofShape == "onion" ? Color.FromArgb(255, 166, 144, 96) : roofTint;
            for (var ri = 0; ri < rings; ri++)
            {
                var r0 = domeR * rProf[ri]; var r1 = domeR * rProf[ri + 1];
                var y0 = topY + domeH * hProf[ri]; var y1 = topY + domeH * hProf[ri + 1];
                for (var si = 0; si < sides; si++)
                {
                    var a0 = si * (MathF.PI * 2f / sides);
                    var a1 = (si + 1) * (MathF.PI * 2f / sides);
                    var p00 = offset + new Vector3(MathF.Cos(a0) * r0, y0, MathF.Sin(a0) * r0);
                    var p10 = offset + new Vector3(MathF.Cos(a1) * r0, y0, MathF.Sin(a1) * r0);
                    if (ri == rings - 1)
                    {
                        var apex = offset + new Vector3(0f, y1, 0f);
                        AddTriCw(roofPiece, p00, p10, apex, ComputeRadialOutwardNormal(p00, p10, apex, offset), new(0, 0), new(1, 0), new(0.5f, 1), domeTint);
                    }
                    else
                    {
                        var p01 = offset + new Vector3(MathF.Cos(a0) * r1, y1, MathF.Sin(a0) * r1);
                        var p11 = offset + new Vector3(MathF.Cos(a1) * r1, y1, MathF.Sin(a1) * r1);
                        AddQuadCw(roofPiece, p00, p10, p11, p01, ComputeRadialOutwardNormal(p00, p10, p01, offset), new(0, 0), new(1, 0), new(1, 1), new(0, 1), domeTint);
                    }
                }
            }
            // Cupola lantern spire atop dome
            AddBox(trimPiece, offset + new Vector3(0f, topY + domeH - 0.3f, 0f), MathF.Max(0.45f, domeR * 0.14f), MathF.Max(1.8f, domeH * 0.28f), MathF.Max(0.45f, domeR * 0.14f), trimCol, AddQuadCw);
            builtPitched = true;
        }
        else if (roofShape == "pyramidal" && PointInPolygon2D(Vector2.Zero, poly))
        {
            var maxR = poly.Max(p => p.Length());
            var peakH = Math.Clamp(maxR * 0.45f, 2.2f, 12.0f);
            var apex = offset + new Vector3(0f, topY + peakH, 0f);
            for (var i = 0; i < poly.Count; i++)
            {
                var a = offset + new Vector3(poly[i].X, topY, poly[i].Y);
                var b = offset + new Vector3(poly[(i + 1) % poly.Count].X, topY, poly[(i + 1) % poly.Count].Y);
                var n = ComputeUpwardNormal(a, b, apex);
                AddTriCw(roofPiece, a, b, apex, n, new Vector2(0, 0), new Vector2(Vector3.Distance(a, b) / 4f, 0), new Vector2(0.5f, peakH / 4f), roofTint);
            }
            builtPitched = true;
        }

        if (!builtPitched)
        {
            var tris = TriangulateSimplePolygon(poly);
            if (tris.Count == 0) return (wallPiece.Triangles.Count > startWallTris, neonsAdded, awningsAdded, hasPiloti);
            foreach (var (ia, ib, ic) in tris)
            {
                var a = offset + new Vector3(poly[ia].X, topY, poly[ia].Y);
                var b = offset + new Vector3(poly[ib].X, topY, poly[ib].Y);
                var c = offset + new Vector3(poly[ic].X, topY, poly[ic].Y);
                AddTriCw(roofPiece, a, b, c, Vector3.UnitY,
                    new Vector2(poly[ia].X / 8f, poly[ia].Y / 8f),
                    new Vector2(poly[ib].X / 8f, poly[ib].Y / 8f),
                    new Vector2(poly[ic].X / 8f, poly[ic].Y / 8f), roofTint);
            }

            // 3D Overhanging Cornice Molding + Parapet Lip around flat roofs
            var paraH = topY + 0.72f;
            var corniceLip = topY >= 9.0f ? 0.36f : 0.16f;
            for (var i = 0; i < poly.Count; i++)
            {
                var a = poly[i];
                var b = poly[(i + 1) % poly.Count];
                var edge = b - a;
                var len = edge.Length();
                if (len < 0.25f) continue;
                var outN = Vector3.Normalize(new Vector3(edge.Y, 0f, -edge.X));
                var lip = outN * corniceLip;
                AddQuadCw(trimPiece,
                    offset + new Vector3(a.X, topY - 0.12f, a.Y) + lip, offset + new Vector3(b.X, topY - 0.12f, b.Y) + lip,
                    offset + new Vector3(b.X, paraH, b.Y) + lip, offset + new Vector3(a.X, paraH, a.Y) + lip,
                    outN, new Vector2(0, 0), new Vector2(len / 5f, 0), new Vector2(len / 5f, 0.25f), new Vector2(0, 0.25f), trimCol);
                AddQuadCw(trimPiece,
                    offset + new Vector3(a.X, topY - 0.12f, a.Y), offset + new Vector3(b.X, topY - 0.12f, b.Y),
                    offset + new Vector3(b.X, topY - 0.12f, b.Y) + lip, offset + new Vector3(a.X, topY - 0.12f, a.Y) + lip,
                    -Vector3.UnitY, new Vector2(0, 0), new Vector2(len / 5f, 0), new Vector2(len / 5f, 0.15f), new Vector2(0, 0.15f), ScaleColor(trimCol, 0.65f));
            }

            // Rooftop mechanical penthouses, HVAC units, NYC water towers, Art Deco crowns & skyscraper spires!
            if (topY >= 12f && PointInPolygon2D(Vector2.Zero, poly))
            {
                var edgeDist = PolygonEdgeDistanceToOrigin(poly);
                if (topY >= 46f && edgeDist >= 5.0f)
                {
                    // Stepped skyscraper architectural crown + spire + crimson night aviation beacon!
                    var crownHalf = Math.Clamp(edgeDist * 0.56f, 2.8f, 9.5f);
                    var crownH = Math.Clamp(spanH * 0.09f, 3.5f, 9.5f);
                    AddBox(wallPiece, offset + new Vector3(0f, topY, 0f), crownHalf, crownH, crownHalf, wallTint, AddQuadCw);
                    var capHalf = crownHalf * 0.58f;
                    var capH = Math.Clamp(crownH * 0.55f, 2.2f, 5.5f);
                    AddBox(trimPiece, offset + new Vector3(0f, topY + crownH, 0f), capHalf, capH, capHalf, trimCol, AddQuadCw);
                    if (topY >= 64f && (seedId % 3UL != 2))
                    {
                        var spireBaseY = topY + crownH + capH;
                        var spireH = Math.Clamp(topY * 0.14f, 8.0f, 22.0f);
                        AddBox(trimPiece, offset + new Vector3(0f, spireBaseY, 0f), 0.32f, spireH, 0.32f, Color.FromArgb(255, 146, 150, 156), AddQuadCw);
                        if (beaconPiece is not null && topY >= 80f)
                        {
                            AddBox(beaconPiece, offset + new Vector3(0f, spireBaseY + spireH, 0f), 0.52f, 0.95f, 0.52f, nightCol, AddQuadCw);
                        }
                    }
                }
                else
                {
                    var boxHalf = Math.Clamp(edgeDist * 0.42f, 0f, 4.6f);
                    var boxH = Math.Clamp(spanH * 0.08f, 2.0f, 3.6f);
                    if (boxHalf >= 1.5f)
                    {
                        AddBox(trimPiece, offset + new Vector3(0f, topY, 0f), boxHalf, boxH, boxHalf, trimCol, AddQuadCw);
                        // Secondary rooftop HVAC chiller unit
                        if (edgeDist >= 5.5f)
                        {
                            AddBox(trimPiece, offset + new Vector3(boxHalf * 0.65f, topY, -boxHalf * 0.65f), 1.1f, 1.35f, 0.9f, Color.FromArgb(255, 114, 120, 126), AddQuadCw);
                        }
                        // Iconic NYC/North-American rooftop wooden water tower on brick/brownstone mid-rises!
                        if (regionZone == "anglo_na" && wallPack is "us_brick" or "us_brownstone" && topY is >= 14f and <= 42f && edgeDist >= 5.0f && (seedId % 3UL == 0))
                        {
                            var wtPos = offset + new Vector3(-boxHalf * 0.65f, topY, boxHalf * 0.55f);
                            var woodCol = Color.FromArgb(255, 122, 92, 68);
                            AddBox(trimPiece, wtPos, 0.22f, 2.2f, 0.22f, Color.FromArgb(255, 68, 70, 74), AddQuadCw);
                            AddBox(trimPiece, wtPos + new Vector3(0, 2.2f, 0), 1.25f, 2.5f, 1.25f, woodCol, AddQuadCw);
                            // Conical roof cap
                            var apex = wtPos + new Vector3(0, 5.7f, 0);
                            var c0 = wtPos + new Vector3(-1.35f, 4.7f, -1.35f);
                            var c1 = wtPos + new Vector3(1.35f, 4.7f, -1.35f);
                            var c2 = wtPos + new Vector3(1.35f, 4.7f, 1.35f);
                            var c3 = wtPos + new Vector3(-1.35f, 4.7f, 1.35f);
                            AddTriCw(roofPiece, c0, c1, apex, ComputeUpwardNormal(c0, c1, apex), new(0, 0), new(1, 0), new(0.5f, 1), roofTint);
                            AddTriCw(roofPiece, c1, c2, apex, ComputeUpwardNormal(c1, c2, apex), new(0, 0), new(1, 0), new(0.5f, 1), roofTint);
                            AddTriCw(roofPiece, c2, c3, apex, ComputeUpwardNormal(c2, c3, apex), new(0, 0), new(1, 0), new(0.5f, 1), roofTint);
                            AddTriCw(roofPiece, c3, c0, apex, ComputeUpwardNormal(c3, c0, apex), new(0, 0), new(1, 0), new(0.5f, 1), roofTint);
                        }
                    }
                    // Times Square / Shibuya / Orchard Rooftop Glowing Mega-LED Commercial Billboard!
                    if (billboardPiece is not null && hasRoadDir && edgeDist >= 4.5f && topY is >= 18f and <= 75f
                        && wallPack is "us_glass" or "us_modern_office" or "asian_shop" or "us_brick" or "tropical"
                        && ((regionZone == "asia" ? (seedId % 4UL == 0) : (seedId % 6UL == 0))))
                    {
                        var bFwd = new Vector3(toRoad2D.X, 0f, toRoad2D.Y);
                        var bSide = new Vector3(-toRoad2D.Y, 0f, toRoad2D.X);
                        var halfW = Math.Clamp(edgeDist * 0.62f, 2.8f, 6.2f);
                        var bH = Math.Clamp(halfW * 0.92f, 3.2f, 5.8f);
                        var baseP = offset + new Vector3(0f, topY + 0.7f, 0f);
                        // Twin steel rooftop support struts + dark daytime cabinet back + vibrant LED face
                        AddBox(trimPiece, baseP + bSide * (halfW * 0.65f), 0.18f, bH + 0.6f, 0.18f, Color.FromArgb(255, 68, 72, 78), AddQuadCw);
                        AddBox(trimPiece, baseP - bSide * (halfW * 0.65f), 0.18f, bH + 0.6f, 0.18f, Color.FromArgb(255, 68, 72, 78), AddQuadCw);
                        var frameY0 = topY + 1.3f;
                        var frameY1 = frameY0 + bH;
                        var pBL = offset - bSide * halfW + new Vector3(0, frameY0, 0);
                        var pBR = offset + bSide * halfW + new Vector3(0, frameY0, 0);
                        var pTR = offset + bSide * halfW + new Vector3(0, frameY1, 0);
                        var pTL = offset - bSide * halfW + new Vector3(0, frameY1, 0);
                        var backShift = -bFwd * 0.24f;
                        var darkCab = Color.FromArgb(255, 58, 62, 70);
                        AddQuadCw(trimPiece, pBL, pBR, pTR, pTL, bFwd, new(0, 0), new(1, 0), new(1, 1), new(0, 1), darkCab);
                        AddQuadCw(trimPiece, pBR + backShift, pBL + backShift, pTL + backShift, pTR + backShift, -bFwd, new(0, 0), new(1, 0), new(1, 1), new(0, 1), darkCab);
                        var panelIdx = (int)((seedId >> 7) & 1UL);
                        var u0B = panelIdx * 0.5f;
                        var u1B = u0B + 0.5f;
                        var glowOff = bFwd * 0.05f;
                        AddQuadCw(billboardPiece, pBL + glowOff, pBR + glowOff, pTR + glowOff, pTL + glowOff, bFwd,
                            new(u0B, 1), new(u1B, 1), new(u1B, 0), new(u0B, 0), nightCol);
                        neonsAdded++;
                    }
                }
            }
        }

        return (wallPiece.Triangles.Count > startWallTris && roofPiece.Triangles.Count > startRoofTris, neonsAdded, awningsAdded, hasPiloti);
    }

    public static PmdModel? BuildExtrudedBuildingPmd(
        List<Vector2> poly,
        float heightM,
        string roofShape,
        string wallMatPath,
        string roofMatPath,
        Color wallTint,
        Color roofTint,
        float minHeightM = 0f,
        bool emitNightGlow = false)
    {
        if (poly.Count < 3) return null;
        var builder = new BlockMeshBuilder();
        var wallPiece = builder.GetOrAddPiece(wallMatPath);
        var roofPiece = builder.GetOrAddPiece(roofMatPath);
        var trimPiece = builder.GetOrAddPiece($"/model/wf_custom/{TrimMetalMatName}.mat");
        var awningPiece = builder.GetOrAddPiece($"/model/wf_custom/{AwningMatName}.mat");
        var nightPiece = emitNightGlow ? builder.GetOrAddPiece($"/model/wf_custom/{NightWindowMatName}.mat") : null;
        var (added, _, _, _) = AppendBuildingToPieces(
            wallPiece, roofPiece, trimPiece, awningPiece, nightPiece, null, null, null,
            poly, Vector3.Zero, Vector2.Zero, 100f, Vector2.Zero, null,
            minHeightM, heightM, roofShape, "eu_classic", "europe", wallTint, roofTint, 1UL);
        if (!added) return null;
        return builder.Build();
    }

    /// <summary>
    /// v0.11.0 Iconic Procedural 3D Bridge Superstructures (Zero DLCs, Collision = false, 8m+ Clear Truck Headroom!):
    /// Detects OSM suspension, cable-stayed, arch &amp; major water-crossing bridges and emits native .pmd/.pmg
    /// twin pylon towers, sweeping parabolic steel main cables, vertical hanger rods, tied-arch ribs &amp; aviation beacons!
    /// </summary>
    public static int BuildIconicBridgeSuperstructures(
        Map map,
        CustomAssetRegistry registry,
        Dictionary<ulong, string> roadBridgeStructures,
        HashSet<ulong> bridgeRoadUids,
        LivingCityBuilder.RoadSpatialIndex roadIndex,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants)
    {
        if (bridgeRoadUids.Count == 0) return 0;
        registry.EnsureSharedMaterialsWritten();

        var bridgeRoads = map.MapItems.Values.OfType<Road>()
            .Where(r => bridgeRoadUids.Contains(r.Uid))
            .ToList();
        if (bridgeRoads.Count == 0) return 0;

        // Group connected bridge road segments into continuous bridge spans
        var visited = new HashSet<ulong>();
        var bridgesBuilt = 0;
        var steelCol = Color.FromArgb(255, 136, 142, 150);
        var stoneCol = Color.FromArgb(255, 156, 148, 134);
        var cableCol = Color.FromArgb(255, 88, 94, 102);
        var beaconCol = Color.FromArgb(255, 128, 128, 128);

        foreach (var seed in bridgeRoads)
        {
            if (bridgesBuilt >= 16) break;
            if (!visited.Add(seed.Uid)) continue;

            var chain = new List<Road> { seed };
            var queue = new Queue<Road>();
            queue.Enqueue(seed);
            while (queue.Count > 0 && chain.Count < 12)
            {
                var cur = queue.Dequeue();
                foreach (var nb in new[] { cur.Node.BackwardItem, cur.Node.ForwardItem, cur.ForwardNode.BackwardItem, cur.ForwardNode.ForwardItem })
                {
                    if (nb is Road nr && bridgeRoadUids.Contains(nr.Uid) && visited.Add(nr.Uid))
                    {
                        chain.Add(nr);
                        queue.Enqueue(nr);
                    }
                }
            }

            // Evaluate Hermite-sampled road spline points along EVERY segment in the bridge chain so
            // curved ramps/viaducts (even curved single-segment bridges!) are accurately detected and rejected!
            var sampledPts = new List<Vector3>(chain.Count * 5);
            foreach (var r in chain)
            {
                sampledPts.Add(r.Node.Position);
                sampledPts.Add(ScsMapBuilder.EvaluateRoadSpline(r, 0.25f).Pos);
                sampledPts.Add(ScsMapBuilder.EvaluateRoadSpline(r, 0.50f).Pos);
                sampledPts.Add(ScsMapBuilder.EvaluateRoadSpline(r, 0.75f).Pos);
                sampledPts.Add(r.ForwardNode.Position);
            }
            Vector3 pA = sampledPts[0], pB = sampledPts[0];
            var maxDist = 0f;
            for (var i = 0; i < sampledPts.Count; i++)
            {
                for (var j = i + 1; j < sampledPts.Count; j++)
                {
                    var d = Vector2.Distance(new Vector2(sampledPts[i].X, sampledPts[i].Z), new Vector2(sampledPts[j].X, sampledPts[j].Z));
                    if (d > maxDist) { maxDist = d; pA = sampledPts[i]; pB = sampledPts[j]; }
                }
            }
            if (maxDist < 34f) continue;

            var dir2 = Vector2.Normalize(new Vector2(pB.X - pA.X, pB.Z - pA.Z));
            var perp2 = new Vector2(-dir2.Y, dir2.X);
            var pA2 = new Vector2(pA.X, pA.Z);
            var maxLatDev = 0f;
            foreach (var pt in sampledPts)
            {
                var rel = new Vector2(pt.X, pt.Z) - pA2;
                var lat = MathF.Abs(Vector2.Dot(rel, perp2));
                if (lat > maxLatDev) maxLatDev = lat;
            }
            if (maxLatDev > 5.0f) continue;

            // Sample actual Hermite-evaluated road deck elevation along the bridge chain!
            float SampleChainDeckY(float u)
            {
                var targetProj = u * maxDist;
                float bestY = pA.Y + (pB.Y - pA.Y) * u;
                float bestDiff = float.MaxValue;
                foreach (var pt in sampledPts)
                {
                    var proj = Vector2.Dot(new Vector2(pt.X, pt.Z) - pA2, dir2);
                    var diff = MathF.Abs(proj - targetProj);
                    if (diff < bestDiff)
                    {
                        bestDiff = diff;
                        bestY = pt.Y;
                    }
                }
                return bestY;
            }

            // Explicit OSM bridge:structure tag takes precedence over span-length heuristics!
            var explicitStruct = chain
                .Select(r => roadBridgeStructures.GetValueOrDefault(r.Uid, ""))
                .FirstOrDefault(s => !string.IsNullOrWhiteSpace(s))?.Trim().ToLowerInvariant() ?? "";
            var isExplicitArch = explicitStruct is "arch" or "truss";
            var isExplicitSusp = explicitStruct is "suspension" or "cable-stayed";
            var isSuspension = isExplicitSusp || (!isExplicitArch && maxDist >= 85f);
            var isArch = !isSuspension && (isExplicitArch || maxDist >= 38f);
            if (!isSuspension && !isArch) continue;

            var mid = (pA + pB) * 0.5f;
            var dir3 = new Vector3(dir2.X, 0f, dir2.Y);
            var perp3 = new Vector3(perp2.X, 0f, perp2.Y);
            var maxHalfW = chain.Max(r => ScsMapBuilder.GetRoadHalfWidthM(r.RoadType.ToString()));
            const float towerLegHalf = 1.35f;
            var sideOff = maxHalfW + towerLegHalf + 1.0f; // Complete 2.7m tower leg strictly outside bridge shoulders!

            // Verify COMPLETE 2.7m × 2.7m suspension pylon tower footprints (plus 0.35m safety margin)
            // never intersect ANY road corridor (neither the bridge itself nor adjacent ramps/arterials)!
            if (isSuspension)
            {
                var legBlocked = false;
                foreach (var tf in new[] { 0.22f, 0.78f })
                {
                    var bc2 = pA2 + dir2 * (tf * maxDist);
                    var legL = bc2 - perp2 * sideOff;
                    var legR = bc2 + perp2 * sideOff;
                    if (roadIndex.IntersectsRect(legL.X - towerLegHalf, legL.Y - towerLegHalf, legL.X + towerLegHalf, legL.Y + towerLegHalf, 0.35f)
                        || roadIndex.IntersectsRect(legR.X - towerLegHalf, legR.Y - towerLegHalf, legR.X + towerLegHalf, legR.Y + towerLegHalf, 0.35f))
                    {
                        legBlocked = true;
                        break;
                    }
                }
                if (legBlocked) continue;
            }

            var builder = new BlockMeshBuilder();
            var trimPc = builder.GetOrAddPiece($"/model/wf_custom/{TrimMetalMatName}.mat");
            var stonePc = builder.GetOrAddPiece("/model/wf_custom/wf_civic_stone.mat");
            var beaconPc = builder.GetOrAddPiece($"/model/wf_custom/{BeaconRedMatName}.mat");

            void AddOrientedBar(Piece pc, Vector3 a, Vector3 b, float halfThick, Color col)
            {
                var ab = b - a;
                var l = ab.Length();
                if (l < 0.25f) return;
                var fwd = ab / l;
                var upRef = MathF.Abs(fwd.Y) < 0.92f ? Vector3.UnitY : Vector3.UnitX;
                var rgt = Vector3.Normalize(Vector3.Cross(fwd, upRef)) * halfThick;
                var up = Vector3.Normalize(Vector3.Cross(rgt, fwd)) * halfThick;
                var nUp = Vector3.Normalize(up); var nRgt = Vector3.Normalize(rgt);
                AddQuadCw(pc, a - rgt + up, a + rgt + up, b + rgt + up, b - rgt + up, nUp, new(0, 0), new(1, 0), new(1, l / 4f), new(0, l / 4f), col);
                AddQuadCw(pc, a + rgt - up, a - rgt - up, b - rgt - up, b + rgt - up, -nUp, new(0, 0), new(1, 0), new(1, l / 4f), new(0, l / 4f), col);
                AddQuadCw(pc, a + rgt + up, a + rgt - up, b + rgt - up, b + rgt + up, nRgt, new(0, 0), new(1, 0), new(1, l / 4f), new(0, l / 4f), col);
                AddQuadCw(pc, a - rgt - up, a - rgt + up, b - rgt + up, b - rgt - up, -nRgt, new(0, 0), new(1, 0), new(1, l / 4f), new(0, l / 4f), col);
            }

            if (isSuspension)
            {
                var towerH = Math.Clamp(maxDist * 0.26f, 24f, 44f);
                var towerPiece = explicitStruct == "suspension" ? stonePc : trimPc;
                var towerTint = explicitStruct == "suspension" ? stoneCol : steelCol;
                float[] towerFracs = [0.22f, 0.78f];
                var towerTopsL = new Vector3[2];
                var towerTopsR = new Vector3[2];

                for (var ti = 0; ti < 2; ti++)
                {
                    var rawBase = Vector3.Lerp(pA, pB, towerFracs[ti]);
                    var baseCenter = new Vector3(rawBase.X, SampleChainDeckY(towerFracs[ti]), rawBase.Z) - mid;
                    var legL = baseCenter - perp3 * sideOff;
                    var legR = baseCenter + perp3 * sideOff;
                    // Twin monumental H-pylon legs descending 12m below deck into piers + rising towerH above!
                    AddBox(towerPiece, legL + new Vector3(0, -12f, 0), 1.35f, towerH + 12f, 1.35f, towerTint, AddQuadCw);
                    AddBox(towerPiece, legR + new Vector3(0, -12f, 0), 1.35f, towerH + 12f, 1.35f, towerTint, AddQuadCw);
                    // Upper portal cross-beams strictly at >= 9.2m and towerH - 2.5m above deck (100% clear truck headroom!)
                    var crossLowY = baseCenter.Y + MathF.Max(9.5f, towerH * 0.42f);
                    var crossTopY = baseCenter.Y + towerH - 2.2f;
                    AddOrientedBar(towerPiece, new Vector3(legL.X, crossLowY, legL.Z), new Vector3(legR.X, crossLowY, legR.Z), 1.05f, towerTint);
                    AddOrientedBar(towerPiece, new Vector3(legL.X, crossTopY, legL.Z), new Vector3(legR.X, crossTopY, legR.Z), 1.25f, towerTint);
                    // Crimson aviation beacons atop both pylon peaks
                    AddBox(beaconPc, new Vector3(legL.X, baseCenter.Y + towerH, legL.Z), 0.48f, 0.9f, 0.48f, beaconCol, AddQuadCw);
                    AddBox(beaconPc, new Vector3(legR.X, baseCenter.Y + towerH, legR.Z), 0.48f, 0.9f, 0.48f, beaconCol, AddQuadCw);
                    towerTopsL[ti] = new Vector3(legL.X, baseCenter.Y + towerH - 0.8f, legL.Z);
                    towerTopsR[ti] = new Vector3(legR.X, baseCenter.Y + towerH - 0.8f, legR.Z);
                }

                // Sweeping parabolic main suspension cables + vertical suspender hangers along BOTH sides!
                const int segs = 14;
                foreach (var side in new[] { -1f, 1f })
                {
                    var t0Top = side < 0f ? towerTopsL[0] : towerTopsR[0];
                    var t1Top = side < 0f ? towerTopsL[1] : towerTopsR[1];
                    var anchorA = (pA - mid) + perp3 * (side * sideOff) + new Vector3(0, 1.8f, 0);
                    var anchorB = (pB - mid) + perp3 * (side * sideOff) + new Vector3(0, 1.8f, 0);
                    // Back-stay cables from bridge abutments to towers
                    AddOrientedBar(trimPc, anchorA, t0Top, 0.28f, cableCol);
                    AddOrientedBar(trimPc, t1Top, anchorB, 0.28f, cableCol);

                    // Parabolic main span cable between towers + vertical hangers
                    var prev = t0Top;
                    for (var s = 1; s <= segs; s++)
                    {
                        var u = s / (float)segs;
                        var sag = 4f * u * (1f - u) * (towerH * 0.72f);
                        var cur = Vector3.Lerp(t0Top, t1Top, u) - new Vector3(0f, sag, 0f);
                        AddOrientedBar(trimPc, prev, cur, 0.30f, cableCol);
                        if (s < segs && (s % 2 == 0))
                        {
                            var deckU = towerFracs[0] + u * (towerFracs[1] - towerFracs[0]);
                            var rawDeck = Vector3.Lerp(pA, pB, deckU);
                            var deckPt = new Vector3(rawDeck.X, SampleChainDeckY(deckU), rawDeck.Z) - mid + perp3 * (side * sideOff);
                            AddOrientedBar(trimPc, deckPt + new Vector3(0, 0.6f, 0), cur, 0.11f, cableCol);
                        }
                        prev = cur;
                    }
                }
            }
            else
            {
                // Graceful twin parabolic tied-arch bridge ribs + overhead wind bracing + vertical hangers!
                var archH = Math.Clamp(maxDist * 0.24f, 12f, 22f);
                const int segs = 14;
                var ribPtsL = new Vector3[segs + 1];
                var ribPtsR = new Vector3[segs + 1];
                for (var s = 0; s <= segs; s++)
                {
                    var u = s / (float)segs;
                    var rawC = Vector3.Lerp(pA, pB, u);
                    var c = new Vector3(rawC.X, SampleChainDeckY(u), rawC.Z) - mid;
                    var rise = MathF.Sin(u * MathF.PI) * archH;
                    ribPtsL[s] = c - perp3 * sideOff + new Vector3(0, rise, 0);
                    ribPtsR[s] = c + perp3 * sideOff + new Vector3(0, rise, 0);
                    if (s > 0)
                    {
                        AddOrientedBar(trimPc, ribPtsL[s - 1], ribPtsL[s], 0.52f, steelCol);
                        AddOrientedBar(trimPc, ribPtsR[s - 1], ribPtsR[s], 0.52f, steelCol);
                    }
                    if (s >= 2 && s <= segs - 2)
                    {
                        var deckL = c - perp3 * sideOff;
                        var deckR = c + perp3 * sideOff;
                        AddOrientedBar(trimPc, deckL, ribPtsL[s], 0.14f, cableCol);
                        AddOrientedBar(trimPc, deckR, ribPtsR[s], 0.14f, cableCol);
                        if (rise >= 8.5f && (s % 2 == 0))
                        {
                            AddOrientedBar(trimPc, ribPtsL[s], ribPtsR[s], 0.32f, steelCol);
                        }
                    }
                }
            }

            var pmd = builder.Build();
            if (pmd is null) continue;
            var token = registry.RegisterModel("wfb", pmd);
            if (string.IsNullOrWhiteSpace(token)) continue;
            var md = ScsModel.Add(map, mid, new Token(token), "default", "default");
            md.Node.Rotation = Quaternion.Identity;
            md.Collision = false; // Zero vehicle collision risk!
            md.ViewDistance = 1500;
            outUniqueModels.Add(token);
            outUniqueLookVariants.Add($"{token}|default|default");
            bridgesBuilt++;
        }
        return bridgesBuilt;
    }

    /// <summary>
    /// v0.11.0 3D Overhead Motorway &amp; Arterial Gantry Portals (Zero DLCs, Collision = false, 7.2m Clear Headroom!):
    /// Places brushed-steel overhead lattice gantry portals straddling multi-lane motorways &amp; divided boulevards
    /// with crisp directional sign panels (legs strictly outside road edges via MinEdgeClearance).
    /// </summary>
    public static int BuildOverheadHighwayGantries(
        Map map,
        CustomAssetRegistry registry,
        LivingCityBuilder.RoadSpatialIndex roadIndex,
        Vector2 spawnPos2D,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants)
    {
        registry.EnsureSharedMaterialsWritten();
        var gantryCount = 0;
        var placedPts = new List<Vector2>();
        var prefabPts = map.MapItems.Values.OfType<Prefab>()
            .SelectMany(pf => pf.Nodes.Select(n => new Vector2(n.Position.X, n.Position.Z)))
            .ToList();
        var steelCol = Color.FromArgb(255, 134, 140, 146);
        var signCol = Color.FromArgb(255, 128, 128, 128);

        var candidateRoads = map.MapItems.Values.OfType<Road>().ToList();
        foreach (var rd in candidateRoads)
        {
            if (gantryCount >= 18) break;
            var rt = rd.RoadType.ToString();
            if (rt is not ("ger14" or "ger11" or "ger29" or "un33_2m" or "un22_2m" or "us_hw_3" or "us_hw_2")) continue;
            var len = Vector2.Distance(
                new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
            if (len < 36f) continue;

            var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, 0.5f);
            if (dir2.LengthSquared() < 1e-4f) continue;
            var mid2 = new Vector2(pos3.X, pos3.Z);
            if (Vector2.DistanceSquared(mid2, spawnPos2D) < 42f * 42f) continue;
            if (placedPts.Any(p => Vector2.DistanceSquared(p, mid2) < 260f * 260f)) continue;
            if (prefabPts.Any(p => Vector2.DistanceSquared(p, mid2) < 28f * 28f)) continue;

            var d = Vector2.Normalize(dir2);
            var perp = new Vector2(-d.Y, d.X);
            var rhw = ScsMapBuilder.GetRoadHalfWidthM(rt);
            var legOff = rhw + 2.0f;
            var legL2 = mid2 - perp * legOff;
            var legR2 = mid2 + perp * legOff;
            if (roadIndex.MinEdgeClearance(legL2, 35f) < 0.85f || roadIndex.MinEdgeClearance(legR2, 35f) < 0.85f)
                continue;

            var builder = new BlockMeshBuilder();
            var trimPc = builder.GetOrAddPiece($"/model/wf_custom/{TrimMetalMatName}.mat");
            var signPc = builder.GetOrAddPiece($"/model/wf_custom/{GantrySignMatName}.mat");

            // Build local-space gantry aligned to +X = perp, +Z = road direction, then rotate node by yaw!
            const float clearH = 7.4f;
            const float trussH = 1.45f;
            const float signH = 2.15f;
            var halfSpan = legOff;
            // Twin steel support columns outside carriageway shoulders
            AddBox(trimPc, new Vector3(-halfSpan, -1.5f, 0f), 0.34f, clearH + trussH + 1.5f, 0.34f, steelCol, AddQuadCw);
            AddBox(trimPc, new Vector3(halfSpan, -1.5f, 0f), 0.34f, clearH + trussH + 1.5f, 0.34f, steelCol, AddQuadCw);
            // Overhead horizontal box truss spanning across all lanes at 7.4m clear headroom
            AddBox(trimPc, new Vector3(0f, clearH, 0f), halfSpan + 0.45f, 0.34f, 0.32f, steelCol, AddQuadCw);
            AddBox(trimPc, new Vector3(0f, clearH + trussH, 0f), halfSpan + 0.45f, 0.34f, 0.32f, steelCol, AddQuadCw);

            // Double-sided overhead highway directional sign boards (both approach directions!)
            var panelHalfW = Math.Clamp(rhw * 0.72f, 3.6f, 6.8f);
            var sY0 = clearH - 0.15f;
            var sY1 = sY0 + signH;
            AddQuadCw(signPc,
                new(-panelHalfW, sY0, -0.36f), new(panelHalfW, sY0, -0.36f),
                new(panelHalfW, sY1, -0.36f), new(-panelHalfW, sY1, -0.36f),
                -Vector3.UnitZ, new(0, 1), new(1, 1), new(1, 0), new(0, 0), signCol);
            AddQuadCw(signPc,
                new(panelHalfW, sY0, 0.36f), new(-panelHalfW, sY0, 0.36f),
                new(-panelHalfW, sY1, 0.36f), new(panelHalfW, sY1, 0.36f),
                Vector3.UnitZ, new(0, 1), new(1, 1), new(1, 0), new(0, 0), signCol);

            var pmd = builder.Build();
            if (pmd is null) continue;
            var token = registry.RegisterModel("wfb", pmd);
            if (string.IsNullOrWhiteSpace(token)) continue;
            var yaw = MathF.Atan2(d.X, d.Y);
            var md = ScsModel.Add(map, pos3, new Token(token), "default", "default");
            md.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
            md.Collision = false;
            md.ViewDistance = 900;
            outUniqueModels.Add(token);
            outUniqueLookVariants.Add($"{token}|default|default");
            placedPts.Add(mid2);
            gantryCount++;
        }
        return gantryCount;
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

    /// <summary>
    /// Orients dome / onion-dome ring normals radially outward from the vertical dome axis,
    /// preserving legitimate negative-Y normal components on expanding lower onion-dome bells!
    /// </summary>
    internal static Vector3 ComputeRadialOutwardNormal(Vector3 a, Vector3 b, Vector3 c, Vector3 axisOrigin)
    {
        var n = Vector3.Cross(b - a, c - a);
        if (n.LengthSquared() < 1e-6f) return Vector3.UnitY;
        n = Vector3.Normalize(n);
        var triMid = (a + b + c) / 3f;
        var radial = new Vector3(triMid.X - axisOrigin.X, 0f, triMid.Z - axisOrigin.Z);
        if (radial.LengthSquared() > 1e-6f)
        {
            var dot = n.X * radial.X + n.Z * radial.Z;
            if (dot < 0f) n = -n;
            return n;
        }
        return n.Y < 0f ? -n : n;
    }

    internal static Piece CreateTexturedPiece(uint materialIdx, bool useTangents = false) => new()
    {
        Material = materialIdx,
        UseTextureCoordinates = true,
        TextureCoordinateWidth = 1,
        TextureCoordinateMask = 0xFFFFFFF0u,
        UseTangents = useTangents,
        UseSecondaryColor = false,
        UseBoneIndexes = false,
        UseBoneWeights = false,
    };

    private static Vertex MakeVert(Vector3 pos, Vector3 nrm, Vector2 uv, Color col, Vector4? tangent = null) =>
        new(pos, nrm)
        {
            Color = col,
            Tangent = tangent,
            TextureCoordinates = [uv],
        };

    internal static void FinalizePieceBounds(Piece pc)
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

    internal static List<(int A, int B, int C)> TriangulateSimplePolygon(List<Vector2> poly)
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

    // ==================== v0.10.0 1024x1024 PBR TEXTURE PAINTERS, NORMAL BAKER & DXT5/DXT1 ENCODERS ====================

    private static (byte[] RgbaSpec, byte[] HeightMap) PaintWallTexture1024(string pack)
    {
        const int W = 1024, H = 1024;
        var rgba = new byte[W * H * 4];
        var hmap = new byte[W * H];

        var (baseR, baseG, baseB, trimR, trimG, trimB, glassR, glassG, glassB, rows, cols) = pack switch
        {
            "asian_hdb"        => (176, 174, 166, 122, 128, 134, 44, 64, 80, 4, 6),
            "asian_shop"       => (180, 162, 138, 98, 72, 54, 42, 56, 70, 4, 5),
            "us_glass"         => (52, 74, 98, 36, 44, 54, 72, 108, 144, 5, 8),
            "us_modern_office" => (144, 142, 136, 102, 106, 112, 54, 78, 102, 5, 6),
            "us_brownstone"    => (128, 92, 74, 94, 68, 54, 38, 48, 62, 4, 4),
            "us_brick"         => (140, 74, 58, 168, 158, 142, 40, 52, 66, 4, 5),
            "eu_classic"       => (172, 158, 138, 138, 126, 108, 40, 52, 66, 4, 5),
            "alpine"           => (144, 100, 62, 88, 58, 34, 40, 50, 62, 4, 4),
            "tropical"         => (182, 164, 142, 150, 108, 78, 44, 58, 70, 4, 5),
            "home_suburb"      => (176, 172, 164, 108, 90, 76, 48, 70, 92, 4, 4),
            "civic_stone"      => (162, 156, 144, 130, 124, 112, 42, 54, 68, 4, 5),
            _                  => (134, 140, 146, 98, 104, 112, 48, 62, 76, 4, 6),
        };

        var rowH = H / rows;
        var colW = W / cols;

        for (var y = 0; y < H; y++)
        {
            var storyFromTop = y / rowH;
            var isGroundFloor = storyFromTop == rows - 1;
            var ly = y % rowH;
            var weatherStreak = (((y * 19) ^ (y >> 3)) & 7) - 3;

            for (var x = 0; x < W; x++)
            {
                var colIdx = x / colW;
                var lx = x % colW;
                var microGrain = (((x * 37 + y * 91) ^ ((x >> 2) * 17) ^ ((y >> 3) * 29)) & 15) - 7;
                var coarseWeather = (((x >> 4) * 43 + (y >> 5) * 67) & 15) - 7;

                int r = baseR + microGrain / 2 + coarseWeather / 2;
                int g = baseG + microGrain / 2 + coarseWeather / 2;
                int b = baseB + microGrain / 2 + coarseWeather / 2;
                int specA = 32; // Matte masonry default
                int hv = 148 + microGrain / 2;

                // Subtle vertical rain/water weathering under ledges
                if (ly < 18)
                {
                    var damp = (18 - ly) * (((x * 13 + (x >> 3) * 41) & 3) + 1) / 6;
                    r -= damp; g -= damp; b -= damp;
                }

                if (pack == "us_brick")
                {
                    var brickRow = y / 14;
                    var offset = (brickRow % 2) * 20;
                    var bly = y % 14;
                    var blx = (x + offset) % 40;
                    var isMortar = bly < 2 || blx < 2;
                    if (isMortar)
                    {
                        r = 166 + microGrain / 2; g = 160 + microGrain / 2; b = 150 + microGrain / 2;
                        hv = 98;
                        specA = 18;
                    }
                    else
                    {
                        var bv = ((brickRow * 17 + ((x + offset) / 40) * 31) & 31) - 15;
                        r += bv; g += bv / 2; b += bv / 3;
                        hv = (bly == 2 || blx == 2) ? 132 : 162 + (microGrain / 2);
                        specA = 28;
                    }
                    if (ly < 12) { r = trimR - 6; g = trimG - 6; b = trimB - 6; hv = 188; }
                }
                else if (pack == "us_brownstone")
                {
                    var ashY = y % 28;
                    var ashX = (x + ((y / 28) % 2) * 36) % 72;
                    if (ashY < 3 || ashX < 3) { r -= 22; g -= 18; b -= 16; hv = 104; }
                    else { hv = 158 + microGrain / 2; }
                    if (ly < 14) { r = trimR; g = trimG; b = trimB; hv = 196; }
                }
                else if (pack == "us_modern_office")
                {
                    if (ly < 18 || ly > rowH - 14) { r = trimR; g = trimG; b = trimB; hv = 184; specA = 96; }
                    if (lx < 10 || lx > colW - 10) { r = baseR + 10; g = baseG + 10; b = baseB + 10; hv = 192; specA = 88; }
                    if (y % 32 < 2 || x % 64 < 2) { r -= 12; g -= 12; b -= 10; hv = 122; }
                }
                else if (pack == "us_glass")
                {
                    specA = 148;
                    if (ly < 14 || ly > rowH - 10) { r = trimR; g = trimG; b = trimB; hv = 186; specA = 160; }
                }
                else if (pack == "alpine")
                {
                    if (isGroundFloor) { r = 174 + microGrain; g = 170 + microGrain; b = 162 + microGrain; hv = 156; }
                    else if (y % 20 < 3) { r -= 32; g -= 24; b -= 16; hv = 112; }
                    else { hv = 160; }
                }
                else if (pack is "civic_stone" or "eu_classic")
                {
                    var blkY = y % 26;
                    var blkX = (x + ((y / 26) % 2) * 32) % 64;
                    if (isGroundFloor && (blkY < 3 || blkX < 3)) { r -= 22; g -= 22; b -= 20; hv = 106; }
                    else if (ly < 12) { r = trimR; g = trimG; b = trimB; hv = 192; }
                }
                else if (pack == "industrial")
                {
                    var rib = x % 18;
                    if (rib < 6) { r -= 16; g -= 16; b -= 14; hv = 118; }
                    else { hv = 168; specA = 78; }
                    if (isGroundFloor && ly > rowH / 2) { r = 126; g = 128; b = 132; hv = 152; specA = 26; }
                }
                else if (pack is "asian_hdb" or "tropical")
                {
                    if (ly < 16 || ly > rowH - 12) { r = trimR; g = trimG; b = trimB; hv = 184; }
                    if (y % 48 < 2) { r -= 10; g -= 10; b -= 10; hv = 126; }
                }
                else if (pack == "home_suburb")
                {
                    if (y % 22 < 2) { r -= 14; g -= 14; b -= 12; hv = 120; }
                    else { hv = 158; }
                }

                // Window dimensions scaled cleanly to 1024x1024
                var winPadX = pack == "us_glass" ? 8 : (pack is "us_modern_office" or "asian_hdb" ? 18 : 34);
                var winTop = pack == "us_glass" ? 14 : (pack == "us_modern_office" ? 26 : 42);
                var winBot = isGroundFloor && pack is "home_suburb" or "asian_shop" or "eu_classic" or "us_brick" or "us_brownstone"
                    ? rowH - 10
                    : rowH - (pack == "us_glass" ? 16 : (pack == "us_modern_office" ? 26 : 42));

                // Architectural protruding stone lintel & window sill above/below every masonry window!
                if (pack is not "us_glass" && lx >= winPadX - 8 && lx < colW - winPadX + 8)
                {
                    if (ly >= winTop - 12 && ly < winTop)
                    {
                        r = trimR + 6; g = trimG + 6; b = trimB + 4; hv = 212; specA = 40;
                    }
                    else if (ly >= winBot && ly < winBot + 10)
                    {
                        r = trimR + 12; g = trimG + 12; b = trimB + 10; hv = 224; specA = 44;
                    }
                }

                var isFrontDoor = isGroundFloor && colIdx == cols / 2 && pack is "home_suburb" or "us_brick" or "us_brownstone" or "alpine" or "eu_classic";
                if (isFrontDoor && lx >= colW / 2 - 34 && lx <= colW / 2 + 34 && ly >= 46)
                {
                    if (ly <= 58 || lx <= colW / 2 - 26 || lx >= colW / 2 + 26)
                    { r = trimR; g = trimG; b = trimB; hv = 204; specA = 48; }
                    else
                    { r = 96; g = 60; b = 42; hv = 112; specA = 64; }
                    if (ly >= 76 && ly <= 122 && Math.Abs(lx - colW / 2) <= 18)
                    { r = 172; g = 192; b = 206; hv = 88; specA = 228; }
                }
                else if (lx >= winPadX && lx < colW - winPadX && ly >= winTop && ly < winBot)
                {
                    var onFrame = lx < winPadX + 8 || lx >= colW - winPadX - 8 || ly < winTop + 8 || ly >= winBot - 9;
                    var onMullion = Math.Abs(lx - colW / 2) <= 3 || Math.Abs(ly - (winTop + winBot) / 2) <= 2;
                    if (onFrame || onMullion)
                    {
                        r = trimR - 22; g = trimG - 22; b = trimB - 20;
                        hv = onFrame ? 176 : 162;
                        specA = 132;
                    }
                    else
                    {
                        // Interior room depth simulation: recessed glass, ceiling fluorescent glow, blinds, curtains & reflections!
                        hv = 64; // Deeply recessed behind facade wall for real 3D normal-map shadow lip!
                        specA = pack == "us_glass" ? 248 : 228;
                        var cellSeed = (storyFromTop * 23 + colIdx * 41 + pack.Length * 7) % 13;
                        var winH = Math.Max(1, winBot - winTop);
                        var relY = (ly - winTop) / (float)winH;
                        var relX = (lx - winPadX) / (float)Math.Max(1, colW - winPadX * 2);

                        // Top sky reflection gradient + interior room tone
                        var skyTint = (int)((1f - relY) * 34f);
                        var diagGlint = Math.Abs((relX - relY * 0.7f) - 0.15f) < 0.08f ? 18 : 0;

                        if (isGroundFloor && pack is "asian_shop" or "eu_classic" or "us_brownstone" or "us_brick" or "us_modern_office")
                        {
                            // Warm illuminated retail shopfront interior visible through plate glass!
                            r = 128 + (int)(relY * 26) + diagGlint;
                            g = 112 + (int)(relY * 20) + diagGlint;
                            b = 92 + (int)(relY * 14) + diagGlint;
                        }
                        else if (cellSeed is 2 or 6 or 10)
                        {
                            // Warm lit interior office/apartment room with ceiling glow
                            var ceilGlow = relY < 0.30f ? 28 : 0;
                            r = glassR + 68 + ceilGlow + diagGlint;
                            g = glassG + 54 + ceilGlow + diagGlint;
                            b = glassB + 18 + ceilGlow / 2 + diagGlint;
                        }
                        else if (cellSeed is 4 or 9)
                        {
                            // Half-drawn venetian blinds on top 45% of window!
                            if (relY < 0.45f)
                            {
                                var slat = ((ly % 6) < 3) ? 38 : 16;
                                r = glassR + slat + 26;
                                g = glassG + slat + 24;
                                b = glassB + slat + 18;
                                hv = 94;
                                specA = 165;
                            }
                            else
                            {
                                r = glassR + skyTint + diagGlint + weatherStreak;
                                g = glassG + skyTint + diagGlint + weatherStreak;
                                b = glassB + skyTint + 14 + diagGlint + weatherStreak;
                            }
                        }
                        else
                        {
                            // Deep reflective dark sky-tinted glass with subtle interior ceiling bar
                            var interiorFloor = relY > 0.72f ? -14 : 0;
                            r = glassR + skyTint + interiorFloor + diagGlint + weatherStreak;
                            g = glassG + skyTint + interiorFloor + diagGlint + weatherStreak;
                            b = glassB + skyTint + 16 + interiorFloor + diagGlint + weatherStreak;
                        }

                        // Interior frame drop-shadow at top & left of recessed glass
                        if (ly < winTop + 16 || lx < winPadX + 14)
                        {
                            r = (int)(r * 0.74f); g = (int)(g * 0.74f); b = (int)(b * 0.76f);
                        }
                    }
                }
                else if (pack is "eu_classic" or "asian_hdb" or "tropical" && !isGroundFloor
                    && lx >= winPadX - 8 && lx < colW - winPadX + 8 && ly >= winBot - 28 && ly < winBot + 8 && (lx % 10 < 3 || ly < winBot - 22))
                {
                    r = 62; g = 66; b = 72; hv = 216; specA = 120;
                }

                var pIdx = y * W + x;
                hmap[pIdx] = (byte)Math.Clamp(hv, 0, 255);
                var idx = pIdx * 4;
                rgba[idx] = (byte)Math.Clamp(r, 0, 255);
                rgba[idx + 1] = (byte)Math.Clamp(g, 0, 255);
                rgba[idx + 2] = (byte)Math.Clamp(b, 0, 255);
                rgba[idx + 3] = (byte)Math.Clamp(specA, 0, 255);
            }
        }
        return (rgba, hmap);
    }

    private static (byte[] RgbaSpec, byte[] HeightMap) PaintRoofTexture512(string pack)
    {
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];
        var hmap = new byte[W * H];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var grain = (((x * 53 + y * 97) ^ ((x >> 3) * 31)) & 15) - 7;
                int r, g, b, hv = 148, specA = 26;
                if (pack == "roof_terracotta")
                {
                    var tileRow = y / 16;
                    var tileCol = (x + (tileRow % 2) * 8) / 16;
                    var tv = ((tileRow * 17 + tileCol * 31) & 15) - 7;
                    var seam = (y % 16 < 2) || ((x + (tileRow % 2) * 8) % 16 < 2);
                    var curve = (int)(MathF.Sin(((x + (tileRow % 2) * 8) % 16) / 16f * MathF.PI) * 36f);
                    r = (seam ? 120 : 176) + tv + grain / 2;
                    g = (seam ? 58 : 86) + tv / 2 + grain / 2;
                    b = (seam ? 42 : 58) + grain / 2;
                    hv = seam ? 86 : 140 + curve;
                    specA = 34;
                }
                else if (pack == "roof_slate")
                {
                    var tileRow = y / 18;
                    var off = (tileRow % 2) * 12;
                    var seam = (y % 18 < 2) || ((x + off) % 24 < 2);
                    var tv = ((tileRow * 23 + (x + off) / 24 * 19) & 15) - 7;
                    r = (seam ? 46 : 70) + tv / 2 + grain / 2;
                    g = (seam ? 50 : 76) + tv / 2 + grain / 2;
                    b = (seam ? 58 : 86) + tv / 2 + grain / 2;
                    hv = seam ? 92 : 164 + (y % 18);
                    specA = 48;
                }
                else if (pack == "roof_copper")
                {
                    var rib = (x % 32) < 4;
                    r = (rib ? 58 : 78) + grain;
                    g = (rib ? 98 : 122) + grain;
                    b = (rib ? 86 : 108) + grain;
                    hv = rib ? 210 : 136;
                    specA = rib ? 140 : 88;
                }
                else
                {
                    // Gravel / tarred commercial flat roof with membrane seams & AC stain patches
                    var grid = (x % 64 < 2) || (y % 64 < 2);
                    var stain = (((x >> 5) * 29 + (y >> 5) * 53) & 15) - 7;
                    r = (grid ? 96 : 114) + grain + stain;
                    g = (grid ? 98 : 116) + grain + stain;
                    b = (grid ? 102 : 120) + grain + stain;
                    hv = grid ? 114 : 148 + grain;
                    specA = 22;
                }
                var pIdx = y * W + x;
                hmap[pIdx] = (byte)Math.Clamp(hv, 0, 255);
                var idx = pIdx * 4;
                rgba[idx] = (byte)Math.Clamp(r, 0, 255);
                rgba[idx + 1] = (byte)Math.Clamp(g, 0, 255);
                rgba[idx + 2] = (byte)Math.Clamp(b, 0, 255);
                rgba[idx + 3] = (byte)Math.Clamp(specA, 0, 255);
            }
        }
        return (rgba, hmap);
    }

    private static (byte[] RgbaSpec, byte[] HeightMap) PaintTrimMetalTexture512()
    {
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];
        var hmap = new byte[W * H];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var grain = (((x * 41 + y * 83) ^ ((x >> 2) * 19)) & 15) - 7;
                var panelSeam = (y % 64 < 2) || (x % 64 < 2);
                var r = (panelSeam ? 112 : 144) + grain / 2;
                var g = (panelSeam ? 114 : 146) + grain / 2;
                var b = (panelSeam ? 118 : 150) + grain / 2;
                var pIdx = y * W + x;
                hmap[pIdx] = (byte)(panelSeam ? 104 : 162 + grain / 2);
                var idx = pIdx * 4;
                rgba[idx] = (byte)Math.Clamp(r, 0, 255);
                rgba[idx + 1] = (byte)Math.Clamp(g, 0, 255);
                rgba[idx + 2] = (byte)Math.Clamp(b, 0, 255);
                rgba[idx + 3] = (byte)(panelSeam ? 38 : 86);
            }
        }
        return (rgba, hmap);
    }

    private static (byte[] RgbaSpec, byte[] HeightMap) PaintAwningTexture512()
    {
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];
        var hmap = new byte[W * H];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var grain = (((x * 29 + y * 59) ^ (x >> 1)) & 7) - 3;
                var stripePhase = (x / 32) % 2;
                var seam = (x % 32) < 2;
                var isWhiteStripe = stripePhase == 1;
                var shade = isWhiteStripe ? 212 : 146;
                if (seam) shade -= 26;
                var pIdx = y * W + x;
                hmap[pIdx] = (byte)(seam ? 112 : 160 + (int)(MathF.Sin((x % 32) / 32f * MathF.PI) * 18f));
                var idx = pIdx * 4;
                rgba[idx] = (byte)Math.Clamp(shade + grain, 0, 255);
                rgba[idx + 1] = (byte)Math.Clamp(shade + grain, 0, 255);
                rgba[idx + 2] = (byte)Math.Clamp(shade + grain - 4, 0, 255);
                rgba[idx + 3] = 24;
            }
        }
        return (rgba, hmap);
    }

    private static byte[] PaintNightWindowsTexture1024()
    {
        // High-res 1024x1024 additive night lightmap (eut2.lightmap.night.rfx):
        // Black = unlit wall/dark room; warm golden apartments, cool-white offices & cozy lit ground-floor shops!
        const int W = 1024, H = 1024;
        var rgba = new byte[W * H * 4];
        const int rows = 4;
        const int cols = 6;
        var rowH = H / rows;
        var colW = W / cols;

        for (var y = 0; y < H; y++)
        {
            var row = y / rowH;
            var ly = y % rowH;
            var isGround = row == rows - 1;
            for (var x = 0; x < W; x++)
            {
                var col = x / colW;
                var lx = x % colW;
                var idx = (y * W + x) * 4;

                var h = ((row * 31 + col * 67 + 13) ^ (row * 7)) % 17;
                var isLit = isGround ? (h % 3 != 0) : (h is 1 or 3 or 5 or 7 or 10 or 12 or 15);
                var padX = isGround ? 22 : 30;
                var topY = isGround ? 36 : 48;
                var botY = isGround ? rowH - 22 : rowH - 48;

                if (isLit && lx >= padX && lx < colW - padX && ly >= topY && ly < botY)
                {
                    var onMullion = Math.Abs(lx - colW / 2) <= 3 || (!isGround && Math.Abs(ly - rowH / 2) <= 3);
                    if (!onMullion)
                    {
                        var relY = (ly - topY) / (float)Math.Max(1, botY - topY);
                        var grad = 1.0f - MathF.Abs(relY - 0.42f) * 0.35f;
                        var blindShade = (h == 10 && relY < 0.35f) ? 0.35f : 1.0f;
                        var isCoolOffice = !isGround && (h is 7 or 15);
                        var rCol = isGround ? 255f : (isCoolOffice ? 196f : 252f);
                        var gCol = isGround ? 216f : (isCoolOffice ? 222f : 208f);
                        var bCol = isGround ? 142f : (isCoolOffice ? 250f : 124f);
                        rgba[idx] = (byte)Math.Clamp((int)(rCol * grad * blindShade), 0, 255);
                        rgba[idx + 1] = (byte)Math.Clamp((int)(gCol * grad * blindShade), 0, 255);
                        rgba[idx + 2] = (byte)Math.Clamp((int)(bCol * grad * blindShade), 0, 255);
                        rgba[idx + 3] = 255;
                        continue;
                    }
                }
                rgba[idx] = 0; rgba[idx + 1] = 0; rgba[idx + 2] = 0; rgba[idx + 3] = 255;
            }
        }
        return rgba;
    }

    private static byte[] PaintNeonSignTexture512()
    {
        // 4 vertical neon/LED commercial signage strips side-by-side (0..0.25, 0.25..0.5, 0.5..0.75, 0.75..1.0)
        // Vivid cyan, magenta-rose, warm gold, and emerald neon bars with stylized glowing character blocks!
        const int W = 512, H = 512;
        var rgba = new byte[W * H * 4];
        (byte R, byte G, byte B)[] palettes =
        [
            (48, 224, 255),  // Electric cyan
            (255, 76, 168),  // Tokyo magenta
            (255, 198, 56),  // Times Sq gold/amber
            (68, 244, 152),  // Orchard emerald
        ];

        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var strip = Math.Clamp(x / 128, 0, 3);
                var lx = x % 128;
                var idx = (y * W + x) * 4;
                var (pr, pg, pb) = palettes[strip];

                // Glowing border frame around each vertical neon blade
                var onBorder = lx >= 8 && lx < 120 && y >= 10 && y < H - 10
                    && (lx < 15 || lx >= 113 || y < 18 || y >= H - 18);
                // Stylized glowing glyph blocks down the center
                var cellY = y / 64;
                var cy = y % 64;
                var glyphSeed = (strip * 17 + cellY * 29 + 5) % 5;
                var inGlyph = lx >= 26 && lx < 102 && cy >= 14 && cy < 50
                    && ((glyphSeed == 0 && (cy < 24 || Math.Abs(lx - 64) < 12))
                        || (glyphSeed == 1 && (lx < 40 || lx > 88 || Math.Abs(cy - 32) < 6))
                        || (glyphSeed == 2 && (cy < 22 || cy > 42 || Math.Abs(lx - 64) < 10))
                        || (glyphSeed == 3 && ((lx - 64) * (lx - 64) + (cy - 32) * (cy - 32) < 420))
                        || (glyphSeed == 4 && (Math.Abs(cy - 32) < 7 || Math.Abs(lx - 46) < 7 || Math.Abs(lx - 82) < 7)));

                if (inGlyph)
                {
                    rgba[idx] = (byte)Math.Min(255, pr + 40);
                    rgba[idx + 1] = (byte)Math.Min(255, pg + 40);
                    rgba[idx + 2] = (byte)Math.Min(255, pb + 40);
                    rgba[idx + 3] = 255;
                }
                else if (onBorder)
                {
                    rgba[idx] = pr;
                    rgba[idx + 1] = pg;
                    rgba[idx + 2] = pb;
                    rgba[idx + 3] = 255;
                }
                else if (lx >= 15 && lx < 113 && y >= 18 && y < H - 18)
                {
                    // Soft backlight halo inside signboard
                    rgba[idx] = (byte)(pr / 5);
                    rgba[idx + 1] = (byte)(pg / 5);
                    rgba[idx + 2] = (byte)(pb / 5);
                    rgba[idx + 3] = 255;
                }
                else
                {
                    rgba[idx] = 0; rgba[idx + 1] = 0; rgba[idx + 2] = 0; rgba[idx + 3] = 255;
                }
            }
        }
        return rgba;
    }

    private static byte[] PaintBillboardLedTexture1024()
    {
        // Two wide 512x512 glowing cosmopolitan LED media screens side-by-side (0..0.5, 0.5..1.0)
        // Left: electric cyan-blue global news/metro display; Right: warm crimson-gold Times Sq / Shibuya screen!
        const int W = 1024, H = 512;
        var rgba = new byte[W * H * 4];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var panel = x < 512 ? 0 : 1;
                var lx = x % 512;
                var idx = (y * W + x) * 4;
                var inBorder = lx < 14 || lx >= 498 || y < 14 || y >= H - 14;
                if (inBorder)
                {
                    rgba[idx] = 0; rgba[idx + 1] = 0; rgba[idx + 2] = 0; rgba[idx + 3] = 255;
                    continue;
                }
                var scanline = (y % 4 == 0) ? 0.88f : 1.0f;
                int r, g, b;
                if (panel == 0)
                {
                    // Luminous cyan/teal city ticker + bold geometric white headline bars
                    var grad = (float)y / H;
                    r = (int)((18 + grad * 32) * scanline);
                    g = (int)((112 + (1f - grad) * 96) * scanline);
                    b = (int)((192 + (1f - grad) * 58) * scanline);
                    var inHeader = y >= 54 && y <= 148 && lx >= 48 && lx <= 460 && ((lx / 46) % 2 == 0 || y < 96);
                    var inSub = y >= 210 && y <= 258 && lx >= 64 && lx <= 390;
                    var inTicker = y >= 380 && y <= 448;
                    if (inHeader) { r = 246; g = 252; b = 255; }
                    else if (inSub) { r = 255; g = 204; b = 64; }
                    else if (inTicker) { r = 24; g = 236; b = 186; }
                }
                else
                {
                    // Vivid magenta-crimson / amber Tokyo & Broadway commercial LED board
                    var grad = (float)lx / 512f;
                    r = (int)((198 + grad * 52) * scanline);
                    g = (int)((38 + grad * 88) * scanline);
                    b = (int)((128 - grad * 72) * scanline);
                    var dx = lx - 140; var dy = y - 240;
                    var inBadge = dx * dx + dy * dy < 88 * 88;
                    var inBars = lx >= 260 && lx <= 472 && ((y >= 90 && y <= 156) || (y >= 198 && y <= 248) || (y >= 290 && y <= 338));
                    if (inBadge) { r = 255; g = 224; b = 76; }
                    else if (inBars) { r = 255; g = 248; b = 242; }
                }
                rgba[idx] = (byte)Math.Clamp(r, 0, 255);
                rgba[idx + 1] = (byte)Math.Clamp(g, 0, 255);
                rgba[idx + 2] = (byte)Math.Clamp(b, 0, 255);
                rgba[idx + 3] = 255;
            }
        }
        return rgba;
    }

    private static byte[] PaintGantrySignTexture1024()
    {
        // High-contrast 1024x512 highway overhead directional gantry board (emerald motorway green, white border,
        // crisp blue/amber route shields, white destination bars & twin downward lane arrows!)
        const int W = 1024, H = 512;
        var rgba = new byte[W * H * 4];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var idx = (y * W + x) * 4;
                var border = x < 20 || x >= W - 20 || y < 20 || y >= H - 20;
                var innerWhite = (x >= 20 && x < 34) || (x >= W - 34 && x < W - 20) || (y >= 20 && y < 34) || (y >= H - 34 && y < H - 20);
                var divider = Math.Abs(x - W / 2) < 8 && y >= 34 && y < H - 34;

                int r = 24, g = 104, b = 62; // Classic highway reflective green
                byte spec = 90;
                if (border) { r = 46; g = 52; b = 58; spec = 40; }
                else if (innerWhite || divider) { r = 236; g = 240; b = 236; spec = 180; }
                else
                {
                    // Route number shields (top-left blue shield, top-right amber shield)
                    if (x >= 68 && x <= 198 && y >= 58 && y <= 140) { r = 28; g = 88; b = 182; spec = 140; }
                    else if (x >= 554 && x <= 684 && y >= 58 && y <= 140) { r = 216; g = 152; b = 32; spec = 140; }
                    // Destination text bands
                    else if ((y >= 176 && y <= 220 && ((x >= 68 && x <= 440) || (x >= 554 && x <= 930)))
                          || (y >= 244 && y <= 278 && ((x >= 68 && x <= 340) || (x >= 554 && x <= 840))))
                    { r = 238; g = 242; b = 238; spec = 190; }
                    else
                    {
                        // Twin downward white lane arrows centered at x=256 and x=768
                        foreach (var cx in new[] { 256, 768 })
                        {
                            var ax = Math.Abs(x - cx);
                            var inStem = y >= 312 && y <= 406 && ax <= 18;
                            var inHead = y > 406 && y <= 462 && ax <= Math.Max(0, 56 - (y - 406));
                            if (inStem || inHead) { r = 244; g = 246; b = 242; spec = 210; }
                        }
                    }
                }
                rgba[idx] = (byte)r; rgba[idx + 1] = (byte)g; rgba[idx + 2] = (byte)b; rgba[idx + 3] = spec;
            }
        }
        return rgba;
    }

    private static byte[] PaintBeaconRedTexture64()
    {
        const int W = 64, H = 64;
        var rgba = new byte[W * H * 4];
        for (var y = 0; y < H; y++)
        {
            for (var x = 0; x < W; x++)
            {
                var dx = (x - 31.5f) / 30f;
                var dy = (y - 31.5f) / 30f;
                var d = MathF.Sqrt(dx * dx + dy * dy);
                var glow = Math.Clamp(1.15f - d * 0.7f, 0.25f, 1.0f);
                var idx = (y * W + x) * 4;
                rgba[idx] = (byte)(255 * glow);
                rgba[idx + 1] = (byte)(36 * glow);
                rgba[idx + 2] = (byte)(24 * glow);
                rgba[idx + 3] = 255;
            }
        }
        return rgba;
    }

    internal static void WriteTobj(string tobjPath, string ddsRelPath, bool linearColorSpace = false, bool clampEdge = false)
    {
        var addr = clampEdge ? TobjAddr.ClampToEdge : TobjAddr.Repeat;
        var tobj = new Tobj
        {
            Type = TobjType.Map2D,
            MagFilter = TobjFilter.Default,
            MinFilter = TobjFilter.Default,
            MipFilter = TobjMipFilter.Default,
            AddrU = addr,
            AddrV = addr,
            AddrW = TobjAddr.ClampToEdge,
            Compress = true,
            Anisotropic = true,
            ColorSpace = linearColorSpace ? TobjColorSpace.Linear : TobjColorSpace.Srgb,
            TexturePath = ddsRelPath,
            Unknown4 = 1,
            Unknown10 = 1,
        };
        tobj.Save(tobjPath);
    }

    internal static void WriteDxt1DdsAndTobjAndMat(
        string dir, string baseName, byte[] rgba, int width, int height,
        float shininess, float spec, string urlPrefix = "/model/wf_custom",
        float diffuse = 0.82f, bool clampEdge = false)
    {
        Directory.CreateDirectory(dir);
        var ddsPath = Path.Combine(dir, $"{baseName}.dds");
        var tobjPath = Path.Combine(dir, $"{baseName}.tobj");
        var matPath = Path.Combine(dir, $"{baseName}.mat");

        WriteMipmappedDxt1Dds(ddsPath, rgba, width, height);
        WriteTobj(tobjPath, $"{urlPrefix}/{baseName}.dds", linearColorSpace: false, clampEdge: clampEdge);

        var mat = string.Format(
            CultureInfo.InvariantCulture,
            "effect : \"eut2.dif.spec.rfx\" {{\n" +
            "\tadditional_ambient : 0.000000\n" +
            "\tdiffuse : {{ {3:F6} , {3:F6} , {3:F6} }}\n" +
            "\treflection : 0.000000\n" +
            "\tshininess : {0:F6}\n" +
            "\tspecular : {{ {1:F6} , {1:F6} , {1:F6} }}\n" +
            "\ttexture : \"texture_base\" {{\n" +
            "\t\tsource : \"{4}/{2}.tobj\"\n" +
            "\t\tsampler : default\n" +
            "\t}}\n" +
            "}}\n",
            shininess, spec, baseName, diffuse, urlPrefix);
        File.WriteAllText(matPath, mat, new UTF8Encoding(false));
    }

    internal static void WriteDxt5DdsAndTobjAndMat(
        string dir,
        string baseName,
        byte[] rgbaSpec, int w, int h,
        float shininess,
        float spec,
        string urlPrefix = "/model/wf_custom",
        float diffuse = 0.82f,
        bool clampEdge = false)
    {
        Directory.CreateDirectory(dir);
        WriteMipmappedDxt5Dds(Path.Combine(dir, $"{baseName}.dds"), rgbaSpec, w, h);
        WriteTobj(Path.Combine(dir, $"{baseName}.tobj"), $"{urlPrefix}/{baseName}.dds", linearColorSpace: false, clampEdge: clampEdge);

        // Verified native ETS2 1.62 shader: DXT5 RGB Albedo + Alpha Specular Mask (matte brick vs glossy glass!)
        var mat = string.Format(
            CultureInfo.InvariantCulture,
            "effect : \"eut2.dif.spec.rfx\" {{\n" +
            "\tadditional_ambient : 0.000000\n" +
            "\tdiffuse : {{ {3:F6} , {3:F6} , {3:F6} }}\n" +
            "\treflection : 0.000000\n" +
            "\tshininess : {0:F6}\n" +
            "\tspecular : {{ {1:F6} , {1:F6} , {1:F6} }}\n" +
            "\ttexture : \"texture_base\" {{\n" +
            "\t\tsource : \"{4}/{2}.tobj\"\n" +
            "\t\tsampler : default\n" +
            "\t}}\n" +
            "}}\n",
            shininess, spec, baseName, diffuse, urlPrefix);
        File.WriteAllText(Path.Combine(dir, $"{baseName}.mat"), mat, new UTF8Encoding(false));
    }

    private static void WriteReflectiveDxt5DdsAndTobjAndMat(
        string dir,
        string baseName,
        byte[] rgbaSpec, int w, int h,
        float envFactor,
        float shininess,
        float spec)
    {
        WriteMipmappedDxt5Dds(Path.Combine(dir, $"{baseName}.dds"), rgbaSpec, w, h);
        WriteTobj(Path.Combine(dir, $"{baseName}.tobj"), $"/model/wf_custom/{baseName}.dds", linearColorSpace: false);

        // Verified native ETS2 1.62 shader from base.scs cross_tower.pmd: Fresnel sky reflections + DXT5 specular alpha!
        var mat = string.Format(
            CultureInfo.InvariantCulture,
            "effect : \"eut2.dif.spec.add.env.rfx\" {{\n" +
            "\tadditional_ambient : 0.000000\n" +
            "\tdiffuse : {{ 0.840000 , 0.840000 , 0.840000 }}\n" +
            "\tenv_factor : {{ {0:F6} , {0:F6} , {0:F6} }}\n" +
            "\tfresnel : {{ 0.200000 , 0.900000 }}\n" +
            "\treflection : 0.000000\n" +
            "\tshininess : {1:F6}\n" +
            "\tspecular : {{ {2:F6} , {2:F6} , {2:F6} }}\n" +
            "\ttexture : \"texture_base\" {{\n" +
            "\t\tsource : \"/model/wf_custom/{3}.tobj\"\n" +
            "\t\tsampler : default\n" +
            "\t}}\n" +
            "\ttexture : \"texture_reflection\" {{\n" +
            "\t\tsource : \"/material/environment/building_reflection/building_ref.tobj\"\n" +
            "\t\tu_address : clamp\n" +
            "\t\tv_address : clamp\n" +
            "\t\tw_address : clamp\n" +
            "\t\taniso : disabled\n" +
            "\t}}\n" +
            "}}\n",
            envFactor, shininess, spec, baseName);
        File.WriteAllText(Path.Combine(dir, $"{baseName}.mat"), mat, new UTF8Encoding(false));
    }

    internal static void WriteNightLightmapDdsAndTobjAndMat(
        string dir, string baseName, byte[] rgba, int width, int height,
        float luminanceOutput = 42f, string urlPrefix = "/model/wf_custom", bool clampEdge = false)
    {
        Directory.CreateDirectory(dir);
        var ddsPath = Path.Combine(dir, $"{baseName}.dds");
        var tobjPath = Path.Combine(dir, $"{baseName}.tobj");
        var matPath = Path.Combine(dir, $"{baseName}.mat");

        WriteMipmappedDxt1Dds(ddsPath, rgba, width, height);
        WriteTobj(tobjPath, $"{urlPrefix}/{baseName}.dds", linearColorSpace: false, clampEdge: clampEdge);

        var mat = string.Format(
            CultureInfo.InvariantCulture,
            "effect : \"eut2.lightmap.night.rfx\" {{\n" +
            "\tdepth_bias : 0.000000\n" +
            "\tdiffuse : {{ 1.000000 , 1.000000 , 1.000000 }}\n" +
            "\tenv_factor : {{ 0.000000 , 0.000000 , 0.000000 }}\n" +
            "\tluminance_night : 0.000000\n" +
            "\tluminance_output : {0:F6}\n" +
            "\tspecular : {{ 0.000000 , 0.000000 , 0.000000 }}\n" +
            "\ttexture : \"texture_base\" {{\n" +
            "\t\tsource : \"{2}/{1}.tobj\"\n" +
            "\t\tsampler : default\n" +
            "\t}}\n" +
            "}}\n",
            luminanceOutput, baseName, urlPrefix);
        File.WriteAllText(matPath, mat, new UTF8Encoding(false));
    }

    internal static void WriteDecalOverDdsAndTobjAndMat(string dir, string baseName, byte[] rgba, int width, int height, int queueBias, float shininess = 12f, float spec = 0.04f, float diffuse = 0.80f)
    {
        var ddsPath = Path.Combine(dir, $"{baseName}.dds");
        var tobjPath = Path.Combine(dir, $"{baseName}.tobj");
        var matPath = Path.Combine(dir, $"{baseName}.mat");

        WriteMipmappedDxt1Dds(ddsPath, rgba, width, height);
        WriteTobj(tobjPath, $"/model/wf_custom/{baseName}.dds");

        var mat = string.Format(
            CultureInfo.InvariantCulture,
            "effect : \"eut2.dif.decal.over.rfx\" {{\n" +
            "\tadditional_ambient : 0.000000\n" +
            "\tdiffuse : {{ {0:F6} , {0:F6} , {0:F6} }}\n" +
            "\treflection : 0.000000\n" +
            "\tshininess : {1:F6}\n" +
            "\tspecular : {{ {2:F6} , {2:F6} , {2:F6} }}\n" +
            "\tqueue_bias : {3}\n" +
            "\ttexture : \"texture_base\" {{\n" +
            "\t\tsource : \"/model/wf_custom/{4}.tobj\"\n" +
            "\t\tsampler : default\n" +
            "\t}}\n" +
            "}}\n",
            diffuse, shininess, spec, queueBias, baseName);
        File.WriteAllText(matPath, mat, new UTF8Encoding(false));
    }

    private static List<(int W, int H, byte[] Rgba)> BuildMipChain(byte[] topRgba, int w, int h)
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
                    int sr = 0, sg = 0, sb = 0, sa = 0, cnt = 0;
                    for (var dy = 0; dy < 2; dy++)
                    {
                        var sy = Math.Min(curH - 1, y * 2 + dy);
                        for (var dx = 0; dx < 2; dx++)
                        {
                            var sx = Math.Min(curW - 1, x * 2 + dx);
                            var si = (sy * curW + sx) * 4;
                            sr += cur[si]; sg += cur[si + 1]; sb += cur[si + 2]; sa += cur[si + 3]; cnt++;
                        }
                    }
                    var di = (y * nw + x) * 4;
                    next[di] = (byte)(sr / cnt);
                    next[di + 1] = (byte)(sg / cnt);
                    next[di + 2] = (byte)(sb / cnt);
                    next[di + 3] = (byte)(sa / cnt);
                }
            }
            mips.Add((nw, nh, next));
            curW = nw; curH = nh; cur = next;
        }
        return mips;
    }

    internal static void WriteMipmappedDxt1Dds(string path, byte[] topRgba, int w, int h)
    {
        var mips = BuildMipChain(topRgba, w, h);
        using var fs = File.Create(path);
        using var bw = new BinaryWriter(fs);

        WriteDdsHeader(bw, w, h, mips.Count, "DXT1", 8);
        foreach (var (mw, mh, mrgba) in mips)
            EncodeDxt1Level(bw, mrgba, mw, mh);
    }

    internal static void WriteMipmappedDxt5Dds(string path, byte[] topRgba, int w, int h)
    {
        var mips = BuildMipChain(topRgba, w, h);
        using var fs = File.Create(path);
        using var bw = new BinaryWriter(fs);

        WriteDdsHeader(bw, w, h, mips.Count, "DXT5", 16);
        foreach (var (mw, mh, mrgba) in mips)
            EncodeDxt5Level(bw, mrgba, mw, mh);
    }

    private static void WriteDdsHeader(BinaryWriter bw, int w, int h, int mipCount, string fourCc, int bytesPerBlock)
    {
        bw.Write(Encoding.ASCII.GetBytes("DDS "));
        bw.Write(124u);
        bw.Write(0x000A1007u);
        bw.Write((uint)h);
        bw.Write((uint)w);
        bw.Write((uint)(Math.Max(1, (w + 3) / 4) * Math.Max(1, (h + 3) / 4) * bytesPerBlock));
        bw.Write(0u);
        bw.Write((uint)mipCount);
        for (var i = 0; i < 11; i++) bw.Write(0u);
        bw.Write(32u);
        bw.Write(0x4u);
        bw.Write(Encoding.ASCII.GetBytes(fourCc));
        bw.Write(0u); bw.Write(0u); bw.Write(0u); bw.Write(0u); bw.Write(0u);
        bw.Write(0x00401008u);
        bw.Write(0u); bw.Write(0u); bw.Write(0u); bw.Write(0u);
    }

    private static void EncodeDxt5Level(BinaryWriter bw, byte[] rgba, int w, int h)
    {
        var blocksX = Math.Max(1, (w + 3) / 4);
        var blocksY = Math.Max(1, (h + 3) / 4);
        Span<int> br = stackalloc int[16];
        Span<int> bg = stackalloc int[16];
        Span<int> bb = stackalloc int[16];
        Span<int> ba = stackalloc int[16];
        Span<int> aPal = stackalloc int[8];

        for (var by = 0; by < blocksY; by++)
        {
            for (var bx = 0; bx < blocksX; bx++)
            {
                int minR = 255, minG = 255, minB = 255, minA = 255;
                int maxR = 0, maxG = 0, maxB = 0, maxA = 0;
                for (var py = 0; py < 4; py++)
                {
                    var sy = Math.Min(h - 1, by * 4 + py);
                    for (var px = 0; px < 4; px++)
                    {
                        var sx = Math.Min(w - 1, bx * 4 + px);
                        var si = (sy * w + sx) * 4;
                        var r = rgba[si]; var g = rgba[si + 1]; var b = rgba[si + 2]; var a = rgba[si + 3];
                        var k = py * 4 + px;
                        br[k] = r; bg[k] = g; bb[k] = b; ba[k] = a;
                        if (r < minR) minR = r; if (g < minG) minG = g; if (b < minB) minB = b; if (a < minA) minA = a;
                        if (r > maxR) maxR = r; if (g > maxG) maxG = g; if (b > maxB) maxB = b; if (a > maxA) maxA = a;
                    }
                }

                // 8-byte BC3 interpolated alpha block (a0 > a1 => 8-level ramp)
                var a0 = (byte)maxA;
                var a1 = (byte)minA;
                bw.Write(a0);
                bw.Write(a1);
                ulong aBits = 0UL;
                if (a0 != a1)
                {
                    aPal[0] = a0;
                    aPal[1] = a1;
                    for (var j = 1; j <= 6; j++)
                        aPal[j + 1] = ((7 - j) * a0 + j * a1) / 7;
                    for (var k = 0; k < 16; k++)
                    {
                        var av = ba[k];
                        uint best = 0;
                        var bestD = Math.Abs(av - aPal[0]);
                        for (uint p = 1; p < 8; p++)
                        {
                            var d = Math.Abs(av - aPal[(int)p]);
                            if (d < bestD) { bestD = d; best = p; }
                        }
                        aBits |= (ulong)best << (k * 3);
                    }
                }
                for (var bIdx = 0; bIdx < 6; bIdx++)
                    bw.Write((byte)((aBits >> (bIdx * 8)) & 0xFF));

                // 8-byte RGB565 block
                WriteDxtRgbBlock(bw, br, bg, bb, minR, minG, minB, maxR, maxG, maxB);
            }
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

                WriteDxtRgbBlock(bw, br, bg, bb, minR, minG, minB, maxR, maxG, maxB);
            }
        }
    }

    private static void WriteDxtRgbBlock(
        BinaryWriter bw,
        Span<int> br, Span<int> bg, Span<int> bb,
        int minR, int minG, int minB,
        int maxR, int maxG, int maxB)
    {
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
            bw.Write(c0);
            bw.Write(c1);
            bw.Write(0u);
            return;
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

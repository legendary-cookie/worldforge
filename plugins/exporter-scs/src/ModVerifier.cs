using System.Globalization;
using System.IO.Compression;
using System.Numerics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;
using TruckLib.ScsMap;

namespace WorldForge.ExporterScs;

public sealed record ValidationLevelResult(
    [property: JsonPropertyName("id")] string Id,
    [property: JsonPropertyName("label")] string Label,
    [property: JsonPropertyName("status")] string Status, // "passed" | "failed" | "unverified"
    [property: JsonPropertyName("detail")] string Detail);

public sealed record ValidationReport(
    [property: JsonPropertyName("certification_status")] string CertificationStatus, // "failed" | "unverified_runtime" | "preview_loaded" | "editor_validated" | "playable_certified"
    [property: JsonPropertyName("playable_certified")] bool PlayableCertified,
    [property: JsonPropertyName("levels")] List<ValidationLevelResult> Levels,
    [property: JsonPropertyName("errors")] List<string> Errors,
    [property: JsonPropertyName("warnings")] List<string> Warnings,
    [property: JsonPropertyName("metrics")] Dictionary<string, object> Metrics);

public sealed record VerifyResult(
    bool Valid,
    string Message,
    List<string> Entries,
    ValidationReport? Validation = null);

public sealed record EditorSessionEvidence(
    [property: JsonPropertyName("status")] string Status, // "passed" | "failed"
    [property: JsonPropertyName("detail")] string Detail,
    [property: JsonPropertyName("mod_error_count")] int ModErrorCount,
    [property: JsonPropertyName("raw_error_count")] int RawErrorCount,
    [property: JsonPropertyName("notice_count")] int NoticeCount,
    [property: JsonPropertyName("errors")] List<string> Errors,
    [property: JsonPropertyName("warnings")] List<string> Warnings);

public sealed record RuntimeSessionEvidence(
    [property: JsonPropertyName("status")] string Status, // "passed" | "failed"
    [property: JsonPropertyName("detail")] string Detail,
    [property: JsonPropertyName("spawn_status")] string SpawnStatus, // "passed" | "failed" | "unverified"
    [property: JsonPropertyName("spawn_detail")] string SpawnDetail,
    [property: JsonPropertyName("actor_spawn")] double[]? ActorSpawn,
    [property: JsonPropertyName("drive_status")] string DriveStatus,
    [property: JsonPropertyName("drive_detail")] string DriveDetail,
    [property: JsonPropertyName("save_status")] string SaveStatus,
    [property: JsonPropertyName("save_detail")] string SaveDetail,
    [property: JsonPropertyName("first_job_generated")] bool FirstJobGenerated,
    [property: JsonPropertyName("user_save_reloaded")] bool UserSaveReloaded,
    [property: JsonPropertyName("mod_error_count")] int ModErrorCount,
    [property: JsonPropertyName("raw_error_count")] int RawErrorCount,
    [property: JsonPropertyName("notice_count")] int NoticeCount,
    [property: JsonPropertyName("errors")] List<string> Errors,
    [property: JsonPropertyName("warnings")] List<string> Warnings);

public sealed class SessionEvidenceStore
{
    [JsonPropertyName("archive_sha256")]
    public string ArchiveSha256 { get; set; } = "";

    [JsonPropertyName("package_version")]
    public string PackageVersion { get; set; } = "";

    [JsonPropertyName("editor")]
    public EditorSessionEvidence? Editor { get; set; }

    [JsonPropertyName("preview")]
    public RuntimeSessionEvidence? Preview { get; set; }

    [JsonPropertyName("career")]
    public RuntimeSessionEvidence? Career { get; set; }
}

public static class ModVerifier
{
    private static readonly Regex FerryConnUnitRegex = new(
        @"ferry_connection\s*:\s*([a-zA-Z0-9_.]+)",
        RegexOptions.Compiled);
    private static readonly Regex CompanyCityRegex = new(
        @"city\s*:\s*([a-zA-Z0-9_]+)",
        RegexOptions.Compiled);
    private static readonly Regex CompanyPrefabRegex = new(
        @"prefab\s*:\s*([a-zA-Z0-9_]+)",
        RegexOptions.Compiled);
    private static readonly Regex ManifestPackageVersionRegex = new(
        @"package_version\s*:\s*""([^""]+)""",
        RegexOptions.Compiled);
    private static readonly Regex ActorTeleportRegex = new(
        @"\[actor\]\s+(?:Teleported\s+from\s+\[[^\]]+\]\s+to|Initialized\s+at)\s+\[(-?\d+(?:\.\d+)?);(-?\d+(?:\.\d+)?);(-?\d+(?:\.\d+)?)\]",
        RegexOptions.Compiled);

    private static readonly UTF8Encoding Utf8NoBom = new(encoderShouldEmitUTF8Identifier: false);

    public static VerifyResult Verify(string outDir, string modName, string gameTarget = "ets2") =>
        VerifyInternal(outDir, modName, gameTarget, persistToMeta: true);

    private static VerifyResult VerifyInternal(
        string outDir,
        string modName,
        string gameTarget,
        bool persistToMeta)
    {
        var target = GameProbe.NormalizeGameTarget(gameTarget);
        var scsPath = Path.Combine(outDir, $"{modName}_{target}.scs");
        var metaPath = Path.Combine(outDir, $"{modName}_{target}.scs.meta.json");
        var errors = new List<string>();
        var warnings = new List<string>();
        var metrics = new Dictionary<string, object>();

        if (!File.Exists(scsPath))
        {
            var missingMsg = $"Missing {target.ToUpperInvariant()} archive: {scsPath}";
            errors.Add(missingMsg);
            return new VerifyResult(false, missingMsg, [], BuildStaticReport(false, false, missingMsg, "Archive missing", errors, warnings, metrics));
        }

        // Level 1: Archive Integrity (receipt, SHA-256, manifest package_version, ZIP structure, zero BOM, required files)
        var l1Errors = new List<string>();
        var bomFiles = new List<string>();
        List<string> entries = [];

        string actualSha;
        using (var fs = File.OpenRead(scsPath))
        {
            actualSha = Convert.ToHexString(SHA256.HashData(fs)).ToLowerInvariant();
        }
        metrics["archive_sha256"] = actualSha;

        var archivePkgVersion = ReadArchiveManifestPackageVersion(scsPath);
        if (!string.IsNullOrWhiteSpace(archivePkgVersion))
        {
            metrics["package_version"] = archivePkgVersion;
        }

        var shaVerified = false;
        if (File.Exists(metaPath))
        {
            try
            {
                using var doc = JsonDocument.Parse(File.ReadAllText(metaPath));
                var metaGame = doc.RootElement.TryGetProperty("game_target", out var gProp) ? gProp.GetString() : null;
                var metaSha = doc.RootElement.TryGetProperty("sha256", out var sProp) ? sProp.GetString() : null;
                var metaPkgVer = doc.RootElement.TryGetProperty("package_version", out var vProp) ? vProp.GetString() : null;
                if (!string.Equals(metaGame, target, StringComparison.OrdinalIgnoreCase))
                {
                    l1Errors.Add($"Archive metadata targets '{metaGame}', expected '{target}'");
                }
                if (string.IsNullOrWhiteSpace(metaSha) || metaSha.Length != 64 || !metaSha.All(Uri.IsHexDigit))
                {
                    l1Errors.Add("Archive metadata receipt is missing a valid 64-hex SHA-256 checksum");
                }
                else if (!string.Equals(actualSha, metaSha, StringComparison.OrdinalIgnoreCase))
                {
                    l1Errors.Add("Archive SHA-256 checksum mismatch against metadata receipt");
                }
                else
                {
                    shaVerified = true;
                    string[] livingCityKeys =
                    [
                        "landmark_model_count", "corner_building_count", "park_area_count",
                        "playground_prop_count", "pitch_prop_count", "walkway_segment_count",
                        "footbridge_count", "walkway_tunnel_count", "driveway_segment_count",
                        "parking_lot_count", "plaza_area_count", "crosswalk_sign_count",
                        "street_furniture_count", "tunnel_portal_count", "dirt_road_count",
                        "procedural_building_count", "procedural_block_count", "ground_block_count",
                        "sidewalk_apron_count", "walk_path_segments_draped", "zebra_crosswalk_count",
                        "stepped_part_count", "boulevard_tree_count", "parked_car_count",
                        "neon_sign_count", "awning_count", "road_marking_count",
                        "seawall_segment_count", "iconic_bridge_count", "highway_gantry_count",
                        "named_gantry_count", "storefront_fascia_count",
                        "aerial_ground_tiles", "aerial_ground_quads",
                        "turn_lane_arrow_count", "tram_track_segments",
                        "urban_block_tile_count", "bus_bay_count",
                        "dynamic_street_sign_count", "living_mover_count"
                    ];
                    foreach (var k in livingCityKeys)
                    {
                        if (doc.RootElement.TryGetProperty(k, out var kv) && kv.ValueKind == JsonValueKind.Number && kv.TryGetInt32(out var iv))
                        {
                            metrics[k] = iv;
                        }
                    }
                }
                if (!string.IsNullOrWhiteSpace(metaPkgVer) && !string.IsNullOrWhiteSpace(archivePkgVersion)
                    && !string.Equals(metaPkgVer, archivePkgVersion, StringComparison.OrdinalIgnoreCase))
                {
                    l1Errors.Add($"Archive manifest package_version '{archivePkgVersion}' does not match receipt '{metaPkgVer}'");
                }
            }
            catch (Exception ex)
            {
                l1Errors.Add($"Unreadable metadata receipt: {ex.Message}");
            }
        }
        else
        {
            warnings.Add("No .scs.meta.json checksum receipt present; SHA-256 could not be cross-checked");
        }

        var tmpExtract = Path.Combine(Path.GetTempPath(), $"wf_verify_{Guid.NewGuid():N}");
        var l2Errors = new List<string>();

        try
        {
            try
            {
                using var archive = ZipFile.OpenRead(scsPath);
                entries = archive.Entries.Select(e => e.FullName.Replace('\\', '/')).ToList();
                var hasManifest = entries.Contains("manifest.sii");
                var hasAttr = entries.Contains("ATTRIBUTION.txt");
                var hasMapData = entries.Contains("def/map_data.sii");
                var hasCity = entries.Any(e => e.StartsWith("def/city/", StringComparison.OrdinalIgnoreCase) && e.EndsWith(".sui", StringComparison.OrdinalIgnoreCase));
                var hasMbd = entries.Contains($"map/{modName}.mbd");
                var hasBase = entries.Any(e => e.StartsWith($"map/{modName}/", StringComparison.OrdinalIgnoreCase) && e.EndsWith(".base", StringComparison.OrdinalIgnoreCase));

                if (!hasManifest || !hasAttr || !hasMapData || !hasCity || !hasMbd || !hasBase)
                {
                    l1Errors.Add("Archive missing required manifest.sii, ATTRIBUTION.txt, def/map_data.sii, def/city/*.sui, .mbd, or .base sector");
                }

                foreach (var entry in archive.Entries)
                {
                    if (!entry.FullName.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                        && !entry.FullName.EndsWith(".sui", StringComparison.OrdinalIgnoreCase))
                        continue;
                    using var stream = entry.Open();
                    var header = new byte[3];
                    var read = stream.Read(header, 0, 3);
                    if (read == 3 && header[0] == 0xEF && header[1] == 0xBB && header[2] == 0xBF)
                    {
                        bomFiles.Add(entry.FullName.Replace('\\', '/'));
                    }
                }
                if (bomFiles.Count > 0)
                {
                    l1Errors.Add($"UTF-8 BOM detected in SII/SUI files: {string.Join(", ", bomFiles.Take(5))}");
                }

                metrics["archive_entry_count"] = entries.Count;

                if (l1Errors.Count == 0)
                {
                    const int maxArchiveEntries = 20_000;
                    const long maxExpandedBytes = 1_500_000_000L; // 1.5 GB zip-bomb ceiling
                    if (archive.Entries.Count > maxArchiveEntries)
                    {
                        l1Errors.Add($"Archive entry count {archive.Entries.Count} exceeds safety ceiling ({maxArchiveEntries})");
                    }
                    else
                    {
                        Directory.CreateDirectory(tmpExtract);
                        var extractRootFull = Path.GetFullPath(tmpExtract);
                        if (!extractRootFull.EndsWith(Path.DirectorySeparatorChar))
                            extractRootFull += Path.DirectorySeparatorChar;
                        long expandedTotal = 0;
                        var copyBuf = new byte[65536];
                        foreach (var entry in archive.Entries)
                        {
                            var rel = entry.FullName.Replace('\\', '/').TrimStart('/');
                            if (string.IsNullOrEmpty(rel) || rel.EndsWith('/')) continue;
                            var destPath = Path.GetFullPath(Path.Combine(extractRootFull, rel));
                            if (!destPath.StartsWith(extractRootFull, StringComparison.OrdinalIgnoreCase))
                            {
                                l1Errors.Add($"Archive entry '{entry.FullName}' attempts path traversal outside extraction root");
                                break;
                            }
                            Directory.CreateDirectory(Path.GetDirectoryName(destPath)!);
                            using var src = entry.Open();
                            using var dst = File.Create(destPath);
                            int n;
                            while ((n = src.Read(copyBuf, 0, copyBuf.Length)) > 0)
                            {
                                expandedTotal += n;
                                if (expandedTotal > maxExpandedBytes)
                                {
                                    l1Errors.Add($"Archive decompressed size exceeds {maxExpandedBytes / (1024 * 1024)} MB safety limit");
                                    break;
                                }
                                dst.Write(copyBuf, 0, n);
                            }
                            if (l1Errors.Count > 0) break;
                        }
                    }
                }
            }
            catch (Exception ex)
            {
                l1Errors.Add($"Corrupt or unreadable ZIP archive: {ex.Message}");
            }

            // Level 2: Serialized Road Connectivity, Corner Terrain Cols, Spawn Grounding, Economy & Ferry Validation
            if (l1Errors.Count == 0)
            {
                try
                {
                    ValidateSerializedMapAndDefs(tmpExtract, modName, l2Errors, warnings, metrics, target);
                }
                catch (Exception ex)
                {
                    l2Errors.Add($"Serialized map validation threw exception: {ex.Message}");
                }
            }
        }
        finally
        {
            if (Directory.Exists(tmpExtract))
            {
                try { Directory.Delete(tmpExtract, recursive: true); } catch { }
            }
        }

        errors.AddRange(l1Errors);
        errors.AddRange(l2Errors);

        var l1Passed = l1Errors.Count == 0;
        var l2Passed = l1Passed && l2Errors.Count == 0;
        var l1Detail = l1Passed
            ? (shaVerified
                ? $"SHA-256, ZIP, zero-BOM SII/SUI, and required layout verified ({entries.Count} entries)"
                : $"ZIP, zero-BOM SII/SUI, and required layout verified ({entries.Count} entries; no .meta.json SHA-256 receipt)")
            : string.Join("; ", l1Errors);
        var l2Detail = !l1Passed
            ? "Blocked by Level 1 archive integrity failure"
            : l2Passed
                ? BuildLevel2PassSummary(metrics)
                : string.Join("; ", l2Errors);

        var report = BuildStaticReport(l1Passed, l2Passed, l1Detail, l2Detail, errors, warnings, metrics);

        if (persistToMeta && File.Exists(metaPath))
        {
            using var metaLock = AcquireMetaLock(metaPath);
            var persistErr = PersistValidationToMeta(metaPath, report, sessionStore: null, preserveMatchingEvidence: true, actualSha, archivePkgVersion ?? "");
            if (persistErr is not null)
            {
                warnings.Add(persistErr);
                report = BuildStaticReport(l1Passed, l2Passed, l1Detail, l2Detail, errors, warnings, metrics);
            }
        }

        var ok = l1Passed && l2Passed;
        var summaryMsg = ok
            ? $"Static checks passed (Levels 1-2 of 7; runtime ETS2/editor checks unverified): {modName}_{target}.scs ({entries.Count} entries)"
            : $"Validation failed: {string.Join("; ", errors.Take(3))}";

        return new VerifyResult(ok, summaryMsg, entries, report);
    }

    private static string? ReadArchiveManifestPackageVersion(string scsPath)
    {
        try
        {
            using var archive = ZipFile.OpenRead(scsPath);
            var entry = archive.GetEntry("manifest.sii");
            if (entry is null) return null;
            using var sr = new StreamReader(entry.Open(), Encoding.UTF8);
            var text = sr.ReadToEnd();
            var m = ManifestPackageVersionRegex.Match(text);
            return m.Success ? m.Groups[1].Value.Trim() : null;
        }
        catch
        {
            return null;
        }
    }

    private static void ValidateSerializedMapAndDefs(
        string extractedDir,
        string modName,
        List<string> errors,
        List<string> warnings,
        Dictionary<string, object> metrics,
        string target = "ets2")
    {
        var archivedMbd = Path.Combine(extractedDir, "map", $"{modName}.mbd");
        var reopened = Map.Open(archivedMbd);
        if (reopened.Sectors.Count == 0)
        {
            errors.Add("Round-trip Map.Open on packaged .scs found 0 sectors");
            return;
        }

        metrics["sector_count"] = reopened.Sectors.Count;

        // 1. Collect defined city tokens from def/city/*.sui
        var cityDir = Path.Combine(extractedDir, "def", "city");
        var definedCities = Directory.Exists(cityDir)
            ? Directory.GetFiles(cityDir, "*.sui")
                .Select(f => Path.GetFileNameWithoutExtension(f))
                .ToHashSet(StringComparer.OrdinalIgnoreCase)
            : new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        var cityAreas = reopened.MapItems.Values.OfType<CityArea>()
            .Select(c => c.Name.ToString())
            .Where(s => !string.IsNullOrWhiteSpace(s))
            .ToHashSet(StringComparer.OrdinalIgnoreCase);

        // 2. Validate ALL Roads: non-empty laned road looks (reject lane-less un11_sw!), material, and PMD look/variant
        var roads = reopened.MapItems.Values.OfType<Road>().ToList();
        var invalidLaneRoads = roads.Count(r =>
            string.IsNullOrWhiteSpace(r.RoadType.ToString())
            || string.Equals(r.RoadType.ToString(), "un11_sw", StringComparison.OrdinalIgnoreCase));
        var unstyledRoads = roads.Count(r =>
            string.IsNullOrWhiteSpace(r.Material.ToString())
            || string.IsNullOrWhiteSpace(r.Right.Look.ToString())
            || string.IsNullOrWhiteSpace(r.Right.Variant.ToString()));
        var tooSmallRoads = roads.Count(r =>
        {
            var len2d = Vector2.Distance(
                new Vector2(r.Node.Position.X, r.Node.Position.Z),
                new Vector2(r.ForwardNode.Position.X, r.ForwardNode.Position.Z));
            return len2d < 2.8f || (r.Resolution == RoadResolution.Normal && len2d < 4.5f);
        });
        var tooLongRoads = roads.Count(r =>
        {
            var dist = Vector3.Distance(r.Node.Position, r.ForwardNode.Position);
            return !float.IsFinite(r.Length) || r.Length > 999f || dist > 999f;
        });
        var unsafeRoadTerrainSizeCount = roads.Count(r =>
            (r.Left.Terrain.Size > 0f && r.Left.Terrain.Size < 10f)
            || (r.Right.Terrain.Size > 0f && r.Right.Terrain.Size < 10f));
        metrics["serialized_road_count"] = roads.Count;
        metrics["too_small_road_count"] = tooSmallRoads;
        metrics["too_long_road_count"] = tooLongRoads;
        metrics["unsafe_road_terrain_size_count"] = unsafeRoadTerrainSizeCount;
        if (unsafeRoadTerrainSizeCount > 0)
        {
            errors.Add($"{unsafeRoadTerrainSizeCount} serialized road segment(s) have non-zero Terrain.Size < 10m (triggers Prism3D array_t<vec4> bounds crash)");
        }
        if (invalidLaneRoads > 0)
        {
            errors.Add($"{invalidLaneRoads} serialized road segment(s) use lane-less or empty road look (e.g. un11_sw)");
        }
        if (unstyledRoads > 0)
        {
            errors.Add($"{unstyledRoads} serialized road segment(s) are missing Material, Look, or Variant");
        }
        if (tooSmallRoads > 0)
        {
            errors.Add($"{tooSmallRoads} serialized road segment(s) are below ETS2 minimum horizontal length (triggers 'Road item is too small!')");
        }
        if (tooLongRoads > 0)
        {
            errors.Add($"{tooLongRoads} serialized road segment(s) exceed ETS2 1000m length limit (triggers 'Road item length exceeded 1000.0m!')");
        }

        // 2a. Road hierarchy, lane-count compatibility, sidewalk/railing/lamp/sign/border richness telemetry
        var roadTypesUsed = roads
            .Select(r => r.RoadType.ToString())
            .Where(s => !string.IsNullOrWhiteSpace(s))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .OrderBy(s => s, StringComparer.OrdinalIgnoreCase)
            .ToList();
        var multilaneRoadCount = roads.Count(r => ScsMapBuilder.GetRoadLaneCount(r.RoadType.ToString()) >= 2);
        var sidewalkRoadCount = roads.Count(r =>
            r.Right.RightEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15"
            || r.Right.LeftEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15"
            || r.Left.RightEdge.ToString() is "un_sw_15" or "un_crb_15" or "ger_sw_3m_a" or "ger_sw_3m_b" or "ger_curb_15");
        var railingRoadCount = roads.Count(r =>
            r.Right.Railings.Models.Any(m => !string.IsNullOrWhiteSpace(m.Model.ToString()))
            || r.Left.Railings.Models.Any(m => !string.IsNullOrWhiteSpace(m.Model.ToString())));
        var lampRoadCount = roads.Count(r =>
            r.Right.Models.Any(m => m.Name.ToString().Contains("lamp", StringComparison.OrdinalIgnoreCase) || m.Name.ToString() is "mod_ger_7" or "mod_ger_8")
            || r.Left.Models.Any(m => m.Name.ToString().Contains("lamp", StringComparison.OrdinalIgnoreCase) || m.Name.ToString() is "mod_ger_7" or "mod_ger_8"));
        var delineatorRoadCount = roads.Count(r =>
            r.Right.Models.Any(m => m.Name.ToString() is "219" or "ch_2y07d")
            || r.Left.Models.Any(m => m.Name.ToString() is "219" or "ch_2y07d"));
        var distinctRoadNodes = new Dictionary<ulong, INode>();
        foreach (var r in roads)
        {
            distinctRoadNodes.TryAdd(r.Node.Uid, r.Node);
            distinctRoadNodes.TryAdd(r.ForwardNode.Uid, r.ForwardNode);
        }
        var countryBorderNodeCount = distinctRoadNodes.Values.Count(n => n.IsCountryBorder);
        var invalidCountryBorderNodes = distinctRoadNodes.Values.Count(n =>
        {
            var expectedBorder = n.BackwardCountry != 0
                && n.ForwardCountry != 0
                && n.BackwardCountry != n.ForwardCountry;
            return n.IsCountryBorder != expectedBorder;
        });

        var laneMismatchCount = 0;
        var lookTransitionMismatchCount = 0;
        var seenPairs = new HashSet<(ulong, ulong)>();
        foreach (var r in roads)
        {
            var rLanes = ScsMapBuilder.GetRoadLaneCount(r.RoadType.ToString());
            var rLook = r.Right.Look.ToString();
            foreach (var nb in new[] { r.Node.BackwardItem, r.ForwardNode.ForwardItem })
            {
                if (nb is Road other && other.Uid != r.Uid)
                {
                    var pair = r.Uid < other.Uid ? (r.Uid, other.Uid) : (other.Uid, r.Uid);
                    if (seenPairs.Add(pair))
                    {
                        if (ScsMapBuilder.GetRoadLaneCount(other.RoadType.ToString()) != rLanes)
                            laneMismatchCount++;
                        if (!string.Equals(rLook, other.Right.Look.ToString(), StringComparison.OrdinalIgnoreCase))
                            lookTransitionMismatchCount++;
                    }
                }
            }
        }
        static int? GetKnownPrefabArmLaneCount(string modelTok, int nodeIdx) => modelTok.ToLowerInvariant() switch
        {
            "mod_ger_63" or "mod_ger_67" or "mod_ger_65" or "259" or "24uk" or "19uk" or "22uk"
                or "43001" or "43002" or "dlc_it_170" or "at_0j005" or "59"
                or "blkw_2x004" or "dlc_balt_153" or "dlc_balt_269" => 1,
            // Verified ETS2 ferry port prefabs have 1-lane entrance at node 0 (P3-P2-04).
            "191" or "dlc_no_39" or "ferry_4f001" => nodeIdx == 0 ? 1 : null,
            "mod_ger_53" or "mod_ger_88" or "mod_ger_54" or "217"
                or "de_2x00a" or "blkw_2x002" or "94" => 2,
            "mod_ger_49" or "mod_ger_50" => (nodeIdx == 1 || nodeIdx == 3) ? 2 : 1,
            "mod_ger_75" => nodeIdx == 1 ? 1 : 2,
            "mod_ger_8" => nodeIdx == 0 ? 1 : 2,
            _ when modelTok.StartsWith("dealer", StringComparison.OrdinalIgnoreCase) => 1,
            _ => null,
        };
        var roadPrefabLookMismatchCount = 0;
        foreach (var pf in reopened.MapItems.Values.OfType<Prefab>())
        {
            var mTok = pf.Model.ToString();
            var isGerJunc = mTok.StartsWith("mod_ger_", StringComparison.OrdinalIgnoreCase);
            var pfLook = pf.Look.ToString();
            for (var ni = 0; ni < pf.Nodes.Count; ni++)
            {
                var expectedLanes = GetKnownPrefabArmLaneCount(mTok, ni);
                var n = pf.Nodes[ni];
                foreach (var nb in new[] { n.BackwardItem, n.ForwardItem })
                {
                    if (nb is Road rd)
                    {
                        if (expectedLanes.HasValue && ScsMapBuilder.GetRoadLaneCount(rd.RoadType.ToString()) != expectedLanes.Value)
                            laneMismatchCount++;
                        if (isGerJunc && rd.RoadType.ToString().StartsWith("ger", StringComparison.OrdinalIgnoreCase)
                            && !string.Equals(rd.Right.Look.ToString(), pfLook, StringComparison.OrdinalIgnoreCase))
                            roadPrefabLookMismatchCount++;
                    }
                }
            }
        }

        var signs = reopened.MapItems.Values.OfType<Sign>().ToList();
        metrics["road_types_used"] = roadTypesUsed;
        metrics["multilane_road_count"] = multilaneRoadCount;
        metrics["sidewalk_road_count"] = sidewalkRoadCount;
        metrics["railing_road_count"] = railingRoadCount;
        metrics["lamp_road_count"] = lampRoadCount;
        metrics["delineator_road_count"] = delineatorRoadCount;
        metrics["sign_count"] = signs.Count;
        metrics["country_border_node_count"] = countryBorderNodeCount;
        metrics["lane_mismatch_count"] = laneMismatchCount;
        metrics["look_transition_mismatch_count"] = lookTransitionMismatchCount;
        metrics["road_prefab_look_mismatch_count"] = roadPrefabLookMismatchCount;

        if (laneMismatchCount > 0)
        {
            errors.Add($"{laneMismatchCount} road/prefab connection(s) join mismatched lane counts");
        }
        if (lookTransitionMismatchCount > 0)
        {
            errors.Add($"{lookTransitionMismatchCount} road-to-road connection(s) join incompatible surface looks (triggers ETS2 transition errors)");
        }
        if (roadPrefabLookMismatchCount > 0)
        {
            errors.Add($"{roadPrefabLookMismatchCount} German rework road-to-junction connection(s) have mismatched asphalt Look tokens");
        }
        if (invalidCountryBorderNodes > 0)
        {
            errors.Add($"{invalidCountryBorderNodes} road node(s) have inconsistent IsCountryBorder vs BackwardCountry/ForwardCountry");
        }

        // 2b. Validate ALL Prefabs: Look & Variant, zero invisible Boundary walls, exact corner Terrain.QuadData.Cols,
        //     and ALL MapItems have computed non-default KDOP bounds
        var prefabs = reopened.MapItems.Values.OfType<Prefab>().ToList();
        var unstyledPrefabs = prefabs.Count(p =>
            string.IsNullOrWhiteSpace(p.Look.ToString()) || string.IsNullOrWhiteSpace(p.Variant.ToString()));
        if (unstyledPrefabs > 0)
        {
            errors.Add($"{unstyledPrefabs} serialized prefab(s) are missing Look or Variant");
        }

        var cornerTerrainColMismatchCount = 0;
        foreach (var pf in prefabs)
        {
            foreach (var pn in pf.PrefabNodes)
            {
                var cornerTok = pn.Model.ToString();
                if (string.IsNullOrWhiteSpace(cornerTok)) continue;
                var expectedCols = ScsMapBuilder.GetCornerModelTerrainCols(cornerTok);
                if (expectedCols.HasValue && pn.Terrain.QuadData.Cols != expectedCols.Value)
                {
                    cornerTerrainColMismatchCount++;
                }
            }
        }
        metrics["corner_terrain_col_mismatch_count"] = cornerTerrainColMismatchCount;
        if (cornerTerrainColMismatchCount > 0)
        {
            errors.Add($"{cornerTerrainColMismatchCount} prefab corner node(s) have mismatched Terrain.QuadData.Cols (triggers ETS2 native editor 'Terrain point count doesn't match' errors)");
        }

        var borderCheckpointCount = prefabs.Count(p =>
            p.Model.ToString() is "blkw_2x004" or "dlc_balt_153" or "de_2x00a" or "blkw_2x002" or "94");
        var serializedModels = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Model>().ToList();
        var serializedSplines = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Buildings>().ToList();
        var serializedMovers = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Mover>().ToList();
        var serializedEditableSigns = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Sign>()
            .Count(s => !string.IsNullOrWhiteSpace(s.SignTemplate) && s.SignOverrides.Count > 0);
        var proceduralBuildingModels = serializedModels.Count(m => m.Name.ToString().StartsWith("wfb", StringComparison.OrdinalIgnoreCase));
        var groundDecalBlockModels = serializedModels.Count(m => m.Name.ToString().StartsWith("wfg", StringComparison.OrdinalIgnoreCase));
        var aerialGroundModels = serializedModels.Count(m => m.Name.ToString().StartsWith("wfa", StringComparison.OrdinalIgnoreCase));
        var storefrontFasciaModels = serializedModels.Count(m => m.Name.ToString().StartsWith("wfs", StringComparison.OrdinalIgnoreCase));
        var customTreeModels = serializedModels.Count(m => m.Name.ToString().StartsWith("wft", StringComparison.OrdinalIgnoreCase));
        var customWfModels = proceduralBuildingModels + groundDecalBlockModels + aerialGroundModels + storefrontFasciaModels + customTreeModels;
        var emptySplineSchemes = serializedSplines.Count(s => string.IsNullOrWhiteSpace(s.Name.ToString()));
        var serializedDirtRoads = roads.Count(r =>
            r.RoadType.ToString() is "ger37" or "un11_nar_d" or "un11_min_d" or "balt38" or "balt43" or "blke27" or "blkw1md");
        var uniqueModelCount = serializedModels.Select(m => m.Name.ToString()).Distinct(StringComparer.OrdinalIgnoreCase).Count();
        var uniqueModelLookVariantCount = serializedModels
            .Select(m => $"{m.Name}|{m.Variant}|{m.Look}")
            .Distinct(StringComparer.OrdinalIgnoreCase).Count();
        metrics["border_checkpoint_count"] = borderCheckpointCount;
        metrics["unique_model_count"] = uniqueModelCount;
        metrics["unique_model_look_variant_count"] = uniqueModelLookVariantCount;
        metrics["spline_detail_count"] = serializedSplines.Count;
        metrics["empty_spline_scheme_count"] = emptySplineSchemes;
        metrics["dirt_road_count"] = serializedDirtRoads;
        if (!metrics.ContainsKey("procedural_building_count"))
            metrics["procedural_building_count"] = proceduralBuildingModels;
        metrics["procedural_block_count"] = proceduralBuildingModels;
        metrics["ground_decal_block_count"] = groundDecalBlockModels;
        metrics["dynamic_street_sign_count"] = serializedEditableSigns;
        metrics["living_mover_count"] = serializedMovers.Count;

        // Verify ALL custom procedural .pmd/.pmg/.mat/.tobj/.dds building (wfb*), ground decal (wfg*),
        // and base vegetation (wft*) assets across model.wf_custom.sii AND multi-part model.wf_p*.sii files!
        var defWorldDir = Path.Combine(extractedDir, "def", "world");
        var customDefFiles = Directory.Exists(defWorldDir)
            ? Directory.GetFiles(defWorldDir, "model.wf_*.sii")
                .OrderBy(f => f, StringComparer.OrdinalIgnoreCase)
                .ToArray()
            : [];
        if (customWfModels > 0 || customDefFiles.Length > 0)
        {
            if (customDefFiles.Length == 0)
            {
                errors.Add($"Map references {customWfModels} custom procedural asset(s) but def/world/model.wf_*.sii is missing");
            }
            else
            {
                var definedCustom = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                var allCustomDefs = new List<(string Key, string Desc, string FileName)>();
                foreach (var defFile in customDefFiles)
                {
                    var defName = Path.GetFileName(defFile);
                    var defTxt = File.ReadAllText(defFile);
                    foreach (Match dm in Regex.Matches(defTxt, @"model_def\s*:\s*model\.([a-zA-Z0-9_]+)\s*\{[^}]*model_desc\s*:\s*""([^""]+)""", RegexOptions.Singleline))
                    {
                        var key = dm.Groups[1].Value;
                        var val = dm.Groups[2].Value;
                        allCustomDefs.Add((key, val, defName));
                        if (!definedCustom.TryAdd(key, val))
                        {
                            errors.Add($"Duplicate model_def entry 'model.{key}' across def/world/{defName}");
                        }
                    }
                }
                var missingCustomFiles = 0;
                var verifiedSharedMats = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                // Validate EVERY model_def declared in def/world/model.wf_*.sii (including duplicates before any overwrite!)
                foreach (var (k, v, _) in allCustomDefs)
                {
                    var normDesc = v.Replace('\\', '/');
                    if (k.StartsWith("wft", StringComparison.OrdinalIgnoreCase))
                    {
                        if (!ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath(normDesc))
                        {
                            errors.Add($"Custom vegetation asset {k} references unsafe or disallowed path '{v}'");
                        }
                    }
                    else
                    {
                        var safeCustom = ResolveSafeArchiveAssetPath(extractedDir, normDesc, "/model/wf_custom/");
                        if (safeCustom is null || !safeCustom.EndsWith(".pmd", StringComparison.OrdinalIgnoreCase))
                        {
                            errors.Add($"Custom model_def {k} references unsafe or disallowed path '{v}'");
                        }
                    }
                }
                // Verify all serialized base-archive regional vegetation models (wft*) are declared in model.wf_custom.sii
                foreach (var treeTok in serializedModels
                    .Select(m => m.Name.ToString())
                    .Where(t => t.StartsWith("wft", StringComparison.OrdinalIgnoreCase))
                    .Distinct(StringComparer.OrdinalIgnoreCase))
                {
                    if (!definedCustom.ContainsKey(treeTok))
                    {
                        missingCustomFiles++;
                    }
                }
                foreach (var tok in serializedModels
                    .Select(m => m.Name.ToString())
                    .Where(t => t.StartsWith("wfb", StringComparison.OrdinalIgnoreCase)
                        || t.StartsWith("wfg", StringComparison.OrdinalIgnoreCase)
                        || t.StartsWith("wfa", StringComparison.OrdinalIgnoreCase)
                        || t.StartsWith("wfs", StringComparison.OrdinalIgnoreCase))
                    .Distinct(StringComparer.OrdinalIgnoreCase))
                {
                    if (!definedCustom.TryGetValue(tok, out var desc))
                    {
                        missingCustomFiles++;
                        continue;
                    }
                    var pmdFile = ResolveSafeArchiveAssetPath(extractedDir, desc, "/model/wf_custom/");
                    if (pmdFile is null || !pmdFile.EndsWith(".pmd", StringComparison.OrdinalIgnoreCase))
                    {
                        errors.Add($"Custom procedural asset {tok} references unsafe or disallowed path '{desc}'");
                        continue;
                    }
                    var pmgFile = Path.ChangeExtension(pmdFile, ".pmg");
                    if (!File.Exists(pmdFile) || !File.Exists(pmgFile))
                    {
                        missingCustomFiles++;
                        continue;
                    }
                    try
                    {
                        var loadedCustom = TruckLib.Models.Model.Open(pmdFile);
                        if (loadedCustom.Looks.Count == 0 || loadedCustom.Looks[0].Materials.Count == 0)
                        {
                            errors.Add($"Custom procedural asset {tok} has 0 materials in Looks[0] (ETS2 rejects as 'Missing model item geometry data!')");
                        }
                        if (loadedCustom.Variants.Count == 0
                            || loadedCustom.Variants[0].Attributes.Count != loadedCustom.Parts.Count
                            || loadedCustom.Variants[0].Attributes.Any(a => !string.Equals(a.Tag.ToString(), "visible", StringComparison.OrdinalIgnoreCase) || a.Value != 1))
                        {
                            errors.Add($"Custom procedural asset {tok} has invalid Variant visibility attributes");
                        }
                        var totalTris = 0;
                        foreach (var part in loadedCustom.Parts)
                        {
                            foreach (var pc in part.Pieces)
                            {
                                totalTris += pc.Triangles.Count;
                                var vCount = pc.Vertices.Count;
                                foreach (var v in pc.Vertices)
                                {
                                    if (!float.IsFinite(v.Position.X) || !float.IsFinite(v.Position.Y) || !float.IsFinite(v.Position.Z))
                                    {
                                        errors.Add($"Custom procedural asset {tok} contains non-finite vertex position");
                                        break;
                                    }
                                }
                                foreach (var tri in pc.Triangles)
                                {
                                    if (tri.A >= vCount || tri.B >= vCount || tri.C >= vCount)
                                    {
                                        errors.Add($"Custom procedural asset {tok} has out-of-range triangle index");
                                        break;
                                    }
                                }
                            }
                        }
                        if (totalTris == 0)
                        {
                            errors.Add($"Custom procedural asset {tok} has 0 geometry triangles");
                        }
                        foreach (var matRel in loadedCustom.Looks.SelectMany(l => l.Materials).Distinct(StringComparer.OrdinalIgnoreCase))
                        {
                            if (!verifiedSharedMats.Add(matRel)) continue;
                            var matFile = ResolveSafeArchiveAssetPath(extractedDir, matRel, "/model/wf_custom/");
                            if (matFile is null || !matFile.EndsWith(".mat", StringComparison.OrdinalIgnoreCase))
                            {
                                errors.Add($"Custom procedural asset {tok} references unsafe material path '{matRel}'");
                                continue;
                            }
                            if (!File.Exists(matFile)) { missingCustomFiles++; continue; }
                            var mtxt = File.ReadAllText(matFile);
                            var matches = Regex.Matches(mtxt, @"source\s*:\s*""([^""]+\.tobj)""");
                            if (matches.Count == 0)
                            {
                                errors.Add($"Custom material '{matRel}' is missing a valid .tobj texture source declaration");
                                continue;
                            }
                            var verifiedBase = false;
                            foreach (Match tm in matches)
                            {
                                var tobjRel = tm.Groups[1].Value;
                                // Permit verified base.scs sky reflection cubemap on eut2.dif.spec.add.env.rfx glass materials
                                if (string.Equals(tobjRel, "/material/environment/building_reflection/building_ref.tobj", StringComparison.OrdinalIgnoreCase))
                                    continue;
                                var tobjFile = ResolveSafeArchiveAssetPath(extractedDir, tobjRel, "/model/wf_custom/");
                                if (tobjFile is null)
                                {
                                    errors.Add($"Custom material '{matRel}' references unsafe .tobj path '{tobjRel}'");
                                    continue;
                                }
                                if (!File.Exists(tobjFile)) { missingCustomFiles++; continue; }
                                var tobj = TruckLib.Models.Tobj.Open(tobjFile);
                                var ddsFile = ResolveSafeArchiveAssetPath(extractedDir, tobj.TexturePath, "/model/wf_custom/");
                                if (ddsFile is null || !ddsFile.EndsWith(".dds", StringComparison.OrdinalIgnoreCase))
                                {
                                    errors.Add($"Custom .tobj '{tobjRel}' references unsafe .dds path '{tobj.TexturePath}'");
                                    continue;
                                }
                                if (!File.Exists(ddsFile)) { missingCustomFiles++; continue; }
                                var ddsErr = ValidateDxt1DdsFile(ddsFile);
                                if (ddsErr is not null)
                                {
                                    errors.Add($"Custom texture '{tobj.TexturePath}' failed DDS validation: {ddsErr}");
                                }
                                else
                                {
                                    verifiedBase = true;
                                }
                            }
                            if (!verifiedBase)
                            {
                                errors.Add($"Custom material '{matRel}' did not verify any /model/wf_custom/*.tobj texture");
                            }
                        }
                    }
                    catch (Exception ex)
                    {
                        errors.Add($"Custom procedural asset {tok} failed TruckLib.Models.Model.Open: {ex.Message}");
                    }
                }
                if (missingCustomFiles > 0)
                {
                    errors.Add($"{missingCustomFiles} custom procedural asset file(s) (.pmd/.pmg/.mat/.tobj/.dds) missing inside archive");
                }
            }
        }
        if (emptySplineSchemes > 0)
        {
            errors.Add($"{emptySplineSchemes} serialized spline detail item(s) have an empty building_scheme token");
        }
        var activeCatalog = AssetCatalog.InspectWithCache(null, "owned", target).Info;
        if (activeCatalog.GameFound && activeCatalog.DefinedBuildingSchemes is { Count: > 0 } knownSchemes)
        {
            var unresolvedSchemes = serializedSplines
                .Select(s => s.Name.ToString())
                .Where(tok => !string.IsNullOrWhiteSpace(tok) && !knownSchemes.Contains(tok))
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .ToList();
            metrics["unresolved_spline_scheme_count"] = unresolvedSchemes.Count;
            if (unresolvedSchemes.Count > 0)
            {
                errors.Add($"Unresolved building_scheme token(s) not defined in game def.scs: {string.Join(", ", unresolvedSchemes.Take(5))}");
            }
        }

        // 2c. Exact bicubic BezierPatch anti-float grounding check, water-plane ceiling (<= 6),
        //     safe vertical Y ceiling (<= 680m across nodes AND BezierPatch control points!), & far-horizon ViewDistance check!
        var patches = reopened.MapItems.Values.OfType<BezierPatch>().ToList();
        var lowViewDistPatches = patches.Count(p => p.ViewDistance < 1200 && p.QuadData.BrushMaterials.All(m => m.Name.ToString() != "7"));
        var distinctWaterPlanes = patches
            .Where(p => p.QuadData.BrushMaterials.Any(m =>
                m.Name.ToString().Equals("7", StringComparison.OrdinalIgnoreCase)
                || m.Name.ToString().Contains("water", StringComparison.OrdinalIgnoreCase)))
            .Select(p => MathF.Round(p.Node.Position.Y * 10f) / 10f)
            .Distinct()
            .Count();
        var nonFiniteCoordCount = 0;
        var maxItemY = float.NegativeInfinity;
        foreach (var n in reopened.Nodes.Values)
        {
            if (!float.IsFinite(n.Position.X) || !float.IsFinite(n.Position.Y) || !float.IsFinite(n.Position.Z))
                nonFiniteCoordCount++;
            else if (n.Position.Y > maxItemY)
                maxItemY = n.Position.Y;
        }
        foreach (var bp in patches)
        {
            for (var r = 0; r < 4; r++)
            {
                for (var c = 0; c < 4; c++)
                {
                    var wy = bp.Node.Position.Y + bp.ControlPoints[r, c].Y;
                    if (!float.IsFinite(wy) || !float.IsFinite(bp.ControlPoints[r, c].X) || !float.IsFinite(bp.ControlPoints[r, c].Z))
                        nonFiniteCoordCount++;
                    else if (wy > maxItemY)
                        maxItemY = wy;
                }
            }
        }
        if (!float.IsFinite(maxItemY)) maxItemY = 0f;
        metrics["terrain_patch_count"] = patches.Count;
        metrics["low_view_dist_patch_count"] = lowViewDistPatches;
        metrics["distinct_water_plane_count"] = distinctWaterPlanes;
        metrics["max_item_y"] = MathF.Round(maxItemY, 2);
        metrics["non_finite_coord_count"] = nonFiniteCoordCount;
        if (nonFiniteCoordCount > 0)
        {
            errors.Add($"Map contains {nonFiniteCoordCount} non-finite (NaN/Infinity) node or BezierPatch coordinates");
        }
        if (distinctWaterPlanes > 6)
        {
            errors.Add($"Map has {distinctWaterPlanes} distinct water elevation planes (ETS2 hard limit is 6; triggers 'Maximum water level count (6) exceeded!')");
        }
        if (maxItemY > 680f)
        {
            errors.Add($"Map has world elevation Y={maxItemY:F1}m exceeding ETS2 safe ceiling 680m (triggers '<ERROR> suspicious Y pos!')");
        }
        // Build serialized BezierPatch elevation sampler first so grade validation can distinguish
        // genuine elevated wide bridges from zero-terrain yard-adjacent ground roads (Pass-2 P1-05)!
        var patchBounds = new List<(BezierPatch Patch, float MinX, float MaxX, float MinZ, float MaxZ)>(patches.Count);
        foreach (var bp in patches)
        {
            var px = bp.Node.Position.X;
            var pz = bp.Node.Position.Z;
            float mnX = float.MaxValue, mxX = float.MinValue, mnZ = float.MaxValue, mxZ = float.MinValue;
            for (var r = 0; r < 4; r++)
                for (var c = 0; c < 4; c++)
                {
                    var wx = px + bp.ControlPoints[r, c].X;
                    var wz = pz + bp.ControlPoints[r, c].Z;
                    if (wx < mnX) mnX = wx; if (wx > mxX) mxX = wx;
                    if (wz < mnZ) mnZ = wz; if (wz > mxZ) mxZ = wz;
                }
            patchBounds.Add((bp, mnX, mxX, mnZ, mxZ));
        }
        static float Bernstein3(int idx, float t)
        {
            var u = 1f - t;
            return idx switch { 0 => u * u * u, 1 => 3f * t * u * u, 2 => 3f * t * t * u, _ => t * t * t };
        }
        float? SampleSerializedPatchY(float wx, float wz)
        {
            foreach (var (bp, mnX, mxX, mnZ, mxZ) in patchBounds)
            {
                if (wx < mnX || wx > mxX || wz < mnZ || wz > mxZ) continue;
                var spanX = MathF.Max(1e-3f, mxX - mnX);
                var spanZ = MathF.Max(1e-3f, mxZ - mnZ);
                var u = Math.Clamp((wx - mnX) / spanX, 0f, 1f);
                var v = Math.Clamp((wz - mnZ) / spanZ, 0f, 1f);
                var sum = 0f;
                for (var r = 0; r < 4; r++)
                {
                    var bv = Bernstein3(r, v);
                    for (var c = 0; c < 4; c++)
                        sum += (bp.Node.Position.Y + bp.ControlPoints[r, c].Y) * bv * Bernstein3(c, u);
                }
                return sum;
            }
            return null;
        }

        static bool HasCenteredRailing(RoadRailings rail) =>
            rail.Models.Length > 0
            && !string.IsNullOrWhiteSpace(rail.Models[0].Model.ToString())
            && MathF.Abs(rail.Models[0].Offset) < 0.05f;

        bool IsSerializedBridgeOrTunnel(Road r, Vector3 mid)
        {
            var rt = r.RoadType.ToString();
            if (rt.Contains("bridge", StringComparison.OrdinalIgnoreCase)
                || rt.Contains("tun", StringComparison.OrdinalIgnoreCase))
                return true;
            // Centered tunnel arch (Left[0]@0 only) or centered simple bridge parapet (Right[0]@0 only)
            var leftCenter = HasCenteredRailing(r.Left.Railings);
            var rightCenter = HasCenteredRailing(r.Right.Railings);
            if (leftCenter ^ rightCenter) return true;
            // Wide/divided elevated bridge: both side terrains cleared + side barriers + elevated >= 3.0m above terrain!
            if (r.Left.Terrain.Size == 0 && r.Right.Terrain.Size == 0)
            {
                var hasSideRail = (r.Left.Railings.Models.Length > 0 && !string.IsNullOrWhiteSpace(r.Left.Railings.Models[0].Model.ToString()))
                    && (r.Right.Railings.Models.Length > 0 && !string.IsNullOrWhiteSpace(r.Right.Railings.Models[0].Model.ToString()));
                if (hasSideRail)
                {
                    var bzY = SampleSerializedPatchY(mid.X, mid.Z);
                    if (bzY.HasValue && mid.Y - bzY.Value >= 3.0f) return true;
                }
            }
            return false;
        }

        // Independent longitudinal grade certification across ALL non-bridge/non-tunnel ground roads
        // (checks segments down to 0.5m horizontal length AND includes zero-terrain yard-adjacent roads — Pass-2 P1-05!)
        var maxRoadGradePct = 0f;
        var steepRoadCount = 0;
        foreach (var r in roads)
        {
            var p0 = r.Node.Position;
            var p1 = r.ForwardNode.Position;
            var mid = (p0 + p1) * 0.5f;
            if (IsSerializedBridgeOrTunnel(r, mid)) continue;
            var horiz = MathF.Sqrt((p1.X - p0.X) * (p1.X - p0.X) + (p1.Z - p0.Z) * (p1.Z - p0.Z));
            if (horiz >= 0.5f)
            {
                var gradePct = (MathF.Abs(p1.Y - p0.Y) / horiz) * 100f;
                if (gradePct > maxRoadGradePct) maxRoadGradePct = gradePct;
                if (gradePct > 32.0f) steepRoadCount++;
            }
        }
        metrics["max_road_grade_pct"] = Math.Round(maxRoadGradePct, 2);
        metrics["steep_road_count"] = steepRoadCount;
        if (steepRoadCount > 0)
        {
            errors.Add($"{steepRoadCount} ground road segment(s) exceed 32% unclimbable cliff grade (max {maxRoadGradePct:F1}%)");
        }
        else if (maxRoadGradePct > 16.0f)
        {
            warnings.Add($"Steep road grade detected: max {maxRoadGradePct:F1}%");
        }

        if (patches.Count > 0)
        {
            var floatingRoadCount = 0;
            var maxRoadFloatGap = 0f;
            foreach (var r in roads)
            {
                // Skip bridges & tunnels (Size == 0 on both sides) for BezierPatch float-gap measurement
                if (r.Left.Terrain.Size == 0 && r.Right.Terrain.Size == 0) continue;
                var p0 = r.Node.Position;
                var p1 = r.ForwardNode.Position;
                var mid = (p0 + p1) * 0.5f;
                var bzY = SampleSerializedPatchY(mid.X, mid.Z);
                if (!bzY.HasValue) continue;
                var gap = mid.Y - bzY.Value;
                if (gap > maxRoadFloatGap) maxRoadFloatGap = gap;
                if (gap > 2.5f) floatingRoadCount++;
            }

            var floatingYardCount = 0;
            var maxYardFloatGap = 0f;
            foreach (var pf in prefabs)
            {
                if (pf.SlaveItems.Count == 0 || pf.Nodes.Count == 0) continue;
                var cx = pf.Nodes.Average(n => n.Position.X);
                var cy = pf.Nodes.Average(n => n.Position.Y);
                var cz = pf.Nodes.Average(n => n.Position.Z);
                var bzY = SampleSerializedPatchY(cx, cz);
                if (!bzY.HasValue) continue;
                var gap = cy - bzY.Value;
                if (gap > maxYardFloatGap) maxYardFloatGap = gap;
                if (gap > 2.5f) floatingYardCount++;
            }

            metrics["floating_road_count"] = floatingRoadCount;
            metrics["max_road_float_gap_m"] = Math.Round(maxRoadFloatGap, 2);
            metrics["floating_yard_count"] = floatingYardCount;
            metrics["max_yard_float_gap_m"] = Math.Round(maxYardFloatGap, 2);
            if (floatingRoadCount > 0)
            {
                warnings.Add($"{floatingRoadCount} surface road segment(s) exceed 2.5m above BezierPatch terrain (max gap {maxRoadFloatGap:F2}m)");
            }
            if (floatingYardCount > 0)
            {
                warnings.Add($"{floatingYardCount} prefab yard(s) exceed 2.5m above BezierPatch terrain (max gap {maxYardFloatGap:F2}m)");
            }
        }

        var surfaceRoadBoundaryCount = roads.Count(r => r.Boundary);
        var prefabBoundaryCount = prefabs.Count(p => p.Boundary);
        var detachedPrefabCount = prefabs.Count(p =>
            !p.Nodes.Any(n => n.ForwardItem is Road || n.BackwardItem is Road));
        var roundaboutCount = prefabs.Count(p =>
            p.Model.ToString() is "mod_ger_65" or "mod_ger_54" or "mod_ger_50" or "un_14001" or "un_14002" or "217");
        var dealerCount = prefabs.Count(p =>
            p.Model.ToString().StartsWith("dealer", StringComparison.OrdinalIgnoreCase)
            || p.Model.ToString().Contains("dealer", StringComparison.OrdinalIgnoreCase));
        var tunnelRoadCount = roads.Count(r =>
            r.Left.Railings.Models.Any(m => m.Model.ToString() is "37" or "28" or "36" or "74" or "145" or "us_tun_1" or "us_tun_2")
            || r.Right.Railings.Models.Any(m => m.Model.ToString() is "37" or "28" or "36" or "74" or "145" or "us_tun_1" or "us_tun_2"));
        var signalizedJunctionCount = prefabs.Count(p => p.Semaphores);
        metrics["surface_road_boundary_count"] = surfaceRoadBoundaryCount;
        metrics["prefab_boundary_count"] = prefabBoundaryCount;
        metrics["detached_prefab_count"] = detachedPrefabCount;
        metrics["roundabout_count"] = roundaboutCount;
        metrics["dealer_count"] = dealerCount;
        metrics["tunnel_road_count"] = tunnelRoadCount;
        metrics["signalized_junction_count"] = signalizedJunctionCount;
        if (surfaceRoadBoundaryCount > 0)
        {
            errors.Add($"{surfaceRoadBoundaryCount} surface road(s) have invisible Boundary walls enabled");
        }
        if (prefabBoundaryCount > 0)
        {
            errors.Add($"{prefabBoundaryCount} prefab(s) have invisible Boundary walls enabled");
        }
        if (detachedPrefabCount > 0)
        {
            errors.Add($"{detachedPrefabCount} prefab(s) have zero connected roads");
        }

        // Count road connected components to verify single unified drivable road graph
        var visitedComp = new HashSet<ulong>();
        var componentCount = 0;
        var largestComponentRoads = 0;
        foreach (var rd in roads)
        {
            if (visitedComp.Contains(rd.Uid)) continue;
            componentCount++;
            var q = new Queue<MapItem>();
            q.Enqueue(rd);
            visitedComp.Add(rd.Uid);
            var compRoads = 0;
            while (q.Count > 0)
            {
                var cur = q.Dequeue();
                if (cur is Road cr)
                {
                    compRoads++;
                    foreach (var nb in new[] { cr.Node.ForwardItem, cr.Node.BackwardItem, cr.ForwardNode.ForwardItem, cr.ForwardNode.BackwardItem })
                        if (nb is Road or Prefab && nb is MapItem mi && visitedComp.Add(mi.Uid)) q.Enqueue(mi);
                }
                else if (cur is Prefab cp)
                {
                    foreach (var n in cp.Nodes)
                        foreach (var nb in new[] { n.ForwardItem, n.BackwardItem })
                            if (nb is Road or Prefab && nb is MapItem mi && visitedComp.Add(mi.Uid)) q.Enqueue(mi);
                }
            }
            if (compRoads > largestComponentRoads) largestComponentRoads = compRoads;
        }
        metrics["connected_component_count"] = componentCount;
        metrics["largest_component_road_pct"] = roads.Count > 0 ? Math.Round(100.0 * largestComponentRoads / roads.Count, 1) : 100.0;

        var kdopProp = typeof(MapItem).GetProperty("Kdop", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Instance);
        var minsProp = kdopProp?.PropertyType.GetProperty("Minimums");
        var maxsProp = kdopProp?.PropertyType.GetProperty("Maximums");
        if (kdopProp is not null && minsProp is not null && maxsProp is not null)
        {
            var defaultKdopItems = 0;
            foreach (var item in reopened.MapItems.Values)
            {
                var kdop = kdopProp.GetValue(item);
                if (kdop is null) continue;
                var mins = minsProp.GetValue(kdop) as float[];
                var maxs = maxsProp.GetValue(kdop) as float[];
                if (mins is { Length: >= 3 } && maxs is { Length: >= 3 }
                    && MathF.Abs(mins[0] - 1f) < 1e-4f && MathF.Abs(mins[1] - 1f) < 1e-4f && MathF.Abs(mins[2] - 1f) < 1e-4f
                    && MathF.Abs(maxs[0] - 2f) < 1e-4f && MathF.Abs(maxs[1] - 2f) < 1e-4f && MathF.Abs(maxs[2] - 2f) < 1e-4f)
                {
                    defaultKdopItems++;
                }
            }
            metrics["default_kdop_item_count"] = defaultKdopItems;
            if (defaultKdopItems > 0)
            {
                errors.Add($"{defaultKdopItems} map item(s) still have uncomputed default [1..2] KDOP bounds (causes ETS2 frustum/physics culling)");
            }
        }

        // 3. Validate Truck StartPosition & StartRotation grounding (NEVER +120m in sky!)
        var sp = reopened.StartPosition;
        var sr = reopened.StartRotation;
        if (!float.IsFinite(sp.X) || !float.IsFinite(sp.Y) || !float.IsFinite(sp.Z)
            || !float.IsFinite(sr.X) || !float.IsFinite(sr.Y) || !float.IsFinite(sr.Z) || !float.IsFinite(sr.W)
            || sr.LengthSquared() < 0.5f)
        {
            errors.Add("StartPosition or StartRotation is non-finite or uninitialized");
        }
        else
        {
            var nearestSurfY = FindNearestDrivableSurfaceY(reopened, sp, out var nearest2DDist, out var surfaceKind);
            metrics["spawn_position"] = new[] { Math.Round(sp.X, 2), Math.Round(sp.Y, 2), Math.Round(sp.Z, 2) };
            metrics["spawn_nearest_surface_dist_m"] = Math.Round(nearest2DDist, 2);
            metrics["spawn_surface_kind"] = surfaceKind;
            if (nearestSurfY.HasValue)
            {
                var deltaY = sp.Y - nearestSurfY.Value;
                metrics["spawn_height_above_surface_m"] = Math.Round(deltaY, 2);
                if (deltaY < -1.0f || deltaY > 6.0f)
                {
                    errors.Add($"StartPosition Y={sp.Y:F1}m is {deltaY:F1}m off nearest {surfaceKind} surface (Y={nearestSurfY.Value:F1}m); expected [-1m, +6m]");
                }
            }
            if (roads.Count > 0 && nearest2DDist > 30f)
            {
                errors.Add($"StartPosition is {nearest2DDist:F1}m away from nearest drivable road or garage");
            }
            var blockingModel = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Model>()
                .FirstOrDefault(m => m.Collision && Vector2.Distance(new Vector2(m.Node.Position.X, m.Node.Position.Z), new Vector2(sp.X, sp.Z)) < 6.0f);
            if (blockingModel is not null)
            {
                errors.Add($"Building model '{blockingModel.Name}' overlaps StartPosition within 6m");
            }
        }

        // 4. Validate ALL Garage items (zero unassigned, zero duplicate buy/spawn pairs on same prefab, valid city)
        var garages = reopened.MapItems.Values.OfType<Garage>().ToList();
        var seenGarageKeys = new HashSet<(ulong PrefabUid, bool IsBuy)>();
        var unassignedGarages = 0;
        foreach (var g in garages)
        {
            var city = g.CityName.ToString();
            if (string.IsNullOrWhiteSpace(city))
            {
                unassignedGarages++;
                errors.Add($"Garage item {g.Uid:X} has empty CityName (ETS2 rejects as 'Garage item without city assignment!')");
            }
            else
            {
                if (!definedCities.Contains(city))
                    errors.Add($"Garage item {g.Uid:X} references undefined city '{city}' (missing def/city/{city}.sui)");
                if (!cityAreas.Contains(city))
                    warnings.Add($"Garage city '{city}' has no matching CityArea item");
            }
            if (g.Prefab is Prefab gp && !seenGarageKeys.Add((gp.Uid, g.IsBuyPoint)))
            {
                errors.Add($"Duplicate Garage slave item (IsBuyPoint={g.IsBuyPoint}) on prefab {gp.Uid:X}");
            }
        }
        metrics["garage_item_count"] = garages.Count;
        metrics["unassigned_garage_count"] = unassignedGarages;

        // 5. Validate ALL Company items + def/company/<comp>/editor/<city>.sii + prefab token match
        var companies = reopened.MapItems.Values.OfType<Company>().ToList();
        var seenCompanyPairs = new HashSet<(string Comp, string City)>();
        var unassignedCompanies = 0;
        foreach (var c in companies)
        {
            var compName = c.CompanyName.ToString();
            var cityName = c.CityName.ToString();
            if (string.IsNullOrWhiteSpace(compName) || string.IsNullOrWhiteSpace(cityName))
            {
                unassignedCompanies++;
                errors.Add($"Company item {c.Uid:X} has empty assignment (company='{compName}', city='{cityName}')");
                continue;
            }
            if (!definedCities.Contains(cityName))
                errors.Add($"Company '{compName}' references undefined city '{cityName}'");
            if (!seenCompanyPairs.Add((compName.ToLowerInvariant(), cityName.ToLowerInvariant())))
                errors.Add($"Duplicate Company assignment ({compName}, {cityName})");

            var editorDefPath = Path.Combine(extractedDir, "def", "company", compName, "editor", $"{cityName}.sii");
            if (!File.Exists(editorDefPath))
            {
                errors.Add($"Missing company editor def: def/company/{compName}/editor/{cityName}.sii");
            }
            else
            {
                var text = File.ReadAllText(editorDefPath);
                var defCity = CompanyCityRegex.Match(text).Groups[1].Value;
                var defPrefab = CompanyPrefabRegex.Match(text).Groups[1].Value;
                if (!string.Equals(defCity, cityName, StringComparison.OrdinalIgnoreCase))
                    errors.Add($"Company def {editorDefPath} has city '{defCity}', expected '{cityName}'");
                if (c.Prefab is Prefab cp && !string.Equals(defPrefab, cp.Model.ToString(), StringComparison.OrdinalIgnoreCase))
                    errors.Add($"Company def {editorDefPath} has prefab '{defPrefab}', map prefab is '{cp.Model}'");
            }
        }
        metrics["company_item_count"] = companies.Count;
        metrics["unassigned_company_count"] = unassignedCompanies;

        // 5b. Validate Depot & Starter Garage entrance clearance (zero colliding models blocking driveway!)
        var collidingModels = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Model>()
            .Where(m => m.Collision)
            .Select(m => (Name: m.Name.ToString(), Pos2D: new Vector2(m.Node.Position.X, m.Node.Position.Z)))
            .ToList();
        var blockedDepotEntrances = 0;
        var checkedEntrancePrefabs = new HashSet<ulong>();
        foreach (var pf in companies.Select(c => c.Prefab).Concat(garages.Select(g => g.Prefab)).OfType<Prefab>())
        {
            if (!checkedEntrancePrefabs.Add(pf.Uid) || pf.Nodes.Count == 0) continue;
            // Check every road-connected node on the company/garage prefab for blocking models within 7.5m
            foreach (var n in pf.Nodes)
            {
                if (n.ForwardItem is not Road && n.BackwardItem is not Road) continue;
                var np = new Vector2(n.Position.X, n.Position.Z);
                var blocker = collidingModels.FirstOrDefault(m => Vector2.DistanceSquared(m.Pos2D, np) < 7.5f * 7.5f);
                if (!string.IsNullOrEmpty(blocker.Name))
                {
                    blockedDepotEntrances++;
                    errors.Add($"Colliding model '{blocker.Name}' blocks depot/garage prefab '{pf.Model}' entrance within 7.5m");
                }
            }
        }
        metrics["blocked_depot_entrances"] = blockedDepotEntrances;

        // 6. Validate ALL Ferry items and def/ferry/connection/*.sii
        var ferryDefDir = Path.Combine(extractedDir, "def", "ferry");
        var definedFerries = Directory.Exists(ferryDefDir)
            ? Directory.GetFiles(ferryDefDir, "*.sui")
                .Select(f => Path.GetFileNameWithoutExtension(f))
                .ToHashSet(StringComparer.OrdinalIgnoreCase)
            : new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        var ferries = reopened.MapItems.Values.OfType<Ferry>().ToList();
        foreach (var f in ferries)
        {
            var port = f.Port.ToString();
            if (string.IsNullOrWhiteSpace(port) || !definedFerries.Contains(port))
            {
                errors.Add($"Ferry item {f.Uid:X} references undefined port '{port}'");
            }
        }
        var ferryConnDir = Path.Combine(ferryDefDir, "connection");
        if (Directory.Exists(ferryConnDir))
        {
            foreach (var cf in Directory.GetFiles(ferryConnDir, "*.sii"))
            {
                var txt = File.ReadAllText(cf);
                var m = FerryConnUnitRegex.Match(txt);
                if (!m.Success)
                {
                    errors.Add($"Ferry connection file '{Path.GetFileName(cf)}' missing ferry_connection unit");
                    continue;
                }
                var unit = m.Groups[1].Value;
                var parts = unit.Split('.');
                if (parts.Length != 3 || !string.Equals(parts[0], "conn", StringComparison.OrdinalIgnoreCase))
                {
                    errors.Add($"Invalid ferry connection unit '{unit}' in '{Path.GetFileName(cf)}' (expected 'conn.<src>.<dst>')");
                    continue;
                }
                if (!definedFerries.Contains(parts[1]) || !definedFerries.Contains(parts[2]))
                {
                    errors.Add($"Ferry connection '{unit}' references undefined ferry port(s)");
                }
            }
        }
        metrics["ferry_item_count"] = ferries.Count;
        metrics["ferry_item_ports"] = ferries
            .Select(f => f.Port.ToString())
            .Where(s => !string.IsNullOrWhiteSpace(s))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .OrderBy(s => s, StringComparer.OrdinalIgnoreCase)
            .ToList();

        // 7. Validate real BFS road-graph reachability from Starter Garage -> OSM roads & >= 2 Company Depots
        var reach = ScsMapBuilder.VerifyStarterHubGraphReachability(reopened);
        metrics["starter_hub_connected"] = reach.StarterHubConnectedToRoadGraph;
        metrics["reachable_roads_from_garage"] = reach.ReachableRoadsFromGarage;
        metrics["companies_reachable_from_garage"] = reach.CompaniesReachableFromGarage;
        metrics["total_company_depots"] = reach.TotalCompanyDepots;
        metrics["has_playable_delivery_route"] = reach.HasPlayableDeliveryRoute;

        if (garages.Count > 0 && !reach.StarterHubConnectedToRoadGraph)
        {
            errors.Add("Starter Garage is not connected to the drivable road network");
        }
        if (companies.Count > 0 && reach.CompaniesReachableFromGarage < Math.Min(2, companies.Count))
        {
            errors.Add($"Only {reach.CompaniesReachableFromGarage}/{companies.Count} company depot(s) are reachable from the Starter Garage over connected laned roads");
        }
    }

    private static float? FindNearestDrivableSurfaceY(Map map, Vector3 sp, out float bestDist2D, out string surfaceKind) =>
        FindNearestDrivableSurfaceY(map, sp, out bestDist2D, out surfaceKind, out _);

    internal static string? ResolveSafeArchiveAssetPath(string extractedRoot, string relAssetPath, string requiredPrefix)
    {
        if (string.IsNullOrWhiteSpace(relAssetPath)) return null;
        if (relAssetPath.Contains('\\') || relAssetPath.Contains(':') || relAssetPath.Contains('\0')) return null;
        if (!relAssetPath.StartsWith(requiredPrefix, StringComparison.OrdinalIgnoreCase)) return null;
        var trimmed = relAssetPath.TrimStart('/');
        var segments = trimmed.Split('/');
        if (segments.Any(s => string.IsNullOrEmpty(s) || s is "." or "..")) return null;
        var rootFull = Path.GetFullPath(extractedRoot);
        if (!rootFull.EndsWith(Path.DirectorySeparatorChar)) rootFull += Path.DirectorySeparatorChar;
        var candidate = Path.GetFullPath(Path.Combine(rootFull, Path.Combine(segments)));
        if (!candidate.StartsWith(rootFull, StringComparison.OrdinalIgnoreCase)) return null;
        return candidate;
    }

    internal static string? ValidateDxt1DdsFile(string path)
    {
        var info = new FileInfo(path);
        if (!info.Exists || info.Length < 128) return $"file too small ({info.Length} bytes)";
        var hdr = new byte[128];
        using (var fs = File.OpenRead(path))
        {
            if (fs.Read(hdr, 0, 128) < 128) return "short header read";
        }
        if (hdr[0] != 'D' || hdr[1] != 'D' || hdr[2] != 'S' || hdr[3] != ' ') return "missing DDS magic";
        var headerSize = BitConverter.ToUInt32(hdr, 4);
        var dwFlags = BitConverter.ToUInt32(hdr, 8);
        var height = BitConverter.ToUInt32(hdr, 12);
        var width = BitConverter.ToUInt32(hdr, 16);
        var linearSize = BitConverter.ToUInt32(hdr, 20);
        var mipCount = Math.Max(1u, BitConverter.ToUInt32(hdr, 28));
        var pfSize = BitConverter.ToUInt32(hdr, 76);
        var pfFlags = BitConverter.ToUInt32(hdr, 80);
        var fourCc = Encoding.ASCII.GetString(hdr, 84, 4);
        if (headerSize != 124) return $"unexpected header size {headerSize}";
        if ((dwFlags & 0x1007u) != 0x1007u) return $"missing required DDS header flags (0x{dwFlags:X})";
        if (pfSize != 32) return $"unexpected DDS_PIXELFORMAT size {pfSize}";
        if ((pfFlags & 0x4u) == 0) return $"missing DDPF_FOURCC pixel format flag (0x{pfFlags:X})";
        if (width == 0 || height == 0 || width > 4096 || height > 4096) return $"invalid dimensions {width}x{height}";
        var maxValidMips = 1u + (uint)Math.Floor(Math.Log2(Math.Max(width, height)));
        if (mipCount > maxValidMips) return $"invalid mip count {mipCount} (max {maxValidMips} for {width}x{height})";
        if (fourCc is not ("DXT1" or "DXT5")) return $"unexpected FourCC '{fourCc}'";
        var bytesPerBlock = fourCc == "DXT5" ? 16L : 8L;
        var expectedTopLinear = Math.Max(1u, (width + 3u) / 4u) * Math.Max(1u, (height + 3u) / 4u) * (uint)bytesPerBlock;
        if ((dwFlags & 0x80000u) == 0)
            return $"missing DDSD_LINEARSIZE flag for block-compressed {fourCc} texture (0x{dwFlags:X})";
        if (linearSize != expectedTopLinear)
            return $"dwPitchOrLinearSize {linearSize} != expected top-mip {expectedTopLinear}";
        long expectedPayload = 0;
        var mw = width;
        var mh = height;
        for (var m = 0u; m < mipCount; m++)
        {
            var bx = Math.Max(1u, (mw + 3u) / 4u);
            var by = Math.Max(1u, (mh + 3u) / 4u);
            expectedPayload += (long)bx * by * bytesPerBlock;
            mw = Math.Max(1u, mw / 2u);
            mh = Math.Max(1u, mh / 2u);
        }
        if (info.Length != 128L + expectedPayload)
            return $"byte length {info.Length} != expected {128L + expectedPayload} ({width}x{height}, {mipCount} mips)";
        return null;
    }

    private static float? FindNearestDrivableSurfaceY(
        Map map,
        Vector3 sp,
        out float bestDist2D,
        out string surfaceKind,
        out float maxAllowedHoriz)
    {
        bestDist2D = float.MaxValue;
        surfaceKind = "none";
        maxAllowedHoriz = 10f;
        float? bestY = null;
        var sp2 = new Vector2(sp.X, sp.Z);

        foreach (var rd in map.MapItems.Values.OfType<Road>())
        {
            // Sample the exact SCS cubic Hermite road spline (8 sub-segments) so curved-road spawn
            // generation and surface verification agree 100%!
            var prev = ScsMapBuilder.EvaluateRoadSpline(rd, 0f).Pos;
            var hw = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString()) + 2.5f;
            for (var s = 1; s <= 8; s++)
            {
                var cur = ScsMapBuilder.EvaluateRoadSpline(rd, s / 8f).Pos;
                var a2 = new Vector2(prev.X, prev.Z);
                var b2 = new Vector2(cur.X, cur.Z);
                var ab = b2 - a2;
                var lenSq = ab.LengthSquared();
                var t = lenSq > 1e-4f ? Math.Clamp(Vector2.Dot(sp2 - a2, ab) / lenSq, 0f, 1f) : 0f;
                var proj2 = a2 + ab * t;
                var d = Vector2.Distance(sp2, proj2);
                if (d < bestDist2D)
                {
                    bestDist2D = d;
                    bestY = prev.Y + (cur.Y - prev.Y) * t;
                    surfaceKind = "road";
                    maxAllowedHoriz = hw;
                }
                prev = cur;
            }
        }

        foreach (var g in map.MapItems.Values.OfType<Garage>())
        {
            var p = g.Node.Position;
            var d = Vector2.Distance(sp2, new Vector2(p.X, p.Z));
            if (d < bestDist2D)
            {
                bestDist2D = d;
                bestY = p.Y;
                surfaceKind = "garage";
                maxAllowedHoriz = 45f;
            }
        }

        foreach (var c in map.MapItems.Values.OfType<Company>())
        {
            var p = c.Node.Position;
            var d = Vector2.Distance(sp2, new Vector2(p.X, p.Z));
            if (d < bestDist2D)
            {
                bestDist2D = d;
                bestY = p.Y;
                surfaceKind = "company";
                maxAllowedHoriz = 45f;
            }
        }

        foreach (var pf in map.MapItems.Values.OfType<Prefab>())
        {
            if (pf.Nodes.Count == 0 || pf.SlaveItems.Count == 0) continue;
            var cx = pf.Nodes.Average(n => n.Position.X);
            var cy = pf.Nodes.Average(n => n.Position.Y);
            var cz = pf.Nodes.Average(n => n.Position.Z);
            var d = Vector2.Distance(sp2, new Vector2(cx, cz));
            if (d < bestDist2D)
            {
                bestDist2D = d;
                bestY = cy;
                surfaceKind = "prefab_yard";
                maxAllowedHoriz = 45f;
            }
        }

        return bestY;
    }

    private static (float SurfaceY, float HorizDist, string SurfaceKind, float MaxAllowedHoriz)? TryFindRuntimeSurfaceInScs(
        string scsPath,
        string modName,
        Vector3 queryPos)
    {
        if (!File.Exists(scsPath)) return null;
        var tmp = Path.Combine(Path.GetTempPath(), $"wf_l4_{Guid.NewGuid():N}");
        try
        {
            ZipFile.ExtractToDirectory(scsPath, tmp);
            var mbd = Path.Combine(tmp, "map", $"{modName}.mbd");
            if (!File.Exists(mbd)) return null;
            var map = Map.Open(mbd);
            var y = FindNearestDrivableSurfaceY(map, queryPos, out var dist, out var kind, out var maxHoriz);
            return y.HasValue ? (y.Value, dist, kind, maxHoriz) : null;
        }
        catch
        {
            return null;
        }
        finally
        {
            if (Directory.Exists(tmp))
            {
                try { Directory.Delete(tmp, recursive: true); } catch { }
            }
        }
    }

    /// <summary>
    /// Verifies a complete Multi-Part 1:19 Global Atlas combo (1 Core `.scs` + N Regional Part `.scs`
    /// archives mounted simultaneously into ONE `/map/{atlasWorldName}.mbd` VFS):
    /// checks 100% disjoint non-metadata archive paths, zero overlapping sectors, zero duplicate
    /// MapItem/Node UIDs, zero duplicate model_def/city/company/ferry definitions, 100% resolved
    /// cross-part ocean ferry connections, and full deep road/prefab/custom-asset integrity!
    /// </summary>
    private static string? NormalizeSafeZipRelPath(string rawFullName)
    {
        if (string.IsNullOrWhiteSpace(rawFullName)) return null;
        if (rawFullName.Contains('\0') || rawFullName.Contains(':')) return null;
        var replaced = rawFullName.Replace('\\', '/');
        if (replaced.StartsWith('/')) return null;
        var segs = replaced.Split('/');
        if (segs.Length == 0 || segs.Any(s => string.IsNullOrEmpty(s) || s is "." or "..")) return null;
        return string.Join('/', segs);
    }

    internal static (int MaxTotalEntries, long MaxSingleEntryBytes, long MaxSingleArchiveBytes, long MaxTotalExpandedBytes) ComputeAtlasComboExtractionLimits(int partCount)
    {
        var archiveCount = Math.Max(2, partCount + 1);
        var maxTotalEntries = Math.Min(1_500_000, Math.Max(100_000, archiveCount * 35_000));
        const long maxSingleEntryBytes = 256L * 1024L * 1024L;
        const long maxSingleArchiveBytes = 4_000_000_000L;
        var maxTotalExpandedBytes = Math.Min(64_000_000_000L, Math.Max(4_000_000_000L, (long)archiveCount * maxSingleArchiveBytes));
        return (maxTotalEntries, maxSingleEntryBytes, maxSingleArchiveBytes, maxTotalExpandedBytes);
    }

    public static VerifyResult VerifyAtlasCombo(
        string coreScsPath,
        IReadOnlyList<string> partScsPaths,
        string atlasWorldName,
        string gameTarget = "ets2")
        => VerifyAtlasComboCore(coreScsPath, partScsPaths, atlasWorldName, gameTarget, limitsOverride: null);

    internal static VerifyResult VerifyAtlasComboCore(
        string coreScsPath,
        IReadOnlyList<string> partScsPaths,
        string atlasWorldName,
        string gameTarget,
        (int MaxTotalEntries, long MaxSingleEntryBytes, long MaxSingleArchiveBytes, long MaxTotalExpandedBytes)? limitsOverride)
    {
        var target = GameProbe.NormalizeGameTarget(gameTarget);
        var l1Errors = new List<string>();
        var l2Errors = new List<string>();
        var warnings = new List<string>();
        var allEntries = new List<string>();
        var metrics = new Dictionary<string, object>
        {
            ["atlas_world"] = atlasWorldName,
            ["part_count"] = partScsPaths.Count,
            ["game_target"] = target,
        };

        if (!File.Exists(coreScsPath))
        {
            l1Errors.Add($"Atlas Core archive missing: {coreScsPath}");
        }
        if (partScsPaths.Count == 0)
        {
            l1Errors.Add("At least one Atlas Part .scs archive is required");
        }
        foreach (var pp in partScsPaths)
        {
            if (!File.Exists(pp))
            {
                l1Errors.Add($"Atlas Part archive missing: {pp}");
            }
        }
        // P4-P1-02: Reject duplicate case-insensitive archive package basenames across Core and all Parts
        // before extraction so distinct archives in different folders can never collide in mod/ or port tables!
        var seenPackageBasenames = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var corePkgBase = Path.GetFileName(coreScsPath);
        if (!string.IsNullOrEmpty(corePkgBase))
            seenPackageBasenames[corePkgBase] = coreScsPath;
        foreach (var pp in partScsPaths)
        {
            var partPkgBase = Path.GetFileName(pp);
            if (!string.IsNullOrEmpty(partPkgBase) && !seenPackageBasenames.TryAdd(partPkgBase, pp))
            {
                l1Errors.Add($"Duplicate archive package basename '{partPkgBase}' across combo inputs ('{seenPackageBasenames[partPkgBase]}' and '{pp}')");
            }
        }

        if (l1Errors.Count > 0)
        {
            var failReport = BuildStaticReport(
                false,
                false,
                string.Join("; ", l1Errors),
                "Blocked by archive integrity failure",
                l1Errors,
                warnings,
                metrics);
            return new VerifyResult(false, $"Atlas combo verification failed: {string.Join("; ", l1Errors)}", allEntries, failReport);
        }

        var tmpMerged = Path.Combine(Path.GetTempPath(), $"wf_combo_verify_{Guid.NewGuid():N}");
        var metadataFiles = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "manifest.sii",
            "description.txt",
            "ATTRIBUTION.txt",
        };

        try
        {
            Directory.CreateDirectory(tmpMerged);
            var extractRootFull = Path.GetFullPath(tmpMerged);
            if (!extractRootFull.EndsWith(Path.DirectorySeparatorChar)) extractRootFull += Path.DirectorySeparatorChar;

            var ownedPaths = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var pathCmp = OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
            var ownedSectors = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var partDefinedPorts = new List<(int PartIndex, string Label, HashSet<string> Ports)>();
            var bomFiles = new List<string>();
            var totalExpanded = 0L;
            var totalEntries = 0;
            // v0.16.0: Scale combo extraction ceilings proportionally across multi-GB 1:19 Earth combos
            // (up to 64 GB total across 34+ packs) while enforcing strict per-entry (256 MiB) AND
            // independent per-archive (4 GB) zip-bomb ceilings in BOTH extraction passes (P1-08)!
            var (maxTotalEntries, maxSingleEntryBytes, maxSingleArchiveBytes, maxTotalExpandedBytes) =
                limitsOverride ?? ComputeAtlasComboExtractionLimits(partScsPaths.Count);

            bool ExtractEntryBounded(
                ZipArchiveEntry entry,
                string normalizedRel,
                string rootDir,
                string rootFullWithSep,
                string label,
                bool checkBom,
                ref long archiveExpandedCounter,
                ref long expandedCounter)
            {
                var destPath = Path.GetFullPath(Path.Combine(rootDir, Path.Combine(normalizedRel.Split('/'))));
                if (!destPath.StartsWith(rootFullWithSep, pathCmp))
                {
                    l1Errors.Add($"Unsafe archive entry path '{normalizedRel}' in '{label}'");
                    return false;
                }
                Directory.CreateDirectory(Path.GetDirectoryName(destPath)!);
                using var es = entry.Open();
                using var fs = new FileStream(destPath, FileMode.Create, FileAccess.Write, FileShare.None);
                var buf = new byte[81920];
                var firstRead = true;
                var entryExpanded = 0L;
                int n;
                while ((n = es.Read(buf, 0, buf.Length)) > 0)
                {
                    if (firstRead && checkBom)
                    {
                        firstRead = false;
                        if ((normalizedRel.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                                || normalizedRel.EndsWith(".sui", StringComparison.OrdinalIgnoreCase))
                            && n >= 3 && buf[0] == 0xEF && buf[1] == 0xBB && buf[2] == 0xBF)
                        {
                            bomFiles.Add($"{label}:{normalizedRel}");
                        }
                    }
                    entryExpanded += n;
                    if (entryExpanded > maxSingleEntryBytes)
                    {
                        l1Errors.Add($"Archive entry '{normalizedRel}' in '{label}' exceeded single-entry safety limit ({maxSingleEntryBytes} bytes)");
                        return false;
                    }
                    archiveExpandedCounter += n;
                    if (archiveExpandedCounter > maxSingleArchiveBytes)
                    {
                        l1Errors.Add($"Archive '{label}' expanded bytes exceeded per-archive safety ceiling ({maxSingleArchiveBytes} bytes)");
                        return false;
                    }
                    expandedCounter += n;
                    if (expandedCounter > maxTotalExpandedBytes)
                    {
                        l1Errors.Add($"Expanded combo archive bytes exceeded aggregate verification ceiling ({maxTotalExpandedBytes} bytes)");
                        return false;
                    }
                    fs.Write(buf, 0, n);
                }
                return true;
            }

            void ExtractArchiveIntoMerged(string archivePath, string label, bool isCore, int partIndex = -1)
            {
                using var archive = ZipFile.OpenRead(archivePath);
                var hasManifest = false;
                var hasMbd = false;
                var sectorCount = 0;
                var archiveExpanded = 0L;
                var portsForArchive = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                var perArchivePaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                foreach (var entry in archive.Entries)
                {
                    if (string.IsNullOrEmpty(entry.Name)) continue;
                    var rel = NormalizeSafeZipRelPath(entry.FullName);
                    if (rel is null)
                    {
                        l1Errors.Add($"Unsafe or malformed archive entry path '{entry.FullName}' in '{label}'");
                        return;
                    }
                    // P3-P2-03: Reject duplicate entries (including duplicate manifest.sii) within the SAME archive!
                    if (!perArchivePaths.Add(rel))
                    {
                        l1Errors.Add($"Duplicate archive entry '{rel}' inside '{label}'");
                        return;
                    }
                    totalEntries++;
                    if (totalEntries > maxTotalEntries)
                    {
                        l1Errors.Add($"Combo entry count exceeded safety limit ({maxTotalEntries})");
                        return;
                    }
                    allEntries.Add($"{label}:{rel}");
                    if (rel.Equals("manifest.sii", StringComparison.OrdinalIgnoreCase)) hasManifest = true;
                    if (rel.Equals($"map/{atlasWorldName}.mbd", StringComparison.OrdinalIgnoreCase)) hasMbd = true;
                    if (rel.StartsWith("def/ferry/", StringComparison.OrdinalIgnoreCase)
                        && rel.EndsWith(".sui", StringComparison.OrdinalIgnoreCase)
                        && rel.Count(c => c == '/') == 2)
                    {
                        portsForArchive.Add(Path.GetFileNameWithoutExtension(rel));
                    }
                    if (rel.StartsWith($"map/{atlasWorldName}/sec", StringComparison.OrdinalIgnoreCase)
                        && rel.EndsWith(".base", StringComparison.OrdinalIgnoreCase))
                    {
                        sectorCount++;
                        var secName = Path.GetFileNameWithoutExtension(rel);
                        if (!ownedSectors.TryAdd(secName, label))
                        {
                            l1Errors.Add($"Overlapping sector '{secName}' owned by both '{ownedSectors[secName]}' and '{label}'");
                        }
                    }

                    if (!metadataFiles.Contains(rel))
                    {
                        if (!ownedPaths.TryAdd(rel, label))
                        {
                            l1Errors.Add($"Colliding archive path '{rel}' present in both '{ownedPaths[rel]}' and '{label}'");
                        }
                    }

                    if (!ExtractEntryBounded(entry, rel, tmpMerged, extractRootFull, label, checkBom: true, ref archiveExpanded, ref totalExpanded))
                    {
                        return;
                    }
                }

                if (!hasManifest) l1Errors.Add($"Archive '{label}' missing manifest.sii");
                if (isCore)
                {
                    if (!hasMbd) l1Errors.Add($"Core archive '{label}' missing map/{atlasWorldName}.mbd");
                    if (sectorCount > 0) l1Errors.Add($"Core archive '{label}' must not contain map sector files (found {sectorCount})");
                }
                else
                {
                    if (hasMbd) l1Errors.Add($"Part archive '{label}' must not contain map/{atlasWorldName}.mbd (owned by Core)");
                    if (sectorCount == 0) l1Errors.Add($"Part archive '{label}' contains 0 map sectors for '{atlasWorldName}'");
                    partDefinedPorts.Add((partIndex, label, portsForArchive));
                }
            }

            ExtractArchiveIntoMerged(coreScsPath, Path.GetFileName(coreScsPath), isCore: true);
            for (var pi = 0; pi < partScsPaths.Count && l1Errors.Count == 0; pi++)
            {
                var partPath = partScsPaths[pi];
                ExtractArchiveIntoMerged(partPath, Path.GetFileName(partPath), isCore: false, partIndex: pi);
            }

            if (bomFiles.Count > 0)
            {
                l1Errors.Add($"UTF-8 BOM detected in SII/SUI files: {string.Join(", ", bomFiles.Take(5))}");
            }

            metrics["total_sectors"] = ownedSectors.Count;
            metrics["total_archive_entries"] = totalEntries;

            // Verify zero duplicate 64-bit MapItem/Node UIDs across separate Part archives (using same bounded extractor!)
            if (l1Errors.Count == 0 && partScsPaths.Count >= 2)
            {
                var coreMbdBytes = File.ReadAllBytes(Path.Combine(tmpMerged, "map", $"{atlasWorldName}.mbd"));
                var seenItemUids = new Dictionary<ulong, string>();
                var seenNodeUids = new Dictionary<ulong, string>();
                var uidPassExpanded = 0L;
                foreach (var partPath in partScsPaths)
                {
                    var pLabel = Path.GetFileName(partPath);
                    var pTmp = Path.Combine(Path.GetTempPath(), $"wf_uidcheck_{Guid.NewGuid():N}");
                    try
                    {
                        var pMapDir = Path.Combine(pTmp, "map");
                        Directory.CreateDirectory(pMapDir);
                        File.WriteAllBytes(Path.Combine(pMapDir, $"{atlasWorldName}.mbd"), coreMbdBytes);
                        var pTmpRoot = Path.GetFullPath(pTmp);
                        if (!pTmpRoot.EndsWith(Path.DirectorySeparatorChar)) pTmpRoot += Path.DirectorySeparatorChar;
                        var pArchiveExpanded = 0L;
                        using (var pArch = ZipFile.OpenRead(partPath))
                        {
                            foreach (var e in pArch.Entries)
                            {
                                if (string.IsNullOrEmpty(e.Name)) continue;
                                var rel = NormalizeSafeZipRelPath(e.FullName);
                                if (rel is null)
                                {
                                    l1Errors.Add($"Unsafe sector entry path '{e.FullName}' in '{pLabel}'");
                                    break;
                                }
                                if (!rel.StartsWith($"map/{atlasWorldName}/", StringComparison.OrdinalIgnoreCase))
                                    continue;
                                if (!ExtractEntryBounded(e, rel, pTmp, pTmpRoot, pLabel, checkBom: false, ref pArchiveExpanded, ref uidPassExpanded))
                                    break;
                            }
                        }
                        if (l1Errors.Count > 0) break;
                        var pMap = Map.Open(Path.Combine(pMapDir, $"{atlasWorldName}.mbd"));
                        var dupItems = 0;
                        var dupNodes = 0;
                        foreach (var uid in pMap.MapItems.Keys)
                        {
                            if (!seenItemUids.TryAdd(uid, pLabel)) dupItems++;
                        }
                        foreach (var uid in pMap.Nodes.Keys)
                        {
                            if (!seenNodeUids.TryAdd(uid, pLabel)) dupNodes++;
                        }
                        if (dupItems > 0 || dupNodes > 0)
                        {
                            l2Errors.Add($"UID collision in '{pLabel}': {dupItems} duplicate MapItem UID(s), {dupNodes} duplicate Node UID(s)");
                        }
                    }
                    finally
                    {
                        if (Directory.Exists(pTmp))
                        {
                            try { Directory.Delete(pTmp, recursive: true); } catch { }
                        }
                    }
                }
                metrics["unique_item_uids"] = seenItemUids.Count;
                metrics["unique_node_uids"] = seenNodeUids.Count;
            }

            if (l1Errors.Count == 0)
            {
                ValidateSerializedMapAndDefs(tmpMerged, atlasWorldName, l2Errors, warnings, metrics, target);

                // P1-08: Verify EVERY part contributes a gateway ferry port, real-game exports place
                // an actual in-world Ferry item for every part, and multi-part ferry graphs are connected!
                var garageCount = metrics.TryGetValue("garage_item_count", out var gcObj) && gcObj is int gci ? gci : 0;
                var ferryCount = metrics.TryGetValue("ferry_item_count", out var fcObj) && fcObj is int fci ? fci : 0;
                var inWorldFerryPorts = metrics.TryGetValue("ferry_item_ports", out var fpObj) && fpObj is IEnumerable<string> fps
                    ? new HashSet<string>(fps, StringComparer.OrdinalIgnoreCase)
                    : new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                metrics["ferry_mode"] = garageCount > 0 ? "real" : "synthetic_headless";

                foreach (var (_, pLabel, ports) in partDefinedPorts)
                {
                    if (ports.Count == 0)
                    {
                        l2Errors.Add($"Atlas part '{pLabel}' defines no gateway ferry port (def/ferry/*.sui); part is unreachable from other regions");
                    }
                    else if (garageCount > 0 && !ports.Any(inWorldFerryPorts.Contains))
                    {
                        l2Errors.Add($"Real-game Atlas part '{pLabel}' has no placed in-world Ferry item matching its port(s) ({string.Join(", ", ports)})");
                    }
                }

                if (partScsPaths.Count >= 2)
                {
                    // Build ferry connection adjacency graph across def/ferry/connection/*.sii
                    var adj = new Dictionary<string, HashSet<string>>(StringComparer.OrdinalIgnoreCase);
                    var connDir = Path.Combine(tmpMerged, "def", "ferry", "connection");
                    if (Directory.Exists(connDir))
                    {
                        foreach (var cf in Directory.GetFiles(connDir, "*.sii"))
                        {
                            var txt = File.ReadAllText(cf);
                            var m = FerryConnUnitRegex.Match(txt);
                            if (!m.Success) continue;
                            var segs = m.Groups[1].Value.Split('.');
                            if (segs.Length == 3 && string.Equals(segs[0], "conn", StringComparison.OrdinalIgnoreCase))
                            {
                                // P3-P1-03: In real-game mode, ONLY placed in-world Ferry items may participate
                                // in ferry connections — unplaced intermediate .sui stubs cannot bridge parts!
                                if (garageCount > 0
                                    && (!inWorldFerryPorts.Contains(segs[1]) || !inWorldFerryPorts.Contains(segs[2])))
                                {
                                    l2Errors.Add($"Real-game ferry connection '{segs[1]} -> {segs[2]}' references unplaced ferry port(s)");
                                    continue;
                                }
                                if (!adj.TryGetValue(segs[1], out var set)) adj[segs[1]] = set = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                                set.Add(segs[2]);
                            }
                        }
                    }

                    var allPartReps = partDefinedPorts
                        .Select(entry =>
                        {
                            // NEW-P1-07 & P4-P1-02: Key each supplied part unambiguously by its part index,
                            // and in real-game mode bind endpoints strictly to PLACED in-world Ferry items!
                            var effective = garageCount > 0
                                ? entry.Ports.Where(inWorldFerryPorts.Contains).ToHashSet(StringComparer.OrdinalIgnoreCase)
                                : entry.Ports;
                            return (entry.PartIndex, Part: entry.Label, Ports: effective);
                        })
                        .Where(pr => pr.Ports.Count > 0)
                        .ToList();
                    if (partDefinedPorts.Count == partScsPaths.Count
                        && allPartReps.Count == partScsPaths.Count
                        && allPartReps.Count >= 2)
                    {
                        // NEW-P1-07: Enforce STRONG (bidirectional) connectivity across ALL parts:
                        // every part must be able to reach EVERY other part AND return!
                        var asymmetricParts = new List<string>();
                        for (var startIdx = 0; startIdx < allPartReps.Count; startIdx++)
                        {
                            var visitedPorts = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                            var q = new Queue<string>();
                            foreach (var p0 in allPartReps[startIdx].Ports)
                            {
                                if (visitedPorts.Add(p0)) q.Enqueue(p0);
                            }
                            while (q.Count > 0)
                            {
                                var curPort = q.Dequeue();
                                if (adj.TryGetValue(curPort, out var nbs))
                                {
                                    foreach (var nb in nbs)
                                    {
                                        if (visitedPorts.Add(nb)) q.Enqueue(nb);
                                    }
                                }
                            }
                            var unreachableFromStart = allPartReps
                                .Where(pr => !pr.Ports.Any(visitedPorts.Contains))
                                .Select(pr => pr.Part)
                                .ToList();
                            if (unreachableFromStart.Count > 0)
                            {
                                asymmetricParts.Add(
                                    $"{allPartReps[startIdx].Part} cannot reach [{string.Join(", ", unreachableFromStart)}]");
                            }
                        }
                        if (asymmetricParts.Count > 0)
                        {
                            l2Errors.Add($"Cross-part ferry graph is not strongly connected (missing outbound/return route): {string.Join("; ", asymmetricParts)}");
                        }
                        metrics["cross_part_ferry_connected"] = asymmetricParts.Count == 0;
                    }
                    else
                    {
                        metrics["cross_part_ferry_connected"] = false;
                        l2Errors.Add(
                            $"Cross-part ferry connectivity could not be verified across all {partScsPaths.Count} part(s) (only {allPartReps.Count} part(s) have valid ferry ports)");
                    }

                    if (garageCount > 0 && ferryCount < partScsPaths.Count)
                    {
                        l2Errors.Add($"Real-game combo has {ferryCount} in-world Ferry item(s) across {partScsPaths.Count} parts (expected >= {partScsPaths.Count})");
                    }
                }
            }
        }
        finally
        {
            if (Directory.Exists(tmpMerged))
            {
                try { Directory.Delete(tmpMerged, recursive: true); } catch { }
            }
        }

        var l1Pass = l1Errors.Count == 0;
        var l2Pass = l1Pass && l2Errors.Count == 0;
        var allErrors = l1Errors.Concat(l2Errors).ToList();
        var l1Detail = l1Pass
            ? $"Core + {partScsPaths.Count} part(s) have 100% disjoint paths & {metrics.GetValueOrDefault("total_sectors", 0)} non-overlapping sectors"
            : string.Join("; ", l1Errors);
        var l2Detail = l1Pass
            ? (l2Pass ? BuildLevel2PassSummary(metrics) : string.Join("; ", l2Errors))
            : "Blocked by archive integrity failure";
        var report = BuildStaticReport(l1Pass, l2Pass, l1Detail, l2Detail, allErrors, warnings, metrics);
        var msg = l2Pass
            ? $"Verified 1:19 Global Atlas combo ({partScsPaths.Count} parts, {metrics.GetValueOrDefault("total_sectors", 0)} sectors, 0 collisions, 0 errors)"
            : $"Atlas combo verification failed ({allErrors.Count} error(s)): {string.Join("; ", allErrors.Take(4))}";
        return new VerifyResult(l2Pass, msg, allEntries, report);
    }

    /// <summary>
    /// Validates an ETS2/ATS native `-edit` or `-preview` game.log.txt against a complete
    /// Multi-Part 1:19 Global Atlas combo (Core + all active Part `.scs` archives).
    /// Enforces exact per-archive package_name & package_version binding before `/map/{atlasWorldName}.mbd`
    /// load within the same ETS2 launch session, requires BOTH base-sector & full-map completion markers,
    /// and applies strict error classification.
    /// </summary>
    public static VerifyResult VerifyComboGameLog(
        string logPath,
        string coreScsPath,
        IReadOnlyList<string> partScsPaths,
        string atlasWorldName,
        string gameTarget = "ets2")
    {
        var baseVerify = VerifyAtlasCombo(coreScsPath, partScsPaths, atlasWorldName, gameTarget);
        if (!baseVerify.Valid)
        {
            return baseVerify;
        }
        const long MaxLogBytes = 16L * 1024L * 1024L;
        if (!File.Exists(logPath))
        {
            return new VerifyResult(false, $"ETS2/ATS log file not found: {logPath}", baseVerify.Entries, baseVerify.Validation);
        }
        var logInfo = new FileInfo(logPath);
        if (logInfo.Length > MaxLogBytes)
        {
            return new VerifyResult(false, $"ETS2/ATS log file exceeds 16 MiB limit ({logInfo.Length} bytes)", baseVerify.Entries, baseVerify.Validation);
        }

        var expectedPkgs = new List<(string ModName, string PkgVer)>();
        var baseErrors = baseVerify.Validation?.Errors ?? [];
        var baseWarnings = baseVerify.Validation?.Warnings ?? [];
        var baseMetrics = baseVerify.Validation?.Metrics ?? [];
        var errors = new List<string>();
        foreach (var scs in new[] { coreScsPath }.Concat(partScsPaths))
        {
            var modPkg = Path.GetFileNameWithoutExtension(scs);
            var pkgVer = ReadPackageVersionFromArchive(scs) ?? "";
            if (string.IsNullOrWhiteSpace(pkgVer) || !Regex.IsMatch(pkgVer, @"-wf\.[0-9a-f]{8,}$", RegexOptions.IgnoreCase))
            {
                errors.Add($"Archive '{modPkg}' is missing a valid per-export WorldForge build tag (-wf.<hex>)");
            }
            expectedPkgs.Add((modPkg, pkgVer));
        }

        var lines = ReadAllLinesShared(logPath, MaxLogBytes);
        var warnings = new List<string>(baseWarnings);
        var metrics = new Dictionary<string, object>(baseMetrics);

        // Partition multi-run logs into distinct launch sessions (matching single-mod VerifyGameLog rigor)
        var sessions = new List<List<string>>();
        var cur = new List<string>();
        var curSawCmd = false;
        var curSawMap = false;
        foreach (var raw in lines)
        {
            var isHeader = raw.Contains("************ : log created on :", StringComparison.OrdinalIgnoreCase);
            var isCmd = raw.Contains("Command line:", StringComparison.OrdinalIgnoreCase);
            if (cur.Count > 0 && (isHeader || (isCmd && (curSawCmd || curSawMap))))
            {
                sessions.Add(cur);
                cur = [];
                curSawCmd = false;
                curSawMap = false;
            }
            cur.Add(raw);
            if (isCmd) curSawCmd = true;
            if (raw.Contains("Map '/map/", StringComparison.OrdinalIgnoreCase)) curSawMap = true;
        }
        if (cur.Count > 0) sessions.Add(cur);
        if (sessions.Count == 0) sessions.Add([]);

        // P4-P1-01: Keep explicit Atlas-target command recognition separate from generic -edit/-preview mode!
        // Accepts quoted or unquoted bare identifiers AND /map/<world>[.mbd] paths, requiring an explicit match
        // for command-only relevance so `-preview "wf_earth19"` is recognized while `-edit other_map` is ignored.
        var escWorld = Regex.Escape(atlasWorldName);
        var targetArgPattern = $@"(?:""(?:/map/)?{escWorld}(?:\.mbd)?""|(?:/map/)?{escWorld}(?:\.mbd)?)(?=\s|$)";
        var editorTargetFlagRx = new Regex($@"(?:^|\s)-edit\s+{targetArgPattern}", RegexOptions.IgnoreCase);
        var previewTargetFlagRx = new Regex($@"(?:^|\s)-preview\s+{targetArgPattern}", RegexOptions.IgnoreCase);
        var genericEditorFlagRx = new Regex(@"(?:^|\s)-edit(?=\s|$)", RegexOptions.IgnoreCase);
        var genericPreviewFlagRx = new Regex(@"(?:^|\s)-preview(?=\s|$)", RegexOptions.IgnoreCase);
        // P1-07 & NEW-P1-06: Exact delimiter-terminated package_name + version extraction
        // (no \b backtracking off trailing punctuation like 'pkg!'!)
        var activeLocalModRx = new Regex(
            @"\[mods\]\s+Active\s+local\s+mod\s+([^\s\(\),]+)(?=[\s\(]).*?\bversion:\s*([^\s,\)\]]+)(?=[\s,\)\]]|$)",
            RegexOptions.IgnoreCase);
        var mountedModRx = new Regex(
            @"\[mod_package_manager\].*?\bpackage_name:\s*([^\s,\)\]]+)(?=[\s,\)\]]|$).*?\bversion:\s*([^\s,\)\]]+)(?=[\s,\)\]]|$)",
            RegexOptions.IgnoreCase);

        var expectedPkgNameSet = expectedPkgs
            .Select(ep => ep.ModName)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
        var sawRelevantSession = false;
        var finalLatestVer = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var finalConflictingPkgs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var finalMapStarted = false;
        var finalSectorsLoaded = false;
        var finalMapLoaded = false;
        var finalIsEditor = false;
        var finalRawErrors = 0;
        var finalModErrors = new List<string>();
        var finalBaseWarnings = new List<string>();

        foreach (var sLines in sessions)
        {
            var cmdTargetEditor = false;
            var cmdAnyEditor = false;
            var hasEditorTag = false;
            var cmdTargetPreview = false;
            var cmdAnyPreview = false;
            var hasPreviewTag = false;
            foreach (var raw in sLines)
            {
                if (raw.Contains("Command line:", StringComparison.OrdinalIgnoreCase))
                {
                    if (editorTargetFlagRx.IsMatch(raw)) cmdTargetEditor = true;
                    if (genericEditorFlagRx.IsMatch(raw)) cmdAnyEditor = true;
                    if (previewTargetFlagRx.IsMatch(raw)) cmdTargetPreview = true;
                    if (genericPreviewFlagRx.IsMatch(raw)) cmdAnyPreview = true;
                }
                if (raw.Contains("[editor]", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Opening content browser", StringComparison.OrdinalIgnoreCase))
                    hasEditorTag = true;
                if (raw.Contains("/def/initial_save/preview/", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("preview_profiles", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Profile type: Preview", StringComparison.OrdinalIgnoreCase))
                    hasPreviewTag = true;
            }
            var isEditorCand = (cmdAnyEditor || hasEditorTag) && !cmdAnyPreview && !hasPreviewTag;

            var latestVerSoFar = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var distinctVersSoFar = new Dictionary<string, HashSet<string>>(StringComparer.OrdinalIgnoreCase);
            var latestVerBeforeLoad = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var conflictingBeforeLoad = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var targetActive = false;
            var started = false;
            var sectorsLoaded = false;
            var mapLoaded = false;
            var anyMapStarted = false;
            var preMapRaw = 0;
            var preMapModErrs = new List<string>();
            var preMapWarns = new List<string>();
            var sRaw = 0;
            var sModErrs = new List<string>();
            var sWarns = new List<string>();

            void RecordActivation(string pkg, string ver)
            {
                if (string.IsNullOrWhiteSpace(pkg) || string.IsNullOrWhiteSpace(ver)) return;
                latestVerSoFar[pkg] = ver;
                if (!distinctVersSoFar.TryGetValue(pkg, out var set))
                    distinctVersSoFar[pkg] = set = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                set.Add(ver);
            }

            foreach (var raw in sLines)
            {
                var mMounted = mountedModRx.Match(raw);
                if (mMounted.Success)
                {
                    RecordActivation(mMounted.Groups[1].Value.Trim(), mMounted.Groups[2].Value.Trim());
                    continue;
                }
                var mActive = activeLocalModRx.Match(raw);
                if (mActive.Success)
                {
                    RecordActivation(mActive.Groups[1].Value.Trim(), mActive.Groups[2].Value.Trim());
                    continue;
                }

                if (raw.Contains($"Map '/map/{atlasWorldName}.mbd' loading started", StringComparison.OrdinalIgnoreCase))
                {
                    targetActive = true;
                    started = true;
                    anyMapStarted = true;
                    latestVerBeforeLoad = new Dictionary<string, string>(latestVerSoFar, StringComparer.OrdinalIgnoreCase);
                    conflictingBeforeLoad = new HashSet<string>(
                        distinctVersSoFar.Where(kv => kv.Value.Count > 1).Select(kv => kv.Key),
                        StringComparer.OrdinalIgnoreCase);
                    sectorsLoaded = false;
                    mapLoaded = false;
                    sRaw = preMapRaw;
                    sModErrs = [.. preMapModErrs];
                    sWarns = [.. preMapWarns];
                    continue;
                }
                if (raw.Contains("Map '/map/", StringComparison.OrdinalIgnoreCase)
                    && raw.Contains("loading started", StringComparison.OrdinalIgnoreCase))
                {
                    targetActive = false;
                    anyMapStarted = true;
                    continue;
                }

                if (targetActive)
                {
                    if (raw.Contains("Map base sectors successfully loaded", StringComparison.OrdinalIgnoreCase))
                        sectorsLoaded = true;
                    if (raw.Contains("Map loaded", StringComparison.OrdinalIgnoreCase)
                        || raw.Contains("Map successfully loaded", StringComparison.OrdinalIgnoreCase))
                        mapLoaded = true;
                    if (raw.Contains("Economy reset - company mismatch", StringComparison.OrdinalIgnoreCase))
                    {
                        if (cmdAnyPreview || hasPreviewTag)
                            sWarns.Add(TrimLogLine(raw) + " (initial standalone economy boot)");
                        else
                            sModErrs.Add(TrimLogLine(raw));
                        continue;
                    }
                    if (raw.Contains("<ERROR>", StringComparison.OrdinalIgnoreCase))
                    {
                        sRaw++;
                        if (IsKnownBaseGameOrPreviewNoise(raw)
                            || (isEditorCand && IsKnownEditorStartupNotice(raw, atlasWorldName)))
                            sWarns.Add(TrimLogLine(raw));
                        else
                            sModErrs.Add(TrimLogLine(raw));
                    }
                }
                else if (!anyMapStarted && raw.Contains("<ERROR>", StringComparison.OrdinalIgnoreCase))
                {
                    preMapRaw++;
                    if (IsKnownBaseGameOrPreviewNoise(raw)
                        || (isEditorCand && IsKnownEditorStartupNotice(raw, atlasWorldName)))
                        preMapWarns.Add(TrimLogLine(raw));
                    else
                        preMapModErrs.Add(TrimLogLine(raw));
                }
            }

            var effLatest = started ? latestVerBeforeLoad : latestVerSoFar;
            var effConflicts = started
                ? conflictingBeforeLoad
                : new HashSet<string>(distinctVersSoFar.Where(kv => kv.Value.Count > 1).Select(kv => kv.Key), StringComparer.OrdinalIgnoreCase);
            var matchedCount = expectedPkgs.Count(ep =>
                !string.IsNullOrWhiteSpace(ep.PkgVer)
                && !effConflicts.Contains(ep.ModName)
                && effLatest.TryGetValue(ep.ModName, out var obs)
                && string.Equals(obs, ep.PkgVer, StringComparison.OrdinalIgnoreCase));
            // P3-P1-02 & P4-P1-01: Bind validation strictly to the LATEST relevant launch session targeting
            // this Atlas (explicit -edit/-preview targeting this exact world, map-start, or Atlas package mount).
            var isRelevantSession =
                started
                || cmdTargetEditor
                || cmdTargetPreview
                || matchedCount > 0
                || latestVerSoFar.Keys.Any(expectedPkgNameSet.Contains);
            if (isRelevantSession || !sawRelevantSession)
            {
                if (isRelevantSession) sawRelevantSession = true;
                finalLatestVer = effLatest;
                finalConflictingPkgs = effConflicts;
                finalMapStarted = started;
                finalSectorsLoaded = sectorsLoaded;
                finalMapLoaded = mapLoaded;
                finalIsEditor = isEditorCand;
                finalRawErrors = started ? sRaw : preMapRaw;
                finalModErrors = started ? sModErrs : preMapModErrs;
                finalBaseWarnings = started ? sWarns : preMapWarns;
            }
        }

        var verifiedMountedCount = 0;
        foreach (var (modPkg, pkgVer) in expectedPkgs)
        {
            if (finalConflictingPkgs.Contains(modPkg))
            {
                errors.Add($"Ambiguous launch session mounted multiple versions of '{modPkg}' before loading '/map/{atlasWorldName}.mbd'");
            }
            else if (!finalLatestVer.TryGetValue(modPkg, out var obsVer)
                || !string.Equals(obsVer, pkgVer, StringComparison.OrdinalIgnoreCase))
            {
                errors.Add($"Archive '{modPkg}' (expected exact version '{pkgVer}', observed '{obsVer ?? "none"}') was not mounted before loading '/map/{atlasWorldName}.mbd'");
            }
            else
            {
                verifiedMountedCount++;
            }
        }
        // P1-06: Require BOTH sector load AND full map load completion (matching single-map VerifyGameLog!)
        if (!finalMapStarted || !finalSectorsLoaded || !finalMapLoaded)
        {
            errors.Add($"ETS2 log did not confirm complete load of '/map/{atlasWorldName}.mbd' (started={finalMapStarted}, sectors={finalSectorsLoaded}, mapLoaded={finalMapLoaded})");
        }
        if (finalModErrors.Count > 0)
        {
            errors.Add($"ETS2 reported {finalModErrors.Count} mod error(s): {string.Join(" | ", finalModErrors.Take(3))}");
        }

        warnings.AddRange(finalBaseWarnings.Take(20));
        var passed = baseVerify.Valid && errors.Count == 0;
        metrics["ets2_raw_error_count"] = finalRawErrors;
        metrics["ets2_mod_error_count"] = finalModErrors.Count;
        metrics["mounted_combo_archives"] = verifiedMountedCount;
        metrics["expected_combo_archives"] = expectedPkgs.Count;
        metrics["is_editor_session"] = finalIsEditor;

        var levels = new List<ValidationLevelResult>(baseVerify.Validation?.Levels ?? []);
        var engineIdx = levels.FindIndex(l => l.Id == "ets2_engine_load");
        var engineLevel = new ValidationLevelResult(
            "ets2_engine_load",
            "3. ETS2 Engine Load",
            passed ? "passed" : "failed",
            passed
                ? $"ETS2 loaded '/map/{atlasWorldName}.mbd' across {verifiedMountedCount}/{expectedPkgs.Count} archives with 0 mod errors"
                : string.Join("; ", errors));
        if (engineIdx >= 0) levels[engineIdx] = engineLevel; else levels.Add(engineLevel);

        if (finalIsEditor)
        {
            var edIdx = levels.FindIndex(l => l.Id == "ets2_editor_validation");
            var edLevel = new ValidationLevelResult(
                "ets2_editor_validation",
                "4. Native ETS2 Editor Validation",
                passed ? "passed" : "failed",
                passed
                    ? $"Native ETS2 Map Editor (-edit {atlasWorldName}) verified {verifiedMountedCount}/{expectedPkgs.Count} archives with 0 mod errors ({finalRawErrors} raw)"
                    : string.Join("; ", errors));
            if (edIdx >= 0) levels[edIdx] = edLevel; else levels.Add(edLevel);
        }

        var report = new ValidationReport(
            passed ? (finalIsEditor ? "editor_validated" : "preview_loaded") : "failed",
            false,
            levels,
            baseErrors.Concat(errors).ToList(),
            warnings,
            metrics);
        var msg = passed
            ? $"ETS2 {(finalIsEditor ? "editor" : "engine")} validated 1:19 Global Atlas '/map/{atlasWorldName}.mbd' ({verifiedMountedCount}/{expectedPkgs.Count} archives, 0 mod errors, {finalRawErrors} raw)"
            : $"ETS2 combo log validation failed: {string.Join("; ", errors)}";
        return new VerifyResult(passed, msg, baseVerify.Entries, report);
    }

    private static string? ReadPackageVersionFromArchive(string scsPath)
    {
        const int MaxManifestBytes = 64 * 1024;
        try
        {
            using var arch = ZipFile.OpenRead(scsPath);
            // P3-P2-03: Require strictly ONE normalized manifest.sii entry (reject ambiguous duplicate manifests!)
            ZipArchiveEntry? entry = null;
            foreach (var e in arch.Entries)
            {
                if (string.IsNullOrEmpty(e.Name)) continue;
                var rel = NormalizeSafeZipRelPath(e.FullName);
                if (rel is not null && rel.Equals("manifest.sii", StringComparison.OrdinalIgnoreCase))
                {
                    if (entry is not null) return null;
                    entry = e;
                }
            }
            if (entry is null) return null;
            using var stream = entry.Open();
            var buf = new byte[MaxManifestBytes + 1];
            var total = 0;
            while (total < buf.Length)
            {
                var n = stream.Read(buf, total, buf.Length - total);
                if (n <= 0) break;
                total += n;
            }
            if (total > MaxManifestBytes) return null;
            var txt = Encoding.UTF8.GetString(buf, 0, total);
            var m = ManifestPackageVersionRegex.Match(txt);
            return m.Success ? m.Groups[1].Value : null;
        }
        catch
        {
            return null;
        }
    }

    /// <summary>
    /// Export-bound runtime log validator: verifies that an ETS2/ATS <c>game.log.txt</c> or
    /// <c>editor.log.txt</c> explicitly mounted the EXACT <c>package_version</c> embedded in the
    /// current archive's <c>manifest.sii</c>, separates Engine Load from Native Editor Validation
    /// (<c>-edit</c>) and Career Playability, and merges per-archive session evidence in
    /// <c>.scs.meta.json</c> so failed editor checks are never erased by subsequent preview runs.
    /// </summary>
    public static VerifyResult VerifyGameLog(
        string logPath,
        string outDir,
        string modName,
        string gameTarget = "ets2",
        bool driveDeliveryPassed = false,
        bool saveReloadPassed = false)
    {
        var baseVerify = VerifyInternal(outDir, modName, gameTarget, persistToMeta: false);
        var target = GameProbe.NormalizeGameTarget(gameTarget);
        var scsPath = Path.Combine(outDir, $"{modName}_{target}.scs");
        var metaPath = Path.Combine(outDir, $"{modName}_{target}.scs.meta.json");

        const long MaxLogBytes = 16L * 1024L * 1024L;
        if (!File.Exists(logPath))
        {
            return new VerifyResult(false, $"ETS2/ATS log file not found: {logPath}", baseVerify.Entries, baseVerify.Validation);
        }
        var logInfo = new FileInfo(logPath);
        if (logInfo.Length > MaxLogBytes)
        {
            return new VerifyResult(false, $"ETS2/ATS log file exceeds 16 MiB limit ({logInfo.Length} bytes)", baseVerify.Entries, baseVerify.Validation);
        }

        var archiveSha = baseVerify.Validation?.Metrics.TryGetValue("archive_sha256", out var shaObj) == true
            ? shaObj?.ToString() ?? ""
            : "";
        var expectedPkgVersion = baseVerify.Validation?.Metrics.TryGetValue("package_version", out var verObj) == true
            ? verObj?.ToString() ?? ""
            : (ReadArchiveManifestPackageVersion(scsPath) ?? "");

        var lines = ReadAllLinesShared(logPath, MaxLogBytes);
        var modPkgName = $"{modName}_{target}";

        // Require a valid per-export WorldForge build tag (-wf.<hex>) on the archive manifest — never fall back to permissive matching!
        var hasValidBuildTag = !string.IsNullOrWhiteSpace(expectedPkgVersion)
            && Regex.IsMatch(expectedPkgVersion, @"-wf\.[0-9a-f]{8,}$", RegexOptions.IgnoreCase);
        if (!hasValidBuildTag)
        {
            var shortSha = archiveSha.Length >= 12 ? archiveSha[..12] : archiveSha;
            var missingTagReason = $"Archive manifest is missing a valid per-export WorldForge build tag (-wf.<hex>) for '{modPkgName}' (got '{expectedPkgVersion}', SHA-256 {shortSha}); re-export to bind runtime logs";
            SessionEvidenceStore? existingStore;
            using (var metaLock = AcquireMetaLock(metaPath))
            {
                existingStore = LoadMatchingSessionEvidence(metaPath, archiveSha, expectedPkgVersion);
            }
            var rejected = BuildMergedReport(
                baseVerify,
                existingStore,
                currentSessionType: "unbound",
                currentRawErrorCount: 0,
                currentModErrorCount: 0,
                currentNoticeCount: 0,
                expectedPkgVersion: expectedPkgVersion,
                logMountedVersion: "",
                bindingMatched: false,
                extraErrors: [missingTagReason]);
            return new VerifyResult(false, missingTagReason, baseVerify.Entries, rejected);
        }

        // Parse exact mounted package_version from ETS2/ATS activation lines (note nested parens in display_name!)
        var activeLocalModRx = new Regex(
            $@"\[mods\]\s+Active\s+local\s+mod\s+{Regex.Escape(modPkgName)}\s*\(.*?\bversion:\s*([^,\)\s]+)",
            RegexOptions.IgnoreCase);
        var mountedModRx = new Regex(
            $@"\[mod_package_manager\].*?\bpackage_name:\s*{Regex.Escape(modPkgName)}\b.*?\bversion:\s*([^,\)\s]+)",
            RegexOptions.IgnoreCase);
        var editorFlagRx = new Regex(
            $@"(?:^|\s)-edit(?:\s+(?:""?/map/)?{Regex.Escape(modName)}(?:\.mbd)?""?)?(?:\s|$)",
            RegexOptions.IgnoreCase);
        var previewFlagRx = new Regex(
            $@"(?:^|\s)-preview\s+(?:""?/map/)?{Regex.Escape(modName)}(?:\.mbd)?(?:\s|$|"")",
            RegexOptions.IgnoreCase);

        // Partition combined/appended logs into distinct ETS2/ATS launch sessions so activation, session mode,
        // target-map start, and completion MUST occur chronologically within the SAME launch session!
        var launchSessionLines = new List<List<string>>();
        var curLines = new List<string>();
        var curSawCmdLine = false;
        var curSawAnyMap = false;
        foreach (var raw in lines)
        {
            var isLogHeader = raw.Contains("************ : log created on :", StringComparison.OrdinalIgnoreCase);
            var isCmdLine = raw.Contains("Command line:", StringComparison.OrdinalIgnoreCase);
            if (curLines.Count > 0 && (isLogHeader || (isCmdLine && (curSawCmdLine || curSawAnyMap))))
            {
                launchSessionLines.Add(curLines);
                curLines = [];
                curSawCmdLine = false;
                curSawAnyMap = false;
            }
            curLines.Add(raw);
            if (isCmdLine) curSawCmdLine = true;
            if (raw.Contains("Map '/map/", StringComparison.OrdinalIgnoreCase))
            {
                curSawAnyMap = true;
            }
        }
        if (curLines.Count > 0) launchSessionLines.Add(curLines);
        if (launchSessionLines.Count == 0) launchSessionLines.Add([]);

        var parsedSessions = new List<ParsedLaunchSession>(launchSessionLines.Count);
        var allObservedVersions = new List<string>();
        foreach (var sLines in launchSessionLines)
        {
            var distinctVersions = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            string? lastVer = null;
            var modMountedSoFar = false;
            string? mountedVerBeforeTargetMap = null;
            var modMountedBeforeTargetMap = false;
            var conflictingVersionsBeforeTargetMap = false;
            var cmdLineEditor = false;
            var hasEditorTag = false;
            var cmdLinePreview = false;
            var hasPreviewTag = false;
            var hasPositiveCareer = false;
            var targetMapActive = false;
            var sTargetMapStartedEver = false;
            var anyMapStartedEver = false;
            var sSectorsLoaded = false;
            var sMapLoaded = false;
            var sessionHasAssignmentErrors = false;
            var sModErrors = new List<string>();
            var sBaseGameWarnings = new List<string>();
            var sRawErrorCount = 0;
            var preMapRawErrorCount = 0;
            var preMapErrors = new List<string>();
            var preMapWarnings = new List<string>();
            Vector3? sActorSpawn = null;
            var loadedFromInitialSave = false;
            var sLoadedUserSave = false;
            var sUserSaveLoadCompleted = false;
            var sEconomyResetAfterUserSave = false;
            var sFirstJobGenerated = false;

            // Pre-scan command line & mode markers strictly inside THIS launch session
            foreach (var raw in sLines)
            {
                if (raw.Contains("Command line:", StringComparison.OrdinalIgnoreCase))
                {
                    if (editorFlagRx.IsMatch(raw)) cmdLineEditor = true;
                    if (previewFlagRx.IsMatch(raw)) cmdLinePreview = true;
                }
                if (raw.Contains("[editor]", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Opening content browser", StringComparison.OrdinalIgnoreCase))
                {
                    hasEditorTag = true;
                }
                if (raw.Contains("/def/initial_save/preview/", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("preview_profiles", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Profile type: Preview", StringComparison.OrdinalIgnoreCase))
                {
                    hasPreviewTag = true;
                }
            }
            var isEditorCandidate = (cmdLineEditor || hasEditorTag) && !cmdLinePreview && !hasPreviewTag;

            foreach (var raw in sLines)
            {
                var mMounted = mountedModRx.Match(raw);
                if (mMounted.Success)
                {
                    var v = mMounted.Groups[1].Value.Trim();
                    lastVer = v;
                    modMountedSoFar = true;
                    if (!string.IsNullOrWhiteSpace(v))
                    {
                        distinctVersions.Add(v);
                        allObservedVersions.Add(v);
                    }
                    continue;
                }
                var mActive = activeLocalModRx.Match(raw);
                if (mActive.Success)
                {
                    var v = mActive.Groups[1].Value.Trim();
                    lastVer = v;
                    modMountedSoFar = true;
                    if (!string.IsNullOrWhiteSpace(v))
                    {
                        distinctVersions.Add(v);
                        allObservedVersions.Add(v);
                    }
                    continue;
                }
                if (raw.Contains($"[zipfs] {modPkgName}.scs:", StringComparison.OrdinalIgnoreCase)
                    || (raw.Contains($"{modPkgName}.scs", StringComparison.OrdinalIgnoreCase)
                        && raw.Contains("mounted", StringComparison.OrdinalIgnoreCase)))
                {
                    modMountedSoFar = true;
                }

                if (raw.Contains($"Map '/map/{modName}.mbd' loading started", StringComparison.OrdinalIgnoreCase))
                {
                    // Fresh target-map load inside THIS launch session: bind to the exact version mounted BEFORE load!
                    targetMapActive = true;
                    sTargetMapStartedEver = true;
                    anyMapStartedEver = true;
                    modMountedBeforeTargetMap = modMountedSoFar;
                    mountedVerBeforeTargetMap = lastVer;
                    conflictingVersionsBeforeTargetMap = distinctVersions.Count > 1;
                    sSectorsLoaded = false;
                    sMapLoaded = false;
                    sessionHasAssignmentErrors = false;
                    sActorSpawn = null;
                    loadedFromInitialSave = false;
                    sLoadedUserSave = false;
                    sUserSaveLoadCompleted = false;
                    sEconomyResetAfterUserSave = false;
                    sFirstJobGenerated = false;
                    sModErrors = [.. preMapErrors];
                    sBaseGameWarnings = [.. preMapWarnings];
                    sRawErrorCount = preMapRawErrorCount;
                    continue;
                }
                if (raw.Contains("Map '/map/", StringComparison.OrdinalIgnoreCase)
                    && raw.Contains("loading started", StringComparison.OrdinalIgnoreCase))
                {
                    targetMapActive = false;
                    anyMapStartedEver = true;
                    continue;
                }

                if (raw.Contains("Selected profile:", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("New profile selected:", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Profile type: Normal", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Profile type: PC_local", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Game save completed", StringComparison.OrdinalIgnoreCase))
                {
                    if (!cmdLinePreview && !hasPreviewTag) hasPositiveCareer = true;
                }

                if (targetMapActive)
                {
                    if (raw.Contains("Company item without company assignment", StringComparison.OrdinalIgnoreCase)
                        || raw.Contains("Garage item without city assignment", StringComparison.OrdinalIgnoreCase))
                    {
                        sessionHasAssignmentErrors = true;
                    }
                    if (raw.Contains("Map base sectors successfully loaded", StringComparison.OrdinalIgnoreCase))
                        sSectorsLoaded = true;
                    if (raw.Contains("Map loaded", StringComparison.OrdinalIgnoreCase))
                        sMapLoaded = true;
                    if (raw.Contains("Loading game state from initial save", StringComparison.OrdinalIgnoreCase))
                    {
                        loadedFromInitialSave = true;
                        if (!cmdLinePreview && !hasPreviewTag) hasPositiveCareer = true;
                    }
                    if (raw.Contains("Loading save.", StringComparison.OrdinalIgnoreCase))
                    {
                        sLoadedUserSave = true;
                        loadedFromInitialSave = false;
                        sUserSaveLoadCompleted = false;
                        if (!cmdLinePreview && !hasPreviewTag) hasPositiveCareer = true;
                    }
                    if (sLoadedUserSave && (raw.Contains("Cached navigation loaded", StringComparison.OrdinalIgnoreCase)
                        || raw.Contains("Garage update finished", StringComparison.OrdinalIgnoreCase)))
                    {
                        sUserSaveLoadCompleted = true;
                    }
                    if (raw.Contains("First job selected from:", StringComparison.OrdinalIgnoreCase))
                    {
                        sFirstJobGenerated = true;
                        if (!cmdLinePreview && !hasPreviewTag) hasPositiveCareer = true;
                    }
                    if (raw.Contains("[actor] Initialized at", StringComparison.OrdinalIgnoreCase)
                        && !cmdLinePreview && !hasPreviewTag)
                    {
                        hasPositiveCareer = true;
                    }

                    // Record the INITIAL non-zero actor spawn in this target-map session so a later recovery
                    // teleport cannot mask an airborne or off-road initial spawn!
                    var mTel = ActorTeleportRegex.Match(raw);
                    if (!sActorSpawn.HasValue && mTel.Success
                        && float.TryParse(mTel.Groups[1].Value, CultureInfo.InvariantCulture, out var tx)
                        && float.TryParse(mTel.Groups[2].Value, CultureInfo.InvariantCulture, out var ty)
                        && float.TryParse(mTel.Groups[3].Value, CultureInfo.InvariantCulture, out var tz)
                        && (MathF.Abs(tx) > 1e-3f || MathF.Abs(ty) > 1e-3f || MathF.Abs(tz) > 1e-3f))
                    {
                        sActorSpawn = new Vector3(tx, ty, tz);
                    }

                    if (raw.Contains("Economy reset - company mismatch", StringComparison.OrdinalIgnoreCase))
                    {
                        if (!sLoadedUserSave && (cmdLinePreview || hasPreviewTag || loadedFromInitialSave) && !sessionHasAssignmentErrors)
                        {
                            sBaseGameWarnings.Add(TrimLogLine(raw) + " (initial standalone economy boot)");
                        }
                        else
                        {
                            if (sLoadedUserSave) sEconomyResetAfterUserSave = true;
                            sModErrors.Add(TrimLogLine(raw));
                        }
                        continue;
                    }

                    if (raw.Contains("<ERROR>", StringComparison.OrdinalIgnoreCase))
                    {
                        sRawErrorCount++;
                        if (IsKnownBaseGameOrPreviewNoise(raw)
                            || (isEditorCandidate && IsKnownEditorStartupNotice(raw, modName)))
                        {
                            sBaseGameWarnings.Add(TrimLogLine(raw));
                        }
                        else
                        {
                            sModErrors.Add(TrimLogLine(raw));
                        }
                    }
                }
                else if (!anyMapStartedEver)
                {
                    if (raw.Contains("<ERROR>", StringComparison.OrdinalIgnoreCase))
                    {
                        preMapRawErrorCount++;
                        if (IsKnownBaseGameOrPreviewNoise(raw)
                            || (isEditorCandidate && IsKnownEditorStartupNotice(raw, modName)))
                        {
                            preMapWarnings.Add(TrimLogLine(raw));
                        }
                        else
                        {
                            preMapErrors.Add(TrimLogLine(raw));
                        }
                    }
                }
            }

            if (!sTargetMapStartedEver)
            {
                sModErrors.AddRange(preMapErrors);
                sBaseGameWarnings.AddRange(preMapWarnings);
                sRawErrorCount = preMapRawErrorCount;
            }

            var hasConflictingVersions = distinctVersions.Count > 1 || conflictingVersionsBeforeTargetMap;
            var isAmbiguous = false;
            var ambiguityReason = "";
            if (hasConflictingVersions)
            {
                isAmbiguous = true;
                ambiguityReason = $"Ambiguous launch session mounted multiple versions of '{modPkgName}': {string.Join(", ", distinctVersions)}";
            }
            else if ((cmdLineEditor || hasEditorTag) && (cmdLinePreview || hasPreviewTag))
            {
                isAmbiguous = true;
                ambiguityReason = "Ambiguous launch session mixes native editor markers (-edit/[editor]) with preview markers; cannot certify session type";
            }
            else if ((cmdLineEditor || hasEditorTag) && (sLoadedUserSave || sFirstJobGenerated))
            {
                isAmbiguous = true;
                ambiguityReason = "Ambiguous launch session mixes editor markers with career save/job events; cannot certify session type";
            }

            parsedSessions.Add(new ParsedLaunchSession(
                ModMounted: sTargetMapStartedEver ? modMountedBeforeTargetMap : modMountedSoFar,
                MountedVersion: sTargetMapStartedEver ? mountedVerBeforeTargetMap : lastVer,
                HasConflictingVersions: hasConflictingVersions,
                CmdLineEditor: cmdLineEditor,
                HasEditorTag: hasEditorTag,
                CmdLinePreview: cmdLinePreview,
                HasPreviewTag: hasPreviewTag,
                HasPositiveCareer: hasPositiveCareer,
                TargetMapStarted: sTargetMapStartedEver,
                SectorsLoaded: sSectorsLoaded,
                MapLoaded: sMapLoaded,
                ActorSpawn: sActorSpawn,
                LoadedUserSave: sLoadedUserSave,
                UserSaveLoadCompleted: sUserSaveLoadCompleted,
                EconomyResetAfterUserSave: sEconomyResetAfterUserSave,
                FirstJobGenerated: sFirstJobGenerated,
                ModErrors: sModErrors,
                BaseGameWarnings: sBaseGameWarnings,
                RawErrorCount: sRawErrorCount,
                IsAmbiguous: isAmbiguous,
                AmbiguityReason: ambiguityReason));
        }

        // Select the latest launch session bound to the current archive's exact package_version!
        var matchingSessions = parsedSessions
            .Where(s => s.ModMounted
                && !s.HasConflictingVersions
                && string.Equals(s.MountedVersion, expectedPkgVersion, StringComparison.OrdinalIgnoreCase))
            .ToList();

        if (matchingSessions.Count == 0)
        {
            var shortSha = archiveSha.Length >= 12 ? archiveSha[..12] : archiveSha;
            var lastSeenVer = allObservedVersions.LastOrDefault();
            var conflicting = parsedSessions.FirstOrDefault(s => s.HasConflictingVersions);
            var mismatchReason = conflicting is not null
                ? conflicting.AmbiguityReason
                : !string.IsNullOrWhiteSpace(lastSeenVer)
                    ? (string.Equals(lastSeenVer, expectedPkgVersion, StringComparison.OrdinalIgnoreCase)
                        ? $"Unbound session order: '{modPkgName}' version '{expectedPkgVersion}' was not mounted prior to loading '/map/{modName}.mbd' in the same launch session"
                        : $"Stale/mismatched log: log mounted '{modPkgName}' version '{lastSeenVer}', but current archive is '{expectedPkgVersion}' (SHA-256 {shortSha})")
                    : $"Unbound log: log did not report mounted package_version '{expectedPkgVersion}' for '{modPkgName}' (cannot confirm this log belongs to current archive {shortSha})";

            SessionEvidenceStore? existingStore;
            using (var metaLock = AcquireMetaLock(metaPath))
            {
                existingStore = LoadMatchingSessionEvidence(metaPath, archiveSha, expectedPkgVersion);
            }
            var rejectedReport = BuildMergedReport(
                baseVerify,
                existingStore,
                currentSessionType: "unbound",
                currentRawErrorCount: 0,
                currentModErrorCount: 0,
                currentNoticeCount: 0,
                expectedPkgVersion: expectedPkgVersion,
                logMountedVersion: lastSeenVer ?? "",
                bindingMatched: false,
                extraErrors: [mismatchReason]);

            // Never clobber valid stored session evidence for the current archive with a stale/unbound log!
            return new VerifyResult(false, mismatchReason, baseVerify.Entries, rejectedReport);
        }

        var chosen = matchingSessions[^1];
        if (chosen.IsAmbiguous)
        {
            SessionEvidenceStore? existingStore;
            using (var metaLock = AcquireMetaLock(metaPath))
            {
                existingStore = LoadMatchingSessionEvidence(metaPath, archiveSha, expectedPkgVersion);
            }
            var rejectedReport = BuildMergedReport(
                baseVerify,
                existingStore,
                currentSessionType: "ambiguous",
                currentRawErrorCount: chosen.RawErrorCount,
                currentModErrorCount: chosen.ModErrors.Count,
                currentNoticeCount: chosen.BaseGameWarnings.Count,
                expectedPkgVersion: expectedPkgVersion,
                logMountedVersion: chosen.MountedVersion ?? "",
                bindingMatched: false,
                extraErrors: [chosen.AmbiguityReason]);
            return new VerifyResult(false, chosen.AmbiguityReason, baseVerify.Entries, rejectedReport);
        }

        var logMountedVersion = chosen.MountedVersion;
        var modMounted = chosen.ModMounted;
        var targetMapStartedEver = chosen.TargetMapStarted;
        var sectorsLoaded = chosen.SectorsLoaded;
        var mapLoaded = chosen.MapLoaded;
        var actorSpawn = chosen.ActorSpawn;
        var loadedUserSave = chosen.LoadedUserSave;
        var userSaveLoadCompleted = chosen.UserSaveLoadCompleted;
        var economyResetAfterUserSave = chosen.EconomyResetAfterUserSave;
        var firstJobGenerated = chosen.FirstJobGenerated;
        var modErrors = chosen.ModErrors;
        var baseGameWarnings = chosen.BaseGameWarnings;
        var rawErrorCount = chosen.RawErrorCount;

        // Require positive evidence for editor, preview, or career; unrecognized sessions NEVER default to career!
        var sessionType = (chosen.CmdLineEditor || chosen.HasEditorTag)
            ? "editor"
            : (chosen.CmdLinePreview || chosen.HasPreviewTag)
                ? "preview"
                : chosen.HasPositiveCareer
                    ? "career"
                    : "unidentified";
        var runLoadedClean = modMounted && targetMapStartedEver && sectorsLoaded && mapLoaded && modErrors.Count == 0;

        // Compute grounded spawn check for preview/career/unidentified runs
        var spawnStatus = "unverified";
        var spawnDetail = "Vehicle spawn not observed in target map session";
        double[]? actorSpawnArr = null;
        if (actorSpawn.HasValue)
        {
            actorSpawnArr = [Math.Round(actorSpawn.Value.X, 1), Math.Round(actorSpawn.Value.Y, 1), Math.Round(actorSpawn.Value.Z, 1)];
            var surface = baseVerify.Valid ? TryFindRuntimeSurfaceInScs(scsPath, modName, actorSpawn.Value) : null;
            if (surface.HasValue)
            {
                var deltaSurfY = actorSpawn.Value.Y - surface.Value.SurfaceY;
                var maxHoriz = surface.Value.MaxAllowedHoriz;
                var minY = surface.Value.SurfaceKind == "road" ? -1.0f : -1.5f;
                var maxY = surface.Value.SurfaceKind == "road" ? 4.0f : 4.5f;
                if (surface.Value.HorizDist <= maxHoriz && deltaSurfY >= minY && deltaSurfY <= maxY)
                {
                    spawnStatus = runLoadedClean ? "passed" : "failed";
                    spawnDetail = $"Actor spawned at [{actorSpawn.Value.X:F1}; {actorSpawn.Value.Y:F1}; {actorSpawn.Value.Z:F1}] (grounded on {surface.Value.SurfaceKind}, {surface.Value.HorizDist:F1}m horiz, ΔY={deltaSurfY:+0.0;-0.0;0.0}m)";
                }
                else
                {
                    spawnStatus = "failed";
                    spawnDetail = $"Actor spawn [{actorSpawn.Value.X:F1}; {actorSpawn.Value.Y:F1}; {actorSpawn.Value.Z:F1}] is off-road or airborne (nearest {surface.Value.SurfaceKind} {surface.Value.HorizDist:F1}m horiz, ΔY={deltaSurfY:+0.0;-0.0;0.0}m)";
                }
            }
            else
            {
                spawnStatus = "unverified";
                spawnDetail = $"Actor spawned at [{actorSpawn.Value.X:F1}; {actorSpawn.Value.Y:F1}; {actorSpawn.Value.Z:F1}] (unable to resolve serialized surface for grounding check)";
            }
        }

        // Serialize read-modify-write of per-archive session evidence under a cross-process lock so concurrent
        // editor/preview/career verifications NEVER clobber each other!
        ValidationReport report;
        string? persistError = null;
        using (var metaLock = AcquireMetaLock(metaPath))
        {
            var priorStore = LoadMatchingSessionEvidence(metaPath, archiveSha, expectedPkgVersion);
            var store = priorStore ?? new SessionEvidenceStore
            {
                ArchiveSha256 = archiveSha,
                PackageVersion = expectedPkgVersion,
            };
            store.ArchiveSha256 = archiveSha;
            store.PackageVersion = expectedPkgVersion;

            if (sessionType == "editor")
            {
                var edDetail = runLoadedClean
                    ? $"Native ETS2 editor loaded '/map/{modName}.mbd' with 0 mod errors ({rawErrorCount} raw error line(s), {baseGameWarnings.Count} known startup/base-game notice(s))"
                    : $"Native ETS2 editor validation failed: mounted={modMounted}, targetMapStarted={targetMapStartedEver}, sectorsLoaded={sectorsLoaded}, mapLoaded={mapLoaded}, modErrors={modErrors.Count} (rawErrors={rawErrorCount})";
                store.Editor = new EditorSessionEvidence(
                    runLoadedClean ? "passed" : "failed",
                    edDetail,
                    modErrors.Count,
                    rawErrorCount,
                    baseGameWarnings.Count,
                    modErrors.Take(25).ToList(),
                    baseGameWarnings.Take(25).ToList());
            }
            else if (sessionType is "preview" or "unidentified")
            {
                var modeLabel = sessionType == "preview" ? "-preview" : "unidentified runtime";
                var prevDetail = runLoadedClean
                    ? $"ETS2 {modeLabel} loaded '/map/{modName}.mbd' with 0 mod errors ({rawErrorCount} raw error line(s), {baseGameWarnings.Count} known notice(s))"
                    : $"ETS2 {modeLabel} load failed: mounted={modMounted}, targetMapStarted={targetMapStartedEver}, sectorsLoaded={sectorsLoaded}, mapLoaded={mapLoaded}, modErrors={modErrors.Count} (rawErrors={rawErrorCount})";
                var driveDetail = driveDeliveryPassed
                    ? $"Requires a bound career game.log.txt with positive career evidence (cannot certify drive/delivery from {modeLabel})"
                    : "Unverified: requires live career drive, job pickup, and delivery in ETS2/ATS";
                var saveStatus = economyResetAfterUserSave
                    ? "failed"
                    : (loadedUserSave && !userSaveLoadCompleted)
                        ? "failed"
                        : "unverified";
                var saveDetail = economyResetAfterUserSave
                    ? "Economy reset occurred while reloading a user save!"
                    : (loadedUserSave && !userSaveLoadCompleted)
                        ? "User save reload started in log but did not finish cleanly"
                        : saveReloadPassed
                            ? $"Requires a bound career game.log.txt with positive career evidence and user save reload (cannot certify from {modeLabel})"
                            : "Unverified: requires live career save and reload test in ETS2/ATS";

                store.Preview = new RuntimeSessionEvidence(
                    runLoadedClean ? "passed" : "failed",
                    prevDetail,
                    spawnStatus,
                    spawnDetail,
                    actorSpawnArr,
                    "unverified",
                    driveDetail,
                    saveStatus,
                    saveDetail,
                    firstJobGenerated,
                    false,
                    modErrors.Count,
                    rawErrorCount,
                    baseGameWarnings.Count,
                    modErrors.Take(25).ToList(),
                    baseGameWarnings.Take(25).ToList());
            }
            else // career (verified by positive career evidence!)
            {
                // A genuine career game.log.txt supersedes a prior unidentified game.log.txt (while preserving explicit -preview & -edit slots!)
                if (store.Preview is not null
                    && store.Preview.Detail.Contains("unidentified runtime", StringComparison.OrdinalIgnoreCase))
                {
                    store.Preview = null;
                }
                var careerDetail = runLoadedClean
                    ? $"ETS2 career loaded '/map/{modName}.mbd' with 0 mod errors ({rawErrorCount} raw error line(s), {baseGameWarnings.Count} known base-game notice(s))"
                    : $"ETS2 career load failed: mounted={modMounted}, targetMapStarted={targetMapStartedEver}, sectorsLoaded={sectorsLoaded}, mapLoaded={mapLoaded}, modErrors={modErrors.Count} (rawErrors={rawErrorCount})";

                var driveStatus = (driveDeliveryPassed && runLoadedClean && spawnStatus == "passed")
                    ? "passed"
                    : "unverified";
                var driveDetail = driveStatus == "passed"
                    ? "Verified career driving, cargo job pickup, and delivery in ETS2/ATS"
                    : driveDeliveryPassed
                        ? "Drive/delivery attestation requires a clean career load and grounded vehicle spawn"
                        : "Unverified: requires live career drive, job pickup, and delivery in ETS2/ATS";

                var userSaveReloadedClean = loadedUserSave && userSaveLoadCompleted && !economyResetAfterUserSave;
                var saveStatus = economyResetAfterUserSave
                    ? "failed"
                    : (loadedUserSave && !userSaveLoadCompleted)
                        ? "failed"
                        : (saveReloadPassed && userSaveReloadedClean && runLoadedClean)
                            ? "passed"
                            : "unverified";
                var saveDetail = economyResetAfterUserSave
                    ? "Economy reset occurred while reloading a user save!"
                    : (loadedUserSave && !userSaveLoadCompleted)
                        ? "User save reload started in log but did not finish cleanly"
                        : saveStatus == "passed"
                            ? "Verified career save and reload with 0 economy resets"
                            : saveReloadPassed
                                ? "Save/reload attestation requires observed user save reload ('Loading save.' + completion) in career game.log.txt"
                                : "Unverified: requires live career save and reload test in ETS2/ATS";

                store.Career = new RuntimeSessionEvidence(
                    runLoadedClean ? "passed" : "failed",
                    careerDetail,
                    spawnStatus,
                    spawnDetail,
                    actorSpawnArr,
                    driveStatus,
                    driveDetail,
                    saveStatus,
                    saveDetail,
                    firstJobGenerated,
                    userSaveReloadedClean,
                    modErrors.Count,
                    rawErrorCount,
                    baseGameWarnings.Count,
                    modErrors.Take(25).ToList(),
                    baseGameWarnings.Take(25).ToList());
            }

            report = BuildMergedReport(
                baseVerify,
                store,
                currentSessionType: sessionType,
                currentRawErrorCount: rawErrorCount,
                currentModErrorCount: modErrors.Count,
                currentNoticeCount: baseGameWarnings.Count,
                expectedPkgVersion: expectedPkgVersion,
                logMountedVersion: logMountedVersion ?? "",
                bindingMatched: true,
                extraErrors: null);

            if (File.Exists(metaPath))
            {
                persistError = PersistValidationToMeta(metaPath, report, store, preserveMatchingEvidence: false, archiveSha, expectedPkgVersion);
                if (persistError is not null)
                {
                    report = BuildMergedReport(
                        baseVerify,
                        store,
                        currentSessionType: sessionType,
                        currentRawErrorCount: rawErrorCount,
                        currentModErrorCount: modErrors.Count,
                        currentNoticeCount: baseGameWarnings.Count,
                        expectedPkgVersion: expectedPkgVersion,
                        logMountedVersion: logMountedVersion ?? "",
                        bindingMatched: true,
                        extraErrors: [persistError]);
                }
            }
        }

        var anyFailed = report.Levels.Any(l => l.Status == "failed") || persistError is not null;
        var overallValid = baseVerify.Valid && runLoadedClean && !anyFailed;
        var msg = overallValid
            ? $"ETS2 {sessionType} log verified (0 mod errors; status: {report.CertificationStatus})"
            : persistError is not null
                ? $"ETS2 {sessionType} evidence persistence failed: {persistError}"
                : $"ETS2 {sessionType} validation failed: {string.Join("; ", report.Levels.Where(l => l.Status == "failed").Select(l => l.Detail))}";

        return new VerifyResult(overallValid, msg, baseVerify.Entries, report);
    }

    private sealed record ParsedLaunchSession(
        bool ModMounted,
        string? MountedVersion,
        bool HasConflictingVersions,
        bool CmdLineEditor,
        bool HasEditorTag,
        bool CmdLinePreview,
        bool HasPreviewTag,
        bool HasPositiveCareer,
        bool TargetMapStarted,
        bool SectorsLoaded,
        bool MapLoaded,
        Vector3? ActorSpawn,
        bool LoadedUserSave,
        bool UserSaveLoadCompleted,
        bool EconomyResetAfterUserSave,
        bool FirstJobGenerated,
        List<string> ModErrors,
        List<string> BaseGameWarnings,
        int RawErrorCount,
        bool IsAmbiguous,
        string AmbiguityReason);

    private static ValidationReport BuildMergedReport(
        VerifyResult baseVerify,
        SessionEvidenceStore? store,
        string currentSessionType,
        int currentRawErrorCount,
        int currentModErrorCount,
        int currentNoticeCount,
        string expectedPkgVersion,
        string logMountedVersion,
        bool bindingMatched,
        List<string>? extraErrors)
    {
        var oldLevels = baseVerify.Validation?.Levels ?? [];
        var l1 = oldLevels.FirstOrDefault(x => x.Id == "archive_integrity")
            ?? new ValidationLevelResult("archive_integrity", "1. Archive Integrity", baseVerify.Valid ? "passed" : "failed", baseVerify.Message);
        var l2 = oldLevels.FirstOrDefault(x => x.Id == "serialized_connectivity")
            ?? new ValidationLevelResult("serialized_connectivity", "2. Serialized Road & Economy", baseVerify.Valid ? "passed" : "failed", baseVerify.Message);

        // Level 3: ETS2 Engine Load — any runtime load failure (career/preview) wins over prior passing runs
        var l3Status = "unverified";
        var l3Detail = "Run ETS2/ATS preview, career, or editor to verify clean map loading";
        if (store is not null)
        {
            if (store.Career?.Status == "failed")
            {
                l3Status = "failed"; l3Detail = store.Career.Detail;
            }
            else if (store.Preview?.Status == "failed")
            {
                l3Status = "failed"; l3Detail = store.Preview.Detail;
            }
            else if (store.Career?.Status == "passed")
            {
                l3Status = "passed"; l3Detail = store.Career.Detail;
            }
            else if (store.Preview?.Status == "passed")
            {
                l3Status = "passed"; l3Detail = store.Preview.Detail;
            }
            else if (store.Editor?.Status == "passed")
            {
                l3Status = "passed"; l3Detail = store.Editor.Detail;
            }
            else if (store.Editor?.Status == "failed")
            {
                l3Status = "failed"; l3Detail = store.Editor.Detail;
            }
        }

        // Level 4: Native ETS2 Editor Validation (-edit ONLY! Preview/career NEVER passes or erases this!)
        var l4Status = store?.Editor?.Status ?? "unverified";
        var l4Detail = store?.Editor?.Detail ?? "Run native ETS2 Map Editor (-edit) and verify editor.log.txt";

        // Level 5: Grounded Vehicle Spawn (career or preview; preserve failures!)
        var l5Status = "unverified";
        var l5Detail = "Requires vehicle spawn telemetry from ETS2/ATS preview or career";
        if (store?.Career is not null && store.Career.SpawnStatus is "passed" or "failed")
        {
            l5Status = store.Career.SpawnStatus;
            l5Detail = store.Career.SpawnDetail;
        }
        else if (store?.Preview is not null && store.Preview.SpawnStatus is "passed" or "failed")
        {
            l5Status = store.Preview.SpawnStatus;
            l5Detail = store.Preview.SpawnDetail;
        }
        if (store?.Career?.SpawnStatus == "failed" || store?.Preview?.SpawnStatus == "failed")
        {
            l5Status = "failed";
            l5Detail = store.Career?.SpawnStatus == "failed" ? store.Career.SpawnDetail : store.Preview!.SpawnDetail;
        }

        // Level 6: Drive & Cargo Delivery (career ONLY!)
        var l6Status = store?.Career?.DriveStatus ?? "unverified";
        var l6Detail = store?.Career?.DriveDetail
            ?? store?.Preview?.DriveDetail
            ?? "Unverified: requires live career drive, job pickup, and delivery in ETS2/ATS";

        // Level 7: Save & Reload (career ONLY; ANY save-reload failure wins over prior passing runs!)
        var l7Status = (store?.Career?.SaveStatus == "failed" || store?.Preview?.SaveStatus == "failed")
            ? "failed"
            : (store?.Career?.SaveStatus ?? "unverified");
        var l7Detail = store?.Career?.SaveStatus == "failed"
            ? store.Career.SaveDetail
            : store?.Preview?.SaveStatus == "failed"
                ? store.Preview.SaveDetail
                : (store?.Career?.SaveDetail
                    ?? store?.Preview?.SaveDetail
                    ?? "Unverified: requires live career save and reload test in ETS2/ATS");

        var levels = new List<ValidationLevelResult>
        {
            l1,
            l2,
            new("ets2_engine_load", "3. ETS2 Engine Load", l3Status, l3Detail),
            new("ets2_editor_validation", "4. Native ETS2 Editor Validation", l4Status, l4Detail),
            new("vehicle_spawn", "5. Grounded Vehicle Spawn", l5Status, l5Detail),
            new("drive_and_delivery", "6. Drive & Cargo Delivery", l6Status, l6Detail),
            new("save_and_reload", "7. Save & Reload", l7Status, l7Detail),
        };

        var anyFailed = levels.Any(x => x.Status == "failed");
        var allSevenPassed = levels.All(x => x.Status == "passed");
        var certStatus = anyFailed
            ? "failed"
            : allSevenPassed
                ? "playable_certified"
                : (baseVerify.Valid && l3Status == "passed" && l4Status == "passed")
                    ? "editor_validated"
                    : (baseVerify.Valid && l3Status == "passed")
                        ? "preview_loaded"
                        : "unverified_runtime";

        var allErrors = new List<string>(baseVerify.Validation?.Errors ?? []);
        if (extraErrors is { Count: > 0 }) allErrors.AddRange(extraErrors);
        if (store?.Editor is { Status: "failed" }) allErrors.AddRange(store.Editor.Errors);
        if (store?.Preview is { Status: "failed" }) allErrors.AddRange(store.Preview.Errors);
        if (store?.Career is { Status: "failed" }) allErrors.AddRange(store.Career.Errors);
        allErrors = allErrors.Distinct().Take(40).ToList();

        var allWarnings = new List<string>(baseVerify.Validation?.Warnings ?? []);
        if (store?.Editor is not null) allWarnings.AddRange(store.Editor.Warnings);
        if (store?.Preview is not null) allWarnings.AddRange(store.Preview.Warnings);
        if (store?.Career is not null) allWarnings.AddRange(store.Career.Warnings);
        allWarnings = allWarnings.Distinct().Take(40).ToList();

        var metrics = new Dictionary<string, object>(baseVerify.Validation?.Metrics ?? [])
        {
            ["export_package_version"] = expectedPkgVersion,
            ["log_mounted_package_version"] = logMountedVersion,
            ["log_export_binding_matched"] = bindingMatched,
            ["ets2_session_type"] = currentSessionType,
            ["ets2_raw_error_count"] = currentRawErrorCount,
            ["ets2_mod_error_count"] = currentModErrorCount,
            ["ets2_base_game_notice_count"] = currentNoticeCount,
            ["ets2_map_loaded"] = l3Status == "passed",
            ["ets2_editor_validated"] = l4Status == "passed",
            ["ets2_first_job_generated"] = store?.Career?.FirstJobGenerated ?? store?.Preview?.FirstJobGenerated ?? false,
            ["ets2_user_save_reloaded"] = store?.Career?.UserSaveReloaded ?? false,
        };
        if (store?.Editor is not null)
        {
            metrics["ets2_editor_mod_error_count"] = store.Editor.ModErrorCount;
            metrics["ets2_editor_raw_error_count"] = store.Editor.RawErrorCount;
        }
        var spawnCoords = store?.Career?.ActorSpawn ?? store?.Preview?.ActorSpawn;
        if (spawnCoords is not null)
        {
            metrics["ets2_actor_spawn"] = spawnCoords;
        }

        return new ValidationReport(certStatus, allSevenPassed, levels, allErrors, allWarnings, metrics);
    }

    public static bool IsKnownBaseGameOrPreviewNoise(string line)
    {
        // Known vanilla ETS2 1.62 base-game errors when optional DLCs (dlc_it, dlc_volvo_ce, dlc_heavy_cargo)
        // are absent, plus built-in -preview messages and optional brand dealer welcome email.
        return line.Contains("Cannot find source ferry data: ancona", StringComparison.OrdinalIgnoreCase)
            || line.Contains("Cannot find source ferry data: bari", StringComparison.OrdinalIgnoreCase)
            || line.Contains("[traffic_trailer] Cannot find cargo", StringComparison.OrdinalIgnoreCase)
            || line.Contains("No dealer found for brand", StringComparison.OrdinalIgnoreCase)
            || line.Contains("/def/initial_save/preview/info.sii", StringComparison.OrdinalIgnoreCase)
            || line.Contains("/material/ui/driver/small/empty.mat", StringComparison.OrdinalIgnoreCase)
            || line.Contains("Wrong language setting detected", StringComparison.OrdinalIgnoreCase)
            || line.Contains("'cheat fuel' - unknown command", StringComparison.OrdinalIgnoreCase);
    }

    public static bool IsKnownEditorStartupNotice(string line, string modName)
    {
        // Known harmless ETS2 native Map Editor first-run startup notices on an isolated homedir
        // (never suppresses Terrain point count, prefab, road, model, company, garage, or ferry errors!).
        return line.Contains("/home/editor/storages/default.sii", StringComparison.OrdinalIgnoreCase)
            || line.Contains("/home/editor/defaults.ini", StringComparison.OrdinalIgnoreCase)
            || line.Contains("/def/background_map_legends.sii", StringComparison.OrdinalIgnoreCase)
            || line.Contains($"/home/editor/{modName}.mbd", StringComparison.OrdinalIgnoreCase);
    }

    private static string TrimLogLine(string raw)
    {
        var t = raw.Trim();
        return t.Length > 300 ? t[..300] + "..." : t;
    }

    private static string[] ReadAllLinesShared(string path, long maxBytes)
    {
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        using var sr = new StreamReader(fs, Encoding.UTF8, detectEncodingFromByteOrderMarks: true);
        var list = new List<string>();
        long approxBytes = 0;
        while (sr.ReadLine() is { } line)
        {
            approxBytes += line.Length + 2;
            if (approxBytes > maxBytes) break;
            list.Add(line);
        }
        return list.ToArray();
    }

    private static ValidationReport BuildStaticReport(
        bool l1Passed,
        bool l2Passed,
        string l1Detail,
        string l2Detail,
        List<string> errors,
        List<string> warnings,
        Dictionary<string, object> metrics)
    {
        var levels = new List<ValidationLevelResult>
        {
            new("archive_integrity", "1. Archive Integrity", l1Passed ? "passed" : "failed", l1Detail),
            new("serialized_connectivity", "2. Serialized Road & Economy", l2Passed ? "passed" : "failed", l2Detail),
            new("ets2_engine_load", "3. ETS2 Engine Load", "unverified", "Run ETS2/ATS preview, career, or editor to verify clean map loading"),
            new("ets2_editor_validation", "4. Native ETS2 Editor Validation", "unverified", "Run native ETS2 Map Editor (-edit) and verify editor.log.txt"),
            new("vehicle_spawn", "5. Grounded Vehicle Spawn", "unverified", "Requires runtime verification inside ETS2/ATS"),
            new("drive_and_delivery", "6. Drive & Cargo Delivery", "unverified", "Requires live career cargo pickup and delivery inside ETS2/ATS"),
            new("save_and_reload", "7. Save & Reload", "unverified", "Requires live career save/reload check inside ETS2/ATS"),
        };

        var status = (l1Passed && l2Passed) ? "unverified_runtime" : "failed";
        // Static checks alone NEVER award playable_certified or editor_validated!
        return new ValidationReport(status, false, levels, errors, warnings, metrics);
    }

    private static string BuildLevel2PassSummary(Dictionary<string, object> m)
    {
        var roads = m.TryGetValue("serialized_road_count", out var r) ? r : 0;
        var reachC = m.TryGetValue("companies_reachable_from_garage", out var c) ? c : 0;
        var totalC = m.TryGetValue("total_company_depots", out var tc) ? tc : 0;
        var dy = m.TryGetValue("spawn_height_above_surface_m", out var y) ? y : 0;
        return $"{roads} laned roads, {reachC}/{totalC} depots reachable from garage, 0 unassigned items, 0 corner terrain mismatches, spawn +{dy}m above surface";
    }

    private static SessionEvidenceStore? LoadMatchingSessionEvidence(string metaPath, string archiveSha, string expectedPkgVersion)
    {
        if (!File.Exists(metaPath) || string.IsNullOrWhiteSpace(archiveSha)) return null;
        try
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(metaPath));
            if (!doc.RootElement.TryGetProperty("session_evidence", out var evProp) || evProp.ValueKind != JsonValueKind.Object)
                return null;
            var store = JsonSerializer.Deserialize<SessionEvidenceStore>(evProp.GetRawText());
            if (store is null) return null;
            if (!string.Equals(store.ArchiveSha256, archiveSha, StringComparison.OrdinalIgnoreCase))
                return null;
            if (!string.IsNullOrWhiteSpace(expectedPkgVersion) && !string.IsNullOrWhiteSpace(store.PackageVersion)
                && !string.Equals(store.PackageVersion, expectedPkgVersion, StringComparison.OrdinalIgnoreCase))
                return null;
            return store;
        }
        catch
        {
            return null;
        }
    }

    private static FileStream? AcquireMetaLock(string metaPath)
    {
        var dir = Path.GetDirectoryName(metaPath);
        if (string.IsNullOrEmpty(dir) || !Directory.Exists(dir))
            return null;
        var lockPath = metaPath + ".lock";
        var deadline = DateTime.UtcNow.AddSeconds(5);
        while (true)
        {
            try
            {
                return new FileStream(lockPath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            }
            catch (IOException) when (DateTime.UtcNow < deadline)
            {
                Thread.Sleep(25);
            }
            catch
            {
                return null;
            }
        }
    }

    private static string? PersistValidationToMeta(
        string metaPath,
        ValidationReport report,
        SessionEvidenceStore? sessionStore,
        bool preserveMatchingEvidence,
        string archiveSha,
        string packageVersion)
    {
        string? tmpPath = null;
        try
        {
            var node = JsonNode.Parse(File.ReadAllText(metaPath))?.AsObject();
            if (node is null) return $"Failed to parse metadata sidecar '{metaPath}'";
            node["certification_status"] = report.CertificationStatus;
            node["playable_certified"] = report.PlayableCertified;
            node["validation"] = JsonSerializer.SerializeToNode(report);
            if (sessionStore is not null)
            {
                node["session_evidence"] = JsonSerializer.SerializeToNode(sessionStore);
            }
            else if (!preserveMatchingEvidence)
            {
                node.Remove("session_evidence");
            }
            else if (node["session_evidence"] is JsonObject existingEv)
            {
                var evSha = existingEv["archive_sha256"]?.GetValue<string>();
                var evVer = existingEv["package_version"]?.GetValue<string>();
                if (!string.Equals(evSha, archiveSha, StringComparison.OrdinalIgnoreCase)
                    || (!string.IsNullOrWhiteSpace(packageVersion) && !string.IsNullOrWhiteSpace(evVer)
                        && !string.Equals(evVer, packageVersion, StringComparison.OrdinalIgnoreCase)))
                {
                    node.Remove("session_evidence");
                }
            }
            var json = node.ToJsonString(new JsonSerializerOptions { WriteIndented = true });
            tmpPath = metaPath + "." + Guid.NewGuid().ToString("N") + ".tmp";
            File.WriteAllText(tmpPath, json, Utf8NoBom);
            File.Move(tmpPath, metaPath, overwrite: true);
            tmpPath = null;
            return null;
        }
        catch (Exception ex)
        {
            if (tmpPath is not null)
            {
                try { File.Delete(tmpPath); } catch { }
            }
            return $"Failed to persist validation evidence to '{metaPath}': {ex.Message}";
        }
    }
}

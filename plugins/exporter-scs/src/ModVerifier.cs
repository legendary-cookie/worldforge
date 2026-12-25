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
    [property: JsonPropertyName("certification_status")] string CertificationStatus, // "failed" | "unverified_runtime" | "editor_validated" | "playable_certified"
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
    private static readonly Regex ActorTeleportRegex = new(
        @"\[actor\]\s+(?:Teleported\s+from\s+\[[^\]]+\]\s+to|Initialized\s+at)\s+\[(-?\d+(?:\.\d+)?);(-?\d+(?:\.\d+)?);(-?\d+(?:\.\d+)?)\]",
        RegexOptions.Compiled);

    private static readonly UTF8Encoding Utf8NoBom = new(encoderShouldEmitUTF8Identifier: false);

    public static VerifyResult Verify(string outDir, string modName, string gameTarget = "ets2")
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
            return new VerifyResult(false, missingMsg, [], BuildReport(false, false, missingMsg, "Archive missing", errors, warnings, metrics));
        }

        // Level 1: Archive Integrity (receipt, SHA-256, ZIP structure, zero BOM, required files)
        var l1Errors = new List<string>();
        var bomFiles = new List<string>();
        List<string> entries = [];

        var shaVerified = false;
        if (File.Exists(metaPath))
        {
            try
            {
                using var doc = JsonDocument.Parse(File.ReadAllText(metaPath));
                var metaGame = doc.RootElement.TryGetProperty("game_target", out var gProp) ? gProp.GetString() : null;
                var metaSha = doc.RootElement.TryGetProperty("sha256", out var sProp) ? sProp.GetString() : null;
                if (!string.Equals(metaGame, target, StringComparison.OrdinalIgnoreCase))
                {
                    l1Errors.Add($"Archive metadata targets '{metaGame}', expected '{target}'");
                }
                if (string.IsNullOrWhiteSpace(metaSha) || metaSha.Length != 64 || !metaSha.All(Uri.IsHexDigit))
                {
                    l1Errors.Add("Archive metadata receipt is missing a valid 64-hex SHA-256 checksum");
                }
                else
                {
                    using var fs = File.OpenRead(scsPath);
                    var actualSha = Convert.ToHexString(SHA256.HashData(fs)).ToLowerInvariant();
                    if (!string.Equals(actualSha, metaSha, StringComparison.OrdinalIgnoreCase))
                    {
                        l1Errors.Add("Archive SHA-256 checksum mismatch against metadata receipt");
                    }
                    else
                    {
                        shaVerified = true;
                    }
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
                    archive.ExtractToDirectory(tmpExtract);
                }
            }
            catch (Exception ex)
            {
                l1Errors.Add($"Corrupt or unreadable ZIP archive: {ex.Message}");
            }

            // Level 2: Serialized Road Connectivity, Spawn Grounding, Economy & Ferry Validation
            if (l1Errors.Count == 0)
            {
                try
                {
                    ValidateSerializedMapAndDefs(tmpExtract, modName, l2Errors, warnings, metrics);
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

        var report = BuildReport(l1Passed, l2Passed, l1Detail, l2Detail, errors, warnings, metrics);

        // Persist the honest validation ladder into .scs.meta.json if present
        if (File.Exists(metaPath))
        {
            PersistValidationToMeta(metaPath, report);
        }

        var ok = l1Passed && l2Passed;
        var summaryMsg = ok
            ? $"Static checks passed (Levels 1-2 of 6; runtime ETS2 checks unverified): {modName}_{target}.scs ({entries.Count} entries)"
            : $"Validation failed: {string.Join("; ", errors.Take(3))}";

        return new VerifyResult(ok, summaryMsg, entries, report);
    }

    private static void ValidateSerializedMapAndDefs(
        string extractedDir,
        string modName,
        List<string> errors,
        List<string> warnings,
        Dictionary<string, object> metrics)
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
        metrics["serialized_road_count"] = roads.Count;
        if (invalidLaneRoads > 0)
        {
            errors.Add($"{invalidLaneRoads} serialized road segment(s) use lane-less or empty road look (e.g. un11_sw)");
        }
        if (unstyledRoads > 0)
        {
            errors.Add($"{unstyledRoads} serialized road segment(s) are missing Material, Look, or Variant");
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
            r.Right.RightEdge.ToString() is "un_sw_15" or "un_crb_15"
            || r.Right.LeftEdge.ToString() is "un_sw_15" or "un_crb_15");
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
        // Also validate road-to-prefab arm lane compatibility for known ETS2 multi-lane/mixed/UK junction prefabs
        static int? GetKnownPrefabArmLaneCount(string modelTok, int nodeIdx) => modelTok.ToLowerInvariant() switch
        {
            "mod_ger_63" or "mod_ger_67" or "mod_ger_65" or "259" or "24uk" or "19uk" or "22uk"
                or "43001" or "43002" or "dlc_it_170" or "at_0j005" or "59" => 1,
            "mod_ger_53" or "mod_ger_88" or "mod_ger_54" or "217" => 2,
            "mod_ger_49" or "mod_ger_50" => (nodeIdx == 1 || nodeIdx == 3) ? 2 : 1,
            "mod_ger_75" => nodeIdx == 1 ? 1 : 2,
            "mod_ger_8" => nodeIdx == 0 ? 1 : 2,
            _ when modelTok.StartsWith("dealer", StringComparison.OrdinalIgnoreCase) => 1,
            _ => null,
        };
        foreach (var pf in reopened.MapItems.Values.OfType<Prefab>())
        {
            var mTok = pf.Model.ToString();
            for (var ni = 0; ni < pf.Nodes.Count; ni++)
            {
                var expectedLanes = GetKnownPrefabArmLaneCount(mTok, ni);
                if (!expectedLanes.HasValue) continue;
                var n = pf.Nodes[ni];
                foreach (var nb in new[] { n.BackwardItem, n.ForwardItem })
                {
                    if (nb is Road rd && ScsMapBuilder.GetRoadLaneCount(rd.RoadType.ToString()) != expectedLanes.Value)
                        laneMismatchCount++;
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

        if (laneMismatchCount > 0)
        {
            errors.Add($"{laneMismatchCount} road/prefab connection(s) join mismatched lane counts");
        }
        if (lookTransitionMismatchCount > 0)
        {
            errors.Add($"{lookTransitionMismatchCount} road-to-road connection(s) join incompatible surface looks (triggers ETS2 transition errors)");
        }
        if (invalidCountryBorderNodes > 0)
        {
            errors.Add($"{invalidCountryBorderNodes} road node(s) have inconsistent IsCountryBorder vs BackwardCountry/ForwardCountry");
        }

        // 2b. Validate ALL Prefabs have non-empty Look & Variant, zero invisible surface/prefab Boundary walls,
        //     and ALL MapItems have computed non-default KDOP bounds
        var prefabs = reopened.MapItems.Values.OfType<Prefab>().ToList();
        var unstyledPrefabs = prefabs.Count(p =>
            string.IsNullOrWhiteSpace(p.Look.ToString()) || string.IsNullOrWhiteSpace(p.Variant.ToString()));
        if (unstyledPrefabs > 0)
        {
            errors.Add($"{unstyledPrefabs} serialized prefab(s) are missing Look or Variant");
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
                .FirstOrDefault(m => Vector2.Distance(new Vector2(m.Node.Position.X, m.Node.Position.Z), new Vector2(sp.X, sp.Z)) < 6.0f);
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

    private static float? FindNearestDrivableSurfaceY(Map map, Vector3 sp, out float bestDist2D, out string surfaceKind)
    {
        return FindNearestDrivableSurfaceY(map, sp, out bestDist2D, out surfaceKind, out _);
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
            var a = rd.Node.Position;
            var b = rd.ForwardNode.Position;
            var a2 = new Vector2(a.X, a.Z);
            var b2 = new Vector2(b.X, b.Z);
            var ab = b2 - a2;
            var lenSq = ab.LengthSquared();
            var t = lenSq > 1e-4f ? Math.Clamp(Vector2.Dot(sp2 - a2, ab) / lenSq, 0f, 1f) : 0f;
            var proj2 = a2 + ab * t;
            var d = Vector2.Distance(sp2, proj2);
            if (d < bestDist2D)
            {
                bestDist2D = d;
                bestY = a.Y + (b.Y - a.Y) * t;
                surfaceKind = "road";
                maxAllowedHoriz = ScsMapBuilder.GetRoadHalfWidthM(rd.RoadType.ToString()) + 2.5f;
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
    /// Level 3 (+ Level 4 spawn telemetry) validator: inspects a real ETS2/ATS `game.log.txt`
    /// produced by `-edit` or `-preview` and separates genuine mod errors (must be 0!)
    /// from known base-game missing-DLC / preview-mode log lines.
    /// </summary>
    public static VerifyResult VerifyGameLog(
        string logPath,
        string outDir,
        string modName,
        string gameTarget = "ets2",
        bool driveDeliveryPassed = false,
        bool saveReloadPassed = false)
    {
        var baseVerify = Verify(outDir, modName, gameTarget);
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

        var lines = ReadAllLinesShared(logPath, MaxLogBytes);
        var modMounted = lines.Any(l =>
            l.Contains($"[zipfs] {modName}_{target}.scs:", StringComparison.OrdinalIgnoreCase)
            || (l.Contains($"{modName}_{target}.scs", StringComparison.OrdinalIgnoreCase)
                && l.Contains("mounted", StringComparison.OrdinalIgnoreCase)));

        // Scope ALL load completion, preview/assignment flags, actor telemetry, job/save-reload state,
        // and errors strictly to the target-map session so other maps NEVER pollute or suppress our checks!
        var previewTokenRx = new Regex(
            $@"(?:^|\s)-preview\s+{Regex.Escape(modName)}(?:\s|$|"")",
            RegexOptions.IgnoreCase);
        var cmdLinePreviewTarget = lines.Any(l => previewTokenRx.IsMatch(l));
        var targetMapActive = false;
        var targetMapStartedEver = false;
        var anyMapStartedEver = false;
        var sectorsLoaded = false;
        var mapLoaded = false;
        var sessionIsPreview = cmdLinePreviewTarget;
        var sessionHasAssignmentErrors = false;
        var modErrors = new List<string>();
        var baseGameWarnings = new List<string>();
        Vector3? actorSpawn = null;
        var loadedFromInitialSave = false;
        var loadedUserSave = false;
        var userSaveLoadCompleted = false;
        var economyResetAfterUserSave = false;
        var firstJobGenerated = false;
        var preMapErrors = new List<string>();

        foreach (var raw in lines)
        {
            if (raw.Contains($"Map '/map/{modName}.mbd' loading started", StringComparison.OrdinalIgnoreCase))
            {
                // Fresh target-map session: reset per-session state so a failed second load cannot reuse an earlier pass
                targetMapActive = true;
                targetMapStartedEver = true;
                anyMapStartedEver = true;
                sectorsLoaded = false;
                mapLoaded = false;
                sessionIsPreview = cmdLinePreviewTarget;
                sessionHasAssignmentErrors = false;
                actorSpawn = null;
                loadedFromInitialSave = false;
                loadedUserSave = false;
                userSaveLoadCompleted = false;
                economyResetAfterUserSave = false;
                firstJobGenerated = false;
                modErrors = [.. preMapErrors];
                continue;
            }
            if (raw.Contains("Map '/map/", StringComparison.OrdinalIgnoreCase)
                && raw.Contains("loading started", StringComparison.OrdinalIgnoreCase))
            {
                // A different map started loading: deactivate target-map session and freeze startup errors
                targetMapActive = false;
                anyMapStartedEver = true;
                continue;
            }

            if (targetMapActive)
            {
                if (raw.Contains("/def/initial_save/preview/", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("preview_profiles", StringComparison.OrdinalIgnoreCase))
                {
                    sessionIsPreview = true;
                }
                if (raw.Contains("Company item without company assignment", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Garage item without city assignment", StringComparison.OrdinalIgnoreCase))
                {
                    sessionHasAssignmentErrors = true;
                }
                if (raw.Contains("Map base sectors successfully loaded", StringComparison.OrdinalIgnoreCase))
                    sectorsLoaded = true;
                if (raw.Contains("Map loaded", StringComparison.OrdinalIgnoreCase))
                    mapLoaded = true;
                if (raw.Contains("Loading game state from initial save", StringComparison.OrdinalIgnoreCase))
                    loadedFromInitialSave = true;
                if (raw.Contains("Loading save.", StringComparison.OrdinalIgnoreCase))
                {
                    loadedUserSave = true;
                    loadedFromInitialSave = false;
                    userSaveLoadCompleted = false;
                }
                if (loadedUserSave && (raw.Contains("Cached navigation loaded", StringComparison.OrdinalIgnoreCase)
                    || raw.Contains("Garage update finished", StringComparison.OrdinalIgnoreCase)))
                {
                    userSaveLoadCompleted = true;
                }
                if (raw.Contains("First job selected from:", StringComparison.OrdinalIgnoreCase))
                    firstJobGenerated = true;

                // Record the INITIAL non-zero actor spawn in this target-map session so a later recovery
                // teleport cannot mask an airborne or off-road initial spawn!
                var mTel = ActorTeleportRegex.Match(raw);
                if (!actorSpawn.HasValue && mTel.Success
                    && float.TryParse(mTel.Groups[1].Value, CultureInfo.InvariantCulture, out var tx)
                    && float.TryParse(mTel.Groups[2].Value, CultureInfo.InvariantCulture, out var ty)
                    && float.TryParse(mTel.Groups[3].Value, CultureInfo.InvariantCulture, out var tz)
                    && (MathF.Abs(tx) > 1e-3f || MathF.Abs(ty) > 1e-3f || MathF.Abs(tz) > 1e-3f))
                {
                    actorSpawn = new Vector3(tx, ty, tz);
                }

                if (raw.Contains("Economy reset - company mismatch", StringComparison.OrdinalIgnoreCase))
                {
                    // Fresh -preview OR first-ever standalone career boot from vanilla initial_save always triggers
                    // one-time economy initialization; NEVER suppress an economy reset after a user save reload!
                    if (!loadedUserSave && (sessionIsPreview || loadedFromInitialSave) && !sessionHasAssignmentErrors)
                    {
                        baseGameWarnings.Add(TrimLogLine(raw) + " (initial standalone economy boot)");
                    }
                    else
                    {
                        if (loadedUserSave) economyResetAfterUserSave = true;
                        modErrors.Add(TrimLogLine(raw));
                    }
                    continue;
                }

                if (raw.Contains("<ERROR>", StringComparison.OrdinalIgnoreCase))
                {
                    if (IsKnownBaseGameOrPreviewNoise(raw))
                        baseGameWarnings.Add(TrimLogLine(raw));
                    else
                        modErrors.Add(TrimLogLine(raw));
                }
            }
            else if (!anyMapStartedEver)
            {
                // Pre-map startup errors ONLY before any map loads (never errors from an earlier unrelated map!)
                if (raw.Contains("<ERROR>", StringComparison.OrdinalIgnoreCase))
                {
                    if (IsKnownBaseGameOrPreviewNoise(raw))
                        baseGameWarnings.Add(TrimLogLine(raw));
                    else
                        preMapErrors.Add(TrimLogLine(raw));
                }
            }
        }
        if (!targetMapStartedEver)
        {
            modErrors.AddRange(preMapErrors);
        }

        var l3Passed = modMounted && targetMapStartedEver && sectorsLoaded && mapLoaded && modErrors.Count == 0;
        var l3Detail = l3Passed
            ? $"Map '/map/{modName}.mbd' loaded with 0 mod errors ({baseGameWarnings.Count} inherited base-game/preview notice(s))"
            : $"ETS2 log check failed: mounted={modMounted}, targetMapStarted={targetMapStartedEver}, sectorsLoaded={sectorsLoaded}, mapLoaded={mapLoaded}, modErrors={modErrors.Count}";

        var l4Status = "unverified";
        var l4Detail = "Vehicle spawn not observed in target map session";
        if (actorSpawn.HasValue)
        {
            var surface = baseVerify.Valid ? TryFindRuntimeSurfaceInScs(scsPath, modName, actorSpawn.Value) : null;
            if (surface.HasValue)
            {
                var deltaSurfY = actorSpawn.Value.Y - surface.Value.SurfaceY;
                var maxHoriz = surface.Value.MaxAllowedHoriz;
                var minY = surface.Value.SurfaceKind == "road" ? -1.0f : -1.5f;
                var maxY = surface.Value.SurfaceKind == "road" ? 4.0f : 4.5f;
                if (surface.Value.HorizDist <= maxHoriz && deltaSurfY >= minY && deltaSurfY <= maxY)
                {
                    l4Status = l3Passed ? "passed" : "failed";
                    l4Detail = $"Actor spawned at [{actorSpawn.Value.X:F1}; {actorSpawn.Value.Y:F1}; {actorSpawn.Value.Z:F1}] (grounded on {surface.Value.SurfaceKind}, {surface.Value.HorizDist:F1}m horiz, ΔY={deltaSurfY:+0.0;-0.0;0.0}m)";
                }
                else
                {
                    l4Status = "failed";
                    l4Detail = $"Actor spawn [{actorSpawn.Value.X:F1}; {actorSpawn.Value.Y:F1}; {actorSpawn.Value.Z:F1}] is off-road or airborne (nearest {surface.Value.SurfaceKind} {surface.Value.HorizDist:F1}m horiz, ΔY={deltaSurfY:+0.0;-0.0;0.0}m)";
                }
            }
            else
            {
                l4Status = "unverified";
                l4Detail = $"Actor spawned at [{actorSpawn.Value.X:F1}; {actorSpawn.Value.Y:F1}; {actorSpawn.Value.Z:F1}] (unable to resolve serialized surface for grounding check)";
            }
        }

        var l5Status = driveDeliveryPassed ? "passed" : "unverified";
        var l5Detail = driveDeliveryPassed
            ? "Verified driving, cargo job pickup, and delivery in ETS2"
            : "Unverified: requires live drive, job pickup, and delivery test in ETS2";
        var l6Status = economyResetAfterUserSave
            ? "failed"
            : (saveReloadPassed && (!loadedUserSave || userSaveLoadCompleted) && l3Passed)
                ? "passed"
                : (loadedUserSave && !userSaveLoadCompleted)
                    ? "failed"
                    : "unverified";
        var l6Detail = economyResetAfterUserSave
            ? "Economy reset occurred while reloading a user save!"
            : (loadedUserSave && !userSaveLoadCompleted)
                ? "User save reload started in log but did not finish cleanly"
                : l6Status == "passed"
                    ? "Verified save and reload without economy reset or corruption"
                    : "Unverified: requires live save and reload test in ETS2";

        var oldLevels = baseVerify.Validation?.Levels ?? [];
        var l1 = oldLevels.FirstOrDefault(x => x.Id == "archive_integrity")
            ?? new ValidationLevelResult("archive_integrity", "1. Archive Integrity", baseVerify.Valid ? "passed" : "failed", baseVerify.Message);
        var l2 = oldLevels.FirstOrDefault(x => x.Id == "serialized_connectivity")
            ?? new ValidationLevelResult("serialized_connectivity", "2. Serialized Road & Economy", baseVerify.Valid ? "passed" : "failed", baseVerify.Message);

        var levels = new List<ValidationLevelResult>
        {
            l1,
            l2,
            new("ets2_editor_validation", "3. ETS2 Engine / Editor Validation", l3Passed ? "passed" : "failed", l3Detail),
            new("vehicle_spawn", "4. Grounded Vehicle Spawn", l4Status, l4Detail),
            new("drive_and_delivery", "5. Drive & Cargo Delivery", l5Status, l5Detail),
            new("save_and_reload", "6. Save & Reload", l6Status, l6Detail),
        };

        var allSixPassed = levels.All(x => x.Status == "passed");
        var anyFailed = levels.Any(x => x.Status == "failed");
        var certStatus = anyFailed
            ? "failed"
            : allSixPassed
                ? "playable_certified"
                : l3Passed
                    ? "editor_validated"
                    : "unverified_runtime";

        var allErrors = new List<string>(baseVerify.Validation?.Errors ?? []);
        allErrors.AddRange(modErrors.Take(25));
        var allWarnings = new List<string>(baseVerify.Validation?.Warnings ?? []);
        allWarnings.AddRange(baseGameWarnings.Take(25));
        var metrics = new Dictionary<string, object>(baseVerify.Validation?.Metrics ?? [])
        {
            ["ets2_mod_error_count"] = modErrors.Count,
            ["ets2_base_game_notice_count"] = baseGameWarnings.Count,
            ["ets2_map_loaded"] = mapLoaded,
            ["ets2_first_job_generated"] = firstJobGenerated,
            ["ets2_user_save_reloaded"] = loadedUserSave && userSaveLoadCompleted && !economyResetAfterUserSave,
        };
        if (actorSpawn.HasValue)
        {
            metrics["ets2_actor_spawn"] = new[] { Math.Round(actorSpawn.Value.X, 1), Math.Round(actorSpawn.Value.Y, 1), Math.Round(actorSpawn.Value.Z, 1) };
        }

        var report = new ValidationReport(certStatus, allSixPassed, levels, allErrors, allWarnings, metrics);
        if (File.Exists(metaPath))
        {
            PersistValidationToMeta(metaPath, report);
        }

        var overallValid = baseVerify.Valid && l3Passed && !anyFailed;
        return new VerifyResult(
            overallValid,
            overallValid
                ? $"ETS2 log verified (0 mod errors; status: {certStatus})"
                : (l3Passed ? $"ETS2 runtime check failed: {string.Join("; ", levels.Where(l => l.Status == "failed").Select(l => l.Detail))}" : l3Detail),
            baseVerify.Entries,
            report);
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
            || line.Contains("'cheat fuel' - unknown command", StringComparison.OrdinalIgnoreCase);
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

    private static Vector3? ReadExpectedSpawnPosition(string metaPath)
    {
        if (!File.Exists(metaPath)) return null;
        try
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(metaPath));
            if (doc.RootElement.TryGetProperty("spawn_position", out var arr)
                && arr.ValueKind == JsonValueKind.Array && arr.GetArrayLength() >= 3)
            {
                return new Vector3(arr[0].GetSingle(), arr[1].GetSingle(), arr[2].GetSingle());
            }
        }
        catch { }
        return null;
    }

    private static ValidationReport BuildReport(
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
            new("ets2_editor_validation", "3. ETS2 Engine / Editor Validation", "unverified", "Run ETS2 editor/preview validation to verify 0 engine errors"),
            new("vehicle_spawn", "4. Grounded Vehicle Spawn", "unverified", "Requires runtime verification inside ETS2/ATS"),
            new("drive_and_delivery", "5. Drive & Cargo Delivery", "unverified", "Requires live cargo pickup and delivery inside ETS2/ATS"),
            new("save_and_reload", "6. Save & Reload", "unverified", "Requires save/reload check inside ETS2/ATS"),
        };

        var status = (l1Passed && l2Passed) ? "unverified_runtime" : "failed";
        // Static checks alone NEVER award playable_certified!
        return new ValidationReport(status, false, levels, errors, warnings, metrics);
    }

    private static string BuildLevel2PassSummary(Dictionary<string, object> m)
    {
        var roads = m.TryGetValue("serialized_road_count", out var r) ? r : 0;
        var reachC = m.TryGetValue("companies_reachable_from_garage", out var c) ? c : 0;
        var totalC = m.TryGetValue("total_company_depots", out var tc) ? tc : 0;
        var dy = m.TryGetValue("spawn_height_above_surface_m", out var y) ? y : 0;
        return $"{roads} laned roads, {reachC}/{totalC} depots reachable from garage, 0 unassigned items, spawn +{dy}m above surface";
    }

    private static void PersistValidationToMeta(string metaPath, ValidationReport report)
    {
        try
        {
            var node = JsonNode.Parse(File.ReadAllText(metaPath))?.AsObject();
            if (node is null) return;
            node["certification_status"] = report.CertificationStatus;
            node["playable_certified"] = report.PlayableCertified;
            node["validation"] = JsonSerializer.SerializeToNode(report);
            File.WriteAllText(metaPath, node.ToJsonString(new JsonSerializerOptions { WriteIndented = true }), Utf8NoBom);
        }
        catch
        {
            // Non-fatal if metadata sidecar is read-only
        }
    }
}

using WorldForge.ExporterScs;
using Xunit;
using Xunit.Abstractions;

namespace WorldForge.ExporterScs.Tests;

public class ExporterScsTests(ITestOutputHelper output)
{
    private static IrDataset MakeSampleDataset(bool withElevation = false) =>
        new(
            new ManifestDto(
                "1.0.0",
                52.52,
                13.405,
                "OneToOne",
                "Balanced",
                4000.0,
                ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 52.50,
                OriginSwLon: 13.38),
            [
                new TileVectorsDto(
                    "t+0000+0000",
                    [new RoadDto(1, "motorway", 2, 8.5f, [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]])],
                    [
                        new BuildingDto(1, 10f, [[20, 20], [30, 20], [30, 30], [20, 30]]),
                        new BuildingDto(2, 10f, [[40, 20], [50, 20], [50, 30], [40, 30]]),
                        new BuildingDto(3, 10f, [[60, 20], [70, 20], [70, 30], [60, 30]]),
                        new BuildingDto(4, 10f, [[80, 20], [90, 20], [90, 30], [80, 30]]),
                    ],
                    [],
                    Elevation: withElevation ? new ElevationGridDto(4, 4, new float[16]) : null)
            ]);

    [Fact]
    public void GameProbe_HandlesMissingExplicitPath()
    {
        var missing = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        var res = GameProbe.Probe(missing, "ats");
        Assert.False(res.Found);
        Assert.Equal("ats", res.GameTarget);
        Assert.Equal("American Truck Simulator", res.GameName);
        Assert.Empty(res.Dlcs);
    }

    [Fact]
    public void GameProbe_ParsesSteamLibraryFoldersVdf()
    {
        var vdf = """
        "libraryfolders"
        {
            "0" { "path" "C:\\Program Files (x86)\\Steam" }
            "1" { "path" "D:\\Games\\SteamLibrary" }
        }
        """;
        var libs = GameProbe.ParseSteamLibraryFoldersVdf(vdf);
        Assert.Equal(2, libs.Count);
        Assert.Contains(@"D:\Games\SteamLibrary", libs);
    }

    [Fact]
    public void ScsMapBuilder_ExportsAndVerifiesScsArchiveHeadless()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_test_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missingGameDir = Path.Combine(tmp, "no_game_here");
            var result = ScsMapBuilder.Export(
                MakeSampleDataset(), tmp, "demo_region", "base", "balanced",
                gameTarget: "ets2",
                gameDir: missingGameDir,
                requireInstalledGame: false);

            Assert.Equal(2, result.RoadCount); // 100m road subdivided at 75m for smooth terrain conformance
            Assert.Equal(4, result.BuildingCount);
            Assert.Equal(0, result.CutPlaneCount); // Never inject synthetic mid-tile CutPlane
            Assert.Equal(0, result.FerryPortCount); // No water -> no landlocked ferry ports!
            Assert.Equal("ets2", result.GameTarget);
            Assert.EndsWith("demo_region_ets2.scs", result.ScsArchivePath);
            Assert.True(File.Exists(result.ScsArchivePath));
            Assert.True(File.Exists(result.MetadataPath));

            var manifestText = File.ReadAllText(Path.Combine(result.StagingDir, "manifest.sii"));
            Assert.Contains("0.5.0", manifestText);

            var verify = ModVerifier.Verify(tmp, "demo_region", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.NotNull(verify.Validation);
            // Static checks alone must NEVER claim Playable Certified!
            Assert.False(verify.Validation!.PlayableCertified);
            Assert.Equal("unverified_runtime", verify.Validation.CertificationStatus);
            Assert.Equal(6, verify.Validation.Levels.Count);
            Assert.Equal("passed", verify.Validation.Levels[0].Status);
            Assert.Equal("passed", verify.Validation.Levels[1].Status);
            Assert.Equal("unverified", verify.Validation.Levels[2].Status);
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["default_kdop_item_count"]));

            // ATS verification must fail when only ETS2 was exported
            var wrongGameVerify = ModVerifier.Verify(tmp, "demo_region", "ats");
            Assert.False(wrongGameVerify.Valid);
        }
        finally
        {
            if (Directory.Exists(tmp))
            {
                Directory.Delete(tmp, recursive: true);
            }
        }
    }

    [Fact]
    public void ScsMapBuilder_ScalesBezierPatchGridWithPerfTier()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_tier_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var ds = MakeSampleDataset(withElevation: true);
            var low = ScsMapBuilder.Export(ds, tmp, "tier_low", "base", "ultra-light", "ets2", missing, false);
            var mid = ScsMapBuilder.Export(ds, tmp, "tier_mid", "base", "balanced", "ets2", missing, false);
            var high = ScsMapBuilder.Export(ds, tmp, "tier_high", "base", "high", "ets2", missing, false);
            Assert.Equal(144, low.PatchCount);  // 12x12
            Assert.Equal(324, mid.PatchCount);  // 18x18
            Assert.Equal(576, high.PatchCount); // 24x24
        }
        finally
        {
            if (Directory.Exists(tmp))
            {
                Directory.Delete(tmp, recursive: true);
            }
        }
    }

    [Fact]
    public void ScsMapBuilder_RejectsMissingTargetGameWhenRequired()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_missing_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missingDir = Path.Combine(tmp, "missing_ats");
            var ex = Assert.Throws<InvalidOperationException>(() =>
                ScsMapBuilder.Export(
                    MakeSampleDataset(), tmp, "demo_region", "base", "balanced",
                    gameTarget: "ats",
                    gameDir: missingDir,
                    requireInstalledGame: true));
            Assert.Contains("American Truck Simulator", ex.Message);
        }
        finally
        {
            if (Directory.Exists(tmp))
            {
                Directory.Delete(tmp, recursive: true);
            }
        }
    }

    [Fact]
    public void ResolveEts2Country_AndAtsState_AvoidEnclaveSwallowing()
    {
        Assert.Equal("belgium", ScsMapBuilder.ResolveEts2Country(50.8503, 4.3517));
        Assert.Equal("luxembourg", ScsMapBuilder.ResolveEts2Country(49.6116, 6.1319));
        Assert.Equal("switzerland", ScsMapBuilder.ResolveEts2Country(47.3769, 8.5417));
        Assert.Equal("liechtenstein", ScsMapBuilder.ResolveEts2Country(47.1410, 9.5209));
        Assert.Equal("austria", ScsMapBuilder.ResolveEts2Country(47.5031, 9.7471)); // Vorarlberg
        Assert.Equal("italy", ScsMapBuilder.ResolveEts2Country(45.8800, 9.2000));   // Lombardy edge
        Assert.Equal("unknown", ScsMapBuilder.ResolveEts2Country(1.3521, 103.8198)); // Singapore

        Assert.Equal("california", ScsMapBuilder.ResolveAtsState(37.7749, -122.4194));
        Assert.Equal("nevada", ScsMapBuilder.ResolveAtsState(36.1699, -115.1398));     // Las Vegas
        Assert.Equal("nevada", ScsMapBuilder.ResolveAtsState(39.5296, -119.8138));     // Reno
        Assert.Equal("arizona", ScsMapBuilder.ResolveAtsState(32.6927, -114.6277));    // Yuma
        Assert.Equal("texas", ScsMapBuilder.ResolveAtsState(31.7619, -106.4850));      // El Paso
        Assert.Equal("oklahoma", ScsMapBuilder.ResolveAtsState(35.4676, -97.5164));    // Oklahoma City
        Assert.Equal("oregon", ScsMapBuilder.ResolveAtsState(46.1879, -123.8313));     // Astoria
        Assert.Equal("texas", ScsMapBuilder.ResolveAtsState(30.2672, -97.7431));       // Austin
        Assert.Equal("washington", ScsMapBuilder.ResolveAtsState(47.6062, -122.3321)); // Seattle
        Assert.Equal("unknown", ScsMapBuilder.ResolveAtsState(52.52, 13.405));

        // Tightened EU enclaves: Chiasso & Buchs SG stay in Switzerland; Milan stays in Italy
        Assert.Equal("switzerland", ScsMapBuilder.ResolveEts2Country(45.8326, 9.0315)); // Chiasso
        Assert.Equal("switzerland", ScsMapBuilder.ResolveEts2Country(47.1674, 9.4779)); // Buchs SG
        Assert.Equal("italy", ScsMapBuilder.ResolveEts2Country(45.4642, 9.1900));       // Milan

        // Accurate European international borders (DE-FR Rhine, DE-NL-BE Vaals tri-border, LI-AT Vorarlberg, DE-PL Oder)
        Assert.Equal("france", ScsMapBuilder.ResolveEts2Country(48.5734, 7.7521));      // Strasbourg
        Assert.Equal("germany", ScsMapBuilder.ResolveEts2Country(48.5734, 7.8150));     // Kehl
        Assert.Equal("germany", ScsMapBuilder.ResolveEts2Country(50.9375, 6.9603));     // Cologne (must NOT be swallowed by France!)
        Assert.Equal("germany", ScsMapBuilder.ResolveEts2Country(50.7753, 6.0839));     // Aachen
        Assert.Equal("netherlands", ScsMapBuilder.ResolveEts2Country(50.7700, 6.0150)); // Vaals NL
        Assert.Equal("belgium", ScsMapBuilder.ResolveEts2Country(50.7170, 6.0130));     // Kelmis BE
        Assert.Equal("austria", ScsMapBuilder.ResolveEts2Country(47.2200, 9.5750));     // Tisis / Feldkirch AT
        Assert.Equal("germany", ScsMapBuilder.ResolveEts2Country(52.3471, 14.5200));    // Frankfurt (Oder) DE
        Assert.Equal("poland", ScsMapBuilder.ResolveEts2Country(52.3500, 14.5700));     // Slubice PL
    }

    [Fact]
    public void RealEts2_MultiLaneSidewalksRailingsLampsRoundaboutsAndCrossBorderSigns()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_details_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Strasbourg (FR) <-> Kehl (DE) Rhine cross-border dataset at 1:1 scale!
            // SW origin (48.555, 7.775) -> Rhine DE/FR border at lon ~7.80 runs right across X ~1840m!
            var manifest = new ManifestDto(
                "1.0.0",
                48.573,
                7.800,
                "OneToOne",
                "Balanced",
                4000.0,
                ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 48.555,
                OriginSwLon: 7.775);

            var elevVals = new float[64];
            for (var y = 0; y < 8; y++)
                for (var x = 0; x < 8; x++)
                    elevVals[y * 8 + x] = y >= 6 ? 35f : 0f; // Steep southern ramp for rural guardrail test

            var lcVals = new byte[64];
            for (var y = 0; y < 8; y++)
                for (var x = 0; x < 8; x++)
                    lcVals[y * 8 + x] = (byte)(y <= 4 ? 4 : 1); // North = urban (4), South = rural (1)

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            // 4-lane urban boulevard crossing the FR <-> DE border across X=1400..2300!
                            new RoadDto(1, "primary", 4, 14.0f, [[1200.0, 0.0, 1600.0], [2400.0, 0.0, 1600.0]]),
                            // 2-lane arterial intersecting the boulevard (triggers 2x1 junction bridging 2-lane <-> 1-lane!)
                            new RoadDto(2, "secondary", 2, 7.5f, [[1600.0, 0.0, 1000.0], [1600.0, 0.0, 2200.0]]),
                            // Narrow urban residential street with sidewalks & street lamps
                            new RoadDto(3, "residential", 2, 6.0f, [[1250.0, 0.0, 1200.0], [2000.0, 0.0, 1200.0]]),
                            // Bridge crossing the Rhine
                            new RoadDto(4, "primary", 2, 8.0f, [[1600.0, 6.0, 2000.0], [2100.0, 6.0, 2000.0]], ZLayer: 1),
                            // 4-lane divided motorway along the southern rural corridor
                            new RoadDto(5, "motorway", 4, 15.0f, [[1000.0, 25.0, 3200.0], [2400.0, 25.0, 3200.0]]),
                            // Secondary connecting south
                            new RoadDto(6, "secondary", 2, 7.5f, [[2000.0, 0.0, 1200.0], [2000.0, 0.0, 2000.0]]),
                        ],
                        [
                            new BuildingDto(1, 14f, [[1450, 1450], [1470, 1450], [1470, 1470], [1450, 1470]], Landmark: true),
                        ],
                        [new PropDto(10, "fuel", 1800.0, 0.0, 1200.0)],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "StrasbourgTest", 1400.0, 1600.0),
                            new EconomyAdminDto(2, "town", "KehlTest", 2200.0, 1600.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, elevVals),
                        Junctions:
                        [
                            new JunctionDto(1, "FourWay", 1600.0, 0.0, 1600.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                            new JunctionDto(2, "Roundabout", 1600.0, 0.0, 1200.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                        ],
                        Landcover: new LandcoverGridDto(8, 8, lcVals))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "strasbourg_kehl", "base", "balanced", "ets2", null, true);
            Assert.True(res.SidewalkRoadCount > 0, "Expected urban streets with sidewalks/curbs");
            Assert.True(res.LampRoadCount > 0, "Expected urban streets with street lamps");
            Assert.True(res.SignCount > 0, "Expected roadside speed and/or border signs");
            Assert.True(res.BorderCrossingCount >= 1, $"Expected >= 1 FR<->DE border crossing, got {res.BorderCrossingCount}");
            Assert.True(res.MultilaneRoadCount > 0, "Expected 4-lane boulevard roads preserved");
            Assert.True(res.RoundaboutCount >= 1, "Expected roundabout prefab placed");

            var verify = ModVerifier.Verify(tmp, "strasbourg_kehl", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["lane_mismatch_count"]));
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["country_border_node_count"]) >= 1,
                "FR<->DE (both UniversalRoadSafe) must emit at least one live ETS2 IsCountryBorder node!");
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["sign_count"]) >= 2);

            // Re-open archive to inspect actual serialized edges, lamps, border signs, and urban ger48 corners
            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "strasbourg_kehl.mbd"));

            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Road>(), r =>
                r.Right.RightEdge.ToString() == "un_sw_15" && r.Right.LeftEdge.ToString() == "un_sw_15");
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Road>(), r =>
                r.Right.Models.Any(m => m.Name.ToString() == "mod_ger_7"));
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Sign>(), s =>
                s.Model.ToString() is "279" or "757"); // border_de or border_fr!
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Prefab>(), p =>
                p.Model.ToString() is "mod_ger_65" or "mod_ger_50" or "mod_ger_54");
            // Verify every live country border node has two DIFFERENT country IDs
            Assert.All(map.MapItems.Values.OfType<TruckLib.ScsMap.Road>().Where(r => r.Node.IsCountryBorder), r =>
                Assert.NotEqual(r.Node.BackwardCountry, r.Node.ForwardCountry));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ScsMapBuilder_SupportsAllMapScaleTypesAndAtsTarget()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_scales_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            foreach (var (scale, expectedNormalScale) in new[] { ("OneToOne", 1), ("OneToFive", 5), ("OneToTen", 10), ("OneToNineteen", 19) })
            {
                var baseDs = MakeSampleDataset(withElevation: true);
                var ds = baseDs with { Manifest = baseDs.Manifest with { Scale = scale } };
                var modName = $"scale_{scale.ToLowerInvariant()}";
                var res = ScsMapBuilder.Export(ds, tmp, modName, "base", "ultra-light", "ets2", missing, false);
                var verify = ModVerifier.Verify(tmp, modName, "ets2");
                Assert.True(verify.Valid, $"{scale}: {verify.Message}");

                var ext = Path.Combine(tmp, $"ext_{scale}");
                System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
                var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", $"{modName}.mbd"));
                Assert.Equal(expectedNormalScale, map.NormalScale);
            }

            // Also verify ATS target export & verification cleanly
            var atsDs = MakeSampleDataset(withElevation: true) with
            {
                Manifest = MakeSampleDataset(withElevation: true).Manifest with { OriginLat = 37.77, OriginLon = -122.42, OriginSwLat = 37.75, OriginSwLon = -122.45 }
            };
            var atsRes = ScsMapBuilder.Export(atsDs, tmp, "sf_ats", "base", "ultra-light", "ats", missing, false);
            Assert.Equal("ats", atsRes.GameTarget);
            var atsVerify = ModVerifier.Verify(tmp, "sf_ats", "ats");
            Assert.True(atsVerify.Valid, atsVerify.Message);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ApproxLatLonFromWorld_MatchesSouthWestOriginAtZ4000()
    {
        var swLat = 47.0;
        var swLon = 8.5;
        var (latSouth, lonSouth) = ScsMapBuilder.ApproxLatLonFromWorld(swLat, swLon, 0.0, 4000.0, 1.0);
        Assert.Equal(swLat, latSouth, 5);
        Assert.Equal(swLon, lonSouth, 5);

        var (latNorth, lonNorth) = ScsMapBuilder.ApproxLatLonFromWorld(swLat, swLon, 0.0, 0.0, 1.0);
        Assert.True(latNorth > swLat + 0.03, $"Z=0 must be north of SW origin, got {latNorth}");
        Assert.Equal(swLon, lonNorth, 5);
    }

    [Fact]
    public void ResolveValidRegion_FallsBackWhenMissingFromCountryIds()
    {
        var ets2Ids = new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase)
        {
            ["switzerland"] = 10,
            ["germany"] = 5,
        };
        Assert.Equal("switzerland", ScsMapBuilder.ResolveValidRegion("liechtenstein", "germany", ets2Ids));
        Assert.Equal("germany", ScsMapBuilder.ResolveValidRegion("unknown", "germany", ets2Ids));

        var atsBaseIds = new Dictionary<string, byte>(StringComparer.OrdinalIgnoreCase)
        {
            ["california"] = 1,
            ["nevada"] = 2,
        };
        Assert.Equal("california", ScsMapBuilder.ResolveValidRegion("texas", "california", atsBaseIds));
        Assert.Equal("nevada", ScsMapBuilder.ResolveValidRegion("nevada", "california", atsBaseIds));
    }

    [Fact]
    public void Prefab_AppendRoad_LinksNodeReferenceToRoad()
    {
        var map = new TruckLib.ScsMap.Map();
        var ppd = new TruckLib.Models.Ppd.PrefabDescriptor();
        ppd.Nodes.Add(new TruckLib.Models.Ppd.ControlNode { Position = System.Numerics.Vector3.Zero, Direction = -System.Numerics.Vector3.UnitZ });
        ppd.Nodes.Add(new TruckLib.Models.Ppd.ControlNode { Position = new System.Numerics.Vector3(0, 0, 20), Direction = System.Numerics.Vector3.UnitZ });
        var prefab = TruckLib.ScsMap.Prefab.Add(map, new System.Numerics.Vector3(100, 0, 100), "un_14004", ppd, null);
        _ = prefab.AppendRoad(0, new System.Numerics.Vector3(100, 0, 40), "un11_2m", 10f, 10f);
        Assert.Contains(prefab.Nodes, n => n.ForwardItem is TruckLib.ScsMap.Road || n.BackwardItem is TruckLib.ScsMap.Road);
    }

    [Fact]
    public void ExportedArchive_HasZeroUtf8BomInSiiAndSuiFiles()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_nobom_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [new RoadDto(1, "motorway", 2, 8.5f, [[500.0, 0.0, 500.0], [900.0, 0.0, 500.0]])],
                        [new BuildingDto(1, 10f, [[600, 600], [620, 600], [620, 620], [600, 620]])],
                        [],
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "TestCity", 700, 500)],
                        Elevation: new ElevationGridDto(4, 4, new float[16]))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "nobom_test", "base", "ultra-light", "ets2", missing, false);
            using var archive = System.IO.Compression.ZipFile.OpenRead(res.ScsArchivePath);
            var checkedCount = 0;
            foreach (var entry in archive.Entries)
            {
                if (!entry.FullName.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                    && !entry.FullName.EndsWith(".sui", StringComparison.OrdinalIgnoreCase))
                    continue;
                using var stream = entry.Open();
                var header = new byte[3];
                var read = stream.Read(header, 0, 3);
                var hasBom = read == 3 && header[0] == 0xEF && header[1] == 0xBB && header[2] == 0xBF;
                Assert.False(hasBom, $"Entry '{entry.FullName}' unexpectedly starts with a UTF-8 BOM!");
                checkedCount++;
            }
            Assert.True(checkedCount >= 4, $"Expected >= 4 .sii/.sui entries checked, got {checkedCount}");
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void AssetCatalog_IsDlcToken_BlocksCrossGameAndDlcPrefixes()
    {
        string[] blockedEts2 = ["ne_15002", "ut_183", "az_01", "fr_01", "it_02", "balt_05", "aca_4j001", "poc_5r005", "0m006", "0q00b", "0z001", "lux_0t001", "dlc_fr_6", "blkw_100"];
        foreach (var tok in blockedEts2)
        {
            Assert.True(AssetCatalog.IsDlcToken(tok, isAts: false, strictBaseMode: true), $"Expected '{tok}' to be blocked on ETS2 base mode");
        }

        string[] allowedEts2 = ["8", "71", "108", "385", "un11_2m", "un11_sw", "un22_2m", "v2_13", "share_5"];
        foreach (var tok in allowedEts2)
        {
            Assert.False(AssetCatalog.IsDlcToken(tok, isAts: false, strictBaseMode: true), $"Expected '{tok}' to be allowed on ETS2 base mode");
        }

        // Cross-game/Academy/PoC remain blocked even in owned mode on ETS2
        Assert.True(AssetCatalog.IsDlcToken("ne_15002", isAts: false, strictBaseMode: false));
        Assert.True(AssetCatalog.IsDlcToken("ut_183", isAts: false, strictBaseMode: false));
        Assert.True(AssetCatalog.IsDlcToken("aca_4j001", isAts: false, strictBaseMode: false));
        Assert.True(AssetCatalog.IsDlcToken("poc_2x000", isAts: false, strictBaseMode: false));
    }

    [Fact]
    public void ScsMapBuilder_CalibratesMapDataSiiFromBounds()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_mapdata_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: false).Manifest,
                [
                    new TileVectorsDto(
                        "t+0001+0000",
                        [new RoadDto(1, "primary", 2, 7f, [[100.0, 0.0, 200.0], [1100.0, 0.0, 800.0]])],
                        [],
                        [])
                ]);
            var res = ScsMapBuilder.Export(ds, tmp, "mapdata_test", "base", "ultra-light", "ets2", missing, false);
            var md = File.ReadAllText(Path.Combine(res.StagingDir, "def", "map_data.sii"));

            Assert.Contains("road_color:", md);
            Assert.Contains("road_discovered_color:", md);
            Assert.Contains("job_road_color:", md);
            Assert.Contains("prefab_color:", md);
            Assert.Contains("prefab_discovered_color:", md);
            Assert.Contains("outline_color:", md);
            Assert.Contains("navigation_color:", md);
            Assert.Contains("zoom_uplift[0]:", md);
            Assert.Contains("camera_limits_min[0]:", md);
            Assert.Contains("camera_limits_max[0]:", md);
            Assert.Contains("ui_map_center:", md);
            Assert.Contains("ui_map_size:", md);
            Assert.Contains("ui_map_camera_min:", md);
            Assert.Contains("ui_map_camera_max:", md);
            // Tile t+0001+0000 has X offset +4000, so center X must NOT be 0.0
            Assert.DoesNotContain("ui_map_center: (0.0, 0.0)", md);
            Assert.Contains("ui_map_center: (4600.0, 500.0)", md);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ScsMapBuilder_ComputePrefabYawForNode0_MatchesScsRightHandedAxes()
    {
        var localNorth = new System.Numerics.Vector3(0f, 0f, -1f);
        Assert.Equal(0f, ScsMapBuilder.ComputePrefabYawForNode0(localNorth, new System.Numerics.Vector2(0f, -1f)), 4);
        Assert.Equal(-MathF.PI / 2f, ScsMapBuilder.ComputePrefabYawForNode0(localNorth, new System.Numerics.Vector2(1f, 0f)), 4);
        Assert.Equal(MathF.PI / 2f, ScsMapBuilder.ComputePrefabYawForNode0(localNorth, new System.Numerics.Vector2(-1f, 0f)), 4);
        Assert.Equal(MathF.PI, MathF.Abs(ScsMapBuilder.ComputePrefabYawForNode0(localNorth, new System.Numerics.Vector2(0f, 1f))), 4);
    }

    [Fact]
    public void AssetCatalog_RealEts2_AndExport_VerifyAuthenticityFuelAndConnectivity()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var info = AssetCatalog.Inspect(null, "base", "ets2");
        Assert.True(info.GameFound);
        Assert.NotEmpty(info.Buildings);
        Assert.NotEqual(info.RoadPrimary, info.RoadUrban);
        Assert.NotEqual(info.TerrainGrass, info.TerrainMeadow);
        Assert.NotEqual("nm_35", info.VegetationForest);

        string[] bannedTokens = ["ne_", "ut_", "az_", "aca_", "poc_", "0m", "0q", "0z"];
        string[] bannedPaths = ["asphalt_plant", "concrete_plant", "hopper", "conveyor", "drum_mixer", "batch_tower", "mobileheim", "mobile_home", "camp_cabin"];
        foreach (var b in info.Buildings)
        {
            Assert.False(bannedTokens.Any(p => b.Token.StartsWith(p, StringComparison.OrdinalIgnoreCase)),
                $"Unexpected non-EU/PoC token in ETS2 buildings: {b.Token} ({b.ModelDesc})");
            Assert.False(bannedPaths.Any(k => b.ModelDesc.Contains(k, StringComparison.OrdinalIgnoreCase)),
                $"Unexpected machinery/mobile-home in ETS2 buildings: {b.Token} ({b.ModelDesc})");
        }

        Assert.NotNull(info.PrefabPort);
        Assert.DoesNotContain("/gate", info.PrefabPort!.PpdPath, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("ticket", info.PrefabPort.PpdPath, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("toll", info.PrefabPort.PpdPath, StringComparison.OrdinalIgnoreCase);

        Assert.NotNull(info.PrefabService);
        Assert.DoesNotContain("poc", info.PrefabService!.Token, StringComparison.OrdinalIgnoreCase);

        Assert.NotNull(info.PrefabGasStation);

        // Full round-trip export with real ETS2 1.58 assets, fuel/rest props, junction, and water polygon
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_real_ets2_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[100.0, 0.0, 500.0], [1000.0, 0.0, 500.0]]),
                            new RoadDto(2, "secondary", 2, 6.5f, [[500.0, 0.0, 100.0], [500.0, 0.0, 900.0]]),
                            new RoadDto(3, "residential", 1, 5.0f, [[150.0, 0.0, 750.0], [850.0, 0.0, 750.0]]),
                        ],
                        [
                            new BuildingDto(1, 10f, [[220, 400], [240, 400], [240, 420], [220, 420]]),
                            new BuildingDto(2, 12f, [[260, 400], [280, 400], [280, 420], [260, 420]]),
                            new BuildingDto(3, 18f, [[300, 400], [320, 400], [320, 420], [300, 420]]),
                            new BuildingDto(4, 10f, [[340, 400], [360, 400], [360, 420], [340, 420]]),
                        ],
                        [
                            new PropDto(10, "fuel", 750.0, 0.0, 500.0),
                            new PropDto(11, "rest_area", 950.0, 0.0, 750.0),
                        ],
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "BerlinTest", 500.0, 500.0)],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Junctions: [new JunctionDto(1, "FourWay", 500.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2])],
                        Water: [new WaterDto(1, true, 0f, [[1200, 1200], [1600, 1200], [1600, 1500], [1200, 1500]])])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "real_ets2_v040", "base", "ultra-light", "ets2", null, true);
            Assert.True(res.FuelStationCount >= 1, $"Expected >= 1 fuel station placed, got {res.FuelStationCount}");
            Assert.True(res.AttachedJunctionConnections >= 1, $"Expected >= 1 junction/hub road attachment, got {res.AttachedJunctionConnections}");
            Assert.True(res.StarterHubConnectedToRoadGraph, "Expected starter hub to be graph-connected to the OSM road network");
            Assert.True(res.ConnectedCompanyDepots >= 1, $"Expected >= 1 graph-connected company depot, got {res.ConnectedCompanyDepots}");
            Assert.True(res.RoadCount >= 3);

            var verify = ModVerifier.Verify(tmp, "real_ets2_v040", "ets2");
            Assert.True(verify.Valid, verify.Message);

            // Confirm zero UTF-8 BOM in real exported .scs archive
            using var archive = System.IO.Compression.ZipFile.OpenRead(res.ScsArchivePath);
            foreach (var entry in archive.Entries.Where(e =>
                e.FullName.EndsWith(".sii", StringComparison.OrdinalIgnoreCase)
                || e.FullName.EndsWith(".sui", StringComparison.OrdinalIgnoreCase)))
            {
                using var s = entry.Open();
                var h = new byte[3];
                var n = s.Read(h, 0, 3);
                Assert.False(n == 3 && h[0] == 0xEF && h[1] == 0xBB && h[2] == 0xBF,
                    $"BOM found in {entry.FullName}");
            }
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void StarterHub_AndCompanyDepot_AreGraphConnectedAfterMapOpenRoundTrip()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_bfs_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[100.0, 0.0, 500.0], [1000.0, 0.0, 500.0]]),
                            new RoadDto(2, "secondary", 2, 6.5f, [[500.0, 0.0, 100.0], [500.0, 0.0, 900.0]]),
                            new RoadDto(3, "residential", 1, 5.0f, [[150.0, 0.0, 750.0], [850.0, 0.0, 750.0]]),
                        ],
                        [],
                        [
                            new PropDto(10, "fuel", 750.0, 0.0, 500.0),
                        ],
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "GraphCity", 500.0, 500.0)],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Junctions: [new JunctionDto(1, "FourWay", 500.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2])])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "bfs_roundtrip", "base", "ultra-light", "ets2", null, true);
            Assert.True(res.StarterHubConnectedToRoadGraph, "ExportResult must report StarterHubConnectedToRoadGraph == true");
            Assert.True(res.ConnectedCompanyDepots >= 1, $"Expected >= 1 connected company depot in ExportResult, got {res.ConnectedCompanyDepots}");

            var extractDir = Path.Combine(tmp, "extracted");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, extractDir);
            var archivedMbd = Path.Combine(extractDir, "map", "bfs_roundtrip.mbd");
            var reopened = TruckLib.ScsMap.Map.Open(archivedMbd);

            var report = ScsMapBuilder.VerifyStarterHubGraphReachability(reopened);
            output.WriteLine(
                $"Round-trip BFS: starterConnected={report.StarterHubConnectedToRoadGraph}, " +
                $"traversedJunction={report.TraversedJunctionToExternalRoad}, " +
                $"garRoads={report.ReachableRoadsFromGarage}, garPrefabs={report.ReachablePrefabsFromGarage}, " +
                $"companies={report.ConnectedCompanyDepots}/{report.TotalCompanyDepots}, " +
                $"fuel={report.ConnectedFuelStations}/{report.TotalFuelStations}");

            Assert.True(report.StarterHubConnectedToRoadGraph, "Garage must reach the OSM road graph after Map.Open round-trip");
            Assert.True(report.TraversedJunctionToExternalRoad, "BFS from Garage must traverse through a junction onto an external road");
            Assert.True(report.ReachableRoadsFromGarage >= 3, $"Expected >= 3 reachable roads from Garage, got {report.ReachableRoadsFromGarage}");
            Assert.True(report.ReachablePrefabsFromGarage >= 2, $"Expected >= 2 reachable prefabs from Garage, got {report.ReachablePrefabsFromGarage}");
            Assert.True(report.ConnectedCompanyDepots >= 1, $"Expected >= 1 connected company depot after Map.Open, got {report.ConnectedCompanyDepots}/{report.TotalCompanyDepots}");
            Assert.Equal(report.TotalCompanyDepots, report.ConnectedCompanyDepots);

            // Independent coordinate-level proof that BFS hits an original input OSM road (Road 1: z≈500, x∈[100,1000])
            bool IsOnOriginalOsmRoad(TruckLib.ScsMap.Road r)
            {
                var p0 = r.Node.Position;
                var p1 = r.ForwardNode.Position;
                bool onR1 = MathF.Abs(p0.Z - 500f) < 2f && MathF.Abs(p1.Z - 500f) < 2f && p0.X >= 98f && p1.X <= 1002f;
                bool onR2 = MathF.Abs(p0.X - 500f) < 2f && MathF.Abs(p1.X - 500f) < 2f && p0.Z >= 98f && p1.Z <= 902f;
                bool onR3 = MathF.Abs(p0.Z - 750f) < 2f && MathF.Abs(p1.Z - 750f) < 2f && p0.X >= 148f && p1.X <= 852f;
                return onR1 || onR2 || onR3;
            }

            var garItem = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Garage>().First();
            var garPrefab = Assert.IsType<TruckLib.ScsMap.Prefab>(garItem.Prefab);
            var (garHitOsm, garOsmCount) = CountReachableMatchingRoads(garPrefab, IsOnOriginalOsmRoad);
            Assert.True(garHitOsm, "Garage BFS after Map.Open must reach at least one original input OSM road segment");
            Assert.True(garOsmCount >= 2, $"Expected Garage BFS to reach >= 2 OSM road segments (split chain), got {garOsmCount}");

            var compItem = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Company>().First();
            var compPrefab = Assert.IsType<TruckLib.ScsMap.Prefab>(compItem.Prefab);
            var (compHitOsm, compOsmCount) = CountReachableMatchingRoads(compPrefab, IsOnOriginalOsmRoad);
            Assert.True(compHitOsm, "Company depot BFS after Map.Open must reach at least one original input OSM road segment");

            output.WriteLine($"Coordinate-verified OSM roads reached: fromGarage={garOsmCount}, fromCompany={compOsmCount}");

            // Check metadata sidecar records reachability fields
            var metaText = File.ReadAllText(res.MetadataPath);
            Assert.Contains("\"starter_hub_connected_to_road_graph\": true", metaText);
            Assert.Contains("\"connected_company_depots\":", metaText);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void StarterHub_ConnectsToOpenRoadEndpoint_WhenSegmentsAreTooShortToSplit()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_openend_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Single 40m road segment (< 54m Cross4 split threshold), forcing open-endpoint INode connection!
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [new RoadDto(1, "primary", 2, 7.5f, [[500.0, 0.0, 500.0], [540.0, 0.0, 500.0]])],
                        [],
                        [],
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "ShortRoadCity", 520.0, 500.0)],
                        Elevation: new ElevationGridDto(8, 8, new float[64]))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "openend_roundtrip", "base", "ultra-light", "ets2", null, true);
            Assert.True(res.StarterHubConnectedToRoadGraph, "Open-endpoint fallback must still connect starter hub to OSM road");

            var extractDir = Path.Combine(tmp, "extracted");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, extractDir);
            var reopened = TruckLib.ScsMap.Map.Open(Path.Combine(extractDir, "map", "openend_roundtrip.mbd"));

            var report = ScsMapBuilder.VerifyStarterHubGraphReachability(reopened);
            output.WriteLine(
                $"Open-endpoint BFS: starterConnected={report.StarterHubConnectedToRoadGraph}, " +
                $"traversedJunction={report.TraversedJunctionToExternalRoad}, " +
                $"garRoads={report.ReachableRoadsFromGarage}, garPrefabs={report.ReachablePrefabsFromGarage}, " +
                $"companies={report.ConnectedCompanyDepots}/{report.TotalCompanyDepots}");

            Assert.True(report.StarterHubConnectedToRoadGraph);
            var garItem = reopened.MapItems.Values.OfType<TruckLib.ScsMap.Garage>().First();
            var garPrefab = Assert.IsType<TruckLib.ScsMap.Prefab>(garItem.Prefab);
            var (hitOsm, osmCount) = CountReachableMatchingRoads(garPrefab, r =>
                MathF.Abs(r.Node.Position.Z - 500f) < 2f && MathF.Abs(r.ForwardNode.Position.Z - 500f) < 2f
                && MathF.Abs(r.Node.Position.X - 500f) < 2f && MathF.Abs(r.ForwardNode.Position.X - 540f) < 2f);
            Assert.True(hitOsm && osmCount >= 1, "Garage BFS must reach the exact 40m OSM road segment via open-endpoint INode merge");
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_SpawnIsGrounded_SlavesHaveZeroUnassigned_AndTwoDepotsReachable()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v050_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Two separate OSM ways meeting end-to-end (must be stitched into one continuous road!)
            // plus an inland river polygon (must NOT trigger ocean ferry ports!)
            // plus 600 buildings including landmarks (configurable budget must prioritize landmarks & roadside!)
            var buildings = new List<BuildingDto>();
            for (var i = 0; i < 600; i++)
            {
                var isLandmark = i is 590 or 591 or 592;
                var bx = isLandmark ? 180.0 + (i - 590) * 40.0 : 120.0 + (i % 30) * 35.0;
                var bz = isLandmark ? 530.0 : 540.0 + (i / 30) * 35.0;
                buildings.Add(new BuildingDto(
                    (ulong)(i + 1),
                    isLandmark ? 32f : 10f,
                    [[bx, bz], [bx + 12, bz], [bx + 12, bz + 12], [bx, bz + 12]],
                    UseKind: isLandmark ? "commercial" : "residential",
                    Landmark: isLandmark));
            }

            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[100.0, 0.0, 500.0], [500.0, 0.0, 500.0]]),
                            new RoadDto(2, "primary", 2, 7.5f, [[500.0, 0.0, 500.0], [1200.0, 0.0, 500.0]]),
                            new RoadDto(3, "secondary", 2, 6.5f, [[600.0, 0.0, 150.0], [600.0, 0.0, 950.0]]),
                        ],
                        buildings,
                        [new PropDto(10, "fuel", 850.0, 0.0, 500.0)],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "BerlinTest", 400.0, 500.0),
                            new EconomyAdminDto(2, "town", "MitteTest", 950.0, 500.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Water: [new WaterDto(1, true, 0f, [[200, 100], [1100, 100], [1100, 135], [200, 135]])])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "v050_check", "base", "balanced", "ets2", null, true, buildingBudgetPerTile: 320);

            // 1. Spawn is grounded (within [0, 3m] above Y=0 terrain, NEVER +120m!)
            Assert.NotNull(res.SpawnPosition);
            Assert.InRange(res.SpawnPosition![1], -0.5f, 3.0f);
            Assert.InRange(res.SpawnGroundClearanceM, 0.1f, 2.0f);

            // 2. Inland river must produce 0 ferry ports
            Assert.Equal(0, res.FerryPortCount);

            // 3. Configurable density budget respected & landmarks prioritized
            Assert.Equal(600, res.SourceBuildingCount);
            Assert.Equal(320, res.BuildingBudgetPerTile);
            Assert.InRange(res.BuildingCount, 260, 320);
            Assert.Equal(3, res.LandmarkBuildingCount);

            // 4. Connected garage -> >= 2 distinct company depots + 0 unassigned slaves
            Assert.True(res.HasPlayableDeliveryRoute);
            Assert.True(res.CompaniesReachableFromGarage >= 2);

            var verify = ModVerifier.Verify(tmp, "v050_check", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.NotNull(verify.Validation);
            Assert.False(verify.Validation!.PlayableCertified);
            Assert.Equal("unverified_runtime", verify.Validation.CertificationStatus);
            Assert.Empty(verify.Validation.Errors);

            // Re-open archive directly to prove 0 unassigned Garage/Company items & 0 lane-less un11_sw roads
            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "v050_check.mbd"));
            Assert.InRange(map.StartPosition.Y, -0.5f, 3.0f);
            Assert.All(map.MapItems.Values.OfType<TruckLib.ScsMap.Garage>(), g => Assert.False(string.IsNullOrWhiteSpace(g.CityName.ToString())));
            Assert.All(map.MapItems.Values.OfType<TruckLib.ScsMap.Company>(), c =>
            {
                Assert.False(string.IsNullOrWhiteSpace(c.CompanyName.ToString()));
                Assert.False(string.IsNullOrWhiteSpace(c.CityName.ToString()));
            });
            Assert.DoesNotContain(map.MapItems.Values.OfType<TruckLib.ScsMap.Road>(), r =>
                string.Equals(r.RoadType.ToString(), "un11_sw", StringComparison.OrdinalIgnoreCase));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void MaritimeFerryTerminals_EmitValidConnUnitFormat()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_ferry_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [new RoadDto(1, "primary", 2, 7.5f, [[200.0, 0.0, 500.0], [1800.0, 0.0, 500.0]])],
                        [],
                        [
                            new PropDto(1, "ferry_terminal", 300.0, 0.0, 500.0),
                            new PropDto(2, "ferry_terminal", 1700.0, 0.0, 500.0),
                        ],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "CalaisTest", 300.0, 500.0),
                            new EconomyAdminDto(2, "city", "DoverTest", 1700.0, 500.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "ferry_valid", "base", "ultra-light", "ets2", null, true);
            Assert.Equal(2, res.FerryPortCount);

            var connDir = Path.Combine(res.StagingDir, "def", "ferry", "connection");
            var connFiles = Directory.GetFiles(connDir, "*.sii");
            Assert.Equal(2, connFiles.Length);
            foreach (var cf in connFiles)
            {
                var txt = File.ReadAllText(cf);
                Assert.Contains("ferry_connection : conn.", txt);
                Assert.DoesNotContain("ferry_connection : ferry.conn.", txt);
            }

            var verify = ModVerifier.Verify(tmp, "ferry_valid", "ets2");
            Assert.True(verify.Valid, verify.Message);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_VerifyGameLog_DetectsModErrorsAndCertifiesOnlyWhenAllSixPass()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_logchk_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var res = ScsMapBuilder.Export(MakeSampleDataset(), tmp, "log_demo", "base", "balanced", "ets2", missing, false);

            // Bad ETS2 log with company/garage/ferry errors must FAIL Level 3
            var badLog = Path.Combine(tmp, "bad_game.log.txt");
            File.WriteAllText(badLog, """
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : <ERROR> Invalid source ferry name: conn.p_wf_foo
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:03.200 : <ERROR> Company item without company assignment! (100;0;100)
                00:00:03.200 : <ERROR> Garage item without city assignment! (110;0;100)
                """);
            var badCheck = ModVerifier.VerifyGameLog(badLog, tmp, "log_demo", "ets2");
            Assert.False(badCheck.Valid);
            Assert.Equal("failed", badCheck.Validation!.CertificationStatus);
            Assert.False(badCheck.Validation.PlayableCertified);

            // Clean ETS2 log with grounded spawn passes Levels 1-4, stays editor_validated until drive+save pass
            var goodLog = Path.Combine(tmp, "good_game.log.txt");
            var sx = res.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = res.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = res.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(goodLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : <ERROR> Cannot find source ferry data: ancona
                00:00:02.000 : <ERROR> Cannot find source ferry data: bari
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);
            var goodPartial = ModVerifier.VerifyGameLog(goodLog, tmp, "log_demo", "ets2");
            Assert.True(goodPartial.Valid, goodPartial.Message);
            Assert.Equal("editor_validated", goodPartial.Validation!.CertificationStatus);
            Assert.False(goodPartial.Validation.PlayableCertified);

            var fullCert = ModVerifier.VerifyGameLog(goodLog, tmp, "log_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.True(fullCert.Valid);
            Assert.Equal("playable_certified", fullCert.Validation!.CertificationStatus);
            Assert.True(fullCert.Validation.PlayableCertified);

            // Wrong map loaded while archive was merely listed MUST fail Level 3!
            var wrongMapLog = Path.Combine(tmp, "wrong_map.log.txt");
            File.WriteAllText(wrongMapLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/europe.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                """);
            var wrongMapCheck = ModVerifier.VerifyGameLog(wrongMapLog, tmp, "log_demo", "ets2");
            Assert.False(wrongMapCheck.Valid);
            Assert.Equal("failed", wrongMapCheck.Validation!.CertificationStatus);

            // Sky spawn (+120m) or far off-map spawn MUST fail Level 4 AND set Valid=false!
            var skyLog = Path.Combine(tmp, "sky_spawn.log.txt");
            var skyY = (res.SpawnPosition![1] + 120f).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(skyLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{skyY};{sz}]
                """);
            var skyCheck = ModVerifier.VerifyGameLog(skyLog, tmp, "log_demo", "ets2");
            Assert.False(skyCheck.Valid);
            Assert.Equal("failed", skyCheck.Validation!.CertificationStatus);
            Assert.Equal("failed", skyCheck.Validation.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Airborne spawn (+12m inside old 25m window) MUST fail Level 4!
            var airborneLog = Path.Combine(tmp, "airborne_12m.log.txt");
            var airY = (res.SpawnPosition![1] + 12f).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(airborneLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{airY};{sz}]
                """);
            var airborneCheck = ModVerifier.VerifyGameLog(airborneLog, tmp, "log_demo", "ets2");
            Assert.False(airborneCheck.Valid);
            Assert.Equal("failed", airborneCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Airborne initial spawn followed by a grounded recovery teleport MUST still FAIL Level 4!
            var recoveryLog = Path.Combine(tmp, "airborne_then_recovery.log.txt");
            File.WriteAllText(recoveryLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:03.900 : [actor] Initialized at [0.0;0.0;0.0]
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{airY};{sz}]
                00:00:08.000 : [actor] Teleported from [{sx};{airY};{sz}] to [{sx};{sy};{sz}]
                """);
            var recoveryCheck = ModVerifier.VerifyGameLog(recoveryLog, tmp, "log_demo", "ets2");
            Assert.False(recoveryCheck.Valid);
            Assert.Equal("failed", recoveryCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Off-road spawn 800m away at road elevation MUST fail Level 4!
            var offRoadLog = Path.Combine(tmp, "offroad_800m.log.txt");
            var farX = (res.SpawnPosition![0] + 800f).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(offRoadLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{farX};{sy};{sz}]
                """);
            var offRoadCheck = ModVerifier.VerifyGameLog(offRoadLog, tmp, "log_demo", "ets2");
            Assert.False(offRoadCheck.Valid);
            Assert.Equal("failed", offRoadCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Session isolation: target map loads, then europe.mbd loads and spawns actor -> Level 4 MUST stay unverified!
            var mixedMapLog = Path.Combine(tmp, "mixed_map.log.txt");
            File.WriteAllText(mixedMapLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:05.000 : Map '/map/europe.mbd' loading started ....
                00:00:05.100 : Map base sectors successfully loaded.
                00:00:05.110 : Map loaded
                00:00:06.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);
            var mixedCheck = ModVerifier.VerifyGameLog(mixedMapLog, tmp, "log_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.Equal("unverified", mixedCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);
            Assert.False(mixedCheck.Validation.PlayableCertified);

            // Session isolation: target map loads once cleanly, then reloads and fails -> Level 3 MUST fail!
            var secondLoadFailLog = Path.Combine(tmp, "second_load_fail.log.txt");
            File.WriteAllText(secondLoadFailLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:05.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:05.100 : <ERROR> Failed to open sector
                """);
            var secondFailCheck = ModVerifier.VerifyGameLog(secondLoadFailLog, tmp, "log_demo", "ets2");
            Assert.False(secondFailCheck.Valid);
            Assert.Equal("failed", secondFailCheck.Validation!.Levels.First(l => l.Id == "ets2_editor_validation").Status);

            // Preview initial boot economy reset (with 0 assignment errors) is a notice,
            // whereas a non-preview Economy reset - company mismatch MUST fail Level 3.
            var previewLog = Path.Combine(tmp, "preview_game.log.txt");
            File.WriteAllText(previewLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.100 : Map loaded
                00:00:02.200 : <ERROR> [fs] Failed to open file '/def/initial_save/preview/info.sii' in the read_only mode.
                00:00:02.210 : Economy reset - company mismatch
                00:00:03.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);
            var prevCheck = ModVerifier.VerifyGameLog(previewLog, tmp, "log_demo", "ets2");
            Assert.True(prevCheck.Valid, prevCheck.Message);

            var reloadMismatchLog = Path.Combine(tmp, "reload_mismatch.log.txt");
            File.WriteAllText(reloadMismatchLog, $"""
                00:00:01.000 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.100 : Map loaded
                00:00:02.210 : Economy reset - company mismatch
                """);
            var mismatchCheck = ModVerifier.VerifyGameLog(reloadMismatchLog, tmp, "log_demo", "ets2");
            Assert.False(mismatchCheck.Valid);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ComputePrefabYawForNode0_IgnoresNonNorthLocalDirWithoutDoubleTwist()
    {
        // TruckLib's Prefab.Add automatically normalizes ppd.Nodes[0].Direction onto (0, 0, -1)
        // before applying the caller's rotation; ComputePrefabYawForNode0 must return identical yaw
        // regardless of raw PPD node[0] direction (e.g. Garage 43001 (+1,0,0) or Gas 59 (-1,0,0)).
        var desiredEast = new System.Numerics.Vector2(1f, 0f);
        var yawNorth = ScsMapBuilder.ComputePrefabYawForNode0(new System.Numerics.Vector3(0f, 0f, -1f), desiredEast);
        var yawEast = ScsMapBuilder.ComputePrefabYawForNode0(new System.Numerics.Vector3(1f, 0f, 0f), desiredEast);
        var yawWest = ScsMapBuilder.ComputePrefabYawForNode0(new System.Numerics.Vector3(-1f, 0f, 0f), desiredEast);
        Assert.Equal(yawNorth, yawEast, 5);
        Assert.Equal(yawNorth, yawWest, 5);
    }

    [Fact]
    public void RealEts2_TrafficLightsOpenGatesZeroBoundariesAndSingleComponent()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_gates_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[100.0, 10.0, 500.0], [1100.0, 10.0, 500.0]]),
                            new RoadDto(2, "secondary", 2, 6.5f, [[600.0, 10.0, 100.0], [600.0, 10.0, 900.0]]),
                            new RoadDto(3, "residential", 1, 5.0f, [[600.0, 10.0, 300.0], [1000.0, 10.0, 300.0]]),
                        ],
                        [
                            new BuildingDto(1, 14f, [[250, 400], [270, 400], [270, 420], [250, 420]], Landmark: true),
                        ],
                        [new PropDto(10, "fuel", 850.0, 10.0, 500.0)],
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "BerlinGates", 600.0, 500.0)],
                        Elevation: new ElevationGridDto(8, 8, Enumerable.Repeat(10f, 64).ToArray()))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "gates_check", "base", "balanced", "ets2", null, true);
            var verify = ModVerifier.Verify(tmp, "gates_check", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["surface_road_boundary_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["prefab_boundary_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["detached_prefab_count"]));
            Assert.Equal(1, Convert.ToInt32(verify.Validation.Metrics["connected_component_count"]));

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "gates_check.mbd"));

            // Verify German 1x1 crossroads have real cr_1x1 traffic lights enabled (SemaphoreProfile == 0 -> no Benelux sng_r error!)
            var crossroads = map.MapItems.Values.OfType<TruckLib.ScsMap.Prefab>()
                .Where(p => p.Model.ToString() is "mod_ger_63" or "mod_ger_67")
                .ToList();
            Assert.NotEmpty(crossroads);
            Assert.All(crossroads, c =>
            {
                Assert.True(c.Semaphores);
                Assert.False(c.CustomSemaphores);
                Assert.Equal(0UL, c.SemaphoreProfile.Value);
                Assert.Contains(c.AdditionalParts, ap => ap.ToString() == "_semaphores");
            });

            // Verify Starter Garage 43001 connects via front driveway Node[1] with full exterior AdditionalParts
            var garPrefab = map.MapItems.Values.OfType<TruckLib.ScsMap.Garage>().First().Prefab as TruckLib.ScsMap.Prefab;
            Assert.NotNull(garPrefab);
            if (garPrefab!.Model.ToString() == "43001")
            {
                Assert.True(garPrefab.Nodes[1].BackwardItem is TruckLib.ScsMap.Road || garPrefab.Nodes[1].ForwardItem is TruckLib.ScsMap.Road);
                Assert.Contains(garPrefab.AdditionalParts, ap => ap.ToString() == "_fence");
            }

            // Verify open-gate modern depot at_0j005 connects via front driveway Node[1]
            var compPrefabs = map.MapItems.Values.OfType<TruckLib.ScsMap.Company>()
                .Select(c => c.Prefab as TruckLib.ScsMap.Prefab)
                .Where(p => p is not null)
                .ToList();
            Assert.NotEmpty(compPrefabs);
            foreach (var cp in compPrefabs)
            {
                if (cp!.Model.ToString() == "at_0j005")
                {
                    Assert.True(cp.Nodes[1].BackwardItem is TruckLib.ScsMap.Road || cp.Nodes[1].ForwardItem is TruckLib.ScsMap.Road);
                }
            }

            // Verify modern Service prefab dlc_it_170 connects via open guardrail gap Node[1]
            var srvPrefab = map.MapItems.Values.OfType<TruckLib.ScsMap.Service>()
                .Where(s => s.ServiceType != TruckLib.ScsMap.ServiceType.GasStation)
                .Select(s => s.Prefab as TruckLib.ScsMap.Prefab)
                .FirstOrDefault(p => p is not null);
            Assert.NotNull(srvPrefab);
            if (srvPrefab!.Model.ToString() == "dlc_it_170")
            {
                Assert.True(srvPrefab.Nodes[1].BackwardItem is TruckLib.ScsMap.Road || srvPrefab.Nodes[1].ForwardItem is TruckLib.ScsMap.Road);
            }

            // Verify every city has an intro cutscene CameraPoint so career boot has 0 camera errors
            var camPoints = map.MapItems.Values.OfType<TruckLib.ScsMap.CameraPoint>().ToList();
            Assert.NotEmpty(camPoints);
            Assert.Contains(camPoints, cp =>
                cp.Tags.Any(t => t.ToString() == "cutscene")
                && cp.Tags.Any(t => t.ToString().StartsWith("wf_", StringComparison.OrdinalIgnoreCase)));

            // Verify BezierPatches under prefab yards disable DetailVegetation (no grass tufts poking through concrete!)
            var padPatches = map.MapItems.Values.OfType<TruckLib.ScsMap.BezierPatch>()
                .Where(bp => !bp.DetailVegetation)
                .ToList();
            Assert.NotEmpty(padPatches);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_VerifyGameLog_DistinguishesInitialCareerBootFromReloadReset()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_career_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var res = ScsMapBuilder.Export(MakeSampleDataset(), tmp, "career_demo", "base", "balanced", "ets2", missing, false);
            var sx = res.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = res.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = res.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);

            // Clean career session: initial standalone boot triggers one-time economy init from Europe initial_save,
            // followed by first job generation, manual save, and clean save reload with ZERO economy reset.
            var cleanCareerLog = Path.Combine(tmp, "clean_career.log.txt");
            File.WriteAllText(cleanCareerLog, $"""
                00:00:01.000 : [zipfs] career_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/career_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:02.120 : Loading game state from initial save
                00:00:02.130 : Economy reset - company mismatch
                00:00:02.500 : First job selected from: eurogoodies.wf_city to stokes.wf_city2
                00:00:02.600 : [actor] Initialized at [{sx};{sy};{sz}]
                00:00:10.000 : Game save completed
                00:00:12.000 : Loading save. Type: 5, slot: 1, path: save/1/game.sii
                00:00:12.100 : Cached navigation loaded
                """);
            // Without explicit saveReloadPassed attestation, Level 6 stays unverified!
            var unattested = ModVerifier.VerifyGameLog(cleanCareerLog, tmp, "career_demo", "ets2");
            Assert.True(unattested.Valid, unattested.Message);
            Assert.Equal("unverified", unattested.Validation!.Levels.First(l => l.Id == "save_and_reload").Status);

            var ok = ModVerifier.VerifyGameLog(cleanCareerLog, tmp, "career_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.True(ok.Valid, ok.Message);
            Assert.Equal("playable_certified", ok.Validation!.CertificationStatus);
            Assert.True(ok.Validation.PlayableCertified);
            Assert.True(Convert.ToBoolean(ok.Validation.Metrics["ets2_first_job_generated"]));
            Assert.True(Convert.ToBoolean(ok.Validation.Metrics["ets2_user_save_reloaded"]));

            // Economy reset AFTER Loading save MUST fail both Level 3 and Level 6 even if -preview appeared!
            var badReloadLog = Path.Combine(tmp, "bad_reload.log.txt");
            File.WriteAllText(badReloadLog, $"""
                00:00:01.000 : [zipfs] career_demo_ets2.scs: Created, 16 entries
                00:00:01.500 : Command line: -preview career_demo
                00:00:02.000 : Map '/map/career_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:12.000 : Loading save. Type: 5, slot: 1, path: save/1/game.sii
                00:00:12.050 : Economy reset - company mismatch
                """);
            var bad = ModVerifier.VerifyGameLog(badReloadLog, tmp, "career_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.False(bad.Valid);
            Assert.Equal("failed", bad.Validation!.CertificationStatus);
            Assert.Equal("failed", bad.Validation.Levels.First(l => l.Id == "save_and_reload").Status);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void BridgeSegments_UseAsphaltTemplateWithParapetsAndZeroLookTransitionMismatch()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_bridge_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[200.0, 0.0, 600.0], [700.0, 3.0, 600.0]]),
                            new RoadDto(2, "primary", 2, 7.5f, [[700.0, 3.0, 600.0], [825.0, 3.0, 600.0], [950.0, 3.0, 600.0]], ZLayer: 1),
                            new RoadDto(3, "primary", 2, 7.5f, [[950.0, 3.0, 600.0], [1600.0, 0.0, 600.0]]),
                            new RoadDto(4, "primary", 2, 7.5f, [[700.0, 0.0, 250.0], [700.0, 3.0, 600.0]]),
                            new RoadDto(5, "primary", 2, 7.5f, [[700.0, 3.0, 600.0], [700.0, 0.0, 950.0]]),
                            new RoadDto(6, "primary", 2, 7.5f, [[950.0, 0.0, 250.0], [950.0, 3.0, 600.0]]),
                            new RoadDto(7, "primary", 2, 7.5f, [[950.0, 3.0, 600.0], [950.0, 0.0, 950.0]]),
                        ],
                        [],
                        [],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "VaduzTest", 400.0, 600.0),
                            new EconomyAdminDto(2, "city", "SchaanTest", 1400.0, 600.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "bridge_clean", "base", "balanced", "ets2", null, true);
            var verify = ModVerifier.Verify(tmp, "bridge_clean", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["look_transition_mismatch_count"]));

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "bridge_clean.mbd"));
            var roads = map.MapItems.Values.OfType<TruckLib.ScsMap.Road>().ToList();
            Assert.DoesNotContain(roads, r => string.Equals(r.RoadType.ToString(), "un11_bridge", StringComparison.OrdinalIgnoreCase));
            Assert.Contains(roads, r =>
                string.Equals(r.Right.RightEdge.ToString(), "un_crb_spec", StringComparison.OrdinalIgnoreCase)
                && r.Right.Railings.Models.Any(m => string.Equals(m.Model.ToString(), "13", StringComparison.OrdinalIgnoreCase)));
            Assert.All(roads, r => Assert.False(r.Boundary));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void FourLanePrimaryBridge_PreservesBoulevardLanesAndZeroMismatches()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_bridge4l_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 4, 14.0f, [[200.0, 0.0, 600.0], [700.0, 3.0, 600.0]]),
                            new RoadDto(2, "primary", 4, 14.0f, [[700.0, 3.0, 600.0], [820.0, 3.0, 600.0], [940.0, 3.0, 600.0]], ZLayer: 1),
                            new RoadDto(3, "primary", 4, 14.0f, [[940.0, 3.0, 600.0], [1600.0, 0.0, 600.0]]),
                            new RoadDto(4, "residential", 2, 7.0f, [[700.0, 0.0, 250.0], [700.0, 3.0, 600.0]]),
                            new RoadDto(5, "residential", 2, 7.0f, [[700.0, 3.0, 600.0], [700.0, 0.0, 950.0]]),
                            new RoadDto(6, "residential", 2, 7.0f, [[940.0, 0.0, 250.0], [940.0, 3.0, 600.0]]),
                            new RoadDto(7, "residential", 2, 7.0f, [[940.0, 3.0, 600.0], [940.0, 0.0, 950.0]]),
                        ],
                        [],
                        [],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "AachenTest", 450.0, 600.0),
                            new EconomyAdminDto(2, "city", "VaalsTest", 1350.0, 600.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "bridge_4l", "base", "balanced", "ets2", null, true);
            var verify = ModVerifier.Verify(tmp, "bridge_4l", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["lane_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["look_transition_mismatch_count"]));
            Assert.True(res.MultilaneRoadCount > 0, "Expected 4-lane boulevard & elevated bridge to preserve un22 lanes");
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_CorruptZipWithoutMetaReceipt_FailsLevel1ArchiveIntegrity()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_corruptzip_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            File.WriteAllText(Path.Combine(tmp, "broken_ets2.scs"), "NOT A VALID ZIP ARCHIVE");
            var verify = ModVerifier.Verify(tmp, "broken", "ets2");
            Assert.False(verify.Valid);
            Assert.Equal("failed", verify.Validation!.Levels.First(l => l.Id == "archive_integrity").Status);
            Assert.Equal("slovakia", ScsMapBuilder.ResolveEts2Country(48.1486, 17.1077)); // Bratislava
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ComputePrefabYawForNode_AlignsOrthogonalNode1Exactly()
    {
        var ppd = new TruckLib.Models.Ppd.PrefabDescriptor();
        // Exact ETS2 dealer20 geometry: Node[0] faces (+1,0,0), Node[1] faces (0,0,-1)
        ppd.Nodes.Add(new TruckLib.Models.Ppd.ControlNode { Position = System.Numerics.Vector3.Zero, Direction = new System.Numerics.Vector3(1f, 0f, 0f) });
        ppd.Nodes.Add(new TruckLib.Models.Ppd.ControlNode { Position = new System.Numerics.Vector3(9.44f, 0f, 20.9f), Direction = new System.Numerics.Vector3(0f, 0f, -1f) });

        foreach (var desired in new[]
        {
            new System.Numerics.Vector2(0f, -1f),
            new System.Numerics.Vector2(1f, 0f),
            new System.Numerics.Vector2(0f, 1f),
            new System.Numerics.Vector2(-1f, 0f),
            System.Numerics.Vector2.Normalize(new System.Numerics.Vector2(0.6f, -0.8f)),
        })
        {
            var yaw = ScsMapBuilder.ComputePrefabYawForNode(ppd, 1, desired);
            var actual = ScsMapBuilder.GetWorldNodeDirection(ppd, 1, yaw);
            Assert.InRange(System.Numerics.Vector2.Dot(actual, desired), 0.999f, 1.001f);
        }
    }

    [Fact]
    public void RealEts2_PlacesBrandTruckDealer_3DTunnels_AndOwnedDlcCleanly()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_dealer_tun_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[100.0, 0.0, 500.0], [700.0, 0.0, 500.0]]),
                            new RoadDto(2, "primary", 2, 7.5f, [[700.0, 0.0, 500.0], [1050.0, 0.0, 500.0]], ZLayer: -1),
                            new RoadDto(3, "primary", 2, 7.5f, [[1050.0, 0.0, 500.0], [1800.0, 0.0, 500.0]]),
                            new RoadDto(4, "secondary", 2, 6.5f, [[450.0, 0.0, 150.0], [450.0, 0.0, 950.0]]),
                            new RoadDto(5, "residential", 2, 6.0f, [[1350.0, 0.0, 150.0], [1350.0, 0.0, 950.0]]),
                        ],
                        [
                            new BuildingDto(1, 14f, [[300, 380], [320, 380], [320, 400], [300, 400]], Landmark: true),
                        ],
                        [new PropDto(10, "fuel", 1500.0, 0.0, 500.0)],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "ZurichTest", 450.0, 500.0),
                            new EconomyAdminDto(2, "town", "WinterthurTest", 1350.0, 500.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Junctions:
                        [
                            new JunctionDto(1, "FourWay", 450.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                            new JunctionDto(2, "FourWay", 1350.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                        ])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "dealer_tunnel_owned", "owned", "balanced", "ets2", null, true);
            Assert.True(res.DealerCount >= 1, $"Expected >= 1 brand truck dealer, got {res.DealerCount}");
            Assert.True(res.TunnelRoadCount >= 1, $"Expected >= 1 3D tunnel road segment, got {res.TunnelRoadCount}");
            Assert.False(res.IsLeftHandTraffic);

            var verify = ModVerifier.Verify(tmp, "dealer_tunnel_owned", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["lane_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["look_transition_mismatch_count"]));
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["dealer_count"]) >= 1);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["tunnel_road_count"]) >= 1);

            // Check city .sui declares vehicle_brands[] for the World Map truck dealer icon!
            var citySuiFiles = Directory.GetFiles(Path.Combine(res.StagingDir, "def", "city"), "*.sui");
            Assert.Contains(citySuiFiles, f => File.ReadAllText(f).Contains("vehicle_brands[]:", StringComparison.Ordinal));

            // Re-open archive to confirm 3D tunnel railing.37, RoadResolution.Normal (15m step), & zero terrain quads on tunnel segment
            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "dealer_tunnel_owned.mbd"));
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Road>(), r =>
                r.Resolution == TruckLib.ScsMap.RoadResolution.Normal
                && r.Left.Railings.Models.Any(m => m.Model.ToString() is "37" or "28")
                && r.Right.Terrain.Size == 0
                && r.Left.Terrain.Size == 0);
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Prefab>(), p =>
                p.Model.ToString().StartsWith("dealer", StringComparison.OrdinalIgnoreCase)
                && p.Nodes.Any(n => n.BackwardItem is TruckLib.ScsMap.Road || n.ForwardItem is TruckLib.ScsMap.Road));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_LeftHandTraffic_UkRegion_UsesUkCountryLhdJunctionsAndLeftLaneSpawn()
    {
        Assert.True(ScsMapBuilder.IsLeftHandDrivingRegion(51.5074, -0.1278));  // London UK
        Assert.True(ScsMapBuilder.IsLeftHandDrivingRegion(53.3498, -6.2603));  // Dublin IE
        Assert.True(ScsMapBuilder.IsLeftHandDrivingRegion(35.6762, 139.6503)); // Tokyo JP
        Assert.True(ScsMapBuilder.IsLeftHandDrivingRegion(1.3521, 103.8198));  // Singapore SG
        Assert.True(ScsMapBuilder.IsLeftHandDrivingRegion(-33.8688, 151.2093));// Sydney AU
        Assert.False(ScsMapBuilder.IsLeftHandDrivingRegion(52.5200, 13.4050)); // Berlin DE
        Assert.False(ScsMapBuilder.IsLeftHandDrivingRegion(40.7128, -74.0060));// New York US
        Assert.False(ScsMapBuilder.IsLeftHandDrivingRegion(37.5665, 126.9780));// Seoul KR (RHD!)
        Assert.False(ScsMapBuilder.IsLeftHandDrivingRegion(50.9513, 1.8587));  // Calais FR (RHD!)
        Assert.False(ScsMapBuilder.IsLeftHandDrivingRegion(25.0330, 121.5654));// Taipei TW (RHD!)

        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_uk_lhd_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var manifest = new ManifestDto(
                "1.0.0",
                51.1279,
                1.3134, // Dover, UK
                "OneToOne",
                "Balanced",
                4000.0,
                ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 51.110,
                OriginSwLon: 1.290);

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[200.0, 0.0, 600.0], [1400.0, 0.0, 600.0]]),
                            new RoadDto(2, "secondary", 2, 6.5f, [[800.0, 0.0, 200.0], [800.0, 0.0, 1100.0]]),
                            new RoadDto(3, "residential", 2, 6.0f, [[400.0, 0.0, 900.0], [1200.0, 0.0, 900.0]]),
                        ],
                        [
                            new BuildingDto(1, 12f, [[650, 480], [670, 480], [670, 500], [650, 500]]),
                        ],
                        [new PropDto(10, "fuel", 1150.0, 0.0, 600.0)],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "DoverTest", 800.0, 600.0),
                            new EconomyAdminDto(2, "town", "FolkestoneTest", 1250.0, 600.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Junctions:
                        [
                            new JunctionDto(1, "FourWay", 800.0, 0.0, 600.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                        ])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "dover_uk_lhd", "base", "balanced", "ets2", null, true);
            Assert.True(res.IsLeftHandTraffic, "Dover UK must activate Left-Hand Traffic mode");

            var verify = ModVerifier.Verify(tmp, "dover_uk_lhd", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["lane_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["look_transition_mismatch_count"]));

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "dover_uk_lhd.mbd"));
            // UK country_id is 10 in base ETS2 def/country/uk.sui
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Road>(), r => r.Node.ForwardCountry == 10);
            Assert.Contains(map.MapItems.Values.OfType<TruckLib.ScsMap.Prefab>(), p =>
                p.Model.ToString() is "259" or "24uk" or "19uk" or "22uk" or "217");
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ResolveAllEuropeAndNorthAmerica_PlusAtsFeatureParityExport()
    {
        // Expanded 34-country Europe coverage
        Assert.Equal("spain", ScsMapBuilder.ResolveEts2Country(40.4168, -3.7038));      // Madrid
        Assert.Equal("portugal", ScsMapBuilder.ResolveEts2Country(38.7223, -9.1393));   // Lisbon
        Assert.Equal("sweden", ScsMapBuilder.ResolveEts2Country(59.3293, 18.0686));     // Stockholm
        Assert.Equal("norway", ScsMapBuilder.ResolveEts2Country(59.9139, 10.7522));     // Oslo
        Assert.Equal("finland", ScsMapBuilder.ResolveEts2Country(60.1699, 24.9384));    // Helsinki
        Assert.Equal("estonia", ScsMapBuilder.ResolveEts2Country(59.4370, 24.7536));    // Tallinn
        Assert.Equal("latvia", ScsMapBuilder.ResolveEts2Country(56.9496, 24.1052));     // Riga
        Assert.Equal("lithuania", ScsMapBuilder.ResolveEts2Country(54.6872, 25.2797));  // Vilnius
        Assert.Equal("romania", ScsMapBuilder.ResolveEts2Country(44.4268, 26.1025));    // Bucharest
        Assert.Equal("bulgaria", ScsMapBuilder.ResolveEts2Country(42.6977, 23.3219));   // Sofia
        Assert.Equal("greece", ScsMapBuilder.ResolveEts2Country(37.9838, 23.7275));     // Athens
        Assert.Equal("croatia", ScsMapBuilder.ResolveEts2Country(45.8150, 15.9819));    // Zagreb
        Assert.Equal("slovenia", ScsMapBuilder.ResolveEts2Country(46.0569, 14.5058));   // Ljubljana
        Assert.Equal("turkey", ScsMapBuilder.ResolveEts2Country(41.0082, 28.9784));     // Istanbul
        Assert.Equal("uk", ScsMapBuilder.ResolveEts2Country(51.5074, -0.1278));         // London
        Assert.Equal("uk", ScsMapBuilder.ResolveEts2Country(50.8225, -0.1372));         // Brighton (must match LHD!)
        Assert.True(ScsMapBuilder.IsLeftHandDrivingRegion(50.8225, -0.1372));
        Assert.Equal("spain", ScsMapBuilder.ResolveEts2Country(41.3851, 2.1734));       // Barcelona (south of Pyrenees!)
        Assert.Equal("france", ScsMapBuilder.ResolveEts2Country(42.6986, 2.8956));      // Perpignan (north of Pyrenees!)
        Assert.Equal("ireland", ScsMapBuilder.ResolveEts2Country(53.3498, -6.2603));    // Dublin

        // Expanded 50 US states + DC + Canada + Mexico coverage
        Assert.Equal("new_york", ScsMapBuilder.ResolveAtsState(40.7128, -74.0060));     // NYC
        Assert.Equal("maryland", ScsMapBuilder.ResolveAtsState(39.2904, -76.6122));     // Baltimore (north of Potomac!)
        Assert.Equal("virginia", ScsMapBuilder.ResolveAtsState(37.5407, -77.4360));     // Richmond
        Assert.Equal("florida", ScsMapBuilder.ResolveAtsState(25.7617, -80.1918));      // Miami
        Assert.Equal("illinois", ScsMapBuilder.ResolveAtsState(41.8781, -87.6298));     // Chicago
        Assert.Equal("georgia", ScsMapBuilder.ResolveAtsState(33.7490, -84.3880));      // Atlanta
        Assert.Equal("massachusetts", ScsMapBuilder.ResolveAtsState(42.3601, -71.0589));// Boston
        Assert.Equal("ohio", ScsMapBuilder.ResolveAtsState(39.9612, -82.9988));         // Columbus
        Assert.Equal("colorado", ScsMapBuilder.ResolveAtsState(39.7392, -104.9903));    // Denver
        Assert.Equal("alaska", ScsMapBuilder.ResolveAtsState(61.2181, -149.9003));      // Anchorage
        Assert.Equal("hawaii", ScsMapBuilder.ResolveAtsState(21.3069, -157.8583));      // Honolulu
        Assert.Equal("dc", ScsMapBuilder.ResolveAtsState(38.9072, -77.0369));           // Washington DC
        Assert.Equal("bc", ScsMapBuilder.ResolveAtsState(49.2827, -123.1207));          // Vancouver BC
        Assert.Equal("ontario", ScsMapBuilder.ResolveAtsState(43.6532, -79.3832));      // Toronto ON
        Assert.Equal("mexico", ScsMapBuilder.ResolveAtsState(25.6866, -100.3161));      // Monterrey MX

        // Lane-count-aware ATS multi-lane half-widths (never collapse 3-lane/2-lane ATS freeways to 4.95m!)
        Assert.Equal(15.25f, ScsMapBuilder.GetRoadHalfWidthM("us_hw_3"));
        Assert.Equal(10.70f, ScsMapBuilder.GetRoadHalfWidthM("us_hw_2"));
        Assert.Equal(10.70f, ScsMapBuilder.GetRoadHalfWidthM("us_city_2"));
        Assert.Equal(4.95f, ScsMapBuilder.GetRoadHalfWidthM("us_pri_1"));

        // Verify ATS catalog mock & full headless ATS feature parity export (multi-lane, lamps, tunnel, US speed signs)
        var atsMock = AssetCatalog.MockForTarget("ats");
        Assert.Equal("us_hw_3", atsMock.RoadMotorway3);
        Assert.Equal("us_hw_2", atsMock.RoadMotorway);
        Assert.Equal("us_city_2", atsMock.RoadBoulevard);
        Assert.Equal("kenworth", atsMock.DealerBrand);
        Assert.Equal("us_tun_1", atsMock.RailingTunnel1Lane);
        Assert.Equal("us_lamp_1", atsMock.RoadModelLamp);
        Assert.True(atsMock.CountryIds!.Count >= 55, "ATS catalog must map all 50 US states + DC + CA/MX");

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_ats_parity_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var lcUrban = Enumerable.Repeat((byte)4, 64).ToArray();
            var manifest = new ManifestDto(
                "1.0.0", 34.0522, -118.2437, "OneToOne", "Balanced", 4000.0, ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 34.03, OriginSwLon: -118.27);
            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            // Continuous connected 4-lane US freeway + tunnel bore forming the backbone!
                            new RoadDto(1, "motorway", 4, 15.0f, [[200.0, 0.0, 500.0], [1800.0, 0.0, 500.0]]),
                            new RoadDto(2, "motorway", 4, 15.0f, [[1800.0, 0.0, 500.0], [2300.0, 0.0, 500.0]], ZLayer: -1),
                            new RoadDto(3, "primary", 4, 14.0f, [[2300.0, 0.0, 500.0], [3100.0, 0.0, 500.0]]),
                        ],
                        [new BuildingDto(1, 16f, [[520, 420], [540, 420], [540, 440], [520, 440]], Landmark: true)],
                        [new PropDto(10, "fuel", 1100.0, 0.0, 500.0)],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "LosAngelesTest", 900.0, 500.0),
                            new EconomyAdminDto(2, "town", "PasadenaTest", 2600.0, 500.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Landcover: new LandcoverGridDto(8, 8, lcUrban))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "la_ats_parity", "base", "balanced", "ats", missing, false);
            Assert.Equal("ats", res.GameTarget);
            Assert.True(res.MultilaneRoadCount > 0, "ATS motorway must preserve multi-lane template");
            Assert.True(res.LampRoadCount > 0, "ATS urban streets must receive street lamps");
            Assert.True(res.TunnelRoadCount >= 1, "ATS tunnel must emit tunnel railing");
            Assert.True(res.SignCount > 0, "ATS roads must receive speed signs");

            var verify = ModVerifier.Verify(tmp, "la_ats_parity", "ats");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["lane_mismatch_count"]));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    private static (bool HitAny, int MatchCount) CountReachableMatchingRoads(
        TruckLib.ScsMap.Prefab startPrefab,
        Predicate<TruckLib.ScsMap.Road> isMatch)
    {
        var visited = new HashSet<ulong> { startPrefab.Uid };
        var queue = new Queue<TruckLib.ScsMap.MapItem>();
        queue.Enqueue(startPrefab);
        var matchCount = 0;

        while (queue.Count > 0)
        {
            var cur = queue.Dequeue();
            if (cur is TruckLib.ScsMap.Prefab pf)
            {
                foreach (var n in pf.Nodes)
                {
                    Enqueue(n.ForwardItem);
                    Enqueue(n.BackwardItem);
                }
            }
            else if (cur is TruckLib.ScsMap.Road rd)
            {
                if (isMatch(rd)) matchCount++;
                Enqueue(rd.Node.ForwardItem);
                Enqueue(rd.Node.BackwardItem);
                Enqueue(rd.ForwardNode.ForwardItem);
                Enqueue(rd.ForwardNode.BackwardItem);
            }
        }
        return (matchCount > 0, matchCount);

        void Enqueue(TruckLib.ScsMap.IMapObject? obj)
        {
            if (obj is TruckLib.ScsMap.Road or TruckLib.ScsMap.Prefab
                && obj is TruckLib.ScsMap.MapItem mi
                && visited.Add(mi.Uid))
            {
                queue.Enqueue(mi);
            }
        }
    }
}

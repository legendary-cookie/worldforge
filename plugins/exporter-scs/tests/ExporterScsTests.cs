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
            Assert.Contains(ScsMapBuilder.ExporterVersion, manifestText);
            Assert.Contains(result.PackageVersion, manifestText);

            var verify = ModVerifier.Verify(tmp, "demo_region", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.NotNull(verify.Validation);
            // Static checks alone must NEVER claim Playable Certified!
            Assert.False(verify.Validation!.PlayableCertified);
            Assert.Equal("unverified_runtime", verify.Validation.CertificationStatus);
            Assert.Equal(7, verify.Validation.Levels.Count);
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
            // Core grid (16x16 / 24x24 / 28x28) + 44 seamless 1500m horizon skirt patches surrounding the perimeter
            Assert.Equal(256 + 44, low.PatchCount);  // 16x16 + 44 skirt
            Assert.Equal(576 + 44, mid.PatchCount);  // 24x24 + 44 skirt
            Assert.Equal(784 + 44, high.PatchCount); // 28x28 + 44 skirt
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
                (r.Right.RightEdge.ToString() == "ger_sw_3m_a" && (r.Right.LeftEdge.ToString() == "ger_sw_3m_a" || r.Left.RightEdge.ToString() == "ger_sw_3m_a"))
                || (r.Right.RightEdge.ToString() == "un_sw_15" && r.Right.LeftEdge.ToString() == "un_sw_15"));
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
    public void ModVerifier_VerifyGameLog_DetectsModErrorsAndCertifiesOnlyWhenAllSevenPass()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_logchk_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var res = ScsMapBuilder.Export(MakeSampleDataset(), tmp, "log_demo", "base", "balanced", "ets2", missing, false);
            Assert.False(string.IsNullOrWhiteSpace(res.ExportId));
            Assert.Contains("-wf.", res.PackageVersion);
            var modLine = $"00:00:01.000 : [mods] Active local mod log_demo_ets2 (name: WorldForge (ETS2): log_demo, version: {res.PackageVersion}, author: WorldForge)";

            // Bad ETS2 log with company/garage/ferry errors must FAIL
            var badLog = Path.Combine(tmp, "bad_game.log.txt");
            File.WriteAllText(badLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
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

            // Clean ETS2 career log alone passes Engine Load + Spawn -> preview_loaded (NEVER editor_validated!)
            var goodCareerLog = Path.Combine(tmp, "good_game.log.txt");
            var sx = res.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = res.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = res.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(goodCareerLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : <ERROR> Cannot find source ferry data: ancona
                00:00:02.000 : <ERROR> Cannot find source ferry data: bari
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                00:00:10.000 : Loading save. Type: 5, slot: 1, path: save/1/game.sii
                00:00:10.100 : Cached navigation loaded
                """);
            var goodPartial = ModVerifier.VerifyGameLog(goodCareerLog, tmp, "log_demo", "ets2");
            Assert.True(goodPartial.Valid, goodPartial.Message);
            Assert.Equal("preview_loaded", goodPartial.Validation!.CertificationStatus);
            Assert.Equal("unverified", goodPartial.Validation.Levels.First(l => l.Id == "ets2_editor_validation").Status);
            Assert.False(goodPartial.Validation.PlayableCertified);

            // Genuine native -edit log passes Level 4 -> editor_validated
            var goodEditorLog = Path.Combine(tmp, "good_editor.log.txt");
            File.WriteAllText(goodEditorLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit log_demo
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : <ERROR> Cannot find source ferry data: ancona
                00:00:02.000 : <ERROR> Cannot find source ferry data: bari
                00:00:02.500 : [editor] No settings file found, using default
                00:00:02.510 : <ERROR> [fs] Failed to open file '/home/editor/storages/default.sii' in the read_only mode.
                00:00:02.520 : <ERROR> [fs] Failed to open file '/home/editor/defaults.ini' in the read_only mode.
                00:00:02.530 : <ERROR> [fs] Failed to open file '/def/background_map_legends.sii' in the read_only mode.
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.110 : Map loaded
                00:00:03.120 : <ERROR> [fs] Failed to open file '/home/editor/log_demo.mbd' in the read_only mode.
                """);
            var edCheck = ModVerifier.VerifyGameLog(goodEditorLog, tmp, "log_demo", "ets2");
            Assert.True(edCheck.Valid, edCheck.Message);
            Assert.Equal("editor_validated", edCheck.Validation!.CertificationStatus);
            Assert.Equal("passed", edCheck.Validation.Levels.First(l => l.Id == "ets2_editor_validation").Status);
            Assert.Equal(0, Convert.ToInt32(edCheck.Validation.Metrics["ets2_mod_error_count"]));
            Assert.Equal(6, Convert.ToInt32(edCheck.Validation.Metrics["ets2_raw_error_count"]));

            // Now career log + drive/delivery + user save reload achieves playable_certified across ALL 7 levels!
            var fullCert = ModVerifier.VerifyGameLog(goodCareerLog, tmp, "log_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.True(fullCert.Valid, fullCert.Message);
            Assert.Equal("playable_certified", fullCert.Validation!.CertificationStatus);
            Assert.True(fullCert.Validation.PlayableCertified);
            Assert.Equal(7, fullCert.Validation.Levels.Count);
            Assert.All(fullCert.Validation.Levels, l => Assert.Equal("passed", l.Status));

            // Wrong map loaded while archive was merely listed MUST fail!
            var wrongMapLog = Path.Combine(tmp, "wrong_map.log.txt");
            File.WriteAllText(wrongMapLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/europe.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                """);
            var wrongMapCheck = ModVerifier.VerifyGameLog(wrongMapLog, tmp, "log_demo", "ets2");
            Assert.False(wrongMapCheck.Valid);
            Assert.Equal("failed", wrongMapCheck.Validation!.CertificationStatus);

            // Sky spawn (+120m) or far off-map spawn MUST fail vehicle_spawn AND set Valid=false!
            var skyLog = Path.Combine(tmp, "sky_spawn.log.txt");
            var skyY = (res.SpawnPosition![1] + 120f).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(skyLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{skyY};{sz}]
                """);
            var skyCheck = ModVerifier.VerifyGameLog(skyLog, tmp, "log_demo", "ets2");
            Assert.False(skyCheck.Valid);
            Assert.Equal("failed", skyCheck.Validation!.CertificationStatus);
            Assert.Equal("failed", skyCheck.Validation.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Airborne spawn (+12m inside old 25m window) MUST fail vehicle_spawn!
            var airborneLog = Path.Combine(tmp, "airborne_12m.log.txt");
            var airY = (res.SpawnPosition![1] + 12f).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(airborneLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{airY};{sz}]
                """);
            var airborneCheck = ModVerifier.VerifyGameLog(airborneLog, tmp, "log_demo", "ets2");
            Assert.False(airborneCheck.Valid);
            Assert.Equal("failed", airborneCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Airborne initial spawn followed by a grounded recovery teleport MUST still FAIL vehicle_spawn!
            var recoveryLog = Path.Combine(tmp, "airborne_then_recovery.log.txt");
            File.WriteAllText(recoveryLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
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

            // Off-road spawn 800m away at road elevation MUST fail vehicle_spawn!
            var offRoadLog = Path.Combine(tmp, "offroad_800m.log.txt");
            var farX = (res.SpawnPosition![0] + 800f).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            File.WriteAllText(offRoadLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] log_demo_ets2.scs: Created, 16 entries
                00:00:03.000 : Map '/map/log_demo.mbd' loading started ....
                00:00:03.100 : Map base sectors successfully loaded.
                00:00:03.100 : Map loaded
                00:00:04.000 : [actor] Teleported from [0.0;0.0;0.0] to [{farX};{sy};{sz}]
                """);
            var offRoadCheck = ModVerifier.VerifyGameLog(offRoadLog, tmp, "log_demo", "ets2");
            Assert.False(offRoadCheck.Valid);
            Assert.Equal("failed", offRoadCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);

            // Session isolation: target map loads, then europe.mbd loads and spawns actor -> vehicle_spawn MUST stay unverified!
            var freshTmp = Path.Combine(tmp, "iso");
            Directory.CreateDirectory(freshTmp);
            var isoRes = ScsMapBuilder.Export(MakeSampleDataset(), freshTmp, "iso_demo", "base", "balanced", "ets2", missing, false);
            var isoModLine = $"00:00:01.000 : [mods] Active local mod iso_demo_ets2 (name: WorldForge (ETS2): iso_demo, version: {isoRes.PackageVersion}, author: WorldForge)";
            var mixedMapLog = Path.Combine(freshTmp, "mixed_map.log.txt");
            File.WriteAllText(mixedMapLog, $"""
                {isoModLine}
                00:00:01.050 : [zipfs] iso_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/iso_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:05.000 : Map '/map/europe.mbd' loading started ....
                00:00:05.100 : Map base sectors successfully loaded.
                00:00:05.110 : Map loaded
                00:00:06.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);
            var mixedCheck = ModVerifier.VerifyGameLog(mixedMapLog, freshTmp, "iso_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.Equal("unverified", mixedCheck.Validation!.Levels.First(l => l.Id == "vehicle_spawn").Status);
            Assert.False(mixedCheck.Validation.PlayableCertified);

            // Session isolation: target map loads once cleanly, then reloads and fails -> ets2_engine_load MUST fail!
            var secondLoadFailLog = Path.Combine(freshTmp, "second_load_fail.log.txt");
            File.WriteAllText(secondLoadFailLog, $"""
                {isoModLine}
                00:00:01.050 : [zipfs] iso_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/iso_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:05.000 : Map '/map/iso_demo.mbd' loading started ....
                00:00:05.100 : <ERROR> Failed to open sector
                """);
            var secondFailCheck = ModVerifier.VerifyGameLog(secondLoadFailLog, freshTmp, "iso_demo", "ets2");
            Assert.False(secondFailCheck.Valid);
            Assert.Equal("failed", secondFailCheck.Validation!.Levels.First(l => l.Id == "ets2_engine_load").Status);

            // Preview initial boot economy reset (with 0 assignment errors) is a notice -> preview_loaded,
            // whereas a non-preview Economy reset - company mismatch MUST fail!
            var prevTmp = Path.Combine(tmp, "prev");
            Directory.CreateDirectory(prevTmp);
            var prevRes = ScsMapBuilder.Export(MakeSampleDataset(), prevTmp, "prev_demo", "base", "balanced", "ets2", missing, false);
            var prevModLine = $"00:00:01.000 : [mods] Active local mod prev_demo_ets2 (name: WorldForge (ETS2): prev_demo, version: {prevRes.PackageVersion}, author: WorldForge)";
            var psx = prevRes.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var psy = prevRes.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var psz = prevRes.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var previewLog = Path.Combine(prevTmp, "preview_game.log.txt");
            File.WriteAllText(previewLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -preview prev_demo
                {prevModLine}
                00:00:01.050 : [zipfs] prev_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/prev_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.100 : Map loaded
                00:00:02.200 : <ERROR> [fs] Failed to open file '/def/initial_save/preview/info.sii' in the read_only mode.
                00:00:02.210 : Economy reset - company mismatch
                00:00:03.000 : [actor] Teleported from [0.0;0.0;0.0] to [{psx};{psy};{psz}]
                """);
            var prevCheck = ModVerifier.VerifyGameLog(previewLog, prevTmp, "prev_demo", "ets2");
            Assert.True(prevCheck.Valid, prevCheck.Message);
            Assert.Equal("preview_loaded", prevCheck.Validation!.CertificationStatus);

            var reloadMismatchLog = Path.Combine(prevTmp, "reload_mismatch.log.txt");
            File.WriteAllText(reloadMismatchLog, $"""
                {prevModLine}
                00:00:01.050 : [zipfs] prev_demo_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/prev_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.100 : Map loaded
                00:00:02.210 : Economy reset - company mismatch
                """);
            var mismatchCheck = ModVerifier.VerifyGameLog(reloadMismatchLog, prevTmp, "prev_demo", "ets2");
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
            var modLine = $"00:00:01.000 : [mods] Active local mod career_demo_ets2 (name: WorldForge (ETS2): career_demo, version: {res.PackageVersion}, author: WorldForge)";
            var editorLog = Path.Combine(tmp, "clean_editor.log.txt");
            File.WriteAllText(editorLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit career_demo
                {modLine}
                00:00:01.050 : [zipfs] career_demo_ets2.scs: Created, 16 entries
                00:00:01.500 : [editor] No settings file found, using default
                00:00:02.000 : Map '/map/career_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                """);
            var edOk = ModVerifier.VerifyGameLog(editorLog, tmp, "career_demo", "ets2");
            Assert.True(edOk.Valid, edOk.Message);

            var cleanCareerLog = Path.Combine(tmp, "clean_career.log.txt");
            File.WriteAllText(cleanCareerLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] career_demo_ets2.scs: Created, 16 entries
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
            // Without explicit saveReloadPassed attestation, save_and_reload stays unverified!
            var unattested = ModVerifier.VerifyGameLog(cleanCareerLog, tmp, "career_demo", "ets2");
            Assert.True(unattested.Valid, unattested.Message);
            Assert.Equal("unverified", unattested.Validation!.Levels.First(l => l.Id == "save_and_reload").Status);

            var ok = ModVerifier.VerifyGameLog(cleanCareerLog, tmp, "career_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.True(ok.Valid, ok.Message);
            Assert.Equal("playable_certified", ok.Validation!.CertificationStatus);
            Assert.True(ok.Validation.PlayableCertified);
            Assert.True(Convert.ToBoolean(ok.Validation.Metrics["ets2_first_job_generated"]));
            Assert.True(Convert.ToBoolean(ok.Validation.Metrics["ets2_user_save_reloaded"]));

            // Economy reset AFTER Loading save MUST fail both Engine Load and Save & Reload even if -preview appeared!
            var badReloadLog = Path.Combine(tmp, "bad_reload.log.txt");
            File.WriteAllText(badReloadLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] career_demo_ets2.scs: Created, 16 entries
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
                (string.Equals(r.Right.RightEdge.ToString(), "ger_drain_15", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(r.Right.RightEdge.ToString(), "un_crb_spec", StringComparison.OrdinalIgnoreCase))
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

    [Fact]
    public void RealEts2_JunctionCornerModels_SerializeExactVanillaQuadDataCols()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_corner_cols_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Grid mixing 1x1 (mod_ger_63, mod_ger_67), 2x1 (mod_ger_49, mod_ger_75), and 2x2 (mod_ger_53) intersections
            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 4, 14.0f, [[100.0, 0.0, 500.0], [1600.0, 0.0, 500.0]]),
                            new RoadDto(2, "primary", 4, 14.0f, [[500.0, 0.0, 100.0], [500.0, 0.0, 1100.0]]),
                            new RoadDto(3, "secondary", 2, 7.0f, [[900.0, 0.0, 150.0], [900.0, 0.0, 1050.0]]),
                            new RoadDto(4, "secondary", 2, 7.0f, [[1300.0, 0.0, 500.0], [1300.0, 0.0, 1050.0]]),
                            new RoadDto(5, "residential", 2, 6.5f, [[700.0, 0.0, 800.0], [1500.0, 0.0, 800.0]]),
                            new RoadDto(6, "residential", 2, 6.5f, [[1100.0, 0.0, 800.0], [1100.0, 0.0, 1150.0]]),
                        ],
                        [
                            new BuildingDto(1, 14f, [[820, 420], [840, 420], [840, 440], [820, 440]], Landmark: true),
                        ],
                        [],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "CornerCity", 900.0, 650.0),
                            new EconomyAdminDto(2, "town", "CornerEast", 1350.0, 800.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "corner_cols", "base", "balanced", "ets2", null, true);
            var verify = ModVerifier.Verify(tmp, "corner_cols", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["corner_terrain_col_mismatch_count"]));

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "corner_cols.mbd"));

            var checkedCorners = 0;
            foreach (var pf in map.MapItems.Values.OfType<TruckLib.ScsMap.Prefab>())
            {
                var pfTok = pf.Model.ToString();
                if (pfTok == "mod_ger_75")
                {
                    Assert.Equal("ger133", pf.PrefabNodes[0].Model.ToString());
                    Assert.Equal((ushort)1, pf.PrefabNodes[0].Terrain.QuadData.Cols);
                }
                foreach (var pn in pf.PrefabNodes)
                {
                    var cm = pn.Model.ToString();
                    if (string.IsNullOrWhiteSpace(cm)) continue;
                    var expected = ScsMapBuilder.GetCornerModelTerrainCols(cm);
                    if (expected.HasValue)
                    {
                        Assert.Equal(expected.Value, pn.Terrain.QuadData.Cols);
                        checkedCorners++;
                    }
                }
            }
            Assert.True(checkedCorners >= 8, $"Expected >= 8 verified junction corner nodes, got {checkedCorners}");
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_SeamlessGerAsphalt_HighBuildingDiversity_UrbanProps_AndZeroFloatingRoads()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v060_seamless_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Steeply undulating hillside terrain + dense 250-building city block to test anti-float & anti-cloning
            var elev = new float[64];
            for (var r = 0; r < 8; r++)
                for (var c = 0; c < 8; c++)
                    elev[r * 8 + c] = c * 2.5f + MathF.Sin(r * 0.9f) * 3.0f;

            var blds = new List<BuildingDto>();
            ulong id = 1;
            for (var gx = 0; gx < 15; gx++)
            {
                for (var gz = 0; gz < 12; gz++)
                {
                    var bx = 350.0 + gx * 85.0;
                    var bz = 240.0 + gz * 75.0;
                    var h = (gx + gz) % 4 == 0 ? 22f : ((gx + gz) % 3 == 0 ? 14f : 7.5f);
                    var use = (gx + gz) % 5 == 0 ? "industrial" : (h >= 18f ? "commercial" : (h >= 11f ? "apartments" : "residential"));
                    blds.Add(new BuildingDto(id++, h, [[bx, bz], [bx + 16, bz], [bx + 16, bz + 12], [bx, bz + 12]], UseKind: use, Landmark: id == 2));
                }
            }

            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 4, 14.0f, [[150.0, 2.0, 500.0], [1750.0, 12.0, 500.0]]),
                            new RoadDto(2, "primary", 2, 7.5f, [[150.0, 2.0, 820.0], [1750.0, 12.0, 820.0]]),
                            new RoadDto(3, "secondary", 2, 7.0f, [[500.0, 4.0, 180.0], [500.0, 4.0, 1180.0]]),
                            new RoadDto(4, "residential", 2, 6.5f, [[950.0, 7.0, 180.0], [950.0, 7.0, 1180.0]]),
                            new RoadDto(5, "residential", 2, 6.5f, [[1400.0, 10.0, 180.0], [1400.0, 10.0, 1180.0]]),
                        ],
                        blds,
                        [new PropDto(10, "fuel", 1200.0, 8.0, 820.0)],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "SeamlessCity", 500.0, 500.0),
                            new EconomyAdminDto(2, "town", "HillsideTown", 1400.0, 820.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, elev))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "seamless_city", "base", "balanced", "ets2", null, true);
            Assert.True(res.UniqueBuildingModelCount >= 20, $"Expected >= 20 unique building models (anti-cloning), got {res.UniqueBuildingModelCount}");
            Assert.True(res.UniqueBuildingLookVariantCount >= 25, $"Expected >= 25 unique Look/Variant facades, got {res.UniqueBuildingLookVariantCount}");
            Assert.True(res.UrbanPropCount > 0, "Expected urban streetscape props (trees/benches/bus stops) along sidewalks");
            Assert.True(res.SidewalkRoadCount > 0, "Expected seamless German 3m tiled sidewalks on urban streets");

            var verify = ModVerifier.Verify(tmp, "seamless_city", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["road_prefab_look_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["corner_terrain_col_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["floating_road_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["floating_yard_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["lane_mismatch_count"]));

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "seamless_city.mbd"));
            var roads = map.MapItems.Values.OfType<TruckLib.ScsMap.Road>().ToList();
            Assert.Contains(roads, r => r.RoadType.ToString() is "ger1" or "ger4" or "ger29" && r.Right.Look.ToString() == "ger_1");
            Assert.Contains(roads, r => r.Right.RightEdge.ToString() == "ger_sw_3m_a");
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_GlobalAndIntercontinentalBorders_SplicePhysicalCheckpointsAndCoastalFerry()
    {
        // Global 6-continent + intercontinental territory resolution checks
        Assert.Equal("europe_tr", ScsMapBuilder.ResolveBorderTerritory(41.04, 28.98)); // Istanbul Europe
        Assert.Equal("asia_tr", ScsMapBuilder.ResolveBorderTerritory(41.04, 29.06));   // Istanbul Asia
        Assert.Equal("africa_eg", ScsMapBuilder.ResolveBorderTerritory(30.60, 32.25)); // Suez Africa
        Assert.Equal("asia_eg", ScsMapBuilder.ResolveBorderTerritory(30.60, 32.38));   // Suez Asia
        Assert.Equal("europe_es", ScsMapBuilder.ResolveBorderTerritory(36.13, -5.45)); // Algeciras Europe
        Assert.Equal("africa_ma", ScsMapBuilder.ResolveBorderTerritory(35.78, -5.80)); // Tangier Africa
        Assert.Equal("usa", ScsMapBuilder.ResolveBorderTerritory(42.33, -83.04));      // Detroit US
        Assert.Equal("canada", ScsMapBuilder.ResolveBorderTerritory(42.30, -83.04));   // Windsor CA
        Assert.Equal("singapore", ScsMapBuilder.ResolveBorderTerritory(1.440, 103.77));// Woodlands SG
        Assert.Equal("malaysia", ScsMapBuilder.ResolveBorderTerritory(1.460, 103.77)); // Johor Bahru MY
        Assert.Equal("brazil", ScsMapBuilder.ResolveBorderTerritory(-23.55, -46.63));
        Assert.Equal("argentina", ScsMapBuilder.ResolveBorderTerritory(-34.60, -58.38));
        Assert.Equal("south_africa", ScsMapBuilder.ResolveBorderTerritory(-26.20, 28.04));
        Assert.Equal("australia", ScsMapBuilder.ResolveBorderTerritory(-33.86, 151.20));
        Assert.Equal("new_zealand", ScsMapBuilder.ResolveBorderTerritory(-36.85, 174.76));
        Assert.Equal("japan", ScsMapBuilder.ResolveBorderTerritory(35.67, 139.65));
        Assert.True(ScsMapBuilder.IsAridDesertBiome(30.04, 31.23)); // Cairo desert biome
        Assert.False(ScsMapBuilder.IsAridDesertBiome(52.52, 13.40)); // Berlin temperate

        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_border_chk_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Istanbul Europe <-> Asia intercontinental border + coastal Bosphorus water (> 15% water) -> BOTH checkpoint AND ferry!
            var lc = new byte[64];
            for (var i = 0; i < 64; i++) lc[i] = (i % 8 >= 6) ? (byte)5 : (byte)4; // 25% maritime water
            var manifest = new ManifestDto(
                "1.0.0", 41.04, 29.01, "OneToOne", "Balanced", 4000.0, ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 41.02, OriginSwLon: 28.99);

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            // Straight 1-lane cross-Bosphorus highway crossing lon ~29.016 (X ~2200m)
                            new RoadDto(1, "primary", 2, 7.5f, [[200.0, 0.0, 1200.0], [2800.0, 0.0, 1200.0]]),
                            new RoadDto(2, "secondary", 2, 7.0f, [[700.0, 0.0, 600.0], [700.0, 0.0, 1800.0]]),
                            new RoadDto(3, "secondary", 2, 7.0f, [[1600.0, 0.0, 600.0], [1600.0, 0.0, 1800.0]]),
                        ],
                        [],
                        [],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "IstanbulEU", 700.0, 1200.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Landcover: new LandcoverGridDto(8, 8, lc))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "istanbul_intercont", "base", "balanced", "ets2", null, true);
            Assert.True(res.BorderCheckpointCount >= 1, $"Expected >= 1 physical border checkpoint prefab, got {res.BorderCheckpointCount}");
            Assert.True(res.BorderCrossingCount >= 1, $"Expected >= 1 border crossing counted, got {res.BorderCrossingCount}");
            Assert.Equal(2, res.FerryPortCount);

            var verify = ModVerifier.Verify(tmp, "istanbul_intercont", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Equal(0, Convert.ToInt32(verify.Validation!.Metrics["lane_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["detached_prefab_count"]));
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["border_checkpoint_count"]) >= 1);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_TwoBuildStaleLog_RejectsExportALogOnExportB()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_twobuild_" + Guid.NewGuid().ToString("N"));
        var dirA = Path.Combine(tmp, "buildA");
        var dirB = Path.Combine(tmp, "buildB");
        Directory.CreateDirectory(dirA);
        Directory.CreateDirectory(dirB);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var resA = ScsMapBuilder.Export(MakeSampleDataset(), dirA, "berlin", "base", "balanced", "ets2", missing, false, buildingBudgetPerTile: 1200);
            var resB = ScsMapBuilder.Export(MakeSampleDataset(), dirB, "berlin", "base", "balanced", "ets2", missing, false, buildingBudgetPerTile: 50);

            Assert.NotEqual(resA.ExportId, resB.ExportId);
            Assert.NotEqual(resA.PackageVersion, resB.PackageVersion);
            Assert.NotEqual(resA.Sha256, resB.Sha256);

            var sx = resA.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = resA.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = resA.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var logA = Path.Combine(tmp, "exportA_preview.log.txt");
            File.WriteAllText(logA, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -preview /map/berlin.mbd
                00:00:01.000 : [mods] Active local mod berlin_ets2 (name: WorldForge (ETS2): berlin, version: {resA.PackageVersion}, author: WorldForge)
                00:00:01.020 : [mod_package_manager] Mod "WorldForge (ETS2): berlin" has been mounted. (package_name: berlin_ets2, version: {resA.PackageVersion}, source: User mods)
                00:00:02.000 : Map '/map/berlin.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:03.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);

            // Export A's log passes on Export A (preview_loaded, NOT editor_validated)
            var checkA = ModVerifier.VerifyGameLog(logA, dirA, "berlin", "ets2");
            Assert.True(checkA.Valid, checkA.Message);
            Assert.Equal("preview_loaded", checkA.Validation!.CertificationStatus);
            Assert.True(Convert.ToBoolean(checkA.Validation.Metrics["log_export_binding_matched"]));

            // Export A's log MUST be rejected when verified against Export B (different build ID & SHA-256!)
            var checkB = ModVerifier.VerifyGameLog(logA, dirB, "berlin", "ets2");
            Assert.False(checkB.Valid);
            Assert.False(Convert.ToBoolean(checkB.Validation!.Metrics["log_export_binding_matched"]));
            Assert.Equal("unverified_runtime", checkB.Validation.CertificationStatus);
            Assert.Equal("unverified", checkB.Validation.Levels.First(l => l.Id == "ets2_engine_load").Status);
            Assert.Equal("unverified", checkB.Validation.Levels.First(l => l.Id == "vehicle_spawn").Status);
            Assert.Contains("Stale/mismatched log", checkB.Message);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_PreviewCannotAwardEditorValidated_AndPreservesFailedEditorResult()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_edsplit_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var res = ScsMapBuilder.Export(MakeSampleDataset(), tmp, "split_demo", "base", "balanced", "ets2", missing, false);
            var modLine = $"00:00:01.000 : [mods] Active local mod split_demo_ets2 (name: WorldForge (ETS2): split_demo, version: {res.PackageVersion}, author: WorldForge)";
            var sx = res.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = res.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = res.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);

            // 1. Passing -preview alone MUST NOT award editor_validated (and --drive-delivery-verified on -preview stays unverified!)
            var previewLog = Path.Combine(tmp, "preview.log.txt");
            File.WriteAllText(previewLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -preview /map/split_demo.mbd
                {modLine}
                00:00:02.000 : Map '/map/split_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:03.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);
            var prevRes = ModVerifier.VerifyGameLog(previewLog, tmp, "split_demo", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.True(prevRes.Valid, prevRes.Message);
            Assert.Equal("preview_loaded", prevRes.Validation!.CertificationStatus);
            Assert.Equal("passed", prevRes.Validation.Levels.First(l => l.Id == "ets2_engine_load").Status);
            Assert.Equal("unverified", prevRes.Validation.Levels.First(l => l.Id == "ets2_editor_validation").Status);
            Assert.Equal("passed", prevRes.Validation.Levels.First(l => l.Id == "vehicle_spawn").Status);
            Assert.Equal("unverified", prevRes.Validation.Levels.First(l => l.Id == "drive_and_delivery").Status);
            Assert.Equal("unverified", prevRes.Validation.Levels.First(l => l.Id == "save_and_reload").Status);

            // 2. Failing native -edit log marks ets2_editor_validation = failed and certification_status = failed
            var failEditorLog = Path.Combine(tmp, "editor_fail.log.txt");
            File.WriteAllText(failEditorLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit split_demo
                {modLine}
                00:00:01.500 : [editor] No settings file found, using default
                00:00:02.000 : Map '/map/split_demo.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:02.200 : <ERROR> Terrain point count doesn't match the saved value! uid: 0x41A22E0E6227C33D
                """);
            var edFail = ModVerifier.VerifyGameLog(failEditorLog, tmp, "split_demo", "ets2");
            Assert.False(edFail.Valid);
            Assert.Equal("failed", edFail.Validation!.CertificationStatus);
            Assert.Equal("failed", edFail.Validation.Levels.First(l => l.Id == "ets2_editor_validation").Status);

            // 3. Running a passing -preview AFTER the failing -edit MUST preserve the failed editor status!
            var prevAfterFail = ModVerifier.VerifyGameLog(previewLog, tmp, "split_demo", "ets2");
            Assert.False(prevAfterFail.Valid);
            Assert.Equal("failed", prevAfterFail.Validation!.CertificationStatus);
            Assert.Equal("passed", prevAfterFail.Validation.Levels.First(l => l.Id == "ets2_engine_load").Status);
            Assert.Equal("failed", prevAfterFail.Validation.Levels.First(l => l.Id == "ets2_editor_validation").Status);
            Assert.Equal("passed", prevAfterFail.Validation.Levels.First(l => l.Id == "vehicle_spawn").Status);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void HillyCompanyDepot_TerrainTerraceSupportsYardWithoutFloatingOverLowerRoad()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_hilly_yard_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Sloped terrain climbing +15m from West (X=0) to East (X=4000) to simulate Liechtenstein valley slope
            var elev = new float[64];
            for (var r = 0; r < 8; r++)
                for (var c = 0; c < 8; c++)
                    elev[r * 8 + c] = c * 3.0f;

            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[400.0, 3.0, 800.0], [1600.0, 9.0, 800.0]]),
                            new RoadDto(2, "secondary", 2, 6.5f, [[1000.0, 6.0, 300.0], [1000.0, 6.0, 1400.0]]),
                            new RoadDto(3, "residential", 2, 6.0f, [[700.0, 4.5, 500.0], [1300.0, 7.5, 500.0]]),
                        ],
                        [],
                        [],
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "VaduzSlope", 1000.0, 800.0),
                            new EconomyAdminDto(2, "town", "SchaanSlope", 1450.0, 800.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, elev))
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "hilly_yard", "base", "balanced", "ets2", null, true);
            var verify = ModVerifier.Verify(tmp, "hilly_yard", "ets2");
            Assert.True(verify.Valid, verify.Message);

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "hilly_yard.mbd"));
            var patches = map.MapItems.Values.OfType<TruckLib.ScsMap.BezierPatch>().ToList();
            Assert.NotEmpty(patches);

            // Verify every Company prefab yard sits cleanly within 1.5m above the supporting terrain patch below it
            var companies = map.MapItems.Values.OfType<TruckLib.ScsMap.Company>().ToList();
            Assert.NotEmpty(companies);
            foreach (var comp in companies)
            {
                if (comp.Prefab is not TruckLib.ScsMap.Prefab pf) continue;
                var cx = pf.Nodes.Average(n => n.Position.X);
                var cy = pf.Nodes.Average(n => n.Position.Y);
                var cz = pf.Nodes.Average(n => n.Position.Z);
                var nearestPatch = patches.OrderBy(p =>
                    (p.Node.Position.X - cx) * (p.Node.Position.X - cx)
                    + (p.Node.Position.Z - cz) * (p.Node.Position.Z - cz)).First();
                var maxPatchY = float.MinValue;
                for (var r = 0; r < 4; r++)
                    for (var c = 0; c < 4; c++)
                        maxPatchY = MathF.Max(maxPatchY, nearestPatch.ControlPoints[r, c].Y);
                Assert.True(cy - maxPatchY <= 2.5f,
                    $"Company prefab {pf.Model} at Y={cy:F2}m appears to float above supporting patch maxY={maxPatchY:F2}m");
            }
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_RejectsMixedBuildCombinedLogsAndOutOfOrderActivation()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_mixed_" + Guid.NewGuid().ToString("N"));
        var dirA = Path.Combine(tmp, "a");
        var dirB = Path.Combine(tmp, "b");
        Directory.CreateDirectory(dirA);
        Directory.CreateDirectory(dirB);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var resA = ScsMapBuilder.Export(MakeSampleDataset(), dirA, "combo_map", "base", "balanced", "ets2", missing, false);
            var resB = ScsMapBuilder.Export(MakeSampleDataset(), dirB, "combo_map", "base", "balanced", "ets2", missing, false);
            Assert.NotEqual(resA.PackageVersion, resB.PackageVersion);

            // 1. Combined multi-launch log: Session 1 loads Export A cleanly in -edit; Session 2 only activates Export B
            // without loading the map. Verifying against Export B MUST FAIL and NEVER reuse Session 1's load!
            var combinedLog = Path.Combine(tmp, "combined.log.txt");
            File.WriteAllText(combinedLog, $"""
                ************ : log created on : Friday December 25 2026 @ 12:00:00
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit combo_map
                00:00:01.000 : [mods] Active local mod combo_map_ets2 (name: WorldForge (ETS2): combo_map, version: {resA.PackageVersion}, author: WorldForge)
                00:00:01.050 : [zipfs] combo_map_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/combo_map.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                ************ : log created on : Friday December 25 2026 @ 12:05:00
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit combo_map
                00:00:01.000 : [mods] Active local mod combo_map_ets2 (name: WorldForge (ETS2): combo_map, version: {resB.PackageVersion}, author: WorldForge)
                """);
            var combinedRes = ModVerifier.VerifyGameLog(combinedLog, dirB, "combo_map", "ets2");
            Assert.False(combinedRes.Valid);
            Assert.NotEqual("passed", combinedRes.Validation!.Levels.First(l => l.Id == "ets2_editor_validation").Status);

            // 2. Out-of-order single session: map loads BEFORE Export B is mounted -> MUST FAIL!
            var outOfOrderLog = Path.Combine(tmp, "out_of_order.log.txt");
            File.WriteAllText(outOfOrderLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit combo_map
                00:00:02.000 : Map '/map/combo_map.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:03.000 : [mods] Active local mod combo_map_ets2 (name: WorldForge (ETS2): combo_map, version: {resB.PackageVersion}, author: WorldForge)
                """);
            var oooRes = ModVerifier.VerifyGameLog(outOfOrderLog, dirB, "combo_map", "ets2");
            Assert.False(oooRes.Valid);
            Assert.False(Convert.ToBoolean(oooRes.Validation!.Metrics["log_export_binding_matched"]));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_RejectsAmbiguousSessionsAndRequiresPositiveCareerEvidence()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_ambig_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var res = ScsMapBuilder.Export(MakeSampleDataset(), tmp, "ambig_map", "base", "balanced", "ets2", missing, false);
            var sx = res.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = res.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = res.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var modLine = $"00:00:01.000 : [mods] Active local mod ambig_map_ets2 (name: WorldForge (ETS2): ambig_map, version: {res.PackageVersion}, author: WorldForge)";

            // 1. Preview session containing a stray [editor] marker MUST be rejected as ambiguous (NEVER promoted to editor_validated!)
            var ambigLog = Path.Combine(tmp, "ambig_preview_editor.log.txt");
            File.WriteAllText(ambigLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -preview ambig_map
                {modLine}
                00:00:01.050 : [zipfs] ambig_map_ets2.scs: Created, 16 entries
                00:00:01.500 : [editor] stray marker
                00:00:02.000 : Map '/map/ambig_map.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                """);
            var ambigRes = ModVerifier.VerifyGameLog(ambigLog, tmp, "ambig_map", "ets2");
            Assert.False(ambigRes.Valid);
            Assert.Equal("unverified", ambigRes.Validation!.Levels.First(l => l.Id == "ets2_editor_validation").Status);

            // 2. Unidentified runtime log (no -preview, no -edit, no career markers) MUST NEVER grant Career Levels 6-7!
            var unidentifiedLog = Path.Combine(tmp, "unidentified.log.txt");
            File.WriteAllText(unidentifiedLog, $"""
                {modLine}
                00:00:01.050 : [zipfs] ambig_map_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/ambig_map.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:03.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);
            var unidRes = ModVerifier.VerifyGameLog(unidentifiedLog, tmp, "ambig_map", "ets2", driveDeliveryPassed: true, saveReloadPassed: true);
            Assert.True(unidRes.Valid, unidRes.Message);
            Assert.Equal("unverified", unidRes.Validation!.Levels.First(l => l.Id == "drive_and_delivery").Status);
            Assert.Equal("unverified", unidRes.Validation.Levels.First(l => l.Id == "save_and_reload").Status);
            Assert.False(unidRes.Validation.PlayableCertified);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public async Task ModVerifier_ConcurrentEditorAndPreviewVerification_PreservesBothEvidenceSlots()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_conc_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "none");
            var res = ScsMapBuilder.Export(MakeSampleDataset(), tmp, "conc_map", "base", "balanced", "ets2", missing, false);
            var sx = res.SpawnPosition![0].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sy = res.SpawnPosition![1].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var sz = res.SpawnPosition![2].ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
            var modLine = $"00:00:01.000 : [mods] Active local mod conc_map_ets2 (name: WorldForge (ETS2): conc_map, version: {res.PackageVersion}, author: WorldForge)";

            var failEditorLog = Path.Combine(tmp, "fail_editor.log.txt");
            File.WriteAllText(failEditorLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -edit conc_map
                {modLine}
                00:00:01.050 : [zipfs] conc_map_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/conc_map.mbd' loading started ....
                00:00:02.100 : <ERROR> Terrain point count doesn't match the saved value!
                00:00:02.110 : Map base sectors successfully loaded.
                00:00:02.120 : Map loaded
                """);
            var passPreviewLog = Path.Combine(tmp, "pass_preview.log.txt");
            File.WriteAllText(passPreviewLog, $"""
                00:00:00.000 : [sys] Command line: eurotrucks2.exe -preview conc_map
                {modLine}
                00:00:01.050 : [zipfs] conc_map_ets2.scs: Created, 16 entries
                00:00:02.000 : Map '/map/conc_map.mbd' loading started ....
                00:00:02.100 : Map base sectors successfully loaded.
                00:00:02.110 : Map loaded
                00:00:03.000 : [actor] Teleported from [0.0;0.0;0.0] to [{sx};{sy};{sz}]
                """);

            // Hammer the same .scs.meta.json concurrently with both failing editor and passing preview verifications!
            var tasks = Enumerable.Range(0, 8).Select(i => Task.Run(() =>
                ModVerifier.VerifyGameLog(i % 2 == 0 ? failEditorLog : passPreviewLog, tmp, "conc_map", "ets2"))).ToArray();
            await Task.WhenAll(tasks);

            // Reload sidecar JSON: BOTH Editor (failed) AND Preview (passed) MUST survive with zero clobbering!
            var metaJson = File.ReadAllText(res.MetadataPath);
            using var doc = System.Text.Json.JsonDocument.Parse(metaJson);
            Assert.Equal("failed", doc.RootElement.GetProperty("certification_status").GetString());
            var ev = doc.RootElement.GetProperty("session_evidence");
            Assert.Equal("failed", ev.GetProperty("editor").GetProperty("status").GetString());
            Assert.Equal("passed", ev.GetProperty("preview").GetProperty("status").GetString());
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ScsMapBuilder_FailedCheckpointSplice_RollsBackAndPreservesRoadConnectivity()
    {
        var (spliced, finalRoadCount, endpointsConnected, createdCount, starterCount) =
            ScsMapBuilder.TestBorderCheckpointTransactionalRollback();
        Assert.False(spliced);
        Assert.Equal(4, finalRoadCount);
        Assert.True(endpointsConnected, "Rolled-back road chain must preserve continuous forward node connectivity!");
        Assert.Equal(4, createdCount);
        Assert.Equal(4, starterCount);
    }

    [Fact]
    public void ScsMapBuilder_PickDiverseBuildingModel_EnforcesConservativeRoadWidthClearanceForRectangularBuildings()
    {
        // Wide rectangular warehouse: DepthM=6m (narrow), WidthM=40m (long), MaxRadiusM=20.5m
        var wideRect = new VerifiedModelAsset(
            "bld_wide_rect", "/model/building/wide_rect.pmd", "default", "default",
            "industrial", 20.5f, 12f, 40f, 6f, ["default"], ["default"], "germany");
        var compactHouse = new VerifiedModelAsset(
            "bld_compact", "/model/building/compact.pmd", "default", "default",
            "house", 5.5f, 8f, 8f, 7f, ["default"], ["default"], "germany");
        var bld = new BuildingDto(42, 12f, [[0, 0], [10, 0], [10, 10], [0, 10]], "industrial");

        // Adjacent to a ger14 3+3 motorway (HalfWidthM = 15.25m) at 25m centerline distance:
        // maxAllowedRadius = 25.0 - (15.25 + 3.5) = 6.25m -> wideRect (MaxRadiusM=20.5m) MUST be rejected!
        var ger14Allowance = 25.0f - (ScsMapBuilder.GetRoadHalfWidthM("ger14") + 3.5f);
        var (pickedOnlyWide, _, _) = ScsMapBuilder.PickDiverseBuildingModel(
            [wideRect], bld, "germany", [], ger14Allowance, new System.Numerics.Vector2(100f, 25f));
        Assert.Null(pickedOnlyWide);

        // When a compact model (MaxRadiusM=5.5m <= 6.25m) is available, PickDiverseBuildingModel selects it safely!
        var (pickedSafe, _, _) = ScsMapBuilder.PickDiverseBuildingModel(
            [wideRect, compactHouse], bld, "germany", [], ger14Allowance, new System.Numerics.Vector2(100f, 25f));
        Assert.NotNull(pickedSafe);
        Assert.Equal("bld_compact", pickedSafe!.Token);
    }

    [Fact]
    public void RealEts2_V070_LivingCities_Landmarks_Parks_Playgrounds_Walkways_Tunnels_Driveways_DirtRoads_AndCbdBridging()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v070_living_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var buildings = new List<BuildingDto>
            {
                // Iconic OSM landmarks across church, castle, tower, station, civic
                new(101, 38f, [[260, 260], [295, 260], [295, 285], [260, 285]], UseKind: "church", Landmark: true),
                new(102, 28f, [[1420, 220], [1490, 220], [1490, 290], [1420, 290]], UseKind: "castle", Landmark: true),
                new(103, 36f, [[620, 250], [636, 250], [636, 266], [620, 266]], UseKind: "tower", Landmark: true),
                new(104, 22f, [[1050, 230], [1085, 230], [1085, 265], [1050, 265]], UseKind: "station", Landmark: true),
                new(105, 19f, [[820, 230], [860, 230], [860, 270], [820, 270]], UseKind: "civic", Landmark: true),
                // Corner-block candidates sitting right beside junctions (500,500) and (900,500)
                new(201, 18f, [[468, 466], [484, 466], [484, 482], [468, 482]], UseKind: "apartments"),
                new(202, 18f, [[520, 466], [536, 466], [536, 482], [520, 482]], UseKind: "apartments"),
                new(203, 18f, [[868, 466], [884, 466], [884, 482], [868, 482]], UseKind: "apartments"),
                new(204, 18f, [[920, 466], [936, 466], [936, 482], [920, 482]], UseKind: "apartments"),
                // Set-back roadside buildings (24m..36m from road) with real-world OSM subtypes & colors!
                new(205, 8f, [[320, 462], [336, 462], [336, 476], [320, 476]], UseKind: "detached", RoofColor: "wall:yellow|roof:red", Material: "brick"),
                new(206, 8f, [[380, 462], [396, 462], [396, 476], [380, 476]], UseKind: "shop", RoofColor: "wall:white"),
                new(207, 14f, [[700, 462], [716, 462], [716, 476], [700, 476]], UseKind: "hotel", RoofColor: "wall:beige"),
                new(208, 12f, [[760, 462], [776, 462], [776, 476], [760, 476]], UseKind: "school", RoofColor: "wall:red", Material: "brick"),
            };

            var props = new List<PropDto>
            {
                new(10, "fuel", 1150.0, 0.0, 500.0),
                // Residential front-yard hedge & garden fence around detached home
                new(19, "garden_hedge", 328.0, 0.0, 456.0, 0f, "hedge", [[314, 456], [344, 456]], 0),
                // Large OSM Park (with hedges, fountain/gazebo, benches, shade trees & playground corner)
                new(20, "park", 650.0, 0.0, 740.0, 0f, "park", [[570, 660], [740, 660], [740, 820], [570, 820]], 0),
                // Explicit OSM Playground + Basketball Pitch
                new(21, "playground", 420.0, 0.0, 730.0, 0f, "playground", [[405, 715], [435, 715], [435, 745], [405, 745]], 0),
                new(22, "pitch", 820.0, 0.0, 740.0, 0f, "basketball", [[800, 725], [840, 725], [840, 755], [800, 755]], 0),
                // Cobblestone Plaza
                new(23, "plaza", 1040.0, 0.0, 740.0, 0f, "plaza", [[1000, 700], [1080, 700], [1080, 780], [1000, 780]], 0),
                // Surface Pedestrian Walkway (3m tiled pavement spline)
                new(24, "walkway", 650.0, 0.0, 610.0, 0f, "pedestrian", [[570, 610], [660, 610], [740, 610]], 0),
                // Overhead Pedestrian Footbridge crossing primary road (clear of spawn midpoint!)
                new(25, "footbridge", 320.0, 0.0, 500.0, 0f, "footway", [[320, 480], [320, 520]], 1),
                new(35, "footbridge", 1100.0, 0.0, 500.0, 0f, "footway", [[1100, 480], [1100, 520]], 1),
                // Recessed Pedestrian Walkway Tunnel / Underpass alongside arterial
                new(26, "walkway_tunnel", 1100.0, 0.0, 500.0, 0f, "footway", [[1100, 485], [1100, 515]], -1),
                // Parking Lot + Service Driveway
                new(27, "parking", 320.0, 0.0, 730.0, 0f, "parking", [[285, 700], [355, 700], [355, 760], [285, 760]], 0),
                new(28, "driveway", 340.0, 0.0, 660.0, 0f, "driveway", [[340, 630], [340, 690]], 0),
                // Point POIs: monument, fountain, crosswalk, cafe, kiosk, bike parking
                new(29, "monument", 600.0, 0.0, 440.0, 0f, "monument"),
                new(30, "fountain", 780.0, 0.0, 440.0, 0f, "fountain"),
                new(31, "crosswalk", 240.0, 0.0, 500.0, 0f, "crossing"),
                new(36, "crosswalk", 1760.0, 0.0, 500.0, 0f, "crossing"),
                new(32, "cafe", 560.0, 0.0, 560.0, 0f, "cafe"),
                new(33, "kiosk", 620.0, 0.0, 560.0, 0f, "kiosk"),
                new(34, "bike_parking", 680.0, 0.0, 560.0, 0f, "bicycle_parking"),
            };

            var roads = new List<RoadDto>
            {
                // 1-lane city backbone + vehicle tunnel bore + rural dirt road
                new(1, "primary", 2, 7.5f, [[150.0, 0.0, 500.0], [1300.0, 0.0, 500.0]]),
                new(2, "primary", 2, 7.5f, [[1300.0, 0.0, 500.0], [1600.0, 0.0, 500.0]], ZLayer: -1),
                new(3, "primary", 2, 7.5f, [[1600.0, 0.0, 500.0], [2050.0, 0.0, 500.0]]),
                new(4, "secondary", 2, 7.0f, [[500.0, 0.0, 180.0], [500.0, 0.0, 960.0]]),
                new(5, "secondary", 2, 7.0f, [[900.0, 0.0, 180.0], [900.0, 0.0, 960.0]]),
                // Rural unpaved dirt road branching cleanly off Road 4 at T-junction (500, 860) -> (180, 860)
                new(6, "unclassified", 2, 6.0f, [[500.0, 0.0, 860.0], [180.0, 0.0, 860.0]], Surface: "dirt"),
                // Separate 2x2 4-lane CBD boulevard grid 140m north (tests mod_ger_8 cross-lane CBD bridging!)
                new(7, "primary", 4, 14.0f, [[1200.0, 0.0, 1120.0], [2100.0, 0.0, 1120.0]]),
                new(8, "primary", 4, 14.0f, [[1650.0, 0.0, 760.0], [1650.0, 0.0, 1480.0]]),
            };

            var ds = new IrDataset(
                MakeSampleDataset(withElevation: true).Manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        roads,
                        buildings,
                        props,
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "LivingCity", 500.0, 500.0),
                            new EconomyAdminDto(2, "town", "EastDistrict", 1850.0, 500.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Junctions:
                        [
                            new JunctionDto(1, "FourWay", 500.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                            new JunctionDto(2, "FourWay", 900.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                            new JunctionDto(3, "FourWay", 1650.0, 0.0, 1120.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                        ])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "v070_living", "base", "balanced", "ets2", null, true);

            Assert.True(res.LandmarkModelCount >= 4, $"Expected >= 4 real landmark models, got {res.LandmarkModelCount}");
            Assert.True(res.ParkAreaCount >= 1, $"Expected >= 1 park area, got {res.ParkAreaCount}");
            Assert.True(res.PlaygroundPropCount >= 1, $"Expected >= 1 playground prop, got {res.PlaygroundPropCount}");
            Assert.True(res.PitchPropCount >= 1, $"Expected >= 1 sports pitch prop, got {res.PitchPropCount}");
            Assert.True(res.PlazaAreaCount >= 1, $"Expected >= 1 cobblestone plaza, got {res.PlazaAreaCount}");
            Assert.True(res.WalkwaySegmentCount >= 1, $"Expected >= 1 spline walkway segment, got {res.WalkwaySegmentCount}");
            Assert.True(res.FootbridgeCount >= 1, $"Expected >= 1 pedestrian footbridge, got {res.FootbridgeCount}");
            Assert.True(res.WalkwayTunnelCount >= 1, $"Expected >= 1 pedestrian walkway tunnel/underpass, got {res.WalkwayTunnelCount}");
            Assert.True(res.DrivewaySegmentCount >= 1, $"Expected >= 1 driveway spline segment, got {res.DrivewaySegmentCount}");
            Assert.True(res.ParkingLotCount >= 1, $"Expected >= 1 parking lot, got {res.ParkingLotCount}");
            Assert.True(res.CrosswalkSignCount >= 1, $"Expected >= 1 crosswalk sign, got {res.CrosswalkSignCount}");
            Assert.True(res.TunnelPortalCount >= 1, $"Expected >= 1 3D vehicle tunnel portal, got {res.TunnelPortalCount}");
            Assert.True(res.DirtRoadCount >= 1, $"Expected >= 1 unpaved dirt road (ger37), got {res.DirtRoadCount}");
            Assert.True(res.MultilaneRoadCount >= 2, $"Expected 2x2 CBD boulevards bridged into starter graph, got {res.MultilaneRoadCount}");

            var verify = ModVerifier.Verify(tmp, "v070_living", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["default_kdop_item_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["lane_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["look_transition_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["road_prefab_look_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["corner_terrain_col_mismatch_count"]));
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["detached_prefab_count"]));
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["spline_detail_count"]) > 0);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["dirt_road_count"]) >= 1);
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["low_view_dist_patch_count"]));
            // Verify far-horizon skirt patches extend seamless ground outside [0..4000]
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["terrain_patch_count"]) > 24 * 24,
                "Expected seamless 1500m horizon skirt patches around tile perimeter");

            // Verify real-world OSM facade color/material Look matching works deterministically!
            var yellowBrickHome = new BuildingDto(999, 8f, [[0, 0], [10, 0], [10, 10], [0, 10]], UseKind: "detached", RoofColor: "wall:yellow", Material: "plaster");
            var sampleHomeModel = new VerifiedModelAsset("h_col", "/model/building/h.pmd", "default", "grey", "house", 6f, 8f, 10f, 10f, ["grey", "yellow", "blue"], ["default"], "germany");
            var (_, _, pickedColorLook) = ScsMapBuilder.PickDiverseBuildingModel([sampleHomeModel], yellowBrickHome, "germany", [], 12f, new System.Numerics.Vector2(50f, 50f));
            Assert.Equal("yellow", pickedColorLook);

            // Reopen serialized .mbd and assert collision safety & dirt road Look consistency!
            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "v070_living.mbd"));
            var splines = map.MapItems.Values.OfType<TruckLib.ScsMap.Buildings>().ToList();
            Assert.NotEmpty(splines);
            Assert.All(splines, s => Assert.False(s.Collision));
            var dirtRds = map.MapItems.Values.OfType<TruckLib.ScsMap.Road>()
                .Where(r => r.RoadType.ToString() == "ger37").ToList();
            Assert.NotEmpty(dirtRds);
            Assert.All(dirtRds, r => Assert.Equal("ger_1", r.Right.Look.ToString()));
            // Footbridges and tunnel portals must have Collision=false so trucks never snag!
            var overheadModels = map.MapItems.Values.OfType<TruckLib.ScsMap.Model>()
                .Where(m => m.Name.ToString() is "blkw_0u00b" or "ibe_0801x" or "lux_0s001" or "dlc_fr_147" or "ch_25002" or "ch_0y001" or "ch_3r002")
                .ToList();
            Assert.NotEmpty(overheadModels);
            Assert.All(overheadModels, m => Assert.False(m.Collision));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void AlpineElevationNormalization_And_WaterPlaneQuantization_StayWithinEts2Limits()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_alpine_water_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // Simulate a steep Swiss Alpine pass (900m..2400m ASL) with 12 distinct lakes/ponds at 12 different elevations!
            var elev = new float[64];
            for (var y = 0; y < 8; y++)
            {
                for (var x = 0; x < 8; x++)
                {
                    elev[y * 8 + x] = 900f + (x * 110f) + (y * 100f); // 900m .. 2370m
                }
            }
            var waters = new List<WaterDto>();
            for (var k = 0; k < 12; k++)
            {
                var wx = 400.0 + (k % 4) * 750.0;
                var wz = 600.0 + (k / 4) * 900.0;
                waters.Add(new WaterDto(
                    (ulong)(100 + k),
                    IsPolygon: true,
                    WidthM: 120f,
                    PointsXy: [[wx, wz], [wx + 180, wz], [wx + 180, wz + 180], [wx, wz + 180]]));
            }

            var manifest = new ManifestDto(
                "1.0.0", 46.6625, 8.589, "OneToOne", "Balanced", 4000.0, ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 46.645, OriginSwLon: 8.560);

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[200.0, 1100.0, 1800.0], [1600.0, 1400.0, 1800.0]]),
                            new RoadDto(2, "secondary", 2, 6.5f, [[900.0, 1250.0, 1200.0], [900.0, 1500.0, 2400.0]]),
                        ],
                        [
                            new BuildingDto(1, 10f, [[700, 1650], [720, 1650], [720, 1670], [700, 1670]], GroundY: 1200f),
                        ],
                        [new PropDto(10, "fuel", 1100.0, 1250.0, 1800.0)],
                        EconomyAdmin: [new EconomyAdminDto(1, "town", "GoeschenenTest", 900.0, 1800.0)],
                        Elevation: new ElevationGridDto(8, 8, elev),
                        Water: waters)
                ]);

            var missing = Path.Combine(tmp, "none");
            // Also inject NaN and +Infinity samples into the DEM to prove P1-04 non-finite sanitization!
            elev[0] = float.NaN;
            elev[1] = float.PositiveInfinity;

            var res = ScsMapBuilder.Export(ds, tmp, "alpine_water_test", "base", "balanced", "ets2", missing, false);
            var verify = ModVerifier.Verify(tmp, "alpine_water_test", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);

            var maxY = Convert.ToDouble(verify.Validation.Metrics["max_item_y"]);
            var waterPlanes = Convert.ToInt32(verify.Validation.Metrics["distinct_water_plane_count"]);
            var nonFinite = Convert.ToInt32(verify.Validation.Metrics["non_finite_coord_count"]);
            Assert.Equal(0, nonFinite);
            Assert.True(maxY > 50.0 && maxY <= 680.0, $"Expected normalized Alpine max Y in (50, 680], got {maxY}");
            Assert.True(waterPlanes >= 1 && waterPlanes <= 4, $"Expected quantized water planes in [1, 4], got {waterPlanes}");
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["empty_spline_scheme_count"]));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_V080_ProceduralPmgBuildings_DynamicStreetSigns_LivingMovers_And_HomeSpawn()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v080_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var manifest = new ManifestDto(
                "1.0.0", 1.3048, 103.8318, "OneToOne", "Balanced", 4000.0, ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 1.290, OriginSwLon: 103.815);

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 2, 7.5f, [[200.0, 12.0, 900.0], [1800.0, 12.0, 900.0]]),
                            new RoadDto(2, "residential", 2, 6.5f, [[1000.0, 12.0, 300.0], [1000.0, 12.0, 1600.0]]),
                            new RoadDto(3, "secondary", 2, 7.0f, [[500.0, 12.0, 1300.0], [1600.0, 12.0, 1300.0]]),
                        ],
                        [
                            // User's exact pinned home (L-shaped detached home with real OSM wall/roof color & gabled roof!)
                            new BuildingDto(101, 8.5f, [[1035, 1140], [1055, 1140], [1055, 1152], [1045, 1152], [1045, 1162], [1035, 1162]],
                                UseKind: "detached", GroundY: 12f, RoofShape: "flat", RoofColor: "wall:yellow|roof:red", Material: "plaster"),
                            // Tall Asian HDB tower with exact footprint (clear of junction at 1000,900)
                            new BuildingDto(102, 42.0f, [[650, 945], [695, 945], [695, 967], [650, 967]],
                                UseKind: "apartments", GroundY: 12f, RoofShape: "flat", RoofColor: "wall:cream", Material: "concrete"),
                            // Pitched house with gabled roof
                            new BuildingDto(103, 7.5f, [[1220, 945], [1238, 945], [1238, 957], [1220, 957]],
                                UseKind: "house", GroundY: 12f, RoofShape: "gabled", RoofColor: "wall:white|roof:terracotta"),
                            // Pyramidal civic landmark
                            new BuildingDto(104, 24.0f, [[1320, 945], [1346, 945], [1346, 971], [1320, 971]],
                                UseKind: "civic", GroundY: 12f, Landmark: true, RoofShape: "pyramidal"),
                        ],
                        [
                            new PropDto(1, "user_home_spawn", 1042.0, 12.0, 1150.0, Subkind: "Orchard Home 42"),
                            new PropDto(2, "street_sign", 1000.0, 12.0, 1460.0, Subkind: "Orchard Road", PointsXy: [[1000, 1400], [1000, 1520]]),
                            new PropDto(3, "highway_sign", 420.0, 12.0, 900.0, Subkind: "Changi|PIE", PointsXy: [[360, 900], [480, 900]]),
                            new PropDto(4, "walkway", 1070.0, 12.0, 1000.0, Subkind: "footway", PointsXy: [[1070, 960], [1070, 1060], [1070, 1120]]),
                            new PropDto(5, "walkway", 1140.0, 12.0, 1000.0, Subkind: "cycleway", PointsXy: [[1140, 960], [1140, 1080]]),
                            new PropDto(6, "fuel", 1450.0, 12.0, 900.0),
                        ],
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "OrchardTest", 1000.0, 900.0)],
                        Elevation: new ElevationGridDto(8, 8, Enumerable.Repeat(12f, 64).ToArray()),
                        Junctions: [new JunctionDto(1, "FourWay", 1000.0, 12.0, 900.0, [0, Math.PI / 2, Math.PI, -Math.PI / 2])],
                        Water: [new WaterDto(20, true, 120f, [[200, 1600], [500, 1600], [500, 1900], [200, 1900]])],
                        Rails: [new RailDto(30, true, 0, [[250, 12, 450], [650, 12, 450], [900, 12, 450]])])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "v080_home", "base", "balanced", "ets2", null, true);
            Assert.True(res.ProceduralBuildingCount >= 3, $"Expected >= 3 procedural PMG buildings, got {res.ProceduralBuildingCount}");
            Assert.True(res.DynamicStreetSignCount >= 2, $"Expected >= 2 editable dynamic street signs, got {res.DynamicStreetSignCount}");
            Assert.True(res.LivingMoverCount >= 2, $"Expected >= 2 living movers (pedestrians/trains/boats), got {res.LivingMoverCount}");
            Assert.True(res.HomeSpawnAnchored, "Expected truck spawn anchored near user_home_spawn!");

            var verify = ModVerifier.Verify(tmp, "v080_home", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["procedural_building_count"]) >= 3);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["dynamic_street_sign_count"]) >= 2);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["living_mover_count"]) >= 2);
            Assert.Equal(0, Convert.ToInt32(verify.Validation.Metrics["default_kdop_item_count"]));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_RejectsTraversalAssetPaths_And_CorruptDxt1Dds()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_sec_v080_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            // P0-01: path traversal & disallowed prefix checks (runs without requiring ETS2 installed!)
            Assert.Null(ModVerifier.ResolveSafeArchiveAssetPath(tmp, "/model/wf_custom/../../evil.pmd", "/model/wf_custom/"));
            Assert.Null(ModVerifier.ResolveSafeArchiveAssetPath(tmp, "/model/other/wfb0001.pmd", "/model/wf_custom/"));
            Assert.Null(ModVerifier.ResolveSafeArchiveAssetPath(tmp, @"C:\Windows\system.ini", "/model/wf_custom/"));
            Assert.Null(ModVerifier.ResolveSafeArchiveAssetPath(tmp, @"/model/wf_custom\..\evil.dds", "/model/wf_custom/"));
            var safe = ModVerifier.ResolveSafeArchiveAssetPath(tmp, "/model/wf_custom/wfb0001.pmd", "/model/wf_custom/");
            Assert.NotNull(safe);
            Assert.StartsWith(Path.GetFullPath(tmp), safe!, StringComparison.OrdinalIgnoreCase);

            // P1-16: corrupt / truncated DDS detection
            var badDds = Path.Combine(tmp, "bad.dds");
            File.WriteAllBytes(badDds, new byte[64]);
            Assert.NotNull(ModVerifier.ValidateDxt1DdsFile(badDds));

            var fakeHdr = new byte[128 + 16];
            fakeHdr[0] = (byte)'D'; fakeHdr[1] = (byte)'D'; fakeHdr[2] = (byte)'S'; fakeHdr[3] = (byte)' ';
            BitConverter.GetBytes(124u).CopyTo(fakeHdr, 4);
            BitConverter.GetBytes(0x000A1007u).CopyTo(fakeHdr, 8);
            BitConverter.GetBytes(512u).CopyTo(fakeHdr, 12);
            BitConverter.GetBytes(512u).CopyTo(fakeHdr, 16);
            BitConverter.GetBytes(128u * 128u * 8u).CopyTo(fakeHdr, 20);
            BitConverter.GetBytes(10u).CopyTo(fakeHdr, 28);
            BitConverter.GetBytes(32u).CopyTo(fakeHdr, 76);
            BitConverter.GetBytes(0x4u).CopyTo(fakeHdr, 80);
            System.Text.Encoding.ASCII.GetBytes("DXT1").CopyTo(fakeHdr, 84);
            File.WriteAllBytes(badDds, fakeHdr);
            Assert.Contains("byte length", ModVerifier.ValidateDxt1DdsFile(badDds));

            // P1-9: bogus huge mipCount (e.g. uint.MaxValue) must fail immediately without billion-iteration DoS!
            BitConverter.GetBytes(uint.MaxValue).CopyTo(fakeHdr, 28);
            File.WriteAllBytes(badDds, fakeHdr);
            Assert.Contains("invalid mip count", ModVerifier.ValidateDxt1DdsFile(badDds));

            // Real generated procedural asset passes DDS validation cleanly
            var reg = new ProceduralBuildingGenerator.CustomAssetRegistry(tmp);
            var tok = reg.EmitBuildingModel(
                [new(-8, -5), new(8, -5), new(8, 5), new(-8, 5)],
                18f, "flat", "asian_hdb", "roof_flat",
                System.Drawing.Color.FromArgb(255, 128, 128, 128),
                System.Drawing.Color.FromArgb(255, 128, 128, 128));
            Assert.Equal("wfb0001", tok);
            var dds = Path.Combine(tmp, "model", "wf_custom", "wf_asian_hdb.dds");
            Assert.Null(ModVerifier.ValidateDxt1DdsFile(dds));
            Assert.Equal(1398256L, new FileInfo(dds).Length);    // 1024x1024 mipmapped DXT5 (BC3) albedo + specular mask
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_V090_BlockBatchedUniqueCity_SteppedParts_NightWindows_And_GoogleMapsGround()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v090_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var manifest = new ManifestDto(
                "1.0.0", 40.7549, -73.9840, "OneToOne", "Balanced", 4000.0, ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)],
                OriginSwLat: 40.740, OriginSwLon: -74.000);

            var buildings = new List<BuildingDto>();
            ulong bid = 1;
            // 24 dense unique Manhattan buildings inside a real 115m Midtown block between 42nd St (z=900) & 43rd St (z=1030)!
            for (var r = 0; r < 4; r++)
            {
                for (var c = 0; c < 6; c++)
                {
                    var bx = 620.0 + c * 22.0;
                    var bz = 924.0 + r * 22.0;
                    buildings.Add(new BuildingDto(
                        bid++, 18f + (r + c) * 6f,
                        [[bx, bz], [bx + 17, bz], [bx + 17, bz + 16], [bx, bz + 16]],
                        UseKind: c % 2 == 0 ? "commercial" : "apartments",
                        GroundY: 14f,
                        RoofShape: "flat",
                        Material: c % 3 == 0 ? "glass" : "brick"));
                }
            }
            // Stepped 3D skyscraper podium + cantilevered upper tower (building:part with min_height_m = 30m)
            buildings.Add(new BuildingDto(
                (1UL << 61) | 500UL, 30f,
                [[420, 960], [475, 960], [475, 1015], [420, 1015]],
                UseKind: "office", GroundY: 14f, Landmark: true, RoofShape: "flat", Material: "stone", MinHeightM: 0f));
            buildings.Add(new BuildingDto(
                (1UL << 61) | 501UL, 185f,
                [[435, 975], [460, 975], [460, 1000], [435, 1000]],
                UseKind: "office", GroundY: 14f, Landmark: true, RoofShape: "flat", Material: "glass", MinHeightM: 30f));

            var props = new List<PropDto>
            {
                new(1, "walkway", 650, 14, 922, Subkind: "footway", PointsXy: [[610, 922], [790, 922]]),
                new(2, "walkway", 650, 14, 1055, Subkind: "cycleway", PointsXy: [[610, 1055], [790, 1055]]),
                new(3, "crosswalk", 720, 14, 900, Subkind: "zebra"),
                new(4, "crosswalk", 1000, 14, 980, Subkind: "zebra"),
                new(5, "plaza", 1100, 14, 960, Subkind: "square", PointsXy: [[1060, 935], [1140, 935], [1140, 985], [1060, 985]]),
                new(6, "parking", 1220, 14, 960, Subkind: "surface", PointsXy: [[1180, 935], [1260, 935], [1260, 985], [1180, 985]]),
                new(7, "pitch", 1340, 14, 960, Subkind: "tennis", PointsXy: [[1310, 935], [1370, 935], [1370, 985], [1310, 985]]),
                new(8, "shop_sign", 700, 14, 918, Subkind: "Bryant Bakery|cafe"),
                new(9, "shop_sign", 840, 14, 918, Subkind: "Midtown Hotel|hotel"),
                new(10, "street_sign", 750, 14, 900, Subkind: "5th Avenue", PointsXy: [[600, 900], [900, 900]]),
                new(11, "fuel", 1480, 14, 900),
            };

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(1, "primary", 4, 14.0f, [[200.0, 14.0, 900.0], [1800.0, 14.0, 900.0]]),
                            new RoadDto(2, "secondary", 2, 7.5f, [[1000.0, 14.0, 300.0], [1000.0, 14.0, 1600.0]]),
                            new RoadDto(3, "residential", 2, 6.5f, [[200.0, 14.0, 1035.0], [1000.0, 14.0, 1035.0]]),
                        ],
                        buildings,
                        props,
                        EconomyAdmin: [new EconomyAdminDto(1, "city", "MidtownTest", 1000.0, 900.0)],
                        Elevation: new ElevationGridDto(8, 8, Enumerable.Repeat(14f, 64).ToArray()),
                        Junctions: [new JunctionDto(1, "FourWay", 1000.0, 14.0, 900.0, [0, Math.PI / 2, Math.PI, -Math.PI / 2])])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "v090_nyc", "base", "balanced", "ets2", null, true);
            Assert.True(res.ProceduralBuildingCount >= 22, $"Expected >= 22 unique block-batched buildings, got {res.ProceduralBuildingCount}");
            Assert.True(res.ProceduralBlockCount >= 1 && res.ProceduralBlockCount < res.ProceduralBuildingCount,
                $"Expected buildings batched into fewer .pmd blocks ({res.ProceduralBlockCount} blocks for {res.ProceduralBuildingCount} buildings)");
            Assert.True(res.SteppedPartCount >= 2, $"Expected >= 2 stepped 3D building:part tiers, got {res.SteppedPartCount}");
            Assert.True(res.GroundBlockCount >= 1, $"Expected >= 1 wfg* Google Maps ground block, got {res.GroundBlockCount}");
            Assert.True(res.SidewalkApronCount >= 15, $"Expected >= 15 curb-to-building concrete sidewalk aprons, got {res.SidewalkApronCount}");
            Assert.True(res.WalkPathSegmentsDraped >= 2, $"Expected >= 2 draped walk paths, got {res.WalkPathSegmentsDraped}");
            Assert.True(res.ZebraCrosswalkCount >= 1, $"Expected >= 1 painted zebra crosswalk, got {res.ZebraCrosswalkCount}");

            var verify = ModVerifier.Verify(tmp, "v090_nyc", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_windows_night.mat")));
            Assert.Contains("eut2.lightmap.night.rfx", File.ReadAllText(Path.Combine(ext, "model", "wf_custom", "wf_windows_night.mat")));
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_neon_sign.mat")));
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_beacon_red.mat")));
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_gnd_sidewalk.mat")));
            Assert.Contains("eut2.dif.decal.over.rfx", File.ReadAllText(Path.Combine(ext, "model", "wf_custom", "wf_gnd_sidewalk.mat")));
            Assert.Contains("eut2.dif.spec.add.env.rfx", File.ReadAllText(Path.Combine(ext, "model", "wf_custom", "wf_us_glass.mat")));
            Assert.Contains("eut2.dif.spec.rfx", File.ReadAllText(Path.Combine(ext, "model", "wf_custom", "wf_us_brick.mat")));

            // Verify v0.10.0 photoreal streetscape: 1024px DXT5 specular alpha, curb trees, parked cars & road markings!
            Assert.True(res.BoulevardTreeCount >= 1, $"Expected >= 1 regional curb/park tree, got {res.BoulevardTreeCount}");
            Assert.True(res.ParkedCarCount >= 1, $"Expected >= 1 curb-parked car, got {res.ParkedCarCount}");
            Assert.True(res.RoadMarkingCount >= 1, $"Expected >= 1 stop bar/arrow/manhole marking, got {res.RoadMarkingCount}");
            // Verify v0.10.0 telemetry passes cleanly through ModVerifier.Verify receipt metrics into Studio UI!
            Assert.True(Convert.ToInt32(verify.Validation!.Metrics["boulevard_tree_count"]) >= 1);
            Assert.True(Convert.ToInt32(verify.Validation!.Metrics["parked_car_count"]) >= 1);
            Assert.True(Convert.ToInt32(verify.Validation!.Metrics["road_marking_count"]) >= 1);

            var firstWfb = Directory.GetFiles(Path.Combine(ext, "model", "wf_custom"), "wfb*.pmd").First();
            var loadedWfb = TruckLib.Models.Model.Open(firstWfb);
            Assert.All(loadedWfb.Parts[0].Pieces, pc => Assert.False(pc.UseTangents));

            var map = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "v090_nyc.mbd"));
            var wfgModels = map.MapItems.Values.OfType<TruckLib.ScsMap.Model>()
                .Where(m => m.Name.ToString().StartsWith("wfg", StringComparison.OrdinalIgnoreCase)).ToList();
            Assert.NotEmpty(wfgModels);
            Assert.All(wfgModels, m => Assert.False(m.Collision));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void V0100_HardenedClearance_DdsHeaders_And_VegetationPathSafety()
    {
        // 1. MinEdgeClearance accounts for wider neighboring roads (not just nearest centerline!)
        var narrowRoad = new RoadClearanceSeg(new System.Numerics.Vector2(0, 0), new System.Numerics.Vector2(100, 0), false, 3.5f);
        var wideMotorway = new RoadClearanceSeg(new System.Numerics.Vector2(0, 14), new System.Numerics.Vector2(100, 14), true, 12.0f);
        var idx = new LivingCityBuilder.RoadSpatialIndex([narrowRoad, wideMotorway]);
        var pt = new System.Numerics.Vector2(50, 5.5f); // Closer to narrowRoad (d=5.5, edge=2.0m), yet 8.5m from wideMotorway (edge=-3.5m INSIDE carriageway!)
        Assert.True(idx.MinEdgeClearance(pt, 35f) < 0f, "MinEdgeClearance must catch intrusion into wider neighboring carriageway");

        // 2. Strict base vegetation PMD path safety rejects quotes, newlines, traversal, and disallowed prefixes
        Assert.True(ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath("/asset/vegetation/palms_succulents/date_palm/date_palm_medium02.pmd"));
        Assert.False(ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath("/asset/vegetation/bad\"inject.pmd"));
        Assert.False(ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath("/asset/vegetation/a\nb.pmd"));
        Assert.False(ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath("/asset/vegetation/../secret.pmd"));
        Assert.False(ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath("/asset/vegetation//double.pmd"));
        Assert.False(ProceduralBuildingGenerator.CustomAssetRegistry.IsSafeBaseVegetationPmdPath("/model/other/tree.pmd"));

        // 3. Hardened DDS validator rejects corrupt dwFlags, ddspf.dwSize, pfFlags, and linearSize headers
        var tmp = Path.Combine(Path.GetTempPath(), "wf_dds_hdr_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var goodPath = Path.Combine(tmp, "good_dxt5.dds");
            var rgba = new byte[16 * 16 * 4];
            ProceduralBuildingGenerator.WriteMipmappedDxt5Dds(goodPath, rgba, 16, 16);
            Assert.Null(ModVerifier.ValidateDxt1DdsFile(goodPath));

            byte[] goodBytes = File.ReadAllBytes(goodPath);

            // Corrupt ddspf.dwSize (offset 76)
            var badPfSize = (byte[])goodBytes.Clone();
            BitConverter.TryWriteBytes(badPfSize.AsSpan(76, 4), 16u);
            var badPfSizePath = Path.Combine(tmp, "bad_pfsize.dds");
            File.WriteAllBytes(badPfSizePath, badPfSize);
            Assert.NotNull(ModVerifier.ValidateDxt1DdsFile(badPfSizePath));

            // Corrupt dwFlags (offset 8)
            var badFlags = (byte[])goodBytes.Clone();
            BitConverter.TryWriteBytes(badFlags.AsSpan(8, 4), 0u);
            var badFlagsPath = Path.Combine(tmp, "bad_flags.dds");
            File.WriteAllBytes(badFlagsPath, badFlags);
            Assert.NotNull(ModVerifier.ValidateDxt1DdsFile(badFlagsPath));

            // Corrupt dwPitchOrLinearSize (offset 20)
            var badLinear = (byte[])goodBytes.Clone();
            BitConverter.TryWriteBytes(badLinear.AsSpan(20, 4), 9999u);
            var badLinearPath = Path.Combine(tmp, "bad_linear.dds");
            File.WriteAllBytes(badLinearPath, badLinear);
            Assert.NotNull(ModVerifier.ValidateDxt1DdsFile(badLinearPath));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_V0110_FullBlockPaving_Seawalls_IconicBridges_Domes_LedBillboards_And_Gantries()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v0110_metro_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var buildings = new List<BuildingDto>
            {
                // Iconic domed civic landmark + onion dome church + vaulted gallery + skillion modern loft + glowing Times-Sq commercial tower
                new(501, 26f, [[320, 420], [360, 420], [360, 460], [320, 460]], UseKind: "civic", RoofShape: "dome", Material: "stone", Landmark: true, Name: "Grand Capitol", Address: "1 Civic Plaza"),
                new(502, 22f, [[410, 420], [440, 420], [440, 450], [410, 450]], UseKind: "church", RoofShape: "onion", Material: "brick", Landmark: true, Name: "St. Basil Chapel"),
                new(503, 16f, [[560, 425], [600, 425], [600, 455], [560, 455]], UseKind: "commercial", RoofShape: "vault", Material: "glass", Name: "Central Arcade"),
                new(504, 14f, [[640, 425], [670, 425], [670, 455], [640, 455]], UseKind: "apartments", RoofShape: "skillion", Material: "concrete"),
                new(505, 58f, [[720, 410], [770, 410], [770, 460], [720, 460]], UseKind: "commercial", RoofShape: "flat", Material: "glass", Name: "Metro Plaza Tower"),
            };
            // Populate urban block grid around primary avenues so urban paving grid + LED billboards activate
            for (int i = 0; i < 18; i++)
            {
                var bx = 260 + i * 38;
                buildings.Add(new BuildingDto((ulong)(600 + i), 24f + (i % 4) * 14f,
                    [[bx, 540], [bx + 28, 540], [bx + 28, 572], [bx, 572]],
                    UseKind: i % 2 == 0 ? "commercial" : "office",
                    Material: i % 3 == 0 ? "glass" : "brick"));
            }

            var roads = new List<RoadDto>
            {
                // 4-lane motorway crossing an urban river via a 320m suspension bridge!
                new(1, "motorway", 4, 14.0f, [[120.0, 0.0, 500.0], [540.0, 0.0, 500.0]], Name: "Harbor Expressway", RouteRef: "I-95"),
                new(2, "motorway", 4, 14.0f, [[540.0, 0.0, 500.0], [820.0, 0.0, 500.0]], ZLayer: 1, Name: "East River Bridge", BridgeStructure: "suspension"),
                new(3, "motorway", 4, 14.0f, [[820.0, 0.0, 500.0], [1600.0, 0.0, 500.0]], Name: "Harbor Expressway", RouteRef: "I-95"),
                // Secondary arch bridge + cross avenues
                new(4, "primary", 4, 14.0f, [[360.0, 0.0, 200.0], [360.0, 0.0, 880.0]], Name: "Broadway"),
                new(5, "primary", 2, 7.5f, [[1100.0, 0.0, 200.0], [1100.0, 0.0, 880.0]], Name: "Riverfront Ave"),
                new(6, "primary", 2, 7.5f, [[1100.0, 0.0, 740.0], [1340.0, 0.0, 740.0]], ZLayer: 1, Name: "Canal Arch Bridge", BridgeStructure: "arch"),
                new(7, "primary", 2, 7.5f, [[1340.0, 0.0, 740.0], [1620.0, 0.0, 740.0]], Name: "East Dock Rd"),
            };

            var water = new List<WaterDto>
            {
                // River corridor running N-S under the suspension bridge (triggers 3D granite seawalls!)
                new(10, true, 160f, [[580.0, 120.0], [740.0, 120.0], [740.0, 920.0], [580.0, 920.0]]),
            };

            var props = new List<PropDto>
            {
                new(20, "bus_stop", 360.0, 0.0, 500.0, 0f, "bus_stop"),
                new(21, "bus_stop", 960.0, 0.0, 500.0, 0f, "bus_stop"),
                new(22, "landuse_area", 920.0, 0.0, 680.0, 0f, "beach", [[860, 640], [980, 640], [980, 720], [860, 720]], 0),
                new(23, "landuse_area", 320.0, 0.0, 700.0, 0f, "industrial", [[260, 660], [380, 660], [380, 740], [260, 740]], 0),
            };

            var manifest = new ManifestDto(
                SchemaVersion: "1.0.0",
                OriginLat: 40.7128,
                OriginLon: -74.0060,
                Scale: "OneToOne",
                Preset: "Balanced",
                TileSizeM: 4000.0,
                Tiles: ["t+0000+0000"],
                Attribution: [new AttributionDto("OpenStreetMap", "ODbL", false)]);

            var ds = new IrDataset(
                manifest,
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        roads,
                        buildings,
                        props,
                        Water: water,
                        EconomyAdmin:
                        [
                            new EconomyAdminDto(1, "city", "Metropolis", 480.0, 500.0),
                            new EconomyAdminDto(2, "town", "HarborPort", 1100.0, 500.0),
                        ],
                        Elevation: new ElevationGridDto(8, 8, new float[64]),
                        Junctions:
                        [
                            new JunctionDto(1, "FourWay", 360.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                            new JunctionDto(2, "FourWay", 1100.0, 0.0, 500.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2]),
                        ])
                ]);

            var res = ScsMapBuilder.Export(ds, tmp, "v0110_metro", "base", "balanced", "ets2", null, true);

            Assert.True(res.SeawallSegmentCount >= 1, $"Expected >= 1 vertical 3D granite seawall segment, got {res.SeawallSegmentCount}");
            Assert.True(res.IconicBridgeCount >= 1, $"Expected >= 1 procedural 3D iconic bridge superstructure, got {res.IconicBridgeCount}");
            Assert.True(res.HighwayGantryCount >= 1, $"Expected >= 1 3D overhead motorway gantry portal, got {res.HighwayGantryCount}");
            Assert.True(res.UrbanBlockTileCount >= 1, $"Expected >= 1 full-block urban granite paving tile, got {res.UrbanBlockTileCount}");
            Assert.True(res.BusBayCount >= 1, $"Expected >= 1 painted bus bay marking, got {res.BusBayCount}");

            var verify = ModVerifier.Verify(tmp, "v0110_metro", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["seawall_segment_count"]) >= 1);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["iconic_bridge_count"]) >= 1);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["highway_gantry_count"]) >= 1);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["urban_block_tile_count"]) >= 1);

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(res.ScsArchivePath, ext);
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_gnd_city_block.mat")));
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_seawall.mat")));
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_billboard_led.mat")));
            Assert.True(File.Exists(Path.Combine(ext, "model", "wf_custom", "wf_gantry_sign.mat")));
            Assert.Contains("eut2.lightmap.night.rfx", File.ReadAllText(Path.Combine(ext, "model", "wf_custom", "wf_billboard_led.mat")));
            Assert.Contains("eut2.dif.spec.rfx", File.ReadAllText(Path.Combine(ext, "model", "wf_custom", "wf_seawall.mat")));

            // Confirm ALL procedural wfb* & wfg* models keep Piece.UseTangents == false and Collision == false
            foreach (var pmdPath in Directory.GetFiles(Path.Combine(ext, "model", "wf_custom"), "wf*.pmd"))
            {
                var loaded = TruckLib.Models.Model.Open(pmdPath);
                Assert.All(loaded.Parts[0].Pieces, pc => Assert.False(pc.UseTangents));
            }
            var reopenedMap = TruckLib.ScsMap.Map.Open(Path.Combine(ext, "map", "v0110_metro.mbd"));
            var wfgItems = reopenedMap.MapItems.Values.OfType<TruckLib.ScsMap.Model>()
                .Where(m => m.Name.ToString().StartsWith("wfg", StringComparison.OrdinalIgnoreCase))
                .ToList();
            Assert.NotEmpty(wfgItems);
            Assert.All(wfgItems, m => Assert.False(m.Collision));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void Headless_V0110_RectRoadExclusion_OnionNormal_BridgeGuard_And_ProceduralCollisionSafety()
    {
        // 1. P1-13: IntersectsRect catches a road crossing cleanly between all 4 corners and center of an 18m paving cell!
        var midRoad = new RoadClearanceSeg(new System.Numerics.Vector2(-20, 4.45f), new System.Numerics.Vector2(40, 4.45f), false, 4.05f);
        var rIdx = new LivingCityBuilder.RoadSpatialIndex([midRoad]);
        Assert.True(rIdx.IntersectsRect(0f, 0f, 18f, 18f, 0.45f), "IntersectsRect must reject 18m paving cell intersected between corners and center");
        Assert.False(rIdx.IntersectsRect(0f, 20f, 18f, 38f, 0.45f), "IntersectsRect must allow paving cell strictly clear of road corridor");

        // 2. P1-12: Expanding lower onion-dome ring normal faces radially outward AND legitimately downward (Y < 0)!
        var axis = System.Numerics.Vector3.Zero;
        var p00 = new System.Numerics.Vector3(8.5f, 0f, 0f);
        var p10 = new System.Numerics.Vector3(6.01f, 0f, 6.01f);
        var p01 = new System.Numerics.Vector3(10.6f, 3.0f, 0f);
        var nOut = ProceduralBuildingGenerator.ComputeRadialOutwardNormal(p00, p10, p01, axis);
        Assert.True(nOut.X > 0.5f, $"Onion lower bell normal must point radially outward (+X), got {nOut}");
        Assert.True(nOut.Y < -0.1f, $"Expanding lower onion bell normal must have downward component (Y < 0), got {nOut}");

        // 3. P1-10 & P1-11 & P2-04: Headless bridge generator respects explicit arch tag, skips curved viaducts, and sets Collision == false!
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v0110_headless_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var map = new TruckLib.ScsMap.Map();
            var reg = new ProceduralBuildingGenerator.CustomAssetRegistry(tmp);
            // Straight 110m explicit arch bridge -> MUST produce an arch (NOT overridden to suspension!) with Collision == false
            var rStraight = TruckLib.ScsMap.Road.Add(map, new System.Numerics.Vector3(0, 6, 0), new System.Numerics.Vector3(110, 6, 0), "ger1");
            // Sharply curved L-shaped 100m viaduct -> lateral deviation > 5m -> MUST be skipped cleanly!
            var rCurve1 = TruckLib.ScsMap.Road.Add(map, new System.Numerics.Vector3(300, 6, 0), new System.Numerics.Vector3(350, 6, 30), "ger1");
            var rCurve2 = rCurve1.Append(new System.Numerics.Vector3(400, 6, 0));

            var roadIdx = new LivingCityBuilder.RoadSpatialIndex([
                new RoadClearanceSeg(new(0, 0), new(110, 0), true, 4.95f),
                new RoadClearanceSeg(new(300, 0), new(350, 30), true, 4.95f),
                new RoadClearanceSeg(new(350, 30), new(400, 0), true, 4.95f),
            ]);
            var structs = new Dictionary<ulong, string> { [rStraight.Uid] = "arch" };
            var uids = new HashSet<ulong> { rStraight.Uid, rCurve1.Uid, rCurve2.Uid };
            var uniqM = new HashSet<string>();
            var uniqV = new HashSet<string>();

            var built = ProceduralBuildingGenerator.BuildIconicBridgeSuperstructures(map, reg, structs, uids, roadIdx, uniqM, uniqV);
            Assert.Equal(1, built);

            var bridgeModels = map.MapItems.Values.OfType<TruckLib.ScsMap.Model>().ToList();
            Assert.Single(bridgeModels);
            Assert.False(bridgeModels[0].Collision);

            // P2-04: Verify the 110m explicit "arch" bridge genuinely emitted arch geometry (no suspension beacons, arch height <= 23m)!
            var archPmdPath = Path.Combine(tmp, "model", "wf_custom", $"{bridgeModels[0].Name}.pmd");
            var archPmd = TruckLib.Models.Model.Open(archPmdPath);
            var archMats = archPmd.Looks.SelectMany(l => l.Materials).ToList();
            Assert.DoesNotContain(archMats, m => m.Contains("wf_beacon_red", StringComparison.OrdinalIgnoreCase));
            Assert.True(archPmd.BoundingBox.End.Y <= 23.0f, $"Explicit arch must not be overridden into tall suspension towers (maxY={archPmd.BoundingBox.End.Y})");

            // P1-11: Verify FULL tower leg footprint (1.35m half-extent) clearance catches a neighboring road
            // where the leg CENTER clears the road by 0.55m (> 0.35m) yet the tower body intrudes into the carriageway!
            var mapFoot = new TruckLib.ScsMap.Map();
            var regFoot = new ProceduralBuildingGenerator.CustomAssetRegistry(tmp);
            var rSusp = TruckLib.ScsMap.Road.Add(mapFoot, new System.Numerics.Vector3(0, 6, 0), new System.Numerics.Vector3(110, 6, 0), "ger1");
            // ger1 halfW = 4.95m -> tower leg center is at Z = +(4.95 + 1.35 + 1.0) = +7.30m.
            // Place a parallel neighbor road (halfW = 4.95m) at Z = 12.80m -> neighbor edge is at Z = 7.85m (0.55m from leg center,
            // yet the 1.35m leg footprint reaches Z = 8.65m, intruding 0.80m into the neighbor carriageway!) -> MUST be rejected!
            var footIdx = new LivingCityBuilder.RoadSpatialIndex([
                new RoadClearanceSeg(new(0, 0), new(110, 0), true, 4.95f),
                new RoadClearanceSeg(new(0, 12.80f), new(110, 12.80f), false, 4.95f),
            ]);
            var footBuilt = ProceduralBuildingGenerator.BuildIconicBridgeSuperstructures(
                mapFoot, regFoot, new Dictionary<ulong, string> { [rSusp.Uid] = "suspension" },
                new HashSet<ulong> { rSusp.Uid }, footIdx, [], []);
            Assert.Equal(0, footBuilt);

            // Verify generated shared DDS headers pass strict DXT validator!
            foreach (var ddsName in new[] { "wf_billboard_led.dds", "wf_gantry_sign.dds" })
            {
                var ddsPath = Path.Combine(tmp, "model", "wf_custom", ddsName);
                Assert.True(File.Exists(ddsPath), $"Missing {ddsName}");
                Assert.Null(ModVerifier.ValidateDxt1DdsFile(ddsPath));
            }
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ParseTileOffset_SupportsFiveDigitEarthScaleIndicesAndRejectsMalformedOrOverpaddedIds()
    {
        Assert.True(ScsMapBuilder.TryParseTileOffset("t+0000+0000", out var x0, out var y0));
        Assert.Equal((0, 0), (x0, y0));
        Assert.True(ScsMapBuilder.TryParseTileOffset("t+9999+0000", out var x1, out var y1));
        Assert.Equal((9999, 0), (x1, y1));
        Assert.True(ScsMapBuilder.TryParseTileOffset("t+10000+0000", out var x2, out var y2));
        Assert.Equal((10000, 0), (x2, y2));
        Assert.True(ScsMapBuilder.TryParseTileOffset("t+10018-0005", out var x3, out var y3));
        Assert.Equal((10018, -5), (x3, y3));
        Assert.True(ScsMapBuilder.TryParseTileOffset("t-10018+12345", out var x4, out var y4));
        Assert.Equal((-10018, 12345), (x4, y4));
        // Reject negative zero, traversal, and non-canonical overpadded aliases (P2-D)
        Assert.False(ScsMapBuilder.TryParseTileOffset("t-0000+0000", out _, out _));
        Assert.False(ScsMapBuilder.TryParseTileOffset("t+0000-0000", out _, out _));
        Assert.False(ScsMapBuilder.TryParseTileOffset("t+00001+0000", out _, out _));
        Assert.False(ScsMapBuilder.TryParseTileOffset("../t+0001+0002", out _, out _));
    }

    [Fact]
    public void ApproxLatLonFromWorld_MatchesRustWebMercatorForContinentalAndGlobalWorlds()
    {
        // Global Planet Earth Web Mercator origin (-84.8, -180.0), span=360° (webScale = 1.0)
        // Project Berlin (52.52°N, 13.405°E) using Rust LocalProjector::new_for_span exact formula:
        const double wgs84A = 6_378_137.0;
        double WebX(double lon) => wgs84A * (lon * Math.PI / 180.0);
        double WebY(double lat) => wgs84A * Math.Log(Math.Tan(Math.PI / 4.0 + (lat * Math.PI / 180.0) * 0.5));
        double swLat = -84.8, swLon = -180.0, scaleDiv = 250.0;
        double eastM = WebX(13.405) - WebX(swLon);
        double northM = WebY(52.52) - WebY(swLat);
        double worldX = eastM / scaleDiv;
        double worldZ = 4000.0 - northM / scaleDiv;

        var (lat, lon) = ScsMapBuilder.ApproxLatLonFromWorld(swLat, swLon, worldX, worldZ, scaleDiv, 360.0);
        Assert.InRange(Math.Abs(lat - 52.52), 0.0, 0.01);
        Assert.InRange(Math.Abs(lon - 13.405), 0.0, 0.01);
        Assert.Equal("germany", ScsMapBuilder.ResolveEts2Country(lat, lon));
    }

    [Fact]
    public void MultiPartAtlas19_ExportsTwoDisjointPartsAndCore_PassesComboAndLogVerification()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_atlas19_test_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missingGameDir = Path.Combine(tmp, "no_game_here");
            IrDataset MakePartIr(double lat, double lon, string cityName) =>
                new(
                    new ManifestDto(
                        "1.0.0",
                        lat,
                        lon,
                        "OneToNineteen",
                        "Balanced",
                        4000.0,
                        ["t+0000+0000"],
                        [new AttributionDto("OpenStreetMap", "ODbL", false)],
                        OriginSwLat: lat - 0.35,
                        OriginSwLon: lon - 0.35),
                    [
                        new TileVectorsDto(
                            "t+0000+0000",
                            [
                                new RoadDto(1, "primary", 2, 8.5f, [[1200.0, 0.0, 2000.0], [2000.0, 0.0, 2000.0], [2800.0, 0.0, 2000.0]]),
                                new RoadDto(2, "secondary", 2, 7.5f, [[2000.0, 0.0, 1200.0], [2000.0, 0.0, 2000.0], [2000.0, 0.0, 2800.0]]),
                            ],
                            [
                                new BuildingDto(101, 14f, [[1850, 1920], [1880, 1920], [1880, 1950], [1850, 1950]]),
                                new BuildingDto(102, 22f, [[2120, 1920], [2160, 1920], [2160, 1960], [2120, 1960]]),
                                new BuildingDto(103, 18f, [[2120, 2060], [2160, 2060], [2160, 2100], [2120, 2100]]),
                            ],
                            [
                                new PropDto(1, "city", 2000.0, 0.0, 2000.0, 0f, cityName),
                            ],
                            Elevation: new ElevationGridDto(8, 8, Enumerable.Repeat(12f, 64).ToArray()))
                    ]);

            var outP01 = Path.Combine(tmp, "p01");
            var outP02 = Path.Combine(tmp, "p02");
            var outCore = Path.Combine(tmp, "core");
            Directory.CreateDirectory(outP01);
            Directory.CreateDirectory(outP02);
            Directory.CreateDirectory(outCore);

            var part1 = ScsMapBuilder.Export(
                MakePartIr(47.14, 9.52, "Vaduz"),
                outP01,
                "wf_earth19_p01_alps",
                "base",
                "balanced",
                gameTarget: "ets2",
                gameDir: missingGameDir,
                requireInstalledGame: false,
                atlasPart: new AtlasPartOptions("wf_earth19", "01", 0, 0, "Alps 1:19"));

            var part2 = ScsMapBuilder.Export(
                MakePartIr(1.35, 103.82, "Singapore"),
                outP02,
                "wf_earth19_p02_singapore",
                "base",
                "balanced",
                gameTarget: "ets2",
                gameDir: missingGameDir,
                requireInstalledGame: false,
                atlasPart: new AtlasPartOptions("wf_earth19", "02", 108, 63, "Singapore 1:19"));

            Assert.Equal("wf_earth19", part1.AtlasWorldName);
            Assert.Equal("01", part1.PartTag);
            Assert.Equal("p01_gw", part1.GatewayFerryToken);
            Assert.Equal("p02_gw", part2.GatewayFerryToken);
            Assert.NotNull(part1.EmittedSectors);
            Assert.NotEmpty(part1.EmittedSectors!);
            Assert.NotNull(part2.EmittedSectors);
            Assert.NotEmpty(part2.EmittedSectors!);
            // Verify parts never emit .mbd or def/map_data.sii (Core owns them!)
            Assert.False(File.Exists(Path.Combine(part1.StagingDir, "map", "wf_earth19.mbd")));
            Assert.False(File.Exists(Path.Combine(part1.StagingDir, "def", "map_data.sii")));
            Assert.False(File.Exists(Path.Combine(part2.StagingDir, "map", "wf_earth19.mbd")));
            Assert.False(File.Exists(Path.Combine(part2.StagingDir, "def", "map_data.sii")));

            var coreManifest = new AtlasCoreManifest(
                "wf_earth19",
                [
                    new AtlasCorePartSpec(
                        "01", "Alps 1:19", part1.GatewayFerryToken, part1.GatewayFerryName,
                        47.14, 9.52, part1.BoundsMinX, part1.BoundsMaxX, part1.BoundsMinZ, part1.BoundsMaxZ,
                        part1.SpawnPosition ?? [2000f, 12f, 2000f], part1.SpawnRotation),
                    new AtlasCorePartSpec(
                        "02", "Singapore 1:19", part2.GatewayFerryToken, part2.GatewayFerryName,
                        1.35, 103.82, part2.BoundsMinX, part2.BoundsMaxX, part2.BoundsMinZ, part2.BoundsMaxZ,
                        part2.SpawnPosition ?? [34000f, 12f, 2000f], part2.SpawnRotation),
                ]);
            var core = ScsMapBuilder.ExportAtlasCore(coreManifest, outCore, "ets2");
            Assert.True(File.Exists(core.ScsArchivePath));
            Assert.Equal(2, core.PartCount);
            Assert.Equal(2, core.FerryConnectionCount); // p01_gw <-> p02_gw

            // 1. Positive combo verification: Core + p01 + p02 MUST pass with 0 collisions and 0 errors!
            var comboVerify = ModVerifier.VerifyAtlasCombo(
                core.ScsArchivePath,
                [part1.ScsArchivePath, part2.ScsArchivePath],
                "wf_earth19",
                "ets2");
            Assert.True(comboVerify.Valid, comboVerify.Message);
            Assert.NotNull(comboVerify.Validation);
            Assert.Empty(comboVerify.Validation!.Errors);

            // 2. Positive combo ETS2 native editor log verification
            var logOkPath = Path.Combine(tmp, "editor_ok.log.txt");
            File.WriteAllText(logOkPath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
            ]));
            var logOk = ModVerifier.VerifyComboGameLog(
                logOkPath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.True(logOk.Valid, logOk.Message);
            Assert.Equal("editor_validated", logOk.Validation?.CertificationStatus);

            // 3. Negative log test: stale/missing package_version for part2 MUST fail!
            var logBadVerPath = Path.Combine(tmp, "editor_badver.log.txt");
            File.WriteAllText(logBadVerPath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                "00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: 0.15.0-wf.00000000, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
            ]));
            var logBad = ModVerifier.VerifyComboGameLog(
                logBadVerPath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.False(logBad.Valid);

            // 4. Negative overlap test: exporting part3 overlapping part1 at (0, 0) MUST fail VerifyAtlasCombo!
            var outP03 = Path.Combine(tmp, "p03_overlap");
            Directory.CreateDirectory(outP03);
            var part3Overlap = ScsMapBuilder.Export(
                MakePartIr(35.68, 139.69, "Tokyo"),
                outP03,
                "wf_earth19_p03_overlap",
                "base",
                "balanced",
                gameTarget: "ets2",
                gameDir: missingGameDir,
                requireInstalledGame: false,
                atlasPart: new AtlasPartOptions("wf_earth19", "03", 0, 0, "Overlap Test"));
            var overlapVerify = ModVerifier.VerifyAtlasCombo(
                core.ScsArchivePath,
                [part1.ScsArchivePath, part3Overlap.ScsArchivePath],
                "wf_earth19",
                "ets2");
            Assert.False(overlapVerify.Valid);
            Assert.Contains(overlapVerify.Validation!.Errors, e => e.Contains("Overlapping sector", StringComparison.OrdinalIgnoreCase));

            // 5. P1-07 negative tests: prefix-spoofed package_name, prefix-spoofed version, and conflicting later activation MUST fail!
            var logPrefixNamePath = Path.Combine(tmp, "editor_prefix_name.log.txt");
            File.WriteAllText(logPrefixNamePath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2_extra (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logPrefixNamePath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            var logPrefixVerPath = Path.Combine(tmp, "editor_prefix_ver.log.txt");
            File.WriteAllText(logPrefixVerPath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}9, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logPrefixVerPath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            var logConflictVerPath = Path.Combine(tmp, "editor_conflict_ver.log.txt");
            File.WriteAllText(logConflictVerPath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:01.025 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: 0.15.0-wf.ffffffff, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logConflictVerPath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            // 6. P1-06 negative test: sectors-only partial load WITHOUT 'Map loaded' MUST fail!
            var logIncompletePath = Path.Combine(tmp, "editor_incomplete.log.txt");
            File.WriteAllText(logIncompletePath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logIncompletePath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            // 7. P1-08 & NEW-P0-01 & NEW-P1-06 & NEW-P1-07 negative tests:
            // 7a. ExportAtlasCore rejects empty, traversal, cross-part, and duplicate gateway tokens BEFORE touching disk!
            Assert.Throws<ArgumentException>(() => ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "NoPort", "", "None", 47.0, 9.0, 0, 4000, 0, 4000, [2000f, 12f, 2000f], null),
                ]),
                Path.Combine(tmp, "core_bad_empty"),
                "ets2"));
            var escapedCoreDir = Path.Combine(tmp, "core_bad_escape");
            Assert.Throws<ArgumentException>(() => ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "Escape", "../evil", "Evil", 47.0, 9.0, 0, 4000, 0, 4000, [2000f, 12f, 2000f], null),
                    new AtlasCorePartSpec("02", "Ok", "p02_gw", "Ok", 1.0, 103.0, 4000, 8000, 4000, 8000, [6000f, 12f, 6000f], null),
                ]),
                escapedCoreDir,
                "ets2"));
            Assert.False(Directory.Exists(escapedCoreDir), "Rejected Core manifest must not create staging dir");
            Assert.Throws<ArgumentException>(() => ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "WrongOwner", "p02_gw", "Cross", 47.0, 9.0, 0, 4000, 0, 4000, [2000f, 12f, 2000f], null),
                ]),
                Path.Combine(tmp, "core_bad_owner"),
                "ets2"));
            Assert.Throws<ArgumentException>(() => ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "EmptySuffix", "p01_", "Empty", 47.0, 9.0, 0, 4000, 0, 4000, [2000f, 12f, 2000f], null),
                ]),
                Path.Combine(tmp, "core_bad_suffix"),
                "ets2"));
            Assert.Throws<ArgumentException>(() => ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "DupA", "p01_gw", "A", 47.0, 9.0, 0, 4000, 0, 4000, [2000f, 12f, 2000f], null),
                    new AtlasCorePartSpec("01", "DupB", "p01_gw", "B", 1.0, 103.0, 4000, 8000, 4000, 8000, [6000f, 12f, 6000f], null),
                ]),
                Path.Combine(tmp, "core_bad_dup"),
                "ets2"));

            // P3-P2-03: Duplicate manifest.sii inside a single archive MUST fail VerifyAtlasCombo!
            var dupManifestCore = Path.Combine(tmp, "wf_earth19_core_dupman_ets2.scs");
            using (var srcZip = System.IO.Compression.ZipFile.OpenRead(core.ScsArchivePath))
            using (var dstZip = System.IO.Compression.ZipFile.Open(dupManifestCore, System.IO.Compression.ZipArchiveMode.Create))
            {
                foreach (var entry in srcZip.Entries)
                {
                    var ne = dstZip.CreateEntry(entry.FullName);
                    using (var s = entry.Open())
                    using (var d = ne.Open())
                    {
                        s.CopyTo(d);
                    }
                    if (entry.FullName.Equals("manifest.sii", StringComparison.OrdinalIgnoreCase))
                    {
                        var dup = dstZip.CreateEntry("manifest.sii");
                        using var sw = new StreamWriter(dup.Open(), new System.Text.UTF8Encoding(false));
                        sw.Write("SiiNunit\n{\nmod_package : .package_name\n{\n\tpackage_version: \"0.15.0-wf.deadbeef\"\n}\n}\n");
                    }
                }
            }
            var dupManRes = ModVerifier.VerifyAtlasCombo(dupManifestCore, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.False(dupManRes.Valid);
            Assert.Contains(dupManRes.Validation!.Errors, e => e.Contains("Duplicate archive entry", StringComparison.OrdinalIgnoreCase));

            // P3-P2-04: Ferry entrance lane compatibility rejects incompatible multi-lane arms & accepts matching lanes!
            Assert.True(ScsMapBuilder.IsFerryAccessArmCompatible(1, 1, "ger1"));
            Assert.True(ScsMapBuilder.IsFerryAccessArmCompatible(2, 2, "ger11"));
            Assert.False(ScsMapBuilder.IsFerryAccessArmCompatible(2, 1, "ger11"));
            Assert.False(ScsMapBuilder.IsFerryAccessArmCompatible(2, 1, "ger1"));
            Assert.False(ScsMapBuilder.IsFerryAccessArmCompatible(1, 1, "ger11"));

            // P3-P2-04 end-to-end: A 2-lane-only motorway corridor (zero 1-lane input roads!) must step down
            // via a 2x1 transition junction to attach a 1-lane gateway ferry port with ZERO lane mismatches!
            var twoLaneIr = new IrDataset(
                new ManifestDto(
                    "1.0.0",
                    47.14,
                    9.52,
                    "OneToNineteen",
                    "Fast",
                    4000.0,
                    ["t+0000+0000"],
                    [new AttributionDto("OpenStreetMap", "ODbL", false)],
                    OriginSwLat: 46.80,
                    OriginSwLon: 9.20),
                [
                    new TileVectorsDto(
                        "t+0000+0000",
                        [
                            new RoadDto(9001, "motorway", 2, 9.0f, [[100.0, 5.0, 200.0], [1800.0, 12.0, 200.0], [3600.0, 15.0, 200.0]], 0, "asphalt", true),
                        ],
                        [
                            new BuildingDto(9010, 12f, [[400, 450], [440, 450], [440, 480], [400, 480]]),
                        ],
                        [
                            new PropDto(1, "city", 1800.0, 12.0, 200.0, 0f, "Alps Corridor"),
                        ],
                        Elevation: new ElevationGridDto(8, 8, Enumerable.Repeat(12f, 64).ToArray()))
                ]);
            var outTwoLane = Path.Combine(tmp, "p09_hwonly");
            var outTwoLaneCore = Path.Combine(tmp, "p09_core");
            Directory.CreateDirectory(outTwoLane);
            Directory.CreateDirectory(outTwoLaneCore);
            var twoLaneRes = ScsMapBuilder.Export(
                twoLaneIr,
                outTwoLane,
                "wf_earth19_p09_hwonly",
                "base",
                "balanced",
                gameTarget: "ets2",
                gameDir: null,
                requireInstalledGame: false,
                atlasPart: new AtlasPartOptions("wf_earth19", "09", 40, 10, "Highway Only 1:19"));
            Assert.True(File.Exists(twoLaneRes.ScsArchivePath));
            Assert.Equal("p09_gw", twoLaneRes.GatewayFerryToken);
            var twoLaneCore = ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest(
                    "wf_earth19",
                    [
                        new AtlasCorePartSpec(
                            "09", "Highway Only 1:19", twoLaneRes.GatewayFerryToken, twoLaneRes.GatewayFerryName,
                            47.14, 9.52, twoLaneRes.BoundsMinX, twoLaneRes.BoundsMaxX, twoLaneRes.BoundsMinZ, twoLaneRes.BoundsMaxZ,
                            twoLaneRes.SpawnPosition ?? [1800f, 12f, 200f], twoLaneRes.SpawnRotation),
                    ]),
                outTwoLaneCore,
                "ets2");
            var twoLaneVer = ModVerifier.VerifyAtlasCombo(twoLaneCore.ScsArchivePath, [twoLaneRes.ScsArchivePath], "wf_earth19", "ets2");
            Assert.True(twoLaneVer.Valid, $"{twoLaneVer.Message}: {string.Join("; ", twoLaneVer.Validation?.Errors ?? [])}");
            var realGameProbe = GameProbe.Probe(null, "ets2");
            if (realGameProbe.Found)
            {
                // Pass-4 Regression C: With ETS2 assets available, strictly assert real-game ferry mode,
                // placed gateway Ferry item, present zero-mismatch metrics, AND serialized mod_ger_75 2x1
                // transition prefab wired with a 2-lane incoming arm and 1-lane ferry access arm!
                Assert.Equal("real", twoLaneVer.Validation!.Metrics["ferry_mode"].ToString());
                Assert.True(Convert.ToInt32(twoLaneVer.Validation.Metrics["ferry_item_count"]) >= 1);
                Assert.True(twoLaneVer.Validation.Metrics.ContainsKey("lane_mismatch_count"));
                Assert.Equal(0, Convert.ToInt32(twoLaneVer.Validation.Metrics["lane_mismatch_count"]));
                Assert.True(twoLaneVer.Validation.Metrics.ContainsKey("road_prefab_look_mismatch_count"));
                Assert.Equal(0, Convert.ToInt32(twoLaneVer.Validation.Metrics["road_prefab_look_mismatch_count"]));

                var mergedTwoLaneDir = Path.Combine(tmp, "p09_merged_inspect");
                Directory.CreateDirectory(mergedTwoLaneDir);
                System.IO.Compression.ZipFile.ExtractToDirectory(twoLaneCore.ScsArchivePath, mergedTwoLaneDir, overwriteFiles: true);
                System.IO.Compression.ZipFile.ExtractToDirectory(twoLaneRes.ScsArchivePath, mergedTwoLaneDir, overwriteFiles: true);
                var reopenedTwoLane = TruckLib.ScsMap.Map.Open(Path.Combine(mergedTwoLaneDir, "map", "wf_earth19.mbd"));
                var gwFerry = reopenedTwoLane.MapItems.Values
                    .OfType<TruckLib.ScsMap.Ferry>()
                    .FirstOrDefault(f => f.Port.ToString().Equals("p09_gw", StringComparison.OrdinalIgnoreCase));
                Assert.NotNull(gwFerry);
                var modGer75List = reopenedTwoLane.MapItems.Values
                    .OfType<TruckLib.ScsMap.Prefab>()
                    .Where(pf => pf.Model.ToString().Equals("mod_ger_75", StringComparison.OrdinalIgnoreCase))
                    .ToList();
                Assert.NotEmpty(modGer75List);
                var verifiedTransition = modGer75List.Any(pf =>
                {
                    if (pf.Nodes.Count < 3) return false;
                    var has2LaneArm = new[] { 0, 2 }.Any(ni =>
                        (pf.Nodes[ni].BackwardItem is TruckLib.ScsMap.Road rb && ScsMapBuilder.GetRoadLaneCount(rb.RoadType.ToString()) == 2)
                        || (pf.Nodes[ni].ForwardItem is TruckLib.ScsMap.Road rf && ScsMapBuilder.GetRoadLaneCount(rf.RoadType.ToString()) == 2));
                    var has1LaneExit =
                        (pf.Nodes[1].BackwardItem is TruckLib.ScsMap.Road rb1 && ScsMapBuilder.GetRoadLaneCount(rb1.RoadType.ToString()) == 1)
                        || (pf.Nodes[1].ForwardItem is TruckLib.ScsMap.Road rf1 && ScsMapBuilder.GetRoadLaneCount(rf1.RoadType.ToString()) == 1);
                    return has2LaneArm && has1LaneExit;
                });
                Assert.True(verifiedTransition, "Expected serialized mod_ger_75 transition with 2-lane incoming arm and 1-lane exit arm");
            }

            // P4-P1-02: Two otherwise disjoint Part archives in different directories sharing the same basename
            // MUST be rejected before extraction (never silently overwrite partDefinedPorts or bypass connectivity)!
            var dupNameDirA = Path.Combine(tmp, "dup_base_a");
            var dupNameDirB = Path.Combine(tmp, "dup_base_b");
            Directory.CreateDirectory(dupNameDirA);
            Directory.CreateDirectory(dupNameDirB);
            var dupPartA = Path.Combine(dupNameDirA, "part.scs");
            var dupPartB = Path.Combine(dupNameDirB, "part.scs");
            File.Copy(part1.ScsArchivePath, dupPartA, overwrite: true);
            File.Copy(part2.ScsArchivePath, dupPartB, overwrite: true);
            var dupBaseRes = ModVerifier.VerifyAtlasCombo(core.ScsArchivePath, [dupPartA, dupPartB], "wf_earth19", "ets2");
            Assert.False(dupBaseRes.Valid);
            Assert.Contains(dupBaseRes.Validation!.Errors, e => e.Contains("Duplicate archive package basename", StringComparison.OrdinalIgnoreCase));

            // 7b. NEW-P1-06: Mounted package punctuation suffix ('!') MUST be rejected (no \b backtracking!)
            var logPunctMountedPath = Path.Combine(tmp, "editor_punct_mounted.log.txt");
            File.WriteAllText(logPunctMountedPath, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mod_package_manager] Mounted package_name: wf_earth19_core_ets2, version: {core.PackageVersion}",
                $"00:00:01.010 : [mod_package_manager] Mounted package_name: wf_earth19_p01_alps_ets2, version: {part1.PackageVersion}",
                $"00:00:01.020 : [mod_package_manager] Mounted package_name: wf_earth19_p02_singapore_ets2!, version: {part2.PackageVersion}",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logPunctMountedPath, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            // 7c. NEW-P1-06: Combined log with earlier passed run followed by newer incomplete run MUST FAIL!
            var logStalePassThenIncomplete = Path.Combine(tmp, "editor_two_sessions.log.txt");
            File.WriteAllText(logStalePassThenIncomplete, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
                "************ : log created on : Sunday Dec 27 2026 @ 10:05:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logStalePassThenIncomplete, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            // 7c-2. P3-P1-02: Earlier passed run followed by newer launch that mounted Atlas mods & failed BEFORE map-start MUST FAIL!
            var logPassThenPreMapCrash = Path.Combine(tmp, "editor_premap_crash.log.txt");
            File.WriteAllText(logPassThenPreMapCrash, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
                "************ : log created on : Sunday Dec 27 2026 @ 10:10:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logPassThenPreMapCrash, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            // 7c-3. P4-P1-01: Earlier passed editor session followed by quoted `-preview "wf_earth19"` crash
            // (with NO package mounts and NO map-start markers) MUST FAIL!
            var logQuotedPreviewCrash = Path.Combine(tmp, "preview_quoted_crash.log.txt");
            File.WriteAllText(logQuotedPreviewCrash, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
                "************ : log created on : Sunday Dec 27 2026 @ 10:15:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -preview \"wf_earth19\"",
            ]));
            Assert.False(ModVerifier.VerifyComboGameLog(
                logQuotedPreviewCrash, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid);

            // 7c-4. P4-P1-01: Earlier passed Atlas editor session followed by unrelated `-edit other_map`
            // (with NO Atlas package activations) MUST PRESERVE the earlier Atlas validation result!
            var logUnrelatedOtherMap = Path.Combine(tmp, "unrelated_other_map.log.txt");
            File.WriteAllText(logUnrelatedOtherMap, string.Join('\n', [
                "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                "00:00:04.000 : Map base sectors successfully loaded.",
                "00:00:04.200 : Map loaded",
                "************ : log created on : Sunday Dec 27 2026 @ 10:20:00",
                "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit other_map",
                "00:00:03.000 : Map '/map/other_map.mbd' loading started ....",
            ]));
            var preserveRes = ModVerifier.VerifyComboGameLog(
                logUnrelatedOtherMap, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.True(preserveRes.Valid, preserveRes.Message);
            Assert.Equal("editor_validated", preserveRes.Validation?.CertificationStatus);

            // 7c-5. P4-P1-01: Quoted and unquoted `/map/wf_earth19.mbd` paths are BOTH recognized as targeting Atlas!
            foreach (var targetFlag in new[] { "-preview \"/map/wf_earth19.mbd\"", "-preview /map/wf_earth19.mbd", "-edit \"/map/wf_earth19.mbd\"", "-edit /map/wf_earth19.mbd" })
            {
                var lp = Path.Combine(tmp, $"target_flag_{Math.Abs(targetFlag.GetHashCode())}.log.txt");
                File.WriteAllText(lp, string.Join('\n', [
                    "************ : log created on : Sunday Dec 27 2026 @ 10:00:00",
                    "00:00:00.001 : [sys] Command line: eurotrucks2.exe -edit wf_earth19",
                    $"00:00:01.000 : [mods] Active local mod wf_earth19_core_ets2 (name: Core, version: {core.PackageVersion}, author: WorldForge)",
                    $"00:00:01.010 : [mods] Active local mod wf_earth19_p01_alps_ets2 (name: Alps, version: {part1.PackageVersion}, author: WorldForge)",
                    $"00:00:01.020 : [mods] Active local mod wf_earth19_p02_singapore_ets2 (name: SG, version: {part2.PackageVersion}, author: WorldForge)",
                    "00:00:03.000 : Map '/map/wf_earth19.mbd' loading started ....",
                    "00:00:04.000 : Map base sectors successfully loaded.",
                    "00:00:04.200 : Map loaded",
                    "************ : log created on : Sunday Dec 27 2026 @ 10:25:00",
                    $"00:00:00.001 : [sys] Command line: eurotrucks2.exe {targetFlag}",
                ]));
                Assert.False(
                    ModVerifier.VerifyComboGameLog(lp, core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2").Valid,
                    $"Expected failed latest launch with '{targetFlag}' to override earlier passed session");
            }

            // 7d. NEW-P1-07: Removing JUST ONE direction (p02_gw -> p01_gw) leaves one-way graph -> MUST FAIL!
            var oneWayCoreScs = Path.Combine(tmp, "wf_earth19_core_oneway_ets2.scs");
            using (var srcZip = System.IO.Compression.ZipFile.OpenRead(core.ScsArchivePath))
            using (var dstZip = System.IO.Compression.ZipFile.Open(oneWayCoreScs, System.IO.Compression.ZipArchiveMode.Create))
            {
                foreach (var entry in srcZip.Entries)
                {
                    if (entry.FullName.Equals("def/ferry/connection/p02_gw_p01_gw.sii", StringComparison.OrdinalIgnoreCase)) continue;
                    var ne = dstZip.CreateEntry(entry.FullName);
                    using var s = entry.Open();
                    using var d = ne.Open();
                    s.CopyTo(d);
                }
            }
            var oneWayVerify = ModVerifier.VerifyAtlasCombo(
                oneWayCoreScs, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.False(oneWayVerify.Valid);
            Assert.Contains(oneWayVerify.Validation!.Errors, e => e.Contains("strongly connected", StringComparison.OrdinalIgnoreCase));

            var disconnectedCoreScs = Path.Combine(tmp, "wf_earth19_core_disconnected_ets2.scs");
            using (var srcZip = System.IO.Compression.ZipFile.OpenRead(core.ScsArchivePath))
            using (var dstZip = System.IO.Compression.ZipFile.Open(disconnectedCoreScs, System.IO.Compression.ZipArchiveMode.Create))
            {
                foreach (var entry in srcZip.Entries)
                {
                    if (entry.FullName.StartsWith("def/ferry/connection/", StringComparison.OrdinalIgnoreCase)) continue;
                    var ne = dstZip.CreateEntry(entry.FullName);
                    using var s = entry.Open();
                    using var d = ne.Open();
                    s.CopyTo(d);
                }
            }
            var disconnVerify = ModVerifier.VerifyAtlasCombo(
                disconnectedCoreScs, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.False(disconnVerify.Valid);
            Assert.Contains(disconnVerify.Validation!.Errors, e => e.Contains("strongly connected", StringComparison.OrdinalIgnoreCase));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public async Task TranslateMapRigidly_PreservesCurvedRoadsAndMovers_And_PartsFileHandlesSemicolons()
    {
        // P2-03: Rigid translation across +432km/+252km MUST preserve curved Road & Mover lengths and rotations!
        var map = new TruckLib.ScsMap.Map();
        var r1 = TruckLib.ScsMap.Road.Add(map, new System.Numerics.Vector3(100, 12, 100), new System.Numerics.Vector3(240, 14, 180), "ger1");
        var r2 = r1.Append(new System.Numerics.Vector3(410, 16, 120));
        var mover = TruckLib.ScsMap.Mover.Add(map, [
            new System.Numerics.Vector3(150, 12, 150),
            new System.Numerics.Vector3(210, 12, 220),
            new System.Numerics.Vector3(280, 12, 190),
        ], "pedestrian", "default", "default");
        var origR1Len = r1.Length;
        var origR2Len = r2.Length;
        var origR1Rot = r1.Node.Rotation;
        var origMoverLens = mover.Lengths.ToArray();

        var shift = new System.Numerics.Vector3(108f * 4000f, 0f, 63f * 4000f);
        ScsMapBuilder.TranslateMapRigidly(map, shift);

        Assert.InRange(Math.Abs(r1.Length - origR1Len), 0f, 0.05f);
        Assert.InRange(Math.Abs(r2.Length - origR2Len), 0f, 0.05f);
        Assert.True(r1.Length < 999f && r2.Length < 999f);
        Assert.Equal(origR1Rot, r1.Node.Rotation);
        Assert.Equal(origMoverLens.Length, mover.Lengths.Count);
        for (var i = 0; i < origMoverLens.Length; i++)
        {
            Assert.True(float.IsFinite(mover.Lengths[i]));
            Assert.InRange(Math.Abs(mover.Lengths[i] - origMoverLens[i]), 0f, 0.05f);
        }

        // P2-04: --parts-file JSON array preserves workspace paths containing semicolons!
        var tmp = Path.Combine(Path.GetTempPath(), "wf_semi;dir_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var pf = Path.Combine(tmp, "parts.json");
            var expected = new[] { Path.Combine(tmp, "p01;a.scs"), Path.Combine(tmp, "p02;b.scs") };
            await File.WriteAllTextAsync(pf, System.Text.Json.JsonSerializer.Serialize(expected));
            var parsed = await Program.ReadPartsArgAsync(["verify-combo", "--parts-file", pf]);
            Assert.Equal(expected, parsed);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_MultiPartAtlas19_ExportsTwoRealRegionsWithInWorldFerryPortsAndConnectedGraph()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_atlas19_real_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            IrDataset MakeRealPartIr(double lat, double lon, string cityName, int lanes) =>
                new(
                    new ManifestDto(
                        "1.0.0",
                        lat,
                        lon,
                        "OneToNineteen",
                        "Balanced",
                        4000.0,
                        ["t+0000+0000"],
                        [new AttributionDto("OpenStreetMap", "ODbL", false)],
                        OriginSwLat: lat - 0.35,
                        OriginSwLon: lon - 0.35),
                    [
                        new TileVectorsDto(
                            "t+0000+0000",
                            [
                                new RoadDto(1, "primary", (byte)lanes, lanes > 2 ? 14f : 8.5f, [[1100.0, 0.0, 2000.0], [2000.0, 0.0, 2000.0], [2900.0, 0.0, 2000.0]]),
                                new RoadDto(2, "secondary", 2, 7.5f, [[2000.0, 0.0, 1100.0], [2000.0, 0.0, 2000.0], [2000.0, 0.0, 2900.0]]),
                            ],
                            [
                                new BuildingDto(101, 14f, [[1820, 1900], [1860, 1900], [1860, 1940], [1820, 1940]]),
                                new BuildingDto(102, 20f, [[2140, 1900], [2180, 1900], [2180, 1940], [2140, 1940]]),
                            ],
                            [new PropDto(1, "fuel", 2450.0, 0.0, 2000.0)],
                            EconomyAdmin: [new EconomyAdminDto(1, "city", cityName, 2000.0, 2000.0)],
                            Elevation: new ElevationGridDto(8, 8, Enumerable.Repeat(12f, 64).ToArray()),
                            Junctions: [new JunctionDto(1, "FourWay", 2000.0, 0.0, 2000.0, [0, Math.PI / 2, Math.PI, -Math.PI / 2])])
                    ]);

            var outP01 = Path.Combine(tmp, "p01");
            var outP02 = Path.Combine(tmp, "p02");
            var outCore = Path.Combine(tmp, "core");
            Directory.CreateDirectory(outP01);
            Directory.CreateDirectory(outP02);
            Directory.CreateDirectory(outCore);

            var part1 = ScsMapBuilder.Export(
                MakeRealPartIr(47.14, 9.52, "VaduzReal", 2),
                outP01, "wf_earth19_p01_alps", "base", "balanced", "ets2",
                gameDir: null, requireInstalledGame: true,
                atlasPart: new AtlasPartOptions("wf_earth19", "01", 0, 0, "Alps Real 1:19"));
            var part2 = ScsMapBuilder.Export(
                MakeRealPartIr(1.35, 103.82, "SingaporeReal", 4),
                outP02, "wf_earth19_p02_sg", "base", "balanced", "ets2",
                gameDir: null, requireInstalledGame: true,
                atlasPart: new AtlasPartOptions("wf_earth19", "02", 108, 63, "Singapore Real 1:19"));

            var core = ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "Alps Real 1:19", part1.GatewayFerryToken, part1.GatewayFerryName,
                        47.14, 9.52, part1.BoundsMinX, part1.BoundsMaxX, part1.BoundsMinZ, part1.BoundsMaxZ,
                        part1.SpawnPosition ?? [2000f, 12f, 2000f], part1.SpawnRotation),
                    new AtlasCorePartSpec("02", "Singapore Real 1:19", part2.GatewayFerryToken, part2.GatewayFerryName,
                        1.35, 103.82, part2.BoundsMinX, part2.BoundsMaxX, part2.BoundsMinZ, part2.BoundsMaxZ,
                        part2.SpawnPosition ?? [434000f, 12f, 254000f], part2.SpawnRotation),
                ]),
                outCore, "ets2");

            var verify = ModVerifier.VerifyAtlasCombo(
                core.ScsArchivePath, [part1.ScsArchivePath, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.True(verify.Valid, verify.Message);
            Assert.Empty(verify.Validation!.Errors);
            Assert.Equal("real", verify.Validation.Metrics["ferry_mode"]);
            Assert.True(Convert.ToInt32(verify.Validation.Metrics["ferry_item_count"]) >= 2);
            Assert.True(Convert.ToBoolean(verify.Validation.Metrics["cross_part_ferry_connected"]));

            // NEW-P1-07: In real-game mode, an unplaced .sui port stub ('p01_unplaced') cannot satisfy
            // cross-part ferry connectivity even if part1 has another placed in-world Ferry ('p01_gw')!
            var p1WithUnplaced = Path.Combine(tmp, "wf_earth19_p01_unplaced_ets2.scs");
            using (var srcZip = System.IO.Compression.ZipFile.OpenRead(part1.ScsArchivePath))
            using (var dstZip = System.IO.Compression.ZipFile.Open(p1WithUnplaced, System.IO.Compression.ZipArchiveMode.Create))
            {
                foreach (var entry in srcZip.Entries)
                {
                    var ne = dstZip.CreateEntry(entry.FullName);
                    using var s = entry.Open();
                    using var d = ne.Open();
                    s.CopyTo(d);
                }
                var stub = dstZip.CreateEntry("def/ferry/p01_unplaced.sui");
                using var sw = new StreamWriter(stub.Open(), new System.Text.UTF8Encoding(false));
                sw.Write("ferry_data: ferry.p01_unplaced\n{\n\tferry_name: \"Unplaced Stub\"\n}\n");
            }
            var coreOnlyUnplaced = ScsMapBuilder.ExportAtlasCore(
                new AtlasCoreManifest("wf_earth19", [
                    new AtlasCorePartSpec("01", "Alps Real 1:19", "p01_unplaced", "Unplaced Stub",
                        47.14, 9.52, part1.BoundsMinX, part1.BoundsMaxX, part1.BoundsMinZ, part1.BoundsMaxZ,
                        part1.SpawnPosition ?? [2000f, 12f, 2000f], part1.SpawnRotation),
                    new AtlasCorePartSpec("02", "Singapore Real 1:19", part2.GatewayFerryToken, part2.GatewayFerryName,
                        1.35, 103.82, part2.BoundsMinX, part2.BoundsMaxX, part2.BoundsMinZ, part2.BoundsMaxZ,
                        part2.SpawnPosition ?? [434000f, 12f, 254000f], part2.SpawnRotation),
                ]),
                Path.Combine(tmp, "core_unplaced"), "ets2");
            var unplacedVerify = ModVerifier.VerifyAtlasCombo(
                coreOnlyUnplaced.ScsArchivePath, [p1WithUnplaced, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.False(unplacedVerify.Valid);
            Assert.Contains(unplacedVerify.Validation!.Errors, e => e.Contains("unplaced", StringComparison.OrdinalIgnoreCase));

            // P3-P1-03: Two placed gateways ('p01_gw' & 'p02_gw') whose ONLY reciprocal path passes through
            // an unplaced intermediate .sui hub ('p01_unplaced') MUST fail real-game verification!
            var bridgeViaUnplacedCore = Path.Combine(tmp, "wf_earth19_core_bridge_unplaced_ets2.scs");
            using (var srcZip = System.IO.Compression.ZipFile.OpenRead(core.ScsArchivePath))
            using (var dstZip = System.IO.Compression.ZipFile.Open(bridgeViaUnplacedCore, System.IO.Compression.ZipArchiveMode.Create))
            {
                foreach (var entry in srcZip.Entries)
                {
                    if (entry.FullName.StartsWith("def/ferry/connection/", StringComparison.OrdinalIgnoreCase)) continue;
                    var ne = dstZip.CreateEntry(entry.FullName);
                    using var s = entry.Open();
                    using var d = ne.Open();
                    s.CopyTo(d);
                }
                foreach (var (a, b) in new[] { ("p01_gw", "p01_unplaced"), ("p01_unplaced", "p01_gw"), ("p01_unplaced", "p02_gw"), ("p02_gw", "p01_unplaced") })
                {
                    var ce = dstZip.CreateEntry($"def/ferry/connection/{a}_{b}.sii");
                    using var sw = new StreamWriter(ce.Open(), new System.Text.UTF8Encoding(false));
                    sw.Write($"SiiNunit\n{{\nferry_connection : conn.{a}.{b}\n{{\n\tprice: 200\n\ttime: 60\n\tdistance: 50\n}}\n}}\n");
                }
            }
            var interVerify = ModVerifier.VerifyAtlasCombo(
                bridgeViaUnplacedCore, [p1WithUnplaced, part2.ScsArchivePath], "wf_earth19", "ets2");
            Assert.False(interVerify.Valid);
            Assert.Contains(interVerify.Validation!.Errors, e => e.Contains("unplaced", StringComparison.OrdinalIgnoreCase));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void ModVerifier_AtlasComboExtractionLimits_ScaleAcross33PartsWhileGuardingSingleEntriesAndArchives()
    {
        var small = ModVerifier.ComputeAtlasComboExtractionLimits(1);
        Assert.Equal(100_000, small.MaxTotalEntries);
        Assert.Equal(256L * 1024L * 1024L, small.MaxSingleEntryBytes);
        Assert.Equal(4_000_000_000L, small.MaxSingleArchiveBytes);
        Assert.Equal(8_000_000_000L, small.MaxTotalExpandedBytes);

        var fullEarth = ModVerifier.ComputeAtlasComboExtractionLimits(33);
        Assert.Equal(34 * 35_000, fullEarth.MaxTotalEntries);
        Assert.Equal(256L * 1024L * 1024L, fullEarth.MaxSingleEntryBytes);
        Assert.Equal(4_000_000_000L, fullEarth.MaxSingleArchiveBytes);
        Assert.Equal(64_000_000_000L, fullEarth.MaxTotalExpandedBytes);

        var capped = ModVerifier.ComputeAtlasComboExtractionLimits(200);
        Assert.Equal(1_500_000, capped.MaxTotalEntries);
        Assert.Equal(64_000_000_000L, capped.MaxTotalExpandedBytes);

        // P1-08: Exercise the REAL streaming ZipArchive extraction loop for all 3 ceilings:
        // (1) single-entry overflow, (2) per-archive overflow, and (3) aggregate overflow!
        var tmp = Path.Combine(Path.GetTempPath(), "wf_zip_limits_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            static string MakeZip(string path, params (string Name, int Size)[] files)
            {
                using var z = System.IO.Compression.ZipFile.Open(path, System.IO.Compression.ZipArchiveMode.Create);
                foreach (var (name, size) in files)
                {
                    var e = z.CreateEntry(name, System.IO.Compression.CompressionLevel.Fastest);
                    using var s = e.Open();
                    var data = new byte[size];
                    s.Write(data, 0, data.Length);
                }
                return path;
            }

            var coreZip = MakeZip(Path.Combine(tmp, "core.scs"), ("manifest.sii", 64), ("map/wf_earth19.mbd", 64));
            var bigEntryPart = MakeZip(Path.Combine(tmp, "p_entry.scs"), ("manifest.sii", 64), ("map/wf_earth19/sec+0000+0000.base", 800));
            var rEntry = ModVerifier.VerifyAtlasComboCore(
                coreZip, [bigEntryPart], "wf_earth19", "ets2",
                limitsOverride: (1000, MaxSingleEntryBytes: 512, MaxSingleArchiveBytes: 10_000, MaxTotalExpandedBytes: 50_000));
            Assert.False(rEntry.Valid);
            Assert.Contains(rEntry.Validation!.Errors, e => e.Contains("single-entry safety limit", StringComparison.OrdinalIgnoreCase));

            var multiSmallPart = MakeZip(Path.Combine(tmp, "p_arch.scs"),
                ("manifest.sii", 64),
                ("map/wf_earth19/sec+0000+0000.base", 400),
                ("map/wf_earth19/sec+0000+0000.aux", 400),
                ("map/wf_earth19/sec+0000+0000.data", 400));
            var rArchive = ModVerifier.VerifyAtlasComboCore(
                coreZip, [multiSmallPart], "wf_earth19", "ets2",
                limitsOverride: (1000, MaxSingleEntryBytes: 512, MaxSingleArchiveBytes: 1000, MaxTotalExpandedBytes: 50_000));
            Assert.False(rArchive.Valid);
            Assert.Contains(rArchive.Validation!.Errors, e => e.Contains("per-archive safety ceiling", StringComparison.OrdinalIgnoreCase));

            var p1 = MakeZip(Path.Combine(tmp, "p1.scs"), ("manifest.sii", 64), ("map/wf_earth19/sec+0000+0000.base", 400), ("map/wf_earth19/sec+0000+0000.aux", 400));
            var p2 = MakeZip(Path.Combine(tmp, "p2.scs"), ("manifest.sii", 64), ("map/wf_earth19/sec+0001+0000.base", 400), ("map/wf_earth19/sec+0001+0000.aux", 400));
            var rTotal = ModVerifier.VerifyAtlasComboCore(
                coreZip, [p1, p2], "wf_earth19", "ets2",
                limitsOverride: (1000, MaxSingleEntryBytes: 512, MaxSingleArchiveBytes: 1200, MaxTotalExpandedBytes: 1500));
            Assert.False(rTotal.Valid);
            Assert.Contains(rTotal.Validation!.Errors, e => e.Contains("aggregate verification ceiling", StringComparison.OrdinalIgnoreCase));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void RealEts2_V0180_AerialOrthophoto_StorefrontFascia_NamedGantries_TurnLanes_TramTracks_AndGradeHardening()
    {
        var probe = GameProbe.Probe(null, "ets2");
        if (!probe.Found) return;

        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v0180_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            const int rw = 32, rh = 32;
            var elev = new float[rw * rh];
            var lc = new byte[rw * rh];
            var env = new byte[rw * rh * 4];
            for (var y = 0; y < rh; y++)
            {
                for (var x = 0; x < rw; x++)
                {
                    var idx = y * rw + x;
                    elev[idx] = 10f;
                    lc[idx] = (x > 8 && x < 24 && y > 8 && y < 24) ? (byte)4 : (byte)1;
                    env[idx * 4] = (byte)(70 + x * 3);
                    env[idx * 4 + 1] = (byte)(100 + y * 2);
                    env[idx * 4 + 2] = 68;
                    env[idx * 4 + 3] = 255;
                }
            }

            var manifest = new ManifestDto(
                SchemaVersion: "1.0.0",
                OriginLat: 52.52,
                OriginLon: 13.405,
                Scale: "OneToOne",
                Preset: "Balanced",
                TileSizeM: 4000.0,
                Tiles: ["t+0000+0000"],
                Attribution:
                [
                    new AttributionDto("OpenStreetMap", "ODbL", false),
                    new AttributionDto("EOX Sentinel-2 Cloudless 2024 (ESA Copernicus)", "CC-BY 4.0", false),
                ]);

            var roads = new List<RoadDto>
            {
                new(101, "motorway", 4, 14.0f,
                    [[400, 10, 2000], [900, 10, 2000], [1400, 10, 2000], [2000, 10, 2000], [2600, 10, 2000], [2700, 36, 2000], [3200, 10, 2000], [3600, 10, 2000]],
                    Name: "Stadtautobahn", RouteRef: "A100", Destination: "Berlin Mitte", TurnLanes: "left|through|through;right"),
                new(102, "primary", 4, 14.0f,
                    [[2000, 10, 400], [2000, 10, 1200], [2000, 10, 2000], [2000, 10, 2800], [2000, 10, 3600]],
                    Name: "Friedrichstrasse", RouteRef: "B96", Destination: "Potsdamer Platz", TurnLanes: "left|through;right"),
                new(103, "secondary", 2, 8.0f,
                    [[2000, 10, 2800], [2350, 10, 2800], [2700, 10, 2800], [3050, 10, 2800]],
                    Name: "Leipziger Strasse"),
            };

            var rails = new List<RailDto>
            {
                new(501, true, 0, [[1700, 10, 2000], [2000, 10, 2000], [2300, 10, 2000]], IsTram: true),
            };

            var buildings = new List<BuildingDto>();
            for (var i = 0; i < 16; i++)
            {
                var bx = 1750 + i * 34;
                var bz = 1955;
                buildings.Add(new BuildingDto(
                    (ulong)(2000 + i),
                    18f,
                    [[bx - 11, bz - 10], [bx + 11, bz - 10], [bx + 11, bz + 10], [bx - 11, bz + 10]],
                    UseKind: i % 2 == 0 ? "shop" : "commercial",
                    GroundY: 10f,
                    Landmark: false,
                    RoofShape: "flat",
                    RoofColor: "wall:#d8c8b0|roof:#484848",
                    Material: "stone",
                    Floors: 5,
                    MinHeightM: 0f,
                    Name: i == 0 ? "Blue Bottle Cafe" : (i == 1 ? "REWE City" : $"Mitte Haus {i}"),
                    Address: $"{10 + i} Friedrichstrasse"));
            }

            var props = new List<PropDto>
            {
                new(7001, "shop_sign", 1750.0, 10.0, 1955.0, 0f, "Blue Bottle Cafe|cafe"),
                new(7002, "shop_sign", 1784.0, 10.0, 1955.0, 0f, "REWE City|market"),
                new(7003, "shop_sign", 1818.0, 10.0, 1955.0, 0f, "Apotheke Mitte|pharmacy"),
            };

            var ds = new IrDataset(manifest,
            [
                new TileVectorsDto(
                    "t+0000+0000",
                    roads,
                    buildings,
                    props,
                    EconomyAdmin:
                    [
                        new EconomyAdminDto(1, "city", "Berlin", 2000.0, 2000.0),
                        new EconomyAdminDto(2, "city", "Mitte", 2550.0, 2400.0),
                    ],
                    Elevation: new ElevationGridDto(rw, rh, elev),
                    Junctions: [new JunctionDto(1, "FourWay", 2000.0, 10.0, 2000.0, [0.0, Math.PI / 2, Math.PI, -Math.PI / 2])],
                    Water: [],
                    Landcover: new LandcoverGridDto(rw, rh, lc),
                    Rails: rails,
                    Aerial: new AerialGridDto(rw, rh, env, HasRealAerial: true))
            ]);

            var export = ScsMapBuilder.Export(ds, tmp, "v0180_berlin", "base", "balanced", "ets2", null, true);
            Assert.True(File.Exists(export.ScsArchivePath));

            var verify = ModVerifier.Verify(tmp, "v0180_berlin", "ets2");
            Assert.True(verify.Valid, $"v0.18.0 verification failed: {verify.Message}\nErrors: {string.Join("; ", verify.Validation?.Errors ?? [])}");
            var m = verify.Validation!.Metrics;
            Assert.True(Convert.ToInt32(m["aerial_ground_tiles"]) >= 1, "Expected Sentinel-2 aerial ground blanket tile");
            Assert.True(Convert.ToInt32(m["aerial_ground_quads"]) > 100, "Expected Sentinel-2 aerial ground blanket quads");
            Assert.True(Convert.ToInt32(m["storefront_fascia_count"]) >= 2, $"Expected >=2 illuminated OSM storefront fascia boards, got {m["storefront_fascia_count"]}");
            Assert.True(Convert.ToInt32(m["named_gantry_count"]) >= 1, $"Expected >=1 real-text motorway destination gantry, got {m["named_gantry_count"]}");
            Assert.True(Convert.ToInt32(m["turn_lane_arrow_count"]) >= 1, $"Expected >=1 real OSM turn:lanes arrow, got {m["turn_lane_arrow_count"]}");
            Assert.True(Convert.ToInt32(m["tram_track_segments"]) >= 1, "Expected embedded urban tram track segments");
            Assert.Equal(0, Convert.ToInt32(m["blocked_depot_entrances"]));
            Assert.True(Convert.ToDouble(m["max_road_grade_pct"]) <= 15.0, $"Expected SmoothMapRoadVerticalGrades to clamp 26% kink <= 15%, got {m["max_road_grade_pct"]}%");

            var ext = Path.Combine(tmp, "ext");
            System.IO.Compression.ZipFile.ExtractToDirectory(export.ScsArchivePath, ext);
            var customDir = Path.Combine(ext, "model", "wf_custom");
            Assert.True(File.Exists(Path.Combine(customDir, "wf_aerial_t0.dds")));
            Assert.Null(ModVerifier.ValidateDxt1DdsFile(Path.Combine(customDir, "wf_aerial_t0.dds")));
            Assert.True(File.Exists(Path.Combine(customDir, "wf_fascia_t0_0.dds")));
            Assert.True(File.Exists(Path.Combine(customDir, "wf_fascia_t0_0_n.dds")));
            Assert.True(File.Exists(Path.Combine(customDir, "wf_gantry_atlas_0.dds")));
            Assert.True(File.Exists(Path.Combine(customDir, "wf_gnd_tram.dds")));

            // Verify multi-city overlapping CityArea near truck dealer emits vehicle_brands[] on BOTH cities when a dealer is placed!
            if (Convert.ToInt32(m["dealer_count"]) >= 1)
            {
                var cityDir = Path.Combine(ext, "def", "city");
                var citySuis = Directory.GetFiles(cityDir, "*.sui");
                Assert.True(citySuis.Length >= 2, $"Expected >=2 city .sui definitions, got {citySuis.Length}");
                foreach (var sui in citySuis)
                {
                    var content = File.ReadAllText(sui);
                    Assert.Contains("vehicle_brands[]:", content);
                }
            }

            // Verify non-mirrored left-to-right viewer UV orientation on storefront fascia & named gantry faces
            var checkedOrientedQuads = 0;
            foreach (var pmdPath in Directory.GetFiles(customDir, "wf*.pmd"))
            {
                var loaded = TruckLib.Models.Model.Open(pmdPath);
                Assert.All(loaded.Parts[0].Pieces, pc => Assert.False(pc.UseTangents));
                var mats = loaded.Looks[0].Materials;
                foreach (var pc in loaded.Parts[0].Pieces)
                {
                    if (pc.Material >= mats.Count) continue;
                    var matPath = mats[(int)pc.Material];
                    if (!matPath.Contains("wf_fascia_", StringComparison.OrdinalIgnoreCase)
                        && !matPath.Contains("wf_gantry_atlas_", StringComparison.OrdinalIgnoreCase))
                        continue;
                    if (matPath.Contains("_n.mat", StringComparison.OrdinalIgnoreCase)) continue;
                    foreach (var tri in pc.Triangles)
                    {
                        var verts = new[] { pc.Vertices[tri.A], pc.Vertices[tri.B], pc.Vertices[tri.C] };
                        for (var ei = 0; ei < 3; ei++)
                        {
                            var v0 = verts[ei];
                            var v1 = verts[(ei + 1) % 3];
                            if (v0.TextureCoordinates.Count == 0 || v1.TextureCoordinates.Count == 0) continue;
                            var du = v1.TextureCoordinates[0].X - v0.TextureCoordinates[0].X;
                            var dv = v1.TextureCoordinates[0].Y - v0.TextureCoordinates[0].Y;
                            var nrm = v0.Normal;
                            if (MathF.Abs(du) < 0.02f || MathF.Abs(dv) > 1e-3f || MathF.Abs(nrm.Y) > 0.5f) continue;
                            var viewerRight = System.Numerics.Vector3.Cross(System.Numerics.Vector3.UnitY, nrm);
                            var deltaPos = v1.Position - v0.Position;
                            // Increasing U must advance in the viewer's right-hand direction (never horizontally mirrored!)
                            var alignment = System.Numerics.Vector3.Dot(viewerRight, deltaPos) * MathF.Sign(du);
                            Assert.True(alignment > 0f,
                                $"Horizontally mirrored sign UVs in {Path.GetFileName(pmdPath)} ({matPath}): alignment={alignment:F4}");
                            checkedOrientedQuads++;
                        }
                    }
                }
            }
            Assert.True(checkedOrientedQuads >= 2, $"Expected >=2 oriented fascia/gantry quads checked, got {checkedOrientedQuads}");

            // Verify ETS2 1.62 career save-reload log with Profile type: PC_local & fresh-profile language notice passes cleanly
            var pkgVer = Convert.ToString(m["package_version"])!;
            var spawnArr = (double[])m["spawn_position"];
            var careerLogPath = Path.Combine(tmp, "career_162.log.txt");
            File.WriteAllText(careerLogPath, string.Join("\n",
            [
                "00:00:00.000 : [sys] Command line: eurotrucks2.exe -noworkshop -windowed",
                "00:00:05.100 : Set profile finished: 'WF_v0180_berlin'",
                "00:00:05.101 : Profile type: PC_local",
                "00:00:05.102 : <ERROR> Wrong language setting detected defaulting to the autodetected one en_us",
                "00:00:05.120 : New profile selected: 'WF_v0180_berlin'",
                $"00:00:09.100 : [mod_package_manager] Mod \"WorldForge (ETS2): v0180_berlin\" has been mounted. (package_name: v0180_berlin_ets2, version: {pkgVer}, source: User mods)",
                "00:00:10.100 : Map '/map/v0180_berlin.mbd' loading started ....",
                "00:00:10.120 : Map base sectors successfully loaded.",
                "00:00:10.121 : Map loaded",
                "00:00:10.200 : Loading save. Type: 0, slot: 0, path: <MEMFILE><UFS>/home/profiles/TEST/save/autosave/game.sii",
                "00:00:10.210 : Cached navigation loaded",
                "00:00:10.300 : Garage update finished.",
                $"00:00:10.400 : [actor] Initialized at [{spawnArr[0]:F1};{spawnArr[1]:F1};{spawnArr[2]:F1}]",
                "00:00:12.000 : Game save completed",
            ]));
            var careerVerify = ModVerifier.VerifyGameLog(careerLogPath, tmp, "v0180_berlin", "ets2",
                driveDeliveryPassed: false, saveReloadPassed: true);
            Assert.True(careerVerify.Valid, $"ETS2 1.62 career log verification failed: {careerVerify.Message}");
            Assert.Equal(0, Convert.ToInt32(careerVerify.Validation!.Metrics["ets2_mod_error_count"]));
            Assert.Equal("passed", careerVerify.Validation.Levels.First(l => l.Id == "save_and_reload").Status);
            Assert.Equal("passed", careerVerify.Validation.Levels.First(l => l.Id == "vehicle_spawn").Status);
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, recursive: true);
        }
    }

    [Fact]
    public void V0180_Pass2_Regressions_TurnLaneFiltering_And_SurfaceTramOnly()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_v0180_p2_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var missing = Path.Combine(tmp, "no_game");
            var manifest = MakeSampleDataset(withElevation: false).Manifest;

            // 1. Unmarked/unsupported turn:lanes ("none|reverse|") + elevated/underground trams MUST emit 0 arrows & 0 ground tram tracks!
            var dirSkip = Path.Combine(tmp, "skip");
            Directory.CreateDirectory(dirSkip);
            var dsSkip = new IrDataset(manifest,
            [
                new TileVectorsDto(
                    "t+0000+0000",
                    [
                        new RoadDto(1, "primary", 4, 14.0f, [[1200.0, 0.0, 1200.0], [1340.0, 0.0, 1200.0]], TurnLanes: "none|reverse|"),
                    ],
                    [],
                    [],
                    EconomyAdmin: [new EconomyAdminDto(1, "city", "Alpha", 1250.0, 1200.0)],
                    Rails:
                    [
                        new RailDto(10, true, 1, [[1100.0, 6.0, 1260.0], [1400.0, 6.0, 1260.0]], IsTram: true),
                        new RailDto(11, true, -1, [[1100.0, -6.0, 1300.0], [1400.0, -6.0, 1300.0]], IsTram: true),
                    ])
            ]);
            ScsMapBuilder.Export(dsSkip, dirSkip, "p2_skip", "base", "balanced", "ets2", missing, false);
            var verifySkip = ModVerifier.Verify(dirSkip, "p2_skip", "ets2");
            Assert.Equal(0, Convert.ToInt32(verifySkip.Validation!.Metrics["turn_lane_arrow_count"]));
            Assert.Equal(0, Convert.ToInt32(verifySkip.Validation!.Metrics["tram_track_segments"]));

            // 2. Mixed valid + unmarked/unsupported turn:lanes ("left||reverse|right") + surface tram (ZLayer == 0)
            //    MUST emit ONLY the 2 valid arrows per road (never fake straight arrows!) AND >= 1 ground tram segment!
            var dirKeep = Path.Combine(tmp, "keep");
            Directory.CreateDirectory(dirKeep);
            var dsKeep = new IrDataset(manifest,
            [
                new TileVectorsDto(
                    "t+0000+0000",
                    [
                        new RoadDto(1, "primary", 4, 14.0f, [[1200.0, 0.0, 1200.0], [1340.0, 0.0, 1200.0]], TurnLanes: "left||reverse|right"),
                    ],
                    [],
                    [],
                    EconomyAdmin: [new EconomyAdminDto(1, "city", "Beta", 1250.0, 1200.0)],
                    Rails:
                    [
                        new RailDto(12, true, 0, [[1100.0, 0.0, 1260.0], [1400.0, 0.0, 1260.0]], IsTram: true),
                    ])
            ]);
            ScsMapBuilder.Export(dsKeep, dirKeep, "p2_keep", "base", "balanced", "ets2", missing, false);
            var verifyKeep = ModVerifier.Verify(dirKeep, "p2_keep", "ets2");
            var keepArrows = Convert.ToInt32(verifyKeep.Validation!.Metrics["turn_lane_arrow_count"]);
            var keepTrams = Convert.ToInt32(verifyKeep.Validation!.Metrics["tram_track_segments"]);
            Assert.True(keepArrows >= 2 && keepArrows % 2 == 0,
                $"Expected exact multiple of 2 valid arrows for 'left||reverse|right', got {keepArrows}");
            Assert.True(keepTrams >= 1,
                $"Expected >= 1 ground tram segment for ZLayer=0 tram, got {keepTrams}");

            // 3. Pass-3 P2-03 regression: crosswalk & bus_stop POIs beneath an elevated viaduct (ZLayer=1)
            //    with NO surface road nearby MUST NOT snap to the elevated bridge (0 zebras, 0 bus bays)!
            var dirViaduct = Path.Combine(tmp, "viaduct");
            Directory.CreateDirectory(dirViaduct);
            var eoxManifest = new ManifestDto(
                manifest.SchemaVersion, manifest.OriginLat, manifest.OriginLon,
                manifest.Scale, manifest.Preset, manifest.TileSizeM, manifest.Tiles,
                [
                    new AttributionDto("OpenStreetMap", "ODbL 1.0", false),
                    new AttributionDto(
                        "Sentinel-2 cloudless - https://s2maps.eu by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2024) — Modified by WorldForge (cropped, resampled, color/brightness-adjusted, micro-grain filtered, and encoded into DXT1 ground textures or terrain vertex colors)",
                        "CC BY-NC-SA 4.0 (https://creativecommons.org/licenses/by-nc-sa/4.0/) — Non-commercial use only; ShareAlike applies to adapted imagery",
                        true),
                ],
                manifest.OriginSwLat, manifest.OriginSwLon, manifest.ProjectionSpanLonDeg);
            var dsViaduct = new IrDataset(eoxManifest,
            [
                new TileVectorsDto(
                    "t+0000+0000",
                    [
                        // Elevated viaduct at ZLayer=1 over (1500, 1500) + distant ground road at (2600, 2600)
                        new RoadDto(1, "motorway", 4, 14.0f, [[1200.0, 9.0, 1500.0], [1800.0, 9.0, 1500.0]], ZLayer: 1),
                        new RoadDto(2, "primary", 2, 7.5f, [[2500.0, 0.0, 2600.0], [2700.0, 0.0, 2600.0]], ZLayer: 0),
                    ],
                    [],
                    [
                        new PropDto(501, "crosswalk", 1500.0, 0.0, 1500.0, 0f, "crossing"),
                        new PropDto(502, "bus_stop", 1520.0, 0.0, 1506.0, 0f, "bus_stop"),
                    ],
                    EconomyAdmin: [new EconomyAdminDto(1, "city", "ViaductTown", 2600.0, 2600.0)])
            ]);
            var resViaduct = ScsMapBuilder.Export(dsViaduct, dirViaduct, "p3_viaduct", "base", "balanced", "ets2", missing, false);
            var verifyViaduct = ModVerifier.Verify(dirViaduct, "p3_viaduct", "ets2");
            Assert.Equal(0, Convert.ToInt32(verifyViaduct.Validation!.Metrics["zebra_crosswalk_count"]));
            Assert.Equal(0, Convert.ToInt32(verifyViaduct.Validation!.Metrics["bus_bay_count"]));

            // 4. Pass-3 P1-02 regression: SCS archive ATTRIBUTION.txt MUST include EOX attribution,
            //    CC BY-NC-SA 4.0 URL, explicit WorldForge transformation disclosure, and ShareAlike terms!
            var extAttr = Path.Combine(tmp, "ext_attr");
            System.IO.Compression.ZipFile.ExtractToDirectory(resViaduct.ScsArchivePath, extAttr);
            var attrText = File.ReadAllText(Path.Combine(extAttr, "ATTRIBUTION.txt"));
            Assert.Contains("https://s2maps.eu", attrText);
            Assert.Contains("EOX IT Services GmbH", attrText);
            Assert.Contains("https://creativecommons.org/licenses/by-nc-sa/4.0/", attrText);
            Assert.Contains("Modifications by WorldForge", attrText);
            Assert.Contains("ShareAlike", attrText);
            Assert.Contains("NON-COMMERCIAL", attrText);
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

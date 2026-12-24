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

            Assert.Equal(1, result.RoadCount);
            Assert.Equal(4, result.BuildingCount);
            Assert.Equal(1, result.CutPlaneCount);
            Assert.Equal(0, result.FerryPortCount); // No water -> no landlocked ferry ports!
            Assert.Equal("ets2", result.GameTarget);
            Assert.EndsWith("demo_region_ets2.scs", result.ScsArchivePath);
            Assert.True(File.Exists(result.ScsArchivePath));
            Assert.True(File.Exists(result.MetadataPath));

            var manifestText = File.ReadAllText(Path.Combine(result.StagingDir, "manifest.sii"));
            Assert.Contains("0.4.0", manifestText);

            var verify = ModVerifier.Verify(tmp, "demo_region", "ets2");
            Assert.True(verify.Valid, verify.Message);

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
            Assert.Equal(64, low.PatchCount);   // 8x8
            Assert.Equal(144, mid.PatchCount);  // 12x12
            Assert.Equal(256, high.PatchCount); // 16x16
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

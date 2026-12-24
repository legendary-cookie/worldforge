using WorldForge.ExporterScs;
using Xunit;

namespace WorldForge.ExporterScs.Tests;

public class ExporterScsTests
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
            Assert.Contains("0.3.3", manifestText);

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
}

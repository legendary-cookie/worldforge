using WorldForge.ExporterScs;
using Xunit;

namespace WorldForge.ExporterScs.Tests;

public class ExporterScsTests
{
    private static IrDataset MakeSampleDataset() =>
        new(
            new ManifestDto(
                "1.0.0",
                52.52,
                13.405,
                "OneToOne",
                "Balanced",
                4000.0,
                ["t+0000+0000"],
                [new AttributionDto("OpenStreetMap", "ODbL", false)]),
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
                    [])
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
            Assert.Equal("ets2", result.GameTarget);
            Assert.EndsWith("demo_region_ets2.scs", result.ScsArchivePath);
            Assert.True(File.Exists(result.ScsArchivePath));
            Assert.True(File.Exists(result.MetadataPath));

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
    public void ResolveEts2Country_ResolvesBrusselsAndUnknownCorrectly()
    {
        Assert.Equal("belgium", ScsMapBuilder.ResolveEts2Country(50.8503, 4.3517));
        Assert.Equal("luxembourg", ScsMapBuilder.ResolveEts2Country(49.6116, 6.1319));
        Assert.Equal("switzerland", ScsMapBuilder.ResolveEts2Country(47.3769, 8.5417));
        Assert.Equal("unknown", ScsMapBuilder.ResolveEts2Country(1.3521, 103.8198)); // Singapore
    }
}

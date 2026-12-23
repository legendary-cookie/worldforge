using WorldForge.ExporterScs;
using Xunit;

namespace WorldForge.ExporterScs.Tests;

public class ExporterScsTests
{
    [Fact]
    public void GameProbe_HandlesMissingExplicitPath()
    {
        var missing = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        var res = GameProbe.Probe(missing);
        Assert.False(res.Found);
        Assert.Empty(res.Dlcs);
    }

    [Fact]
    public void ScsMapBuilder_ExportsAndVerifiesScsArchive()
    {
        var tmp = Path.Combine(Path.GetTempPath(), "wf_scs_test_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            var ir = new IrDataset(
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

            var result = ScsMapBuilder.Export(ir, tmp, "demo_region", "base", "balanced");
            Assert.Equal(1, result.RoadCount);
            Assert.Equal(4, result.BuildingCount);
            Assert.Equal(1, result.CutPlaneCount);
            Assert.True(File.Exists(result.ScsArchivePath));

            var verify = ModVerifier.Verify(tmp, "demo_region");
            Assert.True(verify.Valid, verify.Message);
        }
        finally
        {
            if (Directory.Exists(tmp))
            {
                Directory.Delete(tmp, recursive: true);
            }
        }
    }
}

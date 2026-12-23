using System.IO.Compression;
using System.Numerics;
using System.Text;
using TruckLib.ScsMap;

namespace WorldForge.ExporterScs;

public sealed record ExportResult(
    string ScsArchivePath,
    string StagingDir,
    int RoadCount,
    int BuildingCount,
    int CutPlaneCount);

public static class ScsMapBuilder
{
    public static ExportResult Export(
        IrDataset ir,
        string outDir,
        string modName,
        string dlcMode,
        string perfTier)
    {
        var stagingDir = Path.Combine(outDir, $"{modName}_staging");
        if (Directory.Exists(stagingDir))
        {
            Directory.Delete(stagingDir, recursive: true);
        }
        Directory.CreateDirectory(stagingDir);

        var map = new Map
        {
            NormalScale = ir.Manifest.Scale switch
            {
                "OneToFive" => 5,
                "OneToTen" => 10,
                "OneToNineteen" => 19,
                _ => 1,
            },
            CityScale = 1,
        };

        var assets = AssetCatalog.Inspect(null);
        var motorwayLook = assets.RoadMotorway ?? "un22_2m";
        var primaryLook = assets.RoadPrimary ?? "look0";
        var buildingModel = assets.BuildingModel ?? "blkw_2t004";

        var roadCount = 0;
        var buildingCount = 0;
        var cutPlaneCount = 0;

        foreach (var tile in ir.Tiles)
        {
            var (tx, ty) = ParseTileOffset(tile.TileId);
            var offX = tx * 4000f;
            var offZ = ty * 4000f;

            foreach (var road in tile.Roads)
            {
                if (road.PointsXyz.Count < 2)
                {
                    continue;
                }
                var roadLook = road.Class switch
                {
                    "motorway" or "motorway_link" => motorwayLook,
                    _ => primaryLook,
                };
                for (var i = 0; i < road.PointsXyz.Count - 1; i++)
                {
                    var a = road.PointsXyz[i];
                    var b = road.PointsXyz[i + 1];
                    var p0 = new Vector3((float)a[0] + offX, (float)a[1], (float)a[2] + offZ);
                    var p1 = new Vector3((float)b[0] + offX, (float)b[1], (float)b[2] + offZ);
                    var dist = Vector3.Distance(p0, p1);
                    if (dist < 1.0f)
                    {
                        continue;
                    }
                    var steps = Math.Max(1, (int)Math.Ceiling(dist / 400.0f));
                    for (var s = 0; s < steps; s++)
                    {
                        var sp0 = Vector3.Lerp(p0, p1, (float)s / steps);
                        var sp1 = Vector3.Lerp(p0, p1, (float)(s + 1) / steps);
                        var rItem = Road.Add(map, sp0, sp1, roadLook);
                        rItem.Left.Terrain.Size = 40;
                        rItem.Right.Terrain.Size = 40;
                        roadCount++;
                    }
                }
            }

            foreach (var b in tile.Buildings)
            {
                if (b.FootprintXy.Count == 0)
                {
                    continue;
                }
                var cx = (float)b.FootprintXy.Average(p => p[0]) + offX;
                var cz = (float)b.FootprintXy.Average(p => p[1]) + offZ;
                _ = Model.Add(map, new Vector3(cx, 0f, cz), buildingModel, "default", "default");
                buildingCount++;
            }

            if (tile.Buildings.Count >= 4)
            {
                CutPlane.Add(map, [new Vector3(2000f + offX, 0f, 2000f + offZ), new Vector3(2000f + offX, 0f, 2100f + offZ)], false);
                cutPlaneCount++;
            }
        }

        var mapDir = Path.Combine(stagingDir, "map");
        Directory.CreateDirectory(mapDir);
        map.Save(mapDir, modName);

        var defCityDir = Path.Combine(stagingDir, "def", "city");
        Directory.CreateDirectory(defCityDir);
        var cityToken = $"wf_{modName}";
        if (cityToken.Length > 12) cityToken = cityToken[..12];
        File.WriteAllText(
            Path.Combine(stagingDir, "def", $"city.{cityToken}.sii"),
            $"SiiNunit\n{{\n@include \"city/{cityToken}.sui\"\n}}\n",
            Encoding.UTF8);
        File.WriteAllText(
            Path.Combine(defCityDir, $"{cityToken}.sui"),
            $"city_data: city.{cityToken}\n{{\n\tcity_name: \"{modName}\"\n\tcity_name_localized: \"{modName}\"\n\tcountry: germany\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_x_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n\tmap_y_offsets[]: 0\n}}\n",
            Encoding.UTF8);

        File.WriteAllText(
            Path.Combine(stagingDir, "manifest.sii"),
            $"SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"1.0.0\"\n\tdisplay_name: \"WorldForge: {modName}\"\n\tauthor: \"WorldForge\"\n\tcategory[]: \"map\"\n\tdescription_file: \"description.txt\"\n}}\n}}\n",
            Encoding.UTF8);

        File.WriteAllText(
            Path.Combine(stagingDir, "description.txt"),
            $"Generated by WorldForge (DLC mode: {dlcMode}, Perf tier: {perfTier}).\nRun 'eurotrucks2.exe -edit {modName}' -> 'edit_build' -> 'edit_save' before driving.\n",
            Encoding.UTF8);

        var attr = new StringBuilder();
        attr.AppendLine("WorldForge Generated Mod — Dataset Attribution");
        attr.AppendLine("==============================================");
        if (ir.Manifest.Attribution.Any(a => a.NonCommercial))
        {
            attr.AppendLine("WARNING: NON-COMMERCIAL datasets enabled. Do not distribute commercially.");
        }
        foreach (var a in ir.Manifest.Attribution)
        {
            attr.AppendLine($"- {a.Dataset} ({a.License})");
        }
        File.WriteAllText(Path.Combine(stagingDir, "ATTRIBUTION.txt"), attr.ToString(), Encoding.UTF8);

        Directory.CreateDirectory(outDir);
        var scsPath = Path.Combine(outDir, $"{modName}.scs");
        if (File.Exists(scsPath))
        {
            File.Delete(scsPath);
        }
        using (var zipStream = new FileStream(scsPath, FileMode.Create))
        using (var archive = new ZipArchive(zipStream, ZipArchiveMode.Create))
        {
            foreach (var filePath in Directory.GetFiles(stagingDir, "*", SearchOption.AllDirectories))
            {
                var relPath = Path.GetRelativePath(stagingDir, filePath).Replace('\\', '/');
                archive.CreateEntryFromFile(filePath, relPath, CompressionLevel.NoCompression);
            }
        }

        return new ExportResult(scsPath, stagingDir, roadCount, buildingCount, cutPlaneCount);
    }

    private static (int tx, int ty) ParseTileOffset(string tileId)
    {
        // Format: t+0000+0000 or t-0001+0002
        if (tileId.Length >= 11 && tileId[0] == 't')
        {
            if (int.TryParse(tileId.AsSpan(1, 5), out var tx) &&
                int.TryParse(tileId.AsSpan(6, 5), out var ty))
            {
                return (tx, ty);
            }
        }
        return (0, 0);
    }
}

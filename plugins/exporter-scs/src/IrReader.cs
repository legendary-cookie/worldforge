using System.Text.Json;
using System.Text.Json.Serialization;
using Parquet;

namespace WorldForge.ExporterScs;

public sealed record AttributionDto(
    [property: JsonPropertyName("dataset")] string Dataset,
    [property: JsonPropertyName("license")] string License,
    [property: JsonPropertyName("non_commercial")] bool NonCommercial);

public sealed record ManifestDto(
    [property: JsonPropertyName("schema_version")] string SchemaVersion,
    [property: JsonPropertyName("origin_lat")] double OriginLat,
    [property: JsonPropertyName("origin_lon")] double OriginLon,
    [property: JsonPropertyName("scale")] string Scale,
    [property: JsonPropertyName("preset")] string Preset,
    [property: JsonPropertyName("tile_size_m")] double TileSizeM,
    [property: JsonPropertyName("tiles")] List<string> Tiles,
    [property: JsonPropertyName("attribution")] List<AttributionDto> Attribution);

public sealed record RoadDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("class")] string Class,
    [property: JsonPropertyName("lanes")] byte Lanes,
    [property: JsonPropertyName("width_m")] float WidthM,
    [property: JsonPropertyName("points_xyz")] List<double[]> PointsXyz);

public sealed record BuildingDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("height_m")] float HeightM,
    [property: JsonPropertyName("footprint_xy")] List<double[]> FootprintXy,
    [property: JsonPropertyName("use_kind")] string? UseKind = null,
    [property: JsonPropertyName("ground_y")] float GroundY = 0f);

public sealed record PropDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("x")] double X,
    [property: JsonPropertyName("y")] double Y,
    [property: JsonPropertyName("z")] double Z);

public sealed record EconomyAdminDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("x")] double X,
    [property: JsonPropertyName("y")] double Y);

public sealed record TileVectorsDto(
    string TileId,
    List<RoadDto> Roads,
    List<BuildingDto> Buildings,
    List<PropDto> Props,
    List<EconomyAdminDto>? EconomyAdmin = null);

public sealed record IrDataset(ManifestDto Manifest, List<TileVectorsDto> Tiles);

public static class IrReader
{
    public static async Task<IrDataset> ReadAllAsync(string irRoot)
    {
        var manifestPath = Path.Combine(irRoot, "manifest.json");
        var manifestJson = await File.ReadAllTextAsync(manifestPath);
        var manifest = JsonSerializer.Deserialize<ManifestDto>(manifestJson)
            ?? throw new InvalidDataException("Failed to deserialize manifest.json");

        var tiles = new List<TileVectorsDto>();
        foreach (var tileId in manifest.Tiles)
        {
            var tileDir = Path.Combine(irRoot, "tiles", tileId);
            var roads = await ReadJsonParquetAsync<RoadDto>(Path.Combine(tileDir, "roads.parquet"));
            var buildings = await ReadJsonParquetAsync<BuildingDto>(Path.Combine(tileDir, "buildings.parquet"));
            var props = await ReadJsonParquetAsync<PropDto>(Path.Combine(tileDir, "props.parquet"));
            var economyAdmin = await ReadJsonParquetAsync<EconomyAdminDto>(Path.Combine(tileDir, "economy_admin.parquet"));
            tiles.Add(new TileVectorsDto(tileId, roads, buildings, props, economyAdmin));
        }
        return new IrDataset(manifest, tiles);
    }

    private static async Task<List<T>> ReadJsonParquetAsync<T>(string path)
    {
        var list = new List<T>();
        if (!File.Exists(path))
        {
            return list;
        }
        await using var fs = File.OpenRead(path);
        using var reader = await ParquetReader.CreateAsync(fs);
        for (var rg = 0; rg < reader.RowGroupCount; rg++)
        {
            using var rgReader = reader.OpenRowGroupReader(rg);
            var field = reader.Schema.DataFields[0];
            var col = await rgReader.ReadColumnAsync(field);
            if (col.Data is string[] payloads)
            {
                foreach (var json in payloads)
                {
                    if (!string.IsNullOrWhiteSpace(json))
                    {
                        var item = JsonSerializer.Deserialize<T>(json);
                        if (item is not null)
                        {
                            list.Add(item);
                        }
                    }
                }
            }
        }
        return list;
    }
}

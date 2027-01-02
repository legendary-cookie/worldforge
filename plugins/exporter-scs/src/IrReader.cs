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
    [property: JsonPropertyName("attribution")] List<AttributionDto> Attribution,
    [property: JsonPropertyName("origin_sw_lat")] double? OriginSwLat = null,
    [property: JsonPropertyName("origin_sw_lon")] double? OriginSwLon = null,
    [property: JsonPropertyName("projection_span_lon_deg")] double? ProjectionSpanLonDeg = null);

public sealed record RoadDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("class")] string Class,
    [property: JsonPropertyName("lanes")] byte Lanes,
    [property: JsonPropertyName("width_m")] float WidthM,
    [property: JsonPropertyName("points_xyz")] List<double[]> PointsXyz,
    [property: JsonPropertyName("z_layer")] sbyte ZLayer = 0,
    [property: JsonPropertyName("surface")] string? Surface = null,
    [property: JsonPropertyName("oneway")] bool Oneway = false,
    [property: JsonPropertyName("name")] string? Name = null,
    [property: JsonPropertyName("route_ref")] string? RouteRef = null,
    [property: JsonPropertyName("bridge_structure")] string? BridgeStructure = null,
    [property: JsonPropertyName("destination")] string? Destination = null,
    [property: JsonPropertyName("turn_lanes")] string? TurnLanes = null);

public sealed record RailDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("electrified")] bool Electrified,
    [property: JsonPropertyName("z_layer")] sbyte ZLayer,
    [property: JsonPropertyName("points_xyz")] List<double[]> PointsXyz,
    [property: JsonPropertyName("is_tram")] bool IsTram = false);

public sealed record BuildingDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("height_m")] float HeightM,
    [property: JsonPropertyName("footprint_xy")] List<double[]> FootprintXy,
    [property: JsonPropertyName("use_kind")] string? UseKind = null,
    [property: JsonPropertyName("ground_y")] float GroundY = 0f,
    [property: JsonPropertyName("landmark")] bool Landmark = false,
    [property: JsonPropertyName("roof_shape")] string? RoofShape = null,
    [property: JsonPropertyName("roof_color")] string? RoofColor = null,
    [property: JsonPropertyName("material")] string? Material = null,
    [property: JsonPropertyName("floors")] ushort Floors = 2,
    [property: JsonPropertyName("min_height_m")] float MinHeightM = 0f,
    [property: JsonPropertyName("name")] string? Name = null,
    [property: JsonPropertyName("address")] string? Address = null);

public sealed record PropDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("x")] double X,
    [property: JsonPropertyName("y")] double Y,
    [property: JsonPropertyName("z")] double Z,
    [property: JsonPropertyName("heading_rad")] float HeadingRad = 0f,
    [property: JsonPropertyName("subkind")] string? Subkind = null,
    [property: JsonPropertyName("points_xy")] List<double[]>? PointsXy = null,
    [property: JsonPropertyName("z_layer")] sbyte ZLayer = 0);

public sealed record EconomyAdminDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("x")] double X,
    [property: JsonPropertyName("y")] double Y);

public sealed record ElevationGridDto(int Width, int Height, float[] Elevations)
{
    public float Sample(float x, float z, float tileSizeM)
    {
        if (Elevations.Length == 0 || Width <= 0 || Height <= 0) return 0f;
        var u = Math.Clamp(x / tileSizeM, 0f, 1f) * (Width - 1);
        var v = Math.Clamp(z / tileSizeM, 0f, 1f) * (Height - 1);
        var x0 = (int)Math.Floor(u);
        var y0 = (int)Math.Floor(v);
        var x1 = Math.Min(x0 + 1, Width - 1);
        var y1 = Math.Min(y0 + 1, Height - 1);
        var tx = u - x0;
        var ty = v - y0;
        var e00 = Elevations[y0 * Width + x0];
        var e10 = Elevations[y0 * Width + x1];
        var e01 = Elevations[y1 * Width + x0];
        var e11 = Elevations[y1 * Width + x1];
        var e0 = e00 + (e10 - e00) * tx;
        var e1 = e01 + (e11 - e01) * tx;
        return e0 + (e1 - e0) * ty;
    }
}

public sealed record JunctionDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("x")] double X,
    [property: JsonPropertyName("y")] double Y,
    [property: JsonPropertyName("z")] double Z,
    [property: JsonPropertyName("edge_angles_rad")] List<double> EdgeAnglesRad);

public sealed record WaterDto(
    [property: JsonPropertyName("id")] ulong Id,
    [property: JsonPropertyName("is_polygon")] bool IsPolygon,
    [property: JsonPropertyName("width_m")] float WidthM,
    [property: JsonPropertyName("points_xy")] List<double[]> PointsXy);

public sealed record LandcoverGridDto(int Width, int Height, byte[] Values)
{
    public byte Sample(float x, float z, float tileSizeM)
    {
        if (Values.Length == 0 || Width <= 0 || Height <= 0) return 1;
        var px = Math.Clamp((int)Math.Round((x / tileSizeM) * (Width - 1)), 0, Width - 1);
        var pz = Math.Clamp((int)Math.Round((z / tileSizeM) * (Height - 1)), 0, Height - 1);
        return Values[pz * Width + px];
    }
}

public sealed record AerialGridDto(int Width, int Height, byte[] Rgba, bool HasRealAerial);

public sealed record TileVectorsDto(
    string TileId,
    List<RoadDto> Roads,
    List<BuildingDto> Buildings,
    List<PropDto> Props,
    List<EconomyAdminDto>? EconomyAdmin = null,
    ElevationGridDto? Elevation = null,
    List<JunctionDto>? Junctions = null,
    List<WaterDto>? Water = null,
    LandcoverGridDto? Landcover = null,
    List<RailDto>? Rails = null,
    AerialGridDto? Aerial = null);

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
            var junctions = await ReadJsonParquetAsync<JunctionDto>(Path.Combine(tileDir, "junctions.parquet"));
            var water = await ReadJsonParquetAsync<WaterDto>(Path.Combine(tileDir, "water.parquet"));
            var rails = await ReadJsonParquetAsync<RailDto>(Path.Combine(tileDir, "rails.parquet"));
            var elevation = ReadElevationBin(Path.Combine(tileDir, "elevation.f32"));
            var landcover = ReadLandcoverBin(Path.Combine(tileDir, "landcover.u8"));
            var aerial = ReadAerialBin(Path.Combine(tileDir, "environment.rgba"));
            tiles.Add(new TileVectorsDto(tileId, roads, buildings, props, economyAdmin, elevation, junctions, water, landcover, rails, aerial));
        }
        return new IrDataset(manifest, tiles);
    }

    private static AerialGridDto? ReadAerialBin(string path)
    {
        if (!File.Exists(path)) return null;
        const long MaxAerialPayloadBytes = 32L * 1024L * 1024L;
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (fs.Length < 8 || fs.Length > 8L + MaxAerialPayloadBytes) return null;
        Span<byte> hdr = stackalloc byte[8];
        if (fs.Read(hdr) != 8) return null;
        var w = BitConverter.ToInt32(hdr[..4]);
        var h = BitConverter.ToInt32(hdr[4..8]);
        if (w <= 1 || h <= 1 || w > 4096 || h > 4096) return null;
        long expected;
        try
        {
            expected = checked((long)w * h * 4L);
        }
        catch (OverflowException)
        {
            return null;
        }
        if (expected <= 0 || expected > MaxAerialPayloadBytes || fs.Length != 8L + expected)
            return null;
        var rgba = new byte[expected];
        fs.ReadExactly(rgba);
        var totalPixels = w * h;
        var realPixels = 0;
        for (var i = 3; i < rgba.Length; i += 4)
        {
            if (rgba[i] == 255) realPixels++;
        }
        var hasReal = realPixels >= Math.Max(1, totalPixels / 4);
        return new AerialGridDto(w, h, rgba, hasReal);
    }

    private static LandcoverGridDto? ReadLandcoverBin(string path)
    {
        if (!File.Exists(path)) return null;
        var bytes = File.ReadAllBytes(path);
        if (bytes.Length < 8) return null;
        var w = BitConverter.ToInt32(bytes, 0);
        var h = BitConverter.ToInt32(bytes, 4);
        if (w <= 0 || h <= 0 || bytes.Length < 8 + w * h) return null;
        var vals = new byte[w * h];
        Buffer.BlockCopy(bytes, 8, vals, 0, w * h);
        return new LandcoverGridDto(w, h, vals);
    }

    private static ElevationGridDto? ReadElevationBin(string path)
    {
        if (!File.Exists(path)) return null;
        var bytes = File.ReadAllBytes(path);
        if (bytes.Length < 8) return null;
        var w = BitConverter.ToInt32(bytes, 0);
        var h = BitConverter.ToInt32(bytes, 4);
        if (w <= 0 || h <= 0 || bytes.Length < 8 + w * h * 4) return null;
        var elev = new float[w * h];
        Buffer.BlockCopy(bytes, 8, elev, 0, w * h * 4);
        return new ElevationGridDto(w, h, elev);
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

using System.Drawing;
using System.Numerics;
using System.Text;
using TruckLib;
using TruckLib.Models;
using TruckLib.ScsMap;
using ScsModel = TruckLib.ScsMap.Model;
using PmdModel = TruckLib.Models.Model;

namespace WorldForge.ExporterScs;

public sealed record StreetViewSignMetrics(
    int StorefrontFasciaCount = 0,
    int NamedGantryCount = 0,
    int SignAtlasesGenerated = 0);

/// <summary>
/// v0.18.0 "Street-View Signage &amp; Real Destination Gantry" Engine (Zero Paid DLCs, Zero External Fonts):
///   1. Deterministic crisp 5×7 bold bitmap font renderer with drop-shadows &amp; highway shields.
///   2. Illuminated 3D Building Storefront Fascia Signboards (up to 64 real OSM cafés, banks, pharmacies,
///      restaurants, hotels, supermarkets &amp; shops per tile packed into 1–2 1024×1024 DXT5+night atlases,
///      mounted directly onto the road-facing ground floor of real building footprints, Collision = false!).
///   3. Country-Accurate Real-Text Overhead Motorway Destination Gantries (Blue DE/FR/UK/SG/NL/AU vs
///      Green US/CA/CH/IT/JP/SE, real OSM route_ref shields, real destination/city names, lane-matched arrows!).
/// </summary>
internal static class SignAtlasBuilder
{
    private static readonly Color NeutralCol = Color.FromArgb(255, 128, 128, 128);
    private static readonly Color SteelCol = Color.FromArgb(255, 134, 140, 146);

    // Crisp 5x7 uppercase/digit/symbol bitmap font (5 bits wide x 7 rows, MSB = left pixel).
    private static readonly Dictionary<char, byte[]> Font5x7 = new()
    {
        ['A'] = [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        ['B'] = [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        ['C'] = [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        ['D'] = [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        ['E'] = [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        ['F'] = [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        ['G'] = [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        ['H'] = [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        ['I'] = [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        ['J'] = [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        ['K'] = [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        ['L'] = [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        ['M'] = [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        ['N'] = [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        ['O'] = [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        ['P'] = [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        ['Q'] = [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        ['R'] = [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        ['S'] = [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        ['T'] = [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        ['U'] = [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        ['V'] = [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        ['W'] = [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        ['X'] = [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        ['Y'] = [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        ['Z'] = [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        ['0'] = [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        ['1'] = [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        ['2'] = [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        ['3'] = [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        ['4'] = [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        ['5'] = [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        ['6'] = [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        ['7'] = [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        ['8'] = [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        ['9'] = [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ['-'] = [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        ['/'] = [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        ['&'] = [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        ['.'] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ['\''] = [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        ['+'] = [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        [':'] = [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        ['#'] = [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        [' '] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    };

    public static string NormalizeSignText(string? raw, int maxLen)
    {
        if (string.IsNullOrWhiteSpace(raw)) return "";
        var sb = new StringBuilder(Math.Min(raw.Length, maxLen));
        var prevSpace = true;
        foreach (var ch in raw.Trim())
        {
            if (sb.Length >= maxLen) break;
            var mapped = ch switch
            {
                >= 'a' and <= 'z' => char.ToUpperInvariant(ch).ToString(),
                >= 'A' and <= 'Z' or >= '0' and <= '9' => ch.ToString(),
                '-' or '/' or '&' or '.' or '\'' or '+' or ':' or '#' => ch.ToString(),
                'ä' or 'à' or 'á' or 'â' or 'ã' or 'å' or 'Ä' or 'À' or 'Á' or 'Â' or 'Ã' or 'Å' => "A",
                'ö' or 'ò' or 'ó' or 'ô' or 'õ' or 'Ö' or 'Ò' or 'Ó' or 'Ô' or 'Õ' => "O",
                'ü' or 'ù' or 'ú' or 'û' or 'Ü' or 'Ù' or 'Ú' or 'Û' => "U",
                'é' or 'è' or 'ê' or 'ë' or 'É' or 'È' or 'Ê' or 'Ë' => "E",
                'í' or 'ì' or 'î' or 'ï' or 'Í' or 'Ì' or 'Î' or 'Ï' => "I",
                'ç' or 'Ç' => "C",
                'ñ' or 'Ñ' => "N",
                'ß' => "SS",
                ' ' or '_' or ',' => " ",
                _ => "",
            };
            if (mapped.Length == 0) continue;
            if (mapped == " ")
            {
                if (!prevSpace && sb.Length < maxLen)
                {
                    sb.Append(' ');
                    prevSpace = true;
                }
            }
            else if (sb.Length + mapped.Length <= maxLen)
            {
                sb.Append(mapped);
                prevSpace = false;
            }
        }
        return sb.ToString().Trim();
    }

    private static void SetPx(byte[] rgba, int texW, int texH, int x, int y, byte r, byte g, byte b, byte a)
    {
        if ((uint)x >= (uint)texW || (uint)y >= (uint)texH) return;
        var idx = (y * texW + x) * 4;
        rgba[idx] = r;
        rgba[idx + 1] = g;
        rgba[idx + 2] = b;
        rgba[idx + 3] = a;
    }

    private static void FillRect(byte[] rgba, int texW, int texH, int x0, int y0, int w, int h, byte r, byte g, byte b, byte a)
    {
        var x1 = Math.Min(texW, x0 + w);
        var y1 = Math.Min(texH, y0 + h);
        for (var y = Math.Max(0, y0); y < y1; y++)
            for (var x = Math.Max(0, x0); x < x1; x++)
                SetPx(rgba, texW, texH, x, y, r, g, b, a);
    }

    internal static void DrawBitmapText(
        byte[] rgba, int texW, int texH,
        int originX, int originY, int maxWidthPx,
        string text, int scale,
        (byte R, byte G, byte B) fg,
        (byte R, byte G, byte B)? shadow = null,
        bool centered = true,
        byte alpha = 220)
    {
        var clean = NormalizeSignText(text, 24);
        if (clean.Length == 0 || scale <= 0) return;

        var charStep = 6 * scale;
        var totalW = clean.Length * charStep - scale;
        while (totalW > maxWidthPx && scale > 1)
        {
            scale--;
            charStep = 6 * scale;
            totalW = clean.Length * charStep - scale;
        }
        if (totalW > maxWidthPx)
        {
            var maxChars = Math.Max(1, (maxWidthPx + scale) / charStep);
            clean = clean[..Math.Min(clean.Length, maxChars)].TrimEnd();
            totalW = clean.Length * charStep - scale;
        }

        var startX = centered ? originX + Math.Max(0, (maxWidthPx - totalW) / 2) : originX;
        for (var ci = 0; ci < clean.Length; ci++)
        {
            if (!Font5x7.TryGetValue(clean[ci], out var glyph)) continue;
            var gx = startX + ci * charStep;
            for (var row = 0; row < 7; row++)
            {
                var bits = glyph[row];
                for (var col = 0; col < 5; col++)
                {
                    if ((bits & (1 << (4 - col))) == 0) continue;
                    var px = gx + col * scale;
                    var py = originY + row * scale;
                    if (shadow.HasValue)
                    {
                        var sh = shadow.Value;
                        FillRect(rgba, texW, texH, px + Math.Max(1, scale / 2), py + Math.Max(1, scale / 2), scale, scale, sh.R, sh.G, sh.B, alpha);
                    }
                    FillRect(rgba, texW, texH, px, py, scale, scale, fg.R, fg.G, fg.B, alpha);
                }
            }
        }
    }

    private static ((byte R, byte G, byte B) Bg, (byte R, byte G, byte B) Border, (byte R, byte G, byte B) Text, string Tag) GetStorefrontTheme(string category, ulong seed) =>
        category switch
        {
            "cafe" => ((44, 28, 20), (218, 174, 96), (246, 236, 212), "CAFE"),
            "food" => ((124, 30, 38), (232, 186, 84), (250, 244, 228), "DINING"),
            "bank" => ((20, 52, 102), (192, 208, 232), (244, 248, 252), "BANK"),
            "pharmacy" => ((18, 108, 66), (236, 244, 238), (250, 252, 250), "PHARMACY"),
            "supermarket" or "market" => ((26, 76, 152), (238, 194, 48), (252, 248, 230), "MARKET"),
            "civic" => ((24, 58, 108), (206, 218, 236), (246, 248, 252), "SERVICES"),
            "hotel" => ((34, 38, 46), (214, 176, 98), (246, 234, 198), "HOTEL"),
            "museum" => ((66, 44, 72), (216, 196, 146), (246, 242, 234), "MUSEUM"),
            "hospital" => ((24, 92, 134), (234, 242, 248), (250, 252, 255), "CLINIC"),
            _ => ((int)(seed % 5UL)) switch
            {
                0 => ((22, 82, 86), (176, 224, 220), (244, 250, 250), "SHOP"),
                1 => ((46, 52, 92), (214, 196, 138), (246, 246, 248), "RETAIL"),
                2 => ((118, 52, 34), (232, 194, 142), (250, 244, 234), "STORE"),
                3 => ((36, 74, 48), (198, 220, 174), (244, 248, 240), "BOUTIQUE"),
                _ => ((42, 46, 54), (220, 148, 58), (248, 246, 242), "STORE"),
            },
        };

    private static (byte[] DayRgba, byte[] NightRgba) PaintStorefrontAtlas1024(List<(string Label, string Category, ulong Seed)> entries)
    {
        const int W = 1024, H = 1024;
        const int Cols = 4, Rows = 8;
        const int CellW = W / Cols; // 256
        const int CellH = H / Rows; // 128
        var day = new byte[W * H * 4];
        var night = new byte[W * H * 4];

        for (var idx = 0; idx < Cols * Rows; idx++)
        {
            var col = idx % Cols;
            var row = idx / Cols;
            var x0 = col * CellW;
            var y0 = row * CellH;

            var (label, cat, seed) = idx < entries.Count ? entries[idx] : ("OPEN", "shop", (ulong)idx);
            var (bg, border, textCol, badge) = GetStorefrontTheme(cat, seed);

            // Outer metallic frame
            FillRect(day, W, H, x0, y0, CellW, CellH, 36, 40, 46, 90);
            // Inner colored signboard background with subtle top-to-bottom lighting gradient
            for (var ly = 6; ly < CellH - 6; ly++)
            {
                var grad = 1.06f - (ly / (float)CellH) * 0.16f;
                var br = (byte)Math.Clamp((int)(bg.R * grad), 0, 255);
                var bgc = (byte)Math.Clamp((int)(bg.G * grad), 0, 255);
                var bb = (byte)Math.Clamp((int)(bg.B * grad), 0, 255);
                for (var lx = 6; lx < CellW - 6; lx++)
                {
                    SetPx(day, W, H, x0 + lx, y0 + ly, br, bgc, bb, 150);
                    // Subtle warm-tinted illuminated backdrop for dusk/night lightmap!
                    SetPx(night, W, H, x0 + lx, y0 + ly,
                        (byte)Math.Clamp((int)(bg.R * 0.55f), 0, 255),
                        (byte)Math.Clamp((int)(bg.G * 0.55f), 0, 255),
                        (byte)Math.Clamp((int)(bg.B * 0.55f), 0, 255), 255);
                }
            }
            // Crisp accent border frame
            FillRect(day, W, H, x0 + 8, y0 + 8, CellW - 16, 4, border.R, border.G, border.B, 190);
            FillRect(day, W, H, x0 + 8, y0 + CellH - 12, CellW - 16, 4, border.R, border.G, border.B, 190);
            FillRect(day, W, H, x0 + 8, y0 + 8, 4, CellH - 16, border.R, border.G, border.B, 190);
            FillRect(day, W, H, x0 + CellW - 12, y0 + 8, 4, CellH - 16, border.R, border.G, border.B, 190);

            FillRect(night, W, H, x0 + 8, y0 + 8, CellW - 16, 3, (byte)(border.R / 2), (byte)(border.G / 2), (byte)(border.B / 2), 255);
            FillRect(night, W, H, x0 + 8, y0 + CellH - 11, CellW - 16, 3, (byte)(border.R / 2), (byte)(border.G / 2), (byte)(border.B / 2), 255);

            // Pharmacy cross icon on left side for instant real-world street-view recognition
            var textOriginX = x0 + 16;
            var textMaxW = CellW - 32;
            if (cat == "pharmacy")
            {
                FillRect(day, W, H, x0 + 22, y0 + 48, 22, 8, 250, 252, 250, 230);
                FillRect(day, W, H, x0 + 29, y0 + 41, 8, 22, 250, 252, 250, 230);
                FillRect(night, W, H, x0 + 22, y0 + 48, 22, 8, 120, 255, 160, 255);
                FillRect(night, W, H, x0 + 29, y0 + 41, 8, 22, 120, 255, 160, 255);
                textOriginX += 28;
                textMaxW -= 28;
            }

            // Main business/brand name (bold crisp 3x..4x bitmap text)
            var shadowCol = ((byte)(bg.R / 3), (byte)(bg.G / 3), (byte)(bg.B / 3));
            DrawBitmapText(day, W, H, textOriginX, y0 + 36, textMaxW, label, scale: 4, textCol, shadowCol, centered: true, alpha: 235);
            DrawBitmapText(night, W, H, textOriginX, y0 + 36, textMaxW, label, scale: 4, textCol, null, centered: true, alpha: 255);

            // Subtle category subtitle pill near bottom
            DrawBitmapText(day, W, H, x0 + 18, y0 + 92, CellW - 36, badge, scale: 2, border, null, centered: true, alpha: 200);
            DrawBitmapText(night, W, H, x0 + 18, y0 + 92, CellW - 36, badge, scale: 2, border, null, centered: true, alpha: 255);
        }

        return (day, night);
    }

    private sealed record PlacedFasciaSpec(
        Vector2 EdgeMidWorld,
        Vector2 EdgeDir,
        Vector2 OutwardNormal,
        float BoardWidthM,
        float MountY,
        string Label,
        string Category,
        ulong Seed);

    /// <summary>
    /// Places real illuminated 3D OSM storefront fascia boards directly onto the road-facing ground-floor
    /// walls of matching roadside buildings (Collision = false, strictly road-cleared, max 2 atlases/tile).
    /// </summary>
    public static (int FasciaCount, int AtlasCount) BuildTileStorefrontFasciaSigns(
        Map map,
        ProceduralBuildingGenerator.CustomAssetRegistry registry,
        TileVectorsDto tile,
        int tileIndex,
        float offX,
        float offZ,
        LivingCityBuilder.RoadSpatialIndex roadIndex,
        List<PlacedBuildingFootprint> placedBuildings,
        Vector2 spawnPos2D,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants)
    {
        if (placedBuildings.Count == 0) return (0, 0);
        registry.EnsureSharedMaterialsWritten();

        // Build spatial lookup of ground-touching roadside buildings
        var groundBuildings = placedBuildings
            .Where(b => b.MinHeightM < 0.6f && b.HeightM >= 4.2f && b.LocalPoly.Count >= 3 && b.IsRoadside)
            .ToList();
        if (groundBuildings.Count == 0) return (0, 0);

        var candidates = new List<(Vector2 Pos, string Label, string Cat, ulong Seed, PlacedBuildingFootprint? DirectBld)>();
        var seenLabelsPerArea = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        // 1. Real OSM shop_sign POIs (cafes, restaurants, banks, pharmacies, supermarkets, shops)
        foreach (var pr in tile.Props.Where(p => p.Kind == "shop_sign" && !string.IsNullOrWhiteSpace(p.Subkind)))
        {
            var parts = pr.Subkind!.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
            if (parts.Length == 0) continue;
            var lbl = NormalizeSignText(parts[0], 16);
            if (lbl.Length < 2) continue;
            var cat = parts.Length >= 2 ? parts[1].ToLowerInvariant() : "shop";
            var pt = new Vector2((float)pr.X + offX, (float)pr.Z + offZ);
            candidates.Add((pt, lbl, cat, pr.Id, null));
        }

        // 2. Named commercial / hotel / shop / civic roadside buildings themselves!
        foreach (var b in groundBuildings)
        {
            if (string.IsNullOrWhiteSpace(b.BuildingName)) continue;
            var use = (b.UseKind ?? "").ToLowerInvariant();
            if (use is "house" or "detached" or "semidetached_house" or "shed" or "garage" or "garages") continue;
            var lbl = NormalizeSignText(b.BuildingName, 16);
            if (lbl.Length < 2) continue;
            var cat = use switch
            {
                "hotel" => "hotel",
                "hospital" => "hospital",
                "museum" => "museum",
                "supermarket" => "supermarket",
                _ => "shop",
            };
            candidates.Add((b.Center, lbl, cat, (ulong)Math.Abs(b.Center.GetHashCode()), b));
        }

        if (candidates.Count == 0) return (0, 0);

        // Prioritize storefronts closest to spawn & main avenues
        candidates.Sort((a, b) => Vector2.DistanceSquared(a.Pos, spawnPos2D).CompareTo(Vector2.DistanceSquared(b.Pos, spawnPos2D)));

        const int maxSignsPerTile = 64; // <= 2 atlases of 32 cells
        var specs = new List<PlacedFasciaSpec>();
        var usedBuildings = new HashSet<int>();
        var placedPts = new List<Vector2>();

        foreach (var cand in candidates)
        {
            if (specs.Count >= maxSignsPerTile) break;

            // Match POI to the nearest unused roadside ground building within 26m
            int bestIdx = -1;
            if (cand.DirectBld is not null)
            {
                bestIdx = groundBuildings.IndexOf(cand.DirectBld);
                if (bestIdx >= 0 && usedBuildings.Contains(bestIdx)) bestIdx = -1;
            }
            if (bestIdx < 0)
            {
                var bestD2 = 26f * 26f;
                for (var bi = 0; bi < groundBuildings.Count; bi++)
                {
                    if (usedBuildings.Contains(bi)) continue;
                    var d2 = Vector2.DistanceSquared(groundBuildings[bi].Center, cand.Pos);
                    if (d2 < bestD2)
                    {
                        bestD2 = d2;
                        bestIdx = bi;
                    }
                }
            }
            if (bestIdx < 0) continue;

            var bld = groundBuildings[bestIdx];
            var (rDist, _, _, rProj, _) = roadIndex.Query(bld.Center, 65f);
            if (rDist > 52f) continue;

            // Pick the polygon wall edge that faces the road and is wide enough (>= 3.4m)
            var poly = bld.LocalPoly;
            double area2 = 0;
            for (var i = 0; i < poly.Count; i++)
            {
                var a = poly[i];
                var b = poly[(i + 1) % poly.Count];
                area2 += (double)a.X * b.Y - (double)b.X * a.Y;
            }
            var polySign = area2 >= 0 ? 1f : -1f;

            var bestEdgeScore = float.MinValue;
            Vector2 bestMid = default, bestDir = default, bestOut = default;
            float bestLen = 0f;

            for (var i = 0; i < poly.Count; i++)
            {
                var w0 = bld.Center + poly[i];
                var w1 = bld.Center + poly[(i + 1) % poly.Count];
                var edge = w1 - w0;
                var len = edge.Length();
                if (len < 3.4f) continue;
                var dir = edge / len;
                // Outward normal for CCW/CW polygon
                var outN = new Vector2(dir.Y, -dir.X) * polySign;
                var mid = (w0 + w1) * 0.5f;
                var toRoad = rProj - mid;
                if (toRoad.LengthSquared() < 1e-4f) continue;
                var facing = Vector2.Dot(outN, Vector2.Normalize(toRoad));
                if (facing < 0.35f) continue;
                var score = facing * 10f + MathF.Min(len, 14f) * 0.35f - Vector2.Distance(mid, rProj) * 0.15f;
                if (score > bestEdgeScore)
                {
                    bestEdgeScore = score;
                    bestMid = mid;
                    bestDir = dir;
                    bestOut = outN;
                    bestLen = len;
                }
            }
            if (bestLen < 3.4f) continue;

            var mountWorld = bestMid + bestOut * 0.24f;
            if (Vector2.DistanceSquared(mountWorld, spawnPos2D) < 12f * 12f) continue;
            if (placedPts.Any(p => Vector2.DistanceSquared(p, mountWorld) < 6.0f * 6.0f)) continue;
            if (roadIndex.MinEdgeClearance(mountWorld, 35f) < 0.85f) continue;

            // Avoid duplicating identical chain labels right next to each other
            var areaKey = $"{cand.Label}|{(int)MathF.Floor(mountWorld.X / 120f)}|{(int)MathF.Floor(mountWorld.Y / 120f)}";
            if (!seenLabelsPerArea.Add(areaKey)) continue;

            var boardW = Math.Clamp(bestLen * 0.62f, 3.0f, 9.6f);
            var mountY = bld.GroundY + Math.Clamp(bld.HeightM >= 6.5f ? 3.55f : bld.HeightM * 0.56f, 2.75f, 4.25f);

            usedBuildings.Add(bestIdx);
            placedPts.Add(mountWorld);
            specs.Add(new PlacedFasciaSpec(mountWorld, bestDir, bestOut, boardW, mountY, cand.Label, cand.Cat, cand.Seed));
        }

        if (specs.Count == 0) return (0, 0);

        const int cellsPerAtlas = 32;
        const int cols = 4, rows = 8;
        var atlasCount = (specs.Count + cellsPerAtlas - 1) / cellsPerAtlas;
        var placedCount = 0;

        for (var ai = 0; ai < atlasCount; ai++)
        {
            var chunk = specs.Skip(ai * cellsPerAtlas).Take(cellsPerAtlas).ToList();
            if (chunk.Count == 0) continue;

            var (dayRgba, nightRgba) = PaintStorefrontAtlas1024(chunk.Select(s => (s.Label, s.Category, s.Seed)).ToList());
            var baseDay = $"wf_fascia_t{tileIndex}_{ai}";
            var baseNight = $"wf_fascia_t{tileIndex}_{ai}_n";
            ProceduralBuildingGenerator.WriteDxt5DdsAndTobjAndMat(
                registry.PartModelDir, baseDay, dayRgba, 1024, 1024,
                shininess: 22f, spec: 0.24f, urlPrefix: registry.PartModelUrlPrefix, diffuse: 0.90f, clampEdge: true);
            ProceduralBuildingGenerator.WriteNightLightmapDdsAndTobjAndMat(
                registry.PartModelDir, baseNight, nightRgba, 1024, 1024,
                luminanceOutput: 36f, urlPrefix: registry.PartModelUrlPrefix, clampEdge: true);

            // Batch fascia signs into 250m spatial blocks so draw calls stay minimal!
            var byBlock = chunk
                .Select((spec, cellIdx) => (spec, cellIdx))
                .GroupBy(item => ((int)MathF.Floor((item.spec.EdgeMidWorld.X - offX) / 250f),
                                  (int)MathF.Floor((item.spec.EdgeMidWorld.Y - offZ) / 250f)));

            foreach (var grp in byBlock)
            {
                var anchorX = grp.Average(x => x.spec.EdgeMidWorld.X);
                var anchorZ = grp.Average(x => x.spec.EdgeMidWorld.Y);
                var anchorY = grp.Min(x => x.spec.MountY);

                var dayPc = ProceduralBuildingGenerator.CreateTexturedPiece(0);
                var nightPc = ProceduralBuildingGenerator.CreateTexturedPiece(1);
                var trimPc = ProceduralBuildingGenerator.CreateTexturedPiece(2);

                var blockSignCount = 0;
                foreach (var (s, cellIdx) in grp)
                {
                    var cx = cellIdx % cols;
                    var cy = cellIdx / cols;
                    const float padU = 2f / 1024f;
                    const float padV = 2f / 1024f;
                    var u0 = cx / (float)cols + padU;
                    var u1 = (cx + 1) / (float)cols - padU;
                    var v0 = cy / (float)rows + padV;
                    var v1 = (cy + 1) / (float)rows - padV;

                    var hw = s.BoardWidthM * 0.5f;
                    var hh = Math.Clamp(s.BoardWidthM * 0.17f, 0.52f, 0.72f);
                    // Right-handed viewer-right basis when facing OutwardNormal (Cross(Up, OutwardNormal) = (out.Z, 0, -out.X))
                    var right2 = new Vector2(s.OutwardNormal.Y, -s.OutwardNormal.X);
                    var nrm3 = new Vector3(s.OutwardNormal.X, 0f, s.OutwardNormal.Y);

                    var cLocal = new Vector3(s.EdgeMidWorld.X - anchorX, s.MountY - anchorY, s.EdgeMidWorld.Y - anchorZ);
                    var r3 = new Vector3(right2.X * hw, 0f, right2.Y * hw);
                    var u3 = new Vector3(0f, hh, 0f);
                    var backOff = -nrm3 * 0.18f;

                    // Front daytime signboard face
                    var bl = cLocal - r3 - u3;
                    var br = cLocal + r3 - u3;
                    var tr = cLocal + r3 + u3;
                    var tl = cLocal - r3 + u3;
                    ProceduralBuildingGenerator.AddQuadCw(dayPc, bl, br, tr, tl, nrm3,
                        new(u0, v1), new(u1, v1), new(u1, v0), new(u0, v0), NeutralCol);

                    // Subtle backlit night overlay 2cm in front of board face (lights up automatically at dusk/night!)
                    var nOff = nrm3 * 0.02f;
                    ProceduralBuildingGenerator.AddQuadCw(nightPc, bl + nOff, br + nOff, tr + nOff, tl + nOff, nrm3,
                        new(u0, v1), new(u1, v1), new(u1, v0), new(u0, v0), NeutralCol);

                    // Brushed metal housing sides (top, bottom, left, right) so board has crisp 3D depth!
                    var blB = bl + backOff; var brB = br + backOff; var trB = tr + backOff; var tlB = tl + backOff;
                    ProceduralBuildingGenerator.AddQuadCw(trimPc, tl, tr, trB, tlB, Vector3.UnitY, new(0, 0), new(1, 0), new(1, 1), new(0, 1), SteelCol);
                    ProceduralBuildingGenerator.AddQuadCw(trimPc, blB, brB, br, bl, -Vector3.UnitY, new(0, 0), new(1, 0), new(1, 1), new(0, 1), SteelCol);
                    ProceduralBuildingGenerator.AddQuadCw(trimPc, br, brB, trB, tr, Vector3.Normalize(r3), new(0, 0), new(1, 0), new(1, 1), new(0, 1), SteelCol);
                    ProceduralBuildingGenerator.AddQuadCw(trimPc, blB, bl, tl, tlB, -Vector3.Normalize(r3), new(0, 0), new(1, 0), new(1, 1), new(0, 1), SteelCol);

                    blockSignCount++;
                }

                var pmd = BuildMultiPiecePmd([
                    (dayPc, $"{registry.PartModelUrlPrefix}/{baseDay}.mat"),
                    (nightPc, $"{registry.PartModelUrlPrefix}/{baseNight}.mat"),
                    (trimPc, "/model/wf_custom/wf_trim_metal.mat"),
                ]);
                if (pmd is null) continue;
                var token = registry.RegisterModel("wfs", pmd);
                if (string.IsNullOrWhiteSpace(token)) continue;
                var md = ScsModel.Add(map, new Vector3(anchorX, anchorY, anchorZ), new Token(token), "default", "default");
                md.Node.Rotation = Quaternion.Identity;
                md.Collision = false;
                md.ViewDistance = 420;
                outUniqueModels.Add(token);
                outUniqueLookVariants.Add($"{token}|default|default");
                placedCount += blockSignCount;
            }
        }

        return (placedCount, atlasCount);
    }

    internal static bool CountryUsesBlueMotorwayGantries(string? countryCode, bool isAts, double originLat = 0.0, double originLon = 0.0)
    {
        if (isAts) return false;
        // North America, Japan, Switzerland, Italy, Scandinavia, China, Taiwan, Malaysia use green motorway gantries
        if (originLon <= -50.0 && originLat >= 15.0) return false;
        if (originLat >= 24.0 && originLat <= 46.0 && originLon >= 128.0 && originLon <= 146.0) return false; // Japan
        if (originLat >= 1.1 && originLat <= 1.55 && originLon >= 103.5 && originLon <= 104.2) return true; // Singapore (blue expressway signs!)
        if (originLat >= 33.0 && originLat <= 39.0 && originLon >= 124.5 && originLon <= 130.0) return false; // South Korea green expressway
        if (originLat <= -10.0 && originLon >= 112.0 && originLon <= 155.0) return false; // Australia green motorway
        var cc = (countryCode ?? "").Trim().ToUpperInvariant();
        return cc is "DE" or "GERMANY" or "FR" or "FRANCE" or "GB" or "UK" or "UNITED_KINGDOM"
            or "NL" or "NETHERLANDS" or "BE" or "BELGIUM" or "ES" or "SPAIN" or "PL" or "POLAND"
            or "AT" or "AUSTRIA" or "SG" or "SINGAPORE" or "PT" or "PORTUGAL" or "IE" or "IRELAND"
            or "LU" or "LUXEMBOURG" or "HU" or "HUNGARY" or "AE" or "SA" or "ZA";
    }

    private static byte[] PaintNamedGantryAtlas1024(
        List<(string RouteRef, string Destination, int LaneArrows, bool BlueStyle)> panels)
    {
        const int W = 1024, H = 1024;
        const int Cols = 2, Rows = 4;
        const int CellW = W / Cols; // 512
        const int CellH = H / Rows; // 256
        var rgba = new byte[W * H * 4];

        for (var idx = 0; idx < Cols * Rows; idx++)
        {
            var col = idx % Cols;
            var row = idx / Cols;
            var x0 = col * CellW;
            var y0 = row * CellH;

            var (routeRef, dest, arrows, blueStyle) = idx < panels.Count
                ? panels[idx]
                : ("A1", "CITY CENTER", 2, true);

            var bg = blueStyle ? (R: (byte)22, G: (byte)76, B: (byte)152) : (R: (byte)20, G: (byte)102, B: (byte)60);
            var shieldBg = blueStyle ? (R: (byte)220, G: (byte)168, B: (byte)28) : (R: (byte)24, G: (byte)84, B: (byte)176);
            var shieldText = blueStyle ? (R: (byte)24, G: (byte)28, B: (byte)34) : (R: (byte)246, G: (byte)248, B: (byte)250);

            // Dark aluminum outer frame
            FillRect(rgba, W, H, x0, y0, CellW, CellH, 44, 50, 56, 70);
            // Crisp reflective white inner border
            FillRect(rgba, W, H, x0 + 8, y0 + 8, CellW - 16, CellH - 16, 238, 242, 238, 200);
            // Main motorway background panel
            FillRect(rgba, W, H, x0 + 16, y0 + 16, CellW - 32, CellH - 32, bg.R, bg.G, bg.B, 110);

            // Top-left highway route shield (when routeRef exists)
            var cleanRef = NormalizeSignText(routeRef, 8);
            var cleanDest = NormalizeSignText(dest, 18);
            if (cleanDest.Length == 0) cleanDest = cleanRef.Length > 0 ? cleanRef : "EXPRESSWAY";

            if (cleanRef.Length > 0)
            {
                var sw = Math.Clamp(cleanRef.Length * 24 + 28, 86, 176);
                FillRect(rgba, W, H, x0 + 30, y0 + 28, sw, 46, 240, 244, 240, 210);
                FillRect(rgba, W, H, x0 + 34, y0 + 32, sw - 8, 38, shieldBg.R, shieldBg.G, shieldBg.B, 170);
                DrawBitmapText(rgba, W, H, x0 + 38, y0 + 40, sw - 16, cleanRef, scale: 3, shieldText, null, centered: true, alpha: 230);
            }

            // Primary destination text (bold 5x crisp reflective white highway lettering!)
            var destY = cleanRef.Length > 0 ? y0 + 92 : y0 + 62;
            DrawBitmapText(rgba, W, H, x0 + 28, destY, CellW - 56, cleanDest, scale: 5,
                (246, 248, 244), ((byte)(bg.R / 3), (byte)(bg.G / 3), (byte)(bg.B / 3)), centered: true, alpha: 235);

            // Horizontal hairline separator above arrows
            FillRect(rgba, W, H, x0 + 28, y0 + 154, CellW - 56, 3, 216, 226, 220, 180);

            // Lane-matched crisp white downward lane arrows (2 or 3 lanes)
            var nArr = Math.Clamp(arrows, 1, 3);
            for (var ai = 0; ai < nArr; ai++)
            {
                var cx = x0 + (int)MathF.Round(CellW * ((ai + 0.5f) / nArr));
                // Stem
                FillRect(rgba, W, H, cx - 8, y0 + 166, 16, 42, 244, 248, 244, 230);
                // Arrowhead triangle pointing down
                for (var dy = 0; dy < 26; dy++)
                {
                    var halfSpan = Math.Max(0, 26 - dy);
                    FillRect(rgba, W, H, cx - halfSpan, y0 + 208 + dy, halfSpan * 2 + 1, 1, 244, 248, 244, 230);
                }
            }
        }
        return rgba;
    }

    /// <summary>
    /// Replaces generic blank gantry panels with real OSM route-shield &amp; destination overhead
    /// motorway gantry portals using country-accurate colors (Blue DE/FR/UK/SG vs Green US/CH/IT/JP).
    /// </summary>
    public static (int GantryCount, int AtlasCount) BuildNamedOverheadHighwayGantries(
        Map map,
        ProceduralBuildingGenerator.CustomAssetRegistry registry,
        LivingCityBuilder.RoadSpatialIndex roadIndex,
        Dictionary<ulong, (string RouteRef, string Destination, string Name, int Lanes)> roadMetaByUid,
        string? defaultCountryCode,
        string fallbackCityName,
        bool isAts,
        Vector2 spawnPos2D,
        HashSet<string> outUniqueModels,
        HashSet<string> outUniqueLookVariants,
        double originLat = 0.0,
        double originLon = 0.0)
    {
        registry.EnsureSharedMaterialsWritten();
        var blueStyle = CountryUsesBlueMotorwayGantries(defaultCountryCode, isAts, originLat, originLon);
        var prefabPts = map.MapItems.Values.OfType<Prefab>()
            .SelectMany(pf => pf.Nodes.Select(n => new Vector2(n.Position.X, n.Position.Z)))
            .ToList();

        var placements = new List<(Road Rd, Vector3 Pos3, Vector2 Dir2, float HalfW, float LegOff, string RouteRef, string Dest, int LaneArrows)>();
        var placedPts = new List<Vector2>();

        foreach (var rd in map.MapItems.Values.OfType<Road>().ToList())
        {
            if (placements.Count >= 16) break;
            var rt = rd.RoadType.ToString();
            if (rt is not ("ger14" or "ger11" or "ger29" or "un33_2m" or "un22_2m" or "us_hw_3" or "us_hw_2")) continue;
            var len = Vector2.Distance(
                new Vector2(rd.Node.Position.X, rd.Node.Position.Z),
                new Vector2(rd.ForwardNode.Position.X, rd.ForwardNode.Position.Z));
            if (len < 36f) continue;

            var (pos3, dir2, _) = ScsMapBuilder.EvaluateRoadSpline(rd, 0.5f);
            if (dir2.LengthSquared() < 1e-4f) continue;
            var mid2 = new Vector2(pos3.X, pos3.Z);
            if (Vector2.DistanceSquared(mid2, spawnPos2D) < 42f * 42f) continue;
            if (placedPts.Any(p => Vector2.DistanceSquared(p, mid2) < 260f * 260f)) continue;
            if (prefabPts.Any(p => Vector2.DistanceSquared(p, mid2) < 28f * 28f)) continue;

            var d = Vector2.Normalize(dir2);
            var perp = new Vector2(-d.Y, d.X);
            var rhw = ScsMapBuilder.GetRoadHalfWidthM(rt);
            var legOff = rhw + 2.0f;
            var legL2 = mid2 - perp * legOff;
            var legR2 = mid2 + perp * legOff;
            if (roadIndex.MinEdgeClearance(legL2, 35f) < 0.85f || roadIndex.MinEdgeClearance(legR2, 35f) < 0.85f)
                continue;

            var routeRef = "";
            var dest = "";
            // Derive gantry lane arrows from the final serialized road template; only fall back to OSM metadata if unresolved (P2-04).
            var serializedLanes = ScsMapBuilder.GetRoadLaneCount(rt);
            var laneArrows = serializedLanes >= 3 ? 3 : (serializedLanes == 2 ? 2 : 0);
            if (roadMetaByUid.TryGetValue(rd.Uid, out var meta))
            {
                routeRef = meta.RouteRef ?? "";
                dest = !string.IsNullOrWhiteSpace(meta.Destination) ? meta.Destination
                    : (!string.IsNullOrWhiteSpace(meta.Name) ? meta.Name : "");
                if (laneArrows == 0)
                    laneArrows = meta.Lanes >= 3 ? 3 : 2;
            }
            if (laneArrows == 0) laneArrows = 2;
            if (string.IsNullOrWhiteSpace(dest)) dest = fallbackCityName;

            placedPts.Add(mid2);
            placements.Add((rd, pos3, d, rhw, legOff, routeRef, dest, laneArrows));
        }

        if (placements.Count == 0) return (0, 0);

        const int cellsPerAtlas = 8;
        const int cols = 2, rows = 4;
        var atlasCount = (placements.Count + cellsPerAtlas - 1) / cellsPerAtlas;
        var gantryCount = 0;

        for (var ai = 0; ai < atlasCount; ai++)
        {
            var chunk = placements.Skip(ai * cellsPerAtlas).Take(cellsPerAtlas).ToList();
            if (chunk.Count == 0) continue;

            var atlasRgba = PaintNamedGantryAtlas1024(chunk.Select(c => (c.RouteRef, c.Dest, c.LaneArrows, blueStyle)).ToList());
            var baseName = $"wf_gantry_atlas_{ai}";
            ProceduralBuildingGenerator.WriteDxt5DdsAndTobjAndMat(
                registry.PartModelDir, baseName, atlasRgba, 1024, 1024,
                shininess: 24f, spec: 0.24f, urlPrefix: registry.PartModelUrlPrefix, diffuse: 0.88f, clampEdge: true);

            for (var ci = 0; ci < chunk.Count; ci++)
            {
                var item = chunk[ci];
                var cx = ci % cols;
                var cy = ci / cols;
                const float padU = 3f / 1024f;
                const float padV = 3f / 1024f;
                var u0 = cx / (float)cols + padU;
                var u1 = (cx + 1) / (float)cols - padU;
                var v0 = cy / (float)rows + padV;
                var v1 = (cy + 1) / (float)rows - padV;

                var trimPc = ProceduralBuildingGenerator.CreateTexturedPiece(0);
                var signPc = ProceduralBuildingGenerator.CreateTexturedPiece(1);

                const float clearH = 7.4f;
                const float trussH = 1.45f;
                const float signH = 2.35f;
                var halfSpan = item.LegOff;

                AddBox(trimPc, new Vector3(-halfSpan, -1.5f, 0f), 0.34f, clearH + trussH + 1.5f, 0.34f, SteelCol);
                AddBox(trimPc, new Vector3(halfSpan, -1.5f, 0f), 0.34f, clearH + trussH + 1.5f, 0.34f, SteelCol);
                AddBox(trimPc, new Vector3(0f, clearH, 0f), halfSpan + 0.45f, 0.34f, 0.32f, SteelCol);
                AddBox(trimPc, new Vector3(0f, clearH + trussH, 0f), halfSpan + 0.45f, 0.34f, 0.32f, SteelCol);

                var panelHalfW = Math.Clamp(item.HalfW * 0.78f, 4.0f, 7.2f);
                var sY0 = clearH - 0.15f;
                var sY1 = sY0 + signH;

                // Directional front gantry panel faces oncoming forward traffic (-Z in local road frame,
                // viewed looking toward +Z: +X is viewer-left, -X is viewer-right); rear face (+Z) gets a
                // clean aluminum backing plate so opposing traffic never receives wrong-direction destinations (P1-08)!
                ProceduralBuildingGenerator.AddQuadCw(signPc,
                    new(panelHalfW, sY0, -0.36f), new(-panelHalfW, sY0, -0.36f),
                    new(-panelHalfW, sY1, -0.36f), new(panelHalfW, sY1, -0.36f),
                    -Vector3.UnitZ, new(u0, v1), new(u1, v1), new(u1, v0), new(u0, v0), NeutralCol);
                ProceduralBuildingGenerator.AddQuadCw(trimPc,
                    new(-panelHalfW, sY0, 0.36f), new(panelHalfW, sY0, 0.36f),
                    new(panelHalfW, sY1, 0.36f), new(-panelHalfW, sY1, 0.36f),
                    Vector3.UnitZ, new(0, 0), new(1, 0), new(1, 1), new(0, 1), SteelCol);

                var pmd = BuildMultiPiecePmd([
                    (trimPc, "/model/wf_custom/wf_trim_metal.mat"),
                    (signPc, $"{registry.PartModelUrlPrefix}/{baseName}.mat"),
                ]);
                if (pmd is null) continue;
                var token = registry.RegisterModel("wfb", pmd);
                if (string.IsNullOrWhiteSpace(token)) continue;
                var yaw = MathF.Atan2(item.Dir2.X, item.Dir2.Y);
                var md = ScsModel.Add(map, item.Pos3, new Token(token), "default", "default");
                md.Node.Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
                md.Collision = false;
                md.ViewDistance = 950;
                outUniqueModels.Add(token);
                outUniqueLookVariants.Add($"{token}|default|default");
                gantryCount++;
            }
        }

        return (gantryCount, atlasCount);
    }

    private static void AddBox(Piece pc, Vector3 baseCenter, float hx, float height, float hz, Color col)
    {
        var y0 = baseCenter.Y;
        var y1 = y0 + height;
        var x0 = baseCenter.X - hx; var x1 = baseCenter.X + hx;
        var z0 = baseCenter.Z - hz; var z1 = baseCenter.Z + hz;
        var uv0 = new Vector2(0, 0); var uv1 = new Vector2(1, 0); var uv2 = new Vector2(1, 1); var uv3 = new Vector2(0, 1);
        ProceduralBuildingGenerator.AddQuadCw(pc, new(x0, y0, z0), new(x1, y0, z0), new(x1, y1, z0), new(x0, y1, z0), -Vector3.UnitZ, uv0, uv1, uv2, uv3, col);
        ProceduralBuildingGenerator.AddQuadCw(pc, new(x1, y0, z1), new(x0, y0, z1), new(x0, y1, z1), new(x1, y1, z1), Vector3.UnitZ, uv0, uv1, uv2, uv3, col);
        ProceduralBuildingGenerator.AddQuadCw(pc, new(x1, y0, z0), new(x1, y0, z1), new(x1, y1, z1), new(x1, y1, z0), Vector3.UnitX, uv0, uv1, uv2, uv3, col);
        ProceduralBuildingGenerator.AddQuadCw(pc, new(x0, y0, z1), new(x0, y0, z0), new(x0, y1, z0), new(x0, y1, z1), -Vector3.UnitX, uv0, uv1, uv2, uv3, col);
        ProceduralBuildingGenerator.AddQuadCw(pc, new(x0, y1, z0), new(x1, y1, z0), new(x1, y1, z1), new(x0, y1, z1), Vector3.UnitY, uv0, uv1, uv2, uv3, col);
    }

    private static PmdModel? BuildMultiPiecePmd(List<(Piece Piece, string MatPath)> items)
    {
        var nonEmpty = items.Where(i => i.Piece.Triangles.Count > 0 && i.Piece.Vertices.Count > 0).ToList();
        if (nonEmpty.Count == 0) return null;

        var part = new Part("default");
        var look = new Look("default");
        var bbMin = new Vector3(float.MaxValue);
        var bbMax = new Vector3(float.MinValue);

        for (var i = 0; i < nonEmpty.Count; i++)
        {
            var pc = nonEmpty[i].Piece;
            pc.Material = (uint)i;
            ProceduralBuildingGenerator.FinalizePieceBounds(pc);
            part.Pieces.Add(pc);
            look.Materials.Add(nonEmpty[i].MatPath);
            bbMin = Vector3.Min(bbMin, pc.BoundingBox.Start);
            bbMax = Vector3.Max(bbMax, pc.BoundingBox.End);
        }

        var model = new PmdModel();
        model.Parts.Clear();
        model.Looks.Clear();
        model.Variants.Clear();
        model.Parts.Add(part);
        model.Looks.Add(look);

        var variant = new Variant("default");
        variant.Attributes.Add(new PartAttribute { Tag = "visible", Type = 0, Value = 1 });
        model.Variants.Add(variant);

        model.BoundingBox = new AxisAlignedBox { Start = bbMin, End = bbMax };
        model.BoundingBoxCenter = (bbMin + bbMax) * 0.5f;
        model.BoundingBoxDiagonalSize = Vector3.Distance(bbMin, bbMax);
        return model;
    }
}

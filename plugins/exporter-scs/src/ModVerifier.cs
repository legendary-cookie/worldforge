using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json;

namespace WorldForge.ExporterScs;

public sealed record VerifyResult(bool Valid, string Message, List<string> Entries);

public static class ModVerifier
{
    public static VerifyResult Verify(string outDir, string modName, string gameTarget = "ets2")
    {
        var target = GameProbe.NormalizeGameTarget(gameTarget);
        var scsPath = Path.Combine(outDir, $"{modName}_{target}.scs");
        if (!File.Exists(scsPath))
        {
            return new VerifyResult(false, $"Missing {target.ToUpperInvariant()} archive: {scsPath}", []);
        }

        // Verify metadata sidecar game target & SHA-256 if present
        var metaPath = Path.Combine(outDir, $"{modName}_{target}.scs.meta.json");
        if (File.Exists(metaPath))
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(metaPath));
            var metaGame = doc.RootElement.TryGetProperty("game_target", out var gProp) ? gProp.GetString() : null;
            var metaSha = doc.RootElement.TryGetProperty("sha256", out var sProp) ? sProp.GetString() : null;
            if (!string.Equals(metaGame, target, StringComparison.OrdinalIgnoreCase))
            {
                return new VerifyResult(false, $"Archive metadata targets '{metaGame}', expected '{target}'", []);
            }
            if (!string.IsNullOrWhiteSpace(metaSha))
            {
                using var fs = File.OpenRead(scsPath);
                var actualSha = Convert.ToHexString(SHA256.HashData(fs)).ToLowerInvariant();
                if (!string.Equals(actualSha, metaSha, StringComparison.OrdinalIgnoreCase))
                {
                    return new VerifyResult(false, "Archive SHA-256 checksum mismatch against metadata receipt", []);
                }
            }
        }

        List<string> entries;
        using (var archive = ZipFile.OpenRead(scsPath))
        {
            entries = archive.Entries.Select(e => e.FullName.Replace('\\', '/')).ToList();
            var hasManifest = entries.Contains("manifest.sii");
            var hasAttr = entries.Contains("ATTRIBUTION.txt");
            var hasMapData = entries.Contains("def/map_data.sii");
            var hasCity = entries.Any(e => e.StartsWith("def/city/", StringComparison.OrdinalIgnoreCase) && e.EndsWith(".sui", StringComparison.OrdinalIgnoreCase));
            var hasMbd = entries.Contains($"map/{modName}.mbd");
            var hasBase = entries.Any(e => e.StartsWith($"map/{modName}/", StringComparison.OrdinalIgnoreCase) && e.EndsWith(".base", StringComparison.OrdinalIgnoreCase));

            if (!hasManifest || !hasAttr || !hasMapData || !hasCity || !hasMbd || !hasBase)
            {
                return new VerifyResult(false, "Archive missing required manifest.sii, ATTRIBUTION.txt, def/map_data.sii, def/city/*.sui, .mbd, or .base sector", entries);
            }

            // Round-trip verify directly from the packaged .scs archive itself (not just staging)
            var tmpExtract = Path.Combine(Path.GetTempPath(), $"wf_verify_{Guid.NewGuid():N}");
            try
            {
                archive.ExtractToDirectory(tmpExtract);
                var archivedMbd = Path.Combine(tmpExtract, "map", $"{modName}.mbd");
                var reopened = TruckLib.ScsMap.Map.Open(archivedMbd);
                if (reopened.Sectors.Count == 0)
                {
                    return new VerifyResult(false, "Round-trip Map.Open on packaged .scs succeeded but found 0 sectors", entries);
                }
            }
            finally
            {
                if (Directory.Exists(tmpExtract))
                {
                    Directory.Delete(tmpExtract, recursive: true);
                }
            }
        }

        return new VerifyResult(true, $"Verified {modName}_{target}.scs ({entries.Count} entries)", entries);
    }
}

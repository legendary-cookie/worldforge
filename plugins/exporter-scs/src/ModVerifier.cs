using System.IO.Compression;

namespace WorldForge.ExporterScs;

public sealed record VerifyResult(bool Valid, string Message, List<string> Entries);

public static class ModVerifier
{
    public static VerifyResult Verify(string outDir, string modName)
    {
        var scsPath = Path.Combine(outDir, $"{modName}.scs");
        if (!File.Exists(scsPath))
        {
            return new VerifyResult(false, $"Missing archive: {scsPath}", []);
        }

        using var archive = ZipFile.OpenRead(scsPath);
        var entries = archive.Entries.Select(e => e.FullName.Replace('\\', '/')).ToList();
        var hasManifest = entries.Contains("manifest.sii");
        var hasAttr = entries.Contains("ATTRIBUTION.txt");
        var hasMbd = entries.Contains($"map/{modName}.mbd");
        var hasBase = entries.Any(e => e.StartsWith($"map/{modName}/", StringComparison.OrdinalIgnoreCase) && e.EndsWith(".base", StringComparison.OrdinalIgnoreCase));

        if (!hasManifest || !hasAttr || !hasMbd || !hasBase)
        {
            return new VerifyResult(false, "Archive missing required manifest.sii, ATTRIBUTION.txt, .mbd, or .base sector", entries);
        }

        var stagingMbd = Path.Combine(outDir, $"{modName}_staging", "map", $"{modName}.mbd");
        if (File.Exists(stagingMbd))
        {
            var reopened = TruckLib.ScsMap.Map.Open(stagingMbd);
            if (reopened.Sectors.Count == 0)
            {
                return new VerifyResult(false, "Round-trip Map.Open succeeded but found 0 sectors", entries);
            }
        }

        return new VerifyResult(true, $"Verified {modName}.scs ({entries.Count} entries)", entries);
    }
}

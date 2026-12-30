using System.Text.Json.Nodes;

namespace Velopack.TestCommon;

/// <summary> Edits a local release feed (<c>releases.{channel}.json</c>) for tests. </summary>
public static class ReleaseFeedHelper
{
    /// <summary>
    /// Reverses the SHA1/SHA256 of every Full asset in <c>releases.{channel}.json</c>: the whole package then fails its
    /// checksum, so a successful download proves that only ranges of it were used, which have checksums of their own. The
    /// checksums stay different, because they tell the updates apart.
    /// Throws when the feed has no Full asset, or when <paramref name="requireChunkIndex"/> and a Full asset carries no
    /// chunk index pointer (ranges could not be used, and the test would only fail later and less clearly).
    /// </summary>
    public static void CorruptFullAssetChecksums(string releaseDir, string channel = "win", bool requireChunkIndex = false)
    {
        var path = Path.Combine(releaseDir, $"releases.{channel}.json");
        var root = JsonNode.Parse(File.ReadAllText(path))!;
        int corrupted = 0;
        foreach (var asset in root["Assets"]!.AsArray()) {
            if (asset!["Type"]!.ToString() != "Full") continue;
            if (requireChunkIndex && string.IsNullOrEmpty(asset["ChunkIndexSHA256"]?.ToString())) {
                throw new InvalidOperationException($"The Full asset {asset["FileName"]} in {path} carries no chunk index pointer.");
            }
            foreach (var name in new[] { "SHA1", "SHA256" }) {
                asset[name] = new string([.. asset[name]!.ToString().Reverse()]);
            }
            corrupted++;
        }
        if (corrupted == 0) throw new InvalidOperationException("No Full assets found in " + path);
        File.WriteAllText(path, root.ToJsonString());
    }
}

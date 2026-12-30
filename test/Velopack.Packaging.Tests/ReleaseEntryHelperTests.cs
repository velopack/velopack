using System.IO.Compression;
using Microsoft.Extensions.Logging.Abstractions;
using Velopack.Util;

namespace Velopack.Packaging.Tests;

public class ReleaseEntryHelperTests
{
    private static VelopackAsset Asset(string version, VelopackAssetType type, string fileName) => new() {
        PackageId = "MyApp",
        Version = SemanticVersion.Parse(version),
        Type = type,
        FileName = fileName,
        SHA1 = "sha1",
        SHA256 = "sha256",
        Size = 1,
    };

    [Fact]
    public void MergeAssetsKeepsLegacyDeltaEntriesFromRemoteFeed()
    {
        // feeds in the wild contain legacy delta assets; vpk no longer creates them but must not drop them
        var remote = new[] {
            Asset("1.0.0", VelopackAssetType.Full, "MyApp-1.0.0-full.nupkg"),
            Asset("2.0.0", VelopackAssetType.Full, "MyApp-2.0.0-full.nupkg"),
            Asset("2.0.0", VelopackAssetType.Delta, "MyApp-2.0.0-delta.nupkg"),
        };
        var local = new[] {
            Asset("3.0.0", VelopackAssetType.Full, "MyApp-3.0.0-full.nupkg"),
        };

        var merged = ReleaseEntryHelper.MergeAssets(local, remote).ToArray();

        Assert.Equal(4, merged.Length);
        var delta = Assert.Single(merged, a => a.Type == VelopackAssetType.Delta);
        Assert.Equal("MyApp-2.0.0-delta.nupkg", delta.FileName);
        Assert.Contains(merged, a => a.FileName == "MyApp-3.0.0-full.nupkg");
    }

    [Fact]
    public async Task PackageWhoseChannelIsNotANameIsSkipped()
    {
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var releaseDir = Directory.CreateDirectory(Path.Combine(dir, "releases")).FullName;
        foreach (var (name, channel) in new[] { ("good", "stable"), ("bad", "/../../outside") }) {
            using var zip = ZipFile.Open(Path.Combine(releaseDir, $"{name}.nupkg"), ZipArchiveMode.Create);
            using var writer = new StreamWriter(zip.CreateEntry("MyApp.nuspec").Open());
            writer.Write($"<package><metadata><id>MyApp</id><version>1.0.0</version><channel>{channel}</channel></metadata></package>");
        }

        await ReleaseEntryHelper.UpdateReleaseFilesAsync(releaseDir, NullLogger.Instance);

        Assert.Equal([releaseDir], Directory.GetFileSystemEntries(dir));
        Assert.Equal(
            ["RELEASES-stable", "bad.nupkg", "good.nupkg", "releases.stable.json"],
            Directory.GetFiles(releaseDir).Select(Path.GetFileName).Order(StringComparer.Ordinal));
    }

    [Fact]
    public async Task FeedOfAReleaseDirKeepsLegacyDeltaPackages()
    {
        // a release directory can still hold the delta packages of vpk 1.x, which apps with Velopack 1.x download
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var package = PathHelper.GetFixture("chunk-index", "ChunkTestApp-1.0.0-win-full.nupkg");
        File.Copy(package, Path.Combine(dir, "ChunkTestApp-1.0.0-full.nupkg"));
        File.Copy(package, Path.Combine(dir, "ChunkTestApp-1.0.0-delta.nupkg"));

        await ReleaseEntryHelper.UpdateReleaseFilesAsync(dir, NullLogger.Instance);

        var feed = VelopackAssetFeed.FromJson(File.ReadAllText(Path.Combine(dir, "releases.win.json")));
        Assert.Equal(
            [("ChunkTestApp-1.0.0-full.nupkg", VelopackAssetType.Full), ("ChunkTestApp-1.0.0-delta.nupkg", VelopackAssetType.Delta)],
            feed.Assets.Select(asset => (asset.FileName, asset.Type)));

        // Squirrel and Clowd apps read this file, and cannot apply such a package
        var releases = File.ReadAllText(Path.Combine(dir, "RELEASES"));
        Assert.Contains("ChunkTestApp-1.0.0-full.nupkg", releases);
        Assert.DoesNotContain("delta", releases);
    }

    [Fact]
    public void LegacyMigrationFeedIgnoresLegacyDeltaEntries()
    {
        var feed = new VelopackAssetFeed {
            Assets = [
                Asset("1.0.0", VelopackAssetType.Full, "MyApp-1.0.0-full.nupkg"),
                Asset("2.0.0", VelopackAssetType.Delta, "MyApp-2.0.0-delta.nupkg"),
            ],
        };

        var releases = ReleaseEntryHelper.GetLegacyMigrationReleaseFeedString(feed);

        Assert.Contains("MyApp-1.0.0-full.nupkg", releases);
        Assert.DoesNotContain("delta", releases);
    }
}

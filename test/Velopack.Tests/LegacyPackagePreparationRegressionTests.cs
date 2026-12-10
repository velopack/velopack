using System.IO.Compression;
using System.Security.Cryptography;
using Velopack.Locators;
using Velopack.Sources;
using Velopack.Util;

namespace Velopack.Tests;

public class LegacyPackagePreparationRegressionTests
{
    [Fact]
    public async Task ManifestlessFullPackageStillDownloadsAndRemainsPendingWithoutChangingCurrentApp()
    {
        const string fixtureName = "AvaloniaCrossPlat-1.0.15-win-full.nupkg";
        var fixture = PathHelper.GetFixture(fixtureName);
        using (var zip = ZipFile.OpenRead(fixture)) {
            Assert.Null(zip.GetEntry("velopack.payload.v1.json"));
        }

        using var temp = TempUtil.GetTempDirectory(out var root);
        var feed = Path.Combine(root, "feed");
        var packages = Path.Combine(root, "packages");
        var current = Path.Combine(root, "current");
        Directory.CreateDirectory(feed);
        Directory.CreateDirectory(packages);
        Directory.CreateDirectory(current);
        var currentFile = Path.Combine(current, "running-app-data.txt");
        File.WriteAllText(currentFile, "current app must remain unchanged");
        File.Copy(fixture, Path.Combine(feed, fixtureName));

        var asset = await VelopackAsset.FromNupkgGenerateChecksumAsync(Path.Combine(feed, fixtureName));
        var locator = new TestVelopackLocator(
            asset.PackageId, "1.0.0", packages, appDir: current, rootDir: root,
            updateExe: Path.Combine(root, "Update.exe"));
        var manager = new UpdateManager(new SimpleFileSource(new DirectoryInfo(feed)), locator: locator);

        await manager.DownloadUpdatesAsync(new UpdateInfo(asset, isDowngrade: false));

        var downloaded = Path.Combine(packages, fixtureName);
        Assert.True(File.Exists(downloaded));
        using var expected = File.OpenRead(fixture);
        using var actual = File.OpenRead(downloaded);
        Assert.Equal(SHA256.HashData(expected), SHA256.HashData(actual));
        Assert.Equal("current app must remain unchanged", File.ReadAllText(currentFile));
        var pending = Assert.IsType<VelopackAsset>(manager.UpdatePendingRestart);
        Assert.Equal(asset.Version, pending.Version);
        Assert.Equal(asset.PackageId, pending.PackageId);
        Assert.Null(locator.ExitCode);
    }
}

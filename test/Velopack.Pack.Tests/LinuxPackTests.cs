using System.Runtime.Versioning;
using System.Security.Cryptography;
using Velopack.Core;
using Velopack.Packaging.Chunking;
using Velopack.Util;

using Velopack.TestCommon;

namespace Velopack.Pack.Tests;

[SupportedOSPlatform("linux")]
public class LinuxPackTests
{
    private readonly ITestOutputHelper _output;

    public LinuxPackTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public void PackageContainsChunkIndexOfAppImage()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsLinux, "Linux only");
        using var logger = _output.BuildLoggerFor<LinuxPackTests>();
        using var _1 = TempUtil.GetTempDirectory(out var releaseDir);
        TestApp.PackRustTestApp("LinuxIndexTest", "1.0.0", "test", releaseDir, logger);

        var feed = VelopackAssetFeed.FromJson(File.ReadAllText(Path.Combine(releaseDir, "releases.linux.json")));
        var asset = Assert.Single(feed.Assets);
        var nupkg = File.ReadAllBytes(Path.Combine(releaseDir, asset.FileName));
        var index = ChunkIndex.Parse(nupkg.AsSpan((int) asset.ChunkIndexOffset!.Value, (int) asset.ChunkIndexLength!.Value).ToArray());
        var record = Assert.Single(index.Content.Files);
        Assert.Equal("LinuxIndexTest.AppImage", record.Path);
        Assert.Equal(SHA256.HashData(File.ReadAllBytes(Path.Combine(releaseDir, "LinuxIndexTest.AppImage"))), record.Sha256);
    }

    /// <summary> An app with an old library gets the whole package, and from then on only what differs. </summary>
    [Theory]
    [InlineData("LegacyTestApp-Velopack0359-linux.AppImage")]
    [InlineData("LegacyTestApp-Velopack1298-linux.AppImage")]
    public void LegacyLinuxAppCanMigrate(string fixture)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsLinux, "Linux only");
        using var logger = _output.BuildLoggerFor<LinuxPackTests>();
        using var app = new InstalledTestApp("LegacyTestApp", InstalledTestApp.CSharp, ["2.0.0", "3.0.0"], logger);
        File.Copy(PathHelper.GetFixture(fixture), app.Root);
        Chmod.ChmodFileAsExecutable(app.Root);
        Assert.EndsWith("1.0.0", app.Run("version"));

        app.Publish(["2.0.0"], realChecksums: true);
        app.Run("download", app.FeedDir);
        app.Run(["apply", app.FeedDir], exitCode: null);
        // its own updater replaces the file in one step
        TestHelper.WaitUntil(() => app.AssertInstalled("2.0.0"), pollDelayMs: 1000);
        app.AssertNothingLeft();

        app.Publish(["3.0.0"]);
        app.Update("3.0.0");
        app.AssertNothingLeft();
    }
}

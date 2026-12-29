using System.Runtime.Versioning;
using Velopack.Core;
using Velopack.Packaging;
using Velopack.Packaging.Chunking;
using Velopack.Util;

using Velopack.TestCommon;

namespace Velopack.Pack.Tests;

[SupportedOSPlatform("osx")]
public class OsxPackTests
{
    private readonly ITestOutputHelper _output;

    public OsxPackTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public void PackBuildUsesAppTitleAsBundleName()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsOSX, "macOS only");

        using var logger = _output.BuildLoggerFor<OsxPackTests>();

        using var _1 = TempUtil.GetTempDirectory(out var tmpOutput);
        using var _2 = TempUtil.GetTempDirectory(out var tmpReleaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var unzipDir);

        const string id = "MyAppId";
        const string title = "MyAppTitle";
        const string channel = "asd123";

        TestApp.PackTestApp(id, "0.0.1", string.Empty, tmpReleaseDir, logger, channel: channel, packTitle: title);

        var portablePath = Path.Combine(tmpReleaseDir, $"{id}-{channel}-Portable.zip");
        ExtractDittoZip(portablePath, unzipDir);

        var bundlePath = Path.Combine(unzipDir, $"{title}.app");
        Assert.True(Directory.Exists(bundlePath));
    }

    [Fact]
    public void PackageContainsChunkIndexOfBundle()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsOSX, "macOS only");
        using var logger = _output.BuildLoggerFor<OsxPackTests>();
        using var _1 = TempUtil.GetTempDirectory(out var releaseDir);
        TestApp.PackRustTestApp("OsxIndexTest", "1.0.0", "test", releaseDir, logger);

        var feed = VelopackAssetFeed.FromJson(File.ReadAllText(Path.Combine(releaseDir, "releases.osx.json")));
        var asset = Assert.Single(feed.Assets);
        var nupkg = File.ReadAllBytes(Path.Combine(releaseDir, asset.FileName));
        var index = ChunkIndex.Parse(nupkg.AsSpan((int) asset.ChunkIndexOffset!.Value, (int) asset.ChunkIndexLength!.Value).ToArray());
        Assert.Equal("../Resources/sq.version", index.Content.FindFile("Contents/MacOS/sq.version")!.SymlinkTarget);
        Assert.True(index.Content.FindFile("Contents/Resources/sq.version")!.Length > 0);
        Assert.True(index.Content.FindFile("Contents/MacOS/testapp")!.ChunkCount > 1);
        Assert.NotNull(index.Content.FindFile("Contents/MacOS/UpdateMac"));
    }

    /// <summary> An app with an old library gets the whole package, and from then on only what differs. </summary>
    [Theory]
    [InlineData("LegacyTestApp-Velopack0359-osx-Portable.zip")]
    [InlineData("LegacyTestApp-Velopack1298-osx-Portable.zip")]
    public void LegacyOsxAppCanMigrate(string fixture)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsOSX, "macOS only");
        using var logger = _output.BuildLoggerFor<OsxPackTests>();
        using var app = new InstalledTestApp("LegacyTestApp", InstalledTestApp.CSharp, ["2.0.0", "3.0.0"], logger);
        ExtractDittoZip(PathHelper.GetFixture(fixture), app.InstallDir);
        Assert.EndsWith("1.0.0", app.Run("version"));

        app.Publish(["2.0.0"], realChecksums: true);
        app.Run("download", app.FeedDir);
        app.Run(["apply", app.FeedDir], exitCode: null);
        // its own updater replaces the bundle, and does not say when it is done
        TestHelper.WaitUntil(() => app.AssertInstalled("2.0.0"), pollDelayMs: 1000);
        app.AssertNothingLeft();

        app.Publish(["3.0.0"]);
        app.Update("3.0.0");
        app.AssertNothingLeft();
    }

    private static void ExtractDittoZip(string zipPath, string destDir)
    {
        Exe.InvokeAndThrowIfNonZero("ditto", ["-xk", zipPath, destDir], null);
    }
}

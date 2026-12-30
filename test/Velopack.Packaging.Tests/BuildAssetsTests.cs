#nullable enable
using Microsoft.Extensions.Logging.Abstractions;
using Velopack.Core;
using Velopack.Flow;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Packaging.Tests;

/// <summary> A release that vpk 1.x packed has a delta package in its list of files, and can be uploaded with this vpk. </summary>
public class BuildAssetsTests
{
    private const string Channel = "win";

    private static void CreateOldRelease(string dir)
    {
        var assets = new BuildAssets(dir, Channel);
        File.Copy(PathHelper.GetFixture("Clowd-3.4.287-full.nupkg"), assets.MakeAssetPath("Clowd-3.4.287-full.nupkg", VelopackAssetType.Full));
        File.Copy(PathHelper.GetFixture("Clowd-3.4.288-delta.nupkg"), assets.MakeAssetPath("Clowd-3.4.288-delta.nupkg", VelopackAssetType.Delta));
        assets.Write();
    }

    [Fact]
    public async Task DeltaPackageIsInTheFeedOfAnUpload()
    {
        using var _ = TempUtil.GetTempDirectory(out var dir);
        CreateOldRelease(dir);

        var entries = await BuildAssets.Read(dir, Channel).GetReleaseEntriesAsync();

        Assert.Equal(
            [("Clowd-3.4.287-full.nupkg", VelopackAssetType.Full), ("Clowd-3.4.288-delta.nupkg", VelopackAssetType.Delta)],
            entries.Select(entry => (entry.FileName, entry.Type)).Order());
    }

    [Fact]
    public async Task DeltaPackageDoesNotStopVelopackFlow()
    {
        using var _ = TempUtil.GetTempDirectory(out var dir);
        CreateOldRelease(dir);
        var siteDir = Path.Combine(dir, "site", "v1");
        Directory.CreateDirectory(Path.Combine(siteDir, "auth"));
        Directory.CreateDirectory(Path.Combine(siteDir, "user"));
        File.WriteAllText(
            Path.Combine(siteDir, "auth", "config"),
            """{"b2CAuthority":"https://example.b2clogin.com/tfp/example/policy","redirectUri":"http://localhost","clientId":"example"}""");
        File.WriteAllText(Path.Combine(siteDir, "user", "profile"), "{}");
        using var server = new StaticFileServer(Path.Combine(dir, "site"));

        var options = new VelopackFlowServiceOptions { VelopackBaseUrl = server.BaseUrl, ApiKey = "id:c2VjcmV0" };
        var client = new VelopackFlowServiceClient(options, NullLogger.Instance, new LoggerConsole(NullLogger.Instance));
        Assert.True(await client.LoginAsync(null, suppressOutput: true, CancellationToken.None));

        // the server takes no uploads: the first request that is not a read fails
        await Assert.ThrowsAsync<ApiException>(
            () => client.UploadLatestReleaseAssetsAsync(Channel, dir, RuntimeOs.Windows, waitForLive: false, 100, CancellationToken.None));
        Assert.Equal("/v1/channels/create", server.Requests.Last().Path);
    }
}

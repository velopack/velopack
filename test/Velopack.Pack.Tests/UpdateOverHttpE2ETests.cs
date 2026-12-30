#nullable enable
using System.Globalization;
using Velopack.Core;
using Velopack.TestCommon;

namespace Velopack.Pack.Tests;

/// <summary> Updates of an installed app from a web server: what is requested, and what happens when requests fail. </summary>
[Collection(UpdateE2ETests.Collection)]
public class UpdateOverHttpE2ETests(ITestOutputHelper output)
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void OnlyWhatDiffersIsRequested(bool withFaults)
    {
        using var logger = output.BuildLoggerFor<UpdateOverHttpE2ETests>();
        using var app = UpdateE2ETests.CreateApp(InstalledTestApp.CSharp, logger);
        app.Install();
        app.Publish(["2.0.0"]);

        using var server = new StaticFileServer(app.FeedDir, logger);
        if (withFaults) {
            // two transient faults in front of each of the first ranged requests (index and chunk ranges alike), all of them
            // survivable: 5xx / 429 statuses, connection resets and short bodies. Retry-After 0 keeps the run fast.
            Fault[] transient = [
                Fault.Status(503, "0"), Fault.ResetAfter(32), Fault.Status(500), Fault.ShortBody(8),
                Fault.Status(429, "0"), Fault.Status(502), Fault.Status(504), Fault.ResetAfter(0),
            ];
            server.Faults.AddRule((_, n) => n <= 12 && n % 3 != 0 ? transient[(n - 1 - (n - 1) / 3) % transient.Length] : null);
        }

        app.Run("download", server.BaseUrl);
        app.AssertPrepared();
        Assert.True(server.Faults.Applied >= (withFaults ? 4 : 0), $"expected at least 4 injected faults, got {server.Faults.Applied}");

        // the TestApp binaries are identical across versions, so only a sliver of the package goes over the wire
        var size = app.GetAsset("2.0.0").Size;
        var requested = GetRequestedBytes(server);
        logger.Info($"TEST: {requested} package bytes requested of {size}; {server.BodyBytesSent} body bytes sent");
        Assert.True(server.BodyBytesSent < size / 10, $"{server.BodyBytesSent} bytes sent for a {size} byte package");

        app.Run(["apply", server.BaseUrl], exitCode: null);
        app.AssertUpdatedTo("2.0.0");
        app.AssertNothingLeft();
    }

    /// <summary> Of a large file with a small insertion only what is around the insertion is needed. </summary>
    [Fact]
    public void InsertionIntoALargeFileCostsLittle()
    {
        Assert.SkipUnless(OperatingSystem.IsWindows(), "An AppImage and a bundle have the same chunks, so one OS is enough");
        using var logger = output.BuildLoggerFor<UpdateOverHttpE2ETests>();
        // 20 MiB of random bytes, into which the second version inserts 1 KiB at 5 MiB
        const string payloadName = "payload.bin";
        static void WritePayload(string dir, string version)
            => TestApp.WriteLargePayload(
                Path.Combine(dir, payloadName), 20 * 1024 * 1024, seed: 20261017, insertAt: 5 * 1024 * 1024, version == "2.0.0" ? 1024 : 0);

        using var app = new InstalledTestApp(
            "LargeFileTest", InstalledTestApp.CSharp, ["1.0.0", "2.0.0"], logger, preparePublishDir: WritePayload);
        app.Install();
        app.Publish(["2.0.0"]);
        using var server = new StaticFileServer(app.FeedDir, logger);
        app.Run("download", server.BaseUrl);
        app.AssertPrepared();
        long requested = GetRequestedBytes(server);
        Assert.True(requested < 1024 * 1024, $"{requested} package bytes were requested for a 1 KiB insertion");

        app.Run(["apply", server.BaseUrl], exitCode: null);
        app.AssertUpdatedTo("2.0.0");
        WritePayload(app.FeedDir, "2.0.0");
        var expected = File.ReadAllBytes(Path.Combine(app.FeedDir, payloadName));
        Assert.True(expected.SequenceEqual(File.ReadAllBytes(Path.Combine(app.ContentDir, payloadName))));
        app.AssertNothingLeft();
    }

    [Fact]
    public void FilesThatTheUserModifiedAreReplaced()
    {
        Assert.SkipUnless(OperatingSystem.IsWindows(), "Only on Windows a user can modify the files of an app that goes on working");
        using var logger = output.BuildLoggerFor<UpdateOverHttpE2ETests>();
        using var app = UpdateE2ETests.CreateApp(InstalledTestApp.CSharp, logger);
        app.Install();
        app.Publish(["2.0.0"]);

        // retag the install's channel the way the installer channel tag does (patch_installed_channel), and serve that feed too
        var sqVersion = Path.Combine(app.ContentDir, "sq.version");
        var manifest = File.ReadAllText(sqVersion);
        Assert.Contains("<channel>win</channel>", manifest);
        File.WriteAllText(sqVersion, manifest.Replace("<channel>win</channel>", "<channel>beta</channel>"));
        File.Copy(Path.Combine(app.FeedDir, "releases.win.json"), Path.Combine(app.FeedDir, "releases.beta.json"));

        // modify a DLL in place with the same length: the update has the content of the package, whatever is installed.
        // The last byte is section alignment padding, so the app still loads it.
        var dll = Path.Combine(app.ContentDir, "Velopack.dll");
        var original = File.ReadAllBytes(dll);
        Assert.True(original.Length > 64 * 1024);
        Assert.Equal(0, original[^1]);
        File.WriteAllBytes(dll, [.. original[..^1], 0xFF]);

        using var server = new StaticFileServer(app.FeedDir, logger);
        app.Run("download", server.BaseUrl);
        app.AssertPrepared();
        var requested = GetRequestedBytes(server);
        Assert.True(requested < app.GetAsset("2.0.0").Size, $"{requested} package bytes were requested");
        Assert.Contains(server.Requests, r => r.Path.EndsWith("releases.beta.json", StringComparison.Ordinal));

        app.Run(["apply", server.BaseUrl], exitCode: null);
        app.AssertUpdatedTo("2.0.0");
        Assert.Equal(original, File.ReadAllBytes(dll));
        Assert.Contains("<channel>win</channel>", File.ReadAllText(sqVersion));
        app.AssertNothingLeft();
    }

    [Fact]
    public void WholePackageIsDownloadedFromAServerWithoutRanges()
    {
        using var logger = output.BuildLoggerFor<UpdateOverHttpE2ETests>();
        using var app = UpdateE2ETests.CreateApp(InstalledTestApp.CSharp, logger);
        app.Install();
        app.Publish(["2.0.0"], realChecksums: true);

        // every ranged request is answered 200 + the whole file
        using var server = new StaticFileServer(app.FeedDir, logger);
        server.Faults.AddRule((_, _) => Fault.IgnoreRange());
        var progress = app.RunFull(["download", server.BaseUrl]).Split(Environment.NewLine)
            .Where(line => line.StartsWith("progress: "))
            .Select(line => int.Parse(line["progress: ".Length..], CultureInfo.InvariantCulture))
            .ToArray();
        Assert.Equal(progress.Order(), progress);
        Assert.Equal(100, progress[^1]);

        var requests = server.Requests.Where(r => r.Path.EndsWith(".nupkg")).ToArray();
        Assert.Equal([true, false], requests.Select(r => r.IsRanged));
        app.AssertPrepared();

        app.Run(["apply", server.BaseUrl], exitCode: null);
        app.AssertUpdatedTo("2.0.0");
        app.AssertNothingLeft();
    }

    /// <summary> Sum of the byte ranges requested of packages; every such request must have been ranged. </summary>
    private static long GetRequestedBytes(StaticFileServer server)
    {
        var requests = server.Requests.Where(r => r.Path.EndsWith(".nupkg")).ToArray();
        Assert.NotEmpty(requests);
        return requests.Sum(request => {
            Assert.True(request.IsRanged, $"package request without a Range header: {request.PathAndQuery}");
            var parts = request.Range!["bytes=".Length..].Split('-');
            return long.Parse(parts[1], CultureInfo.InvariantCulture) - long.Parse(parts[0], CultureInfo.InvariantCulture) + 1;
        });
    }
}

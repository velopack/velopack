#nullable enable
using System.Net.Http;
using System.Text;
using Velopack.Sources;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Tests;

public class HttpClientFileDownloaderTests
{
    private readonly ITestOutputHelper _output;

    public HttpClientFileDownloaderTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private static HttpClientFileDownloader CreateDownloader(List<double> delays)
    {
        return new HttpClientFileDownloader {
            StallTimeout = TimeSpan.FromMilliseconds(500),
            RetryDelay = delay => {
                delays.Add(delay.TotalSeconds);
                return Task.CompletedTask;
            },
        };
    }

    private StaticFileServer ServeFile(string dir, string content, ILogger logger, params Fault[] faults)
    {
        File.WriteAllText(Path.Combine(dir, "releases.json"), content);
        var server = new StaticFileServer(dir, logger);
        server.Faults.Filter = _ => true;
        server.Faults.Enqueue(faults);
        return server;
    }

    [Fact]
    public async Task SmallRequestsSurviveTwoTemporaryFailures()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var logger = _output.BuildLoggerFor<HttpClientFileDownloaderTests>();
        using var server = ServeFile(dir, "{}", logger,
            Fault.Status(503), Fault.Status(429), Fault.None,
            Fault.ResetAfter(1), Fault.Stall(TimeSpan.FromSeconds(30)));

        var delays = new List<double>();
        var downloader = CreateDownloader(delays);
        Assert.Equal("{}", await downloader.DownloadString(server.BaseUrl + "releases.json", null, 1));
        Assert.Equal(new double[] { 1, 3 }, delays);

        delays.Clear();
        Assert.Equal("{}", Encoding.UTF8.GetString(await downloader.DownloadBytes(server.BaseUrl + "releases.json", null, 1)));
        Assert.Equal(new double[] { 1, 3 }, delays);
        Assert.Equal(6, server.Requests.Count);
    }

    [Theory]
    [InlineData(500, 3)]
    [InlineData(403, 1)]
    public async Task SmallRequestsGiveUp(int status, int attempts)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var logger = _output.BuildLoggerFor<HttpClientFileDownloaderTests>();
        using var server = ServeFile(dir, "{}", logger, Enumerable.Repeat(Fault.Status(status), attempts).ToArray());

        var delays = new List<double>();
        await Assert.ThrowsAsync<HttpRequestException>(() => CreateDownloader(delays).DownloadString(server.BaseUrl + "releases.json", null, 1));
        Assert.Equal(attempts, server.Requests.Count);
        Assert.Equal(attempts - 1, delays.Count);
    }

    [Theory]
    [InlineData(0)]
    [InlineData(2)]
    public async Task StalledDownloadFails(int receivedBytes)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var logger = _output.BuildLoggerFor<HttpClientFileDownloaderTests>();
        using var server = ServeFile(dir, "content", logger, Fault.Stall(TimeSpan.FromMinutes(5), receivedBytes));

        var target = Path.Combine(dir, "target");
        await Assert.ThrowsAsync<TimeoutException>(
            () => CreateDownloader(new List<double>()).DownloadFile(server.BaseUrl + "releases.json", target, _ => { }, null, 30));
    }

    /// <summary> Adds authentication in <c>CreateHttpClient</c>, like an app with a private server. </summary>
    private sealed class AuthenticatedDownloader(bool ownClient) : HttpClientFileDownloader
    {
        protected override HttpClient CreateHttpClient(IDictionary<string, string>? headers, double timeout)
        {
            // an own client follows redirects by itself
            var client = ownClient ? new HttpClient() : base.CreateHttpClient(headers, timeout);
            client.DefaultRequestHeaders.Add("Authorization", "Bearer secret");
            client.DefaultRequestHeaders.Add("X-Test", "1");
            return client;
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task RangedReaderUsesCreateHttpClient(bool ownClient)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var logger = _output.BuildLoggerFor<HttpClientFileDownloaderTests>();
        File.WriteAllText(Path.Combine(dir, "pkg.nupkg"), "0123456789");
        using var api = new StaticFileServer(dir, logger);
        using var cdn = new StaticFileServer(dir, logger);
        api.Redirect("/download", _ => cdn.BaseUrl + "pkg.nupkg");

        using var reader = new AuthenticatedDownloader(ownClient).OpenRangeReader(api.BaseUrl + "download", null, 30);
        var buffer = new byte[3];
        foreach (var offset in new[] { 4, 7 }) {
            await reader.ReadExactAsync(offset, buffer, 0, buffer.Length, CancellationToken.None);
            Assert.Equal("0123456789".Substring(offset, 3), Encoding.UTF8.GetString(buffer));
        }

        // the redirect is resolved once, and only the original server gets the token
        Assert.Equal("Bearer secret", Assert.Single(api.Requests).Headers["Authorization"]);
        Assert.Equal(2, cdn.Requests.Count);
        Assert.All(cdn.Requests, r => {
            Assert.False(r.Headers.ContainsKey("Authorization"));
            Assert.Equal("1", r.Headers["X-Test"]);
        });
    }
}

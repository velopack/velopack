#nullable enable
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Text;
using Velopack.Sources;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Tests;

/// <summary> <see cref="HttpClientFileDownloader.DownloadRange"/> against a server that misbehaves. </summary>
public class DownloadRangeTests
{
    private const string Content = "0123456789";

    private readonly ITestOutputHelper _output;

    public DownloadRangeTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private StaticFileServer Serve(string dir)
    {
        File.WriteAllText(Path.Combine(dir, "pkg.nupkg"), Content);
        return new StaticFileServer(dir, _output.BuildLoggerFor<DownloadRangeTests>());
    }

    private static async Task<string> DownloadAsync(HttpClientFileDownloader downloader, string url, IDictionary<string, string>? headers = null)
    {
        return Encoding.UTF8.GetString(await downloader.DownloadRange(url, 3, 4, headers));
    }

    public static TheoryData<string> NotSupportedAnswers => ["200", "416", "404", "401", "wrong range", "compressed", "redirect loop"];

    [Theory]
    [MemberData(nameof(NotSupportedAnswers))]
    public async Task ServerWithoutRangesIsNotSupported(string answer)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var server = Serve(dir);
        server.Faults.AddRule((_, _) => answer switch {
            "200" => Fault.IgnoreRange(),
            "wrong range" => Fault.WrongContentRange(),
            "compressed" => Fault.Gzip(),
            "redirect loop" => Fault.RedirectTo("/pkg.nupkg"),
            _ => Fault.Status(int.Parse(answer)),
        });

        await Assert.ThrowsAsync<NotSupportedException>(() => DownloadAsync(new HttpClientFileDownloader(), server.BaseUrl + "pkg.nupkg"));
    }

    [Theory]
    [InlineData(408)]
    [InlineData(429)]
    [InlineData(500)]
    [InlineData(503)]
    public async Task FailureOfTheServerCanBeTriedAgain(int status)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var server = Serve(dir);
        server.Faults.Enqueue(Fault.Status(status), Fault.ResetAfter(2));
        var downloader = new HttpClientFileDownloader();
        for (int i = 0; i < 2; i++) {
            var ex = await Assert.ThrowsAnyAsync<Exception>(() => DownloadAsync(downloader, server.BaseUrl + "pkg.nupkg"));
            Assert.IsNotType<NotSupportedException>(ex);
        }

        Assert.Equal("3456", await DownloadAsync(downloader, server.BaseUrl + "pkg.nupkg"));
    }

    [Fact]
    public async Task RetryAfterHoldsBackEveryRequest()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var server = Serve(dir);
        server.Faults.Enqueue(Fault.Status(429, "20"), Fault.Status(503), Fault.Status(503, "7200"));
        var waits = new List<double>();
        var downloader = new HttpClientFileDownloader {
            RetryDelay = (wait, _) => {
                waits.Add(wait.TotalSeconds);
                return Task.CompletedTask;
            },
        };

        for (int i = 0; i < 3; i++) {
            await Assert.ThrowsAsync<HttpRequestException>(() => DownloadAsync(downloader, server.BaseUrl + "pkg.nupkg"));
        }

        Assert.Equal("3456", await DownloadAsync(downloader, server.BaseUrl + "pkg.nupkg"));
        Assert.Equal(3, waits.Count);
        Assert.InRange(waits[0], 10, 20);
        // an answer without a time does not end the wait that an earlier one asked for
        Assert.InRange(waits[1], 10, 20);
        // and no answer holds the requests back for more than a minute
        Assert.InRange(waits[2], 50, 60);
    }

    [Fact]
    public async Task SignedUrlIsKeptUntilItExpires()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var api = Serve(dir);
        using var cdn = Serve(dir);
        api.Redirect("/download", n => cdn.BaseUrl + $"pkg.nupkg?signature={n}");
        cdn.Faults.AddRule((request, n) => n == 3 && request.PathAndQuery.EndsWith("=1") ? Fault.Status(403) : null);
        var headers = new Dictionary<string, string> { ["Authorization"] = "Bearer secret", ["X-Test"] = "1" };

        var downloader = new HttpClientFileDownloader();
        for (int i = 0; i < 5; i++) {
            Assert.Equal("3456", await DownloadAsync(downloader, api.BaseUrl + "download", new Dictionary<string, string>(headers)));
        }

        Assert.Equal(2, api.RedirectHits("/download"));
        Assert.All(api.Requests, request => Assert.Equal("Bearer secret", request.Headers["Authorization"]));
        Assert.Equal(6, cdn.Requests.Count);
        Assert.All(cdn.Requests, request => {
            Assert.False(request.Headers.ContainsKey("Authorization"));
            Assert.Equal("1", request.Headers["X-Test"]);
        });

        // the answer to the new request counts as it is
        cdn.Faults.AddRule((_, _) => Fault.Status(403));
        await Assert.ThrowsAsync<NotSupportedException>(() => DownloadAsync(downloader, api.BaseUrl + "download", headers));
        Assert.Equal(3, api.RedirectHits("/download"));
    }

    [Fact]
    public async Task RedirectWithinTheOriginKeepsTheAuthorization()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var server = Serve(dir);
        server.Redirect("/download", _ => "/pkg.nupkg");
        var headers = new Dictionary<string, string> { ["Authorization"] = "Bearer secret" };
        Assert.Equal("3456", await DownloadAsync(new HttpClientFileDownloader(), server.BaseUrl + "download", headers));
        Assert.Equal(2, server.Requests.Count);
        Assert.All(server.Requests, request => Assert.Equal("Bearer secret", request.Headers["Authorization"]));
    }

    /// <summary>
    /// A body stream like the one of .NET Framework: it delivers a few bytes, then blocks every read until it is disposed,
    /// whatever happens to the token.
    /// </summary>
    private sealed class TokenIgnoringStream : Stream
    {
        private readonly TaskCompletionSource<int> _disposed = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private bool _hasRead;

        public bool IsDisposed => _disposed.Task.IsCompleted;

        public override Task<int> ReadAsync(byte[] buffer, int offset, int count, CancellationToken cancellationToken)
        {
            if (!_hasRead) {
                _hasRead = true;
                return Task.FromResult(1);
            }

            return _disposed.Task.ContinueWith<int>(_ => throw new IOException("The connection was aborted."), TaskScheduler.Default);
        }

        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
        {
            return new ValueTask<int>(ReadAsync(new byte[buffer.Length], 0, buffer.Length, CancellationToken.None));
        }

        protected override void Dispose(bool disposing)
        {
            _disposed.TrySetResult(0);
            base.Dispose(disposing);
        }

        public override bool CanRead => true;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => throw new NotSupportedException();
        public override long Position { get => throw new NotSupportedException(); set => throw new NotSupportedException(); }
        public override void Flush() { }
        public override int Read(byte[] buffer, int offset, int count) => throw new NotSupportedException();
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    }

    private sealed class StallingDownloader : HttpClientFileDownloader
    {
        private sealed class Handler(TokenIgnoringStream body) : HttpMessageHandler
        {
            protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
            {
                var range = request.Headers.Range!.Ranges.Single();
                var content = new StreamContent(body);
                content.Headers.ContentRange = new ContentRangeHeaderValue(range.From!.Value, range.To!.Value, 1000);
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.PartialContent) { Content = content, RequestMessage = request });
            }
        }

        public TokenIgnoringStream Body { get; } = new();

        protected override HttpClient CreateHttpClient(IDictionary<string, string>? headers, double timeout) => new(new Handler(Body));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task HangingBodyIsLeftWhenTheTimeIsUpOrTheCallerCancels(bool cancel)
    {
        var limit = TimeSpan.FromMilliseconds(300);
        var downloader = new StallingDownloader { StallTimeout = cancel ? TimeSpan.FromMinutes(5) : limit };
        using var cts = cancel ? new CancellationTokenSource(limit) : new CancellationTokenSource();

        var download = downloader.DownloadRange("http://example.invalid/pkg.nupkg", 0, 100, cancelToken: cts.Token);
        Assert.Same(download, await Task.WhenAny(download, Task.Delay(TimeSpan.FromSeconds(20))));
        if (cancel) {
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => download);
        } else {
            await Assert.ThrowsAsync<TimeoutException>(() => download);
        }

        // the connection is torn down, not left blocked
        Assert.True(downloader.Body.IsDisposed);
    }

    [Fact]
    public async Task FileSourceReadsRanges()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        File.WriteAllText(Path.Combine(dir, "pkg.nupkg"), Content);
        var source = new SimpleFileSource(new DirectoryInfo(dir));
        var asset = new VelopackAsset { FileName = "pkg.nupkg" };
        Assert.Equal("789"u8.ToArray(), await source.DownloadReleaseEntryRange(null!, asset, 7, 3));
        await Assert.ThrowsAsync<NotSupportedException>(() => source.DownloadReleaseEntryRange(null!, asset, 8, 3));

        // a file that is not there is not asked for again and again
        var missing = new VelopackAsset { FileName = "missing.nupkg" };
        await Assert.ThrowsAsync<NotSupportedException>(() => source.DownloadReleaseEntryRange(null!, missing, 0, 3));

        // a package can be in a sub-folder, but not outside of the folder
        Directory.CreateDirectory(Path.Combine(dir, "feed", "sub"));
        File.Copy(Path.Combine(dir, "pkg.nupkg"), Path.Combine(dir, "feed", "sub", "pkg.nupkg"));
        var feed = new SimpleFileSource(new DirectoryInfo(Path.Combine(dir, "feed")));
        var target = Path.Combine(dir, "target");
        await feed.DownloadReleaseEntry(null!, new VelopackAsset { FileName = "sub/pkg.nupkg" }, target, _ => { }, default);
        Assert.Equal(Content, File.ReadAllText(target));
        File.Delete(target);
        foreach (var name in new[] { "../pkg.nupkg", "sub/../../pkg.nupkg", Path.Combine(dir, "pkg.nupkg") }) {
            var outside = new VelopackAsset { FileName = name };
            await Assert.ThrowsAsync<NotSupportedException>(() => feed.DownloadReleaseEntryRange(null!, outside, 0, 3));
            await Assert.ThrowsAsync<NotSupportedException>(async () => await feed.DownloadReleaseEntry(null!, outside, target, _ => { }, default));
            Assert.False(File.Exists(target));
        }

        // a folder that is not there can be a share that comes back, so that is tried again
        var gone = new SimpleFileSource(new DirectoryInfo(Path.Combine(dir, "gone")));
        await Assert.ThrowsAsync<DirectoryNotFoundException>(() => gone.DownloadReleaseEntryRange(null!, asset, 0, 3));
    }
}

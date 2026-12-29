#nullable enable
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using Velopack.Exceptions;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Sources;
using Velopack.Staging;
using Velopack.TestCommon;
using Velopack.Tests.Staging;
using Velopack.Util;

namespace Velopack.Tests;

/// <summary> Downloads, applies and starts with the real updater, on every OS. </summary>
public partial class UpdateManagerTests
{
    [Fact]
    public async Task OnlyWhatDiffersIsDownloaded()
    {
        using var app = new InstalledApp(_output);
        // notes that do not fit into the pipe to the updater
        var asset = app.RangedAsset with { NotesMarkdown = new string('x', 300_000) };
        var source = new ScriptedSource(asset, app.Package);
        var um = app.CreateManager(source);
        Assert.Null(um.UpdatePendingRestart);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Equal(0, source.WholeDownloads);
        Assert.True(source.Delivered.Sum(range => range.Length) < app.Package.Length * 3 / 4);
        Assert.Empty(app.Waits);

        // it is ready, so nothing is left to do
        int calls = source.RangeCalls;
        await app.DownloadAsync(um);
        Assert.Equal(calls, source.RangeCalls);
    }

    [Fact]
    public async Task DownloadIsRefusedWhileTheAppIsLocked()
    {
        using var app = new InstalledApp(_output);
        var um = app.CreateManager(new ScriptedSource(app.RangedAsset, app.Package));
        var lockPath = StorePaths.GetLockPath(app.Store, InstalledApp.AppId);
        Directory.CreateDirectory(Path.GetDirectoryName(lockPath)!);
        using (var other = new LockFile(lockPath)) {
            Assert.True(other.TryLock());
            await Assert.ThrowsAsync<AcquireLockFailedException>(() => app.DownloadAsync(um));
        }

        await app.DownloadAsync(um);
    }

    /// <summary> What the three ways of a source to say that it has no ranges come to. </summary>
    [Theory]
    [InlineData("not implemented")]
    [InlineData("not supported")]
    [InlineData("another length")]
    public async Task SourceWithoutRangesDeliversTheWholePackage(string answer)
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.Asset, app.Package) {
            OnRange = (_, _, _) => answer switch {
                "not implemented" => throw new NotImplementedException(),
                "not supported" => throw new NotSupportedException(),
                _ => app.Package,
            },
        };
        var um = app.CreateManager(source);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Equal(1, source.RangeCalls);
        Assert.Equal(1, source.WholeDownloads);
        Assert.Empty(app.Waits);
    }

    [Fact]
    public async Task RangesThatOnlyFailGiveWayToTheWholePackage()
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.Asset, app.Package) { OnRange = (_, _, _) => throw new IOException("reset") };
        var um = app.CreateManager(source);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Equal(9, source.RangeCalls);
        Assert.Equal(1, source.WholeDownloads);
        Assert.Equal(8, app.Waits.Count);
        Assert.InRange(app.Waits.Sum(wait => wait.TotalSeconds), 75, 150);
    }

    [Fact]
    public async Task RangesThatSometimesFailAreRetried()
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.RangedAsset, app.Package) {
            OnRange = (_, call, bytes) => call % 3 == 0 ? bytes : throw new HttpRequestException("503"),
        };
        var um = app.CreateManager(source);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Equal(0, source.WholeDownloads);
    }

    [Fact]
    public async Task DownloadThatWasInterruptedIsContinued()
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.RangedAsset, app.Package) {
            OnRange = (offset, _, bytes) => offset == app.Asset.ChunkIndexOffset ? bytes : throw new IOException("reset"),
        };
        var um = app.CreateManager(source);

        // the index has arrived, so the source has ranges, and the package is not downloaded instead
        await Assert.ThrowsAsync<IOException>(() => app.DownloadAsync(um));
        Assert.Equal(0, source.WholeDownloads);
        Assert.True(File.Exists(Path.Combine(app.PreparedDir!, "ranges.bin")));
        Assert.Null(um.UpdatePendingRestart);

        source.OnRange = (_, _, bytes) => bytes;
        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Single(source.Delivered, range => range.Offset == app.Asset.ChunkIndexOffset);
        Assert.Equal(0, source.WholeDownloads);
    }

    [Fact]
    public async Task CancelledDownloadIsContinued()
    {
        using var app = new InstalledApp(_output);
        using var cts = new CancellationTokenSource();
        var source = new ScriptedSource(app.RangedAsset, app.Package) {
            OnRange = (offset, _, bytes) => {
                if (offset != app.Asset.ChunkIndexOffset) cts.Cancel();
                cts.Token.ThrowIfCancellationRequested();
                return bytes;
            },
        };
        var um = app.CreateManager(source);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => app.DownloadAsync(um, cts.Token));
        Assert.Equal(0, source.WholeDownloads);
        Assert.True(File.Exists(Path.Combine(app.PreparedDir!, "ranges.bin")));

        source.OnRange = (_, _, bytes) => bytes;
        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Single(source.Delivered, range => range.Offset == app.Asset.ChunkIndexOffset);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task DamagedRangesGiveWayToTheWholePackage(bool index)
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.Asset, app.Package) {
            OnRange = (offset, _, bytes) => offset == app.Asset.ChunkIndexOffset == index ? new byte[bytes.Length] : bytes,
        };
        var um = app.CreateManager(source);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Equal(1, source.WholeDownloads);
        // five runs, of which the first asks for the index. A damaged index is not asked for again.
        Assert.Equal(index ? 1 : 4, source.Delivered.GroupBy(range => range.Offset).Max(group => group.Count()));
    }

    [Fact]
    public async Task WholePackageIsTriedThreeTimes()
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.Asset with { ChunkIndexSHA256 = null }, app.Package) {
            OnWhole = (attempt, bytes) => attempt switch {
                1 => throw new IOException("reset"),
                2 => new byte[bytes.Length],
                _ => bytes,
            },
        };
        // a feed that an older vpk wrote does not say where the index of the package is
        var um = app.CreateManager(source);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        Assert.Equal(0, source.RangeCalls);
        Assert.Equal(3, source.WholeDownloads);
        Assert.Equal([2, 8], app.Waits.Select(wait => wait.TotalSeconds));
    }

    [Fact]
    public async Task PackageThatStaysWrongIsNeverReady()
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.RangedAsset, app.Package) { OnRange = (_, _, _) => throw new NotSupportedException() };
        var um = app.CreateManager(source);

        await Assert.ThrowsAsync<ChecksumFailedException>(() => app.DownloadAsync(um));
        Assert.Equal(3, source.WholeDownloads);
        Assert.Null(um.UpdatePendingRestart);
        Assert.Empty(Directory.GetFiles(app.PreparedDir!, "package.nupkg*"));
    }

    private sealed class CheckingUpdateManager(IUpdateSource source, IVelopackLocator locator) : UpdateManager(source, null, locator)
    {
        public int Checks { get; private set; }

        protected internal override Task VerifyPackageChecksumAsync(VelopackAsset release, string? filePathOverride = null)
        {
            Checks++;
            return base.VerifyPackageChecksumAsync(release, filePathOverride);
        }
    }

    [Fact]
    public async Task CheckOfTheAppAlwaysGetsThePackage()
    {
        using var app = new InstalledApp(_output);
        var source = new ScriptedSource(app.Asset, app.Package);
        var um = new CheckingUpdateManager(source, app.Locator);

        await app.DownloadAsync(app.Configure(um));
        app.AssertReady(um);
        Assert.Equal(0, source.RangeCalls);
        Assert.Equal(1, um.Checks);
    }

    /// <summary> Makes its own requests with its own authentication. </summary>
    private sealed class AuthenticatedSource(ScriptedSource feed, string url) : IUpdateSource
    {
        public Task<VelopackAssetFeed> GetReleaseFeed(IVelopackLogger logger, string? appId, string channel, Guid? stagingId = null,
            VelopackAsset? latestLocalRelease = null) => feed.GetReleaseFeed(logger, appId, channel);

        public Task DownloadReleaseEntry(IVelopackLogger logger, VelopackAsset releaseEntry, string localFile, Action<int> progress,
            CancellationToken cancelToken = default) => throw new InvalidOperationException("The whole package is not needed.");

        public async Task<byte[]> DownloadReleaseEntryRange(IVelopackLogger logger, VelopackAsset releaseEntry, long offset, int length,
            CancellationToken cancelToken = default)
        {
            using var client = new HttpClient();
            client.DefaultRequestHeaders.Add("Authorization", "Bearer secret");
            client.DefaultRequestHeaders.Range = new RangeHeaderValue(offset, offset + length - 1);
            using var response = await client.GetAsync(url, cancelToken);
            if (response.StatusCode != HttpStatusCode.PartialContent) throw new NotSupportedException();
            return await response.Content.ReadAsByteArrayAsync(cancelToken);
        }
    }

    private class HeaderDownloader : HttpClientFileDownloader
    {
        protected override HttpClient CreateHttpClient(IDictionary<string, string>? headers, double timeout)
        {
            var client = base.CreateHttpClient(headers, timeout);
            client.DefaultRequestHeaders.Add("Authorization", "Bearer secret");
            return client;
        }
    }

    /// <summary> An own downloader, not a subclass of the built-in one. </summary>
    private sealed class OwnDownloader : IFileDownloader
    {
        private readonly HeaderDownloader _inner = new();

        public Task DownloadFile(string url, string targetFile, Action<int> progress, IDictionary<string, string>? headers = null,
            double timeout = 30, CancellationToken cancelToken = default) => _inner.DownloadFile(url, targetFile, progress, headers, timeout, cancelToken);

        public Task<byte[]> DownloadBytes(string url, IDictionary<string, string>? headers = null, double timeout = 30)
            => _inner.DownloadBytes(url, headers, timeout);

        public Task<string> DownloadString(string url, IDictionary<string, string>? headers = null, double timeout = 30)
            => _inner.DownloadString(url, headers, timeout);

        public Task<byte[]> DownloadRange(string url, long offset, int length, IDictionary<string, string>? headers = null, double timeout = 30,
            CancellationToken cancelToken = default) => _inner.DownloadRange(url, offset, length, headers, timeout, cancelToken);
    }

    /// <summary> A git source with a token, whose one release has the files of the server. </summary>
    private sealed class TokenGitSource(string baseUrl) : GitBase<string>(baseUrl, "secret", false)
    {
        protected override KeyValuePair<string, string>? Authorization => new("Authorization", "Bearer " + AccessToken);

        protected override Task<string[]> GetReleases(bool includePrereleases) => Task.FromResult(new[] { "release" });

        protected override string GetAssetUrlFromName(string release, string assetName) => $"{RepoUri}{assetName}";
    }

    /// <summary> Only the download of the whole package is authenticated. </summary>
    private sealed class OverriddenWebSource(string baseUrl) : SimpleWebSource(baseUrl)
    {
        public override Task DownloadReleaseEntry(IVelopackLogger logger, VelopackAsset releaseEntry, string localFile, Action<int> progress,
            CancellationToken cancelToken)
        {
            return new HeaderDownloader().DownloadFile(BaseUri + releaseEntry.FileName, localFile, progress, null, 30, cancelToken);
        }
    }

    [Theory]
    [InlineData("source", false)]
    [InlineData("downloader", false)]
    [InlineData("CreateHttpClient", false)]
    [InlineData("git token", false)]
    [InlineData("DownloadReleaseEntry", true)]
    public async Task AuthenticationOfTheAppAppliesToRanges(string where, bool whole)
    {
        using var app = new InstalledApp(_output);
        using var logger = _output.BuildLoggerFor<UpdateManagerTests>();
        var asset = whole ? app.Asset : app.RangedAsset;
        var dir = Directory.CreateDirectory(Path.Combine(app.Dir, "feed")).FullName;
        File.WriteAllBytes(Path.Combine(dir, asset.FileName), app.Package);
        File.WriteAllText(
            Path.Combine(dir, CoreUtil.GetVeloReleaseIndexName(null!)),
            $$"""{"Assets":[{{CompiledJson.SerializeVelopackAsset(asset)}}]}""");
        using var server = new StaticFileServer(dir, logger);
        server.Faults.Filter = request => request.Path.EndsWith(".nupkg") && !request.Headers.ContainsKey("Authorization");
        server.Faults.AddRule((_, _) => Fault.Status(401));

        IUpdateSource source = where switch {
            "source" => new AuthenticatedSource(new ScriptedSource(asset, app.Package), server.BaseUrl + asset.FileName),
            "downloader" => new SimpleWebSource(server.BaseUrl, new OwnDownloader()),
            "CreateHttpClient" => new SimpleWebSource(server.BaseUrl, new HeaderDownloader()),
            "git token" => new TokenGitSource(server.BaseUrl),
            _ => new OverriddenWebSource(server.BaseUrl),
        };
        var um = app.CreateManager(source);

        await app.DownloadAsync(um);
        app.AssertReady(um);
        var requests = server.Requests.Where(request => request.Path.EndsWith(".nupkg")).ToList();
        Assert.Equal(whole ? 1 : 0, requests.Count(request => !request.IsRanged));
        Assert.Equal(whole ? 1 : 0, server.Faults.Applied);
        Assert.Empty(app.Waits);
    }

    [Fact]
    public async Task PreparedUpdateIsAppliedWithTheInstalledUpdater()
    {
        using var app = new InstalledApp(_output);
        var um = app.CreateManager(new ScriptedSource(app.RangedAsset, app.Package));
        await app.DownloadAsync(um);
        var id = Path.GetFileName(app.PreparedDir)!.Substring(".velopack-".Length);

        um.WaitExitThenApplyUpdates(um.UpdatePendingRestart, silent: true, restart: true, ["--restarted", "x y"]);
        app.Locator.ProcessId = 4242;
        um.WaitExitThenApplyUpdates(null, silent: false, restart: false, ["ignored"]);
        Assert.All(app.Locator.Started, started => Assert.Equal(app.Locator.UpdateExePath, started.Exe));
        Assert.Equal(
            ["--silent", "apply-prepared", "--id", id, "--rootDir", app.Root, "--storeDir", app.Store, "--", "--restarted", "x y"],
            app.Locator.Started[0].Args);
        Assert.Equal(
            ["apply-prepared", "--id", id, "--waitPid", "4242", "--norestart", "--rootDir", app.Root, "--storeDir", app.Store],
            app.Locator.Started[1].Args);

        // the updater reads them as they are meant. For another root it stops when it looks for the app.
        string[] expected = [
            "Command: Apply-prepared", $"Id: Some(\"{id}\")", "Restart: true", "Wait: NoWait", "Exe Args: Some([\"--restarted\", \"x y\"])",
        ];
        var otherRoot = Directory.CreateDirectory(Path.Combine(app.Dir, "other")).FullName;
        var psi = new System.Diagnostics.ProcessStartInfo(app.Locator.UpdateExePath!) { UseShellExecute = false, RedirectStandardOutput = true };
        psi.AppendArgumentListSafe(app.Locator.Started[0].Args.Select(arg => arg == app.Root ? otherRoot : arg), out _);
        using var process = System.Diagnostics.Process.Start(psi)!;
        var log = process.StandardOutput.ReadToEnd();
        process.WaitForExit();
        Assert.Equal(1, process.ExitCode);
        Assert.All(expected, text => Assert.Contains(text, log));
    }

    [Fact]
    public async Task UpdateThatIsNotDownloadedCannotBeApplied()
    {
        using var app = new InstalledApp(_output);
        var um = app.CreateManager(new ScriptedSource(app.RangedAsset, app.Package));
        Assert.Throws<InvalidOperationException>(() => um.ApplyUpdatesAndRestart(app.Asset));
        Assert.Null(app.Locator.ExitCode);

        // without a name the app is only restarted: the updater must not look for a package
        app.Locator.ProcessId = 4242;
        um.WaitExitThenApplyUpdates(null, silent: true, restart: false);
        Assert.Empty(app.Locator.Started);
        um.ApplyUpdatesAndRestart(null, ["--restarted"]);
        var (exe, args) = Assert.Single(app.Locator.Started);
        Assert.Equal(app.Locator.UpdateExePath, exe);
        Assert.Equal(["start", "--waitPid", "4242", "--", "--restarted"], args);
        Assert.Equal(0, app.Locator.ExitCode);

        // the same version, but published again since
        await app.DownloadAsync(um);
        Assert.Throws<InvalidOperationException>(() => um.WaitExitThenApplyUpdates(app.Asset));
    }

    [Fact]
    public async Task PreparedUpdateIsForTheInstalledVersionOnly()
    {
        using var app = new InstalledApp(_output);
        var um = app.CreateManager(new ScriptedSource(app.RangedAsset, app.Package));
        await app.DownloadAsync(um);
        Assert.NotNull(um.UpdatePendingRestart);

        var manifest = VelopackRuntimeInfo.IsLinux ? app.Root : Path.Combine(app.Locator.AppContentDir!, CoreUtil.SpecVersionFileName);
        File.AppendAllText(manifest, " ");
        Assert.Null(um.UpdatePendingRestart);
    }

    [Fact]
    public async Task StartAppliesThePreparedUpdate()
    {
        using var app = new InstalledApp(_output);
        await app.DownloadAsync(app.CreateManager(new ScriptedSource(app.RangedAsset, app.Package)));

        // the app starts when the updater cannot be started, and the update stays
        app.Locator.StartFault = new IOException("locked");
        RunVelopackApp(app.Locator);
        Assert.Null(app.Locator.ExitCode);

        app.Locator.StartFault = null;
        RunVelopackApp(app.Locator, args: ["--flag"]);
        var args = Assert.Single(app.Locator.Started).Args;
        Assert.Equal("apply-prepared", args[0]);
        Assert.Equal(["--", "--flag"], args.TakeLast(2));
        Assert.Equal(0, app.Locator.ExitCode);
    }

    [Fact]
    public void StartMakesTheUpdaterExecutable()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Windows has no such right");
        using var app = new InstalledApp(_output);
        var updater = app.Locator.UpdateExePath!;
        const UnixFileMode executable = UnixFileMode.UserExecute | UnixFileMode.GroupExecute | UnixFileMode.OtherExecute;
        File.SetUnixFileMode(updater, File.GetUnixFileMode(updater) & ~executable);
        RunVelopackApp(app.Locator);
        Assert.Equal(executable, File.GetUnixFileMode(updater) & executable);
    }

    [Fact]
    public void StartSweepsOncePerDay()
    {
        using var app = new InstalledApp(_output);
        var leftover = Path.Combine(app.Store, "tmp", new string('0', 32));
        var stamp = Path.Combine(app.Store, "sweep.stamp");
        void MakeLeftover()
        {
            Directory.CreateDirectory(leftover);
            File.WriteAllText(leftover + ".lock", "");
        }

        // the updater runs on its own, and sets the time of the stamp at the end
        void Start(DateTime stampTime, bool sweeps)
        {
            MakeLeftover();
            File.WriteAllText(stamp, "");
            File.SetLastWriteTimeUtc(stamp, stampTime);
            RunVelopackApp(app.Locator);
            if (!sweeps) Thread.Sleep(2000);
            Assert.Equal(sweeps, SpinWait.SpinUntil(() => File.GetLastWriteTimeUtc(stamp) != stampTime, sweeps ? 60_000 : 0));
            Assert.Equal(sweeps, !Directory.Exists(leftover));
        }

        var hourAgo = new DateTime(DateTime.UtcNow.AddHours(-1).Ticks / TimeSpan.TicksPerSecond * TimeSpan.TicksPerSecond, DateTimeKind.Utc);
        Start(hourAgo, sweeps: false);
        Start(hourAgo.AddDays(-1), sweeps: true);
        // the sweep deletes the place where earlier versions kept the id
        Assert.True(File.Exists(Path.Combine(app.Store, "apps", InstalledApp.AppId, ".betaId")));

        Environment.SetEnvironmentVariable("VELOPACK_FIRSTRUN", "true");
        Start(hourAgo, sweeps: true);
        Assert.Empty(app.Locator.Started);
    }

    /// <summary> An app whose updater is not there gets whole packages, as with an updater that is older than the library. </summary>
    [Fact]
    public async Task OldUpdaterGetsAWholePackage()
    {
        using var app = new InstalledApp(_output);
        var installedUpdater = Path.Combine(app.Dir, "Update.exe");
        var locator = new RecordingLocator(app.Store, null, app.Root, installedUpdater, app.Locator.Log);
        var source = new ScriptedSource(app.Asset, app.Package);
        var um = app.Configure(new UpdateManager(source, null, locator));
        var folder = VelopackRuntimeInfo.IsWindows
            ? Path.Combine(app.Root, ".velopack-legacy")
            : Path.Combine(app.Store, "apps", InstalledApp.AppId, "legacy");
        var package = Path.Combine(folder, app.Asset.FileName);
        Directory.CreateDirectory(folder);
        File.WriteAllText(Path.Combine(folder, "Other-0.9.5-full.nupkg"), "");

        await app.DownloadAsync(um);
        Assert.Equal([package], Directory.GetFiles(folder));
        Assert.Equal(0, source.RangeCalls);
        Assert.Equal(1, source.WholeDownloads);
        Assert.Equal(app.Asset.Version, um.UpdatePendingRestart?.Version);

        // the package is downloaded again only when it is not the one of the feed
        await app.DownloadAsync(um);
        Assert.Equal(1, source.WholeDownloads);
        File.WriteAllText(package, "the release was published again");
        await app.DownloadAsync(um);
        Assert.Equal(2, source.WholeDownloads);
        Assert.Equal(app.Package, File.ReadAllBytes(package));
        Assert.False(File.Exists(installedUpdater));

        // the places come last, for the updaters that do not know them
        locator = new RecordingLocator(app.Store, null, app.Root, app.Locator.UpdateExePath, app.Locator.Log);
        RunVelopackApp(locator);
        var (exe, args) = Assert.Single(locator.Started);
        Assert.Equal(app.Locator.UpdateExePath, exe);
        Assert.Equal(["apply", "--package", package, .. RootArguments(app), "--packageDir", folder], args);
        Assert.Equal(0, locator.ExitCode);
        if (VelopackRuntimeInfo.IsWindows) {
            // the updater of the package has to install it, and takes the place of the installed one only now
            Assert.Equal(app.ReadPackageFile("Squirrel.exe"), File.ReadAllBytes(app.Locator.UpdateExePath!));
        }

        // it is checked again when the app names the update of the feed
        File.WriteAllText(package, "changed since");
        Assert.Throws<ChecksumFailedException>(() => UpdateExe.Apply(locator, app.Asset, silent: true, 0, restart: true));
        Assert.Single(locator.Started);
        File.WriteAllBytes(package, app.Package);

        // a download of another process is not disturbed
        var updated = new TestVelopackLocator(InstalledApp.AppId, "1.0.0", app.Store, null, app.Root, null, null, app.Locator.Log);
        using (var other = new LockFile(StorePaths.GetLockPath(app.Store, InstalledApp.AppId))) {
            Assert.True(other.TryLock());
            RunVelopackApp(updated);
            Assert.True(File.Exists(package));
        }

        RunVelopackApp(updated);
        Assert.False(Directory.Exists(folder));
    }

    [Fact]
    public async Task ElevatedStartIgnoresAnOldPackageThatTheUserCanWrite()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Only Windows has elevated processes");
        using var app = new InstalledApp(_output);
        var inStore = Directory.CreateDirectory(Path.Combine(app.Store, "apps", InstalledApp.AppId, "legacy")).FullName;
        File.WriteAllBytes(Path.Combine(inStore, app.Asset.FileName), app.Package);

        var normal = new LegacyUpdater(app.Locator, elevated: false);
        Assert.NotNull(normal.FindPending());
        var elevated = new LegacyUpdater(app.Locator, elevated: true);
        Assert.Null(elevated.FindPending());
        Assert.Null(elevated.FindPackage(app.Asset));

        // outside the root the updater of the package is beside it, and the installed one stays
        var installedUpdater = File.ReadAllBytes(app.Locator.UpdateExePath!);
        await normal.DownloadAsync(app.Asset, _ => Task.CompletedTask, _ => throw new InvalidOperationException("It is there."));
        Assert.Equal(Path.Combine(inStore, "Update.exe"), normal.PrepareUpdater(Path.Combine(inStore, app.Asset.FileName)));
        Assert.Equal(app.ReadPackageFile("Squirrel.exe"), File.ReadAllBytes(Path.Combine(inStore, "Update.exe")));
        Assert.Equal(installedUpdater, File.ReadAllBytes(app.Locator.UpdateExePath!));

        // its own download is in the root
        await elevated.DownloadAsync(app.Asset, _ => Task.CompletedTask, path => File.WriteAllBytesAsync(path, app.Package));
        Assert.True(File.Exists(Path.Combine(app.Root, ".velopack-legacy", app.Asset.FileName)));
        Assert.NotNull(elevated.FindPending());
    }

    /// <summary> The root as the <c>apply</c> command gets it: on Linux the updater finds the app by itself. </summary>
    private static string[] RootArguments(InstalledApp app) => VelopackRuntimeInfo.IsLinux ? [] : ["--rootDir", app.Root];

    /// <summary>
    /// Runs <see cref="VelopackApp"/> startup against <paramref name="locator"/>. <c>VelopackLocator.Current</c> is
    /// process-wide and <c>Run</c> logs to it when it is already set, so it is pointed at this test's live locator first
    /// (these tests share one class so they never run in parallel with each other).
    /// </summary>
    private static void RunVelopackApp(IVelopackLocator locator, string[]? args = null)
    {
        VelopackLocator.SetCurrentLocator(locator);
        VelopackApp.Build().SetLocator(locator).SetArgs(args ?? []).Run();
    }
}

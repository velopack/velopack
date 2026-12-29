#nullable enable
using System.Collections.Concurrent;
using System.Diagnostics;
using Velopack.Core;
using Velopack.Packaging;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Pack.Tests;

/// <summary>
/// One of the test apps, packed, installed and updated in the way of the OS that the tests run on. Each version is packed once
/// for all tests. The libraries in the app use the directory of Velopack of this user, where the app leaves nothing. Tests that
/// use the same id must not run in parallel.
/// </summary>
internal sealed class InstalledTestApp : IDisposable
{
    public const string CSharp = "csharp";
    public const string CSharpNet48 = "csharp-net48";
    public const string Rust = "rust";

    /// <summary> The channel that a package is for when nobody names one. </summary>
    public static readonly string DefaultChannel = VelopackRuntimeInfo.SystemOs.GetOsShortName();

    private static readonly RID TargetRid = RID.Parse(VelopackRuntimeInfo.IsWindows ? "win-x64" : VelopackRuntimeInfo.SystemRid);

    private static readonly ConcurrentDictionary<string, Lazy<(string Dir, IDisposable Lock)>> Releases = new();

    private readonly string _variant;
    private readonly string _releaseDir;
    private readonly ILogger _logger;
    private readonly IDisposable _tempDir;
    private readonly bool _ownsInstallDir;

    public string Id { get; }

    /// <summary> The folder that the app gets its updates from. </summary>
    public string FeedDir { get; }

    /// <summary> The folder of the app, which also holds its prepared updates: its root on Windows, elsewhere the folder with the root. </summary>
    public string InstallDir { get; private set; }

    /// <summary> The install directory on Windows, the bundle on macOS, the AppImage on Linux. </summary>
    public string Root => VelopackRuntimeInfo.SystemOs switch {
        RuntimeOs.Windows => InstallDir,
        RuntimeOs.OSX => Path.Combine(InstallDir, Id + ".app"),
        _ => Path.Combine(InstallDir, Id + ".AppImage"),
    };

    /// <summary> The folder with the files of the app. An AppImage has none. </summary>
    public string ContentDir => VelopackRuntimeInfo.IsWindows ? Path.Combine(Root, "current") : Path.Combine(Root, "Contents", "MacOS");

    private string ExePath => VelopackRuntimeInfo.SystemOs switch {
        RuntimeOs.Windows => Path.Combine(ContentDir, _variant == Rust ? "testapp.exe" : "TestApp.exe"),
        RuntimeOs.OSX => Path.Combine(ContentDir, _variant == Rust ? "testapp" : "TestApp"),
        _ => Root,
    };

    /// <param name="id">The id of the app. All tests that use an id get the packages that the first of them made.</param>
    /// <param name="variant">Which of the test apps it is.</param>
    /// <param name="versions">The versions to pack, in ascending order. The first is the one that can be installed.</param>
    /// <param name="logger">The log of the test.</param>
    /// <param name="installDir">Where the caller installs and deletes the app. By default a temporary folder.</param>
    /// <param name="preparePublishDir">Changes the files of a version before it is packed.</param>
    public InstalledTestApp(string id, string variant, string[] versions, ILogger logger, string? installDir = null,
        Action<string, string>? preparePublishDir = null)
    {
        Assert.SkipWhen(variant == CSharpNet48 && !VelopackRuntimeInfo.IsWindows, "Only Windows has the .NET Framework");
        Id = id;
        _variant = variant;
        _logger = logger;
        // of a run that was killed
        foreach (var record in TestHelper.GetUpdateRecords(id)) File.Delete(record);
        _releaseDir = Releases.GetOrAdd(id, _ => new(() => PackAll(versions, preparePublishDir))).Value.Dir;
        _tempDir = TempUtil.GetTempDirectory(out var tempDir);
        _ownsInstallDir = installDir == null;
        FeedDir = Directory.CreateDirectory(Path.Combine(tempDir, "feed")).FullName;
        InstallDir = Directory.CreateDirectory(installDir ?? Path.Combine(tempDir, "install")).FullName;
    }

    private (string Dir, IDisposable Lock) PackAll(string[] versions, Action<string, string>? preparePublishDir)
    {
        // for all tests of this process: the next process deletes it
        var tempDir = TempUtil.GetTempDirectory(out var releaseDir);
        foreach (var version in versions) {
            Pack(version, releaseDir, null, dir => preparePublishDir?.Invoke(dir, version));
            // every version has the same name for it
            var installer = Path.Combine(releaseDir, InstallerName);
            if (version == versions[0]) File.Move(installer, installer + ".first");
        }

        return (releaseDir, tempDir);
    }

    private void Pack(string version, string releaseDir, string? channel, Action<string>? preparePublishDir = null)
    {
        if (_variant == Rust) {
            TestApp.PackRustTestApp(Id, version, GetTestString(version), releaseDir, _logger, channel, TargetRid);
        } else {
            TestApp.PackTestApp(
                Id, version, GetTestString(version), releaseDir, _logger, channel: channel, targetRid: TargetRid,
                framework: _variant == CSharpNet48 ? TestApp.FrameworkNet48 : null, preparePublishDir: preparePublishDir);
        }
    }

    private static string GetTestString(string version) => $"this is version {version}";

    private string InstallerName => VelopackRuntimeInfo.SystemOs switch {
        RuntimeOs.Windows => $"{Id}-{DefaultChannel}-Setup.exe",
        RuntimeOs.OSX => $"{Id}-{DefaultChannel}-Portable.zip",
        _ => $"{Id}.AppImage",
    };

    /// <summary>
    /// Makes these the versions of the default channel. Their checksums in the feed are wrong, so the whole package of an update is
    /// refused and an update that gets ready was made from ranges, unless they are to be the real ones.
    /// </summary>
    public void Publish(string[] versions, bool realChecksums = false)
    {
        // The packages of another channel stay. Without one its feed would go too, where file names ignore case.
        foreach (var package in Directory.GetFiles(_releaseDir, "*.nupkg")) File.Delete(Path.Combine(FeedDir, Path.GetFileName(package)));
        foreach (var package in versions.Select(version => Directory.GetFiles(_releaseDir, $"{Id}-{version}-*full.nupkg").Single())) {
            File.Copy(package, Path.Combine(FeedDir, Path.GetFileName(package)));
        }

        ReleaseEntryHelper.UpdateReleaseFilesAsync(FeedDir, _logger).GetAwaiter().GetResult();
        if (!realChecksums) ReleaseFeedHelper.CorruptFullAssetChecksums(FeedDir, DefaultChannel, requireChunkIndex: true);
    }

    /// <summary> Packs a version for another channel and adds it to the feed of that channel, with wrong checksums too. </summary>
    public void PublishTo(string channel, string version)
    {
        Pack(version, FeedDir, channel);
        ReleaseFeedHelper.CorruptFullAssetChecksums(FeedDir, channel, requireChunkIndex: true);
    }

    public VelopackAsset GetAsset(string version)
    {
        var feed = VelopackAssetFeed.FromJson(File.ReadAllText(Path.Combine(FeedDir, $"releases.{DefaultChannel}.json")));
        return feed.Assets.Single(asset => asset.Version.ToString() == version);
    }

    /// <summary> Installs the first version. </summary>
    public void Install()
    {
        var installer = Path.Combine(_releaseDir, InstallerName + ".first");
        if (VelopackRuntimeInfo.IsWindows) {
            var setup = Path.Combine(FeedDir, InstallerName);
            File.Copy(installer, setup);
            TestHelper.RunNoCoverage(setup, ["--silent", "--installto", InstallDir], FeedDir, _logger);
        } else if (VelopackRuntimeInfo.IsOSX) {
            // keeps the links and the modes of the bundle
            Exe.InvokeAndThrowIfNonZero("ditto", ["-xk", installer, InstallDir], null);
        } else {
            File.Copy(installer, Root);
            Chmod.ChmodFileAsExecutable(Root);
        }
    }

    /// <summary> Moves the installed app to another folder, as a user does. </summary>
    public void Move()
    {
        var from = Root;
        InstallDir += "-moved";
        if (!VelopackRuntimeInfo.IsWindows) Directory.CreateDirectory(InstallDir);
        Directory.Move(from, Root);
    }

    /// <summary> Runs the app and returns what it says last. </summary>
    public string Run(params string[] args) => Run(args, exitCode: 0);

    /// <inheritdoc cref="Run(string[])"/>
    public string Run(string[] args, int? exitCode) => RunFull(args, exitCode).Split(Environment.NewLine)[^1];

    /// <summary> Runs the app and returns everything it says. </summary>
    public string RunFull(string[] args, int? exitCode = 0)
    {
        // only this one is instrumented
        return VelopackRuntimeInfo.IsWindows && _variant == CSharp
            ? WindowsTestHelper.RunCoveredDotnet(ExePath, args, InstallDir, _logger, exitCode)
            : TestHelper.RunNoCoverage(ExePath, args, InstallDir, _logger, exitCode);
    }

    /// <summary> Starts the app and does not wait for it. </summary>
    public Process Start(params string[] args)
        => Process.Start(new ProcessStartInfo(ExePath, args) { WorkingDirectory = InstallDir, CreateNoWindow = true })!;

    /// <summary> Runs the app as at its first run, at which the library has the updater sweep in the background. </summary>
    public void RunForTheFirstTime()
    {
        var envVars = new Dictionary<string, string> { ["VELOPACK_FIRSTRUN"] = "true" };
        TestHelper.RunNoCoverage(ExePath, ["version"], InstallDir, _logger, envVars: envVars);
    }

    /// <summary> Finds, downloads and applies the update to a version, which has to be the newest one of the channel. </summary>
    public void Update(string version, string? channel = null)
    {
        string[] from = channel == null ? [FeedDir] : [FeedDir, channel];
        Assert.Equal($"update: {version}", Run(["check", .. from]));
        Run(["download", .. from]);
        AssertPrepared();
        Run(["apply", .. from], exitCode: null);
        AssertUpdatedTo(version);
    }

    /// <summary> The download prepared one update beside the app, and kept nothing of what it was made from. </summary>
    public string AssertPrepared()
    {
        var dir = Assert.Single(Directory.GetDirectories(InstallDir, ".velopack-*"));
        string[] expected = VelopackRuntimeInfo.IsWindows ? ["current", "files.txt", "stubs", "updater"] : ["current", "files.txt"];
        Assert.Equal(expected, Directory.GetFileSystemEntries(dir).Select(Path.GetFileName).Order(StringComparer.Ordinal));
        Assert.Single(TestHelper.GetUpdateRecords(Id));
        Assert.Empty(Directory.GetFiles(InstallDir, "*.nupkg", SearchOption.AllDirectories));
        return dir;
    }

    /// <summary> Waits for the end of an apply and checks what is installed then. </summary>
    public void AssertUpdatedTo(string version)
    {
        WithUpdaterLog(() => {
            TestHelper.WaitUntilApplied(InstallDir);
            AssertInstalled(version);
        });
    }

    /// <summary> Runs a check of what the updater does, and writes the log of the updater to the one of the test when it fails. </summary>
    public void WithUpdaterLog(Action check)
    {
        try {
            check();
        } catch {
            // only the updater knows why, and the one of 0.0.84 writes its log into the root
            foreach (var log in new[] { TestHelper.GetUpdaterLogPath(Id), Path.Combine(Root, "Velopack.log") }) {
                if (File.Exists(log)) _logger.Info($"TEST: log of the updater: {Environment.NewLine}{TestHelper.ReadAllTextShared(log)}");
            }

            throw;
        }
    }

    public void AssertInstalled(string version)
    {
        Assert.Equal(version, Run("version"));
        Assert.Equal(GetTestString(version), Run("test"));
    }

    /// <summary> After a sweep nothing is left of any update, nor of what earlier versions of the libraries kept. </summary>
    public void AssertNothingLeft()
    {
        RunForTheFirstTime();
        TestHelper.WaitUntil(() => {
            Assert.Empty(Directory.GetDirectories(InstallDir, ".velopack-*"));
            Assert.Empty(TestHelper.GetUpdateRecords(Id));
            Assert.False(Directory.Exists(Path.Combine(InstallDir, "packages")));
            Assert.False(Directory.Exists(TestHelper.GetOldPackagesDir(Id)));
        });
        Assert.Empty(Directory.GetFiles(InstallDir, "*.nupkg", SearchOption.AllDirectories));
        var kept = new DirectoryInfo(TestHelper.GetAppStateDir(Id)).GetFiles("*", SearchOption.AllDirectories);
        Assert.InRange(kept.Sum(file => file.Length), 1, 1_000_000);
    }

    public void Dispose()
    {
        var updater = Path.Combine(Root, "Update.exe");
        if (_ownsInstallDir && File.Exists(updater)) {
            TestHelper.RunNoCoverage(updater, ["--silent", "--uninstall"], FeedDir, _logger, exitCode: null);
        }

        TestHelper.DeleteAppState(Id);
        _tempDir.Dispose();
    }
}

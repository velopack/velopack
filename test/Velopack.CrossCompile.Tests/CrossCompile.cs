using System.IO.Compression;
using Velopack.Core;
using Velopack.Packaging;
using Velopack.Packaging.Unix;
using Velopack.Util;

using Velopack.TestCommon;

namespace Velopack.CrossCompile.Tests;

public class CrossCompile
{
    private readonly ITestOutputHelper _output;

    public CrossCompile(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary>
    /// Packs v1 of an app for the target OS and publishes its installer as {id}.exe / {id}.AppImage, plus an
    /// update feed directory {id}-feed holding v2, to the artifacts dir. The "rust" variant packs the rust
    /// testapp, which (unlike the .NET 8 TestApp) also runs on Windows 7; its win-x86 build gets a "-x86" id suffix.
    /// </summary>
    [Theory]
    [InlineData("win-x64", "csharp")]
    [InlineData("win-x64", "rust")]
    [InlineData("win-x86", "rust")]
    [InlineData("linux-x64", "csharp")]
    public void PackCrossApp(string target, string variant)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        var rid = RID.Parse(target);

        string id = $"from-{VelopackRuntimeInfo.SystemOs.GetOsShortName()}-targets-{rid.BaseRID.GetOsShortName()}";
        if (variant == "rust") id += "-rust";
        if (variant == "rust" && rid.Architecture == RuntimeCpu.x86) {
            id += "-x86";
            // only CI downloads the x86 testapp (testapp_x86.exe); a missing binary there must fail, not skip
            Assert.SkipWhen(
                !PathHelper.IsCI && TestApp.FindRustTestAppWindows(RuntimeCpu.x86) == null,
                "Rust testapp_x86.exe not built locally");
        }

        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        void pack(string version, string testString)
        {
            if (variant == "rust") {
                TestApp.PackRustTestApp(id, version, testString, tempDir, logger, targetRid: rid);
            } else {
                TestApp.PackTestApp(id, version, testString, tempDir, logger, targetRid: rid);
            }
        }

        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        Directory.CreateDirectory(artifactsDir);

        pack("1.0.0", id);

        string src, dest;
        if (rid.BaseRID == RuntimeOs.Windows) {
            src = Path.Combine(tempDir, id + "-win-Setup.exe");
            dest = Path.Combine(artifactsDir, id + ".exe");
        } else {
            src = Path.Combine(tempDir, id + ".AppImage");
            dest = Path.Combine(artifactsDir, id + ".AppImage");
        }

        Assert.True(File.Exists(src), $"Expected {src} to exist");
        File.Copy(src, dest, overwrite: true);

        // v2 lands in the same release dir, so the feed lists both v1 and v2
        pack("2.0.0", id + "-v2");

        var feedDir = Path.Combine(artifactsDir, id + "-feed");
        IoUtil.DeleteFileOrDirectoryHard(feedDir);
        Directory.CreateDirectory(feedDir);
        var feedFiles = Directory.GetFiles(tempDir, "releases.*.json").Concat(Directory.GetFiles(tempDir, "*.nupkg")).ToArray();
        // non-Windows channels are part of the file name, e.g. {id}-2.0.0-linux-full.nupkg
        Assert.Contains(feedFiles, f => Path.GetFileName(f).StartsWith($"{id}-2.0.0-") && f.EndsWith("-full.nupkg"));
        foreach (var file in feedFiles) {
            File.Copy(file, Path.Combine(feedDir, Path.GetFileName(file)));
        }
    }

    [Theory]
    [InlineData("from-win-targets-linux")]
    [InlineData("from-linux-targets-linux")]
    [InlineData("from-osx-targets-linux")]
    public void RunCrossAppLinux(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        Assert.SkipWhen(
            String.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("VELOPACK_CROSS_ARTIFACTS")),
            "VELOPACK_CROSS_ARTIFACTS not set");
        Assert.SkipUnless(VelopackRuntimeInfo.IsLinux, "AppImage's can only run on Linux");

        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        var artifactPath = Path.Combine(artifactsDir, artifactId + ".AppImage");
        Assert.True(File.Exists(artifactPath), $"Expected {artifactPath} to exist");
        using var _1 = CopyFeed(Path.Combine(artifactsDir, artifactId + "-feed"), "linux", out var feedDir);

        // applying an update replaces the AppImage file, so work on a copy
        using var _2 = TempUtil.GetTempDirectory(out var tempDir);
        var appImage = Path.Combine(tempDir, artifactId + ".AppImage");
        File.Copy(artifactPath, appImage);
        Chmod.ChmodFileAsExecutable(appImage);

        string run(params string[] args)
        {
            var output = Exe.InvokeAndThrowIfNonZero(appImage, args, tempDir);
            logger.LogInformation(output);
            return output.Trim();
        }

        Assert.EndsWith(artifactId, run("test"));
        Assert.EndsWith("update: 2.0.0", run("check", feedDir));
        run("download", feedDir);
        Exe.InvokeProcess(appImage, ["apply", feedDir], tempDir);

        TestHelper.WaitUntilApplied(tempDir);
        Assert.EndsWith("2.0.0", run("version"));
        Assert.EndsWith(artifactId + "-v2", run("test"));
        TestHelper.DeleteAppState(artifactId);
    }

    /// <summary>
    /// Copies a feed and gives its packages checksums that they do not have: the whole package is refused then, so an update that
    /// gets ready was made from ranges of a package that was packed on another OS.
    /// </summary>
    private static IDisposable CopyFeed(string feedPath, string channel, out string copy)
    {
        var tempDir = TempUtil.GetTempDirectory(out copy);
        FileUtil.CopyDirectoryContents(feedPath, copy);
        ReleaseFeedHelper.CorruptFullAssetChecksums(copy, channel, requireChunkIndex: true);
        return tempDir;
    }

    [Theory]
    [InlineData("from-win-targets-win")]
    [InlineData("from-linux-targets-win")]
    [InlineData("from-osx-targets-win")]
    [InlineData("from-win-targets-win-rust")]
    [InlineData("from-linux-targets-win-rust")]
    [InlineData("from-osx-targets-win-rust")]
    [InlineData("from-win-targets-win-rust-x86")]
    [InlineData("from-linux-targets-win-rust-x86")]
    [InlineData("from-osx-targets-win-rust-x86")]
    public void RunCrossAppWindows(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        Assert.SkipWhen(
            String.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("VELOPACK_CROSS_ARTIFACTS")),
            "VELOPACK_CROSS_ARTIFACTS not set");
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "PE files can only run on Windows");

        InstallUpdateUninstall(new LocalWindowsHost(), artifactId, logger, expectSelfDelete: true);
    }

    /// <summary>
    /// Runs the rust-testapp installers on a Windows 7 VM over SSH (see the win7 job in build-tests.yml);
    /// the .NET 8 TestApp variants are excluded since .NET 8 does not support Windows 7. The VM is x64, so the
    /// x86 packages (x86 update.exe/setup.exe/testapp.exe) run under WOW64.
    /// </summary>
    [Theory]
    [InlineData("from-win-targets-win-rust")]
    [InlineData("from-linux-targets-win-rust")]
    [InlineData("from-osx-targets-win-rust")]
    [InlineData("from-win-targets-win-rust-x86")]
    [InlineData("from-linux-targets-win-rust-x86")]
    [InlineData("from-osx-targets-win-rust-x86")]
    public void RunCrossAppWindows7(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        var connection = Environment.GetEnvironmentVariable("VELOPACK_WIN7_SSH");
        Assert.SkipWhen(String.IsNullOrWhiteSpace(connection), "VELOPACK_WIN7_SSH not set");

        // the uninstaller's self-delete is not supported on Windows 7, so the install directory is left behind
        InstallUpdateUninstall(new SshWindowsHost(connection!, logger), artifactId, logger, expectSelfDelete: false);
    }

    private static void InstallUpdateUninstall(IWindowsHost host, string artifactId, ILogger logger, bool expectSelfDelete)
    {
        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        var artifactPath = Path.Combine(artifactsDir, artifactId + ".exe");
        var feedPath = Path.Combine(artifactsDir, artifactId + "-feed");
        Assert.True(File.Exists(artifactPath), $"Expected {artifactPath} to exist");
        Assert.True(Directory.Exists(feedPath), $"Expected {feedPath} to exist");

        var appRoot = host.Combine(host.LocalAppData, artifactId);
        var appExe = host.Combine(appRoot, "current", artifactId.Contains("-rust") ? "testapp.exe" : "TestApp.exe");
        var appUpdate = host.Combine(appRoot, "Update.exe");

        host.Delete(appRoot);
        Assert.False(host.Exists(appExe));

        using var _ = CopyFeed(feedPath, "win", out var rangedFeed);

        // install v1
        var setup = host.Stage(artifactPath);
        var feed = host.Stage(rangedFeed);
        host.RunAndThrowIfNonZero(setup, "--silent");
        Assert.True(host.Exists(appExe), $"Expected {appExe} to exist after install");
        Assert.EndsWith(artifactId, host.RunAndThrowIfNonZero(appExe, "test").Trim());
        logger.Info($"TEST: {artifactId} v1 installed");

        if (artifactId.Contains("-rust")) {
            const string url = "https://dotnetcli.blob.core.windows.net/dotnet/WindowsDesktop/5.0/latest.version";
            Assert.EndsWith("5.0.17", host.RunAndThrowIfNonZero(appExe, "https", url).Trim());
            logger.Info($"TEST: {artifactId} downloaded over HTTPS");
        }

        // update to v2
        Assert.EndsWith("update: 2.0.0", host.RunAndThrowIfNonZero(appExe, "check", feed).Trim());
        host.RunAndThrowIfNonZero(appExe, "download", feed);
        var prepared = host.Combine(appRoot, ".velopack-*");
        Assert.True(host.Exists(prepared), "The update was not prepared");
        // apply hands off to Update.exe and exits; its exit code is not meaningful
        host.Run(appExe, "apply", feed);

        // Update.exe deletes the prepared directory last. Before that it stops what runs from the root, so nothing is started
        // there, not even to ask for the version.
        TestHelper.WaitUntil(() => Assert.False(host.Exists(prepared)), timeoutMs: 60_000, pollDelayMs: 1000);
        Assert.EndsWith("2.0.0", host.RunAndThrowIfNonZero(appExe, "version").Trim());
        Assert.EndsWith(artifactId + "-v2", host.RunAndThrowIfNonZero(appExe, "test").Trim());
        logger.Info($"TEST: {artifactId} updated to v2");

        // An updater cannot overwrite itself while it runs, it can only rename itself. With another updater than the one
        // of the package in its place, applying the package once more must put the one of the package there.
        var packageName = Path.GetFileName(Directory.GetFiles(feedPath, "*-2.0.0-full.nupkg").Single());
        using var _2 = TempUtil.GetTempDirectory(out var updaterDir);
        var otherUpdater = Path.Combine(updaterDir, "other-updater.exe");
        using (var package = ZipFile.OpenRead(Path.Combine(feedPath, packageName))) {
            package.Entries.Single(e => e.FullName.EndsWith("Squirrel.exe")).ExtractToFile(otherUpdater);
        }
        File.AppendAllText(otherUpdater, "other");
        var stagedUpdater = host.Stage(otherUpdater);
        // the updater that applied the update may still be running
        TestHelper.WaitUntil(() => host.Copy(stagedUpdater, appUpdate));
        host.RunAndThrowIfNonZero(appUpdate, "apply", "--norestart", "--silent", "--package", host.Combine(feed, packageName));
        Assert.True(host.Exists(host.Combine(appRoot, "Update.exe.old")), "The running updater was not renamed");
        Assert.EndsWith("2.0.0", host.RunAndThrowIfNonZero(appExe, "version").Trim());
        logger.Info($"TEST: {artifactId} replaced its running updater");

        // uninstall
        host.Run(appUpdate, "--uninstall", "--silent");

        // the uninstaller schedules the rmdir of its own directory ~3s after it exits; poll for it
        if (expectSelfDelete) {
            TestHelper.WaitUntil(() => Assert.False(host.Exists(appRoot)), timeoutMs: 30_000, pollDelayMs: 1000);
        }
    }
}

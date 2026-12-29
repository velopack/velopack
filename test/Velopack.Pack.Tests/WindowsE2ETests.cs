using System.Diagnostics;
using System.Globalization;
using System.IO.Compression;
using System.Runtime.Versioning;
using System.Xml.Linq;
using Microsoft.Win32;
using NuGet.Packaging;
using Velopack.Core;
using Velopack.Packaging.Windows.Commands;
using Velopack.Util;
using Velopack.Windows;

using Velopack.TestCommon;

namespace Velopack.Pack.Tests;

// These end-to-end install/update/migration tests were split out of WindowsPackTests so that the
// groups below run in parallel (xunit runs each class as its own collection). Tests within a class
// still run serially; the legacy migration tests share %LocalAppData%\LegacyTestApp so they must
// stay in the same class.

// Setup.exe install / hooks / uninstall end-to-end tests.
[SupportedOSPlatform("windows")]
public class WindowsInstallTests
{
    private readonly ITestOutputHelper _output;

    public WindowsInstallTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public async Task PackBuildMainExeInSubfolder()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");

        using var logger = _output.BuildLoggerFor<WindowsPackTests>();
        using var _1 = TempUtil.GetTempDirectory(out var releaseDir);
        using var _2 = TempUtil.GetTempDirectory(out var installDir);
        using var _3 = TempUtil.GetTempDirectory(out var unzipDir);
        string id = "SquirrelSubfolderTest";
        string subfolder = "Folder1";

        // pack v1 with mainExe in a subfolder
        await WindowsPackTests.PackTestApp(id, "1.0.0", "version 1 test", releaseDir, logger, mainExeSubfolder: subfolder);

        // verify the nupkg has correct nuspec mainExe and file layout
        var nupkgPath = Path.Combine(releaseDir, $"{id}-1.0.0-full.nupkg");
        Assert.True(File.Exists(nupkgPath));
        ZipFile.ExtractToDirectory(nupkgPath, unzipDir);

        var nuspecPath = Path.Combine(unzipDir, $"{id}.nuspec");
        var xml = XDocument.Load(nuspecPath);
        var mainExeValue = xml.Root.ElementsNoNamespace("metadata").Single().ElementsNoNamespace("mainExe").Single().Value;
        Assert.Equal($"{subfolder}/TestApp.exe", mainExeValue);
        Assert.True(File.Exists(Path.Combine(unzipDir, "lib", "app", subfolder, "TestApp.exe")));
        logger.Info("TEST: v1 nupkg verified");

        // install app
        var setupPath = Path.Combine(releaseDir, $"{id}-win-Setup.exe");
        WindowsTestHelper.RunNoCoverage(
            setupPath,
            ["--silent", "--installto", installDir],
            Environment.GetFolderPath(Environment.SpecialFolder.Desktop),
            logger);

        // check app installed correctly â€” exe should be in current/subfolder/
        var appPath = Path.Combine(installDir, "current", subfolder, "TestApp.exe");
        Assert.True(File.Exists(appPath));
        logger.Info("TEST: v1 installed");

        // check app runs correctly
        var chk1version = WindowsTestHelper.RunCoveredDotnet(appPath, ["version"], installDir, logger);
        Assert.EndsWith(Environment.NewLine + "1.0.0", chk1version);
        var chk1test = WindowsTestHelper.RunCoveredDotnet(appPath, ["test"], installDir, logger);
        Assert.EndsWith(Environment.NewLine + "version 1 test", chk1test);
        logger.Info("TEST: v1 output verified");

        // pack v2 with mainExe in same subfolder
        await WindowsPackTests.PackTestApp(id, "2.0.0", "version 2 test", releaseDir, logger, mainExeSubfolder: subfolder);

        // check can find v2 update
        var chk2check = WindowsTestHelper.RunCoveredDotnet(appPath, ["check", releaseDir], installDir, logger);
        Assert.EndsWith(Environment.NewLine + "update: 2.0.0", chk2check);
        logger.Info("TEST: found v2 update");

        // download and apply update
        WindowsTestHelper.RunCoveredDotnet(appPath, ["download", releaseDir], installDir, logger);
        WindowsTestHelper.RunCoveredDotnet(appPath, ["apply", releaseDir], installDir, logger, exitCode: null);
        TestHelper.WaitUntilApplied(installDir);
        logger.Info("TEST: v2 applied");

        // check v2 is running
        var chk2version = WindowsTestHelper.RunCoveredDotnet(appPath, ["version"], installDir, logger);
        Assert.EndsWith(Environment.NewLine + "2.0.0", chk2version);
        var chk2test = WindowsTestHelper.RunCoveredDotnet(appPath, ["test"], installDir, logger);
        Assert.EndsWith(Environment.NewLine + "version 2 test", chk2test);
        logger.Info("TEST: v2 output verified");

        // uninstall
        var updatePath = Path.Combine(installDir, "Update.exe");
        WindowsTestHelper.RunNoCoverage(updatePath, ["--silent", "--uninstall"], Environment.CurrentDirectory, logger);
        logger.Info("TEST: uninstalled / complete");
    }

    [Fact]
    public void PackBuildsPackageWhichIsInstallable()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");

        using var logger = _output.BuildLoggerFor<WindowsPackTests>();

        using var _1 = TempUtil.GetTempDirectory(out var tmpOutput);
        using var _2 = TempUtil.GetTempDirectory(out var tmpReleaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var tmpInstallDir);

        var exe = "testapp.exe";
        var pdb = Path.ChangeExtension(exe, ".pdb");
        var id = "Test.Squirrel-App";
        var version = "1.0.0";

        PathHelper.CopyRustAssetTo(exe, tmpOutput);
        PathHelper.CopyRustAssetTo(pdb, tmpOutput);

        var options = new WindowsPackOptions {
            EntryExecutableName = exe,
            ReleaseDir = new DirectoryInfo(tmpReleaseDir),
            PackId = id,
            PackVersion = version,
            TargetRuntime = RID.Parse("win-x64"),
            PackDirectory = tmpOutput,
            Shortcuts = "Desktop,StartMenuRoot",
            NoPortable = true
        };

        var runner = WindowsTestHelper.GetPackRunner(logger);
        runner.Run(options).GetAwaiterResult();

        var setupPath1 = Path.Combine(tmpReleaseDir, $"{id}-win-Setup.exe");
        Assert.True(File.Exists(setupPath1));

        WindowsTestHelper.RunNoCoverage(setupPath1, ["--silent", "--installto", tmpInstallDir], Environment.CurrentDirectory, logger);

        var updatePath = Path.Combine(tmpInstallDir, "Update.exe");
        Assert.True(File.Exists(updatePath));

        var appPath = Path.Combine(tmpInstallDir, "current", "testapp.exe");
        Assert.True(File.Exists(appPath));

        var argsPath = Path.Combine(tmpInstallDir, "current", "args.txt");
        Assert.True(File.Exists(argsPath));
        var argsContent = TestHelper.ReadAllTextShared(argsPath).Trim();
        Assert.Equal("--veloapp-install 1.0.0", argsContent);

        void CheckShortcut(string path)
        {
            Assert.True(File.Exists(path));
            var lnk = new ShellLink(path);
            Assert.Equal(Path.Combine(tmpInstallDir, "current"), lnk.WorkingDirectory);
            Assert.Equal(appPath, lnk.Target);
        }

        var startLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.StartMenu), "Programs", id + ".lnk");
        var desktopLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Desktop), id + ".lnk");
        CheckShortcut(startLnk);
        CheckShortcut(desktopLnk);

        // check registry exists
        string installDate = null;
        string uninstallRegSubKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall";
        using (var key = RegistryKey.OpenBaseKey(RegistryHive.CurrentUser, RegistryView.Default)
                   .CreateSubKey(uninstallRegSubKey + "\\" + id, RegistryKeyPermissionCheck.ReadWriteSubTree)) {
            installDate = key.GetValue("InstallDate") as string;
        }

        var date = DateTime.Now.ToString("yyyyMMdd", CultureInfo.InvariantCulture);
        Assert.Equal(date, installDate.Trim('\0'));

        var uninstOutput = WindowsTestHelper.RunNoCoverage(updatePath, ["--silent", "--uninstall"], Environment.CurrentDirectory, logger);
        Assert.EndsWith(Environment.NewLine + "Y", uninstOutput); // this checks that the self-delete succeeded

        Assert.False(File.Exists(startLnk));
        Assert.False(File.Exists(desktopLnk));
        Assert.False(File.Exists(appPath));

        using var key2 = RegistryKey.OpenBaseKey(RegistryHive.CurrentUser, RegistryView.Default)
            .OpenSubKey(uninstallRegSubKey + "\\" + id, RegistryKeyPermissionCheck.ReadSubTree);
        Assert.Null(key2);
    }

    [Fact]
    public async Task TestAppHooks()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = _output.BuildLoggerFor<WindowsPackTests>();
        using var _1 = TempUtil.GetTempDirectory(out var releaseDir);
        using var _2 = TempUtil.GetTempDirectory(out var installDir);
        string id = "SquirrelHookTest";
        var appPath = Path.Combine(installDir, "current", "TestApp.exe");

        // pack v1
        await WindowsPackTests.PackTestApp(id, "1.0.0", "version 1 test", releaseDir, logger);

        // install app
        var setupPath1 = Path.Combine(releaseDir, $"{id}-win-Setup.exe");
        WindowsTestHelper.RunNoCoverage(
            setupPath1,
            ["--installto", installDir],
            Environment.GetFolderPath(Environment.SpecialFolder.Desktop),
            logger);

        var argsPath = Path.Combine(installDir, "args.txt");
        Assert.True(File.Exists(argsPath));
        string contents = TestHelper.ReadAllTextShared(argsPath).Trim();
        Assert.Equal("OnAfterInstallFastCallback: --veloapp-install 1.0.0", contents);

        var firstRun = Path.Combine(installDir, "firstrun");
        Assert.True(File.Exists(argsPath));
        Assert.Equal("OnFirstRun: 1.0.0", TestHelper.ReadAllTextShared(firstRun).Trim());

        // pack v2
        await WindowsPackTests.PackTestApp(id, "2.0.0", "version 2 test", releaseDir, logger);

        // install v2
        WindowsTestHelper.RunCoveredDotnet(appPath, ["download", releaseDir], installDir, logger);
        WindowsTestHelper.RunCoveredDotnet(appPath, ["apply", releaseDir], installDir, logger, exitCode: null);

        // update.exe runs the hooks and relaunches the app in a separate process; the restarted
        // file is written last, so poll until the full end state is observable
        var restartedPath = Path.Combine(installDir, "restarted");
        TestHelper.WaitUntil(() => {
            Assert.Contains("--veloapp-obsolete 1.0.0", TestHelper.ReadAllTextShared(argsPath).Trim());
            Assert.Contains("--veloapp-updated 2.0.0", TestHelper.ReadAllTextShared(argsPath).Trim());
            Assert.True(File.Exists(restartedPath));
            Assert.Equal("OnRestarted: 2.0.0,test,args !!", TestHelper.ReadAllTextShared(restartedPath).Trim());
        });

        var logFile = TestHelper.GetUpdaterLogPath(id);
        logger.Info("TEST: update log output - " + Environment.NewLine + WindowsTestHelper.ReadFileWithRetry(logFile, logger));

        var updatePath = Path.Combine(installDir, "Update.exe");
        WindowsTestHelper.RunNoCoverage(updatePath, ["--silent", "--uninstall"], Environment.CurrentDirectory, logger);
    }
}

// Migration from legacy Squirrel/Clowd/old-Velopack installs.
[SupportedOSPlatform("windows")]
public class WindowsLegacyMigrationTests
{
    private readonly ITestOutputHelper _output;

    public WindowsLegacyMigrationTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Theory]
    [InlineData("LegacyTestApp-ClowdV2-Setup.exe", "app-1.0.0")]
    [InlineData("LegacyTestApp-SquirrelWinV2-Setup.exe", "app-1.0.0")]
    public async Task LegacyAppCanMigrateUsingCli(string fixture, string origDirName)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = _output.BuildLoggerFor<WindowsPackTests>();

        var rootDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LegacyTestApp");
        if (Directory.Exists(rootDir)) {
            IoUtil.Retry(() => IoUtil.DeleteFileOrDirectoryHard(rootDir), 10, 1000);
        }

        var setup = PathHelper.GetFixture(fixture);
        // The 0.0.84-era setup.exe predates app.manifest declaring asInvoker, so Win11 24H2+ UAC
        // installer detection would demand elevation for it; RunAsInvoker disables that heuristic
        // (a no-op for the fixtures that already declare asInvoker).
        var setupPsi = new ProcessStartInfo(setup) { UseShellExecute = false };
        setupPsi.Environment["__COMPAT_LAYER"] = "RunAsInvoker";
        var p = Process.Start(setupPsi);
        p!.WaitForExit();

        var currentDir = Path.Combine(rootDir, origDirName);
        var appExe = Path.Combine(currentDir, "LegacyTestApp.exe");
        var stubExe = Path.Combine(rootDir, "LegacyTestApp.exe");
        var updateExe = Path.Combine(rootDir, "Update.exe");

        var assertAppExe = appExe;
        IoUtil.Retry(
            () => {
                Assert.True(File.Exists(assertAppExe));
                Assert.True(File.Exists(updateExe));
            },
            retries: 10,
            retryDelay: 1000);

        using var _1 = TempUtil.GetTempDirectory(out var releaseDir);
        await WindowsPackTests.PackTestApp("LegacyTestApp", "2.0.0", "hello!", releaseDir, logger, assemblyNameOverride: "LegacyTestApp");

        WindowsTestHelper.RunNoCoverage(updateExe, ["--update", releaseDir], currentDir, logger, exitCode: 0);
        Thread.Sleep(2000); // update.exe does a self update after

        WindowsTestHelper.RunNoCoverage(stubExe, [], currentDir, logger, exitCode: 0);

        // update.exe performs the migration in a separate process; the "restarted" file (written by
        // the app when it detects the squirrel restart) is the last observable step, so poll for
        // the full end state instead of sleeping a fixed amount
        TestHelper.WaitUntil(
            () => {
                if (origDirName != "current") {
                    Assert.False(Directory.Exists(Path.Combine(rootDir, origDirName)));
                }

                Assert.True(Directory.Exists(Path.Combine(rootDir, "current")));
                Assert.True(File.Exists(Path.Combine(rootDir, "current", "LegacyTestApp.exe")));
                Assert.False(Directory.EnumerateDirectories(rootDir, "app-*").Any());
                Assert.False(Directory.Exists(Path.Combine(rootDir, "staging")));
                Assert.True(File.Exists(Path.Combine(rootDir, "restarted")));
            },
            timeoutMs: 60_000);
        currentDir = Path.Combine(rootDir, "current");
        appExe = Path.Combine(currentDir, "LegacyTestApp.exe");

        string logContents = WindowsTestHelper.ReadFileWithRetry(TestHelper.GetUpdaterLogPath("LegacyTestApp"), logger);
        logger.Info("Velopack.log:" + Environment.NewLine + logContents);

        var chk3version = WindowsTestHelper.RunNoCoverage(appExe, ["version"], currentDir, logger);
        Assert.EndsWith(Environment.NewLine + "2.0.0", chk3version);
    }

    [Theory]
    [InlineData("LegacyTestApp-ClowdV2-Setup.exe", "app-1.0.0", "LegacyTestApp.exe")]
    [InlineData("LegacyTestApp-ClowdV3-Setup.exe", "current", "LegacyTestApp.exe")]
    [InlineData("LegacyTestApp-SquirrelWinV2-Setup.exe", "app-1.0.0", "LegacyTestApp.exe")]
    [InlineData("LegacyTestApp-Velopack0084-Setup.exe", "current", "LegacyTestApp.exe")]
    [InlineData("LegacyTestApp-Velopack1298-Setup.exe", "current", "TestApp.exe")]
    public void LegacyAppCanMigrate(string fixture, string origDirName, string initialExeName)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = _output.BuildLoggerFor<WindowsPackTests>();

        var rootDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LegacyTestApp");
        if (Directory.Exists(rootDir)) {
            IoUtil.Retry(() => IoUtil.DeleteFileOrDirectoryHard(rootDir), 10, 1000);
        }

        var setup = PathHelper.GetFixture(fixture);
        // The 0.0.84-era setup.exe predates app.manifest declaring asInvoker, so Win11 24H2+ UAC
        // installer detection would demand elevation for it; RunAsInvoker disables that heuristic
        // (a no-op for the fixtures that already declare asInvoker).
        var setupPsi = new ProcessStartInfo(setup) { UseShellExecute = false };
        setupPsi.Environment["__COMPAT_LAYER"] = "RunAsInvoker";
        var p = Process.Start(setupPsi);
        p!.WaitForExit();

        var currentDir = Path.Combine(rootDir, origDirName);
        var appExe = Path.Combine(currentDir, initialExeName);
        var updateExe = Path.Combine(rootDir, "Update.exe");

        var assertAppExe = appExe;
        IoUtil.Retry(
            () => {
                Assert.True(File.Exists(assertAppExe));
                Assert.True(File.Exists(updateExe));
            },
            retries: 10,
            retryDelay: 1000);

        // Setup has started the app. The one with 0.0.84 applies a package by itself when it finds one at its start, with
        // the updater that is there at that moment, so it has to end before the download begins.
        TestHelper.WaitUntil(() => File.Open(appExe, FileMode.Open, FileAccess.ReadWrite, FileShare.None).Dispose());

        using var app = new InstalledTestApp("LegacyTestApp", InstalledTestApp.CSharp, ["2.0.0", "3.0.0"], logger, installDir: rootDir);
        app.Publish(["2.0.0"], realChecksums: true);
        WindowsTestHelper.RunNoCoverage(appExe, ["download", app.FeedDir], currentDir, logger, exitCode: 0);
        WindowsTestHelper.RunNoCoverage(appExe, ["apply", app.FeedDir], currentDir, logger, exitCode: null);

        // update.exe performs the migration in a separate process; the "restarted" file (written by
        // the app when it detects the squirrel restart) is the last observable step, so poll for
        // the full end state instead of sleeping a fixed amount
        app.WithUpdaterLog(() => TestHelper.WaitUntil(
            () => {
                if (origDirName != "current") {
                    Assert.False(Directory.Exists(Path.Combine(rootDir, origDirName)));
                }

                Assert.True(Directory.Exists(Path.Combine(rootDir, "current")));
                Assert.True(File.Exists(Path.Combine(rootDir, "current", "TestApp.exe")));
                Assert.False(Directory.EnumerateDirectories(rootDir, "app-*").Any());
                Assert.False(Directory.Exists(Path.Combine(rootDir, "staging")));
                Assert.True(File.Exists(Path.Combine(rootDir, "restarted")));
            },
            timeoutMs: 60_000));

        var logPath = TestHelper.GetUpdaterLogPath("LegacyTestApp");
        string logContents = WindowsTestHelper.ReadFileWithRetry(logPath, logger);
        logger.Info("Velopack.log:" + Environment.NewLine + logContents);
        app.AssertUpdatedTo("2.0.0");
        app.AssertNothingLeft();

        // the next update is made by the new library, from ranges
        app.Publish(["3.0.0"]);
        app.Update("3.0.0");
        app.AssertNothingLeft();
    }

    /// <summary>
    /// An app that was built with the 0.0.1298 library, but packed by this vpk and installed by this Setup: no package
    /// is kept beside it, and its library downloads whole packages and has them applied by the apply command.
    /// </summary>
    [Fact]
    public void AppBuiltWithOldLibraryUpdatesTwiceAfterInstallByNewSetup()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = _output.BuildLoggerFor<WindowsPackTests>();

        // the files of such an app come out of the install that its own Setup makes
        var legacyRoot = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LegacyTestApp");
        if (Directory.Exists(legacyRoot)) {
            IoUtil.Retry(() => IoUtil.DeleteFileOrDirectoryHard(legacyRoot), 10, 1000);
        }

        var setupPsi = new ProcessStartInfo(PathHelper.GetFixture("LegacyTestApp-Velopack1298-Setup.exe")) { UseShellExecute = false };
        setupPsi.ArgumentList.Add("--silent");
        setupPsi.Environment["__COMPAT_LAYER"] = "RunAsInvoker";
        Process.Start(setupPsi)!.WaitForExit();
        var legacyCurrent = Path.Combine(legacyRoot, "current");
        IoUtil.Retry(() => Assert.True(File.Exists(Path.Combine(legacyCurrent, "TestApp.exe"))), retries: 10, retryDelay: 1000);

        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        using var _2 = TempUtil.GetTempDirectory(out var releaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var installDir);
        Velopack.Packaging.FileUtil.CopyDirectoryContents(legacyCurrent, packDir);
        File.Delete(Path.Combine(packDir, "sq.version"));

        const string id = "OldLibraryNewSetup";
        void Pack(string version)
        {
            var options = new WindowsPackOptions {
                EntryExecutableName = "TestApp.exe",
                ReleaseDir = new DirectoryInfo(releaseDir),
                PackId = id,
                PackVersion = version,
                TargetRuntime = RID.Parse("win-x64"),
                PackDirectory = packDir,
                NoPortable = true,
            };
            WindowsTestHelper.GetPackRunner(logger).Run(options).GetAwaiterResult();
        }

        Pack("1.0.0");
        WindowsTestHelper.RunNoCoverage(
            Path.Combine(releaseDir, $"{id}-win-Setup.exe"),
            ["--silent", "--installto", installDir],
            Environment.CurrentDirectory,
            logger);
        var appExe = Path.Combine(installDir, "current", "TestApp.exe");
        var updateExe = Path.Combine(installDir, "Update.exe");
        Assert.True(File.Exists(appExe));
        Assert.Empty(Directory.GetFiles(installDir, "*.nupkg", SearchOption.AllDirectories));

        foreach (var version in new[] { "2.0.0", "3.0.0" }) {
            Pack(version);
            WindowsTestHelper.RunNoCoverage(appExe, ["download", releaseDir], installDir, logger, exitCode: 0);
            WindowsTestHelper.RunNoCoverage(appExe, ["apply", releaseDir], installDir, logger, exitCode: null);

            // update.exe swaps the app in a separate process; poll until the new version is live
            var manifest = Path.Combine(installDir, "current", "sq.version");
            TestHelper.WaitUntil(
                () => Assert.Contains($"<version>{version}</version>", TestHelper.ReadAllTextShared(manifest)),
                timeoutMs: 60_000,
                pollDelayMs: 1000);
            // it cleans up after it has started the app again, and the next download replaces it: wait until it has ended
            TestHelper.WaitUntil(() => File.Open(updateExe, FileMode.Open, FileAccess.ReadWrite, FileShare.None).Dispose());
            Assert.Empty(Directory.GetDirectories(installDir, ".velopack-*"));
            logger.Info($"TEST: updated to {version}");
        }

        WindowsTestHelper.RunNoCoverage(updateExe, ["--silent", "--uninstall"], Environment.CurrentDirectory, logger);
    }
}

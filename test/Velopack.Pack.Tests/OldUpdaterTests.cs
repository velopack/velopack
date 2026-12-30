#nullable enable
using System.Diagnostics;
using System.IO.Compression;
using Velopack.Core;
using Velopack.Locators;
using Velopack.Packaging.Windows;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Pack.Tests;

/// <summary> An app whose library is newer than the updater that was packed with it. </summary>
public class OldUpdaterTests
{
    private readonly ITestOutputHelper _output;

    public OldUpdaterTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public void AppWithNewLibraryAndOldUpdaterIsUpdated()
    {
        using var logger = _output.BuildLoggerFor<OldUpdaterTests>();
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var _2 = TempUtil.GetTempDirectory(out var releaseDir);
        const string id = "NewLibraryOldUpdater";
        TestApp.PackTestApp(id, "2.0.0", "version 2 test", releaseDir, logger);

        // on Linux the updater is in the mounted image, which is not what is replaced
        var (root, contentDir, updater) = VelopackRuntimeInfo.SystemOs switch {
            RuntimeOs.Windows => (Path.Combine(dir, id), Path.Combine(dir, id, "current"), Path.Combine(dir, id, "Update.exe")),
            RuntimeOs.OSX => (Path.Combine(dir, id + ".app"), Path.Combine(dir, id + ".app", "Contents", "MacOS"), null),
            _ => (Path.Combine(dir, id + ".AppImage"), Path.Combine(dir, "usr", "bin"), null),
        };
        updater ??= Path.Combine(contentDir, VelopackRuntimeInfo.IsOSX ? "UpdateMac" : "UpdateNix");
        Directory.CreateDirectory(contentDir);
        ExtractOldUpdater(updater, dir);
        var manifest = Path.Combine(contentDir, "sq.version");
        File.WriteAllText(manifest, $"<package><metadata><id>{id}</id><version>1.0.0</version><mainExe>TestApp</mainExe></metadata></package>");
        if (VelopackRuntimeInfo.IsLinux) File.WriteAllText(root, "version 1");

        var store = Path.Combine(dir, "store");
        var locator = new TestVelopackLocator(id, "1.0.0", store, contentDir, root, updater, null, logger.ToVelopackLogger());
        var um = new UpdateManager(releaseDir, null, locator);
        um.DownloadUpdates(um.CheckForUpdates()!);
        Assert.Equal("2.0.0", um.UpdatePendingRestart?.Version.ToString());
        Assert.False(Directory.Exists(Path.Combine(store, "updates")));

        // the updater of Linux gets it from the app that runs from an AppImage
        if (VelopackRuntimeInfo.IsLinux) Environment.SetEnvironmentVariable("APPIMAGE", root);
        try {
            um.WaitExitThenApplyUpdates(null, silent: true, restart: false);
        } finally {
            if (VelopackRuntimeInfo.IsLinux) Environment.SetEnvironmentVariable("APPIMAGE", null);
        }

        TestHelper.WaitUntil(
            () => {
                if (VelopackRuntimeInfo.IsLinux) {
                    Assert.True(new FileInfo(root).Length > 1_000_000);
                } else {
                    Assert.Contains("<version>2.0.0</version>", File.ReadAllText(manifest));
                }
            },
            timeoutMs: 60_000);
        if (VelopackRuntimeInfo.IsWindows) {
            WindowsTestHelper.RunNoCoverage(updater, ["--silent", "--uninstall"], Environment.CurrentDirectory, logger);
        }
    }

    /// <summary> Takes the updater of version 0.0.1298 out of the fixture for this OS. </summary>
    private static void ExtractOldUpdater(string path, string workDir)
    {
        if (VelopackRuntimeInfo.IsWindows) {
            var setup = PathHelper.GetFixture("LegacyTestApp-Velopack1298-Setup.exe");
            Assert.True(SetupBundle.IsBundle(setup, out var offset, out var length));
            using var zip = new ZipArchive(new MemoryStream(File.ReadAllBytes(setup), (int) offset, (int) length));
            zip.GetEntry("lib/app/Squirrel.exe")!.ExtractToFile(path);
        } else if (VelopackRuntimeInfo.IsOSX) {
            using var zip = ZipFile.OpenRead(PathHelper.GetFixture("LegacyTestApp-Velopack1298-osx-Portable.zip"));
            zip.Entries.Single(entry => entry.FullName.EndsWith("Contents/MacOS/UpdateMac")).ExtractToFile(path);
            Chmod.ChmodFileAsExecutable(path);
        } else {
            var image = Path.Combine(workDir, "old.AppImage");
            PathHelper.CopyExecutable(PathHelper.GetFixture("LegacyTestApp-Velopack1298-linux.AppImage"), image);
            Process.Start(new ProcessStartInfo(image, "--appimage-extract usr/bin/UpdateNix") { WorkingDirectory = workDir })!.WaitForExit();
            File.Move(Path.Combine(workDir, "squashfs-root", "usr", "bin", "UpdateNix"), path);
        }
    }
}

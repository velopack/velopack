#nullable enable
using System.IO.Compression;
using Neovolve.Logging.Xunit;
using Velopack.Packaging.Unix.Commands;
using Velopack.Util;
using Velopack.Vpk;
using Velopack.Vpk.Logging;
using static Velopack.Packaging.Tests.Osx.OsxTestUtil;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>vpk [osx] pack as a whole, on every OS.</summary>
public class OsxPackTests(ITestOutputHelper output)
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PacksAnAppWhichWasPackedBefore(bool withOtherLinks)
    {
        using var logger = output.BuildLoggerFor<OsxPackTests>();
        string program;
        try {
            program = HelperFile.GetUpdatePath(RID.Parse("osx-arm64"), logger);
        } catch (Exception ex) when (!PathHelper.IsCI) {
            Assert.Skip(ex.Message);
            return;
        }

        using var _ = TempUtil.GetTempDirectory(out var dir);
        var app = Path.Combine(dir, "MyApp.app");
        var macos = Directory.CreateDirectory(Path.Combine(app, "Contents", "MacOS")).FullName;
        var resources = Directory.CreateDirectory(Path.Combine(app, "Contents", "Resources")).FullName;
        File.WriteAllText(
            Path.Combine(app, "Contents", "Info.plist"),
            """
            <plist version="1.0"><dict><key>CFBundleExecutable</key><string>MyApp</string>
            <key>CFBundleIdentifier</key><string>com.velopack.myapp</string></dict></plist>
            """);
        File.Copy(program, Path.Combine(macos, "MyApp"));
        File.WriteAllText(Path.Combine(macos, "MyApp.dll"), "managed code");

        if (withOtherLinks) {
            // vpk must replace these links, not write to what they point to
            FileUtil.CreateRelativeSymlink(Path.Combine(macos, "UpdateMac"), Path.Combine(macos, "MyApp.dll"));
            FileUtil.CreateRelativeSymlink(Path.Combine(resources, "sq.version"), Path.Combine(macos, "MyApp.dll"));
        } else {
            // what an earlier pack adds
            File.Copy(program, Path.Combine(macos, "UpdateMac"));
            File.WriteAllText(Path.Combine(resources, "sq.version"), "stale");
        }

        FileUtil.CreateRelativeSymlink(Path.Combine(macos, "sq.version"), Path.Combine(resources, "sq.version"));
        var inputManifest = File.ReadAllText(Path.Combine(resources, "sq.version"));

        var options = new OsxPackOptions {
            PackId = "MyApp",
            PackVersion = "2.0.0",
            PackDirectory = app,
            EntryExecutableName = "MyApp",
            TargetRuntime = RID.Parse("osx-arm64"),
            ReleaseDir = new DirectoryInfo(Path.Combine(dir, "releases")),
            NoInst = true,
        };
        await new OsxPackCommandRunner(logger, new BasicConsole(logger, new VelopackDefaults(false))).Run(options);

        using var zip = ZipFile.OpenRead(Directory.GetFiles(options.ReleaseDir.FullName, "*-Portable.zip").Single());
        var manifest = zip.GetEntry("MyApp.app/Contents/MacOS/sq.version")!;
        var resourcesManifest = zip.GetEntry("MyApp.app/Contents/Resources/sq.version");
        if (OperatingSystem.IsMacOS()) {
            // codesign cannot sign it in Contents/MacOS without extended attributes
            Assert.Equal(S_IFLNK, UnixModeOf(manifest) & S_IFMT);
            Assert.Equal("../Resources/sq.version", ReadText(manifest));
            manifest = resourcesManifest!;
        } else {
            Assert.Null(resourcesManifest);
        }

        Assert.Equal(S_IFREG, UnixModeOf(manifest) & S_IFMT);
        Assert.Contains("<version>2.0.0</version>", ReadText(manifest));
        Assert.Equal(S_IFREG, UnixModeOf(zip.GetEntry("MyApp.app/Contents/MacOS/UpdateMac")!) & S_IFMT);

        // the .NET host looks for the managed code next to the executable, so it must not become a link
        var dll = zip.GetEntry("MyApp.app/Contents/MacOS/MyApp.dll")!;
        Assert.Equal(S_IFREG, UnixModeOf(dll) & S_IFMT);
        Assert.Equal("managed code", ReadText(dll));
        Assert.Equal(inputManifest, File.ReadAllText(Path.Combine(resources, "sq.version"))); // the input is left alone
    }
}

using System.IO.Compression;
using System.Text.Json;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Deployment.Tests;

/// <summary>
/// The absolute paths describing an installed app, in the neutral shape consumed by
/// every language's <c>VelopackLocatorConfig</c> (see <c>src/lib-rust/src/locator.rs</c>).
/// <c>PackagesDir</c> is the directory where the library keeps the state of the updates.
/// </summary>
public sealed record LocatorSpec(
    string RootAppDir,
    string UpdateExePath,
    string PackagesDir,
    string ManifestPath,
    string CurrentBinaryDir,
    bool IsPortable)
{
    /// <summary> Serialises to the PascalCase JSON object accepted by the cross-language harness protocol. </summary>
    public string ToJson()
    {
        return JsonSerializer.Serialize(new {
            RootAppDir,
            UpdateExePath,
            PackagesDir,
            ManifestPath,
            CurrentBinaryDir,
            IsPortable,
        });
    }
}

/// <summary>
/// A once-per-process fixture that packs a two-version <c>SourceTestApp</c> feed (1.0.0 installed,
/// 2.0.0 available) on the <c>stable</c> channel and can install version 1.0.0 into a temporary
/// folder, with the update binary of this build. Used by every source test across all client
/// languages.
/// </summary>
public sealed class InstalledAppFixture
{
    /// <summary> The app id packed by this fixture. </summary>
    public const string AppId = "SourceTestApp";

    /// <summary> The channel the feed is packed on. </summary>
    public const string Channel = "stable";

    /// <summary> The version that is installed. </summary>
    public const string InstalledVersion = "1.0.0";

    /// <summary> The version available in the feed as an update. </summary>
    public const string LatestVersion = "2.0.0";

    /// <summary> The release directory containing releases.stable.json and the packed nupkgs. </summary>
    public string FeedDir { get; }

    /// <summary>
    /// A copy of <see cref="FeedDir"/> whose feed has checksums that no package has. The whole package of an
    /// update from it is refused, so an update that gets ready was downloaded in ranges.
    /// </summary>
    public string RangedFeedDir { get; }

    private static readonly object _gate = new();
    private static InstalledAppFixture? _instance;

    /// <summary>
    /// Returns the process-wide fixture, packing the feed once on first use (deleting and recreating
    /// the cache dir). The first caller's <paramref name="log"/> captures the pack output.
    /// </summary>
    public static InstalledAppFixture GetOrCreate(ILogger log)
    {
        if (_instance != null)
            return _instance;
        lock (_gate) {
            _instance ??= new InstalledAppFixture(log);
            return _instance;
        }
    }

    private InstalledAppFixture(ILogger log)
    {
        FeedDir = PathHelper.GetTestRootPath("Velopack.Deployment.Tests", "obj", "sourcetest-feed");
        if (Directory.Exists(FeedDir))
            Directory.Delete(FeedDir, true);
        Directory.CreateDirectory(FeedDir);

        log.LogInformation("Packing {AppId} feed ({Installed} + {Latest}) into {FeedDir}", AppId, InstalledVersion, LatestVersion, FeedDir);
        TestApp.PackTestApp(AppId, InstalledVersion, "source-1", FeedDir, log, channel: Channel);
        TestApp.PackTestApp(AppId, LatestVersion, "source-2", FeedDir, log, channel: Channel);

        RangedFeedDir = FeedDir + "-ranged";
        if (Directory.Exists(RangedFeedDir))
            Directory.Delete(RangedFeedDir, true);
        Directory.CreateDirectory(RangedFeedDir);
        foreach (var file in Directory.GetFiles(FeedDir)) {
            File.Copy(file, Path.Combine(RangedFeedDir, Path.GetFileName(file)));
        }
        ReleaseFeedHelper.CorruptFullAssetChecksums(RangedFeedDir, Channel, requireChunkIndex: true);
    }

    /// <summary> The absolute path of the full nupkg for the given version in <see cref="FeedDir"/>. </summary>
    public string FullNupkgPath(string version) => Path.Combine(FeedDir, $"{AppId}-{version}-{Channel}-full.nupkg");

    /// <summary>
    /// Installs version 1.0.0 from its package into a fresh temporary folder, in the layout of this OS and
    /// with an empty directory for the state of the updates, and returns its absolute paths. The caller
    /// deletes <paramref name="tempDir"/>.
    /// </summary>
    public LocatorSpec CreateInstalledLayout(out string tempDir)
    {
        tempDir = Path.Combine(Path.GetTempPath(), "velopack-sourcetest-install-" + Guid.NewGuid().ToString("N"));
        var storeDir = Path.Combine(tempDir, "store");
        Directory.CreateDirectory(storeDir);
        var packageDir = Path.Combine(tempDir, "package");
        ZipFile.ExtractToDirectory(FullNupkgPath(InstalledVersion), packageDir);
        foreach (var entry in Directory.GetFiles(packageDir, "*" + EasyZip.SYMLINK_EXT, SearchOption.AllDirectories)) {
            File.CreateSymbolicLink(entry[..^EasyZip.SYMLINK_EXT.Length], File.ReadAllText(entry));
            File.Delete(entry);
        }

        var appDir = Path.Combine(packageDir, "lib", "app");

        if (OperatingSystem.IsWindows()) {
            var rootDir = Path.Combine(tempDir, AppId);
            var currentDir = Path.Combine(rootDir, "current");
            Directory.CreateDirectory(rootDir);
            Directory.Move(appDir, currentDir);
            var updateExe = Path.Combine(rootDir, "Update.exe");
            File.Move(Path.Combine(currentDir, "Squirrel.exe"), updateExe);
            return new LocatorSpec(rootDir, updateExe, storeDir, Path.Combine(currentDir, "sq.version"), currentDir, IsPortable: true);
        }

        if (OperatingSystem.IsMacOS()) {
            var bundleDir = Path.Combine(tempDir, AppId + ".app");
            Directory.Move(appDir, bundleDir);
            var binDir = Path.Combine(bundleDir, "Contents", "MacOS");
            var updateMac = Path.Combine(binDir, "UpdateMac");
            MakeExecutable(updateMac);
            return new LocatorSpec(bundleDir, updateMac, storeDir, Path.Combine(binDir, "sq.version"), binDir, IsPortable: true);
        }

        var appImage = Path.Combine(tempDir, AppId + ".AppImage");
        File.Move(Directory.GetFiles(appDir, "*.AppImage").Single(), appImage);
        MakeExecutable(appImage);
        // The update binary of an AppImage runs from where the image is mounted, with the manifest beside it.
        // Nothing mounts the image here, so both are put into a folder with the same name.
        var mountedBinDir = Path.Combine(tempDir, "mount", "usr", "bin");
        Directory.CreateDirectory(mountedBinDir);
        var updateNix = Path.Combine(mountedBinDir, "UpdateNix");
        PathHelper.CopyUpdateTo(updateNix);
        var manifestPath = Path.Combine(mountedBinDir, "sq.version");
        File.Copy(Directory.GetFiles(packageDir, "*.nuspec").Single(), manifestPath);
        return new LocatorSpec(appImage, updateNix, storeDir, manifestPath, mountedBinDir, IsPortable: true);
    }

    private static void MakeExecutable(string path)
    {
        if (!OperatingSystem.IsWindows())
            File.SetUnixFileMode(path, File.GetUnixFileMode(path) | UnixFileMode.UserExecute | UnixFileMode.GroupExecute | UnixFileMode.OtherExecute);
    }

    /// <summary>
    /// The C# equivalent of the installed layout as a <see cref="TestVelopackLocator"/> for
    /// the in-process csharp source rows.
    /// </summary>
    public TestVelopackLocator CreateCSharpLocator(out string tempDir, IVelopackLogger? logger = null)
    {
        var spec = CreateInstalledLayout(out tempDir);
        return new TestVelopackLocator(
            AppId,
            InstalledVersion,
            spec.PackagesDir,
            appDir: spec.CurrentBinaryDir,
            rootDir: spec.RootAppDir,
            updateExe: spec.UpdateExePath,
            channel: Channel,
            logger: logger);
    }
}

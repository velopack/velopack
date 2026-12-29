#nullable enable
using System.IO.Compression;
using Velopack.Core;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Sources;
using Velopack.Util;

namespace Velopack.Tests.Staging;

/// <summary>
/// An app in the layout of this OS with the real updater, and an update for it: the packed <c>ChunkTestApp</c> fixture, of
/// whose largest file the installed app has all but the beginning. Build the updater with <c>cargo build</c> first.
/// </summary>
internal sealed class InstalledApp : IDisposable
{
    public const string AppId = "ChunkTestApp";

    // the debug build of the updater is large, and on Linux it is not a part of what is installed
    private static readonly Lazy<string> SharedLinuxDir = new(() => {
        TempUtil.GetTempDirectory(out var dir);
        var bin = Directory.CreateDirectory(Path.Combine(dir, "usr", "bin")).FullName;
        CopyUpdater(Path.Combine(bin, "UpdateNix"));
        File.WriteAllText(Path.Combine(bin, CoreUtil.SpecVersionFileName), Manifest);
        return bin;
    });

    private readonly IDisposable _tempDir;
    private readonly List<int> _progress = new();

    /// <summary> The folder that everything is in. </summary>
    public string Dir { get; }

    public string Root { get; }

    public string Store { get; }

    /// <summary> The update as the feed has it. The checksums of the package are wrong, so only its parts can be used. </summary>
    public VelopackAsset RangedAsset => Asset with { SHA1 = new string('0', 40), SHA256 = new string('0', 64) };

    public VelopackAsset Asset { get; }

    public byte[] Package { get; }

    public RecordingLocator Locator { get; }

    /// <summary> The waits before something was tried again, none of which took any time. </summary>
    public List<TimeSpan> Waits { get; } = new();

    public InstalledApp(ITestOutputHelper output)
    {
        _tempDir = TempUtil.GetTempDirectory(out var dir);
        Dir = dir;
        Store = Path.Combine(dir, "store");

        var (os, largeFile, rootName) = VelopackRuntimeInfo.SystemOs switch {
            RuntimeOs.Windows => ("win", "data/large.bin", AppId),
            RuntimeOs.OSX => ("osx", "Contents/MacOS/ChunkTestApp", AppId + ".app"),
            _ => ("linux", "ChunkTestApp.AppImage", AppId + ".AppImage"),
        };
        var nupkg = PathHelper.GetFixture("delta-v2", $"{AppId}-1.0.0-{os}-full.nupkg");
        Asset = VelopackAsset.FromNupkgGenerateChecksumAsync(nupkg).GetAwaiterResult();
        Package = File.ReadAllBytes(nupkg);
        Root = Path.Combine(dir, rootName);

        var (appDir, updateExe) = VelopackRuntimeInfo.SystemOs switch {
            RuntimeOs.Windows => (Path.Combine(Root, "current"), Path.Combine(Root, "Update.exe")),
            RuntimeOs.OSX => (Path.Combine(Root, "Contents", "MacOS"), Path.Combine(Root, "Contents", "MacOS", "UpdateMac")),
            _ => (SharedLinuxDir.Value, Path.Combine(SharedLinuxDir.Value, "UpdateNix")),
        };
        Directory.CreateDirectory(appDir);
        if (VelopackRuntimeInfo.IsOSX) {
            // vpk makes the manifest a link
            var resources = Directory.CreateDirectory(Path.Combine(Root, "Contents", "Resources")).FullName;
            File.WriteAllText(Path.Combine(resources, CoreUtil.SpecVersionFileName), Manifest);
            File.CreateSymbolicLink(Path.Combine(appDir, CoreUtil.SpecVersionFileName), "../Resources/" + CoreUtil.SpecVersionFileName);
        } else if (VelopackRuntimeInfo.IsWindows) {
            File.WriteAllText(Path.Combine(appDir, CoreUtil.SpecVersionFileName), Manifest);
        }

        if (!VelopackRuntimeInfo.IsLinux) CopyUpdater(updateExe);
        var large = ReadPackageFile(largeFile);
        Array.Clear(large, 0, 1000);
        var installedPath = VelopackRuntimeInfo.IsLinux ? Root : Path.Combine(VelopackRuntimeInfo.IsOSX ? Root : appDir, largeFile);
        Directory.CreateDirectory(Path.GetDirectoryName(installedPath)!);
        File.WriteAllBytes(installedPath, large);

        var log = output.BuildLoggerFor<InstalledApp>().ToVelopackLogger();
        Locator = new RecordingLocator(Store, appDir, Root, updateExe, log);
    }

    private static string Manifest =>
        $"<package><metadata><id>{AppId}</id><version>0.9.0</version><mainExe>{AppId}</mainExe></metadata></package>";

    private static void CopyUpdater(string path)
    {
        string[] names = VelopackRuntimeInfo.SystemOs switch {
            RuntimeOs.Windows => ["update.exe"],
            RuntimeOs.OSX => ["update", "UpdateMac"],
            _ => ["update", $"UpdateNix_{VelopackRuntimeInfo.SystemArch}"],
        };
        var built = names.Select(name => PathHelper.GetRustAsset(name)).FirstOrDefault(File.Exists)
            ?? throw new FileNotFoundException("The updater was not built. Run 'cargo build' (on Windows with '--features windows') first.");
        File.Copy(built, path);
        if (!VelopackRuntimeInfo.IsWindows) Chmod.ChmodFileAsExecutable(path);
    }

    private byte[] ReadPackageFile(string path)
    {
        using var zip = new ZipArchive(new MemoryStream(Package));
        using var stream = zip.GetEntry("lib/app/" + path)!.Open();
        var ms = new MemoryStream();
        stream.CopyTo(ms);
        return ms.ToArray();
    }

    public UpdateManager CreateManager(IUpdateSource source, UpdateOptions? options = null)
    {
        return Configure(new UpdateManager(source, options, Locator));
    }

    public UpdateManager Configure(UpdateManager manager)
    {
        manager.RetryDelay = (wait, cancelToken) => {
            lock (Waits) Waits.Add(wait);
            return Task.CompletedTask;
        };
        return manager;
    }

    /// <summary> Checks for an update and downloads it. The progress must not decrease. </summary>
    public async Task DownloadAsync(UpdateManager manager, CancellationToken cancelToken = default)
    {
        var info = await manager.CheckForUpdatesAsync();
        Assert.NotNull(info);
        _progress.Clear();
        await manager.DownloadUpdatesAsync(info, _progress.Add, cancelToken);
        Assert.Equal(_progress.Order(), _progress);
        Assert.Equal(100, _progress.Last());
    }

    /// <summary> The directory of the update, of which there is at most one. </summary>
    public string? PreparedDir => Directory.GetDirectories(VelopackRuntimeInfo.IsWindows ? Root : Dir, ".velopack-*").SingleOrDefault();

    /// <summary> Fails unless the update is ready and its tree has the files of the package. </summary>
    public void AssertReady(UpdateManager manager)
    {
        Assert.Equal(Asset.Version, manager.UpdatePendingRestart?.Version);
        Assert.NotNull(PreparedDir);
        var tree = Path.Combine(PreparedDir, "current");
        using var zip = new ZipArchive(new MemoryStream(Package));
        foreach (var entry in zip.Entries.Where(e => e.FullName.StartsWith("lib/app/"))) {
            var path = entry.FullName.Substring("lib/app/".Length);
            // the updater and the stub are beside the tree, and the index does not list the copy of itself
            if (path is "Squirrel.exe" or "sq.chunks" || path.EndsWith("_ExecutionStub.exe") || path.EndsWith(".__symlink")) continue;
            Assert.Equal(ReadPackageFile(path), File.ReadAllBytes(VelopackRuntimeInfo.IsLinux ? tree : Path.Combine(tree, path)));
        }

        Assert.False(File.Exists(Path.Combine(PreparedDir, "ranges.bin")));
        Assert.False(File.Exists(Path.Combine(PreparedDir, "package.nupkg")));
    }

    public void Dispose() => _tempDir.Dispose();
}

/// <summary> Has the paths of an installed app, and records the processes that would be started. </summary>
internal sealed class RecordingLocator : TestVelopackLocator, IProcessImpl
{
    public RecordingLocator(string store, string? appDir, string? root, string? updateExe, IVelopackLogger? log = null)
        : base(InstalledApp.AppId, "0.9.0", store, appDir, root, updateExe, null, log)
    {
    }

    public List<(string Exe, string[] Args)> Started { get; } = new();

    public Exception? StartFault { get; set; }

    public uint ProcessId { get; set; }

    public override IProcessImpl Process => this;

    uint IProcessImpl.GetCurrentProcessId() => ProcessId;

    void IProcessImpl.StartProcess(string exePath, IEnumerable<string> args, string? workDir, bool showWindow)
    {
        if (StartFault != null) throw StartFault;
        Started.Add((exePath, args.ToArray()));
    }
}

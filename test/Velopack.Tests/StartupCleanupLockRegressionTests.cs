#nullable enable annotations

using System.Runtime.Versioning;
using Velopack.Logging;
using Velopack.Util;

namespace Velopack.Tests;

[SupportedOSPlatform("windows")]
public class StartupCleanupLockRegressionTests
{
    [Fact]
    public void LockedCleanupSkipsAllPackagesAndSucceedsAfterRelease()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        using (var held = fixture.AcquireLock()) {
            Assert.False(fixture.Cleanup(NullVelopackLogger.Instance));
            Assert.All(fixture.Assets, asset => Assert.True(File.Exists(fixture.PathFor(asset))));
        }

        Assert.True(fixture.Cleanup(NullVelopackLogger.Instance));
        fixture.AssertExpectedCleanup();
        using var reacquired = fixture.AcquireLock();
    }

    [Fact]
    public void CleanupHoldsExclusiveLockWhileDeletingAndPreservesCurrentAndPendingFullPackages()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        var logger = new LockProbeLogger(fixture.LockPath);

        Assert.True(fixture.Cleanup(logger));

        Assert.Equal(2, logger.DeletionAttempts);
        Assert.Equal(2, logger.ExclusiveLockFailures);
        fixture.AssertExpectedCleanup();
        using var reacquired = fixture.AcquireLock();
    }

    [Fact]
    public void MissingPackagesDirectoryDoesNotAttemptCleanup()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        string missing = Path.Combine(fixture.Root, "missing");

        Assert.False(VelopackApp.CleanupOldPackages(missing, fixture.Assets, fixture.Current, fixture.Pending,
            NullVelopackLogger.Instance));
        Assert.False(VelopackApp.CleanupOldPackages(null, fixture.Assets, fixture.Current, fixture.Pending,
            NullVelopackLogger.Instance));
        Assert.All(fixture.Assets, asset => Assert.True(File.Exists(fixture.PathFor(asset))));
    }

    private sealed class Fixture : IDisposable
    {
        public string Root { get; }
        public string Packages { get; }
        public string LockPath => Path.Combine(Packages, ".velopack_lock");
        public SemanticVersion Current { get; } = SemanticVersion.Parse("2.0.0");
        public SemanticVersion Pending { get; } = SemanticVersion.Parse("3.0.0");
        public IReadOnlyList<VelopackAsset> Assets { get; }

        public Fixture()
        {
            var temp = Environment.GetEnvironmentVariable("VELOPACK_TEMP") ?? Path.GetTempPath();
            Root = Path.Combine(temp, "velopack-startup-cleanup-" + Guid.NewGuid().ToString("N"));
            Packages = Path.Combine(Root, "packages");
            Directory.CreateDirectory(Packages);
            Assets = [
                Asset("1.0.0", VelopackAssetType.Full),
                Asset("2.0.0", VelopackAssetType.Full),
                Asset("3.0.0", VelopackAssetType.Full),
                Asset("2.0.0", VelopackAssetType.Delta),
            ];
            foreach (var asset in Assets) {
                File.WriteAllText(PathFor(asset), asset.FileName);
            }
        }

        public string PathFor(VelopackAsset asset) => Path.Combine(Packages, asset.FileName);

        public FileStream AcquireLock() => new(LockPath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);

        public bool Cleanup(IVelopackLogger logger) =>
            VelopackApp.CleanupOldPackages(Packages, Assets, Current, Pending, logger);

        public void AssertExpectedCleanup()
        {
            Assert.False(File.Exists(PathFor(Assets[0])));
            Assert.True(File.Exists(PathFor(Assets[1])));
            Assert.True(File.Exists(PathFor(Assets[2])));
            Assert.False(File.Exists(PathFor(Assets[3])));
        }

        public void Dispose() => Directory.Delete(Root, recursive: true);

        private static VelopackAsset Asset(string version, VelopackAssetType type) => new() {
            PackageId = "FixtureApp",
            Version = SemanticVersion.Parse(version),
            Type = type,
            FileName = $"FixtureApp-{version}-{type}.nupkg",
        };
    }

    private sealed class LockProbeLogger(string lockPath) : IVelopackLogger
    {
        public int DeletionAttempts { get; private set; }
        public int ExclusiveLockFailures { get; private set; }

        public void Log(VelopackLogLevel logLevel, string? message, Exception? exception)
        {
            if (logLevel != VelopackLogLevel.Information || message?.StartsWith("Removing old package: ") != true) {
                return;
            }

            DeletionAttempts++;
            try {
                using var secondLock = new FileStream(lockPath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            } catch (IOException) {
                ExclusiveLockFailures++;
            }
        }
    }
}

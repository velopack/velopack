#nullable enable annotations

using System.IO.Compression;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using Velopack.Exceptions;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Sources;
using Velopack.Util;

namespace Velopack.Tests;

[SupportedOSPlatform("windows")]
public class DownloadAndPrepareRegressionTests
{
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task UpdateCheckUsesOnlyMatchingFeedMetadataAsAuthenticatedBase(bool feedHasBase)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);
        fixture.Locator.LatestLocal = fixture.Base with { };
        fixture.Source.Feed = new VelopackAssetFeed {
            Assets = feedHasBase
                ? [fixture.Full, fixture.Delta, fixture.Base with { }]
                : [fixture.Full, fixture.Delta],
        };

        var update = await fixture.Manager.CheckForUpdatesAsync();

        Assert.NotNull(update);
        Assert.NotNull(update.BaseRelease);
        Assert.Single(update.DeltasToTarget);
        if (feedHasBase) {
            Assert.NotNull(update.AuthenticatedBaseRelease);
            Assert.Equal(fixture.Base.SHA256, update.AuthenticatedBaseRelease.SHA256);
            Assert.NotSame(update.BaseRelease, update.AuthenticatedBaseRelease);
        } else {
            Assert.Null(update.AuthenticatedBaseRelease);
        }
    }

    [Fact]
    public async Task FullDownloadWaitsForPreparationAndReleasesUpdateLockBeforeLaunch()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.HoldPrepare = true;

        var operation = fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate);
        var first = await Task.WhenAny(fixture.Manager.PrepareEntered.Task, operation);
        try {
            Assert.Same(fixture.Manager.PrepareEntered.Task, first);
            Assert.False(operation.IsCompleted);
            var call = Assert.Single(fixture.Manager.Commands);
            Assert.Equal("prepare", call.Arguments[0]);
            Assert.Equal(fixture.FullPath, ValueAfter(call.Arguments, "--package"));
            Assert.Equal(fixture.Full.SHA256, ValueAfter(call.Arguments, "--sha256"), ignoreCase: true);
            Assert.True(fixture.Manager.PrepareSawUnlockedPackages);
            Assert.True(fixture.Manager.PackagePinnedDuringPrepare);
            Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
            Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
            fixture.AssertCurrentUnchanged();
        } finally {
            fixture.Manager.CompletePrepare.TrySetResult(0);
        }

        Assert.True(await operation);
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task DeltaUpdateUsesAuthenticatedFullPackageWhenNoTrustedTargetIdentityExists()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);

        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.DeltaUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        var prepare = Assert.Single(fixture.Manager.Commands);
        Assert.Equal("prepare", prepare.Arguments[0]);
        Assert.Equal(fixture.FullPath, ValueAfter(prepare.Arguments, "--package"));
        Assert.Equal(fixture.Full.SHA256, ValueAfter(prepare.Arguments, "--sha256"), ignoreCase: true);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.True(fixture.Manager.ProtectionDisposed);
        Assert.True(fixture.Manager.PrepareSawUnlockedPackages);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task DifferentSameVersionDeltaPayloadCannotOverrideTrustedFullTarget()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);
        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.DeltaUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        var prepare = Assert.Single(fixture.Manager.Commands);
        Assert.Equal("prepare", prepare.Arguments[0]);
        Assert.Equal(fixture.Full.SHA256, ValueAfter(prepare.Arguments, "--sha256"), ignoreCase: true);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Theory]
    [InlineData("base")]
    [InlineData("delta")]
    [InlineData("missing-base-metadata")]
    public async Task UnauthenticatedDeltaChainUsesVerifiedFullPackageInstead(string missingDigest)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);
        if (missingDigest == "base") {
            fixture.Base.SHA256 = null;
        } else if (missingDigest == "delta") {
            fixture.Delta.SHA256 = null;
        }

        var update = missingDigest == "missing-base-metadata"
            ? new UpdateInfo(fixture.Full, false, fixture.Base, [fixture.Delta])
            : fixture.DeltaUpdate;
        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(update));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        var call = Assert.Single(fixture.Manager.Commands);
        Assert.Equal("prepare", call.Arguments[0]);
        Assert.Equal(fixture.Full.SHA256, ValueAfter(call.Arguments, "--sha256"), ignoreCase: true);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task DeltaPreparationPrototypeIsNotInvokedAndVerifiedFullPackageIsPrepared()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);

        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.DeltaUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        var call = Assert.Single(fixture.Manager.Commands);
        Assert.Equal("prepare", call.Arguments[0]);
        Assert.Equal(fixture.Full.SHA256, ValueAfter(call.Arguments, "--sha256"), ignoreCase: true);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.True(fixture.Manager.PrepareSawUnlockedPackages);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task IncompleteDeltaChainUsesAuthenticatedFullPackageInstead()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);
        fixture.Locator.LatestLocal = fixture.Base;
        // The feed contains an incomplete delta chain; preparation must use the
        // independently authenticated full release rather than reconstructing it.
        var intermediate = fixture.Base with {
            Version = SemanticVersion.Parse("1.5.0"),
            FileName = "FixtureApp-1.5.0-full.nupkg",
        };
        fixture.Source.Feed = new VelopackAssetFeed {
            Assets = [fixture.Full, fixture.Delta, intermediate, fixture.Base with { }],
        };
        var update = await fixture.Manager.CheckForUpdatesAsync();
        Assert.NotNull(update);

        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(update));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Equal([fixture.FullBytes], fixture.Manager.UpdaterPackageBytes);
        Assert.Equal("prepare", Assert.Single(fixture.Manager.Commands).Arguments[0]);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task UntrustedRootNeverInstallsOrLaunchesAnUpdater()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows &&
            Environment.GetEnvironmentVariable("VELOPACK_RUN_PRIVATE_ROOT_TESTS") == "1",
            "INCONCLUSIVE: requires an opted-in non-elevated local-NTFS runner with trusted ancestors.");
        using var fixture = new Fixture();
        MakePrivate(fixture.Root);
        MakePrivate(fixture.Packages);
        // A passing private baseline is essential; an unsafe root must not be
        // "rejected" merely because an unrelated ancestor was already invalid.
        using (PrivateUpdateRoot.Open(fixture.Root, fixture.Packages)) { }
        fixture.Manager.UseRealProtection = true;
        var updater = Path.Combine(fixture.Root, "Update.exe");
        File.WriteAllText(updater, "original updater");
        var info = new DirectoryInfo(fixture.Root);
        var acl = info.GetAccessControl();
        acl.AddAccessRule(new FileSystemAccessRule(
            new SecurityIdentifier(WellKnownSidType.WorldSid, null),
            FileSystemRights.CreateFiles, AccessControlType.Allow));
        info.SetAccessControl(acl);

        bool ready = false;
        var error = await Record.ExceptionAsync(async () => ready =
            await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.True(error is null or InvalidOperationException or IOException or UnauthorizedAccessException,
            $"Unexpected failure: {error}");
        Assert.False(ready);
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        Assert.Equal("original updater", File.ReadAllText(updater));
        Assert.Equal("running version", File.ReadAllText(Path.Combine(fixture.Root, "current", "app.bin")));
        fixture.AssertLockAvailable();
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task IneligibleRootIsRejectedBeforeDownloadingOrInstallingUpdater(bool targetHasSha256)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.RejectProtection = true;
        var updater = Path.Combine(fixture.Root, "Update.exe");
        File.WriteAllText(updater, "original updater");
        if (!targetHasSha256) {
            fixture.Full.SHA256 = null;
        }

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Source.Downloads);
        Assert.False(File.Exists(fixture.FullPath));
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        Assert.Equal("original updater", File.ReadAllText(updater));
        Assert.Equal("running version", File.ReadAllText(Path.Combine(fixture.Root, "current", "app.bin")));
        fixture.AssertLockAvailable();
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task IneligibleRootIsRejectedBeforeDigestValidationOrDownload(bool targetHasSha256)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.RejectProtection = true;
        if (targetHasSha256) {
            fixture.Full.SHA256 = DifferentSha256(fixture.Full.SHA256!);
        } else {
            fixture.Full.SHA256 = null;
            fixture.Full.SHA1 = DifferentSha256(fixture.Full.SHA1!);
        }

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Source.Downloads);
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        Assert.False(File.Exists(fixture.FullPath));
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task IneligibleRootRejectsDeltaUpdateBeforeAnyDownloadOrPatch()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.RejectProtection = true;
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.DeltaUpdate));

        Assert.Empty(fixture.Source.Downloads);
        Assert.False(File.Exists(fixture.FullPath));
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task IneligibleRootRejectsBeforeTouchingAnExistingPackage()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.RejectProtection = true;
        var corrupt = fixture.FullBytes.ToArray();
        corrupt[^1] ^= 0xff;
        File.WriteAllBytes(fixture.FullPath, corrupt);

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Source.Downloads);
        Assert.Equal(corrupt, File.ReadAllBytes(fixture.FullPath));
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task NonDefaultPackagesDirectoryDownloadsWithoutPreparing()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        var packages = Path.Combine(fixture.Root, "alternate-packages");
        Directory.CreateDirectory(packages);
        var updater = Path.Combine(fixture.Root, "Update.exe");
        File.WriteAllText(updater, "original updater");
        var manager = new FakeManager(fixture.Source,
            new FakeLocator(fixture.Root, packages, updater), packages, updater);

        Assert.False(await manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(Path.Combine(packages, fixture.Full.FileName)));
        Assert.Equal("original updater", File.ReadAllText(updater));
        Assert.Empty(manager.UpdaterPackageBytes);
        Assert.Empty(manager.Commands);
    }

    [Fact]
    public async Task MissingUpdaterPathStillDownloadsVerifiedFullWithoutLaunching()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Locator.HideUpdater = true;

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task NonDirectUpdaterPathStillDownloadsVerifiedFullWithoutWritingUpdater()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        var other = Path.Combine(fixture.Root, "other");
        Directory.CreateDirectory(other);
        var updater = Path.Combine(other, "Update.exe");
        File.WriteAllText(updater, "other updater");
        fixture.Locator.AlternateUpdaterPath = updater;

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Equal("other updater", File.ReadAllText(updater));
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task UpdaterSubstitutedDuringInstallationIsNotLaunched()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.SubstituteInstalledUpdater = true;
        bool ready = false;
        var error = await Record.ExceptionAsync(async () => ready =
            await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.True(error is null or InvalidOperationException or IOException or UnauthorizedAccessException,
            $"Unexpected failure: {error}");
        Assert.False(ready);
        Assert.Empty(fixture.Manager.Commands);
        Assert.Equal("running version", File.ReadAllText(Path.Combine(fixture.Root, "current", "app.bin")));
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task UntrustedExistingUpdaterIsNotReplacedOrLaunched()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        var path = Path.Combine(fixture.Root, "Update.exe");
        using (PrivateUpdateRoot.OpenTrustedFile(path)) { }
        var file = new FileInfo(path);
        var acl = file.GetAccessControl();
        acl.AddAccessRule(new FileSystemAccessRule(
            new SecurityIdentifier(WellKnownSidType.WorldSid, null),
            FileSystemRights.WriteData, AccessControlType.Allow));
        file.SetAccessControl(acl);

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Theory]
    [InlineData("base")]
    [InlineData("delta")]
    [InlineData("updater")]
    public async Task DeltaInputsAreIgnoredAndPreparationUsesAuthenticatedFullPackage(string tampered)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.BasePath, fixture.BaseBytes);
        if (tampered == "base") {
            var bytes = fixture.BaseBytes.ToArray();
            bytes[^1] ^= 0xff;
            File.WriteAllBytes(fixture.BasePath, bytes);
        } else if (tampered == "delta") {
            var bytes = fixture.DeltaBytes.ToArray();
            bytes[^1] ^= 0xff;
            fixture.Source.ReplaceContent(fixture.Delta.FileName, bytes);
        } else {
            File.WriteAllText(Path.Combine(fixture.Root, "Update.exe"), "different installed updater");
        }

        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.DeltaUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        var call = Assert.Single(fixture.Manager.Commands);
        Assert.Equal("prepare", call.Arguments[0]);
        Assert.Equal(fixture.Full.SHA256, ValueAfter(call.Arguments, "--sha256"), ignoreCase: true);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.True(fixture.Manager.ProtectionDisposed);
        Assert.Equal("running version", File.ReadAllText(Path.Combine(fixture.Root, "current", "app.bin")));
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task CancellationDuringDeltaUpdatePreparationReleasesGuardAndUpdateLock()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        using var cancel = new CancellationTokenSource();
        fixture.Manager.HoldPrepare = true;
        var operation = fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.DeltaUpdate, cancelToken: cancel.Token);

        var first = await Task.WhenAny(fixture.Manager.PrepareEntered.Task, operation);
        try {
            Assert.Same(fixture.Manager.PrepareEntered.Task, first);
            Assert.False(operation.IsCompleted);
            Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
            Assert.Single(fixture.Manager.Commands);
            cancel.Cancel();
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => operation);
        } finally {
            fixture.Manager.CompletePrepare.TrySetResult(0);
        }

        Assert.True(fixture.Manager.ProtectionDisposed);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.DoesNotContain(fixture.Delta.FileName, fixture.Source.Downloads);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task ExistingAuthenticatedPackageIsRevalidatedBeforePreparationWithoutDownloadingAgain()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        File.WriteAllBytes(fixture.FullPath, fixture.FullBytes);

        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Source.Downloads);
        var call = Assert.Single(fixture.Manager.Commands);
        Assert.Equal("prepare", call.Arguments[0]);
        Assert.Equal(fixture.Full.SHA256, ValueAfter(call.Arguments, "--sha256"), ignoreCase: true);
        Assert.True(fixture.Manager.PrepareSawUnlockedPackages);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task CorruptExistingFullPackageIsReplacedFromAuthenticatedSourceBeforePreparation()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        var corrupt = fixture.FullBytes.ToArray();
        corrupt[^1] ^= 0xff;
        File.WriteAllBytes(fixture.FullPath, corrupt);

        Assert.True(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal([fixture.Full.FileName], fixture.Source.Downloads);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        var call = Assert.Single(fixture.Manager.Commands);
        Assert.Equal(fixture.Full.SHA256, ValueAfter(call.Arguments, "--sha256"), ignoreCase: true);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task UnsupportedPreparationKeepsDownloadedPackageAvailableForLegacyApply()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.PrepareExitCode = 1;

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Single(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task PreparationLaunchFailureKeepsDownloadedPackageAvailableForLegacyApply()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.FailPrepareLaunch = true;

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task UnavailablePreparationUpdaterKeepsDownloadedPackageWithoutStartingAChild()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Manager.UpdaterAvailable = false;

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task AFullPackageWithoutAuthenticatedSha256DoesNotStartPreparation()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Full.SHA256 = null;

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task LegacyShaOnlyDownloadDoesNotReplaceOrLaunchExistingUpdater()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Full.SHA256 = null;
        var updater = Path.Combine(fixture.Root, "Update.exe");
        File.WriteAllText(updater, "original updater");

        Assert.False(await fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        Assert.Equal("original updater", File.ReadAllText(updater));
        Assert.Empty(fixture.Manager.UpdaterPackageBytes);
        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task ChecksumMismatchThrowsWithoutPreparingAndReleasesLock()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Full.SHA256 = DifferentSha256(fixture.Full.SHA256!);

        await Assert.ThrowsAsync<ChecksumFailedException>(
            () => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task DownloadFailureThrowsWithoutPreparingAndReleasesLock()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        fixture.Source.FailDownload = true;

        await Assert.ThrowsAsync<IOException>(() => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate));

        Assert.Empty(fixture.Manager.Commands);
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task CancellationWhilePreparationIsPendingPropagatesAndReleasesLock()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        using var cancel = new CancellationTokenSource();
        fixture.Manager.HoldPrepare = true;
        var operation = fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate, cancelToken: cancel.Token);

        var first = await Task.WhenAny(fixture.Manager.PrepareEntered.Task, operation);
        try {
            Assert.Same(fixture.Manager.PrepareEntered.Task, first);
            Assert.False(operation.IsCompleted);
            cancel.Cancel();
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => operation);
        } finally {
            fixture.Manager.CompletePrepare.TrySetResult(0);
        }

        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    [Fact]
    public async Task AlreadyCancelledRequestDoesNotPrepareAnExistingPackage()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var fixture = new Fixture();
        using var cancel = new CancellationTokenSource();
        File.WriteAllBytes(fixture.FullPath, fixture.FullBytes);
        cancel.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => fixture.Manager.DownloadUpdatesAndPrepareAsync(fixture.FullUpdate, cancelToken: cancel.Token));

        Assert.Empty(fixture.Source.Downloads);
        Assert.Empty(fixture.Manager.Commands);
        Assert.Equal(fixture.FullBytes, File.ReadAllBytes(fixture.FullPath));
        fixture.AssertCurrentUnchanged();
        fixture.AssertLockAvailable();
    }

    private static string ValueAfter(IReadOnlyList<string> args, string name)
    {
        var index = args.ToList().IndexOf(name);
        Assert.InRange(index, 0, args.Count - 2);
        return args[index + 1];
    }

    private static string DifferentSha256(string value) =>
        (value[0] == 'A' ? "B" : "A") + value[1..];

    private static void MakePrivate(string path)
    {
        using var identity = WindowsIdentity.GetCurrent();
        var user = identity.User ?? throw new InvalidOperationException("The test token has no user SID.");
        var security = new DirectorySecurity();
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        security.SetOwner(user);
        foreach (var sid in new[] {
            user,
            new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null),
            new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
        }) {
            security.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None, AccessControlType.Allow));
        }
        new DirectoryInfo(path).SetAccessControl(security);
    }

    private sealed class Fixture : IDisposable
    {
        public string Root { get; }
        public string Packages { get; }
        public string FullPath => Path.Combine(Packages, Full.FileName);
        public string BasePath => Path.Combine(Packages, Base.FileName);
        public byte[] FullBytes { get; } = Package("2.0.0", "target", reverse: false);
        public byte[] BaseBytes { get; } = Package("1.0.0", "base", reverse: false);
        public byte[] DeltaBytes { get; } = Encoding.UTF8.GetBytes("authenticated delta");
        public VelopackAsset Full { get; }
        public VelopackAsset Base { get; }
        public VelopackAsset Delta { get; }
        public UpdateInfo FullUpdate => new(Full, false);
        public UpdateInfo DeltaUpdate => new(Full, false, Base, [Delta], Base);
        public FakeSource Source { get; }
        public FakeLocator Locator { get; }
        public FakeManager Manager { get; }

        public Fixture()
        {
            var temp = Environment.GetEnvironmentVariable("VELOPACK_TEMP") ?? Path.GetTempPath();
            Root = Path.Combine(temp, "velopack-prepare-api-" + Guid.NewGuid().ToString("N"));
            Packages = Path.Combine(Root, "packages");
            Directory.CreateDirectory(Packages);
            MakePrivate(Root);
            MakePrivate(Packages);
            Directory.CreateDirectory(Path.Combine(Root, "current"));
            File.WriteAllText(Path.Combine(Root, "current", "app.bin"), "running version");
            string updater = Path.Combine(Root, "Update.exe");
            File.WriteAllText(updater, "not an executable");
            Full = Asset("2.0.0", VelopackAssetType.Full, FullBytes);
            Base = Asset("1.0.0", VelopackAssetType.Full, BaseBytes);
            Delta = Asset("2.0.0", VelopackAssetType.Delta, DeltaBytes);
            Source = new FakeSource(new Dictionary<string, byte[]> {
                [Full.FileName] = FullBytes,
                [Delta.FileName] = DeltaBytes,
            });
            Locator = new FakeLocator(Root, Packages, updater);
            Manager = new FakeManager(Source, Locator, Packages, updater);
        }

        public void AssertCurrentUnchanged()
        {
            Assert.Equal("running version", File.ReadAllText(Path.Combine(Root, "current", "app.bin")));
            Assert.Equal("not an executable", File.ReadAllText(Path.Combine(Root, "Update.exe")));
        }

        public void AssertLockAvailable()
        {
            using var held = new FileStream(Path.Combine(Packages, ".velopack_lock"), FileMode.OpenOrCreate,
                FileAccess.ReadWrite, FileShare.None);
        }

        public void Dispose() => Directory.Delete(Root, recursive: true);

        private static VelopackAsset Asset(string version, VelopackAssetType type, byte[] bytes) => new() {
            PackageId = "FixtureApp",
            Version = SemanticVersion.Parse(version),
            Type = type,
            FileName = $"FixtureApp-{version}-{type.ToString().ToLowerInvariant()}.nupkg",
            Size = bytes.Length,
            SHA1 = Convert.ToHexString(SHA1.HashData(bytes)),
            SHA256 = Convert.ToHexString(SHA256.HashData(bytes)),
        };
    }

    private sealed class FakeSource(Dictionary<string, byte[]> content) : IUpdateSource
    {
        public List<string> Downloads { get; } = [];
        public bool FailDownload { get; set; }
        public VelopackAssetFeed? Feed { get; set; }
        public void ReplaceContent(string fileName, byte[] bytes) => content[fileName] = bytes;

        public Task<VelopackAssetFeed> GetReleaseFeed(IVelopackLogger logger, string? appId, string channel,
            Guid? stagingId = null, VelopackAsset? latestLocalRelease = null) =>
            Task.FromResult(Feed ?? throw new InvalidOperationException("No feed or network access expected"));

        public Task DownloadReleaseEntry(IVelopackLogger logger, VelopackAsset releaseEntry, string localFile,
            Action<int> progress, CancellationToken cancelToken = default)
        {
            cancelToken.ThrowIfCancellationRequested();
            Downloads.Add(releaseEntry.FileName);
            if (FailDownload) {
                throw new IOException("Synthetic download failure");
            }
            File.WriteAllBytes(localFile, content[releaseEntry.FileName]);
            progress(100);
            return Task.CompletedTask;
        }
    }

    private sealed class FakeLocator(string root, string packages, string updater)
        : TestVelopackLocator("FixtureApp", "1.0.0", packages, appDir: Path.Combine(root, "current"),
            rootDir: root, updateExe: updater)
    {
        public override IProcessImpl Process => new NeverLaunchProcess();
        public bool HideUpdater { get; set; }
        public string? AlternateUpdaterPath { get; set; }
        public override string? UpdateExePath => HideUpdater ? null : AlternateUpdaterPath ?? base.UpdateExePath;
        public VelopackAsset? LatestLocal { get; set; }
        public override VelopackAsset? GetLatestLocalFullPackage() => LatestLocal ?? base.GetLatestLocalFullPackage();
    }

    private sealed class NeverLaunchProcess : IProcessImpl
    {
        public string GetCurrentProcessPath() => throw new InvalidOperationException("Unexpected process operation");
        public uint GetCurrentProcessId() => throw new InvalidOperationException("Unexpected process operation");
        public void StartProcess(string exePath, IEnumerable<string> args, string workDir, bool showWindow) =>
            throw new InvalidOperationException("Unexpected real process launch");
        public void Exit(int exitCode) => throw new InvalidOperationException("Unexpected exit");
    }

    private sealed record Command(string Executable, string[] Arguments);

    private sealed class FakeManager(IUpdateSource source, IVelopackLocator locator, string packages, string updater)
        : UpdateManager(source, locator: locator)
    {
        public List<Command> Commands { get; } = [];
        public bool HoldPrepare { get; set; }
        public bool FailPrepareLaunch { get; set; }
        public bool UpdaterAvailable { get; set; } = true;
        public int PrepareExitCode { get; set; }
        public bool PrepareSawUnlockedPackages { get; private set; }
        public bool PackagePinnedDuringPrepare { get; private set; }
        public bool ProtectionDisposed { get; private set; }
        public bool UseRealProtection { get; set; }
        public bool RejectProtection { get; set; }
        public bool SubstituteInstalledUpdater { get; set; }
        public List<byte[]> UpdaterPackageBytes { get; } = [];
        public TaskCompletionSource<bool> PrepareEntered { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource<int> CompletePrepare { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);

        protected override Task<IDisposable> AcquireUpdateLock()
        {
            IDisposable held = new FileStream(Path.Combine(packages, ".velopack_lock"), FileMode.OpenOrCreate,
                FileAccess.ReadWrite, FileShare.None);
            return Task.FromResult(held);
        }

        protected override Task<bool> InstallPreparationUpdaterAsync(string package, CancellationToken cancelToken)
        {
            cancelToken.ThrowIfCancellationRequested();
            UpdaterPackageBytes.Add(File.ReadAllBytes(package));
            if (UpdaterAvailable) {
                using var archive = ZipFile.OpenRead(package);
                var entry = archive.GetEntry("lib/app/Squirrel.exe") ?? throw new InvalidDataException("Missing updater");
                using var stream = entry.Open();
                using var bytes = new MemoryStream();
                stream.CopyTo(bytes);
                File.WriteAllBytes(updater, SubstituteInstalledUpdater ? Encoding.UTF8.GetBytes("substituted updater") : bytes.ToArray());
            }
            return Task.FromResult(UpdaterAvailable);
        }

        protected override Task<IDisposable> ProtectDeltaInputsAsync(string root, string packageDir, CancellationToken cancelToken)
        {
            if (RejectProtection) {
                throw new InvalidOperationException("Simulated elevated or ineligible root");
            }
            if (UseRealProtection) {
                return base.ProtectDeltaInputsAsync(root, packageDir, cancelToken);
            }
            cancelToken.ThrowIfCancellationRequested();
            IDisposable guard = new FakeGuard(() => {
                ProtectionDisposed = true;
            });
            return Task.FromResult(guard);
        }

        protected override Task<IDisposable> ProtectDownloadLocationAsync(string root, string packageDir, CancellationToken cancelToken)
        {
            if (UseRealProtection) {
                return base.ProtectDownloadLocationAsync(root, packageDir, cancelToken);
            }
            return ProtectDeltaInputsAsync(root, packageDir, cancelToken);
        }

        protected override async Task<int> RunUpdateCommandAsync(string updateExe, IReadOnlyList<string> args,
            CancellationToken cancelToken)
        {
            Commands.Add(new Command(updateExe, args.ToArray()));
            cancelToken.ThrowIfCancellationRequested();
            if (args[0] != "prepare") {
                throw new InvalidOperationException("Unexpected command");
            }
            PackagePinnedDuringPrepare = WriteIsDenied(ValueAfter(args, "--package"));
            try {
                using var held = new FileStream(Path.Combine(packages, ".velopack_lock"), FileMode.OpenOrCreate,
                    FileAccess.ReadWrite, FileShare.None);
                PrepareSawUnlockedPackages = true;
            } catch (IOException) {
                PrepareSawUnlockedPackages = false;
            }
            if (FailPrepareLaunch) {
                throw new IOException("Synthetic prepare launch failure");
            }
            PrepareEntered.TrySetResult(true);
            return HoldPrepare ? await CompletePrepare.Task.WaitAsync(cancelToken) : PrepareExitCode;
        }

        private static bool WriteIsDenied(string path)
        {
            try {
                using var writer = new FileStream(path, FileMode.Open, FileAccess.Write, FileShare.None);
                return false;
            } catch (IOException) {
                return true;
            }
        }
    }

    private sealed class FakeGuard(Action dispose) : IDisposable
    {
        public void Dispose() => dispose();
    }

    private static byte[] Package(string version, string payload, bool reverse)
    {
        using var buffer = new MemoryStream();
        using (var zip = new ZipArchive(buffer, ZipArchiveMode.Create, leaveOpen: true)) {
            var entries = new[] {
                ("FixtureApp.nuspec", $"<package><metadata><id>FixtureApp</id><version>{version}</version><authors>Test</authors><description>Test</description><mainExe>App.exe</mainExe></metadata></package>"),
                ("lib/app/sq.version", $"<version>{version}</version>"),
                ("lib/app/data.txt", payload),
                ("lib/app/Squirrel.exe", "not an executable"),
            };
            foreach (var (name, value) in reverse ? Enumerable.Reverse(entries) : entries) {
                var entry = zip.CreateEntry(name, CompressionLevel.NoCompression);
                entry.LastWriteTime = new DateTimeOffset(2001, 1, 1, 0, 0, 0, TimeSpan.Zero);
                using var stream = entry.Open();
                var bytes = Encoding.UTF8.GetBytes(value);
                stream.Write(bytes, 0, bytes.Length);
            }
        }
        return buffer.ToArray();
    }
}

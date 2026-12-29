using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Exceptions;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Sources;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack
{
    /// <summary>
    /// Provides functionality for checking for updates, downloading updates, and applying updates to the current application.
    /// </summary>
    public class UpdateManager
    {
        /// <summary> The currently installed application Id. This would be what you set when you create your release.</summary>
        public virtual string? AppId => Locator.AppId;

        /// <summary> True if this application is currently installed, and is able to download/check for updates. </summary>
        public virtual bool IsInstalled => Locator.CurrentlyInstalledVersion != null;

        /// <inheritdoc cref="IVelopackLocator.IsPortable" />
        public virtual bool IsPortable => Locator.IsPortable;

        /// <summary> OBSOLETE: Use <see cref="UpdatePendingRestart"/> instead. </summary>
        [EditorBrowsable(EditorBrowsableState.Never)]
        [Obsolete("Use UpdatePendingRestart instead.")]
        public virtual bool IsUpdatePendingRestart => UpdatePendingRestart != null;

        /// <summary>
        /// Returns a VelopackAsset if there is a local update prepared that requires a call to <see cref="ApplyUpdatesAndRestart(VelopackAsset, string[])"/> to be applied.
        /// </summary>
        public virtual VelopackAsset? UpdatePendingRestart {
            get {
                var current = CurrentVersion;
                if (current == null) return null;
                var pending = PendingUpdate.Find(Locator)?.Asset ?? new LegacyUpdater(Locator).FindPending();
                if (pending != null && pending.Version > current)
                    return pending;
                return null;
            }
        }

        /// <summary> The currently installed app version when you created your release. Null if this is not a currently installed app. </summary>
        public virtual SemanticVersion? CurrentVersion => Locator.CurrentlyInstalledVersion;

        /// <summary>
        /// The release notes (markdown) of the currently installed version, as provided to 'vpk pack --releaseNotes'.
        /// Null if this is not a currently installed app, or the release was packed without release notes.
        /// </summary>
        public virtual string? CurrentReleaseNotesMarkdown => (Locator as VelopackLocator)?.CurrentReleaseNotesMarkdown;

        /// <summary>
        /// The release notes (rendered HTML) of the currently installed version, as provided to 'vpk pack --releaseNotes'.
        /// Null if this is not a currently installed app, or the release was packed without release notes.
        /// </summary>
        public virtual string? CurrentReleaseNotesHtml => (Locator as VelopackLocator)?.CurrentReleaseNotesHtml;

        /// <summary> The update source to use when checking for/downloading updates. </summary>
        protected IUpdateSource Source { get; }

        /// <summary> The logger to use for diagnostic messages. </summary>
        protected IVelopackLogger Log { get; }

        /// <summary> The locator to use when searching for local file paths. </summary>
        protected IVelopackLocator Locator { get; }

        /// <summary> The channel to use when searching for packages. </summary>
        protected string Channel { get; }

        /// <summary> The default channel to search for packages in, if one was not provided by the user. </summary>
        protected string DefaultChannel => Locator?.Channel ?? VelopackRuntimeInfo.SystemOs.GetOsShortName();

        /// <summary> If true, an explicit channel was provided by the user, and it's different than the default channel. </summary>
        protected bool IsNonDefaultChannel => Locator?.Channel != null && Channel != DefaultChannel;

        /// <summary> If true, UpdateManager should return the latest asset in the feed, even if that version is lower than the current version. </summary>
        protected bool ShouldAllowVersionDowngrade { get; }

        /// <summary> If negative, the full update package is always downloaded (<see cref="UpdateOptions.MaximumDeltasBeforeFallback"/>). </summary>
        protected int MaximumDeltasBeforeFallback { get; }

        /// <summary> Waits before a failed download is tried again. Tests replace this. </summary>
        internal Func<TimeSpan, CancellationToken, Task> RetryDelay { get; set; } = Task.Delay;

        /// <summary>
        /// Creates a new UpdateManager instance which checks for updates using the Velopack Flow service (see <see cref="VelopackFlowSource"/>).
        /// </summary>
        /// <param name="options">Override / configure default update behaviors.</param>
        /// <param name="locator">This should usually be left null. Providing an <see cref="IVelopackLocator" /> allows you to mock up certain application paths.
        /// For example, if you wanted to test that updates are working in a unit test, you could provide an instance of <see cref="TestVelopackLocator"/>. </param>
        public UpdateManager(UpdateOptions? options = null, IVelopackLocator? locator = null)
            : this(new VelopackFlowSource(), options, locator)
        {
        }

        /// <summary>
        /// Creates a new UpdateManager instance using the specified URL or file path to the releases feed, and the specified channel name.
        /// </summary>
        /// <param name="urlOrPath">A basic URL or file path to use when checking for updates.</param>
        /// <param name="options">Override / configure default update behaviors.</param>
        /// <param name="locator">This should usually be left null. Providing an <see cref="IVelopackLocator" /> allows you to mock up certain application paths.
        /// For example, if you wanted to test that updates are working in a unit test, you could provide an instance of <see cref="TestVelopackLocator"/>. </param>
        public UpdateManager(string urlOrPath, UpdateOptions? options = null, IVelopackLocator? locator = null)
            : this(CreateSimpleSource(urlOrPath), options, locator)
        {
        }

        /// <summary>
        /// Creates a new UpdateManager instance using the specified URL or file path to the releases feed, and the specified channel name.
        /// </summary>
        /// <param name="source">The source describing where to search for updates. This can be a custom source, if you are integrating with some private resource,
        /// or it could be one of the predefined sources. (eg. <see cref="VelopackFlowSource"/>, <see cref="SimpleWebSource"/> or <see cref="GithubSource"/>, etc).</param>
        /// <param name="options">Override / configure default update behaviors.</param>
        /// <param name="locator">This should usually be left null. Providing an <see cref="IVelopackLocator" /> allows you to mock up certain application paths.
        /// For example, if you wanted to test that updates are working in a unit test, you could provide an instance of <see cref="TestVelopackLocator"/>. </param>
        public UpdateManager(IUpdateSource source, UpdateOptions? options = null, IVelopackLocator? locator = null)
        {
            Source = source ?? throw new ArgumentNullException(nameof(source));
            Locator = locator ?? VelopackLocator.Current;
            Log = Locator.Log;
            Channel = options?.ExplicitChannel ?? DefaultChannel;
            ShouldAllowVersionDowngrade = options?.AllowVersionDowngrade ?? false;
            MaximumDeltasBeforeFallback = options?.MaximumDeltasBeforeFallback ?? 10;
        }

        /// <inheritdoc cref="CheckForUpdatesAsync()"/>
        public UpdateInfo? CheckForUpdates()
        {
            return CheckForUpdatesAsync()
                .ConfigureAwait(false).GetAwaiter().GetResult();
        }

        /// <summary>
        /// Checks for updates, returning null if there are none available. If there are updates available, this method will return an
        /// UpdateInfo object containing the latest available release.
        /// </summary>
        /// <returns>Null if no updates, otherwise <see cref="UpdateInfo"/> containing the version of the latest update available.</returns>
        public virtual async Task<UpdateInfo?> CheckForUpdatesAsync()
        {
            EnsureInstalled();
            StorePaths.CheckOwner(StorePaths.GetStoreDir(Locator));
            var installedVer = CurrentVersion!;
            var stagedUserId = Locator.GetOrCreateStagedUserId();
            var installedRelease = new VelopackAsset { PackageId = AppId!, Version = installedVer, Type = VelopackAssetType.Full };

            Log.Debug("Retrieving latest release feed.");
            var feedObj = await Source.GetReleaseFeed(Log, AppId, Channel, stagedUserId, installedRelease).ConfigureAwait(false);
            var feed = feedObj.Assets;

            var latestRemoteFull = feed.Where(r => r.Type == VelopackAssetType.Full).MaxByPolyfill(x => x.Version).FirstOrDefault();
            if (latestRemoteFull == null) {
                Log.Info("No remote full releases found.");
                return null;
            }

            // there's a newer version available, easy.
            if (latestRemoteFull.Version > installedVer) {
                Log.Info($"Found newer remote release available ({installedVer} -> {latestRemoteFull.Version}).");
                return new UpdateInfo(latestRemoteFull, false);
            }

            // if the remote version is < than current version and downgrade is enabled
            if (latestRemoteFull.Version < installedVer && ShouldAllowVersionDowngrade) {
                Log.Info($"Latest remote release is older than current, and downgrade is enabled ({installedVer} -> {latestRemoteFull.Version}).");
                return new UpdateInfo(latestRemoteFull, true);
            }

            // if the remote version is the same as current version, and downgrade is enabled,
            // and we're searching for a different channel than current
            if (ShouldAllowVersionDowngrade && IsNonDefaultChannel) {
                if (SemanticVersion.CompareByVersion(latestRemoteFull.Version, installedVer) == 0) {
                    Log.Info(
                        $"Latest remote release is the same version of a different channel, and downgrade is enabled ({installedVer}: {DefaultChannel} -> {Channel}).");
                    return new UpdateInfo(latestRemoteFull, true);
                }
            }

            Log.Info(
                $"No updates, remote version ({latestRemoteFull.Version}) is not newer than current version ({installedVer}) and / or downgrade is not enabled.");
            return null;
        }

        /// <inheritdoc cref="DownloadUpdatesAsync(UpdateInfo, Action{int}, CancellationToken)"/>
        public void DownloadUpdates(UpdateInfo updates, Action<int>? progress = null)
        {
            DownloadUpdatesAsync(updates, progress)
                .ConfigureAwait(false).GetAwaiter().GetResult();
        }

        /// <summary>
        /// Downloads the specified update and prepares the new version of the app, which <see cref="ApplyUpdatesAndRestart"/> then
        /// only has to put in place. If the update source allows it, only the parts of the package that differ from the installed
        /// app are downloaded, otherwise the whole package. A download that was interrupted is continued by the next call. This
        /// function will acquire a global update lock so may fail if there is already another update operation in progress.
        /// </summary>
        /// <param name="updates">The updates to download. Should be retrieved from <see cref="CheckForUpdates"/>.</param>
        /// <param name="progress">The progress callback. Will be called with values from 0-100, never decreasing.</param>
        /// <param name="cancelToken">An optional cancellation token if you wish to stop this operation.</param>
        public virtual async Task DownloadUpdatesAsync(UpdateInfo updates, Action<int>? progress = null, CancellationToken cancelToken = default)
        {
            if (updates is null) {
                throw new ArgumentNullException(nameof(updates));
            }

            var targetRelease = updates.TargetFullRelease;
            if (targetRelease is null) {
                throw new ArgumentException(
                    $"Must pass a valid {nameof(UpdateInfo)} object with a non-null {nameof(UpdateInfo.TargetFullRelease)}",
                    nameof(updates));
            }

            var reporter = new ProgressReporter(progress ?? (_ => { }));

            EnsureInstalled();
            StorePaths.CheckOwner(StorePaths.GetStoreDir(Locator));
            using var _mut = await AcquireUpdateLock().ConfigureAwait(false);

            // a check that the app adds would not see an update that is made from parts of the package
            Func<VelopackAsset, string?, Task> verify = VerifyPackageChecksumAsync;
            bool ranged = MaximumDeltasBeforeFallback >= 0 && verify.Method.DeclaringType == typeof(UpdateManager);
            var downloader = new UpdateDownloader(Locator, Source) {
                VerifyPackage = path => VerifyPackageChecksumAsync(targetRelease, path),
                Delay = RetryDelay,
            };
            await downloader.DownloadAsync(targetRelease, ranged, reporter.Report, cancelToken).ConfigureAwait(false);
        }

        /// <summary>
        /// This will exit your app immediately, apply updates, and then optionally relaunch the app using the specified
        /// restart arguments. If you need to save state or clean up, you should do that before calling this method.
        /// The user may be prompted during the update, if the update requires additional frameworks to be installed etc.
        /// You can check if there are pending updates by checking <see cref="UpdatePendingRestart"/>.
        /// </summary>
        /// <param name="toApply">The target release to apply. Can be left null to auto-apply the newest downloaded release.</param>
        /// <param name="restartArgs">The arguments to pass to the application when it is restarted.</param>
        public void ApplyUpdatesAndRestart(VelopackAsset? toApply, string[]? restartArgs = null)
        {
            WaitExitThenApplyUpdates(toApply, silent: false, restart: true, restartArgs);
            Locator.Process.Exit(0);
        }

        /// <summary>
        /// This will exit your app immediately, apply updates, and then optionally relaunch the app using the specified
        /// restart arguments. If you need to save state or clean up, you should do that before calling this method.
        /// The user may be prompted during the update, if the update requires additional frameworks to be installed etc.
        /// You can check if there are pending updates by checking <see cref="UpdatePendingRestart"/>.
        /// </summary>
        /// <param name="toApply">The target release to apply. Can be left null to auto-apply the newest downloaded release.</param>
        public void ApplyUpdatesAndExit(VelopackAsset? toApply)
        {
            WaitExitThenApplyUpdates(toApply, silent: true, restart: false);
            Locator.Process.Exit(0);
        }

        /// <summary>
        /// This will launch the Velopack updater and tell it to wait for this program to exit gracefully.
        /// You should then clean up any state and exit your app. The updater will apply updates and then
        /// optionally restart your app. The updater will only wait for 60 seconds before giving up.
        /// You can check if there are pending updates by checking <see cref="UpdatePendingRestart"/>.
        /// </summary>
        /// <param name="toApply">The target release to apply. Can be left null to auto-apply the newest downloaded release.</param>
        /// <param name="silent">Configure whether Velopack should show a progress window / dialogs during the updates or not.</param>
        /// <param name="restart">Configure whether Velopack should restart the app after the updates have been applied.</param>
        /// <param name="restartArgs">The arguments to pass to the application when it is restarted.</param>
        public void WaitExitThenApplyUpdates(VelopackAsset? toApply, bool silent = false, bool restart = true, string[]? restartArgs = null)
        {
            UpdateExe.Apply(Locator, toApply, silent, Locator.Process.GetCurrentProcessId(), restart, restartArgs);
        }

        /// <summary>
        /// Removes the packages (.nupkg) that were downloaded for an updater which is too old to prepare an update, except the
        /// provided one. If assetToKeep is null, all packages will be deleted.
        /// </summary>
        protected virtual void CleanPackagesExcept(string? assetToKeep)
        {
            new LegacyUpdater(Locator).DeletePackagesExcept(assetToKeep);
        }

        /// <summary>
        /// Check a package checksum against the one in the release entry, and throws if the checksum does not match.
        /// </summary>
        /// <param name="release">The entry to check</param>
        /// <param name="filePathOverride">The path of the package, if it is not the one that was downloaded for an updater which is too old
        /// to prepare an update.</param>
        protected internal virtual async Task VerifyPackageChecksumAsync(VelopackAsset release, string? filePathOverride = null)
        {
            var targetPackage = new FileInfo(filePathOverride ?? new LegacyUpdater(Locator).FindPackage(release) ?? release.FileName);

            if (!targetPackage.Exists) {
                throw new ChecksumFailedException(targetPackage.FullName, "File doesn't exist.");
            }

            if (targetPackage.Length != release.Size) {
                throw new ChecksumFailedException(targetPackage.FullName, $"Size doesn't match ({targetPackage.Length} != {release.Size}).");
            }

            // SHA1 is required and should always be present in the remote feed.
            // SHA256 is optional and only supported by newer clients, so if it's
            // missing from the remote asset we fall back to verifying SHA1 only.
            var (sha1, sha256) = await IoUtil.CalculateFileSHA1AndSHA256Async(targetPackage.FullName).ConfigureAwait(false);
            if (!string.IsNullOrEmpty(release.SHA256)) {
                if (!sha256.Equals(release.SHA256, StringComparison.Ordinal)) {
                    throw new ChecksumFailedException(targetPackage.FullName, $"SHA256 doesn't match ({release.SHA256} != {sha256}).");
                }
            } else {
                if (!sha1.Equals(release.SHA1, StringComparison.OrdinalIgnoreCase)) {
                    throw new ChecksumFailedException(targetPackage.FullName, $"SHA1 doesn't match ({release.SHA1} != {sha1}).");
                }
            }
        }

        /// <summary>
        /// Throws an exception if the current application is not installed.
        /// </summary>
        protected virtual void EnsureInstalled()
        {
            if (AppId == null || !IsInstalled)
                throw new NotInstalledException();
        }

        /// <summary>
        /// Acquires a globally unique mutex/lock for the current application, to avoid concurrent install/uninstall/update operations.
        /// </summary>
        protected virtual async Task<IDisposable> AcquireUpdateLock()
        {
            var lockPath = StorePaths.GetLockPath(StorePaths.GetStoreDir(Locator), Locator.AppId!);
            Directory.CreateDirectory(Path.GetDirectoryName(lockPath)!);
            var fsLock = new LockFile(lockPath);
            await fsLock.LockAsync().ConfigureAwait(false);
            return fsLock;
        }

        private static IUpdateSource CreateSimpleSource(string urlOrPath)
        {
            if (string.IsNullOrWhiteSpace(urlOrPath)) {
                throw new ArgumentException("Must pass a valid URL or file path to UpdateManager", nameof(urlOrPath));
            }

            if (HttpUtil.IsHttpUrl(urlOrPath)) {
                return new SimpleWebSource(urlOrPath, HttpUtil.CreateDefaultDownloader());
            } else {
                return new SimpleFileSource(new DirectoryInfo(urlOrPath));
            }
        }

        /// <summary>
        /// Debounces progress to even integers, reports only changes, and never reports a value lower than the last one.
        /// The progress delegate may very likely invoke into the client main thread for UI updates, so this reduces the spam.
        /// Safe to call from several threads.
        /// </summary>
        private sealed class ProgressReporter
        {
            private readonly Action<int> _progress;
            private readonly object _lock = new object();
            private int _last;

            public ProgressReporter(Action<int> progress)
            {
                _progress = progress;
            }

            public void Report(int x)
            {
                x = Math.Max(0, Math.Min(100, x));
                int result = (int) (Math.Round(x / 2d, MidpointRounding.AwayFromZero) * 2d);
                lock (_lock) {
                    if (result <= _last) return;
                    _last = result;
                    // invoked under the lock so concurrent fetch workers can never deliver values out of order
                    _progress(result);
                }
            }
        }
    }
}

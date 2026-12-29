using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Exceptions;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Sources;
using Velopack.Util;

namespace Velopack.Staging
{
    /// <summary>
    /// Prepares an update: runs the <c>stage</c> command of the installed updater, which builds the new version of the app, and
    /// downloads what it asks for, until the update is ready. The caller holds the lock of the app.
    /// </summary>
    internal sealed class UpdateDownloader
    {
        private const int MaxRangedRuns = 5;
        private const int MaxWholeRuns = 3;

        /// <summary> The waits before the second and the third attempt to download a whole package. </summary>
        private static readonly TimeSpan[] PackageRetryWaits = { TimeSpan.FromSeconds(2), TimeSpan.FromSeconds(8) };

        private readonly IVelopackLocator _locator;
        private readonly IUpdateSource _source;
        private readonly IVelopackLogger _log;

        /// <summary> Fails if the file at the given path is not the package. </summary>
        public Func<string, Task> VerifyPackage { get; set; } = _ => Task.CompletedTask;

        /// <summary> Waits before something is tried again. Tests replace this. </summary>
        public Func<TimeSpan, CancellationToken, Task> Delay { get; set; } = Task.Delay;

        public UpdateDownloader(IVelopackLocator locator, IUpdateSource source)
        {
            _locator = locator;
            _source = source;
            _log = locator.Log;
        }

        /// <summary> Prepares the update to <paramref name="asset"/>. </summary>
        /// <param name="asset">The package to update to.</param>
        /// <param name="ranged">Whether only the needed parts of the package may be downloaded.</param>
        /// <param name="progress">Called with values from 0 to 100, which can decrease.</param>
        /// <param name="cancelToken">A token to use to cancel the download, which a later call continues.</param>
        public async Task DownloadAsync(VelopackAsset asset, bool ranged, Action<int> progress, CancellationToken cancelToken)
        {
            if (PendingUpdate.Find(_locator)?.IsFor(asset) == true) {
                _log.Info($"The update to {asset.FileName} is ready already.");
                progress(100);
                return;
            }

            ranged &= asset.HasChunkIndex;
            _log.Info($"Downloading the update to {asset.FileName} ({(ranged ? "the parts that differ" : "the whole package")}).");

            var fetcher = new RangeFetcher(_log, _source, asset, Delay);
            var stageProgress = CoreUtil.CreateProgressDelegate(progress, 0, 10);
            var fetchProgress = CoreUtil.CreateProgressDelegate(progress, 10, 85);
            int rangedRuns = 0, wholeRuns = 0;
            while (true) {
                if (ranged && ++rangedRuns > MaxRangedRuns) ranged = false;
                if (!ranged && ++wholeRuns > MaxWholeRuns) {
                    throw new IOException("The update could not be prepared: the updater asked for the package again and again.");
                }

                var run = await StageAsync(asset, ranged, stageProgress, cancelToken).ConfigureAwait(false);
                if (!run.IsSupported) {
                    _log.Info("The updater of this app is older than this version of the library, so it gets the whole package.");
                    await new LegacyUpdater(_locator)
                        .DownloadAsync(asset, VerifyPackage, package => DownloadPackageAsync(asset, package, fetchProgress, cancelToken))
                        .ConfigureAwait(false);
                    progress(100);
                    return;
                }

                if (run.ExitCode == 0) {
                    _log.Info($"The update to {asset.FileName} is ready in '{run.Dir}'.");
                    progress(100);
                    return;
                }

                if (run.ExitCode == 3 && run.NeedsPackage) {
                    await DownloadPackageAsync(asset, Path.Combine(run.Dir!, "package.nupkg"), fetchProgress, cancelToken).ConfigureAwait(false);
                    stageProgress = CoreUtil.CreateProgressDelegate(progress, 85, 99);
                } else if (run.ExitCode == 3) {
                    // the index of the package comes first, it is small and says what else is needed
                    bool isIndex = run.Needs.All(range => range.Offset == asset.ChunkIndexOffset);
                    long total = run.Needs.Sum(range => (long) range.Length);
                    _log.Info($"{total} of {asset.Size} bytes of the package are needed{(isIndex ? " to know what differs" : "")}.");
                    ranged = await fetcher.FetchAsync(
                        run.Needs,
                        Path.Combine(run.Dir!, "ranges.bin"),
                        arrived => {
                            if (!isIndex) fetchProgress((int) (100 * arrived / total));
                        },
                        cancelToken).ConfigureAwait(false);
                    if (!isIndex) stageProgress = CoreUtil.CreateProgressDelegate(progress, 85, 99);
                } else if (run.ExitCode == 2 && ranged) {
                    _log.Warn($"The update cannot be made from parts of the package: {run.Error}");
                    ranged = false;
                } else if (run.ExitCode == 2) {
                    throw new ChecksumFailedException(asset.FileName, $"The package cannot be used: {run.Error}");
                } else {
                    throw new IOException($"The update could not be prepared: {run.Error}");
                }
            }
        }

        private async Task<StageResult> StageAsync(VelopackAsset asset, bool ranged, Action<int> progress, CancellationToken cancelToken)
        {
            var root = StorePaths.GetRoot(_locator);
            var updateExe = StorePaths.OrNull(() => _locator.UpdateExePath);
            if (root == null || !File.Exists(updateExe)) return new StageResult();

            // the updater ends with the process that holds the lock, which is this one whatever the locator says
            using var self = Process.GetCurrentProcess();
            var args = new List<string> {
                "stage", "--rootDir", root, "--storeDir", StorePaths.GetStoreDir(_locator), "--parentPid", self.Id.ToString(),
            };
            if (!ranged) args.Add("--whole");
            return await StageRunner.RunAsync(_log, updateExe!, args, asset, progress, cancelToken).ConfigureAwait(false);
        }

        /// <summary> Downloads and verifies the whole package. It is at <paramref name="path"/> only when it is right. </summary>
        private async Task DownloadPackageAsync(VelopackAsset asset, string path, Action<int> progress, CancellationToken cancelToken)
        {
            var partial = path + ".partial";
            try {
                for (int attempt = 0;; attempt++) {
                    try {
                        File.Delete(partial);
                        await _source.DownloadReleaseEntry(_log, asset, partial, progress, cancelToken).ConfigureAwait(false);
                        await VerifyPackage(partial).ConfigureAwait(false);
                        break;
                    } catch (Exception ex) when (attempt < PackageRetryWaits.Length && !cancelToken.IsCancellationRequested) {
                        _log.Warn(ex, "The download of the package failed, trying again.");
                        await Delay(PackageRetryWaits[attempt], cancelToken).ConfigureAwait(false);
                    }
                }

                IoUtil.MoveFile(partial, path, overwrite: true);
            } finally {
                // a download that failed starts again from nothing
                IoUtil.DeleteFileOrDirectoryHard(partial, throwOnFailure: false, logger: _log);
            }
        }
    }
}

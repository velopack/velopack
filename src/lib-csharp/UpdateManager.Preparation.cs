using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Exceptions;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.NuGet;
using Velopack.Util;

namespace Velopack
{
    public partial class UpdateManager
    {
        /// <summary>
        /// Downloads an update and, when supported, waits for its background preparation.
        /// The release metadata must come from a trusted update source.
        /// </summary>
        /// <returns>True if preparation completed; false if the download succeeded but preparation was unavailable or failed.</returns>
        /// <remarks>
        /// The trusted full package is downloaded; delta reconstruction is not used unless
        /// an independently authenticated target payload identity can be established.
        /// Cancellation is propagated; a failed preparation leaves ordinary apply available.
        /// </remarks>
        public virtual async Task<bool> DownloadUpdatesAndPrepareAsync(
            UpdateInfo updates, Action<int>? progress = null, CancellationToken cancelToken = default)
        {
            if (updates == null) throw new ArgumentNullException(nameof(updates));
            if (updates.TargetFullRelease == null) throw new ArgumentException("Target release is required.", nameof(updates));
            cancelToken.ThrowIfCancellationRequested();
            var target = updates.TargetFullRelease;
            var root = Locator.RootAppDir;
            var packages = Locator.PackagesDir;

            // Non-Windows behavior remains the original download path.
            if (!VelopackRuntimeInfo.IsWindows) {
                await DownloadUpdatesAsync(updates, progress, cancelToken).ConfigureAwait(false);
                cancelToken.ThrowIfCancellationRequested();
                return false;
            }
            if (root == null || packages == null)
                throw new InvalidOperationException("A private root and packages directory are required; no download was attempted.");
            bool defaultPackages = PathUtil.FullPathEquals(packages, Path.Combine(root, "packages"));

            if (String.IsNullOrEmpty(target.FileName)) throw new ArgumentException("The update package needs a file name.", nameof(updates));
            EnsureInstalled();
            var completeFile = Locator.GetLocalPackagePath(target);
            IDisposable rootGuard;
            try {
                // This gate rejects elevated and non-private installations before
                // any updater executable is written or launched, even on fallback.
                rootGuard = defaultPackages
                    ? await ProtectDeltaInputsAsync(root, packages, cancelToken).ConfigureAwait(false)
                    : await ProtectDownloadLocationAsync(root, packages, cancelToken).ConfigureAwait(false);
            } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                throw;
            } catch (Exception ex) {
                throw new InvalidOperationException("The update root is not eligible for safe preparation; no download was attempted.", ex);
            }
            FileStream? verifiedPackage = null;
            FileStream? updaterGuard = null;
            string packageDigest = target.SHA256;
            bool updaterReady = false;
            try {
                if (!defaultPackages || !IsSha256(target.SHA256)) {
                    // A non-default package directory or a SHA-1-only feed cannot
                    // be used for preparation. The legacy method also replaces
                    // Update.exe and can launch patch, so download the full only.
                    await DownloadFullOnlyAsync(target, completeFile, progress ?? (_ => { }), cancelToken).ConfigureAwait(false);
                    cancelToken.ThrowIfCancellationRequested();
                    return false;
                }
                using (await AcquireUpdateLock().ConfigureAwait(false)) {
                    cancelToken.ThrowIfCancellationRequested();
                    if (File.Exists(completeFile)) {
                        try {
                            verifiedPackage = OpenReadPinned(completeFile);
                            if (!await MatchesReleaseAsync(verifiedPackage, target, cancelToken).ConfigureAwait(false)) {
                                verifiedPackage.Dispose();
                                verifiedPackage = null;
                            }
                        } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                            throw;
                        } catch (Exception ex) {
                            verifiedPackage?.Dispose();
                            verifiedPackage = null;
                            Log.Warn(ex, "Unable to verify the existing full package; downloading it again.");
                        }
                    }

                    if (verifiedPackage == null) {
                        var partial = completeFile + "." + Guid.NewGuid().ToString("N") + ".partial";
                        try {
                            await Source.DownloadReleaseEntry(Log, target, partial, progress ?? (_ => { }), cancelToken).ConfigureAwait(false);
                            cancelToken.ThrowIfCancellationRequested();
                            using (var downloaded = OpenReadPinned(partial)) {
                                if (!await MatchesReleaseAsync(downloaded, target, cancelToken).ConfigureAwait(false))
                                    throw new ChecksumFailedException(partial, "Downloaded full package does not match the trusted release metadata.");
                            }
                            IoUtil.MoveFile(partial, completeFile, true);
                            // Re-open and re-verify after the rename, then pin through preparation.
                            verifiedPackage = OpenReadPinned(completeFile);
                            if (!await MatchesReleaseAsync(verifiedPackage, target, cancelToken).ConfigureAwait(false))
                                throw new ChecksumFailedException(completeFile, "Full package changed before preparation.");
                        } finally {
                            try { File.Delete(partial); } catch (Exception ex) { Log.Warn(ex, "Could not remove partial package."); }
                        }
                    }

                    cancelToken.ThrowIfCancellationRequested();
                    var updaterPath = Locator.UpdateExePath;
                    if (updaterPath != null) {
                        try {
                            if (!PathUtil.FullPathEquals(Path.GetDirectoryName(Path.GetFullPath(updaterPath))!, root))
                                throw new IOException("Updater must be a direct child of the protected root.");
                            // Never replace a reparse point or an updater with a
                            // less-trusted writable owner/DACL or hard-link alias.
                            if (File.Exists(updaterPath)) {
                                using (PrivateUpdateRoot.OpenTrustedFile(updaterPath)) { }
                            }
                            updaterReady = await InstallPreparationUpdaterAsync(completeFile, cancelToken).ConfigureAwait(false);
                        } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                            throw;
                        } catch (Exception ex) {
                            Log.Warn(ex, "Updater path is not private; preparation is unavailable.");
                        }
                        if (updaterReady) {
                            try {
                                updaterGuard = await AuthenticateAndPinUpdaterAsync(completeFile, updaterPath, cancelToken).ConfigureAwait(false);
                            } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                                throw;
                            } catch (Exception ex) {
                                updaterReady = false;
                                Log.Warn(ex, "Installed updater is not authenticated; ordinary apply remains available.");
                            }
                        }
                    }
                    CleanPackagesExcept(completeFile);
                }

                // Update.exe takes the same lock, so the child must start after releasing it.
                cancelToken.ThrowIfCancellationRequested();
                if (!updaterReady || Locator.UpdateExePath == null) return false;
                var args = new List<string> {
                    "prepare", "--rootDir", root, "--package", completeFile, "--sha256", packageDigest
                };
                try {
                    int exitCode = await RunUpdateCommandAsync(Locator.UpdateExePath, args, cancelToken).ConfigureAwait(false);
                    cancelToken.ThrowIfCancellationRequested();
                    if (exitCode != 0) Log.Warn($"Background update preparation exited with code {exitCode}.");
                    return exitCode == 0;
                } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                    throw;
                } catch (Exception ex) {
                    Log.Warn(ex, "Background update preparation is unavailable; ordinary apply remains available.");
                    return false;
                }
            } finally {
                verifiedPackage?.Dispose();
                updaterGuard?.Dispose();
                rootGuard.Dispose();
            }
        }

        private async Task DownloadFullOnlyAsync(VelopackAsset target, string completeFile, Action<int> progress,
            CancellationToken cancelToken)
        {
            using (await AcquireUpdateLock().ConfigureAwait(false)) {
                cancelToken.ThrowIfCancellationRequested();
                if (File.Exists(completeFile)) {
                    try {
                        await VerifyFullOnlyAsync(target, completeFile, cancelToken).ConfigureAwait(false);
                        cancelToken.ThrowIfCancellationRequested();
                        return;
                    } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                        throw;
                    } catch (Exception ex) {
                        Log.Warn(ex, "Existing legacy package failed verification; downloading the full package.");
                    }
                }
                var partial = completeFile + "." + Guid.NewGuid().ToString("N") + ".partial";
                try {
                    await Source.DownloadReleaseEntry(Log, target, partial, progress, cancelToken).ConfigureAwait(false);
                    cancelToken.ThrowIfCancellationRequested();
                    await VerifyFullOnlyAsync(target, partial, cancelToken).ConfigureAwait(false);
                    cancelToken.ThrowIfCancellationRequested();
                    IoUtil.MoveFile(partial, completeFile, true);
                    await VerifyFullOnlyAsync(target, completeFile, cancelToken).ConfigureAwait(false);
                } finally {
                    try { File.Delete(partial); } catch (Exception ex) { Log.Warn(ex, "Could not remove partial package."); }
                }
            }
        }

        private async Task VerifyFullOnlyAsync(VelopackAsset target, string path, CancellationToken cancelToken)
        {
            using (var file = PrivateUpdateRoot.OpenTrustedFile(path)) {
                if (IsSha256(target.SHA256)) {
                    if (!await MatchesReleaseAsync(file, target, cancelToken).ConfigureAwait(false))
                        throw new ChecksumFailedException(path, "Full package does not match the trusted release metadata.");
                } else {
                    await VerifyPackageChecksumAsync(target, path).ConfigureAwait(false);
                }
            }
        }

        /// <summary>
        /// Pins and verifies the default installation root before package handling.
        /// Overrides must preserve the same trust boundary.
        /// </summary>
        protected virtual async Task<IDisposable> ProtectDeltaInputsAsync(string root, string packages, CancellationToken cancelToken)
        {
            return await Task.Run<IDisposable>(() => PrivateUpdateRoot.Open(root, packages), cancelToken).ConfigureAwait(false);
        }

        /// <summary>Protects a non-default direct-child package directory for download only.</summary>
        protected virtual async Task<IDisposable> ProtectDownloadLocationAsync(string root, string packages, CancellationToken cancelToken)
        {
            return await Task.Run<IDisposable>(() => PrivateUpdateRoot.OpenDownload(root, packages), cancelToken).ConfigureAwait(false);
        }

        private static bool IsSha256(string? value)
        {
            if (value == null || value.Length != 64) return false;
            foreach (char c in value) {
                if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'))) return false;
            }
            return true;
        }

        private static FileStream OpenReadPinned(string path) =>
            PrivateUpdateRoot.OpenTrustedFile(path);

        private static async Task<FileStream> AuthenticateAndPinUpdaterAsync(string package, string updateExe, CancellationToken cancelToken)
        {
            var updater = PrivateUpdateRoot.OpenTrustedFile(updateExe);
            try {
                var expected = await Task.Run(() => {
                    var bytes = new ZipPackage(package, loadUpdateExe: true).UpdateExeBytes;
                    if (bytes == null) throw new IOException("Authenticated package does not contain an updater.");
                    using var sha = SHA256.Create();
                    return (Length: bytes.Length, Digest: BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", String.Empty));
                }, cancelToken).ConfigureAwait(false);
                if (updater.Length != expected.Length ||
                    !String.Equals(await HashPinnedAsync(updater, cancelToken).ConfigureAwait(false), expected.Digest, StringComparison.OrdinalIgnoreCase))
                    throw new IOException("Installed updater does not match the authenticated package.");
                return updater;
            } catch {
                updater.Dispose();
                throw;
            }
        }

        private static async Task<bool> MatchesReleaseAsync(FileStream file, VelopackAsset release, CancellationToken cancelToken)
        {
            if (file.Length != release.Size) return false;
            string hash = await HashPinnedAsync(file, cancelToken).ConfigureAwait(false);
            return hash.Equals(release.SHA256, StringComparison.OrdinalIgnoreCase);
        }

        private static async Task<string> HashPinnedAsync(FileStream file, CancellationToken cancelToken)
        {
            file.Position = 0;
            using var sha = SHA256.Create();
            var buffer = new byte[81920];
            int count;
            while ((count = await file.ReadAsync(buffer, 0, buffer.Length, cancelToken).ConfigureAwait(false)) != 0)
                sha.TransformBlock(buffer, 0, count, null, 0);
            sha.TransformFinalBlock(Array.Empty<byte>(), 0, 0);
            string hash = BitConverter.ToString(sha.Hash!).Replace("-", String.Empty);
            file.Position = 0;
            return hash;
        }

        /// <summary>Installs the updater from the authenticated full package before preparation.</summary>
        protected virtual async Task<bool> InstallPreparationUpdaterAsync(string package, CancellationToken cancelToken)
        {
            var updateExe = Locator.UpdateExePath;
            if (updateExe == null) return false;
            string temporary = updateExe + "." + Guid.NewGuid().ToString("N") + ".partial";
            try {
                // ZIP parsing and decompression must not block a caller's UI thread.
                var bytes = await Task.Run(() => new ZipPackage(package, loadUpdateExe: true).UpdateExeBytes, cancelToken).ConfigureAwait(false);
                if (bytes == null) return false;
                using (var stream = new FileStream(temporary, FileMode.CreateNew, FileAccess.Write, FileShare.None, 81920, useAsync: true)) {
                    await stream.WriteAsync(bytes, 0, bytes.Length, cancelToken).ConfigureAwait(false);
                }
                cancelToken.ThrowIfCancellationRequested();
                if (File.Exists(updateExe)) {
                    File.Replace(temporary, updateExe, null);
                } else {
                    File.Move(temporary, updateExe);
                }
                return true;
            } catch (OperationCanceledException) when (cancelToken.IsCancellationRequested) {
                throw;
            } catch (Exception ex) {
                Log.Warn(ex, "Unable to install the preparation updater; ordinary apply remains available.");
                return false;
            } finally {
                try { File.Delete(temporary); } catch (Exception ex) { Log.Warn(ex, "Could not remove temporary updater."); }
            }
        }

        /// <summary>Runs an updater command asynchronously. Override to integrate a test process runner.</summary>
        protected virtual async Task<int> RunUpdateCommandAsync(
            string updateExe, IReadOnlyList<string> args, CancellationToken cancelToken)
        {
            cancelToken.ThrowIfCancellationRequested();
            var psi = new ProcessStartInfo(updateExe) { CreateNoWindow = true };
            psi.AppendArgumentListSafe(args, out _);
            using var process = await Task.Run(() => psi.StartRedirectOutputToILogger(Log, VelopackLogLevel.Debug)).ConfigureAwait(false);
            using var registration = cancelToken.Register(() => {
                try {
                    if (!process.HasExited) process.Kill();
                } catch (Exception ex) {
                    Log.Warn(ex, "Unable to stop the update preparation process.");
                }
            });
            int exitCode = await process.GetExitCodeAsync().ConfigureAwait(false);
            cancelToken.ThrowIfCancellationRequested();
            return exitCode;
        }
    }
}

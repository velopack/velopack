using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Principal;
using System.Threading.Tasks;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.NuGet;
using Velopack.Util;

namespace Velopack.Staging
{
    /// <summary>
    /// Updates an app whose updater is older than this library and cannot build an update itself: the whole package is kept in
    /// a folder of its own until the <c>apply</c> command installs it. The new version brings a new updater, which deletes the folder.
    /// </summary>
    internal sealed class LegacyUpdater
    {
        private readonly IVelopackLocator _locator;

        /// <summary> Where a package can be, the preferred place first. </summary>
        private readonly List<string> _folders = new();

        /// <summary> The one of the folders that is in the root of the app, which only Windows has. </summary>
        private readonly string? _folderInRoot;

        public LegacyUpdater(IVelopackLocator locator) : this(locator, IsElevated())
        {
        }

        internal LegacyUpdater(IVelopackLocator locator, bool elevated)
        {
            _locator = locator;
            var root = VelopackRuntimeInfo.IsWindows ? StorePaths.GetRoot(locator) : null;
            if (root != null) _folders.Add(_folderInRoot = Path.Combine(root, ".velopack-legacy"));
            // an elevated process installs nothing from a place that the user can write
            if (root == null || !elevated) {
                _folders.Add(Path.Combine(StorePaths.GetAppDir(StorePaths.GetStoreDir(locator), locator.AppId!), "legacy"));
            }
        }

        /// <summary> The path of the package of <paramref name="asset"/>, or null if it was not downloaded. </summary>
        public string? FindPackage(VelopackAsset asset)
        {
            return _folders.Select(folder => GetPackagePath(folder, asset)).FirstOrDefault(File.Exists);
        }

        /// <summary> The package with the highest version above the installed one. </summary>
        public VelopackAsset? FindPending()
        {
            return _folders.SelectMany(GetPackages)
                .Where(asset => asset.Version > _locator.CurrentlyInstalledVersion)
                .OrderByDescending(asset => asset.Version)
                .FirstOrDefault();
        }

        /// <summary>
        /// Downloads the package of <paramref name="asset"/> with <paramref name="download"/>, which gets the path to write,
        /// unless it is there already and <paramref name="verify"/> accepts it. On Windows its updater is extracted too, because
        /// that one has to install it.
        /// </summary>
        public async Task DownloadAsync(VelopackAsset asset, Func<string, Task> verify, Func<string, Task> download)
        {
            var folder = _folders.FirstOrDefault(f => File.Exists(GetPackagePath(f, asset))) ?? MakeFolder();
            var package = GetPackagePath(folder, asset);
            if (!await IsPackageAsync(package, verify).ConfigureAwait(false)) {
                await download(package).ConfigureAwait(false);
            }

            DeletePackagesExcept(package);
            if (VelopackRuntimeInfo.IsWindows) {
                // In the root it takes the place of the installed updater, because one that is too old to know --rootDir
                // finds the app only from there. That one has just run, so antivirus can still hold it.
                var updaterPath = folder == _folderInRoot ? StorePaths.OrNull(() => _locator.UpdateExePath) : Path.Combine(folder, "Update.exe");
                try {
                    var updater = new ZipPackage(package, loadUpdateExe: true).UpdateExeBytes;
                    if (updater != null && updaterPath != null) IoUtil.Retry(() => File.WriteAllBytes(updaterPath, updater));
                } catch (Exception ex) {
                    _locator.Log.Error(ex, "Failed to extract the updater of the package.");
                }
            }
        }

        /// <summary> Whether the file is there and is the package: a release can be published again under the same name. </summary>
        private async Task<bool> IsPackageAsync(string package, Func<string, Task> verify)
        {
            if (!File.Exists(package)) return false;
            try {
                await verify(package).ConfigureAwait(false);
                return true;
            } catch (Exception ex) {
                _locator.Log.Warn(ex, $"The package '{package}' is not the one of the feed, so it is downloaded again.");
                return false;
            }
        }

        /// <summary> The updater that installs <paramref name="package"/>: the one that was extracted beside it, or the installed one. </summary>
        public string? GetUpdater(string package)
        {
            var extracted = Path.Combine(Path.GetDirectoryName(package)!, "Update.exe");
            return File.Exists(extracted) ? extracted : StorePaths.OrNull(() => _locator.UpdateExePath);
        }

        public void DeletePackagesExcept(string? package)
        {
            foreach (var file in _folders.Where(Directory.Exists).SelectMany(folder => Directory.GetFiles(folder, "*.nupkg"))) {
                if (package == null || !PathUtil.FullPathEquals(file, package)) {
                    IoUtil.DeleteFileOrDirectoryHard(file, throwOnFailure: false, logger: _locator.Log);
                }
            }
        }

        /// <summary> Deletes the folders when nothing in them is newer than the installed app, unless another process is downloading. </summary>
        public void CleanUp()
        {
            var folders = _folders.Where(Directory.Exists).ToList();
            if (folders.Count == 0) return;
            using var appLock = new LockFile(StorePaths.GetLockPath(StorePaths.GetStoreDir(_locator), _locator.AppId!));
            if (!appLock.TryLock() || FindPending() != null) return;
            foreach (var folder in folders) {
                IoUtil.DeleteFileOrDirectoryHard(folder, throwOnFailure: false, logger: _locator.Log);
            }
        }

        /// <summary> Creates the first of the folders that this user can write. </summary>
        private string MakeFolder()
        {
            return _folders.FirstOrDefault(TryMake)
                ?? throw new UnauthorizedAccessException($"This user cannot write to '{string.Join("' or '", _folders)}'.");
        }

        private static bool TryMake(string folder)
        {
            try {
                Directory.CreateDirectory(folder);
            } catch (UnauthorizedAccessException) {
                return false;
            }

            // it can be there from an elevated run
            return PathUtil.IsDirectoryWritable(folder);
        }

        private IEnumerable<VelopackAsset> GetPackages(string folder)
        {
            if (!Directory.Exists(folder)) yield break;
            foreach (var file in Directory.GetFiles(folder, "*.nupkg")) {
                VelopackAsset asset;
                try {
                    asset = VelopackAsset.FromNupkgNoChecksum(file);
                } catch (Exception ex) {
                    _locator.Log.Warn(ex, $"The package '{file}' cannot be read.");
                    continue;
                }

                yield return asset;
            }
        }

        // the feed decides the file name, which must not lead out of the folder
        private static string GetPackagePath(string folder, VelopackAsset asset) => Path.Combine(folder, PathUtil.GetSafeFilename(asset.FileName));

        private static bool IsElevated()
        {
            if (!VelopackRuntimeInfo.IsWindows) return false;
            using var identity = WindowsIdentity.GetCurrent();
            return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        }
    }
}

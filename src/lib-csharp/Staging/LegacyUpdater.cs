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

        public LegacyUpdater(IVelopackLocator locator) : this(locator, IsElevated())
        {
        }

        internal LegacyUpdater(IVelopackLocator locator, bool elevated)
        {
            _locator = locator;
            var root = VelopackRuntimeInfo.IsWindows ? StorePaths.GetRoot(locator) : null;
            if (root != null) _folders.Add(Path.Combine(root, ".velopack-legacy"));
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
                .Where(asset => asset.Type == VelopackAssetType.Full && asset.Version > _locator.CurrentlyInstalledVersion)
                .OrderByDescending(asset => asset.Version)
                .FirstOrDefault();
        }

        /// <summary>
        /// Downloads the package of <paramref name="asset"/> with <paramref name="download"/>, which gets the path to write. On
        /// Windows its updater is extracted beside it, because that one has to install it.
        /// </summary>
        public async Task DownloadAsync(VelopackAsset asset, Func<string, Task> download)
        {
            if (FindPackage(asset) is { } existing) {
                _locator.Log.Info($"The package is already there: '{existing}'.");
                return;
            }

            var package = GetPackagePath(MakeFolder(), asset);
            await download(package).ConfigureAwait(false);
            DeletePackagesExcept(package);
            if (VelopackRuntimeInfo.IsWindows) {
                try {
                    var updater = new ZipPackage(package, loadUpdateExe: true).UpdateExeBytes;
                    if (updater != null) File.WriteAllBytes(GetUpdaterPath(package), updater);
                } catch (Exception ex) {
                    _locator.Log.Error(ex, "Failed to extract the updater of the package.");
                }
            }
        }

        /// <summary> The updater that installs <paramref name="package"/>: the one that was extracted from it, or the installed one. </summary>
        public string? GetUpdater(string package)
        {
            var extracted = GetUpdaterPath(package);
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
            if (folders.Count == 0 || FindPending() != null) return;
            using var appLock = new LockFile(StorePaths.GetLockPath(StorePaths.GetStoreDir(_locator), _locator.AppId!));
            if (!appLock.TryLock()) return;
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

        private static string GetUpdaterPath(string package) => Path.Combine(Path.GetDirectoryName(package)!, "Update.exe");

        private static bool IsElevated()
        {
            if (!VelopackRuntimeInfo.IsWindows) return false;
            using var identity = WindowsIdentity.GetCurrent();
            return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        }
    }
}

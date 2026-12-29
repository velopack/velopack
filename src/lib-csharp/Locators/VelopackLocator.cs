using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using Velopack.Logging;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack.Locators
{
    /// <summary>
    /// A base class describing where Velopack can find key folders and files.
    /// </summary>
    public abstract class VelopackLocator : IVelopackLocator
    {
        private static IVelopackLocator? _current;

        /// <summary>
        /// The default log file name for Velopack.
        /// </summary>
        protected const string DefaultLoggingFileName = "velopack.log";

        /// <summary>
        /// Check if a VelopackLocator has been set for the current process.
        /// </summary>
        public static bool IsCurrentSet => _current != null;

        /// <summary>
        /// Get the current locator in use, this process-wide locator can be set/overridden during VelopackApp.Build().
        /// Alternatively, most methods which use locators also accept an IVelopackLocator as a parameter.
        /// </summary>
        public static IVelopackLocator Current {
            get {
                if (_current == null)
                    throw new InvalidOperationException(
                        $"No VelopackLocator has been set. Either call {nameof(VelopackApp)}.{nameof(VelopackApp.Build)}().Run() " +
                        $"or provide {nameof(IVelopackLocator)} as a method parameter.");
                return _current;
            }
        }

        /// <summary> Create a new default locator based on the current operating system. </summary>
        public static IVelopackLocator CreateDefaultForPlatform(IProcessImpl? processImpl = null, IVelopackLogger? logger = null)
        {
            if (VelopackRuntimeInfo.IsWindows)
                return new WindowsVelopackLocator(processImpl, logger);

            if (VelopackRuntimeInfo.IsOSX)
                return new OsxVelopackLocator(processImpl, logger);

            if (VelopackRuntimeInfo.IsLinux)
                return new LinuxVelopackLocator(processImpl, logger);

            throw new PlatformNotSupportedException($"OS platform '{VelopackRuntimeInfo.SystemOs.GetOsLongName()}' is not supported.");
        }

        internal static void SetCurrentLocator(IVelopackLocator locator)
        {
            _current = locator;
        }

        internal static IVelopackLocator GetCurrentOrCreateDefault(IProcessImpl? processImpl = null, IVelopackLogger? logger = null)
        {
            _current ??= CreateDefaultForPlatform(processImpl, logger);
            return _current;
        }

        /// <inheritdoc/>
        public abstract string? AppId { get; }

        /// <inheritdoc/>
        public abstract string? RootAppDir { get; }

        /// <inheritdoc/>
        public virtual string? PackagesDir => StorePaths.GetDefaultStoreDir();

        /// <inheritdoc/>
        [Obsolete("Velopack no longer keeps temporary files of the app. This is the temporary folder of the OS.")]
        public virtual string? AppTempDir => Path.GetTempPath();

        /// <inheritdoc/>
        public abstract string? UpdateExePath { get; }

        /// <inheritdoc/>
        public abstract string? AppContentDir { get; }

        /// <inheritdoc/>
        public abstract string? Channel { get; }

        /// <inheritdoc/>
        public virtual string? AppUserModelId => AppId != null ? CoreUtil.GetAppUserModelId(AppId) : null;

        /// <inheritdoc/>
        public virtual IVelopackLogger Log => ((IVelopackLogger?) CombinedLogger) ?? new NullVelopackLogger();

        /// <inheritdoc/>
        public virtual bool IsPortable => false;

        /// <inheritdoc/>
        public abstract IProcessImpl Process { get; }

        /// <inheritdoc/>
        public virtual string? ThisExeRelativePath {
            get {
                if (AppContentDir == null) return null;
                var path = Process.GetCurrentProcessPath();
                if (path.StartsWith(AppContentDir, StringComparison.OrdinalIgnoreCase)) {
                    return path.Substring(AppContentDir.Length + 1);
                } else {
                    throw new InvalidOperationException(path + " is not contained in " + AppContentDir);
                }
            }
        }

        /// <inheritdoc/>
        public abstract SemanticVersion? CurrentlyInstalledVersion { get; }

        /// <summary>
        /// The release notes (markdown) of the currently installed version, as provided to 'vpk pack --releaseNotes'.
        /// Null if the app is not installed or the release was packed without release notes.
        /// </summary>
        public virtual string? CurrentReleaseNotesMarkdown => null;

        /// <summary>
        /// The release notes (rendered HTML) of the currently installed version, as provided to 'vpk pack --releaseNotes'.
        /// Null if the app is not installed or the release was packed without release notes.
        /// </summary>
        public virtual string? CurrentReleaseNotesHtml => null;

        internal CombinedVelopackLogger? CombinedLogger { get; set; }

        /// <inheritdoc/>
        public void AddLogger(IVelopackLogger logger)
        {
            CombinedLogger?.Add(logger);
        }

        /// <inheritdoc/>
        [Obsolete("Packages are no longer kept. See UpdateManager.UpdatePendingRestart for the update that is ready.")]
        public virtual List<VelopackAsset> GetLocalPackages() => new();

        /// <inheritdoc/>
        [Obsolete("Packages are no longer kept. See UpdateManager.UpdatePendingRestart for the update that is ready.")]
        public virtual VelopackAsset? GetLatestLocalFullPackage() => null;

        /// <summary>
        /// Given a base dir and a directory name, will create a new sub directory of that name.
        /// Will return null if baseDir is null, or if baseDir does not exist. 
        /// </summary>
        protected static string? CreateSubDirIfDoesNotExist(string? baseDir, string? newDir)
        {
            if (String.IsNullOrEmpty(baseDir) || string.IsNullOrEmpty(newDir)) return null;
            var infoBase = new DirectoryInfo(baseDir);
            if (!infoBase.Exists) return null;
            var info = new DirectoryInfo(Path.Combine(baseDir, newDir));
            if (!info.Exists) info.Create();
            return info.FullName;
        }

        /// <inheritdoc/>
        public Guid? GetOrCreateStagedUserId()
        {
            if (AppId == null) return null;
            var store = StorePaths.GetStoreDir(this);
            var stagedUserIdFile = Path.Combine(StorePaths.GetAppDir(store, AppId), ".betaId");
            if (TryReadStagedUserId(stagedUserIdFile, out var ret)) {
                Log.Info($"Loaded existing staging userId: {ret} from {stagedUserIdFile}");
                return ret;
            }

            var root = StorePaths.OrNull(() => RootAppDir);
            var oldFiles = StorePaths.GetOldPackagesDirs(store, AppId, root).Select(dir => Path.Combine(dir, ".betaId"));
            if (!oldFiles.Any(file => TryReadStagedUserId(file, out ret))) {
                ret = Guid.NewGuid();
            }

            try {
                Directory.CreateDirectory(Path.GetDirectoryName(stagedUserIdFile)!);
                File.WriteAllText(stagedUserIdFile, ret.ToString("N")); // without a byte order mark
                Log.Info($"Wrote staging userId {ret} to {stagedUserIdFile}");
                return ret;
            } catch (Exception ex) {
                Log.Warn(ex, "Couldn't write out staging userId.");
                return null;
            }
        }

        private bool TryReadStagedUserId(string file, out Guid id)
        {
            id = Guid.Empty;
            try {
                return File.Exists(file) && Guid.TryParse(File.ReadAllText(file).Trim(), out id);
            } catch (Exception ex) {
                Log.Debug(ex, $"Couldn't read the staging userId in '{file}'.");
                return false;
            }
        }
    }
}
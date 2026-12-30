using System;
using System.IO;
using System.Threading;
using Velopack.Staging;

namespace Velopack.Util
{
    /// <summary>
    /// Hands out temporary files and directories. While one is in use, this process holds the lock file "{name}.lock" beside it,
    /// so what a killed process left behind can be told apart from what is in use, and is deleted by <see cref="Sweep"/>.
    /// </summary>
    internal static class TempUtil
    {
        private static int _swept;

        public static string GetDefaultTempBaseDirectory()
        {
            var tempDir = Environment.GetEnvironmentVariable("VELOPACK_TEMP");
            if (string.IsNullOrWhiteSpace(tempDir)) {
                // the temp folder can be shared by all users on Linux, and one user can not write to the folder of another
                var name = VelopackRuntimeInfo.IsWindows ? "velopack" : "velopack-" + Environment.UserName;
                tempDir = Path.Combine(Path.GetTempPath(), name);
            }

            return Directory.CreateDirectory(tempDir!).FullName;
        }

        public static IDisposable GetTempDirectory(out string newTempDirectory)
        {
            var disp = GetTempFileName(out newTempDirectory);
            Directory.CreateDirectory(newTempDirectory);
            return disp;
        }

        /// <summary>
        /// Returns a path where nothing exists yet. Whatever the caller creates there is deleted on dispose.
        /// </summary>
        public static IDisposable GetTempFileName(out string newTempFile)
        {
            var tempDir = GetDefaultTempBaseDirectory();
            if (_swept == 0) {
                if (string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("VELOPACK_TEMP"))) {
                    StorePaths.CheckOwner(tempDir);
                }

                if (Interlocked.Exchange(ref _swept, 1) == 0) {
                    Sweep(tempDir);
                }
            }

            var path = Path.Combine(tempDir, Guid.NewGuid().ToString("N"));
            var lockFile = new LockFile(path + ".lock");
            lockFile.LockAsync().GetAwaiter().GetResult();
            newTempFile = path;
            return Disposable.Create(() => Delete(path, lockFile));
        }

        /// <summary>
        /// Deletes the temporary files and directories in <paramref name="tempDir"/> that nobody holds.
        /// </summary>
        public static void Sweep(string tempDir)
        {
            foreach (var lockPath in Directory.GetFiles(tempDir, "*.lock")) {
                // VELOPACK_TEMP can be a folder with lock files of other programs
                if (!Guid.TryParseExact(Path.GetFileNameWithoutExtension(lockPath), "N", out _)) {
                    continue;
                }

                var lockFile = new LockFile(lockPath);
                if (lockFile.TryLock()) {
                    Delete(Path.ChangeExtension(lockPath, null), lockFile);
                }
            }
        }

        // the lock file stays when the entry could not be deleted, so a later sweep tries again
        private static void Delete(string path, LockFile lockFile)
        {
            var deleted = IoUtil.DeleteFileOrDirectoryHard(path, throwOnFailure: false);
            lockFile.Dispose();
            if (deleted) {
                IoUtil.DeleteFileOrDirectoryHard(path + ".lock", throwOnFailure: false);
            }
        }
    }
}

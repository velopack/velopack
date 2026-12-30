using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack
{
    /// <summary>
    /// A static helper class to assist in running Update.exe CLI commands. You probably should not invoke this directly, 
    /// instead you should use the relevant methods on <see cref="UpdateManager"/>. For example: 
    /// <see cref="UpdateManager.ApplyUpdatesAndExit(VelopackAsset)"/>, or <see cref="UpdateManager.ApplyUpdatesAndRestart(VelopackAsset, string[])"/>.
    /// </summary>
    public static class UpdateExe
    {
        /// <summary>
        /// Runs Update.exe in the current working directory with the 'start' command which will simply start the application.
        /// Combined with the `waitForExit` parameter, this can be used to gracefully restart the application.
        /// </summary>
        /// <param name="waitPid">Optionally wait for the specified process to exit before continuing.</param>
        /// <param name="locator">The locator to use to find the path to Update.exe.</param>
        /// <param name="startArgs">The arguments to pass to the application when it is restarted.</param>
        public static void Start(IVelopackLocator? locator = null, uint waitPid = 0, string[]? startArgs = null)
        {
            locator ??= VelopackLocator.Current;

            var args = new List<string>();
            args.Add("start");

            if (waitPid > 0) {
                args.Add("--waitPid");
                args.Add(waitPid.ToString());
            }

            if (startArgs != null && startArgs.Length > 0) {
                args.Add("--");
                foreach (var a in startArgs) {
                    args.Add(a);
                }
            }

            var updatePath = locator.UpdateExePath!;
            var workingDir = Path.GetDirectoryName(updatePath)!;
            locator.Process.StartProcess(updatePath, args, workingDir, false);
            locator.Log.Info("Update.exe [start] executed successfully.");
        }

        /// <summary>
        /// Runs Update.exe to apply an update that was downloaded, optionally restarting the application.
        /// </summary>
        /// <param name="silent">If true, no dialogs will be shown during the update process. This could result 
        /// in an update failing to install, such as when we need to ask the user for permission to install 
        /// a new framework dependency.</param>
        /// <param name="restart">If true, restarts the application after updates are applied (or if they failed)</param>
        /// <param name="locator">The locator to use to find the path to Update.exe and the downloaded update.</param>
        /// <param name="toApply">The update you wish to apply. Can be left null to apply the update that is ready, or only restart
        /// the application if there is none.</param>
        /// <param name="waitPid">Optionally wait for the specified process to exit before continuing.</param>
        /// <param name="restartArgs">The arguments to pass to the application when it is restarted.</param>
        public static void Apply(IVelopackLocator? locator, VelopackAsset? toApply, bool silent, uint waitPid, bool restart,
            string[]? restartArgs = null)
        {
            locator ??= VelopackLocator.Current;
            var store = StorePaths.GetStoreDir(locator);
            StorePaths.CheckOwner(store);

            var updatePath = StorePaths.OrNull(() => locator.UpdateExePath);
            var args = new List<string>();
            if (silent) args.Add("--silent");
            var places = new List<string>();

            var pending = PendingUpdate.Find(locator);
            if (pending != null && (toApply == null || pending.IsFor(toApply))) {
                args.AddRange(new[] { "apply-prepared", "--id", pending.Id });
                places.AddRange(new[] { "--rootDir", locator.RootAppDir!, "--storeDir", store });
            } else {
                var legacy = new LegacyUpdater(locator);
                toApply ??= legacy.FindPending();
                if (toApply == null) {
                    // without a package, "apply" would look for one by itself
                    if (restart) Start(locator, waitPid, restartArgs);
                    return;
                }

                var package = legacy.FindPackage(toApply)
                    ?? throw new InvalidOperationException($"The update {toApply.Version} was not downloaded, or not for the installed version.");
                // one that the start of the app found has no checksum of a feed
                if (!string.IsNullOrEmpty(toApply.SHA1) || !string.IsNullOrEmpty(toApply.SHA256)) {
                    UpdateManager.VerifyChecksumAsync(toApply, package).GetAwaiterResult();
                }

                args.AddRange(new[] { "apply", "--package", package });
                // On Linux every updater finds the app from its own path, and those of vpk 1.0 and 1.1 do not find it in an AppImage file.
                if (!VelopackRuntimeInfo.IsLinux) places.AddRange(new[] { "--rootDir", locator.RootAppDir! });
                places.AddRange(new[] { "--packageDir", Path.GetDirectoryName(package)! });
                updatePath = legacy.PrepareUpdater(package);
            }

            if (waitPid > 0) {
                args.Add("--waitPid");
                args.Add(waitPid.ToString());
            }

            if (!restart) args.Add("--norestart"); // restarting is now the default Update.exe behavior

            // an updater that is too old to know one of these reads no argument after it, so they come last
            args.AddRange(places);

            if (restart && restartArgs != null && restartArgs.Length > 0) {
                args.Add("--");
                foreach (var a in restartArgs) {
                    args.Add(a);
                }
            }

            if (string.IsNullOrEmpty(updatePath) || !File.Exists(updatePath)) {
                throw new FileNotFoundException("Cannot find Update.exe to apply updates.", updatePath);
            }

            var workingDir = Path.GetDirectoryName(updatePath)!;
            locator.Process.StartProcess(updatePath!, args, workingDir, false);
            locator.Log.Info("Update.exe was started to apply updates.");
        }

        /// <summary>
        /// Makes the updater executable. The updater of macOS apps with Velopack 0.0.359 does not recognise a universal binary,
        /// so it installs this version with an updater that cannot be started. No other library is that old.
        /// </summary>
        internal static void EnsureExecutable(IVelopackLocator locator)
        {
            const int X_OK = 1;
            var updatePath = StorePaths.OrNull(() => locator.UpdateExePath);
            if (VelopackRuntimeInfo.IsWindows || !File.Exists(updatePath) || access(updatePath!, X_OK) == 0) return;
            if (chmod(updatePath!, Convert.ToInt32("755", 8)) != 0) {
                locator.Log.Warn($"Failed to make '{updatePath}' executable, errno: {Marshal.GetLastWin32Error()}");
            }
        }

        [DllImport("libc", SetLastError = true)]
        private static extern int access(string path, int mode);

        [DllImport("libc", SetLastError = true)]
        private static extern int chmod(string path, int mode);

        /// <summary>
        /// Lets the updater delete what no app of this user needs any more: on the first run, and then once a day.
        /// </summary>
        internal static void SweepIfDue(IVelopackLocator locator, bool firstRun)
        {
            var store = StorePaths.GetStoreDir(locator);
            var updatePath = StorePaths.OrNull(() => locator.UpdateExePath);
            var lastSweep = File.GetLastWriteTimeUtc(Path.Combine(store, "sweep.stamp"));
            if (!File.Exists(updatePath) || (!firstRun && DateTime.UtcNow - lastSweep < TimeSpan.FromDays(1))) return;

            StorePaths.CheckOwner(store);
            // the sweep deletes the place where earlier versions kept it
            locator.GetOrCreateStagedUserId();

            // its log must not get into the output of the app, so it is redirected to nowhere
            var psi = new ProcessStartInfo(updatePath!) {
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardInput = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
            };
            psi.AppendArgumentListSafe(new[] { "sweep", "--storeDir", store, "--rootDir", locator.RootAppDir! }, out var debugArgs);
            locator.Log.Debug($"Running: {updatePath} {debugArgs}");
            using var process = Process.Start(psi)!;
            process.StandardInput.Dispose();
            process.StandardOutput.Dispose();
            process.StandardError.Dispose();
        }
    }
}

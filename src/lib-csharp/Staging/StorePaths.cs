using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Velopack.Locators;
using Velopack.Util;

namespace Velopack.Staging
{
    /// <summary>
    /// The store: the per-user directory with the small state of every Velopack app. The update binary has the same rules
    /// (<c>src/lib-rust/src/store.rs</c>).
    /// </summary>
    internal static class StorePaths
    {
        /// <summary> The default store of this user, or null if the user has no home directory. </summary>
        public static string? GetDefaultStoreDir()
        {
            if (VelopackRuntimeInfo.IsWindows) {
                var localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                return string.IsNullOrEmpty(localAppData) ? null : Path.Combine(localAppData, "velopack");
            }

            // the XDG specification says to ignore a relative path
            var stateHome = Environment.GetEnvironmentVariable("XDG_STATE_HOME");
            if (VelopackRuntimeInfo.IsLinux && !string.IsNullOrEmpty(stateHome) && Path.IsPathRooted(stateHome)) {
                return Path.Combine(stateHome, "velopack");
            }

            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            if (string.IsNullOrEmpty(home)) return null;
            return VelopackRuntimeInfo.IsOSX
                ? Path.Combine(home, "Library", "Application Support", "velopack")
                : Path.Combine(home, ".local", "state", "velopack");
        }

        /// <summary> The store of <paramref name="locator"/>: its packages directory, or the default store if it has none. </summary>
        public static string GetStoreDir(IVelopackLocator locator)
        {
            var overridden = OrNull(() => locator.PackagesDir);
            return !string.IsNullOrEmpty(overridden)
                ? overridden!
                : GetDefaultStoreDir() ?? throw new InvalidOperationException("The home directory of this user was not found.");
        }

        /// <summary> The directory in the store for the small state of one app. </summary>
        public static string GetAppDir(string store, string appId) => Path.Combine(store, "apps", appId);

        /// <summary> The lock of an app. Whoever downloads, applies or removes an update of the app holds it. </summary>
        public static string GetLockPath(string store, string appId) => Path.Combine(GetAppDir(store, appId), "lock");

        /// <summary>
        /// Fails when the store belongs to another user, as under a <c>sudo</c> that keeps <c>$HOME</c>: what is written there
        /// would lock that user out of their own updates.
        /// </summary>
        public static void CheckOwner(string store)
        {
            if (VelopackRuntimeInfo.IsWindows || !Directory.Exists(store) || IsOwnedByUser(store)) return;
            throw new InvalidOperationException(
                $"The Velopack directory '{store}' belongs to another user. Updates are not possible as this user.");
        }

        /// <summary> Whether <paramref name="dir"/> exists and belongs to this user. Linux and macOS only. </summary>
        private static bool IsOwnedByUser(string dir)
        {
            // .NET cannot tell the owner of a directory
            var psi = new ProcessStartInfo("/bin/sh") { UseShellExecute = false };
            psi.AppendArgumentListSafe(new[] { "-c", "test -O \"$0\"", dir }, out _);
            using var process = Process.Start(psi)!;
            process.WaitForExit();
            return process.ExitCode == 0;
        }

        /// <summary>
        /// The root of the app as records have it: on Linux and macOS with links resolved, so an app started through a link is
        /// the same install. Null if the locator has none.
        /// </summary>
        public static string? GetRoot(IVelopackLocator locator)
        {
            var root = OrNull(() => locator.RootAppDir);
            return string.IsNullOrEmpty(root) ? null : ResolveLinks(root!);
        }

        /// <summary> Whether the root of a record is <paramref name="root"/>. </summary>
        public static bool IsSameRoot(string recorded, string root)
        {
            var comparison = VelopackRuntimeInfo.IsLinux ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;
            return PathUtil.NormalizePath(recorded).Equals(PathUtil.NormalizePath(root), comparison);
        }

        /// <summary>
        /// Identifies the app that is installed at <paramref name="root"/> by the size and the time of its manifest file, on Linux
        /// of the AppImage: <c>{size}:{seconds since 1970}</c>, or an empty string when there is no complete app.
        /// </summary>
        public static string GetBaseStamp(string root)
        {
            var manifest = VelopackRuntimeInfo.IsWindows ? Path.Combine(root, "current", CoreUtil.SpecVersionFileName)
                : VelopackRuntimeInfo.IsOSX ? Path.Combine(root, "Contents", "MacOS", CoreUtil.SpecVersionFileName)
                : root;
            // the manifest of a bundle is a link, and .NET would return the size and the time of the link itself
            var file = new FileInfo(ResolveLinks(manifest));
            if (!file.Exists) return "";
            var sinceEpoch = file.LastWriteTimeUtc - new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc);
            return $"{file.Length}:{sinceEpoch.Ticks / TimeSpan.TicksPerSecond}";
        }

        /// <summary> Where Velopack 1.x kept the packages of an app. An install that was made with it has its staging id there. </summary>
        public static IEnumerable<string> GetOldPackagesDirs(string store, string appId, string? root)
        {
            yield return store; // an overridden store was the packages directory
            if (VelopackRuntimeInfo.IsWindows) {
                if (root != null) yield return Path.Combine(root, "packages");
                yield return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), appId, "packages");
            } else if (VelopackRuntimeInfo.IsOSX) {
                yield return Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Library", "Caches", "velopack", appId, "packages");
            } else {
                // any user can create it there
                var dir = Path.Combine("/var/tmp/velopack", appId, "packages");
                if (Directory.Exists(dir) && IsOwnedByUser(dir)) yield return dir;
            }
        }

        /// <summary> A path of a locator, or null if the locator does not have it (<see cref="TestVelopackLocator"/> throws). </summary>
        public static string? OrNull(Func<string?> path)
        {
            try {
                return path();
            } catch (NotSupportedException) {
                return null;
            }
        }

        /// <summary> The real path of <paramref name="path"/> on Linux and macOS, or the path itself if it does not exist. </summary>
        private static string ResolveLinks(string path)
        {
            if (VelopackRuntimeInfo.IsWindows) return path;
            var resolved = new byte[4096 + 1]; // PATH_MAX of Linux, which is the larger one
            return realpath(path, resolved) == IntPtr.Zero ? path : Encoding.UTF8.GetString(resolved, 0, Array.IndexOf(resolved, (byte) 0));
        }

        [DllImport("libc", SetLastError = true)]
        private static extern IntPtr realpath(string path, byte[] resolved);
    }
}

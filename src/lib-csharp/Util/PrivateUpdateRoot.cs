using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace Velopack.Util
{
    // Mirrors the updater's conservative private-root gate for the brief period
    // before starting secure-patch. Handles pin every checked path until it exits.
    internal sealed class PrivateUpdateRoot : IDisposable
    {
        private const uint GenericRead = 0x80000000;
        private const uint OpenExisting = 3;
        private const uint OpenReparsePoint = 0x00200000;
        private const uint BackupSemantics = 0x02000000;
        private const uint Overlapped = 0x40000000;
        private const uint ReparsePoint = 0x400;
        private const uint DirectoryAttribute = 0x10;
        private const uint RootDangerous = 0x500d0156;
        private const uint AncestorDangerous = 0x500d0150;
        private readonly List<SafeFileHandle> _directories = new List<SafeFileHandle>();

        private PrivateUpdateRoot() { }

        public static PrivateUpdateRoot Open(string root, string packages) => OpenCore(root, packages, requireDefaultPackages: true);

        /// <summary>
        /// Permit a private direct-child package directory for download only.
        /// This does not make it eligible for prepared activation.
        /// </summary>
        public static PrivateUpdateRoot OpenDownload(string root, string packages) => OpenCore(root, packages, requireDefaultPackages: false);

        private static PrivateUpdateRoot OpenCore(string root, string packages, bool requireDefaultPackages)
        {
            var guard = new PrivateUpdateRoot();
            try {
                var normalizedRoot = Path.GetFullPath(root).TrimEnd(Path.DirectorySeparatorChar);
                var normalizedPackages = Path.GetFullPath(packages).TrimEnd(Path.DirectorySeparatorChar);
                if (normalizedRoot.Length <= 2)
                    throw new IOException("Secure patch requires an installation directory below the volume root.");
                if (requireDefaultPackages && !PathUtil.FullPathEquals(normalizedPackages, Path.Combine(normalizedRoot, "packages")))
                    throw new IOException("Secure patch requires the default packages directory.");
                if (!requireDefaultPackages &&
                    !PathUtil.FullPathEquals(Path.GetDirectoryName(normalizedPackages)!, normalizedRoot))
                    throw new IOException("Download requires a package directory directly below the private root.");
                var volume = Path.GetPathRoot(normalizedRoot);
                if (volume == null || volume.Length != 3 || GetDriveType(volume) != 3)
                    throw new IOException("Secure patch requires a local fixed volume.");
                var fsName = new System.Text.StringBuilder(32);
                if (!GetVolumeInformation(volume, null, 0, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, fsName, fsName.Capacity) ||
                    !fsName.ToString().Equals("NTFS", StringComparison.OrdinalIgnoreCase))
                    throw new IOException("Secure patch requires NTFS.");

                using var token = OpenCurrentToken();
                EnsureNotElevated(GetTokenElevation(token));
                var tokenUser = GetTokenUser(token);
                var trusted = new List<IntPtr>();
                try {
                    foreach (var sid in new[] {
                        "S-1-5-18", "S-1-5-32-544",
                        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
                    }) {
                        if (!ConvertStringSidToSid(sid, out var value)) throw new Win32Exception(Marshal.GetLastWin32Error());
                        trusted.Add(value);
                    }
                    var userSid = Marshal.ReadIntPtr(tokenUser);
                    var paths = new List<string>();
                    for (DirectoryInfo? dir = new DirectoryInfo(normalizedRoot); dir != null; dir = dir.Parent)
                        paths.Add(dir.FullName);
                    paths.Reverse();
                    foreach (var path in paths) {
                        var handle = OpenDirectory(path);
                        guard._directories.Add(handle);
                        CheckSecurity(handle, userSid, trusted, !PathUtil.FullPathEquals(path, normalizedRoot));
                    }
                    var packageHandle = OpenDirectory(normalizedPackages);
                    guard._directories.Add(packageHandle);
                    CheckSecurity(packageHandle, userSid, trusted, false);
                } finally {
                    Marshal.FreeHGlobal(tokenUser);
                    foreach (var sid in trusted) LocalFree(sid);
                }
                return guard;
            } catch {
                guard.Dispose();
                throw;
            }
        }

        internal static void EnsureNotElevated(bool isElevated)
        {
            if (isElevated) throw new IOException("Elevated processes cannot use per-user update preparation.");
        }

        public static FileStream OpenFile(string path)
        {
            var handle = CreateFile(path, GenericRead, 1, IntPtr.Zero, OpenExisting, OpenReparsePoint | Overlapped, IntPtr.Zero);
            if (handle.IsInvalid) {
                var error = Marshal.GetLastWin32Error();
                handle.Dispose();
                throw new Win32Exception(error);
            }
            try {
                if (!GetFileInformationByHandle(handle, out var info)) throw new Win32Exception(Marshal.GetLastWin32Error());
                if ((info.Attributes & (ReparsePoint | DirectoryAttribute)) != 0)
                    throw new IOException("Secure patch input is not an ordinary file.");
                return new FileStream(handle, FileAccess.Read, 81920, isAsync: true);
            } catch {
                handle.Dispose();
                throw;
            }
        }

        /// <summary>
        /// Pin an ordinary file and reject owners or ACLs which allow another
        /// principal to replace it or retain write access.
        /// </summary>
        public static FileStream OpenTrustedFile(string path)
        {
            var file = OpenFile(path);
            try {
                if (!GetFileInformationByHandle(file.SafeFileHandle, out var info)) throw new Win32Exception(Marshal.GetLastWin32Error());
                if (info.Links != 1) throw new IOException("File has unexpected hard links.");
                using var token = OpenCurrentToken();
                EnsureNotElevated(GetTokenElevation(token));
                var tokenUser = GetTokenUser(token);
                var trusted = new List<IntPtr>();
                try {
                    foreach (var sid in new[] {
                        "S-1-5-18", "S-1-5-32-544",
                        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
                    }) {
                        if (!ConvertStringSidToSid(sid, out var value)) throw new Win32Exception(Marshal.GetLastWin32Error());
                        trusted.Add(value);
                    }
                    CheckSecurity(file.SafeFileHandle, Marshal.ReadIntPtr(tokenUser), trusted, false);
                } finally {
                    Marshal.FreeHGlobal(tokenUser);
                    foreach (var sid in trusted) LocalFree(sid);
                }
                return file;
            } catch {
                file.Dispose();
                throw;
            }
        }

        private static SafeFileHandle OpenDirectory(string path)
        {
            var handle = CreateFile(path, GenericRead, 3, IntPtr.Zero, OpenExisting, OpenReparsePoint | BackupSemantics, IntPtr.Zero);
            if (handle.IsInvalid) {
                var error = Marshal.GetLastWin32Error();
                handle.Dispose();
                throw new Win32Exception(error);
            }
            try {
                if (!GetFileInformationByHandle(handle, out var info)) throw new Win32Exception(Marshal.GetLastWin32Error());
                if ((info.Attributes & ReparsePoint) != 0 || (info.Attributes & DirectoryAttribute) == 0)
                    throw new IOException("Secure patch directory is a reparse point or not a directory.");
                return handle;
            } catch {
                handle.Dispose();
                throw;
            }
        }

        private static void CheckSecurity(SafeFileHandle handle, IntPtr user, List<IntPtr> trusted, bool ancestor)
        {
            var status = GetSecurityInfo(handle, 1, 0x5, out var owner, IntPtr.Zero, out var dacl, IntPtr.Zero, out var descriptor);
            if (status != 0) throw new Win32Exception((int) status);
            try {
                if (!IsTrusted(owner, user, trusted) || dacl == IntPtr.Zero || !IsValidAcl(dacl))
                    throw new IOException("Untrusted directory owner or DACL.");
                int count = (ushort) Marshal.ReadInt16(dacl, 4);
                for (int i = 0; i < count; i++) {
                    if (!GetAce(dacl, (uint) i, out var ace)) throw new Win32Exception(Marshal.GetLastWin32Error());
                    int type = Marshal.ReadByte(ace);
                    int flags = Marshal.ReadByte(ace, 1);
                    int size = (ushort) Marshal.ReadInt16(ace, 2);
                    if (type == 1) continue;
                    if (type != 0 || size < 16) throw new IOException("Unsupported or malformed DACL entry.");
                    if (ancestor && (flags & 8) != 0) continue;
                    uint mask = unchecked((uint) Marshal.ReadInt32(ace, 4));
                    if ((mask & (ancestor ? AncestorDangerous : RootDangerous)) == 0) continue;
                    IntPtr sid = IntPtr.Add(ace, 8);
                    int subAuthorities = Marshal.ReadByte(sid, 1);
                    if (16 + 4 * subAuthorities > size || !IsTrusted(sid, user, trusted))
                        throw new IOException("Directory grants dangerous rights to another principal.");
                }
            } finally {
                LocalFree(descriptor);
            }
        }

        private static bool IsTrusted(IntPtr sid, IntPtr user, List<IntPtr> trusted) =>
            sid != IntPtr.Zero && IsValidSid(sid) && (EqualSid(sid, user) || trusted.Any(value => EqualSid(sid, value)));

        private static SafeFileHandle OpenCurrentToken()
        {
            if (!OpenProcessToken(GetCurrentProcess(), 0x0008, out var token))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return token;
        }

        private static bool GetTokenElevation(SafeFileHandle token)
        {
            IntPtr buffer = Marshal.AllocHGlobal(4);
            try {
                if (!GetTokenInformation(token, 20, buffer, 4, out _)) throw new Win32Exception(Marshal.GetLastWin32Error());
                return Marshal.ReadInt32(buffer) != 0;
            } finally { Marshal.FreeHGlobal(buffer); }
        }

        private static IntPtr GetTokenUser(SafeFileHandle token)
        {
            GetTokenInformation(token, 1, IntPtr.Zero, 0, out int size);
            if (size <= 0) throw new Win32Exception(Marshal.GetLastWin32Error());
            IntPtr buffer = Marshal.AllocHGlobal(size);
            if (GetTokenInformation(token, 1, buffer, size, out _)) return buffer;
            var error = Marshal.GetLastWin32Error();
            Marshal.FreeHGlobal(buffer);
            throw new Win32Exception(error);
        }

        public void Dispose()
        {
            foreach (var handle in _directories) handle.Dispose();
            _directories.Clear();
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct FileInformation
        {
            public uint Attributes, CreationLow, CreationHigh, AccessLow, AccessHigh, WriteLow, WriteHigh;
            public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "CreateFileW")]
        private static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetFileInformationByHandle(SafeFileHandle file, out FileInformation information);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetDriveTypeW")]
        private static extern uint GetDriveType(string root);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "GetVolumeInformationW")]
        private static extern bool GetVolumeInformation(string root, System.Text.StringBuilder? volume, int volumeSize, IntPtr serial, IntPtr maximum, IntPtr flags, System.Text.StringBuilder fs, int fsSize);
        [DllImport("kernel32.dll")]
        private static extern IntPtr GetCurrentProcess();
        [DllImport("kernel32.dll")]
        private static extern IntPtr LocalFree(IntPtr memory);
        [DllImport("advapi32.dll", SetLastError = true)]
        private static extern bool OpenProcessToken(IntPtr process, uint access, out SafeFileHandle token);
        [DllImport("advapi32.dll", SetLastError = true)]
        private static extern bool GetTokenInformation(SafeFileHandle token, int informationClass, IntPtr information, int size, out int returnSize);
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "ConvertStringSidToSidW")]
        private static extern bool ConvertStringSidToSid(string value, out IntPtr sid);
        [DllImport("advapi32.dll")]
        private static extern uint GetSecurityInfo(SafeFileHandle handle, int objectType, uint securityInformation, out IntPtr owner, IntPtr group, out IntPtr dacl, IntPtr sacl, out IntPtr descriptor);
        [DllImport("advapi32.dll")]
        private static extern bool IsValidAcl(IntPtr acl);
        [DllImport("advapi32.dll", SetLastError = true)]
        private static extern bool GetAce(IntPtr acl, uint index, out IntPtr ace);
        [DllImport("advapi32.dll")]
        private static extern bool IsValidSid(IntPtr sid);
        [DllImport("advapi32.dll")]
        private static extern bool EqualSid(IntPtr sid1, IntPtr sid2);
    }
}

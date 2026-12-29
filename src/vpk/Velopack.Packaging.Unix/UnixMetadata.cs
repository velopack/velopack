#nullable enable
using Velopack.Core;

namespace Velopack.Packaging.Unix;

/// <summary>
/// The Unix mode and link target of what goes into a macOS package, on every OS. Off Windows modes are read from disk,
/// masked to 0755 since filesystems without real modes report 0777. Windows has none to read, so they are derived: 0755 for
/// directories, Contents/MacOS, Mach-O images and #! scripts, 0644 for anything else.
/// </summary>
public static class UnixMetadata
{
    public const int DirectoryType = 0x4000;
    public const int FileType = 0x8000;
    public const int LinkType = 0xA000;

    private const int Mode755 = 0x1ED; // rwxr-xr-x
    private const int Mode644 = 0x1A4; // rw-r--r--

    /// <summary>The permission bits, without the file type.</summary>
    /// <param name="entry">A file or directory. A link has no mode of its own.</param>
    /// <param name="relativePath">Where the entry is inside the bundle, separated by '/'.</param>
    public static int GetPermissions(FileSystemInfo entry, string relativePath)
    {
        if (!OperatingSystem.IsWindows()) {
            return (int) entry.UnixFileMode & Mode755;
        }

        // The bundle's own Contents/MacOS, or that of a bundle nested in it: a helper app in Contents/Frameworks, an
        // XPC service, a plug-in or a login item each has its own.
        if (entry is DirectoryInfo || ("/" + relativePath).Contains("/Contents/MacOS/", StringComparison.OrdinalIgnoreCase)) {
            return Mode755;
        }

        using var stream = File.OpenRead(entry.FullName);
        Span<byte> buffer = stackalloc byte[BinDetect.MachOMagicLength];
        var header = buffer[..stream.ReadAtLeast(buffer, buffer.Length, throwOnEndOfStream: false)];
        return BinDetect.HasMachOMagic(header) || header.StartsWith("#!"u8) ? Mode755 : Mode644;
    }

    /// <summary>
    /// The target of a link as it has to be stored for macOS, or null if <paramref name="entry"/> is not a link. It is stored as
    /// written, only with '/' on Windows: resolving '..' textually would break a target which passes through another link.
    /// Slashes at the end are left out as the updater does it, or the link would not match the signature after an update.
    /// </summary>
    public static string? GetLinkTarget(FileSystemInfo entry)
    {
        if (entry.LinkTarget is not { } target) {
            return null;
        }

        if (Path.IsPathRooted(target)) {
            throw new UserInfoException($"Symlink '{entry.FullName}' has the absolute target '{target}'. Only relative links can be packed.");
        }

        return (OperatingSystem.IsWindows() ? target.Replace('\\', '/') : target).TrimEnd('/');
    }
}

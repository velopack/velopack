#nullable enable
using System.Text;
using Velopack.Util;

namespace Velopack.Packaging.Unix.Pkg;

/// <summary>Writes the old portable (odc) cpio format, which pkgbuild uses for Payload and Scripts.</summary>
public sealed class CpioWriter(Stream output)
{
    internal const string EndName = "TRAILER!!!";

    private int _inode;

    public void WriteEntry(string name, int mode, uint modifiedTime, long size, Stream content)
    {
        static string Octal(long value, int digits) => Convert.ToString(value, 8).PadLeft(digits, '0');

        // The installer only looks at inodes to find hard links, which have a link count over 1.
        _inode = (_inode + 1) & 0x3FFFF;
        var nameLength = Encoding.UTF8.GetByteCount(name) + 1;
        var header = "070707" + Octal(0, 6) + Octal(_inode, 6) + Octal(mode, 6) // magic, device, inode, mode
            + Octal(0, 6) + Octal(0, 6) + Octal(1, 6) + Octal(0, 6) // user, group, link count, special device
            + Octal(modifiedTime, 11) + Octal(nameLength, 6) + Octal(size, 11);
        if (header.Length != CpioReader.HeaderSize) {
            throw new ArgumentOutOfRangeException(nameof(size), $"'{name}' does not fit in a cpio archive.");
        }

        output.Write(Encoding.UTF8.GetBytes(header + name + "\0"));
        CpioReader.CopyExactly(content, output, size);
        if (content.ReadByte() != -1) {
            throw new IOException($"'{name}' was changed while it was packed.");
        }
    }

    /// <summary>Writes the entry which marks the end of the archive.</summary>
    public void Complete() => WriteEntry(EndName, 0, 0, 0, Stream.Null);
}

public static class CpioReader
{
    internal const int HeaderSize = 76;

    // Four times what macOS allows, and little enough that a hostile archive cannot fill the memory.
    private const int MaxLinkLength = 4096;

    private static readonly UTF8Encoding StrictUtf8 = new(false, throwOnInvalidBytes: true);

    /// <summary>Extracts an archive. Throws if an entry would be written outside <paramref name="outputDirectory"/>, also by way of a link.</summary>
    /// <exception cref="InvalidDataException">The archive is damaged or hostile.</exception>
    public static void Extract(Stream input, string outputDirectory)
    {
        outputDirectory = Directory.CreateDirectory(outputDirectory).FullName;

        // Links are created last, so nothing can be written through one.
        var links = new List<(string Name, string Target)>();
        var header = new byte[HeaderSize];
        while (true) {
            input.ReadExactly(header);
            if (!header.AsSpan().StartsWith("070707"u8)) {
                throw new InvalidDataException("The payload is not an odc cpio archive.");
            }

            int mode = (int) ReadOctal(header.AsSpan(18, 6)), nameLength = (int) ReadOctal(header.AsSpan(59, 6));
            var size = ReadOctal(header.AsSpan(65, 11));
            var name = ReadText(input, nameLength);
            if (!name.EndsWith('\0') || name.IndexOf('\0') != name.Length - 1) {
                throw new InvalidDataException("The payload has an entry without a valid name.");
            }

            name = name[..^1];
            if (name == CpioWriter.EndName) break;

            var path = GetSafePath(outputDirectory, name);
            if (path == outputDirectory && (mode & 0xF000) != UnixMetadata.DirectoryType) {
                throw new InvalidDataException($"The payload has the unsafe path '{name}'.");
            }

            switch (mode & 0xF000) {
            case UnixMetadata.DirectoryType:
                Directory.CreateDirectory(path);
                CopyExactly(input, Stream.Null, size);
                break;
            case UnixMetadata.LinkType:
                if (size > MaxLinkLength) throw new InvalidDataException($"The link '{name}' has a target which is too long.");
                links.Add((name, ReadText(input, (int) size)));
                break;
            case UnixMetadata.FileType:
                ExtractFile(input, path, mode, size);
                break;
            default:
                throw new InvalidDataException($"'{name}' is neither a file, a directory nor a link.");
            }
        }

        // at the end of its input the decompressor verifies its checksum
        input.CopyTo(Stream.Null);
        CreateLinks(outputDirectory, links);
    }

    internal static void CopyExactly(Stream input, Stream output, long count)
    {
        var buffer = new byte[(int) Math.Min(count, 81920)];
        while (count > 0) {
            var part = buffer.AsSpan(0, (int) Math.Min(count, buffer.Length));
            input.ReadExactly(part);
            output.Write(part);
            count -= part.Length;
        }
    }

    private static void ExtractFile(Stream input, string path, int mode, long size)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        // CreateNew: a second entry with the same name, or one that differs in case where the filesystem ignores it, is an error
        using (var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write)) {
            CopyExactly(input, file, size);
        }

        if (!OperatingSystem.IsWindows()) {
            const UnixFileMode all = (UnixFileMode) 0x1FF; // no setuid, setgid or sticky bit
            File.SetUnixFileMode(path, ((UnixFileMode) mode & all) | UnixFileMode.UserRead | UnixFileMode.UserWrite);
        }
    }

    private static void CreateLinks(string outputDirectory, List<(string Name, string Target)> links)
    {
        // Windows distinguishes links to files and to directories. So a link to a link has to wait until the latter exists, and
        // links whose target does not exist at all come last.
        while (links.Count > 0) {
            var ready = links.Where(l => IsExistingDirectory(outputDirectory, l) || IsExistingFile(outputDirectory, l)).ToList();
            foreach (var link in ready.Count > 0 ? ready : links) {
                // checks the path again, now that there are links
                var path = GetSafePath(outputDirectory, link.Name);
                var isDirectory = IsExistingDirectory(outputDirectory, link);
                var target = OperatingSystem.IsWindows() ? link.Target.Replace('/', '\\') : link.Target;
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                SymbolicLink.CreateWithTarget(path, target, isDirectory);
            }

            if (ready.Count == 0) return;
            links = links.Except(ready).ToList();
        }
    }

    private static bool IsExistingDirectory(string root, (string, string) link) => GetTargetPath(root, link) is { } p && Directory.Exists(p);

    private static bool IsExistingFile(string root, (string, string) link) => GetTargetPath(root, link) is { } p && File.Exists(p);

    /// <summary>Null for an absolute target. It is not looked at, because on Windows it may be the name of another computer.</summary>
    private static string? GetTargetPath(string root, (string Name, string Target) link)
    {
        var isUnusable = Path.IsPathRooted(link.Target) || link.Target.Contains('\0');
        return isUnusable ? null : Path.Combine(root, Path.GetDirectoryName(link.Name)!, link.Target);
    }

    /// <summary>Neither '..' nor a link which was extracted before may lead out of <paramref name="root"/>.</summary>
    private static string GetSafePath(string root, string name)
    {
        var path = root;
        foreach (var part in name.Split('/').Where(p => p is not ("" or "."))) {
            path = Path.Combine(path, part);
            var isUnsafe = part == ".." || (OperatingSystem.IsWindows() && IsSpecialOnWindows(part)) || Path.GetFullPath(path) != path;
            if (isUnsafe || new FileInfo(path).LinkTarget != null) {
                throw new InvalidDataException($"The payload has the unsafe path '{name}'.");
            }
        }

        return name.StartsWith('/') ? throw new InvalidDataException($"The payload has the absolute path '{name}'.") : path;
    }

    /// <summary>
    /// Whether Windows takes the file name for something else: a path, a stream, another name ('a.' is 'a') or a device ('CON', 'nul.txt').
    /// Path.GetFullPath does not tell, as only older versions of Windows look for devices inside of a directory.
    /// </summary>
    public static bool IsSpecialOnWindows(string name)
    {
        var stem = name.Split('.')[0].TrimEnd(' ').ToUpperInvariant();
        var isDevice = stem is "CON" or "PRN" or "AUX" or "NUL" or "CONIN$" or "CONOUT$" ||
                       (stem.Length == 4 && (stem.StartsWith("COM", StringComparison.Ordinal) || stem.StartsWith("LPT", StringComparison.Ordinal)) &&
                        "0123456789\u00B9\u00B2\u00B3".Contains(stem[3]));
        return isDevice || name.AsSpan().ContainsAny('\\', ':') || name.EndsWith('.') || name.EndsWith(' ');
    }

    private static string ReadText(Stream input, int length)
    {
        var bytes = new byte[length];
        input.ReadExactly(bytes);
        try {
            return StrictUtf8.GetString(bytes);
        } catch (DecoderFallbackException ex) {
            throw new InvalidDataException("The payload has a name which is not UTF-8.", ex);
        }
    }

    private static long ReadOctal(ReadOnlySpan<byte> digits)
    {
        long value = 0;
        foreach (var digit in digits) {
            if (digit is < (byte) '0' or > (byte) '7') throw new InvalidDataException("The payload has an invalid number.");
            value = value * 8 + digit - '0';
        }

        return value;
    }
}

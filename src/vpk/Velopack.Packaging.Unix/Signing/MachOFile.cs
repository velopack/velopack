#nullable enable
using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>Reads what signing needs to know about a Mach-O file, thin or universal.</summary>
public static class MachOFile
{
    /// <summary>The magic number of a universal file, as big-endian.</summary>
    internal const uint Universal = 0xcafebabe;

    /// <summary>The file header and one entry per architecture, in a universal file.</summary>
    internal const int UniversalHeaderSize = 8, UniversalEntrySize = 20;

    internal const uint Universal64 = 0xcafebabf;
    private const uint ObjectType = 1, ExecutableType = 2, DebugSymbolsType = 10;

    // 0xcafebabe also starts a Java class, whose version is in this place and never this small.
    private const uint MaxArchitectures = 19;

    // Hash types of a code directory from the weakest to the strongest: SHA-1, SHA-256 cut to 20 bytes, SHA-256, SHA-384.
    private static readonly byte[] HashTypes = [1, 3, 2, 4];

    /// <summary>
    /// Whether this is code which can be signed: an executable, a dynamic library or a bundle. An object file, a static library,
    /// the debug symbols in a .dSYM and a Java class (which starts like a universal file) are not.
    /// Also true for code that <see cref="MachOSigner"/> does not support, so that signing fails instead of leaving it out.
    /// </summary>
    public static bool IsSignable(string path) => ReadFileType(path) is not (null or ObjectType or DebugSymbolsType);

    /// <summary>Whether this is a program, as opposed to a library. Only programs have entitlements.</summary>
    public static bool IsExecutable(string path) => ReadFileType(path) == ExecutableType;

    /// <summary>
    /// The cdhash (20 bytes) of the existing signature of every architecture, in file order. Throws a
    /// <see cref="UserInfoException"/> which names the file if one of them is not signed.
    /// </summary>
    public static IReadOnlyList<byte[]> ReadCdHashes(string path)
    {
        using var file = File.OpenRead(path);
        return MachOSlice.ReadAll(file, forSigning: false).Select(s => ReadCdHash(file, s)).ToList();
    }

    /// <summary>Reads exactly the given range, or returns false if the file ends before.</summary>
    internal static bool TryRead(Stream file, long offset, Span<byte> buffer)
    {
        if (offset < 0 || offset > file.Length - buffer.Length) return false;
        file.Position = offset;
        file.ReadExactly(buffer);
        return true;
    }

    internal static bool IsUniversal(ReadOnlySpan<byte> header) =>
        BinaryPrimitives.ReadUInt32BigEndian(header) == Universal
        && BinaryPrimitives.ReadUInt32BigEndian(header[4..]) is > 0 and <= MaxArchitectures;

    private static uint? ReadFileType(string path)
    {
        using var file = File.OpenRead(path);
        Span<byte> header = stackalloc byte[32];
        if (!TryRead(file, 0, header)) return null;
        var magic = BinaryPrimitives.ReadUInt32BigEndian(header);
        if (magic is Universal or Universal64) {
            if (BinaryPrimitives.ReadUInt32BigEndian(header[4..]) is 0 or > MaxArchitectures) return null;
            var offset = magic == Universal
                ? BinaryPrimitives.ReadUInt32BigEndian(header[16..])
                : BinaryPrimitives.ReadInt64BigEndian(header[16..]);
            if (!TryRead(file, offset, header)) return null;
            magic = BinaryPrimitives.ReadUInt32BigEndian(header);
        }

        return magic switch {
            0xcffaedfe or 0xcefaedfe => BinaryPrimitives.ReadUInt32LittleEndian(header[12..]),
            0xfeedfacf or 0xfeedface => BinaryPrimitives.ReadUInt32BigEndian(header[12..]),
            _ => null,
        };
    }

    private static byte[] ReadCdHash(FileStream file, MachOSlice slice)
    {
        if (slice.SignatureCommand < 0) {
            throw new UserInfoException($"'{file.Name}' is not signed. Sign it before packing, or remove --signDisableDeep.");
        }

        var signature = new byte[slice.SignatureSize];
        if (!TryRead(file, slice.Offset + slice.SignatureOffset, signature)) throw Damaged();
        try {
            // Files for old versions of macOS have one code directory with SHA-1 and an alternate one with SHA-256.
            byte[]? best = null;
            var bestRank = -1;
            for (int i = 0; i < ReadInt(8); i++) {
                if (ReadInt(12 + i * 8) is not (0 or >= 0x1000 and <= 0x1004)) continue;
                var offset = ReadInt(16 + i * 8);
                var directory = signature.AsSpan(offset, ReadInt(offset + 4));
                var rank = Array.IndexOf(HashTypes, directory[37]);
                if (rank > bestRank) (best, bestRank) = (directory.ToArray(), rank);
            }

            if (best == null) throw Damaged();
            var hash = HashTypes[bestRank] switch {
                1 => SHA1.HashData(best),
                4 => SHA384.HashData(best),
                _ => SHA256.HashData(best),
            };
            return hash[..20];
        } catch (Exception ex) when (ex is ArgumentException or IndexOutOfRangeException or OverflowException) {
            throw Damaged();
        }

        int ReadInt(int at) => checked((int) BinaryPrimitives.ReadUInt32BigEndian(signature.AsSpan(at)));
        UserInfoException Damaged() => new($"The code signature of '{file.Name}' is damaged.");
    }
}

/// <summary>The code for one architecture: a thin Mach-O file, or a part of a universal one.</summary>
internal sealed class MachOSlice
{
    private const int HeaderSize = 32, HeaderSize32Bit = 28, SignatureCommandSize = 16;
    private const uint SegmentCommand = 0x19, SignatureCommandType = 0x1d, MinMacosCommand = 0x24, BuildVersionCommand = 0x32;

    /// <summary>Where the slice is in the file.</summary>
    public long Offset { get; }

    public long Size { get; }

    /// <summary>The Mach-O header and the load commands, with room for one more if there is no signature yet.</summary>
    public byte[] Header { get; }

    public bool IsExecutable => Read32(12) == 2;

    /// <summary>The position of LC_CODE_SIGNATURE in <see cref="Header"/>, or -1.</summary>
    public int SignatureCommand { get; private set; } = -1;

    public long SignatureOffset => Read32(SignatureCommand + 8);

    public long SignatureSize => Read32(SignatureCommand + 12);

    /// <summary>The position of the segment command of __LINKEDIT, which has to cover the signature, in <see cref="Header"/>.</summary>
    public int LinkeditCommand { get; private set; } = -1;

    /// <summary>Where the __TEXT segment is in the slice.</summary>
    public ulong TextOffset { get; private set; }

    public ulong TextSize { get; private set; }

    /// <summary>The version of the macOS SDK, which the hardened runtime depends on.</summary>
    public uint SdkVersion { get; private set; }

    /// <summary>The Info.plist which a tool that is a single file has in it.</summary>
    public (long Offset, long Size)? InfoPlist { get; private set; }

    private MachOSlice(FileStream file, long offset, long size, bool forSigning)
    {
        (Offset, Size) = (offset, size);
        Header = new byte[HeaderSize];
        var magic = size >= HeaderSize && MachOFile.TryRead(file, offset, Header) ? BinaryPrimitives.ReadUInt32BigEndian(Header) : 0;
        if (magic is not (0xcffaedfe or 0xcefaedfe or 0xfeedfacf or 0xfeedface or MachOFile.Universal64)) {
            throw new UserInfoException(
                $"'{file.Name}' cannot be signed because it is not a compiled program or library (Mach-O). A script cannot be the main executable.");
        }

        // An existing signature is in the same place in 32-bit code for Intel.
        var is32Bit = magic == 0xcefaedfe && !forSigning;
        if (magic != 0xcffaedfe && !is32Bit) {
            throw new UserInfoException(
                $"'{file.Name}' cannot be signed because it is not, or not only, 64-bit code for Intel or Apple processors. " +
                "Remove other architectures, e.g. with 'lipo -remove i386'.");
        }

        if (size > UInt32.MaxValue) throw new UserInfoException($"'{file.Name}' is larger than 4 GB, which cannot be signed.");

        var start = is32Bit ? HeaderSize32Bit : HeaderSize;
        var end = start + (long) Read32(20);
        if (end > size) throw new InvalidDataException("The load commands are longer than the file.");
        Header = new byte[Math.Min(end + SignatureCommandSize, size)];
        MachOFile.TryRead(file, offset, Header);

        var firstSection = ReadCommands(start, (int) end);
        if (LinkeditCommand < 0 && forSigning) throw new InvalidDataException("It has no __LINKEDIT segment.");
        if (SignatureCommand >= 0) {
            var signatureEnd = SignatureOffset + SignatureSize;
            // up to 16 bytes of padding are normal
            if (SignatureOffset < end || signatureEnd > size || signatureEnd + 16 < size) {
                throw new InvalidDataException("The existing signature is not at the end.");
            }
        } else if (forSigning && end + SignatureCommandSize > firstSection) {
            // Never happens with Apple's linker, which reserves the room.
            throw new InvalidDataException("It has no room for a signature. Link it with -headerpad.");
        }
    }

    /// <summary>Every architecture in file order.</summary>
    /// <param name="file">The whole file.</param>
    /// <param name="forSigning">False to only read existing signatures, which also works for code that cannot be signed here.</param>
    public static List<MachOSlice> ReadAll(FileStream file, bool forSigning = true)
    {
        var header = new byte[MachOFile.UniversalHeaderSize];
        if (!MachOFile.TryRead(file, 0, header)) throw new UserInfoException($"'{file.Name}' is not a Mach-O file.");
        try {
            if (!MachOFile.IsUniversal(header)) return [new MachOSlice(file, 0, file.Length, forSigning)];

            var table = new byte[BinaryPrimitives.ReadUInt32BigEndian(header.AsSpan(4)) * MachOFile.UniversalEntrySize];
            if (!MachOFile.TryRead(file, header.Length, table)) throw new InvalidDataException("It is truncated.");
            return table.Chunk(MachOFile.UniversalEntrySize).Select(entry => {
                long offset = BinaryPrimitives.ReadUInt32BigEndian(entry.AsSpan(8)), size = BinaryPrimitives.ReadUInt32BigEndian(entry.AsSpan(12));
                if (offset + size > file.Length) throw new InvalidDataException("It is truncated.");
                return new MachOSlice(file, offset, size, forSigning);
            }).ToList();
        } catch (Exception ex) when (ex is InvalidDataException or ArgumentException or OverflowException) {
            throw new UserInfoException($"'{file.Name}' is not a valid Mach-O file: {ex.Message}", ex);
        }
    }

    /// <summary>Returns where the first section starts, which is where the room for load commands ends.</summary>
    private long ReadCommands(int start, int end)
    {
        var firstSection = Int64.MaxValue;
        var at = start;
        for (uint i = 0; i < Read32(16); i++) {
            if (at + 8 > end) throw new InvalidDataException("The load commands are damaged.");
            uint command = Read32(at), size = Read32(at + 4);
            if (size < 8 || size > end - at) throw new InvalidDataException("The load commands are damaged.");
            switch (command) {
            case SignatureCommandType:
                SignatureCommand = at;
                break;
            case BuildVersionCommand:
                SdkVersion = Read32(at + 16);
                break;
            case MinMacosCommand:
                SdkVersion = Read32(at + 12);
                break;
            case SegmentCommand:
                var name = ReadName(at + 8);
                if (name == "__LINKEDIT") LinkeditCommand = at;
                if (name == "__TEXT") (TextOffset, TextSize) = (Read64(at + 40), Read64(at + 48));
                for (uint s = 0; s < Read32(at + 64); s++) {
                    var section = checked(at + 72 + (int) s * 80);
                    var offset = Read32(section + 48);
                    if (offset > 0) firstSection = Math.Min(firstSection, offset); // 0 is a section without content
                    if (name == "__TEXT" && ReadName(section) == "__info_plist") InfoPlist = (offset, checked((long) Read64(section + 40)));
                }

                break;
            }

            at += (int) size;
        }

        if (at != end) throw new InvalidDataException("The load commands are damaged.");
        return firstSection;
    }

    public uint Read32(int at) => BinaryPrimitives.ReadUInt32LittleEndian(Header.AsSpan(at));

    public ulong Read64(int at) => BinaryPrimitives.ReadUInt64LittleEndian(Header.AsSpan(at));

    private string ReadName(int at) => Encoding.ASCII.GetString(Header, at, 16).TrimEnd('\0');
}

#nullable enable
using System.Text;
using Velopack.Util;

namespace Velopack.Packaging.Chunking;

/// <summary>How the zip entry of one indexed file was written: all zero for a symlink or an empty file.</summary>
public readonly record struct ChunkedFileRange(ushort Method, long DataOffset, long CompressedSize)
{
    public bool IsDeflate => Method == ChunkIndex.MethodDeflate;
}

/// <summary>The bytes of the .nupkg that hold one chunk.</summary>
public readonly record struct ChunkRange(long Offset, int Length);

/// <summary>
/// The chunk index of a package, stored as its last entry: the content map (<see cref="PackContentIndex"/>, "Section A")
/// followed by the transport map ("Section B"), which says where in the .nupkg every chunk lies. The update binary is the
/// only consumer and validates everything it reads; <see cref="Parse"/> only decodes.
/// </summary>
public sealed class ChunkIndex
{
    public const string LocalFileName = "sq.chunks";
    public const string UpdaterPath = "Squirrel.exe";
    public const string StubSuffix = "_ExecutionStub.exe";

    public const int FormatVersion = 1;
    public const byte HashAlgoSha256 = 1;
    public const byte CdcAlgoFastCdcGearV1 = 1;
    public const byte MethodStored = 0;
    public const byte MethodDeflate = 8;

    public const int AHeaderSize = 48;
    public const int FileRecordSize = 64;
    public const int ChunkRecordSize = 36;
    public const int BHeaderSize = 16;
    public const int BFileRecordSize = 24;
    public const int BChunkRecordSize = 12;

    public const int HashSize = 32;
    public const int MaxPathLength = 1024;
    public const int MaxSegmentLength = 255;

    private const string WindowsIllegalChars = "\\:*?\"<>|";

    private static readonly string[] WindowsReservedNames = {
        "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    };

    public PackContentIndex Content { get; }

    /// <summary>One range per file record of <see cref="Content"/>.</summary>
    public IReadOnlyList<ChunkedFileRange> FileRanges { get; }

    /// <summary>One range per chunk record of <see cref="Content"/>.</summary>
    public IReadOnlyList<ChunkRange> ChunkRanges { get; }

    public ChunkIndex(PackContentIndex content, IReadOnlyList<ChunkedFileRange> fileRanges, IReadOnlyList<ChunkRange> chunkRanges)
    {
        Content = content;
        FileRanges = fileRanges;
        ChunkRanges = chunkRanges;
    }

    public byte[] Serialize()
    {
        byte[] content = Content.SerializeSectionA();
        var data = new byte[Content.ChunkIndexLength];
        content.CopyTo(data, 0);

        int pos = content.Length;
        "VPKB"u8.CopyTo(data.AsSpan(pos));
        LittleEndian.WriteUInt16(data, pos + 4, FormatVersion);
        LittleEndian.WriteUInt32(data, pos + 8, (uint) FileRanges.Count);
        LittleEndian.WriteUInt32(data, pos + 12, (uint) ChunkRanges.Count);
        pos += BHeaderSize;

        foreach (var file in FileRanges) {
            data[pos] = (byte) file.Method;
            LittleEndian.WriteUInt64(data, pos + 8, (ulong) file.DataOffset);
            LittleEndian.WriteUInt64(data, pos + 16, (ulong) file.CompressedSize);
            pos += BFileRecordSize;
        }

        foreach (var chunk in ChunkRanges) {
            LittleEndian.WriteUInt64(data, pos, (ulong) chunk.Offset);
            LittleEndian.WriteUInt32(data, pos + 8, (uint) chunk.Length);
            pos += BChunkRecordSize;
        }

        return data;
    }

    /// <summary>Decodes an index that <see cref="Serialize"/> wrote.</summary>
    public static ChunkIndex Parse(byte[] data)
    {
        if (!data.AsSpan().StartsWith("VPKA"u8)) throw new InvalidDataException("Not a chunk index.");
        int fileCount = (int) LittleEndian.ReadUInt32(data, 24);
        int chunkCount = (int) LittleEndian.ReadUInt32(data, 28);
        int filesPos = AHeaderSize + (int) LittleEndian.ReadUInt32(data, 32);
        int chunksPos = filesPos + (fileCount * FileRecordSize);
        int fileRangesPos = chunksPos + (chunkCount * ChunkRecordSize) + BHeaderSize;
        int chunkRangesPos = fileRangesPos + (fileCount * BFileRecordSize);

        string ReadString(int offsetPos, int lengthPos) => Encoding.UTF8.GetString(
            data,
            AHeaderSize + (int) LittleEndian.ReadUInt32(data, offsetPos),
            LittleEndian.ReadUInt16(data, lengthPos));

        var files = new PackFileEntry[fileCount];
        var fileRanges = new ChunkedFileRange[fileCount];
        for (int i = 0; i < fileCount; i++) {
            int pos = filesPos + (i * FileRecordSize);
            files[i] = new PackFileEntry(
                ReadString(pos, pos + 4),
                (PackFileDisposition) data[pos + 6],
                (long) LittleEndian.ReadUInt64(data, pos + 8),
                data.AsSpan(pos + 32, HashSize).ToArray(),
                crc32: 0,
                (int) LittleEndian.ReadUInt32(data, pos + 16),
                (int) LittleEndian.ReadUInt32(data, pos + 20),
                data[pos + 7] == PackFileEntry.KindSymlink ? ReadString(pos + 24, pos + 28) : null);

            pos = fileRangesPos + (i * BFileRecordSize);
            fileRanges[i] = new ChunkedFileRange(
                data[pos],
                (long) LittleEndian.ReadUInt64(data, pos + 8),
                (long) LittleEndian.ReadUInt64(data, pos + 16));
        }

        var chunks = new PackChunkEntry[chunkCount];
        var chunkRanges = new ChunkRange[chunkCount];
        for (int i = 0; i < chunkCount; i++) {
            int pos = chunksPos + (i * ChunkRecordSize);
            chunks[i] = new PackChunkEntry((int) LittleEndian.ReadUInt32(data, pos), data.AsSpan(pos + 4, HashSize).ToArray());
            pos = chunkRangesPos + (i * BChunkRecordSize);
            chunkRanges[i] = new ChunkRange((long) LittleEndian.ReadUInt64(data, pos), (int) LittleEndian.ReadUInt32(data, pos + 8));
        }

        return new ChunkIndex(new PackContentIndex(files, chunks), fileRanges, chunkRanges);
    }

    /// <summary>
    /// Checks a record path against the rules the update binary applies on <paramref name="os"/>. Returns null when the
    /// path is acceptable, otherwise a short description of the violation.
    /// </summary>
    public static string? ValidatePath(string path, RuntimeOs os)
    {
        if (Encoding.UTF8.GetByteCount(path) > MaxPathLength) return "path too long";
        if (os == RuntimeOs.Windows && path.Equals(LocalFileName, StringComparison.OrdinalIgnoreCase)) {
            return $"'{LocalFileName}' may not be a record";
        }

        foreach (var segment in path.Split('/')) {
            if (segment is "" or "." or "..") return "empty, '.' or '..' path segment";
            string? error = ValidateSegment(segment, os);
            if (error != null) return error;
        }

        return null;
    }

    /// <summary>
    /// Checks that a symlink target (macOS only) is relative and, joined to the link's directory as text, stays inside the
    /// tree. Returns null when it does, otherwise a short description of the violation.
    /// </summary>
    public static string? ValidateSymlinkTarget(string linkPath, string target)
    {
        if (Encoding.UTF8.GetByteCount(target) > MaxPathLength) return "symlink target too long";
        int depth = linkPath.Count(c => c == '/');
        if (target.EndsWith('/')) target = target.Substring(0, target.Length - 1); // a directory link
        foreach (var segment in target.Split('/')) {
            if (segment == "") return "absolute symlink target or empty segment";
            if (segment == ".") continue;
            if (segment == "..") {
                if (--depth < 0) return "symlink target is outside the package";
                continue;
            }

            string? error = ValidateSegment(segment, RuntimeOs.OSX);
            if (error != null) return error;
            depth++;
        }

        return null;
    }

    private static string? ValidateSegment(string segment, RuntimeOs os)
    {
        if (os != RuntimeOs.Windows) {
            return Encoding.UTF8.GetByteCount(segment) > MaxSegmentLength ? "segment longer than 255 bytes" : null;
        }

        foreach (char c in segment) {
            if (c < 0x20 || c == 0x7F) return "control character";
            if (WindowsIllegalChars.Contains(c)) return $"illegal character '{c}'";
        }

        if (segment[^1] is '.' or ' ') return "segment ends with '.' or space";
        // UTF-16 code units, the unit NTFS limits a name to
        if (segment.Length > MaxSegmentLength) return "segment longer than 255 characters";
        string stem = segment.Split('.')[0];
        return WindowsReservedNames.Contains(stem, StringComparer.OrdinalIgnoreCase) ? $"reserved name '{stem}'" : null;
    }
}

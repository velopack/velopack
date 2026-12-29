#nullable enable
using System.Text;
using Velopack.Util;

namespace Velopack.Packaging.Chunking;

/// <summary>Where a packed file is installed by the update binary.</summary>
public enum PackFileDisposition : byte
{
    /// <summary>In the app: <c>current/&lt;path&gt;</c> on Windows, the bundle on macOS, the AppImage on Linux.</summary>
    AppFile = 0,

    /// <summary>The root <c>Update.exe</c> (the package's top-level <c>Squirrel.exe</c>). Windows only.</summary>
    Updater = 1,

    /// <summary>A root execution stub (<c>&lt;name&gt;_ExecutionStub.exe</c> installed as <c>&lt;name&gt;.exe</c>). Windows only.</summary>
    Stub = 2,
}

/// <summary>One file or symlink of the pack directory, as described by the content index.</summary>
public sealed class PackFileEntry
{
    internal const byte KindFile = 0;
    internal const byte KindSymlink = 1;

    /// <summary>Path relative to the pack directory, with <c>/</c> separators.</summary>
    public string Path { get; }

    public PackFileDisposition Disposition { get; }

    /// <summary>Plaintext length in bytes. For a symlink, the UTF-8 length of its target.</summary>
    public long Length { get; }

    /// <summary>SHA-256 of the plaintext, or of a symlink's UTF-8 target (32 bytes).</summary>
    public byte[] Sha256 { get; }

    /// <summary>CRC-32 (IEEE) of the plaintext, as a zip local header needs it.</summary>
    public uint Crc32 { get; }

    /// <summary>Index of the file's first chunk in <see cref="PackContentIndex.Chunks"/> (0 without chunks).</summary>
    public int FirstChunk { get; }

    /// <summary>Number of chunks (0 for an empty file or a symlink).</summary>
    public int ChunkCount { get; }

    /// <summary>The target exactly as the package's symlink entry stores it, or null for a file.</summary>
    public string? SymlinkTarget { get; }

    public PackFileEntry(string path, PackFileDisposition disposition, long length, byte[] sha256, uint crc32, int firstChunk, int chunkCount,
        string? symlinkTarget = null)
    {
        if (sha256 == null || sha256.Length != ChunkIndex.HashSize) throw new ArgumentException("A SHA-256 digest is 32 bytes.", nameof(sha256));
        Path = path;
        Disposition = disposition;
        Length = length;
        Sha256 = sha256;
        Crc32 = crc32;
        FirstChunk = firstChunk;
        ChunkCount = chunkCount;
        SymlinkTarget = symlinkTarget;
    }
}

/// <summary>One content-defined chunk of a packed file.</summary>
public readonly struct PackChunkEntry
{
    public int Length { get; }

    /// <summary>SHA-256 of the chunk plaintext (32 bytes).</summary>
    public byte[] Sha256 { get; }

    public PackChunkEntry(int length, byte[] sha256)
    {
        if (length <= 0 || length > FastCdc.MaxSize) throw new ArgumentOutOfRangeException(nameof(length));
        if (sha256 == null || sha256.Length != ChunkIndex.HashSize) throw new ArgumentException("A SHA-256 digest is 32 bytes.", nameof(sha256));
        Length = length;
        Sha256 = sha256;
    }
}

/// <summary>
/// The result of indexing a pack directory: every file with its disposition, hashes, CRC-32 and chunk table.
/// <see cref="SerializeSectionA"/> produces the content map, the first part of the chunk index.
/// </summary>
public sealed class PackContentIndex
{
    private readonly Dictionary<string, PackFileEntry> _byPath;

    /// <summary>File records in strictly ascending ordinal order of their UTF-8 paths.</summary>
    public IReadOnlyList<PackFileEntry> Files { get; }

    /// <summary>Chunk records in file order (every file's chunks are consecutive).</summary>
    public IReadOnlyList<PackChunkEntry> Chunks { get; }

    public PackContentIndex(IReadOnlyList<PackFileEntry> files, IReadOnlyList<PackChunkEntry> chunks)
    {
        Files = files;
        Chunks = chunks;
        _byPath = new Dictionary<string, PackFileEntry>(StringComparer.Ordinal);
        int nextChunk = 0;
        PackFileEntry? previous = null;
        foreach (var file in files) {
            if (previous != null && CompareUtf8(previous.Path, file.Path) >= 0) {
                throw new ArgumentException($"File records are not strictly ascending: '{previous.Path}' >= '{file.Path}'.", nameof(files));
            }

            if (file.ChunkCount == 0) {
                if ((file.Length != 0 && file.SymlinkTarget == null) || file.FirstChunk != 0) {
                    throw new ArgumentException($"'{file.Path}' has no chunks but a length.", nameof(files));
                }
            } else {
                if (file.FirstChunk != nextChunk) throw new ArgumentException($"'{file.Path}' chunks are not in file order.", nameof(files));
                long sum = 0;
                for (int c = 0; c < file.ChunkCount; c++) sum += chunks[nextChunk + c].Length;
                if (sum != file.Length) throw new ArgumentException($"'{file.Path}' length does not equal the sum of its chunks.", nameof(files));
                nextChunk += file.ChunkCount;
            }

            _byPath.Add(file.Path, file);
            previous = file;
        }

        if (nextChunk != chunks.Count) throw new ArgumentException("Chunk records not owned by any file.", nameof(chunks));
    }

    public PackFileEntry? FindFile(string path) => _byPath.TryGetValue(path, out var f) ? f : null;

    /// <summary>Length in bytes of the serialised Section A.</summary>
    public long SectionALength =>
        ChunkIndex.AHeaderSize + PathBlobLength + ((long) Files.Count * ChunkIndex.FileRecordSize) +
        ((long) Chunks.Count * ChunkIndex.ChunkRecordSize);

    /// <summary>Length in bytes of the whole chunk index of a package with this content.</summary>
    public long ChunkIndexLength =>
        SectionALength + ChunkIndex.BHeaderSize + ((long) Files.Count * ChunkIndex.BFileRecordSize) +
        ((long) Chunks.Count * ChunkIndex.BChunkRecordSize);

    private long PathBlobLength => Files.Sum(f => (long) Encoding.UTF8.GetByteCount(f.Path) + Encoding.UTF8.GetByteCount(f.SymlinkTarget ?? ""));

    /// <summary>Serialises Section A, the content map.</summary>
    public byte[] SerializeSectionA()
    {
        int blobLength = (int) PathBlobLength;
        var data = new byte[SectionALength];
        "VPKA"u8.CopyTo(data);
        LittleEndian.WriteUInt16(data, 4, ChunkIndex.FormatVersion);
        data[6] = ChunkIndex.HashAlgoSha256;
        data[7] = ChunkIndex.CdcAlgoFastCdcGearV1;
        LittleEndian.WriteUInt32(data, 12, FastCdc.MinSize);
        LittleEndian.WriteUInt32(data, 16, FastCdc.AvgSize);
        LittleEndian.WriteUInt32(data, 20, FastCdc.MaxSize);
        LittleEndian.WriteUInt32(data, 24, (uint) Files.Count);
        LittleEndian.WriteUInt32(data, 28, (uint) Chunks.Count);
        LittleEndian.WriteUInt32(data, 32, (uint) blobLength);
        // bytes 8..12 and 36..48 are reserved (zero)

        int blobPos = 0;
        int recordPos = ChunkIndex.AHeaderSize + blobLength;

        void WriteString(string value, int offsetPos, int lengthPos)
        {
            int length = Encoding.UTF8.GetBytes(value, 0, value.Length, data, ChunkIndex.AHeaderSize + blobPos);
            LittleEndian.WriteUInt32(data, offsetPos, (uint) blobPos);
            LittleEndian.WriteUInt16(data, lengthPos, (ushort) length);
            blobPos += length;
        }

        foreach (var file in Files) {
            WriteString(file.Path, recordPos, recordPos + 4);
            data[recordPos + 6] = (byte) file.Disposition;
            LittleEndian.WriteUInt64(data, recordPos + 8, (ulong) file.Length);
            LittleEndian.WriteUInt32(data, recordPos + 16, (uint) file.FirstChunk);
            LittleEndian.WriteUInt32(data, recordPos + 20, (uint) file.ChunkCount);
            if (file.SymlinkTarget != null) {
                data[recordPos + 7] = PackFileEntry.KindSymlink;
                WriteString(file.SymlinkTarget, recordPos + 24, recordPos + 28);
            }

            // bytes 30..32 (mode) are always 0: the updater gives every file 0755
            file.Sha256.CopyTo(data, recordPos + 32);
            recordPos += ChunkIndex.FileRecordSize;
        }

        foreach (var chunk in Chunks) {
            LittleEndian.WriteUInt32(data, recordPos, (uint) chunk.Length);
            chunk.Sha256.CopyTo(data, recordPos + 4);
            recordPos += ChunkIndex.ChunkRecordSize;
        }

        return data;
    }

    /// <summary>Compares two paths by the ordinal order of their UTF-8 bytes (the record order of the index).</summary>
    public static int CompareUtf8(string a, string b)
    {
        return CompareBytes(Encoding.UTF8.GetBytes(a), Encoding.UTF8.GetBytes(b));
    }

    public static int CompareBytes(byte[] a, byte[] b) => a.AsSpan().SequenceCompareTo(b);
}

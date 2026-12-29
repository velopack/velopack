#nullable enable
using System.Buffers.Binary;
using System.Text;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>Builds small Mach-O files which have all that a signature depends on, so that none have to be in the repository.</summary>
public sealed record MachOBuilder
{
    public const uint Intel = 0x01000007, Arm64 = 0x0100000c;
    public const uint Object = 1, Executable = 2, Library = 6, DebugSymbols = 10;
    private const int LinkeditOffset = 0x8000;

    public uint CpuType { get; init; } = Arm64;

    public uint FileType { get; init; } = Library;

    /// <summary>Not a multiple of 16 or of the page size by default, as real files without a signature.</summary>
    public int LinkeditSize { get; init; } = 5003;

    /// <summary>Whether another load command fits between the last one and the first section.</summary>
    public bool HasRoomForSignature { get; init; } = true;

    /// <summary>More of them make the header longer than one page.</summary>
    public int ExtraCommands { get; init; }

    public string? EmbeddedInfoPlist { get; init; }

    public byte[] Build()
    {
        var file = new byte[LinkeditOffset + LinkeditSize];
        new Random(LinkeditSize).NextBytes(file.AsSpan(LinkeditOffset));
        var infoPlist = Encoding.UTF8.GetBytes(EmbeddedInfoPlist ?? "");

        const int sectionCount = 2;
        int textCommandSize = 72 + sectionCount * 80, commandsSize = textCommandSize + 72 + 24 + ExtraCommands * 16;
        int textStart = HasRoomForSignature ? 0x4000 : 32 + commandsSize;
        new Random(1).NextBytes(file.AsSpan(textStart, 1000));
        infoPlist.CopyTo(file, 0x5000);

        void Write32(int position, uint value) => BinaryPrimitives.WriteUInt32LittleEndian(file.AsSpan(position), value);
        void Write64(int position, ulong value) => BinaryPrimitives.WriteUInt64LittleEndian(file.AsSpan(position), value);
        void WriteName(int position, string name) => Encoding.ASCII.GetBytes(name).CopyTo(file, position);

        Write32(0, 0xfeedfacf);
        Write32(4, CpuType);
        Write32(12, FileType);
        Write32(16, (uint) (3 + ExtraCommands));
        Write32(20, (uint) commandsSize);

        int at = 32;
        Write32(at, 0x19); // LC_SEGMENT_64
        Write32(at + 4, (uint) textCommandSize);
        WriteName(at + 8, "__TEXT");
        Write64(at + 24, 0x100000000);
        Write64(at + 32, LinkeditOffset);
        Write64(at + 40, 0);
        Write64(at + 48, LinkeditOffset);
        Write32(at + 64, sectionCount);
        WriteSection(at + 72, "__text", textStart, 1000);
        // a section without content has no offset
        WriteSection(at + 152, EmbeddedInfoPlist == null ? "__bss" : "__info_plist", EmbeddedInfoPlist == null ? 0 : 0x5000, infoPlist.Length);
        at += textCommandSize;

        Write32(at, 0x19);
        Write32(at + 4, 72);
        WriteName(at + 8, "__LINKEDIT");
        Write64(at + 24, 0x100000000 + LinkeditOffset);
        Write64(at + 32, 0x4000);
        Write64(at + 40, LinkeditOffset);
        Write64(at + 48, (ulong) LinkeditSize);
        at += 72;

        Write32(at, 0x32); // LC_BUILD_VERSION
        Write32(at + 4, 24);
        Write32(at + 8, 1);
        Write32(at + 12, 0x000b0000);
        Write32(at + 16, 0x000e0200); // SDK 14.2
        at += 24;

        for (int i = 0; i < ExtraCommands; i++, at += 16) {
            Write32(at, 0x2a); // LC_SOURCE_VERSION
            Write32(at + 4, 16);
        }

        return file;

        void WriteSection(int position, string name, int offset, int size)
        {
            WriteName(position, name);
            WriteName(position + 16, "__TEXT");
            Write64(position + 40, (ulong) size);
            Write32(position + 48, (uint) offset);
        }
    }

    /// <summary>32-bit code for Intel, of which there is only the header and an existing signature.</summary>
    public static byte[] Build32Bit(byte[] signature)
    {
        uint[] header = [0xfeedface, 7, 3, Library, 1, 16, 0, 0x1d /* LC_CODE_SIGNATURE */, 16, 64, (uint) signature.Length];
        var file = new byte[64 + signature.Length];
        for (int i = 0; i < header.Length; i++) {
            BinaryPrimitives.WriteUInt32LittleEndian(file.AsSpan(i * 4), header[i]);
        }

        signature.CopyTo(file, 64);
        return file;
    }

    public static byte[] BuildUniversal(params MachOBuilder[] slices) => BuildUniversal(slices.Select(s => (s.CpuType, s.Build())).ToArray());

    public static byte[] BuildUniversal(params (uint CpuType, byte[] Content)[] slices)
    {
        using var file = new MemoryStream();
        file.SetLength(8 + slices.Length * 20);
        for (int i = 0; i < slices.Length; i++) {
            var slice = slices[i].Content;
            var start = (file.Length + 0x3fff) / 0x4000 * 0x4000;
            file.SetLength(start);
            file.Position = start;
            file.Write(slice);
            uint[] entry = [slices[i].CpuType, 0, (uint) start, (uint) slice.Length, 14];
            for (int j = 0; j < entry.Length; j++) {
                BinaryPrimitives.WriteUInt32BigEndian(file.GetBuffer().AsSpan(8 + i * 20 + j * 4), entry[j]);
            }
        }

        BinaryPrimitives.WriteUInt32BigEndian(file.GetBuffer(), 0xcafebabe);
        BinaryPrimitives.WriteUInt32BigEndian(file.GetBuffer().AsSpan(4), (uint) slices.Length);
        return file.ToArray();
    }
}

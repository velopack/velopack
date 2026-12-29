using System.Buffers.Binary;

namespace Velopack.Packaging;

public class BinDetect
{
    private enum MagicMachO : uint
    {
        MH_MAGIC = 0xfeedface,
        MH_CIGAM = 0xcefaedfe,
        MH_MAGIC_64 = 0xfeedfacf,
        MH_CIGAM_64 = 0xcffaedfe,
        // https://developer.apple.com/documentation/kernel/fat_header/1558632-magic/
        // https://opensource.apple.com/source/file/file-80.40.2/file/magic/Magdir/cafebabe.auto.html
        FAT_MAGIC = 0xcafebabe,
        FAT_CIGAM = 0xbebafeca,
    }

    public static bool IsMachOImage(string filePath)
    {
        using (BinaryReader reader = new BinaryReader(File.OpenRead(filePath))) {
            if (reader.BaseStream.Length < 256) // Header size
                return false;

            return HasMachOMagic(reader.ReadBytes(MachOMagicLength));
        }
    }

    /// <summary>How much of a file <see cref="HasMachOMagic"/> looks at.</summary>
    public const int MachOMagicLength = 8;

    /// <summary>
    /// Whether <paramref name="header"/>, the first <see cref="MachOMagicLength"/> bytes of a file, starts with a Mach-O or FAT
    /// magic number. Unlike <see cref="IsMachOImage"/> this does not check the file is at least a header long; the caller has
    /// the length.
    /// </summary>
    public static bool HasMachOMagic(ReadOnlySpan<byte> header)
    {
        if (header.Length < MachOMagicLength) {
            return false;
        }

        // A Java class starts like a FAT file. The next field is the number of architectures in a FAT file, of which there are
        // only a few, and the version of the class format, which starts at 45.
        if (BinaryPrimitives.ReadUInt32BigEndian(header) == (uint) MagicMachO.FAT_MAGIC) {
            return BinaryPrimitives.ReadUInt32BigEndian(header[4..]) is > 0 and < 20;
        }

        return Enum.IsDefined(typeof(MagicMachO), BinaryPrimitives.ReadUInt32LittleEndian(header));
    }

    // First four bytes of valid ELF, as defined in https://github.com/torvalds/linux/blob/aae703b/include/uapi/linux/elf.h
    //    0x7f (DEL), 'E', 'L', 'F'
    private static ReadOnlySpan<byte> ElfMagic => "\u007f"u8 + "ELF"u8;

    public static bool IsElfImage(string filePath)
    {
        using FileStream fileStream = File.OpenRead(filePath);
        using BinaryReader reader = new(fileStream);

        if (reader.BaseStream.Length < 16) // EI_NIDENT = 16
        {
            return false;
        }

        byte[] eIdent = reader.ReadBytes(4);

        return
            eIdent[0] == ElfMagic[0] &&
            eIdent[1] == ElfMagic[1] &&
            eIdent[2] == ElfMagic[2] &&
            eIdent[3] == ElfMagic[3];
    }
}
#nullable enable
namespace Velopack.Packaging.Unix.Pkg;

/// <summary>The CRC of the POSIX tool 'cksum', which a bill of materials has for each file. It is not the CRC of zip and gzip.</summary>
internal static class PosixChecksum
{
    private static readonly uint[] Table = CreateTable();

    public static uint Compute(Stream content)
    {
        uint crc = 0;
        long length = 0;
        var buffer = new byte[81920];
        for (int read; (read = content.Read(buffer)) > 0; length += read) {
            foreach (var b in buffer.AsSpan(0, read)) {
                crc = Append(crc, b);
            }
        }

        // the length follows the content, in as many bytes as it needs
        for (; length > 0; length >>= 8) {
            crc = Append(crc, (byte) length);
        }

        return ~crc;
    }

    private static uint Append(uint crc, byte value) => (crc << 8) ^ Table[(crc >> 24) ^ value];

    private static uint[] CreateTable()
    {
        var table = new uint[256];
        for (uint i = 0; i < table.Length; i++) {
            var crc = i << 24;
            for (int bit = 0; bit < 8; bit++) {
                crc = (crc & 0x80000000) != 0 ? (crc << 1) ^ 0x04C11DB7 : crc << 1;
            }

            table[i] = crc;
        }

        return table;
    }
}

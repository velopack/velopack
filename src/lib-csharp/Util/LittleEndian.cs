namespace Velopack.Util
{
    /// <summary>
    /// Little-endian integer access into byte arrays, independent of the host byte order.
    /// </summary>
    internal static class LittleEndian
    {
        public static ushort ReadUInt16(byte[] b, int o) => (ushort) (b[o] | (b[o + 1] << 8));

        public static uint ReadUInt32(byte[] b, int o) => (uint) (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24));

        public static ulong ReadUInt64(byte[] b, int o) => ReadUInt32(b, o) | ((ulong) ReadUInt32(b, o + 4) << 32);

        public static void WriteUInt16(byte[] b, int o, ushort v)
        {
            b[o] = (byte) v;
            b[o + 1] = (byte) (v >> 8);
        }

        public static void WriteUInt32(byte[] b, int o, uint v)
        {
            b[o] = (byte) v;
            b[o + 1] = (byte) (v >> 8);
            b[o + 2] = (byte) (v >> 16);
            b[o + 3] = (byte) (v >> 24);
        }

        public static void WriteUInt64(byte[] b, int o, ulong v)
        {
            WriteUInt32(b, o, (uint) v);
            WriteUInt32(b, o + 4, (uint) (v >> 32));
        }
    }
}

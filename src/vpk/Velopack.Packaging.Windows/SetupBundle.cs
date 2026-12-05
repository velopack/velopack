using System.IO.MemoryMappedFiles;
using Velopack.Util;

namespace Velopack.Packaging.Windows;

public static class SetupBundle
{
    private static readonly byte[] SquirrelBundleSignature = [
        // 64 bytes represent the bundle signature: SHA-256 for "squirrel bundle"
        0x94, 0xf0, 0xb1, 0x7b, 0x68, 0x93, 0xe0, 0x29,
        0x37, 0xeb, 0x34, 0xef, 0x53, 0xaa, 0xe7, 0xd4,
        0x2b, 0x54, 0xf5, 0x70, 0x7e, 0xf5, 0xd6, 0xf5,
        0x78, 0x54, 0x98, 0x3e, 0x5e, 0x94, 0xed, 0x7d
    ];

    public static bool IsBundle(string setupPath, out long bundleOffset, out long bundleLength)
    {
        long offset = 0;
        long length = 0;

        void FindBundleHeader()
        {
            using var memoryMappedFile = MemoryMappedFile.CreateFromFile(setupPath, FileMode.Open, null, 0, MemoryMappedFileAccess.Read);
            using MemoryMappedViewAccessor accessor = memoryMappedFile.CreateViewAccessor(0, 0, MemoryMappedFileAccess.Read);

            int position = SearchInFile(accessor, SquirrelBundleSignature);
            if (position == -1) {
                throw new Exception("PlaceHolderNotFoundInAppHostException");
            }

            offset = accessor.ReadInt64(position - 16);
            length = accessor.ReadInt64(position - 8);
        }

        IoUtil.Retry(FindBundleHeader);

        bundleOffset = offset;
        bundleLength = length;

        return bundleOffset != 0 && bundleLength != 0;
    }

    public static long CreatePackageBundle(string setupPath, string packagePath)
    {
        long bundleOffset, bundleLength;
        Stream? pkgStream = null, setupStream = null;

        try {
            pkgStream = IoUtil.Retry(() => File.OpenRead(packagePath), retries: 10);
            setupStream = IoUtil.Retry(() => File.Open(setupPath, FileMode.Append, FileAccess.Write), retries: 10);
            bundleOffset = setupStream.Position;
            bundleLength = pkgStream.Length;
            pkgStream.CopyTo(setupStream);
        } finally {
            pkgStream?.Dispose();
            setupStream?.Dispose();
        }

        byte[] placeholder = [
            // 8 bytes represent the package offset
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            // 8 bytes represent the package length
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            .. SquirrelBundleSignature
        ];

        var data = new byte[16];
        Array.Copy(BitConverter.GetBytes(bundleOffset), data, 8);
        Array.Copy(BitConverter.GetBytes(bundleLength), 0, data, 8, 8);

        // replace the beginning of the placeholder with the bytes from 'data'
        RetryOnIOError(
            () =>
                SearchAndReplace(setupPath, placeholder, data, pad0s: false));

        // memory-mapped write does not updating last write time
        RetryOnIOError(
            () =>
                File.SetLastWriteTimeUtc(setupPath, DateTime.UtcNow));

        if (!IsBundle(setupPath, out var offset, out var length))
            throw new InvalidOperationException("Internal logic error writing setup bundle.");

        return bundleOffset;
    }

    internal static unsafe void SearchAndReplace(
        MemoryMappedViewAccessor accessor,
        byte[] searchPattern,
        byte[] patternToReplace,
        bool pad0s = true)
    {
        byte* pointer = null;

        try {
            accessor.SafeMemoryMappedViewHandle.AcquirePointer(ref pointer);
            byte* bytes = pointer + accessor.PointerOffset;

            int position = KMPSearch(searchPattern, bytes, accessor.Capacity);
            if (position < 0) {
                throw new Exception("PlaceHolderNotFoundInAppHostException");
            }

            accessor.WriteArray(
                position: position,
                array: patternToReplace,
                offset: 0,
                count: patternToReplace.Length);

            if (pad0s) {
                Pad0(searchPattern, patternToReplace, bytes, position);
            }
        } finally {
            if (pointer != null) {
                accessor.SafeMemoryMappedViewHandle.ReleasePointer();
            }
        }
    }

    private static unsafe void Pad0(byte[] searchPattern, byte[] patternToReplace, byte* bytes, int offset)
    {
        if (patternToReplace.Length < searchPattern.Length) {
            for (int i = patternToReplace.Length; i < searchPattern.Length; i++) {
                bytes[i + offset] = 0x0;
            }
        }
    }

    public static void SearchAndReplace(
        string filePath,
        byte[] searchPattern,
        byte[] patternToReplace,
        bool pad0s = true)
    {
        using var mappedFile = MemoryMappedFile.CreateFromFile(filePath);
        using var accessor = mappedFile.CreateViewAccessor();
        SearchAndReplace(accessor, searchPattern, patternToReplace, pad0s);
    }

    public static unsafe int SearchInFile(MemoryMappedViewAccessor accessor, byte[] searchPattern)
    {
        var safeBuffer = accessor.SafeMemoryMappedViewHandle;
        return KMPSearch(searchPattern, (byte*) safeBuffer.DangerousGetHandle(), (long) safeBuffer.ByteLength);
    }

    // See: https://en.wikipedia.org/wiki/Knuth%E2%80%93Morris%E2%80%93Pratt_algorithm
    private static int[] ComputeKMPFailureFunction(byte[] pattern)
    {
        int[] table = new int[pattern.Length];
        if (pattern.Length >= 1) {
            table[0] = -1;
        }

        if (pattern.Length >= 2) {
            table[1] = 0;
        }

        int pos = 2;
        int cnd = 0;
        while (pos < pattern.Length) {
            if (pattern[pos - 1] == pattern[cnd]) {
                table[pos] = cnd + 1;
                cnd++;
                pos++;
            } else if (cnd > 0) {
                cnd = table[cnd];
            } else {
                table[pos] = 0;
                pos++;
            }
        }

        return table;
    }

    // See: https://en.wikipedia.org/wiki/Knuth%E2%80%93Morris%E2%80%93Pratt_algorithm
    private static unsafe int KMPSearch(byte[] pattern, byte* bytes, long bytesLength)
    {
        int m = 0;
        int i = 0;
        int[] table = ComputeKMPFailureFunction(pattern);

        while (m + i < bytesLength) {
            if (pattern[i] == bytes[m + i]) {
                if (i == pattern.Length - 1) {
                    return m;
                }

                i++;
            } else {
                if (table[i] > -1) {
                    m = m + i - table[i];
                    i = table[i];
                } else {
                    m++;
                    i = 0;
                }
            }
        }

        return -1;
    }

    public const int NumberOfRetries = 500;
    public const int NumMilliSecondsToWait = 100;

    public static void RetryOnIOError(Action func)
    {
        for (int i = 1; i <= NumberOfRetries; i++) {
            try {
                func();
                break;
            } catch (IOException) when (i < NumberOfRetries) {
                Thread.Sleep(NumMilliSecondsToWait);
            }
        }
    }

    public class HResultException : Exception
    {
        public readonly int Win32HResult;

        public HResultException(int hResult) : base(hResult.ToString("X4"))
        {
            Win32HResult = hResult;
        }
    }
}
#nullable enable
using System.Buffers.Binary;
using System.Formats.Asn1;
using System.Security.Cryptography;
using System.Text;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Signing;

/// <param name="Identifier">The bundle identifier, or for a file that is not in a bundle its name without the extension.</param>
public sealed record MachOSignOptions(string Identifier)
{
    /// <summary>An XML property list, or null for a library.</summary>
    public string? Entitlements { get; init; }

    /// <summary>The Info.plist of the bundle whose main executable this is. Without it, one embedded in the file is used.</summary>
    public byte[]? InfoPlist { get; init; }

    /// <summary>The seal over the rest of that bundle.</summary>
    public byte[]? CodeResources { get; init; }
}

/// <summary>Signs a 64-bit Mach-O file, as codesign does. Layout: Apple's cs_blobs.h and Security/codedirectory.h.</summary>
public sealed class MachOSigner(SigningIdentity identity)
{
    private const int PageSize = 4096, PageSizeLog2 = 12, HashSize = SHA256.HashSizeInBytes;
    private const int CodeDirectoryHeaderSize = 96;
    private const uint AdHocFlag = 0x2, HardenedRuntimeFlag = 0x10000;
    private const uint CmsSlot = 0x10000;
    private const string Sha256Oid = "2.16.840.1.101.3.4.2.1";

    /// <summary>Signs in place, with the hardened runtime, and returns the cdhash of every architecture in file order.</summary>
    public IReadOnlyList<byte[]> Sign(string path, MachOSignOptions options)
    {
        // A new file, not a rewrite: the kernel caches signatures per inode. The original may also be read-only.
        var temp = path + ".signing";
        try {
            var hashes = new List<byte[]>();
            using (var input = File.OpenRead(path))
            using (var output = File.Create(temp)) {
                var slices = MachOSlice.ReadAll(input);
                if (slices[0].Offset == 0) {
                    hashes.Add(SignSlice(input, output, slices[0], options));
                } else {
                    SignUniversal(input, output, slices, options, hashes);
                }
            }

            if (OperatingSystem.IsWindows()) {
                File.SetAttributes(path, File.GetAttributes(path) & ~FileAttributes.ReadOnly); // or it cannot be replaced
            } else {
                File.SetUnixFileMode(temp, File.GetUnixFileMode(path));
            }

            File.Move(temp, path, overwrite: true);
            return hashes;
        } finally {
            File.Delete(temp);
        }
    }

    private void SignUniversal(FileStream input, FileStream output, List<MachOSlice> slices, MachOSignOptions options, List<byte[]> hashes)
    {
        var header = new byte[MachOFile.UniversalHeaderSize + slices.Count * MachOFile.UniversalEntrySize];
        MachOFile.TryRead(input, 0, header);
        output.Write(header);
        for (int i = 0; i < slices.Count; i++) {
            var entry = header.AsSpan(MachOFile.UniversalHeaderSize + i * MachOFile.UniversalEntrySize);
            var alignment = 1L << (int) BinaryPrimitives.ReadUInt32BigEndian(entry[16..]);
            var start = AlignUp(output.Position, alignment);
            output.Position = start;
            hashes.Add(SignSlice(input, output, slices[i], options));
            if (output.Position > UInt32.MaxValue) throw new UserInfoException($"'{input.Name}' is larger than 4 GB, which cannot be signed.");
            BinaryPrimitives.WriteUInt32BigEndian(entry[8..], (uint) start);
            BinaryPrimitives.WriteUInt32BigEndian(entry[12..], (uint) (output.Position - start));
        }

        output.Position = 0;
        output.Write(header);
    }

    /// <summary>Copies one architecture to the output with its new signature behind it, and returns the cdhash.</summary>
    private byte[] SignSlice(FileStream input, FileStream output, MachOSlice slice, MachOSignOptions options)
    {
        // Special slots 1 to 7: Info.plist, requirements, CodeResources, (unused), entitlements, (unused), entitlements as DER.
        // No requirements: macOS then derives them from the certificate or the cdhash.
        var requirements = CreateBlob(0xfade0c01, new byte[4]);
        var entitlements = options.Entitlements == null ? null : Entitlements.Parse(options.Entitlements);
        var xmlEntitlements = entitlements == null ? null : CreateBlob(0xfade7171, entitlements.Xml);
        var derEntitlements = entitlements == null ? null : CreateBlob(0xfade7172, entitlements.Der);
        byte[]?[] special = [
            options.InfoPlist ?? ReadEmbeddedInfoPlist(input, slice), requirements, options.CodeResources, null,
            xmlEntitlements, null, derEntitlements,
        ];
        var specialCount = Array.FindLastIndex(special, s => s != null) + 1;

        // An existing signature is replaced. Without one, what is signed has to end at a multiple of 16.
        var codeSize = slice.SignatureCommand >= 0 ? slice.SignatureOffset : AlignUp(slice.Size, 16);
        var pageCount = (int) ((codeSize + PageSize - 1) / PageSize);
        var identifier = Encoding.UTF8.GetBytes(options.Identifier + "\0");
        var teamId = identity.TeamId == null ? [] : Encoding.UTF8.GetBytes(identity.TeamId + "\0");
        var hashOffset = CodeDirectoryHeaderSize + identifier.Length + teamId.Length + specialCount * HashSize;
        var directory = new byte[hashOffset + pageCount * HashSize];

        // The size of the signature is part of what is signed, so it has to be known before the size of the CMS signature is.
        var cmsSize = identity.Certificate == null ? 0 : 14000 + identity.Issuers.Append(identity.Certificate).Sum(c => c.RawData.Length);
        var signatureSize = AlignUp(
            12 + 5 * 8 + directory.Length + requirements.Length + (xmlEntitlements?.Length ?? 0) + (derEntitlements?.Length ?? 0) + 8 + cmsSize, 16);
        if (codeSize + signatureSize > UInt32.MaxValue) throw new UserInfoException($"'{input.Name}' is larger than 4 GB, which cannot be signed.");

        var header = PatchHeader(slice, (uint) codeSize, (uint) signatureSize);
        CopyAndHashPages(input, output, slice, header, codeSize, directory.AsSpan(hashOffset));

        void Write32(int at, uint value) => BinaryPrimitives.WriteUInt32BigEndian(directory.AsSpan(at), value);
        void Write64(int at, ulong value) => BinaryPrimitives.WriteUInt64BigEndian(directory.AsSpan(at), value);
        Write32(0, 0xfade0c02);
        Write32(4, (uint) directory.Length);
        Write32(8, 0x20500); // the first version with the hardened runtime
        Write32(12, HardenedRuntimeFlag | (identity.Certificate == null ? AdHocFlag : 0));
        Write32(16, (uint) hashOffset);
        Write32(20, CodeDirectoryHeaderSize); // where the identifier is
        Write32(24, (uint) specialCount);
        Write32(28, (uint) pageCount);
        Write32(32, (uint) codeSize);
        directory[36] = HashSize;
        directory[37] = 2; // SHA-256
        directory[39] = PageSizeLog2;
        Write32(48, teamId.Length == 0 ? 0 : (uint) (CodeDirectoryHeaderSize + identifier.Length));
        Write64(64, slice.TextOffset);
        Write64(72, slice.TextSize);
        Write64(80, slice.IsExecutable ? 1u : 0); // CS_EXECSEG_MAIN_BINARY
        Write32(88, slice.SdkVersion);
        identifier.CopyTo(directory, CodeDirectoryHeaderSize);
        teamId.CopyTo(directory, CodeDirectoryHeaderSize + identifier.Length);
        for (int i = 0; i < specialCount; i++) {
            if (special[i] is { } data) SHA256.HashData(data, directory.AsSpan(hashOffset - (i + 1) * HashSize)); // they count backwards
        }

        var hash = SHA256.HashData(directory);
        var cdHash = hash[..20];
        var blobs = new List<(uint Slot, byte[] Data)> { (0, directory), (2, requirements) };
        if (xmlEntitlements != null) blobs.Add((5, xmlEntitlements));
        if (derEntitlements != null) blobs.Add((7, derEntitlements));
        blobs.Add((CmsSlot, CreateBlob(0xfade0b01, identity.Certificate == null ? [] : SignDirectory(directory, hash, cdHash))));

        var signature = new byte[signatureSize];
        var size = 12 + blobs.Count * 8 + blobs.Sum(b => b.Data.Length);
        if (size > signatureSize) throw new UserInfoException($"The signature of '{input.Name}' is larger than the space reserved for it.");
        BinaryPrimitives.WriteUInt32BigEndian(signature, 0xfade0cc0);
        BinaryPrimitives.WriteUInt32BigEndian(signature.AsSpan(4), (uint) size);
        BinaryPrimitives.WriteUInt32BigEndian(signature.AsSpan(8), (uint) blobs.Count);
        var position = 12 + blobs.Count * 8;
        foreach (var (i, blob) in blobs.Index()) {
            BinaryPrimitives.WriteUInt32BigEndian(signature.AsSpan(12 + i * 8), blob.Slot);
            BinaryPrimitives.WriteUInt32BigEndian(signature.AsSpan(16 + i * 8), (uint) position);
            blob.Data.CopyTo(signature, position);
            position += blob.Data.Length;
        }

        output.Write(signature);
        return cdHash;
    }

    /// <summary>The Mach-O header and the load commands with the signature in them, whose hash is part of the signature.</summary>
    private static byte[] PatchHeader(MachOSlice slice, uint codeSize, uint signatureSize)
    {
        var header = slice.Header.ToArray();
        void Write32(int at, uint value) => BinaryPrimitives.WriteUInt32LittleEndian(header.AsSpan(at), value);
        void Write64(int at, ulong value) => BinaryPrimitives.WriteUInt64LittleEndian(header.AsSpan(at), value);

        var command = slice.SignatureCommand;
        if (command < 0) {
            command = 32 + (int) slice.Read32(20);
            Write32(16, slice.Read32(16) + 1);
            Write32(20, slice.Read32(20) + 16);
        }

        Write32(command, 0x1d); // LC_CODE_SIGNATURE
        Write32(command + 4, 16);
        Write32(command + 8, codeSize);
        Write32(command + 12, signatureSize);

        // the signature belongs to __LINKEDIT, whose size in memory is a multiple of the page size of Apple Silicon
        var linkeditSize = (ulong) codeSize + signatureSize - slice.Read64(slice.LinkeditCommand + 40);
        Write64(slice.LinkeditCommand + 48, linkeditSize);
        Write64(slice.LinkeditCommand + 32, (ulong) AlignUp((long) linkeditSize, 0x4000));
        return header;
    }

    /// <summary>Writes the header and the rest of the code, without holding a file in memory that may be hundreds of megabytes.</summary>
    private static void CopyAndHashPages(FileStream input, FileStream output, MachOSlice slice, byte[] header, long codeSize, Span<byte> hashes)
    {
        var buffer = new byte[256 * PageSize];
        var page = 0;
        for (long at = 0; at < codeSize; at += buffer.Length) {
            var chunk = buffer.AsSpan(0, (int) Math.Min(buffer.Length, codeSize - at));
            var available = (int) Math.Clamp(slice.Size - at, 0, chunk.Length);
            chunk[available..].Clear(); // padding
            if (!MachOFile.TryRead(input, slice.Offset + at, chunk[..available])) throw new EndOfStreamException($"'{input.Name}' is truncated.");
            if (at < header.Length) {
                var part = header.AsSpan((int) at);
                part[..Math.Min(part.Length, chunk.Length)].CopyTo(chunk);
            }

            for (int i = 0; i < chunk.Length; i += PageSize) {
                SHA256.HashData(chunk[i..Math.Min(i + PageSize, chunk.Length)], hashes[(page++ * HashSize)..]);
            }

            output.Write(chunk);
        }
    }

    private static byte[]? ReadEmbeddedInfoPlist(FileStream input, MachOSlice slice)
    {
        if (slice.InfoPlist is not { } range) return null;
        if (range.Size > slice.Size) throw new UserInfoException($"The Info.plist in '{input.Name}' is damaged.");
        var data = new byte[range.Size];
        return MachOFile.TryRead(input, slice.Offset + range.Offset, data)
            ? data
            : throw new UserInfoException($"The Info.plist in '{input.Name}' is damaged.");
    }

    /// <summary>The CMS signature, with the two attributes in which Apple repeats the hash of the code directory.</summary>
    private byte[] SignDirectory(byte[] directory, byte[] hash, byte[] cdHash)
    {
        var plist = $"""
            <?xml version="1.0" encoding="UTF-8"?>
            <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
            <plist version="1.0"><dict><key>cdhashes</key><array><data>{Convert.ToBase64String(cdHash)}</data></array></dict></plist>
            """.ReplaceLineEndings("\n");
        var hashes = new AsnWriter(AsnEncodingRules.DER);
        hashes.WriteOctetString(Encoding.UTF8.GetBytes(plist));
        var hashWithType = new AsnWriter(AsnEncodingRules.DER);
        using (hashWithType.PushSequence()) {
            hashWithType.WriteObjectIdentifier(Sha256Oid);
            hashWithType.WriteOctetString(hash);
        }

        return identity.SignCms(
            directory, CreateAttribute("1.2.840.113635.100.9.1", hashes), CreateAttribute("1.2.840.113635.100.9.2", hashWithType));

        static CryptographicAttributeObject CreateAttribute(string oid, AsnWriter value) =>
            new(new Oid(oid), [new AsnEncodedData(oid, value.Encode())]);
    }

    private static byte[] CreateBlob(uint magic, byte[] data)
    {
        var blob = new byte[8 + data.Length];
        BinaryPrimitives.WriteUInt32BigEndian(blob, magic);
        BinaryPrimitives.WriteUInt32BigEndian(blob.AsSpan(4), (uint) blob.Length);
        data.CopyTo(blob, 8);
        return blob;
    }

    private static long AlignUp(long value, long alignment) => (value + alignment - 1) / alignment * alignment;
}

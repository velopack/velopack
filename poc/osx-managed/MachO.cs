#nullable enable
using System.Buffers.Binary;
using System.Formats.Asn1;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Security.Cryptography.Pkcs;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Xml.Linq;

namespace OsxManaged;

/// <summary>What a signature is made with. No certificate means ad-hoc.</summary>
public record Identity(X509Certificate2? Certificate, X509Certificate2Collection Chain, string? TimestampUrl)
{
    /// <summary>As codesign does, only for certificates Apple issued, which have one of its marker extensions.</summary>
    public string? TeamId => Certificate?.Extensions.Any(e => e.Oid!.Value!.StartsWith("1.2.840.113635.100.6.1.", StringComparison.Ordinal)) != true
        ? null
        : Certificate.SubjectName.EnumerateRelativeDistinguishedNames()
            .FirstOrDefault(r => !r.HasMultipleElements && r.GetSingleElementType().Value == "2.5.4.11")?.GetSingleElementValue();

    /// <summary>Opens a p12 with the certificate, its key and optionally the rest of the chain.</summary>
    public static Identity FromP12(string path, string password, string? timestampUrl)
    {
        var flags = OperatingSystem.IsMacOS() ? X509KeyStorageFlags.DefaultKeySet : X509KeyStorageFlags.EphemeralKeySet;
        var all = X509CertificateLoader.LoadPkcs12CollectionFromFile(path, password, flags);
        var leaf = all.FirstOrDefault(c => c.HasPrivateKey) ?? throw new InvalidDataException($"{path} has no private key");
        return new Identity(leaf, [.. all.Where(c => c != leaf)], timestampUrl);
    }

    /// <summary>A detached CMS signature over a code directory, or over the checksum of a xar.</summary>
    public byte[] Sign(byte[] content, params CryptographicAttributeObject[] attributes)
    {
        var cms = new SignedCms(new ContentInfo(content), detached: true);
        var signer = new CmsSigner(SubjectIdentifierType.IssuerAndSerialNumber, Certificate!) {
            DigestAlgorithm = new Oid("2.16.840.1.101.3.4.2.1"), IncludeOption = X509IncludeOption.EndCertOnly,
        };
        signer.Certificates.AddRange(Chain);
        signer.SignedAttributes.Add(new Pkcs9SigningTime());
        foreach (var a in attributes) signer.SignedAttributes.Add(a);
        cms.ComputeSignature(signer);

        if (TimestampUrl != null) {
            var request = Rfc3161TimestampRequest.CreateFromSignerInfo(cms.SignerInfos[0], HashAlgorithmName.SHA256, requestSignerCertificates: true);
            using var http = new HttpClient();
            var body = new ByteArrayContent(request.Encode()) { Headers = { ContentType = new MediaTypeHeaderValue("application/timestamp-query") } };
            using var response = http.PostAsync(TimestampUrl, body).GetAwaiter().GetResult().EnsureSuccessStatusCode();
            var token = request.ProcessResponse(response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult(), out _);
            cms.SignerInfos[0].AddUnsignedAttribute(new AsnEncodedData("1.2.840.113549.1.9.16.2.14", token.AsSignedCms().Encode()));
        }

        return cms.Encode();
    }
}

/// <summary>Signs a 64-bit Mach-O file, thin or universal. Layout: Apple's cs_blobs.h and Security/codedirectory.h.</summary>
public static class MachO
{
    private const int Page = 4096, HashSize = 32;
    private const uint Runtime = 0x10000, AdHoc = 2;

    public static bool Is(string path)
    {
        Span<byte> b = stackalloc byte[8];
        using var f = File.OpenRead(path);
        if (f.ReadAtLeast(b, 8, false) < 8) return false;
        var magic = BinaryPrimitives.ReadUInt32BigEndian(b);
        // 0xcafebabe is also a Java class file, whose version is never this small
        return magic == 0xcffaedfe || (magic == 0xcafebabe && BinaryPrimitives.ReadUInt32BigEndian(b[4..]) < 20);
    }

    public static List<(uint Cpu, byte[] Data, int Align)> Slices(byte[] file)
    {
        uint Be(int at) => BinaryPrimitives.ReadUInt32BigEndian(file.AsSpan(at));
        if (Be(0) != 0xcafebabe) return [(BinaryPrimitives.ReadUInt32LittleEndian(file.AsSpan(4)), file, 0)];
        return Enumerable.Range(0, (int) Be(4)).Select(i => 8 + i * 20)
            .Select(a => (Be(a), file.AsSpan((int) Be(a + 8), (int) Be(a + 12)).ToArray(), (int) Be(a + 16))).ToList();
    }

    public static bool IsExecutable(byte[] file) => BinaryPrimitives.ReadUInt32LittleEndian(Slices(file)[0].Data.AsSpan(12)) == 2;

    /// <summary>Signs in place and returns the cdhash of every architecture.</summary>
    public static List<string> Sign(string path, string identifier, Identity id, string? entitlements, byte[]? infoPlist = null, byte[]? codeResources = null)
    {
        var file = File.ReadAllBytes(path);
        var slices = Slices(file);
        var hashes = new List<string>();
        var signed = slices.Select(s => (s.Cpu, Data: SignSlice(s.Data, identifier, id, entitlements, infoPlist, codeResources, hashes), s.Align)).ToList();
        if (slices[0].Align == 0) {
            file = signed[0].Data;
        } else {
            var ms = new MemoryStream();
            ms.Write(file, 0, 8 + slices.Count * 20);
            foreach (var (i, s) in signed.Index()) {
                var align = 1L << s.Align;
                ms.SetLength((ms.Length + align - 1) / align * align);
                BinaryPrimitives.WriteUInt32BigEndian(ms.GetBuffer().AsSpan(8 + i * 20 + 8), (uint) ms.Length);
                BinaryPrimitives.WriteUInt32BigEndian(ms.GetBuffer().AsSpan(8 + i * 20 + 12), (uint) s.Data.Length);
                ms.Position = ms.Length;
                ms.Write(s.Data);
            }
            file = ms.ToArray();
        }

        // A new file, not a rewrite: the kernel caches signatures per inode. The original may be read-only.
        var tmp = path + ".signing";
        File.WriteAllBytes(tmp, file);
        if (!OperatingSystem.IsWindows()) File.SetUnixFileMode(tmp, File.GetUnixFileMode(path));
        File.Move(tmp, path, true);
        return hashes;
    }

    private static byte[] SignSlice(byte[] m, string identifier, Identity id, string? entitlements, byte[]? info, byte[]? resources, List<string> hashes)
    {
        if (m.Length < 32 || BinaryPrimitives.ReadUInt32BigEndian(m) != 0xcffaedfe) throw new NotSupportedException("only 64-bit code can be signed");
        uint U32(int at) => BinaryPrimitives.ReadUInt32LittleEndian(m.AsSpan(at));
        ulong U64(int at) => BinaryPrimitives.ReadUInt64LittleEndian(m.AsSpan(at));
        int ncmds = (int) U32(16), end = 32 + (int) U32(20), signature = -1, linkedit = -1, firstSection = int.MaxValue;
        ulong textOffset = 0, textSize = 0;
        uint sdk = 0;
        for (int i = 0, at = 32; i < ncmds; i++, at += (int) U32(at + 4)) {
            switch (U32(at)) {
            case 0x1d: signature = at; break;
            case 0x32: sdk = U32(at + 16); break; // LC_BUILD_VERSION
            case 0x24: sdk = U32(at + 12); break; // LC_VERSION_MIN_MACOSX
            case 0x19:
                var name = Encoding.ASCII.GetString(m, at + 8, 16).TrimEnd('\0');
                if (name == "__LINKEDIT") linkedit = at;
                if (name == "__TEXT") (textOffset, textSize) = (U64(at + 40), U64(at + 48));
                for (int s = 0; s < U32(at + 64); s++) {
                    var section = at + 72 + s * 80;
                    var offset = (int) U32(section + 48);
                    if (offset > 0) firstSection = Math.Min(firstSection, offset);
                    // the Info.plist of a tool that is a single file
                    if (name == "__TEXT" && Encoding.ASCII.GetString(m, section, 16).TrimEnd('\0') == "__info_plist")
                        info ??= m.AsSpan(offset, (int) U64(section + 40)).ToArray();
                }
                break;
            }
        }

        if (linkedit < 0) throw new InvalidDataException("Mach-O without __LINKEDIT");
        if (signature >= 0 && (long) U32(signature + 8) + U32(signature + 12) + 16 < m.Length) throw new InvalidDataException("data after the signature");
        var codeLimit = signature >= 0 ? (int) U32(signature + 8) : (m.Length + 15) & ~15;
        if (signature < 0) {
            if (end + 16 > firstSection) throw new InvalidDataException("no room for a signature load command");
            signature = end;
        }

        byte[] Blob(uint magic, byte[] data)
        {
            var b = new byte[8 + data.Length];
            BinaryPrimitives.WriteUInt32BigEndian(b, magic);
            BinaryPrimitives.WriteUInt32BigEndian(b.AsSpan(4), (uint) b.Length);
            data.CopyTo(b, 8);
            return b;
        }

        var requirements = Blob(0xfade0c01, new byte[4]); // none: macOS derives them from the certificate or the cdhash
        var xml = entitlements == null ? null : Blob(0xfade7171, Encoding.UTF8.GetBytes(entitlements));
        var der = entitlements == null ? null : Blob(0xfade7172, EntitlementsDer(entitlements));
        byte[]?[] special = [info, requirements, resources, null, xml, null, der];
        var specialCount = Array.FindLastIndex(special, s => s != null) + 1;

        byte[] ident = Encoding.UTF8.GetBytes(identifier + "\0"), team = id.TeamId is { } t ? Encoding.UTF8.GetBytes(t + "\0") : [];
        int pages = (codeLimit + Page - 1) / Page, hashOffset = 96 + ident.Length + team.Length + specialCount * HashSize;
        var cdLength = hashOffset + pages * HashSize;
        // Reserve room for the CMS signature, whose size is only known afterwards.
        var superSize = 12 + 5 * 8 + cdLength + requirements.Length + (xml?.Length ?? 0) + (der?.Length ?? 0) + (id.Certificate == null ? 8 : 18000);
        superSize = (superSize + 15) & ~15;

        var o = new byte[codeLimit + superSize];
        m.AsSpan(0, Math.Min(codeLimit, m.Length)).CopyTo(o);
        void P32(int at, uint v) => BinaryPrimitives.WriteUInt32LittleEndian(o.AsSpan(at), v);
        if (signature == end) {
            P32(16, (uint) ncmds + 1);
            P32(20, (uint) (end - 32 + 16));
        }
        P32(signature, 0x1d); P32(signature + 4, 16); P32(signature + 8, (uint) codeLimit); P32(signature + 12, (uint) superSize);
        var linkSize = (ulong) o.Length - U64(linkedit + 40);
        BinaryPrimitives.WriteUInt64LittleEndian(o.AsSpan(linkedit + 48), linkSize);
        BinaryPrimitives.WriteUInt64LittleEndian(o.AsSpan(linkedit + 32), (linkSize + 0x3fff) & ~0x3ffful);

        var cd = new byte[cdLength];
        void B32(int at, uint v) => BinaryPrimitives.WriteUInt32BigEndian(cd.AsSpan(at), v);
        void B64(int at, ulong v) => BinaryPrimitives.WriteUInt64BigEndian(cd.AsSpan(at), v);
        B32(0, 0xfade0c02); B32(4, (uint) cdLength); B32(8, 0x20500);
        B32(12, Runtime | (id.Certificate == null ? AdHoc : 0));
        B32(16, (uint) hashOffset); B32(20, 96); B32(24, (uint) specialCount); B32(28, (uint) pages); B32(32, (uint) codeLimit);
        cd[36] = HashSize; cd[37] = 2 /* SHA-256 */; cd[39] = 12 /* log2 of the page size */;
        B32(48, team.Length == 0 ? 0 : (uint) (96 + ident.Length));
        B64(64, textOffset); B64(72, textSize); B64(80, U32(12) == 2 ? 1ul : 0);
        B32(88, sdk);
        ident.CopyTo(cd, 96);
        team.CopyTo(cd, 96 + ident.Length);
        for (int i = 0; i < specialCount; i++) {
            if (special[i] != null) SHA256.HashData(special[i]!, cd.AsSpan(hashOffset - (i + 1) * HashSize));
        }
        Parallel.For(0, pages, i => SHA256.HashData(o.AsSpan(i * Page, Math.Min(Page, codeLimit - i * Page)), cd.AsSpan(hashOffset + i * HashSize)));

        var full = SHA256.HashData(cd);
        var cdhash = full.AsSpan(0, 20).ToArray();
        hashes.Add(Convert.ToHexStringLower(cdhash));

        var blobs = new List<(uint Slot, byte[] Data)> { (0, cd), (2, requirements) };
        if (xml != null) blobs.Add((5, xml));
        if (der != null) blobs.Add((7, der));
        if (id.Certificate == null) {
            blobs.Add((0x10000, Blob(0xfade0b01, []))); // as codesign does
        } else {
            var plist = $"""
                <?xml version="1.0" encoding="UTF-8"?>
                <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
                <plist version="1.0"><dict><key>cdhashes</key><array><data>{Convert.ToBase64String(cdhash)}</data></array></dict></plist>
                """;
            var w1 = new AsnWriter(AsnEncodingRules.DER);
            w1.WriteOctetString(Encoding.UTF8.GetBytes(plist));
            var w2 = new AsnWriter(AsnEncodingRules.DER);
            using (w2.PushSequence()) {
                w2.WriteObjectIdentifier("2.16.840.1.101.3.4.2.1");
                w2.WriteOctetString(full);
            }
            CryptographicAttributeObject Attribute(string oid, AsnWriter w) => new(new Oid(oid), [new AsnEncodedData(oid, w.Encode())]);
            blobs.Add((0x10000, Blob(0xfade0b01, id.Sign(cd, Attribute("1.2.840.113635.100.9.1", w1), Attribute("1.2.840.113635.100.9.2", w2)))));
        }

        int pos = 12 + blobs.Count * 8;
        var super = o.AsSpan(codeLimit);
        if (pos + blobs.Sum(b => b.Data.Length) > superSize) throw new InvalidOperationException("signature is larger than the space reserved");
        BinaryPrimitives.WriteUInt32BigEndian(super, 0xfade0cc0);
        BinaryPrimitives.WriteUInt32BigEndian(super[4..], (uint) (pos + blobs.Sum(b => b.Data.Length)));
        BinaryPrimitives.WriteUInt32BigEndian(super[8..], (uint) blobs.Count);
        foreach (var (i, b) in blobs.Index()) {
            BinaryPrimitives.WriteUInt32BigEndian(super[(12 + i * 8)..], b.Slot);
            BinaryPrimitives.WriteUInt32BigEndian(super[(16 + i * 8)..], (uint) pos);
            b.Data.CopyTo(super[pos..]);
            pos += b.Data.Length;
        }
        return o;
    }

    private static byte[] EntitlementsDer(string xml)
    {
        var w = new AsnWriter(AsnEncodingRules.DER);
        using (w.PushSequence(new Asn1Tag(TagClass.Application, 16))) {
            w.WriteInteger(1);
            Value(XDocument.Parse(xml).Root!.Element("dict")!);
        }
        return w.Encode();

        void Value(XElement e)
        {
            switch (e.Name.LocalName) {
            case "true": w.WriteBoolean(true); break;
            case "false": w.WriteBoolean(false); break;
            case "string": w.WriteCharacterString(UniversalTagNumber.UTF8String, e.Value); break;
            case "integer": w.WriteInteger(long.Parse(e.Value)); break;
            case "array":
                using (w.PushSequence()) foreach (var v in e.Elements()) Value(v);
                break;
            case "dict":
                using (w.PushSequence(new Asn1Tag(TagClass.ContextSpecific, 16))) {
                    foreach (var pair in e.Elements().Chunk(2).OrderBy(p => p[0].Value, StringComparer.Ordinal)) {
                        using (w.PushSequence()) {
                            w.WriteCharacterString(UniversalTagNumber.UTF8String, pair[0].Value);
                            Value(pair[1]);
                        }
                    }
                }
                break;
            default: throw new NotSupportedException($"<{e.Name}> in entitlements");
            }
        }
    }
}

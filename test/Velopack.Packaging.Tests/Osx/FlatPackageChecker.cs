#nullable enable
using System.Buffers.Binary;
using System.Formats.Asn1;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Security.Cryptography.Pkcs;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Xml.Linq;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>
/// Reads a .pkg without the code that writes it, and asserts what the installer relies on: checksums, signatures, that nothing
/// overlaps, and that the bill of materials describes the payload.
/// </summary>
public sealed class FlatPackageChecker
{
    public sealed record CpioEntry(int Mode, uint ModifiedTime, byte[] Data)
    {
        public int Type => Mode & 0xF000;
        public int Permissions => Mode & 0xFFF;
        public string Text => Encoding.UTF8.GetString(Data);
    }

    public sealed record BomEntry(int Mode, uint User, uint Group, uint ModifiedTime, uint Size, uint Checksum, string? LinkTarget);

    private const int Directory = 0x4000;
    private const int Link = 0xA000;

    private static readonly XNamespace Signature = "http://www.w3.org/2000/09/xmldsig#";

    public Dictionary<string, byte[]> Members { get; } = [];
    public Dictionary<string, CpioEntry> Payload { get; }
    public Dictionary<string, CpioEntry> Scripts { get; }
    public XElement PackageInfo => ParseXml("1.pkg/PackageInfo");
    public XElement Distribution => ParseXml("Distribution");

    /// <param name="path">The package.</param>
    /// <param name="signer">The certificate it has to be signed with, or null if it must not be signed.</param>
    public FlatPackageChecker(string path, X509Certificate2? signer = null)
    {
        var package = File.ReadAllBytes(path);
        Assert.Equal("xar!"u8, package.AsSpan(0, 4));
        int headerSize = BinaryPrimitives.ReadUInt16BigEndian(package.AsSpan(4));
        var tocSize = (int) BinaryPrimitives.ReadInt64BigEndian(package.AsSpan(8));
        Assert.Equal(1u, ReadInteger(package, 24)); // SHA-1
        var compressed = package.AsSpan(headerSize, tocSize).ToArray();
        var heap = package.AsSpan(headerSize + tocSize).ToArray();
        var plain = ReadToEnd(new ZLibStream(new MemoryStream(compressed), CompressionMode.Decompress));
        Assert.Equal(BinaryPrimitives.ReadInt64BigEndian(package.AsSpan(16)), plain.Length);
        var toc = XDocument.Load(new MemoryStream(plain)).Root!.Element("toc")!;

        var checksum = SHA1.HashData(compressed);
        var extents = new List<(int Offset, int Size)>();
        byte[] ReadExtent(XElement element)
        {
            var (offset, size) = ((int) element.Element("offset")!, (int) element.Element("size")!);
            extents.Add((offset, size));
            return heap.AsSpan(offset, size).ToArray();
        }

        Assert.Equal(checksum, ReadExtent(toc.Element("checksum")!));
        CheckSignatures(toc, checksum, signer, ReadExtent);
        ReadFiles(toc, "", ReadExtent);

        int end = 0;
        foreach (var (offset, size) in extents.Order()) {
            Assert.Equal(end, offset); // neither a gap nor an overlap
            end = offset + size;
        }

        Assert.Equal(heap.Length, end);

        Payload = ReadCpio(Members["1.pkg/Payload"]);
        Scripts = ReadCpio(Members["1.pkg/Scripts"]);
        var bom = ReadBom(Members["1.pkg/Bom"]);
        Assert.Equal(Payload.Keys.Order(StringComparer.Ordinal), bom.Keys.Order(StringComparer.Ordinal));
        foreach (var (name, entry) in Payload) {
            var expected = new BomEntry(entry.Mode, 0, 0, entry.ModifiedTime, (uint) entry.Data.Length,
                entry.Type == Directory ? 0 : ComputeChecksum(entry.Data), entry.Type == Link ? entry.Text : null);
            Assert.Equal(expected, bom[name]);
        }

        Assert.Equal(Payload.Count, (int) PackageInfo.Element("payload")!.Attribute("numberOfFiles")!);
    }

    private XElement ParseXml(string member) => XDocument.Load(new MemoryStream(Members[member])).Root!;

    private static void CheckSignatures(XElement toc, byte[] checksum, X509Certificate2? signer, Func<XElement, byte[]> readExtent)
    {
        var (rsa, cms) = (toc.Element("signature"), toc.Element("x-signature"));
        if (signer == null) {
            Assert.Null(rsa);
            Assert.Null(cms);
            return;
        }

        foreach (var signature in new[] { rsa!, cms! }) {
            var certificates = signature.Descendants(Signature + "X509Certificate").Select(c => Convert.FromBase64String(c.Value)).ToList();
            Assert.Equal(signer.RawData, certificates[0]);
            for (int i = 1; i < certificates.Count; i++) {
                using var certificate = X509CertificateLoader.LoadCertificate(certificates[i - 1]);
                using var issuer = X509CertificateLoader.LoadCertificate(certificates[i]);
                Assert.Equal(certificate.IssuerName.RawData, issuer.SubjectName.RawData);
            }
        }

        Assert.Equal("RSA", rsa!.Attribute("style")!.Value);
        using var key = signer.GetRSAPublicKey()!;
        Assert.True(key.VerifyHash(checksum, readExtent(rsa), HashAlgorithmName.SHA1, RSASignaturePadding.Pkcs1), "RSA signature");

        Assert.Equal("CMS", cms!.Attribute("style")!.Value);
        var padded = readExtent(cms);
        AsnDecoder.ReadEncodedValue(padded, AsnEncodingRules.BER, out _, out _, out var length);
        Assert.All(padded.AsSpan(length).ToArray(), b => Assert.Equal(0, b));
        var signedCms = new SignedCms(new ContentInfo(checksum), detached: true);
        signedCms.Decode(padded.AsSpan(0, length));
        signedCms.CheckSignature(verifySignatureOnly: true);
        Assert.Equal(signer.RawData, signedCms.SignerInfos[0].Certificate!.RawData);
    }

    private void ReadFiles(XElement parent, string prefix, Func<XElement, byte[]> readExtent)
    {
        foreach (var file in parent.Elements("file")) {
            var name = prefix + file.Element("name")!.Value;
            if (file.Element("data") is { } data) {
                var content = readExtent(data);
                Members.Add(name, content);
                Assert.Equal(Convert.ToHexStringLower(SHA1.HashData(content)), data.Element("archived-checksum")!.Value);
            }

            ReadFiles(file, name + "/", readExtent);
        }
    }

    private static Dictionary<string, CpioEntry> ReadCpio(byte[] compressed)
    {
        var data = ReadToEnd(new GZipStream(new MemoryStream(compressed), CompressionMode.Decompress));
        var entries = new Dictionary<string, CpioEntry>();
        for (int at = 0; ;) {
            var header = Encoding.ASCII.GetString(data, at, 76);
            Assert.StartsWith("070707", header);
            long Octal(int start, int length) => Convert.ToInt64(header.Substring(start, length), 8);
            int nameSize = (int) Octal(59, 6), size = (int) Octal(65, 11);
            var name = Encoding.UTF8.GetString(data, at + 76, nameSize - 1);
            Assert.Equal(0, data[at + 76 + nameSize - 1]);
            at += 76 + nameSize;
            if (name == "TRAILER!!!") {
                Assert.Equal(data.Length, at);
                return entries;
            }

            // a directory has to come before its content
            Assert.True(name == "." || entries[name[..name.LastIndexOf('/')]].Type == Directory);
            entries.Add(name, new CpioEntry((int) Octal(18, 6), (uint) Octal(48, 11), data.AsSpan(at, size).ToArray()));
            at += size;
        }
    }

    public static Dictionary<string, BomEntry> ReadBom(byte[] bom)
    {
        Assert.Equal("BOMStore"u8, bom.AsSpan(0, 8));
        int index = (int) ReadInteger(bom, 16), variables = (int) ReadInteger(bom, 24);
        Assert.Equal((uint) bom.Length, ReadInteger(bom, 16) + ReadInteger(bom, 20));
        byte[] Block(uint number)
        {
            Assert.InRange(number, 1u, ReadInteger(bom, index) - 1);
            var entry = index + 4 + (int) number * 8;
            return bom.AsSpan((int) ReadInteger(bom, entry), (int) ReadInteger(bom, entry + 4)).ToArray();
        }

        var names = new Dictionary<string, uint>();
        for (int i = 0, at = variables + 4; i < ReadInteger(bom, variables); i++, at += 5 + bom[at + 4]) {
            names.Add(Encoding.ASCII.GetString(bom, at + 5, bom[at + 4]), ReadInteger(bom, at));
        }

        Assert.Equal(["BomInfo", "HLIndex", "Paths", "Size64", "VIndex"], names.Keys.Order(StringComparer.Ordinal));

        var tree = Block(names["Paths"]);
        Assert.Equal("tree"u8, tree.AsSpan(0, 4));
        var root = Block(ReadInteger(tree, 8));
        var children = new List<(uint Leaf, uint LastKey)>();
        if (root[1] == 0) {
            for (int i = 0; i < BinaryPrimitives.ReadUInt16BigEndian(root.AsSpan(2)); i++) {
                children.Add((ReadInteger(root, 12 + i * 8), ReadInteger(root, 16 + i * 8)));
            }
        } else {
            children.Add((ReadInteger(tree, 8), 0));
        }

        var paths = new Dictionary<uint, (uint Parent, string Name, BomEntry Entry)>();
        (uint Parent, byte[] Name) previousKey = (0, []);
        for (int c = 0; c < children.Count; c++) {
            var leaf = Block(children[c].Leaf);
            Assert.Equal(1, leaf[1]);
            Assert.Equal(c == children.Count - 1 ? 0 : children[c + 1].Leaf, ReadInteger(leaf, 4));
            Assert.Equal(c == 0 ? 0 : children[c - 1].Leaf, ReadInteger(leaf, 8));
            int count = BinaryPrimitives.ReadUInt16BigEndian(leaf.AsSpan(2));
            for (int i = 0; i < count; i++) {
                var (pointer, keyNumber) = (Block(ReadInteger(leaf, 12 + i * 8)), ReadInteger(leaf, 16 + i * 8));
                var key = Block(keyNumber);
                Assert.Equal(0, key[^1]);
                (uint Parent, byte[] Name) current = (ReadInteger(key, 0), key[4..^1]);
                Assert.True(current.Parent > previousKey.Parent || current.Name.AsSpan().SequenceCompareTo(previousKey.Name) > 0, "sorted");
                previousKey = current;
                var record = ReadRecord(Block(ReadInteger(pointer, 4)));
                paths.Add(ReadInteger(pointer, 0), (current.Parent, Encoding.UTF8.GetString(current.Name), record));
                if (children.Count > 1 && i == count - 1) Assert.Equal(children[c].LastKey, keyNumber);
            }
        }

        Assert.Equal((uint) paths.Count, ReadInteger(tree, 16));
        Assert.Equal((uint) paths.Count + 1, ReadInteger(Block(names["BomInfo"]), 4));

        string FullName(uint id) => paths[id].Parent == 0 ? paths[id].Name : FullName(paths[id].Parent) + "/" + paths[id].Name;
        return paths.ToDictionary(p => FullName(p.Key), p => p.Value.Entry);
    }

    private static BomEntry ReadRecord(byte[] record)
    {
        int mode = BinaryPrimitives.ReadUInt16BigEndian(record.AsSpan(4)), linkSize = (int) ReadInteger(record, 27);
        Assert.Equal((mode & 0xF000) switch { Directory => 2, Link => 3, _ => 1 }, record[0]);
        Assert.Equal(31 + linkSize, record.Length);
        return new BomEntry(mode, ReadInteger(record, 6), ReadInteger(record, 10), ReadInteger(record, 14), ReadInteger(record, 18),
            ReadInteger(record, 23), linkSize == 0 ? null : Encoding.UTF8.GetString(record, 31, linkSize - 1));
    }

    private static uint ReadInteger(byte[] data, int offset) => BinaryPrimitives.ReadUInt32BigEndian(data.AsSpan(offset));

    /// <summary>The CRC of POSIX cksum, bit by bit as in its specification.</summary>
    private static uint ComputeChecksum(byte[] data)
    {
        var length = new List<byte>();
        for (int n = data.Length; n > 0; n >>= 8) {
            length.Add((byte) n);
        }

        uint crc = 0;
        foreach (var b in data.Concat(length)) {
            crc ^= (uint) b << 24;
            for (int i = 0; i < 8; i++) {
                crc = (crc & 0x80000000) != 0 ? (crc << 1) ^ 0x04C11DB7 : crc << 1;
            }
        }

        return ~crc;
    }

    private static byte[] ReadToEnd(Stream stream)
    {
        using var result = new MemoryStream();
        using (stream) {
            stream.CopyTo(result);
        }

        return result.ToArray();
    }
}

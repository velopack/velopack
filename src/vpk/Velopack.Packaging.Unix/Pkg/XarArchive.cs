#nullable enable
using System.Buffers.Binary;
using System.Globalization;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Xml;
using System.Xml.Linq;
using Microsoft.Win32.SafeHandles;
using Velopack.Core;
using Velopack.Packaging.Unix.Signing;

namespace Velopack.Packaging.Unix.Pkg;

/// <param name="Name">The path in the archive, separated by '/' and at most one directory deep.</param>
/// <param name="Open">Opens the content. It is called twice, for the checksum and for the copy.</param>
public sealed record XarMember(string Name, Func<Stream> Open);

/// <summary>
/// The format is a header, a compressed table of contents in XML, and the heap: the checksum of the table, the signatures of that
/// checksum, and the content of the files. The offsets in the table are relative to the heap.
/// </summary>
public static class XarWriter
{
    internal const int HeaderSize = 28;

    private static readonly XNamespace Signature = "http://www.w3.org/2000/09/xmldsig#";

    /// <summary>Writes an archive whose table of contents has a SHA-1 checksum, signed if <paramref name="identity"/> has a certificate.</summary>
    public static void Write(string outputPath, IReadOnlyList<XarMember> members, SigningIdentity identity)
    {
        using var key = identity.Certificate?.GetRSAPrivateKey();
        if (identity.Certificate != null && key == null) {
            throw new UserInfoException($"The certificate '{identity.Certificate.Subject}' has no RSA key, which a .pkg has to be signed with.");
        }

        X509Certificate2[] certificates = identity.Certificate == null ? [] : [identity.Certificate, .. identity.Issuers];
        var rsaSize = key == null ? 0 : key.KeySize / 8;
        // The table has the size of the signature, which is only known after signing the table. Besides the certificates it has
        // a timestamp of about 5 KB, which includes the certificates of the timestamp authority.
        var cmsSize = key == null ? 0 : 16384 + certificates.Sum(c => c.RawData.Length);

        const int checksumSize = SHA1.HashSizeInBytes;
        XElement Extent(string name, string style, long offset, long size, XElement? content = null) =>
            new(name, new XAttribute("style", style), new XElement("offset", offset), new XElement("size", size), content);
        XElement ToXml(X509Certificate2 certificate) => new(Signature + "X509Certificate", Convert.ToBase64String(certificate.RawData));
        XElement KeyInfo() => new(Signature + "KeyInfo", new XElement(Signature + "X509Data", certificates.Select(ToXml)));

        var toc = new XElement("toc",
            new XElement("creation-time", DateTime.UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ", CultureInfo.InvariantCulture)),
            Extent("checksum", "sha1", 0, checksumSize));
        if (key != null) {
            toc.Add(Extent("signature", "RSA", checksumSize, rsaSize, KeyInfo()));
            toc.Add(Extent("x-signature", "CMS", checksumSize + rsaSize, cmsSize, KeyInfo()));
        }

        // the files of a directory are one element of the table, so they have to follow each other
        var directories = members.GroupBy(m => m.Name.Contains('/') ? m.Name[..m.Name.IndexOf('/')] : "").ToList();
        AddFiles(toc, directories, checksumSize + rsaSize + cmsSize);

        var plain = PackageXml.ToBytes(new XElement("xar", toc), indent: false);
        var compressed = Compress(plain);
        var checksum = SHA1.HashData(compressed);
        var signatures = key == null ? [] : Sign(checksum, identity, key, cmsSize);

        var header = new byte[HeaderSize];
        "xar!"u8.CopyTo(header);
        BinaryPrimitives.WriteUInt16BigEndian(header.AsSpan(4), HeaderSize);
        BinaryPrimitives.WriteUInt16BigEndian(header.AsSpan(6), 1); // format version
        BinaryPrimitives.WriteInt64BigEndian(header.AsSpan(8), compressed.Length);
        BinaryPrimitives.WriteInt64BigEndian(header.AsSpan(16), plain.Length);
        BinaryPrimitives.WriteInt32BigEndian(header.AsSpan(24), 1); // SHA-1

        try {
            using var output = File.Create(outputPath);
            output.Write(header);
            output.Write(compressed);
            output.Write(checksum);
            output.Write(signatures);
            foreach (var member in directories.SelectMany(d => d)) {
                using var content = member.Open();
                content.CopyTo(output);
            }
        } catch {
            File.Delete(outputPath);
            throw;
        }
    }

    private static void AddFiles(XElement toc, IEnumerable<IGrouping<string, XarMember>> directories, long offset)
    {
        int id = 0;
        XElement File(string name, string type, string mode) => new("file",
            new XAttribute("id", ++id), new XElement("name", PackageXml.Clean(name)), new XElement("type", type), new XElement("mode", mode));

        foreach (var directory in directories) {
            var parent = toc;
            if (directory.Key != "") {
                parent = File(directory.Key, "directory", "0755");
                toc.Add(parent);
            }

            foreach (var member in directory) {
                using var content = member.Open();
                var length = content.Length;
                var checksum = Convert.ToHexStringLower(SHA1.HashData(content));
                var file = File(member.Name[(member.Name.IndexOf('/') + 1)..], "file", "0644");
                file.Add(new XElement("data",
                    new XElement("length", length), new XElement("offset", offset), new XElement("size", length),
                    new XElement("encoding", new XAttribute("style", "application/octet-stream")),
                    new XElement("extracted-checksum", new XAttribute("style", "sha1"), checksum),
                    new XElement("archived-checksum", new XAttribute("style", "sha1"), checksum)));
                parent.Add(file);
                offset += length;
            }
        }
    }

    private static byte[] Compress(byte[] data)
    {
        using var compressed = new MemoryStream();
        using (var zlib = new ZLibStream(compressed, CompressionLevel.SmallestSize, leaveOpen: true)) {
            zlib.Write(data);
        }

        return compressed.ToArray();
    }

    /// <summary>The signature that old versions of macOS check, followed by the one that new versions check, padded to its size.</summary>
    private static byte[] Sign(byte[] checksum, SigningIdentity identity, RSA key, int cmsSize)
    {
        byte[] rsa;
        try {
            rsa = key.SignHash(checksum, HashAlgorithmName.SHA1, RSASignaturePadding.Pkcs1);
        } catch (CryptographicException ex) {
            throw new UserInfoException(
                "Could not sign the .pkg with SHA-1, which its format requires. Some Linux distributions forbid SHA-1 signatures; on RHEL and " +
                $"Fedora 'update-crypto-policies --set DEFAULT:SHA1' allows them. {ex.Message}", ex);
        }

        var cms = identity.SignCms(checksum);
        if (cms.Length > cmsSize) {
            throw new InvalidOperationException($"The signature has {cms.Length} bytes, but only {cmsSize} were reserved for it.");
        }

        Array.Resize(ref cms, cmsSize);
        return [.. rsa, .. cms];
    }
}

/// <summary>Reads a xar, the container of a flat package.</summary>
public sealed class XarReader : IDisposable
{
    // Limits for hostile packages. A real one has some dozens of files, which are at most a few directories deep.
    private const int MaxTocSize = 16 * 1024 * 1024;
    private const int MaxDepth = 100;

    private readonly SafeFileHandle _file;
    private readonly long _heap;
    private readonly long _length;
    private readonly Dictionary<string, (long Offset, long Length, bool IsCompressed)> _members = [];

    /// <summary>The stored checksum of the table of contents, by which Apple identifies a notarized package.</summary>
    public byte[] Checksum { get; }

    /// <summary>"sha1" or "sha256".</summary>
    public string ChecksumStyle { get; }

    /// <summary>The paths of all files, separated by '/'.</summary>
    public IReadOnlyList<string> Names => [.. _members.Keys];

    /// <exception cref="InvalidDataException">The file is not a xar, or it is damaged.</exception>
    public XarReader(string path)
    {
        _file = File.OpenHandle(path);
        try {
            _length = RandomAccess.GetLength(_file);
            var header = new byte[XarWriter.HeaderSize];
            if (RandomAccess.Read(_file, header, 0) != header.Length || !header.AsSpan().StartsWith("xar!"u8)) {
                throw new InvalidDataException("It is not a flat package.");
            }

            int headerSize = BinaryPrimitives.ReadUInt16BigEndian(header.AsSpan(4));
            var tocSize = BinaryPrimitives.ReadInt64BigEndian(header.AsSpan(8));
            if (tocSize is < 0 or > MaxTocSize || headerSize + tocSize > _length) {
                throw new InvalidDataException("Its table of contents is incomplete or too large.");
            }

            _heap = headerSize + tocSize;
            var compressed = new byte[tocSize];
            new SectionStream(_file, headerSize, tocSize).ReadExactly(compressed);
            var toc = ParseToc(compressed);

            var checksum = toc.Element("checksum") ?? throw new InvalidDataException("Its table of contents has no checksum.");
            ChecksumStyle = checksum.Attribute("style")?.Value ?? "";
            var (offset, length) = ReadExtent(checksum, "size");
            var actual = ChecksumStyle switch {
                "sha1" => SHA1.HashData(compressed),
                "sha256" => SHA256.HashData(compressed),
                _ => throw new InvalidDataException($"Its checksum has the unsupported type '{ChecksumStyle}'."),
            };
            if (length != actual.Length) throw new InvalidDataException("Its checksum has the wrong size.");
            Checksum = new byte[length];
            new SectionStream(_file, _heap + offset, length).ReadExactly(Checksum);
            if (!Checksum.AsSpan().SequenceEqual(actual)) throw new InvalidDataException("The checksum of its table of contents is wrong.");

            AddMembers(toc, "");
        } catch (Exception ex) {
            _file.Dispose();
            if (ex is XmlException or FormatException or OverflowException or DecoderFallbackException) {
                throw new InvalidDataException($"Its table of contents is invalid: {ex.Message}", ex);
            }

            throw;
        }
    }

    /// <summary>Opens the content of a file, without the compression of the xar itself.</summary>
    public Stream OpenMember(string name)
    {
        var (offset, length, isCompressed) = _members[name];
        var stream = new SectionStream(_file, _heap + offset, length);
        // xar calls it gzip, but it is zlib
        return isCompressed ? new ZLibStream(stream, CompressionMode.Decompress) : stream;
    }

    public void Dispose() => _file.Dispose();

    private static XElement ParseToc(byte[] compressed)
    {
        var settings = new XmlReaderSettings { DtdProcessing = DtdProcessing.Prohibit, MaxCharactersInDocument = MaxTocSize, CloseInput = true };
        XmlReader Open() => XmlReader.Create(new ZLibStream(new MemoryStream(compressed), CompressionMode.Decompress), settings);

        // A separate pass, since loading elements nested thousands deep takes minutes.
        using (var scanner = Open()) {
            while (scanner.Read()) {
                if (scanner.Depth > MaxDepth) throw new InvalidDataException("Its directories are nested too deeply.");
            }
        }

        using var reader = Open();
        return XDocument.Load(reader).Root?.Element("toc") ?? throw new InvalidDataException("It has no table of contents.");
    }

    private void AddMembers(XElement parent, string prefix)
    {
        foreach (var file in parent.Elements("file")) {
            var name = file.Element("name") ?? throw new InvalidDataException("It has a file without a name.");
            // how Apple stores a name which is not ASCII
            var isEncoded = name.Attribute("enctype")?.Value == "base64";
            var path = prefix + (isEncoded ? new UTF8Encoding(false, true).GetString(Convert.FromBase64String(name.Value)) : name.Value);
            if (file.Element("data") is { } data) {
                var (offset, length) = ReadExtent(data, "length");
                var isCompressed = data.Element("encoding")?.Attribute("style")?.Value switch {
                    null or "application/octet-stream" => false,
                    "application/x-gzip" => true,
                    var style => throw new InvalidDataException($"'{path}' has the unsupported compression '{style}'."),
                };
                if (!_members.TryAdd(path, (offset, length, isCompressed))) throw new InvalidDataException($"It has '{path}' more than once.");
            }

            AddMembers(file, path + "/");
        }
    }

    private (long Offset, long Length) ReadExtent(XElement element, string lengthName)
    {
        long Read(string name) => Int64.Parse(element.Element(name)?.Value ?? "", NumberStyles.AllowLeadingWhite | NumberStyles.AllowTrailingWhite,
            CultureInfo.InvariantCulture);

        long offset = Read("offset"), length = Read(lengthName), available = _length - _heap;
        if (offset > available || length > available - offset) throw new InvalidDataException("It is incomplete.");
        return (offset, length);
    }

    /// <summary>A part of the file, with a position of its own.</summary>
    private sealed class SectionStream(SafeFileHandle file, long start, long length) : Stream
    {
        private long _position;

        public override bool CanRead => true;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => length;
        public override long Position { get => _position; set => throw new NotSupportedException(); }

        public override int Read(Span<byte> buffer)
        {
            var read = RandomAccess.Read(file, buffer[..(int) Math.Min(buffer.Length, length - _position)], start + _position);
            _position += read;
            return read;
        }

        public override int Read(byte[] buffer, int offset, int count) => Read(buffer.AsSpan(offset, count));
        public override void Flush() { }
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    }
}

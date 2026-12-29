#nullable enable
using System.Buffers.Binary;
using System.Formats.Asn1;
using System.Security.Cryptography;
using System.Security.Cryptography.Pkcs;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml;
using System.Xml.Linq;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>The signature of one architecture.</summary>
public sealed record SliceSignature(
    uint CpuType, byte[] CdHash, string Identifier, string? TeamId, uint Flags, string? Entitlements, SignedCms? Cms);

/// <summary>
/// Checks the code signature of a Mach-O file or a whole bundle on every OS. It shares no code with the signer: every page hash, special
/// slot, CMS attribute and entry of CodeResources is computed again from the files.
/// </summary>
/// <param name="top">The .app, or the directory of a single file. Links must not lead out of it.</param>
/// <param name="certificate">The expected certificate, or null for an ad-hoc signature.</param>
public sealed class CodeSignatureVerifier(string top, X509Certificate2? certificate)
{
    private readonly string _top = Path.GetFullPath(top);

    // The root directory of each sealed bundle, by its main executable
    private readonly Dictionary<string, string> _bundles = [];

    public List<string> Errors { get; } = [];

    /// <summary>The signatures of each Mach-O file, by its path relative to the bundle, with '/'.</summary>
    public Dictionary<string, List<SliceSignature>> Code { get; } = [];

    /// <summary>The files2 dictionary of each bundle, by the path of its root relative to the outer one.</summary>
    public Dictionary<string, Dictionary<string, object>> Seals { get; } = [];

    /// <summary>Fails the test if anything is wrong with the bundle.</summary>
    public static CodeSignatureVerifier VerifyBundle(string app, X509Certificate2? certificate = null)
    {
        var verifier = new CodeSignatureVerifier(app, certificate);
        verifier.CheckBundle();
        Assert.Empty(verifier.Errors);
        return verifier;
    }

    /// <summary>Fails the test if anything is wrong with the signature of a file outside of a bundle.</summary>
    public static List<SliceSignature> VerifyFile(string path, X509Certificate2? certificate = null)
    {
        var verifier = new CodeSignatureVerifier(Path.GetDirectoryName(path)!, certificate);
        verifier.CheckMachO(path);
        Assert.Empty(verifier.Errors);
        return verifier.Code.Values.Single();
    }

    public void CheckBundle()
    {
        var entries = Enumerate(new DirectoryInfo(_top)).ToList();
        foreach (var directory in entries.Where(e => e.Name == "_CodeSignature")) {
            var root = Path.GetDirectoryName(directory.FullName)!;
            var name = (string) ReadPlist(File.ReadAllBytes(InfoPlistOf(root)), isGenerated: false)["CFBundleExecutable"];
            var candidates = new[] { Path.Combine(root, "MacOS", name), Path.Combine(root, name) };
            _bundles[candidates.First(File.Exists)] = root;
        }

        Expect(_bundles.Values.Any(r => Path.GetDirectoryName(r) == _top), _top, "is not sealed");
        foreach (var entry in entries) {
            if (entry.LinkTarget is { } target) {
                Expect(!Path.IsPathRooted(target), entry.FullName, "is an absolute link");
                Expect(Path.Exists(entry.FullName), entry.FullName, "is a dangling link");
                var resolved = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(entry.FullName)!, target));
                Expect(resolved.StartsWith(_top + Path.DirectorySeparatorChar), entry.FullName, "leaves the bundle");
            } else if (entry is FileInfo && !entry.FullName.Contains(".dSYM") && IsMachO(entry.FullName)) {
                CheckMachO(entry.FullName);
            }
        }

        foreach (var (executable, root) in _bundles) {
            CheckSeal(root, executable);
        }
    }

    private void Expect(bool condition, string path, string error)
    {
        if (!condition) Errors.Add($"{RelativePath(path)}: {error}");
    }

    private string RelativePath(string path) => Path.GetRelativePath(_top, path).Replace('\\', '/');

    private static IEnumerable<FileSystemInfo> Enumerate(DirectoryInfo directory)
    {
        foreach (var entry in directory.EnumerateFileSystemInfos()) {
            yield return entry;
            if (entry is DirectoryInfo child && entry.LinkTarget == null) {
                foreach (var e in Enumerate(child)) yield return e;
            }
        }
    }

    private static string InfoPlistOf(string root)
    {
        return new[] { Path.Combine(root, "Info.plist"), Path.Combine(root, "Resources", "Info.plist") }.First(File.Exists);
    }

    private static uint Be(ReadOnlySpan<byte> data, int at) => BinaryPrimitives.ReadUInt32BigEndian(data[at..]);

    private static uint Le(ReadOnlySpan<byte> data, int at) => BinaryPrimitives.ReadUInt32LittleEndian(data[at..]);

    private static long Le64(ReadOnlySpan<byte> data, int at) => BinaryPrimitives.ReadInt64LittleEndian(data[at..]);

    private static bool IsMachO(string path)
    {
        var data = File.ReadAllBytes(path);
        return data.Length > 32 && (Be(data, 0) == 0xcffaedfe && Le(data, 12) is not (1 or 10) || Be(data, 0) == 0xcafebabe && Be(data, 4) < 20);
    }

    private void CheckMachO(string path)
    {
        var data = File.ReadAllBytes(path);
        var signatures = Code[RelativePath(path)] = [];
        try {
            if (Be(data, 0) == 0xcffaedfe) {
                signatures.Add(CheckSlice(path, data));
                return;
            }

            long end = 8 + Be(data, 4) * 20;
            for (int i = 0; i < Be(data, 4); i++) {
                int entry = 8 + i * 20;
                uint offset = Be(data, entry + 8), size = Be(data, entry + 12);
                Expect(offset % (1 << (int) Be(data, entry + 16)) == 0 && offset >= end, path, "has slices which overlap or are not aligned");
                signatures.Add(CheckSlice(path, data.AsSpan((int) offset, (int) size).ToArray()));
                end = offset + size;
            }

            Expect(end == data.Length, path, "has data after the last slice");
        } catch (Exception ex) when (ex is ArgumentException or IndexOutOfRangeException or InvalidOperationException or CryptographicException
                                         or KeyNotFoundException or AsnContentException) {
            Errors.Add($"{RelativePath(path)}: cannot be parsed: {ex.Message}");
        }
    }

    private SliceSignature CheckSlice(string path, byte[] data)
    {
        uint fileType = Le(data, 12);
        int at = 32, signatureCommand = 0, linkedit = 0, text = 0;
        byte[]? embeddedInfoPlist = null;
        for (int i = 0; i < Le(data, 16); i++) {
            if (Le(data, at) == 0x1d) signatureCommand = at;
            if (Le(data, at) == 0x19) {
                if (Name(at + 8) == "__LINKEDIT") linkedit = at;
                if (Name(at + 8) == "__TEXT") text = at;
                for (int s = at + 72; s < at + 72 + Le(data, at + 64) * 80; s += 80) {
                    if (Name(s) == "__info_plist") embeddedInfoPlist = data.AsSpan((int) Le(data, s + 48), (int) Le64(data, s + 40)).ToArray();
                }
            }

            at += (int) Le(data, at + 4);
        }

        string Name(int position) => Encoding.ASCII.GetString(data, position, 16).TrimEnd('\0');
        if (signatureCommand == 0) throw new InvalidOperationException("It is not signed.");
        Expect(at == 32 + Le(data, 20), path, "sizeofcmds is wrong");
        int limit = (int) Le(data, signatureCommand + 8), reserved = (int) Le(data, signatureCommand + 12);
        Expect(limit + reserved == data.Length, path, "the signature does not end the file");
        Expect(Le64(data, linkedit + 40) + Le64(data, linkedit + 48) == data.Length, path, "__LINKEDIT does not end the file");
        Expect(Le64(data, linkedit + 32) >= Le64(data, linkedit + 48), path, "__LINKEDIT is larger than its memory");

        var signature = data.AsSpan(limit).ToArray();
        Expect(Be(signature, 0) == 0xfade0cc0 && Be(signature, 4) <= reserved, path, "the header of the signature is wrong");
        var blobs = new Dictionary<uint, byte[]>();
        int end = 12 + (int) Be(signature, 8) * 8;
        for (int i = 0; i < Be(signature, 8); i++) {
            uint slot = Be(signature, 12 + i * 8), magic = slot switch {
                0 => 0xfade0c02, 2 => 0xfade0c01, 5 => 0xfade7171, 7 => 0xfade7172, 0x10000 => 0xfade0b01, _ => 0,
            };
            int offset = (int) Be(signature, 16 + i * 8);
            Expect(offset == end, path, $"there is a gap or an overlap before blob {slot:x}");
            Expect(Be(signature, offset) == magic, path, $"blob {slot:x} has the wrong magic");
            blobs[slot] = signature.AsSpan(offset, (int) Be(signature, offset + 4)).ToArray();
            end = offset + blobs[slot].Length;
        }

        Expect(end == Be(signature, 4), path, "the length of the signature is wrong");

        var directory = blobs[0];
        uint flags = Be(directory, 12), teamOffset = Be(directory, 48);
        int hashOffset = (int) Be(directory, 16), specialSlots = (int) Be(directory, 24), pages = (int) Be(directory, 28);
        Expect(Be(directory, 8) == 0x20500 && directory[36] == 32 && directory[37] == 2 && directory[39] == 12, path, "unexpected code directory");
        Expect(Be(directory, 32) == limit, path, "the code limit is wrong");
        Expect(pages == (limit + 4095) / 4096 && hashOffset + pages * 32 == directory.Length, path, "the number of pages is wrong");
        Expect(BinaryPrimitives.ReadInt64BigEndian(directory.AsSpan(64)) == Le64(data, text + 40)
               && BinaryPrimitives.ReadInt64BigEndian(directory.AsSpan(72)) == Le64(data, text + 48)
               && BinaryPrimitives.ReadInt64BigEndian(directory.AsSpan(80)) == (fileType == 2 ? 1 : 0), path, "the executable segment is wrong");
        Expect((flags & 0x10000) != 0, path, "the runtime is not hardened");
        for (int i = 0; i < pages; i++) {
            var hash = SHA256.HashData(data.AsSpan(i * 4096, Math.Min(4096, limit - i * 4096)));
            Expect(hash.AsSpan().SequenceEqual(directory.AsSpan(hashOffset + i * 32, 32)), path, $"the hash of page {i} is wrong");
        }

        var special = new Dictionary<int, byte[]> { [2] = blobs[2] };
        if (embeddedInfoPlist != null) special[1] = embeddedInfoPlist;
        if (_bundles.TryGetValue(path, out var root)) {
            special[1] = File.ReadAllBytes(InfoPlistOf(root));
            special[3] = File.ReadAllBytes(Path.Combine(root, "_CodeSignature", "CodeResources"));
        }

        if (blobs.TryGetValue(5, out var xml)) special[5] = xml;
        if (blobs.TryGetValue(7, out var der)) special[7] = der;
        Expect(special.Keys.Max() == specialSlots, path, "the number of special slots is wrong");
        for (int slot = 1; slot <= specialSlots; slot++) {
            var expected = special.TryGetValue(slot, out var content) ? SHA256.HashData(content) : new byte[32];
            Expect(expected.AsSpan().SequenceEqual(directory.AsSpan(hashOffset - slot * 32, 32)), path, $"the hash of special slot {slot} is wrong");
        }

        Expect((xml == null) == (der == null), path, "entitlements are not in both formats");
        if (xml != null && der != null) {
            Expect(fileType == 2, path, "a library has entitlements");
            Expect(Describe(ReadPlist(xml[8..])) == Describe(ReadEntitlements(der[8..])), path, "the two formats of the entitlements differ");
        }

        var directoryHash = SHA256.HashData(directory);
        var cms = CheckCms(path, blobs[0x10000][8..], directory, directoryHash);
        Expect((flags & 2) != 0 == (cms == null), path, "the ad-hoc flag is wrong");
        var teamId = teamOffset == 0 ? null : ReadString(directory, (int) teamOffset);
        return new SliceSignature(Le(data, 4), directoryHash[..20], ReadString(directory, 96), teamId, flags,
            xml == null ? null : Encoding.UTF8.GetString(xml, 8, xml.Length - 8), cms);
    }

    private static string ReadString(byte[] data, int at) => Encoding.UTF8.GetString(data, at, Array.IndexOf(data, (byte) 0, at) - at);

    private SignedCms? CheckCms(string path, byte[] encoded, byte[] directory, byte[] directoryHash)
    {
        Expect(encoded.Length > 0 == (certificate != null), path, "is signed with a certificate or not, unlike expected");
        if (encoded.Length == 0) return null;
        var cms = new SignedCms(new ContentInfo(directory), detached: true);
        cms.Decode(encoded);
        cms.CheckSignature(verifySignatureOnly: true);
        var signer = cms.SignerInfos[0];
        Expect(signer.Certificate?.Thumbprint == certificate?.Thumbprint, path, "is signed by somebody else");

        var values = signer.SignedAttributes.Cast<CryptographicAttributeObject>().ToDictionary(a => a.Oid.Value!, a => a.Values[0].RawData);
        var plist = ReadPlist(AsnDecoder.ReadOctetString(values["1.2.840.113635.100.9.1"], AsnEncodingRules.DER, out _));
        var hashes = (List<object>) plist["cdhashes"];
        Expect(((byte[]) hashes.Single()).AsSpan().SequenceEqual(directoryHash.AsSpan(0, 20)), path, "the cdhashes attribute is wrong");
        var typedHash = new AsnReader(values["1.2.840.113635.100.9.2"], AsnEncodingRules.DER).ReadSequence();
        Expect(typedHash.ReadObjectIdentifier() == "2.16.840.1.101.3.4.2.1", path, "the type in the second hash attribute is wrong");
        Expect(typedHash.ReadOctetString().AsSpan().SequenceEqual(directoryHash), path, "the second hash attribute is wrong");
        return cms;
    }

    private void CheckSeal(string root, string executable)
    {
        var seal = ReadPlist(File.ReadAllBytes(Path.Combine(root, "_CodeSignature", "CodeResources")));
        Dictionary<string, object> files = [], files2 = [];
        Visit(new DirectoryInfo(root), "");
        Compare("files", files);
        Compare("files2", files2);
        Seals[RelativePath(root)] = (Dictionary<string, object>) seal["files2"];

        void Visit(DirectoryInfo directory, string prefix)
        {
            foreach (var entry in directory.EnumerateFileSystemInfos()) {
                var path = prefix + entry.Name;
                // "CodeResources" is the ticket of a notarized app. It is added after signing, and codesign knows about it.
                if (path is "_CodeSignature" or "CodeResources" || entry.FullName == executable) continue;
                var rule = FindRule("rules2", path);
                var nested = rule?.ContainsKey("nested") == true;
                if (entry is DirectoryInfo child && entry.LinkTarget == null) {
                    // codesign takes a directory with a dot in its name for a bundle, where nested code belongs
                    if (nested && entry.Name.Contains('.')) files2[path] = DescribeCode(entry.FullName);
                    else Visit(child, path + "/");
                    continue;
                }

                if (FindRule("rules", path) is { } rule1 && !rule1.ContainsKey("omit") && entry.LinkTarget == null) {
                    var hash = SHA1.HashData(File.ReadAllBytes(entry.FullName));
                    files[path] = rule1.ContainsKey("optional") ? new Dictionary<string, object> { ["hash"] = hash, ["optional"] = true } : hash;
                }

                if (rule == null || rule.ContainsKey("omit")) continue;
                Dictionary<string, object> description;
                if (entry.LinkTarget != null) description = new() { ["symlink"] = entry.LinkTarget.Replace('\\', '/') };
                else if (nested && Code.ContainsKey(RelativePath(entry.FullName))) description = DescribeCode(entry.FullName);
                else description = new() { ["hash2"] = SHA256.HashData(File.ReadAllBytes(entry.FullName)) };
                if (rule.ContainsKey("optional")) description["optional"] = true;
                files2[path] = description;
            }
        }

        Dictionary<string, object>? FindRule(string set, string path)
        {
            return ((Dictionary<string, object>) seal[set]).Where(r => Regex.IsMatch(path, r.Key))
                .Select(r => r.Value as Dictionary<string, object> ?? [])
                .MaxBy(r => r.TryGetValue("weight", out var weight) ? (double) weight : 1);
        }

        void Compare(string set, Dictionary<string, object> expected)
        {
            var actual = (Dictionary<string, object>) seal[set];
            foreach (var path in expected.Keys.Union(actual.Keys)) {
                string have = Describe(actual.GetValueOrDefault(path)), want = Describe(expected.GetValueOrDefault(path));
                Expect(have == want, Path.Combine(root, path), $"{set} has {have} instead of {want}");
            }
        }
    }

    private Dictionary<string, object> DescribeCode(string path)
    {
        if (Directory.Exists(path)) {
            var versions = Path.Combine(path, "Versions");
            var root = Directory.Exists(versions)
                ? Path.Combine(versions, new DirectoryInfo(Path.Combine(versions, "Current")).LinkTarget!)
                : Path.Combine(path, "Contents");
            path = _bundles.FirstOrDefault(b => b.Value == root).Key ?? path;
        }

        if (!Code.TryGetValue(RelativePath(path), out var code)) return new() { ["error"] = "is where code belongs, but is not signed code" };
        return new() {
            ["cdhash"] = code[0].CdHash,
            ["requirement"] = String.Join(" or ", code.Select(c => $"cdhash H\"{Convert.ToHexStringLower(c.CdHash)}\"")),
        };
    }

    /// <param name="data">An XML property list.</param>
    /// <param name="isGenerated">Whether the signer wrote it, which must be the same on every OS. An Info.plist comes from elsewhere.</param>
    public static Dictionary<string, object> ReadPlist(byte[] data, bool isGenerated = true)
    {
        if (isGenerated && data.AsSpan().StartsWith("\uFEFF"u8)) throw new InvalidOperationException("A property list starts with a BOM.");
        if (isGenerated && data.AsSpan().Contains((byte) '\r')) throw new InvalidOperationException("A property list has a carriage return.");
        using var reader = XmlReader.Create(new MemoryStream(data), new XmlReaderSettings { DtdProcessing = DtdProcessing.Ignore });
        return (Dictionary<string, object>) Read(XDocument.Load(reader).Root!.Elements().Single());

        static object Read(XElement e) => e.Name.LocalName switch {
            "true" => true,
            "false" => false,
            "string" => e.Value,
            "integer" => Int64.Parse(e.Value),
            "real" => Double.Parse(e.Value, System.Globalization.CultureInfo.InvariantCulture),
            "data" => Convert.FromBase64String(e.Value),
            "array" => e.Elements().Select(Read).ToList(),
            "dict" => e.Elements().Chunk(2).ToDictionary(p => p[0].Value, p => Read(p[1])),
            _ => throw new InvalidOperationException($"<{e.Name}> in a property list"),
        };
    }

    private static Dictionary<string, object> ReadEntitlements(byte[] data)
    {
        var reader = new AsnReader(data, AsnEncodingRules.DER).ReadSequence(new Asn1Tag(TagClass.Application, 16));
        if (reader.ReadInteger() != 1) throw new InvalidOperationException("The version of the entitlements is wrong.");
        return (Dictionary<string, object>) Read(reader);

        static object Read(AsnReader reader)
        {
            var tag = reader.PeekTag();
            if (tag.TagClass == TagClass.ContextSpecific) {
                var pairs = reader.ReadSequence(new Asn1Tag(TagClass.ContextSpecific, 16));
                var result = new Dictionary<string, object>();
                while (pairs.HasData) {
                    var pair = pairs.ReadSequence();
                    result.Add(pair.ReadCharacterString(UniversalTagNumber.UTF8String), Read(pair));
                }

                if (!result.Keys.SequenceEqual(result.Keys.Order(StringComparer.Ordinal))) {
                    throw new InvalidOperationException("The entitlements are not sorted.");
                }

                return result;
            }

            switch ((UniversalTagNumber) tag.TagValue) {
            case UniversalTagNumber.Boolean: return reader.ReadBoolean();
            case UniversalTagNumber.Integer: return (long) reader.ReadInteger();
            case UniversalTagNumber.UTF8String: return reader.ReadCharacterString(UniversalTagNumber.UTF8String);
            }

            var items = reader.ReadSequence();
            var list = new List<object>();
            while (items.HasData) list.Add(Read(items));
            return list;
        }
    }

    /// <summary>Text to compare two values by.</summary>
    private static string Describe(object? value) => value switch {
        null => "nothing",
        byte[] data => Convert.ToHexStringLower(data),
        List<object> list => $"[{String.Join(", ", list.Select(Describe))}]",
        Dictionary<string, object> dict =>
            $"{{{String.Join(", ", dict.OrderBy(p => p.Key, StringComparer.Ordinal).Select(p => p.Key + "=" + Describe(p.Value)))}}}",
        _ => value.ToString()!,
    };
}

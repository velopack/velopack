#nullable enable
using System.Buffers.Binary;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;

namespace OsxManaged;

/// <summary>pkgbuild + productbuild. The formats are explained in poc/osx-cross/src/{pkg,bom,xar}.rs.</summary>
public static class FlatPackage
{
    private record Node(int Parent, string Name, string Path, int Mode, uint Mtime, byte Kind, uint Size, uint Sum, string? Link);

    public static void Build(string app, string title, string? postinstall, string output, Identity id,
        IEnumerable<KeyValuePair<string, string>>? pages = null)
    {
        var info = Bundle.ReadPlist(Path.Combine(app, "Contents", "Info.plist"));
        var bundle = Path.GetFileName(app.TrimEnd('/'));
        string x(string s) => Bundle.Xml(s);
        string pid = x(info["CFBundleIdentifier"]), version = x(info.GetValueOrDefault("CFBundleShortVersionString", "0"));
        var build = x(info.GetValueOrDefault("CFBundleVersion", version));
        var archs = string.Join(",", MachO.Slices(File.ReadAllBytes(Path.Combine(app, "Contents", "MacOS", info["CFBundleExecutable"])))
            .Select(s => s.Cpu == 0x0100000c ? "arm64" : "x86_64"));
        using var tmp = new TempFile();

        var nodes = new List<Node>();
        using (var gz = new GZipStream(File.Create(tmp.Path), CompressionLevel.Optimal)) {
            var cpio = new Cpio(gz);
            void Add(FileSystemInfo e, int parent, string name, string path)
            {
                var mode = OperatingSystem.IsWindows() ? (e is DirectoryInfo || MachO.Is(e.FullName) ? 0x1ed : 0x1a4) : (int) File.GetUnixFileMode(e.FullName) & 0x1ff;
                var mtime = (uint) new DateTimeOffset(e.LastWriteTimeUtc).ToUnixTimeSeconds();
                if (e.LinkTarget is { } link) {
                    var target = Encoding.UTF8.GetBytes(link.Replace('\\', '/'));
                    cpio.Entry(path, 0xa000 | 0x1ed, mtime, target.Length, new MemoryStream(target));
                    nodes.Add(new(parent, name, path, 0xa000 | 0x1ed, mtime, 3, (uint) target.Length, Cksum(new MemoryStream(target)), link.Replace('\\', '/')));
                } else if (e is DirectoryInfo d) {
                    cpio.Entry(path, 0x4000 | mode, mtime, 0, Stream.Null);
                    nodes.Add(new(parent, name, path, 0x4000 | mode, mtime, 2, 0, 0, null));
                    var self = nodes.Count - 1;
                    foreach (var c in d.EnumerateFileSystemInfos().OrderBy(c => c.Name, StringComparer.Ordinal)) Add(c, self, c.Name, $"{path}/{c.Name}");
                } else {
                    using var f = File.OpenRead(e.FullName);
                    var sum = Cksum(f);
                    f.Position = 0;
                    cpio.Entry(path, 0x8000 | mode, mtime, f.Length, f);
                    nodes.Add(new(parent, name, path, 0x8000 | mode, mtime, 1, (uint) f.Length, sum, null));
                }
            }
            var rootTime = (uint) new DateTimeOffset(Directory.GetLastWriteTimeUtc(app)).ToUnixTimeSeconds();
            cpio.Entry(".", 0x4000 | 0x1ed, rootTime, 0, Stream.Null);
            nodes.Add(new(0, ".", ".", 0x4000 | 0x1ed, rootTime, 2, 0, 0, null));
            Add(new DirectoryInfo(app), 0, bundle, "./" + bundle);
            cpio.Entry("TRAILER!!!", 0, 0, 0, Stream.Null);
        }

        var kb = (nodes.Where(n => n.Kind == 1).Sum(n => (long) n.Size) + 1023) / 1024;
        var members = new List<(string, Func<Stream>)>();
        void Text(string name, string s) => members.Add((name, () => new MemoryStream(Encoding.UTF8.GetBytes(s))));
        var resources = (pages ?? []).Where(p => !String.IsNullOrEmpty(p.Value)).Select(p => (Tag: p.Key, Name: p.Key + Path.GetExtension(p.Value), File: p.Value)).ToList();
        Text("Distribution",
            $"""
            <?xml version="1.0" encoding="utf-8"?>
            <installer-gui-script minSpecVersion="2">
                <title>{x(title)}</title>
                <domains enable_anywhere="false" enable_currentUserHome="true" enable_localSystem="true"/>
                {string.Concat(resources.Select(r => $"<{r.Tag} file=\"{x(r.Name)}\"/>"))}
                <pkg-ref id="{pid}"><bundle-version><bundle CFBundleShortVersionString="{version}" CFBundleVersion="{build}" id="{pid}" path="{x(bundle)}"/></bundle-version></pkg-ref>
                <options customize="never" require-scripts="false" hostArchitectures="{archs}"/>
                <choices-outline><line choice="default"><line choice="{pid}"/></line></choices-outline>
                <choice id="default"/>
                <choice id="{pid}" visible="false"><pkg-ref id="{pid}"/></choice>
                <pkg-ref id="{pid}" version="{version}" onConclusion="none" installKBytes="{kb}">#1.pkg</pkg-ref>
            </installer-gui-script>
            """);
        foreach (var r in resources) members.Add(("Resources/" + r.Name, () => File.OpenRead(r.File)));
        members.Add(("1.pkg/Bom", () => new MemoryStream(Bom(nodes))));
        members.Add(("1.pkg/Payload", () => File.OpenRead(tmp.Path)));
        if (postinstall != null) {
            var ms = new MemoryStream();
            using (var gz = new GZipStream(ms, CompressionLevel.Optimal, true)) {
                var cpio = new Cpio(gz);
                using var script = File.OpenRead(postinstall);
                cpio.Entry(".", 0x4000 | 0x1ed, 0, 0, Stream.Null);
                cpio.Entry("./postinstall", 0x8000 | 0x1ed, 0, script.Length, script);
                cpio.Entry("TRAILER!!!", 0, 0, 0, Stream.Null);
            }
            members.Add(("1.pkg/Scripts", () => new MemoryStream(ms.ToArray())));
        }
        string Ids(string tag) => $"<{tag}><bundle id=\"{pid}\"/></{tag}>";
        Text("1.pkg/PackageInfo",
            $"""
            <?xml version="1.0" encoding="utf-8"?>
            <pkg-info overwrite-permissions="true" relocatable="false" identifier="{pid}" postinstall-action="none" version="{version}" format-version="2" install-location="/Applications" auth="root">
                <payload numberOfFiles="{nodes.Count}" installKBytes="{kb}"/>
                <bundle path="./{x(bundle)}" id="{pid}" CFBundleShortVersionString="{version}" CFBundleVersion="{build}"/>
                {Ids("bundle-version")}{Ids("upgrade-bundle")}<update-bundle/><atomic-update-bundle/>{Ids("strict-identifier")}<relocate/>
                {(postinstall == null ? "" : "<scripts><postinstall file=\"./postinstall\"/></scripts>")}
            </pkg-info>
            """);
        Xar(output, members, id);
    }

    private sealed class TempFile : IDisposable
    {
        public string Path { get; } = System.IO.Path.GetTempFileName();
        public void Dispose() => File.Delete(Path);
    }

    private class Cpio(Stream output)
    {
        private int _inode;

        public void Entry(string name, int mode, uint mtime, long size, Stream data)
        {
            if (size >= 1L << 33) throw new NotSupportedException($"{name} is larger than the 8 GiB a cpio payload can store");
            var bytes = Encoding.UTF8.GetBytes(name + "\0");
            string O(long v, int digits) => Convert.ToString(v, 8).PadLeft(digits, '0');
            var header = "070707" + O(0, 6) + O(++_inode & 0x3ffff, 6) + O(mode, 6) + O(0, 6) + O(0, 6) + O(1, 6) + O(0, 6) + O(mtime, 11) + O(bytes.Length, 6) + O(size, 11);
            output.Write(Encoding.ASCII.GetBytes(header));
            output.Write(bytes);
            data.CopyTo(output);
        }
    }

    private static uint Cksum(Stream s)
    {
        uint crc = 0;
        void Step(byte b) => crc = (crc << 8) ^ CrcTable[(crc >> 24) ^ b];
        var buffer = new byte[1 << 16];
        long length = 0;
        for (int n; (n = s.Read(buffer)) > 0; length += n)
            for (int i = 0; i < n; i++) Step(buffer[i]);
        for (; length > 0; length >>= 8) Step((byte) length);
        return ~crc;
    }

    private static readonly uint[] CrcTable = Enumerable.Range(0, 256).Select(i => {
        var c = (uint) i << 24;
        for (int k = 0; k < 8; k++) c = (c & 0x80000000) != 0 ? (c << 1) ^ 0x04c11db7 : c << 1;
        return c;
    }).ToArray();

    private static byte[] Bom(List<Node> nodes)
    {
        var blocks = new List<byte[]>();
        int Add(byte[] b) { blocks.Add(b); return blocks.Count; }
        static byte[] Pack(params object[] values)
        {
            var ms = new MemoryStream();
            Span<byte> b = stackalloc byte[4];
            foreach (var v in values) {
                switch (v) {
                case byte y: ms.WriteByte(y); break;
                case ushort u: BinaryPrimitives.WriteUInt16BigEndian(b, u); ms.Write(b[..2]); break;
                case int i: BinaryPrimitives.WriteInt32BigEndian(b, i); ms.Write(b); break;
                case uint i: BinaryPrimitives.WriteUInt32BigEndian(b, i); ms.Write(b); break;
                case string s: ms.Write(Encoding.UTF8.GetBytes(s)); break;
                }
            }
            return ms.ToArray();
        }
        static byte[] Paths(bool leaf, int next, int previous, IEnumerable<(int, int)> items, int size)
        {
            var list = items.ToList();
            var b = new byte[size];
            Pack([(ushort) (leaf ? 1 : 0), (ushort) list.Count, next, previous, .. list.SelectMany(p => new object[] { p.Item1, p.Item2 })]).CopyTo(b, 0);
            return b;
        }
        int Tree(int child, int size, int count) => Add(Pack("tree", 1, child, size, count, (byte) 0));

        var bomInfo = Add(Pack(1, nodes.Count + 1, 0));
        var pairs = new List<(int, int)>();
        foreach (var (i, n) in nodes.Index().OrderBy(t => t.Index == 0 ? 0 : t.Item.Parent + 1).ThenBy(t => t.Item.Name, StringComparer.Ordinal)) {
            var record = Add(Pack([n.Kind, (byte) 1, (ushort) 3, (ushort) n.Mode, 0, 0, n.Mtime, n.Size, (byte) 1, n.Sum,
                n.Link == null ? 0 : Encoding.UTF8.GetByteCount(n.Link) + 1, .. n.Link == null ? Array.Empty<object>() : [n.Link + "\0"]]));
            pairs.Add((Add(Pack(i + 1, record)), Add(Pack(i == 0 ? 0 : n.Parent + 1, n.Name + "\0"))));
        }
        var leaves = pairs.Chunk(256).ToList();
        int first = blocks.Count + 1, last = blocks.Count + leaves.Count;
        foreach (var (i, leaf) in leaves.Index()) Add(Paths(true, first + i == last ? 0 : first + i + 1, i == 0 ? 0 : first + i - 1, leaf, 4096));
        var root = leaves.Count == 1 ? first : Add(Paths(false, 0, 0, leaves.Index().Select(l => (first + l.Index, l.Item[^1].Item2)), 4096));
        var paths = Tree(root, 4096, nodes.Count);
        var hl = Tree(Add(Paths(true, 0, 0, [], 4096)), 4096, 0);
        var v = Add(Pack(1, Tree(Add(Paths(true, 0, 0, [], 128)), 128, 0), 0, (byte) 0));
        var size64 = Tree(Add(Paths(true, 0, 0, [], 4096)), 4096, 0);

        (string, int)[] vars = [("BomInfo", bomInfo), ("Paths", paths), ("HLIndex", hl), ("VIndex", v), ("Size64", size64)];
        var varData = Pack([vars.Length, .. vars.SelectMany(p => new object[] { p.Item2, (byte) p.Item1.Length, p.Item1 })]);
        var at = 512;
        var index = new List<object> { blocks.Count + 1, 0, 0 };
        foreach (var b in blocks) { index.Add(at); index.Add(b.Length); at += b.Length; }
        var indexData = Pack([.. index, 2, 0, 0, 0, 0]);
        var o = new MemoryStream();
        o.Write(Pack("BOMStore", 1, blocks.Count, at + varData.Length, indexData.Length, at, varData.Length));
        o.SetLength(512);
        o.Position = 512;
        blocks.ForEach(b => o.Write(b));
        o.Write(varData);
        o.Write(indexData);
        return o.ToArray();
    }

    private static void Xar(string output, List<(string Name, Func<Stream> Open)> members, Identity id)
    {
        const int cmsSpace = 18000;
        var rsa = id.Certificate?.GetRSAPrivateKey();
        if (id.Certificate != null && rsa == null) throw new NotSupportedException("a package can only be signed with an RSA key");
        var rsaSize = (rsa?.KeySize ?? 0) / 8;
        long offset = 20 + (rsa == null ? 0 : rsaSize + cmsSpace);
        var toc = new StringBuilder("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xar><toc>");
        toc.Append($"<creation-time>{DateTime.UtcNow:yyyy-MM-ddTHH:mm:ssZ}</creation-time><checksum style=\"sha1\"><offset>0</offset><size>20</size></checksum>");
        if (rsa != null) {
            var chain = string.Concat(id.Chain.Prepend(id.Certificate!).Select(c => $"<X509Certificate>{Convert.ToBase64String(c.RawData)}</X509Certificate>"));
            var key = $"<KeyInfo xmlns=\"http://www.w3.org/2000/09/xmldsig#\"><X509Data>{chain}</X509Data></KeyInfo>";
            toc.Append($"<signature style=\"RSA\"><offset>20</offset><size>{rsaSize}</size>{key}</signature>");
            toc.Append($"<x-signature style=\"CMS\"><offset>{20 + rsaSize}</offset><size>{cmsSpace}</size>{key}</x-signature>");
        }
        var number = 0;
        foreach (var group in members.GroupBy(m => m.Name.Contains('/') ? m.Name.Split('/')[0] : "")) {
            if (group.Key != "") toc.Append($"<file id=\"{++number}\"><name>{group.Key}</name><type>directory</type><mode>0755</mode>");
            foreach (var m in group) {
                using var s = m.Open();
                var sum = Convert.ToHexStringLower(SHA1.HashData(s));
                toc.Append($"<file id=\"{++number}\"><name>{m.Name.Split('/')[^1]}</name><type>file</type><mode>0644</mode><data><length>{s.Length}</length>" +
                           $"<offset>{offset}</offset><size>{s.Length}</size><encoding style=\"application/octet-stream\"/>" +
                           $"<extracted-checksum style=\"sha1\">{sum}</extracted-checksum><archived-checksum style=\"sha1\">{sum}</archived-checksum></data></file>");
                offset += s.Length;
            }
            if (group.Key != "") toc.Append("</file>");
        }
        var raw = Encoding.UTF8.GetBytes(toc.Append("</toc></xar>").ToString());
        var z = new MemoryStream();
        using (var deflate = new ZLibStream(z, CompressionLevel.Optimal, true)) deflate.Write(raw);
        var compressed = z.ToArray();
        var checksum = SHA1.HashData(compressed);

        using var f = File.Create(output);
        var h = new byte[28];
        "xar!"u8.CopyTo(h);
        BinaryPrimitives.WriteUInt16BigEndian(h.AsSpan(4), 28);
        BinaryPrimitives.WriteUInt16BigEndian(h.AsSpan(6), 1);
        BinaryPrimitives.WriteInt64BigEndian(h.AsSpan(8), compressed.Length);
        BinaryPrimitives.WriteInt64BigEndian(h.AsSpan(16), raw.Length);
        BinaryPrimitives.WriteInt32BigEndian(h.AsSpan(24), 1);
        f.Write(h);
        f.Write(compressed);
        f.Write(checksum);
        if (rsa != null) {
            f.Write(rsa.SignHash(checksum, HashAlgorithmName.SHA1, RSASignaturePadding.Pkcs1));
            var cms = id.Sign(checksum);
            if (cms.Length > cmsSpace) throw new InvalidOperationException("signature is larger than the space reserved");
            f.Write(cms);
            f.Write(new byte[cmsSpace - cms.Length]);
        }
        foreach (var m in members) {
            using var s = m.Open();
            s.CopyTo(f);
        }
    }
}

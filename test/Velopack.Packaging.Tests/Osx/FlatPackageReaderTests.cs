#nullable enable
using System.Buffers.Binary;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using Velopack.Core;
using Velopack.Packaging.Unix.Pkg;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class FlatPackageReaderTests
{
    private const string Dir = "040755", FileMode = "100644", Link = "120755";

    /// <summary>Lists what is in a directory: paths with contents, link targets, and whether a file is executable.</summary>
    public static List<string> Describe(string root)
    {
        var lines = new List<string>();
        void Add(DirectoryInfo directory) // RecurseSubdirectories would follow links
        {
            foreach (var entry in directory.EnumerateFileSystemInfos().OrderBy(e => e.Name, StringComparer.Ordinal)) {
                var path = Path.GetRelativePath(root, entry.FullName);
                if (entry.LinkTarget != null) {
                    lines.Add($"{path} -> {entry.LinkTarget}");
                } else if (entry is DirectoryInfo child) {
                    lines.Add(path + "/");
                    Add(child);
                } else {
                    var isExecutable = !OperatingSystem.IsWindows() && entry.UnixFileMode.HasFlag(UnixFileMode.UserExecute);
                    lines.Add($"{path}{(isExecutable ? "*" : "")} = {File.ReadAllText(entry.FullName)}");
                }
            }
        }

        Add(new DirectoryInfo(root));
        return lines;
    }

    private static byte[] Entry(string name, string mode, string content = "", long? size = null)
    {
        var data = Encoding.UTF8.GetBytes(content);
        var octalSize = Convert.ToString(size ?? data.Length, 8).PadLeft(11, '0');
        var octalName = Convert.ToString(Encoding.UTF8.GetByteCount(name) + 1, 8).PadLeft(6, '0');
        return [.. Encoding.UTF8.GetBytes($"070707000000000000{mode}{new string('0', 35)}{octalName}{octalSize}{name}\0"), .. data];
    }

    private static byte[] Payload(params byte[][] entries)
    {
        using var compressed = new MemoryStream();
        using (var gzip = new GZipStream(compressed, CompressionLevel.Fastest)) {
            foreach (var entry in entries.Append(Entry("TRAILER!!!", "000000"))) {
                gzip.Write(entry);
            }
        }

        return compressed.ToArray();
    }

    /// <summary>Extracts a package next to a directory called 'victim', which must stay as it is. A failure must leave no output.</summary>
    private static string Extract(string dir, params (string Name, byte[] Content)[] members)
    {
        var package = Path.Combine(dir, "test.pkg");
        XarWriter.Write(package, members.Select(m => new XarMember(m.Name, () => new MemoryStream(m.Content))).ToList(), SigningIdentity.AdHoc);
        return Extract(dir, package);
    }

    private static string Extract(string dir, string package)
    {
        var victim = Directory.CreateDirectory(Path.Combine(dir, "victim")).FullName;
        var output = Path.Combine(dir, "output");
        try {
            return FlatPackageReader.ExtractApp(package, output, NullLogger.Instance);
        } catch {
            Assert.False(Directory.Exists(output));
            throw;
        } finally {
            Assert.Empty(Directory.EnumerateFileSystemEntries(victim));
        }
    }

    private static string AssertRefused(params (string Name, byte[] Content)[] members)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        return Assert.Throws<UserInfoException>(() => Extract(dir, members)).Message;
    }

    [Fact]
    public void AnAppSurvivesARoundTrip()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var app = FlatPackageWriterTests.CreateApp(Path.Combine(dir, "input"), "Ünï & x.app");
        var package = Path.Combine(dir, "test.pkg");
        var options = new FlatPackageOptions { AppPath = app, Title = "Test", PostInstallScript = "exit 0" };
        new FlatPackageWriter(SigningIdentity.AdHoc, NullLogger.Instance).Write(options, package, _ => { });

        var extracted = Extract(dir, package);
        Assert.Equal("Ünï & x.app", Path.GetFileName(extracted));
        Assert.Equal(Describe(app), Describe(extracted));
        // Windows would show a link to a file if it was created before its target
        Assert.True(new DirectoryInfo(Path.Combine(extracted, "Contents", "link to a link")).Attributes.HasFlag(FileAttributes.Directory));
    }

    [Fact]
    public void HelperAppsAreNotTheApp()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var payload = Payload(Entry("./Applications/My.app/Contents/Helpers/Helper.app/x", FileMode, "x"));
        Assert.EndsWith("My.app", Extract(dir, ("Payload", payload)));
    }

    [Fact]
    public void ExactlyOneAppIsRequired()
    {
        var (first, second) = (Payload(Entry("A.app", Dir)), Payload(Entry("B.app", Dir)));
        Assert.Contains("more than one", AssertRefused(("1.pkg/Payload", first), ("2.pkg/Payload", second)));
        Assert.Contains("does not contain", AssertRefused(("1.pkg/Payload", Payload(Entry("a", FileMode)))));
        Assert.Contains("does not contain", AssertRefused(("1.pkg/Bom", [])));
    }

    [Fact]
    public void UnsupportedCompressionIsExplained()
    {
        Assert.Contains("only read on macOS", AssertRefused(("1.pkg/Payload", "pbzx\0\0\0\0"u8.ToArray())));
        Assert.Contains("not compressed with gzip", AssertRefused(("1.pkg/Payload", "BZh91AY"u8.ToArray())));
        Assert.Contains("not compressed with gzip", AssertRefused(("1.pkg/Payload", [])));
    }

    [Theory]
    [InlineData("../../victim/f")]
    [InlineData("a/../../../victim/f")]
    [InlineData("..")]
    [InlineData("/tmp/f")]
    [InlineData("/")]
    [InlineData("")]
    [InlineData(".")]
    [InlineData("a\0b")]
    public void UnsafePathsAreRefused(string name)
    {
        AssertRefused(("1.pkg/Payload", Payload(Entry("A.app", Dir), Entry(name, FileMode, "x"))));
        AssertRefused(("1.pkg/Payload", Payload(Entry("A.app", Dir), Entry(name, Link, "x"))));
    }

    [Theory]
    [InlineData("..\\..\\victim\\f")]
    [InlineData("C:f")]
    [InlineData("a:b")]
    [InlineData("a.")]
    [InlineData(".. /.. /victim/f")]
    [InlineData("CON")]
    [InlineData("a/nul.txt")]
    public void NamesWithAMeaningOnWindowsAreRefusedThere(string name)
    {
        Assert.SkipUnless(OperatingSystem.IsWindows(), "These are ordinary names elsewhere");
        AssertRefused(("1.pkg/Payload", Payload(Entry("A.app", Dir), Entry(name, FileMode, "x"))));
    }

    [Theory]
    [InlineData("CON", true)]
    [InlineData("nul.txt", true)]
    [InlineData("Aux .h", true)]
    [InlineData("lpt1", true)]
    [InlineData("COM\u00B9", true)]
    [InlineData("a.", true)]
    [InlineData("a ", true)]
    [InlineData("a:b", true)]
    [InlineData("a\\b", true)]
    [InlineData("CONTENTS", false)]
    [InlineData("com", false)]
    [InlineData("com.example.app", false)]
    [InlineData("COM10", false)]
    [InlineData(".hidden", false)]
    [InlineData("a b.txt", false)]
    public void SpecialNamesOnWindowsAreKnownOnEveryOs(string name, bool expected)
    {
        Assert.Equal(expected, CpioReader.IsSpecialOnWindows(name));
    }

    [Fact]
    public void NothingIsWrittenThroughALink()
    {
        var link = Entry("A.app/link", Link, "../../../victim");
        // a file or directory behind the link: the link is created last, and there is something in its place then
        AssertRefused(("1.pkg/Payload", Payload(link, Entry("A.app/link/f", FileMode, "x"))));
        AssertRefused(("1.pkg/Payload", Payload(link, Entry("A.app/link/f", Dir))));
        // a link behind the link
        AssertRefused(("1.pkg/Payload", Payload(link, Entry("A.app/link/f", Link, "x"))));
        // where the filesystem ignores case this is the same path
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        try {
            Extract(dir, ("1.pkg/Payload", Payload(link, Entry("A.app/LINK/f", FileMode, "x"))));
        } catch (UserInfoException) { }
    }

    [Fact]
    public void AbsoluteLinksAreCreatedButNotFollowed()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var target = OperatingSystem.IsWindows() ? "C:\\Windows" : "/usr/bin";
        var app = Extract(dir, ("1.pkg/Payload", Payload(Entry("A.app/link", Link, target))));
        Assert.Equal([$"link -> {target}"], Describe(app));
    }

    [Fact]
    public void DamagedPayloadsAreRefused()
    {
        var app = Entry("A.app", Dir);
        var good = Payload(app, Entry("f", FileMode, "content"));
        var badChecksum = good.ToArray();
        badChecksum[^6] ^= 0xFF;
        var hostile = new Dictionary<string, byte[]> {
            ["size"] = Payload(app, Entry("f", FileMode, "x", size: 0x1_FFFF_FFFF)),
            ["link size"] = Payload(app, Entry("f", Link, "x", size: 0x1_0000_0000)),
            ["long link"] = Payload(app, Entry("f", Link, new string('x', 4097))),
            ["device"] = Payload(app, Entry("f", "020644")),
            ["fifo"] = Payload(app, Entry("f", "010644")),
            ["number"] = Payload(app, Entry("f", "10064x")),
            ["twice"] = Payload(app, Entry("f", FileMode, "a"), Entry("f", FileMode, "b")),
            ["link twice"] = Payload(app, Entry("f", Link, "a"), Entry("f", Link, "b")),
            ["file as directory"] = Payload(app, Entry("f", FileMode, "a"), Entry("f/g", FileMode, "b")),
            ["other format"] = Payload(app, "070701"u8.ToArray()),
            ["checksum"] = badChecksum,
            ["truncated"] = good[..^12],
            ["only magic"] = [0x1F, 0x8B, 8, 0],
        };
        foreach (var (why, payload) in hostile) {
            try {
                AssertRefused(("1.pkg/Payload", payload));
            } catch (Exception ex) {
                Assert.Fail($"{why}: {ex}");
            }
        }
    }

    [Fact]
    public void SpecialModeBitsAreDropped()
    {
        Assert.SkipWhen(OperatingSystem.IsWindows(), "Windows has no modes");
        int GetMode(string path) => OperatingSystem.IsWindows() ? 0 : (int) File.GetUnixFileMode(path);
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var app = Extract(dir, ("1.pkg/Payload", Payload(Entry("A.app/setuid", "106755"), Entry("A.app/none", "100000"))));
        Assert.Equal(0x1ED, GetMode(Path.Combine(app, "setuid")));
        Assert.Equal(0x180, GetMode(Path.Combine(app, "none")));
    }

    [Fact]
    public void ReadsWhatOtherToolsWrite()
    {
        // a SHA-256 checksum, a name in base64, a compressed file and spaces, as Apple's xar writes them
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        byte[] content = Zlib("hello"u8.ToArray());
        var toc = $"""
            <?xml version="1.0" encoding="UTF-8"?>
            <xar><toc>
              <checksum style="sha256"><offset>0</offset><size>32</size></checksum>
              <file id="1"><name>dir</name><type>directory</type>
                <file id="2"><name enctype="base64">w5xuw68=</name>
                  <data><length> {content.Length} </length><offset>32</offset><size>5</size><encoding style="application/x-gzip"/></data>
                </file>
              </file>
            </toc></xar>
            """;
        using var reader = new XarReader(WriteXar(dir, toc, content, SHA256.HashData));
        Assert.Equal(["dir/Ünï"], reader.Names);
        Assert.Equal(("sha256", 32), (reader.ChecksumStyle, reader.Checksum.Length));
        using var text = new StreamReader(reader.OpenMember("dir/Ünï"));
        Assert.Equal("hello", text.ReadToEnd());
    }

    [Fact]
    public void HostileTablesOfContentsAreRefused()
    {
        const string checksum = "<checksum style=\"sha1\"><offset>0</offset><size>20</size></checksum>";
        static string FileXml(string offset, string length) =>
            $"<file><name>a</name><data><offset>{offset}</offset><length>{length}</length></data></file>";

        // the heap has 24 bytes
        Assert.Null(TryRead($"<xar><toc>{checksum}{FileXml("20", "4")}</toc></xar>"));
        (string, string)[] extents = [("20", "5"), ("25", "0"), ("-1", "1"), ("9223372036854775807", "1"), ("1", "9223372036854775807"),
            ("99999999999999999999", "1"), ("x", "1"), ("", "1")];
        foreach (var (offset, length) in extents) {
            Assert.NotNull(TryRead($"<xar><toc>{checksum}{FileXml(offset, length)}</toc></xar>"));
        }

        Assert.Contains("nested", TryRead($"<xar><toc>{checksum}{Repeat("<file><name>a</name>", 50_000)}{Repeat("</file>", 50_000)}</toc></xar>")!);
        Assert.Contains("more than once", TryRead($"<xar><toc>{checksum}{FileXml("0", "1")}{FileXml("1", "1")}</toc></xar>")!);
        Assert.NotNull(TryRead($"<!DOCTYPE x [<!ENTITY a \"b\">]><xar><toc>{checksum}</toc></xar>"));
        Assert.NotNull(TryRead($"<xar><toc>{checksum}{Repeat(" ", 17 * 1024 * 1024)}</toc></xar>")); // compresses to 17 KB
        Assert.NotNull(TryRead("<xar><toc></toc></xar>"));
        Assert.NotNull(TryRead("<xar>"));
        Assert.NotNull(TryRead("<xar/>"));
        Assert.Contains("checksum", TryRead($"<xar><toc>{checksum}</toc></xar>", _ => new byte[20])!);
        Assert.NotNull(TryRead($"<xar><toc>{checksum}</toc></xar>", tocSize: Int64.MaxValue));
        Assert.NotNull(TryRead($"<xar><toc>{checksum}</toc></xar>", tocSize: -1));
        Assert.NotNull(TryRead($"<xar><toc>{checksum}</toc></xar>", tocSize: 10_000));
    }

    [Theory]
    [InlineData("")]
    [InlineData("xar!")]
    [InlineData("PK\u0003\u0004 this is another kind of file")]
    public void OtherFilesAreRefused(string content)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var path = Path.Combine(dir, "test.pkg");
        File.WriteAllText(path, content);
        Assert.Contains("not a flat package", Assert.Throws<UserInfoException>(() => Extract(dir, path)).Message);
    }

    private static string Repeat(string text, int count) => new StringBuilder().Insert(0, text, count).ToString();

    /// <summary>Returns the message of the error, or null if there was none.</summary>
    private static string? TryRead(string toc, Func<byte[], byte[]>? hash = null, long? tocSize = null)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var path = WriteXar(dir, toc, new byte[4], hash ?? SHA1.HashData, tocSize);
        try {
            using var reader = new XarReader(path);
            return null;
        } catch (InvalidDataException ex) {
            File.Delete(path); // fails on Windows if the reader has not closed it
            return ex.Message;
        }
    }

    private static string WriteXar(string dir, string toc, byte[] content, Func<byte[], byte[]> hash, long? tocSize = null)
    {
        var compressed = Zlib(Encoding.UTF8.GetBytes(toc));
        var header = new byte[28];
        "xar!\0\u001c\0\u0001"u8.CopyTo(header);
        BinaryPrimitives.WriteInt64BigEndian(header.AsSpan(8), tocSize ?? compressed.Length);
        var path = Path.Combine(dir, "test.xar");
        File.WriteAllBytes(path, [.. header, .. compressed, .. hash(compressed), .. content]);
        return path;
    }

    private static byte[] Zlib(byte[] data)
    {
        using var compressed = new MemoryStream();
        using (var zlib = new ZLibStream(compressed, CompressionLevel.Optimal)) {
            zlib.Write(data);
        }

        return compressed.ToArray();
    }
}

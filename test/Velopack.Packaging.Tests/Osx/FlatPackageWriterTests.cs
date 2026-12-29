#nullable enable
using System.Security;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using Microsoft.Extensions.Logging.Abstractions;
using Velopack.Core;
using Velopack.Packaging.Tests.Signing;
using Velopack.Packaging.Unix.Pkg;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class FlatPackageWriterTests
{
    private const string PostInstall = "#!/bin/sh\nexit 0\n";

    /// <summary>Creates an app with a file of each kind that a package treats differently.</summary>
    public static string CreateApp(string parent, string name = "Test.app", string? identifier = "com.example.test", string versions =
        "<key>CFBundleVersion</key><string>1.2.3</string><key>CFBundleShortVersionString</key><string>1.2.3.0</string>")
    {
        var app = Path.Combine(parent, name);
        var macos = Directory.CreateDirectory(Path.Combine(app, "Contents", "MacOS")).FullName;
        Directory.CreateDirectory(Path.Combine(app, "Contents", "Resources", "empty directory"));
        var id = identifier == null ? "" : $"<key>CFBundleIdentifier</key><string>{SecurityElement.Escape(identifier)}</string>";
        File.WriteAllText(Path.Combine(app, "Contents", "Info.plist"), $"<plist><dict>{id}{versions}</dict></plist>");
        File.WriteAllText(Path.Combine(macos, "Test"), "#!/bin/sh\necho hello\n");
        File.WriteAllText(Path.Combine(app, "Contents", "Resources", "empty"), "");
        File.WriteAllText(Path.Combine(app, "Contents", "Resources", "Ünï & 日本 😀"), "content");
        var contents = Path.Combine(app, "Contents");
        SymbolicLink.CreateWithTarget(Path.Combine(contents, "file link"), Path.Combine("MacOS", "Test"), isDirectory: false);
        SymbolicLink.CreateWithTarget(Path.Combine(contents, "directory link"), Path.Combine("Resources", "empty directory"), isDirectory: true);
        SymbolicLink.CreateWithTarget(Path.Combine(contents, "link to a link"), "directory link", isDirectory: true);
        SymbolicLink.CreateWithTarget(Path.Combine(contents, "dangling"), "nothing", isDirectory: false);
        if (!OperatingSystem.IsWindows()) {
            File.SetUnixFileMode(Path.Combine(macos, "Test"), (UnixFileMode) 0x1ED); // rwxr-xr-x
        }

        return app;
    }

    private static FlatPackageChecker Pack(string app, string output, string title = "Test", SigningIdentity? identity = null,
        Dictionary<string, string?>? pages = null)
    {
        var options = new FlatPackageOptions { AppPath = app, Title = title, PostInstallScript = PostInstall, Pages = pages ?? [] };
        int progress = 0;
        new FlatPackageWriter(identity ?? SigningIdentity.AdHoc, NullLogger.Instance).Write(options, output, p => {
            Assert.InRange(p, progress, 100);
            progress = p;
        });
        Assert.Equal(100, progress);
        return new FlatPackageChecker(output, identity?.Certificate);
    }

    [Fact]
    public void RejectsACertificateForApps()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var certificate = OsxTestCertificates.CreateLikeApple("1.2.840.113635.100.6.1.13");
        var output = Path.Combine(dir, "test.pkg");
        var error = Assert.Throws<UserInfoException>(() => Pack(CreateApp(dir), output, identity: new SigningIdentity(certificate, [], null)));
        Assert.Contains("Developer ID Installer", error.Message);
        Assert.False(File.Exists(output));
    }

    [Fact]
    public void WritesWhatPkgbuildWrites()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var package = Pack(CreateApp(dir), Path.Combine(dir, "test.pkg"));

        Assert.Equal(["Distribution", "1.pkg/Bom", "1.pkg/Payload", "1.pkg/Scripts", "1.pkg/PackageInfo"], package.Members.Keys);
        Assert.Equal(0x81ED, package.Payload["./Test.app/Contents/MacOS/Test"].Mode);
        Assert.Equal(0x81A4, package.Payload["./Test.app/Contents/Info.plist"].Mode);
        Assert.Equal(0x41ED, package.Payload["./Test.app/Contents/Resources/empty directory"].Mode);
        Assert.Equal(0xA1ED, package.Payload["./Test.app/Contents/file link"].Mode);
        Assert.Equal("MacOS/Test", package.Payload["./Test.app/Contents/file link"].Text);
        Assert.Equal("content", package.Payload["./Test.app/Contents/Resources/Ünï & 日本 😀"].Text);
        Assert.Equal([".", "./postinstall"], package.Scripts.Keys);
        Assert.Equal((0x81ED, PostInstall), (package.Scripts["./postinstall"].Mode, package.Scripts["./postinstall"].Text));

        var info = package.PackageInfo;
        Assert.Equal("com.example.test", info.Attribute("identifier")!.Value);
        Assert.Equal("1.2.3", info.Attribute("version")!.Value); // CFBundleVersion, although there is a CFBundleShortVersionString
        Assert.Equal("/Applications", info.Attribute("install-location")!.Value);
        Assert.Equal("false", info.Attribute("relocatable")!.Value);
        Assert.Equal("./Test.app", info.Element("bundle")!.Attribute("path")!.Value);
        Assert.Equal("""<postinstall file="./postinstall" timeout="600" />""", info.Element("scripts")!.Element("postinstall")!.ToString());

        var distribution = package.Distribution;
        Assert.Equal("Test", distribution.Element("title")!.Value);
        Assert.Equal("x86_64,arm64", distribution.Element("options")!.Attribute("hostArchitectures")!.Value);
        var reference = distribution.Elements("pkg-ref").Last();
        Assert.Equal(("#1.pkg", "1.2.3"), (reference.Value, reference.Attribute("version")!.Value));
        Assert.DoesNotContain((byte) '\r', package.Members["Distribution"]);
    }

    [Theory]
    [InlineData("<key>CFBundleShortVersionString</key><string>2.0</string>", "2.0")]
    [InlineData("", "0")]
    public void TheVersionIsOptional(string versions, string expected)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var package = Pack(CreateApp(dir, versions: versions), Path.Combine(dir, "test.pkg"));
        Assert.Equal(expected, package.PackageInfo.Attribute("version")!.Value);
    }

    [Fact]
    public void AnyCharacterMayBeInTitleNameAndIdentifier()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        const string name = "Ünï & 'x' $y 日本 😀.app";
        var package = Pack(CreateApp(dir, name, "a&b"), Path.Combine(dir, "test.pkg"), "<A> & \"B\" 'C'\t\u0001😀");

        Assert.Equal("<A> & \"B\" 'C'\t😀", package.Distribution.Element("title")!.Value);
        Assert.Equal("a&b", package.PackageInfo.Attribute("identifier")!.Value);
        Assert.Equal("./" + name, package.PackageInfo.Element("bundle")!.Attribute("path")!.Value);
        Assert.Contains($"./{name}/Contents/MacOS/Test", package.Payload.Keys);
    }

    [Fact]
    public void PagesWithTheSameFileNameDoNotCollide()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        string WritePage(string language)
        {
            var path = Path.Combine(Directory.CreateDirectory(Path.Combine(dir, language)).FullName, "page.html");
            File.WriteAllText(path, language);
            return path;
        }

        var pages = new Dictionary<string, string?> { ["welcome"] = WritePage("a"), ["license"] = WritePage("b"), ["readme"] = null };
        var package = Pack(CreateApp(dir), Path.Combine(dir, "test.pkg"), pages: pages);

        foreach (var (page, content) in new[] { ("welcome", "a"), ("license", "b") }) {
            var file = package.Distribution.Element(page)!.Attribute("file")!.Value;
            Assert.Equal(page + ".html", file);
            Assert.Equal(content, Encoding.UTF8.GetString(package.Members["Resources/" + file]));
        }

        Assert.Null(package.Distribution.Element("readme"));
    }

    [Fact]
    public void SignsWithTheCertificateOfAP12File()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var p12 = Path.Combine(dir, "test.p12");
        OsxTestCertificates.WriteP12(p12);
        using var identity = SigningIdentity.FromP12File(p12, OsxTestCertificates.Password, null);
        Assert.Equal(2, identity.Issuers.Count);
        Pack(CreateApp(dir), Path.Combine(dir, "test.pkg"), identity: identity); // checks both signatures
    }

    [Fact]
    public void ACertificateWithoutAnRsaKeyIsRefused()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        using var certificate = new CertificateRequest("CN=Test", key, HashAlgorithmName.SHA256)
            .CreateSelfSigned(DateTimeOffset.UtcNow.AddDays(-1), DateTimeOffset.UtcNow.AddDays(1));
        var output = Path.Combine(dir, "test.pkg");
        var ex = Assert.Throws<UserInfoException>(() => Pack(CreateApp(dir), output, identity: new SigningIdentity(certificate, [], null)));
        Assert.Contains("RSA", ex.Message);
        Assert.False(File.Exists(output));
    }

    [Fact]
    public void AnIdentifierIsRequired()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var ex = Assert.Throws<UserInfoException>(() => Pack(CreateApp(dir, identifier: null), Path.Combine(dir, "test.pkg")));
        Assert.Contains("CFBundleIdentifier", ex.Message);
    }

    [Fact]
    public void AppsMayHaveManyFiles()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var app = CreateApp(dir);
        for (int i = 0; i < 700; i++) { // a leaf of the bill of materials has 256
            var parent = Directory.CreateDirectory(Path.Combine(app, "Contents", "Resources", $"directory {i % 7}"));
            File.WriteAllText(Path.Combine(parent.FullName, $"file {i}"), new string('x', i));
        }

        Assert.Equal(700 + 7 + 14, Pack(app, Path.Combine(dir, "test.pkg")).Payload.Count);
    }

    [Theory]
    [InlineData(256)]
    [InlineData(257)]
    [InlineData(BomWriter.MaxEntries)]
    public void BomsOfAnySizeCanBeRead(int count)
    {
        var entries = new List<PayloadEntry> { new(0, ".", 0x41ED, 1, 0, 0, null) };
        entries.AddRange(Enumerable.Range(1, count - 1).Select(i => new PayloadEntry(i / 100, $"entry {i}", 0x41ED, 1, 0, 0, null)));
        using var output = new MemoryStream();
        BomWriter.Write(output, entries);
        Assert.Equal(count, FlatPackageChecker.ReadBom(output.ToArray()).Count);

        if (count == BomWriter.MaxEntries) {
            entries.Add(entries[^1] with { Name = "one too many" });
            Assert.Throws<ArgumentException>(() => BomWriter.Write(output, entries));
        }
    }

    [Fact]
    public void MembersOfADirectoryAreKeptTogether()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var path = Path.Combine(dir, "test.xar");
        var names = new[] { "a/1", "b/2", "a/3", "4" };
        XarWriter.Write(path, names.Select(n => new XarMember(n, () => new MemoryStream(Encoding.UTF8.GetBytes(n)))).ToList(), SigningIdentity.AdHoc);

        using var reader = new XarReader(path);
        Assert.Equal(names.Order(), reader.Names.Order());
        foreach (var name in names) {
            using var content = new StreamReader(reader.OpenMember(name));
            Assert.Equal(name, content.ReadToEnd());
        }
    }

    [Fact]
    public void AFailureLeavesNoFile()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var path = Path.Combine(dir, "test.xar");
        int calls = 0;
        var member = new XarMember("a", () => calls++ == 0 ? new MemoryStream(1) : throw new IOException("gone"));
        Assert.Throws<IOException>(() => XarWriter.Write(path, [member], SigningIdentity.AdHoc));
        Assert.False(File.Exists(path));
    }

    [Fact]
    public void AppleToolsAcceptThePackage()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsOSX, "pkgutil and lsbom only exist on macOS");
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var path = Path.Combine(dir, "test.pkg");
        var app = CreateApp(dir, "Ünï & x.app");
        var certificates = TestSigningCertificates.Shared;
        var package = Pack(app, path, identity: new SigningIdentity(certificates.LeafWithKey, [certificates.Intermediate, certificates.Root], null));

        // It fails since the root is not trusted, and adding it to a keychain would need a password. It still reads the signature.
        var signature = Exe.InvokeProcess("pkgutil", ["--check-signature", path], dir);
        Assert.Contains("Velopack Test Signer", signature.StdOutput);
        Assert.Contains("Velopack Test Root", signature.StdOutput);

        var expanded = Path.Combine(dir, "expanded");
        Exe.InvokeAndThrowIfNonZero("pkgutil", ["--expand-full", path, expanded], dir);
        var extracted = Path.Combine(expanded, "1.pkg", "Payload", Path.GetFileName(app));
        Assert.Equal(FlatPackageReaderTests.Describe(app), FlatPackageReaderTests.Describe(extracted));
        var listed = Exe.InvokeAndThrowIfNonZero("lsbom", ["-s", Path.Combine(expanded, "1.pkg", "Bom")], dir);
        Assert.Equal(package.Payload.Count, listed.Split('\n', StringSplitOptions.RemoveEmptyEntries).Length);
    }
}

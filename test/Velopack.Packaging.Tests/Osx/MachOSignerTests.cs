#nullable enable
using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Security.Cryptography.Pkcs;
using System.Security.Cryptography.X509Certificates;
using Velopack.Core;
using Velopack.Packaging.Signing;
using Velopack.Packaging.Tests.Signing;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class MachOSignerTests
{
    private const string Entitlements = """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0"><dict>
          <!-- the kernel does not accept
               comments --><key>z</key><true/>
          <key>com.apple.security.cs.allow-jit</key><false/>
          <key>groups</key><array><string>a &amp; b</string><string>ü</string></array>
          <key>number</key><integer>-300</integer>
          <key>nested</key><dict><key>b</key><true/><key>a</key><true/></dict>
        </dict></plist>
        """;

    private static readonly TestSigningCertificates Certificates = TestSigningCertificates.Shared;
    private static readonly MachOBuilder Intel = new() { CpuType = MachOBuilder.Intel, LinkeditSize = 9000 };
    private static readonly MachOBuilder Arm = new();

    public static TheoryData<string> Files => ["thin", "executable", "universal", "long header", "exact page", "large"];

    private static byte[] Build(string kind) => kind switch {
        "thin" => Arm.Build(),
        "executable" => (Arm with { FileType = MachOBuilder.Executable }).Build(),
        "universal" => MachOBuilder.BuildUniversal(
            Intel with { FileType = MachOBuilder.Executable }, Arm with { FileType = MachOBuilder.Executable }),
        "long header" => (Arm with { ExtraCommands = 500 }).Build(),
        "exact page" => (Arm with { LinkeditSize = 4096 }).Build(),
        "large" => (Arm with { LinkeditSize = 3_000_001 }).Build(), // larger than the buffer
        _ => throw new ArgumentException(kind),
    };

    [Theory]
    [MemberData(nameof(Files))]
    public void SignsAdHoc(string kind)
    {
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var path = Path.Combine(dir, "libtest.dylib");
        File.WriteAllBytes(path, Build(kind));
        var isExecutable = MachOFile.IsExecutable(path);

        var options = new MachOSignOptions("libtést") { Entitlements = isExecutable ? Entitlements : null };
        var hashes = new MachOSigner(SigningIdentity.AdHoc).Sign(path, options);

        var signatures = CodeSignatureVerifier.VerifyFile(path);
        Assert.Equal(kind == "universal" ? [MachOBuilder.Intel, MachOBuilder.Arm64] : [MachOBuilder.Arm64], signatures.Select(s => s.CpuType));
        Assert.Equal(signatures.Select(s => s.CdHash), hashes);
        Assert.Equal(hashes, MachOFile.ReadCdHashes(path));
        Assert.All(signatures, s => {
            Assert.Equal("libtést", s.Identifier);
            Assert.Null(s.TeamId);
            Assert.Equal(0x10002u, s.Flags);
            Assert.Equal(isExecutable, s.Entitlements != null);
            Assert.DoesNotContain("<!--", s.Entitlements ?? "");
        });
        Assert.Single(Directory.GetFiles(dir)); // no temporary file is left

        // signing the result again changes nothing
        var signed = File.ReadAllBytes(path);
        new MachOSigner(SigningIdentity.AdHoc).Sign(path, options);
        Assert.Equal(signed, File.ReadAllBytes(path));
    }

    [Theory]
    [MemberData(nameof(Files))]
    public void ReplacesASignatureWithACertificate(string kind)
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        using var __ = TempUtil.GetTempFileName(out var p12);
        File.WriteAllBytes(path, Build(kind));
        OsxTestCertificates.WriteP12(p12);
        var authority = new FakeTimestampAuthority(Certificates.TimestampAuthority);
        var timestamper = new Rfc3161Timestamper(new HttpClient(authority), FakeTimestampAuthority.Url);
        using var identity = SigningIdentity.FromP12File(p12, OsxTestCertificates.Password, timestamper);

        new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("a much longer identifier than afterwards"));
        var adHocSize = new FileInfo(path).Length;
        new MachOSigner(identity).Sign(path, new MachOSignOptions("test"));

        var signatures = CodeSignatureVerifier.VerifyFile(path, Certificates.Leaf);
        Assert.Equal(signatures.Count, authority.RequestCount);
        foreach (var signature in signatures) {
            Assert.Null(signature.TeamId); // the certificate is not from Apple
            Assert.Equal(0x10000u, signature.Flags);
            Assert.Equal(3, signature.Cms!.Certificates.Count);
            var signer = signature.Cms.SignerInfos[0];
            var token = Assert.Single(signer.UnsignedAttributes.Cast<CryptographicAttributeObject>()).Values[0].RawData;
            Assert.True(Rfc3161TimestampToken.TryDecode(token, out var timestamp, out var _));
            Assert.True(timestamp.VerifySignatureForSignerInfo(signer, out var _, [Certificates.TimestampAuthority]));
        }

        // and back: nothing of the longer signature is left
        new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("a much longer identifier than afterwards"));
        CodeSignatureVerifier.VerifyFile(path);
        Assert.Equal(adHocSize, new FileInfo(path).Length);
    }

    [Fact]
    public void CertificateFromAppleAddsTheTeamId()
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        File.WriteAllBytes(path, Arm.Build());
        using var certificate = OsxTestCertificates.CreateLikeApple("1.2.840.113635.100.6.1.13");
        new MachOSigner(new SigningIdentity(certificate, [], null)).Sign(path, new MachOSignOptions("test"));
        Assert.Equal("TEAM123456", Assert.Single(CodeSignatureVerifier.VerifyFile(path, certificate)).TeamId);
    }

    [Fact]
    public void EmbeddedInfoPlistIsSigned()
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        File.WriteAllBytes(path, (Arm with { EmbeddedInfoPlist = "<plist version=\"1.0\"><dict/></plist>" }).Build());
        new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("test"));
        CodeSignatureVerifier.VerifyFile(path); // checks the hash
    }

    [Fact]
    public void KeepsModeAndReplacesReadOnlyFile()
    {
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var path = Path.Combine(dir, "tool");
        File.WriteAllBytes(path, Arm.Build());
        if (OperatingSystem.IsWindows()) File.SetAttributes(path, FileAttributes.ReadOnly);
        else File.SetUnixFileMode(path, (UnixFileMode) 0b101_101_101);
        new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("tool"));
        CodeSignatureVerifier.VerifyFile(path);
        if (!OperatingSystem.IsWindows()) Assert.Equal((UnixFileMode) 0b101_101_101, File.GetUnixFileMode(path));
    }

    [Fact]
    public void VerifierNoticesAChangedPage()
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        File.WriteAllBytes(path, Arm.Build());
        new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("test"));
        var data = File.ReadAllBytes(path);
        data[0x4001] ^= 1;
        File.WriteAllBytes(path, data);
        Assert.ThrowsAny<Xunit.Sdk.XunitException>(() => CodeSignatureVerifier.VerifyFile(path));
    }

    [Fact]
    public void OnlyCodeIsSignable()
    {
        AssertSignable(true, Arm.Build());
        AssertSignable(true, MachOBuilder.BuildUniversal(Intel, Arm));
        AssertSignable(true, Create32Bit());
        AssertSignable(false, []);
        AssertSignable(false, "#!/bin/sh"u8.ToArray());
        AssertSignable(false, (Arm with { FileType = MachOBuilder.Object }).Build());
        AssertSignable(false, (Arm with { FileType = MachOBuilder.DebugSymbols }).Build());
        // class files of Java 1.1 and 21, and a universal static library
        AssertSignable(false, [0xca, 0xfe, 0xba, 0xbe, 0, 3, 0, 45, .. new byte[100]]);
        AssertSignable(false, [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 65, .. new byte[100]]);
        var library = MachOBuilder.BuildUniversal(Arm);
        "!<arch>\n"u8.CopyTo(library.AsSpan(0x4000));
        AssertSignable(false, library);

        static void AssertSignable(bool expected, byte[] content)
        {
            using var _ = TempUtil.GetTempFileName(out var path);
            File.WriteAllBytes(path, content);
            Assert.Equal(expected, MachOFile.IsSignable(path));
        }
    }

    [Fact]
    public void UnsupportedAndDamagedFilesAreReadableErrors()
    {
        AssertError("lipo -remove", Create32Bit());
        var universal = MachOBuilder.BuildUniversal(Arm, Intel);
        Create32Bit().AsSpan(0, 64).CopyTo(universal.AsSpan((int) BinaryPrimitives.ReadUInt32BigEndian(universal.AsSpan(8 + 20 + 8))));
        AssertError("lipo -remove", universal);
        AssertError("lipo -remove", [0xca, 0xfe, 0xba, 0xbf, 0, 0, 0, 1, .. new byte[100]]);
        AssertError("truncated", MachOBuilder.BuildUniversal(Arm)[..^1]);
        AssertError("no room", (Arm with { HasRoomForSignature = false }).Build());
        AssertError("not a Mach-O", [1, 2, 3]);

        var damaged = Arm.Build();
        damaged[36] = 7; // the size of the first load command
        AssertError("load commands", damaged);

        using var _ = TempUtil.GetTempFileName(out var signed);
        File.WriteAllBytes(signed, Arm.Build());
        new MachOSigner(SigningIdentity.AdHoc).Sign(signed, new MachOSignOptions("test"));
        AssertError("not at the end", [.. File.ReadAllBytes(signed), .. new byte[17]]);

        static void AssertError(string message, byte[] content)
        {
            using var _ = TempUtil.GetTempDirectory(out var dir);
            var path = Path.Combine(dir, "broken");
            File.WriteAllBytes(path, content);
            var error = Assert.Throws<UserInfoException>(() => new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("test")));
            Assert.Contains(message, error.Message);
            Assert.Contains(path, error.Message);
            Assert.Equal(content, File.ReadAllBytes(path));
            Assert.Single(Directory.GetFiles(dir));
        }
    }

    [Theory]
    [InlineData("not xml")]
    [InlineData("<plist/>")]
    [InlineData("<plist><dict><key>a</key></dict></plist>")]
    [InlineData("<plist><dict><key>a</key><real>1</real></dict></plist>")]
    public void InvalidEntitlementsAreAReadableError(string entitlements)
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        File.WriteAllBytes(path, Arm.Build());
        var options = new MachOSignOptions("test") { Entitlements = entitlements };
        Assert.Throws<UserInfoException>(() => new MachOSigner(SigningIdentity.AdHoc).Sign(path, options));
    }

    [Fact]
    public void ReadsTheStrongestCdHash()
    {
        // SHA-1 in the first code directory and SHA-256 in the alternate one, as for apps which run on OS X 10.10
        using var _ = TempUtil.GetTempFileName(out var path);
        File.WriteAllBytes(path, Arm.Build());
        Assert.Contains("not signed", Assert.Throws<UserInfoException>(() => MachOFile.ReadCdHashes(path)).Message);

        new MachOSigner(SigningIdentity.AdHoc).Sign(path, new MachOSignOptions("test"));
        var data = File.ReadAllBytes(path);
        int start = data.AsSpan().LastIndexOf<byte>([0xfa, 0xde, 0x0c, 0xc0]);
        byte[] weak = new byte[44], strong = new byte[44];
        foreach (var (directory, type) in new[] { (weak, 1), (strong, 2) }) {
            BinaryPrimitives.WriteUInt32BigEndian(directory, 0xfade0c02);
            directory[7] = 44;
            directory[37] = (byte) type;
        }

        byte[] signature = [
            0xfa, 0xde, 0x0c, 0xc0, 0, 0, 0, 116, 0, 0, 0, 2, // magic, size and number of blobs
            0, 0, 0, 0, 0, 0, 0, 28, 0, 0, 0x10, 0, 0, 0, 0, 72, .. weak, .. strong,
        ];
        signature.CopyTo(data, start);
        File.WriteAllBytes(path, data);
        Assert.Equal(SHA256.HashData(strong)[..20], Assert.Single(MachOFile.ReadCdHashes(path)));
    }

    private static byte[] Create32Bit()
    {
        var data = new byte[1000];
        BinaryPrimitives.WriteUInt32LittleEndian(data, 0xfeedface);
        data[12] = 2;
        return data;
    }
}

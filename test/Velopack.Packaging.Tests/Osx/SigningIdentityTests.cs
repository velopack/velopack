using System.Security.Cryptography;
using System.Security.Cryptography.Pkcs;
using System.Security.Cryptography.X509Certificates;
using Velopack.Core;
using Velopack.Packaging.Signing;
using Velopack.Packaging.Tests.Signing;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class SigningIdentityTests
{
    private const string AppleMarkerOid = "1.2.840.113635.100.6.1.13";
    private static readonly TestSigningCertificates Certificates = TestSigningCertificates.Shared;

    [Fact]
    public void AppleCertificatesAreTheOnesFromApple()
    {
        string[] expected = [
            "7AFC9D01A62F03A2DE9637936D4AFE68090D2DE18D03F29C88CFB0B1BA63587F",
            "F16CD3C54C7F83CEA4BF1A3E6A0819C8AAA8E4A1528FD144715F350643D2DF3A",
            "B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024",
        ];
        Assert.Equal(expected, AppleCertificates.All.Select(c => c.GetCertHashString(HashAlgorithmName.SHA256)));
    }

    [Theory]
    [InlineData("")]
    [InlineData("G2")]
    public void AppleIssuersCompleteTheChain(string generation)
    {
        // Only the names matter here: nobody but Apple can issue a certificate with a matching signature.
        var intermediate = AppleCertificates.All.First(c => c.Subject.Contains("OU=G2") == (generation == "G2"));
        using var leaf = OsxTestCertificates.CreateLikeApple(AppleMarkerOid, intermediate.SubjectName);
        var identity = new SigningIdentity(leaf, [], null);
        Assert.Equal([intermediate, AppleCertificates.All[2]], identity.Issuers);
        Assert.Equal("TEAM123456", identity.TeamId);
    }

    [Fact]
    public void OnlyCertificatesFromAppleHaveATeamId()
    {
        using var leaf = OsxTestCertificates.CreateLikeApple(null);
        var identity = new SigningIdentity(leaf, [], null);
        Assert.Null(identity.TeamId);
        Assert.Empty(identity.Issuers);
    }

    [Fact]
    public void SignsWithChainAndTimestamp()
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        OsxTestCertificates.WriteP12(path);
        var timestamper = new Rfc3161Timestamper(
            new HttpClient(new FakeTimestampAuthority(Certificates.TimestampAuthority)), FakeTimestampAuthority.Url);
        using var identity = SigningIdentity.FromP12File(path, OsxTestCertificates.Password, timestamper);
        Assert.Equal(["CN=Velopack Test Intermediate, O=Velopack Tests", "CN=Velopack Test Root, O=Velopack Tests"],
            identity.Issuers.Select(c => c.Subject));

        var cms = new SignedCms(new ContentInfo([1, 2, 3]), detached: true);
        cms.Decode(identity.SignCms([1, 2, 3]));
        cms.CheckSignature(verifySignatureOnly: true);
        Assert.Equal(3, cms.Certificates.Count);
        var unsigned = Assert.Single(cms.SignerInfos[0].UnsignedAttributes.Cast<CryptographicAttributeObject>());
        Assert.Equal("1.2.840.113549.1.9.16.2.14", unsigned.Oid.Value);

        Assert.Throws<UserInfoException>(() => SigningIdentity.FromP12File(path, "wrong", null));
    }

    [Fact]
    public void DisposesTheCertificatesFromAFile()
    {
        // On macOS, a temporary keychain with the private key is only deleted then.
        using var _ = TempUtil.GetTempFileName(out var path);
        OsxTestCertificates.WriteP12(path);
        var identity = SigningIdentity.FromP12File(path, OsxTestCertificates.Password, null);
        identity.Dispose();
        Assert.All([identity.Certificate!, .. identity.Issuers], c => Assert.Equal(IntPtr.Zero, c.Handle));

        // these are shared
        SigningIdentity.AdHoc.Dispose();
        using var leaf = OsxTestCertificates.CreateLikeApple(AppleMarkerOid, AppleCertificates.All[0].SubjectName);
        new SigningIdentity(leaf, [], null).Dispose();
        Assert.All([leaf, .. AppleCertificates.All], c => Assert.NotEqual(IntPtr.Zero, c.Handle));
    }
}

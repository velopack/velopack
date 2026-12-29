using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using Velopack.Packaging.Tests.Signing;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>Stands in for Developer ID certificates. The keys are generated when the tests run.</summary>
public static class OsxTestCertificates
{
    public const string Password = "secret";

    /// <summary>Writes a .p12 with a certificate, its key, and its issuers without their keys.</summary>
    public static void WriteP12(string path)
    {
        var certificates = TestSigningCertificates.Shared;
        using var root = X509CertificateLoader.LoadCertificate(certificates.Root.RawData);
        using var intermediate = X509CertificateLoader.LoadCertificate(certificates.Intermediate.RawData);
        var all = new X509Certificate2Collection { root, certificates.LeafWithKey, intermediate };
        File.WriteAllBytes(path, all.Export(X509ContentType.Pfx, Password)!);
    }

    /// <summary>A certificate with the names and the marker extension of a Developer ID certificate. Only Apple could sign it validly.</summary>
    public static X509Certificate2 CreateLikeApple(string markerOid, X500DistinguishedName issuer = null)
    {
        using var key = RSA.Create(2048);
        var request = new CertificateRequest("CN=Developer ID Application: Test (TEAM123456), OU=TEAM123456, O=Test", key,
            HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
        if (markerOid != null) request.CertificateExtensions.Add(new X509Extension(markerOid, [5, 0], critical: true));
        using var certificate = request.Create(issuer ?? new X500DistinguishedName("CN=Somebody"),
            X509SignatureGenerator.CreateForRSA(key, RSASignaturePadding.Pkcs1),
            DateTimeOffset.UtcNow.AddDays(-1), DateTimeOffset.UtcNow.AddDays(1), [1]);
        return certificate.CopyWithPrivateKey(key);
    }
}

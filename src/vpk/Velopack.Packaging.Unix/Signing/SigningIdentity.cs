#nullable enable
using System.Security.Cryptography;
using System.Security.Cryptography.Pkcs;
using System.Security.Cryptography.X509Certificates;
using Velopack.Core;
using Velopack.Packaging.Signing;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>What an app or a .pkg is signed with: a certificate with its key, or nothing, which means ad-hoc.</summary>
public sealed class SigningIdentity : IDisposable
{
    private const string AppleMarkerPrefix = "1.2.840.113635.100.6.1.";
    private const string ApplicationMarkerOid = AppleMarkerPrefix + "13";
    private const string InstallerMarkerOid = AppleMarkerPrefix + "14";
    private const string Sha256Oid = "2.16.840.1.101.3.4.2.1";
    private const string OrganizationalUnitOid = "2.5.4.11";
    private const string TimestampTokenOid = "1.2.840.113549.1.9.16.2.14";

    private readonly Rfc3161Timestamper? _timestamper;
    private readonly Lock _lock = new();
    private X509Certificate2Collection _owned = [];

    public static SigningIdentity AdHoc { get; } = new(null, [], null);

    public X509Certificate2? Certificate { get; }

    /// <summary>The issuers of <see cref="Certificate"/>, from the closest one to the root as far as they are known.</summary>
    public IReadOnlyList<X509Certificate2> Issuers { get; }

    /// <summary>
    /// The Team ID to embed, only for certificates issued by Apple, which have one of its marker extensions: the kernel kills an
    /// app with a Team ID when the certificate is not Apple's.
    /// </summary>
    public string? TeamId { get; }

    public SigningIdentity(X509Certificate2? certificate, IEnumerable<X509Certificate2> otherCertificates, Rfc3161Timestamper? timestamper)
    {
        Certificate = certificate;
        _timestamper = timestamper;
        Issuers = certificate == null ? [] : FindIssuers(certificate, [.. otherCertificates, .. AppleCertificates.All]);
        if (certificate?.Extensions.Any(e => e.Oid?.Value?.StartsWith(AppleMarkerPrefix, StringComparison.Ordinal) == true) == true) {
            TeamId = certificate.SubjectName.EnumerateRelativeDistinguishedNames()
                .FirstOrDefault(n => !n.HasMultipleElements && n.GetSingleElementType().Value == OrganizationalUnitOid)?.GetSingleElementValue();
        }
    }

    /// <summary>Opens a .p12 file with a certificate, its private key and optionally its issuers.</summary>
    public static SigningIdentity FromP12File(string path, string? password, Rfc3161Timestamper? timestamper)
    {
        // Without EphemeralKeySet the key would be left on the disk of the build machine. macOS does not support it, and puts the key
        // into a temporary keychain that is only deleted when the certificates are disposed.
        var flags = OperatingSystem.IsMacOS() ? X509KeyStorageFlags.DefaultKeySet : X509KeyStorageFlags.EphemeralKeySet;
        X509Certificate2Collection all;
        try {
            all = X509CertificateLoader.LoadPkcs12CollectionFromFile(path, password, flags);
        } catch (Exception ex) when (ex is CryptographicException or PlatformNotSupportedException) {
            throw new UserInfoException($"Could not open '{path}'. Is the password in --signP12PasswordFile right? {ex.Message}", ex);
        }

        try {
            var withKey = all.Where(c => c.HasPrivateKey).ToList();
            if (withKey.Count != 1) {
                throw new UserInfoException($"'{path}' must have exactly one certificate with a private key, but has {withKey.Count}.");
            }

            var certificate = withKey[0];
            if (certificate.NotAfter < DateTime.Now) {
                throw new UserInfoException($"The certificate '{certificate.Subject}' in '{path}' expired on {certificate.NotAfter:yyyy-MM-dd}.");
            }

            return new SigningIdentity(certificate, all.Where(c => c != certificate), timestamper) { _owned = all };
        } catch {
            DisposeAll(all);
            throw;
        }
    }

    /// <summary>Disposes the certificates which were read from a file, but not those that were given to the constructor.</summary>
    public void Dispose() => DisposeAll(_owned);

    private static void DisposeAll(X509Certificate2Collection certificates)
    {
        foreach (var certificate in certificates) {
            certificate.Dispose();
        }
    }

    /// <summary>Fails if Apple issued the certificate for the other purpose. Gatekeeper would only reject the result later.</summary>
    public void EnsureUsableFor(bool installer)
    {
        var (wrong, option, right) = installer
            ? (ApplicationMarkerOid, "--signInstallP12File", "Developer ID Installer")
            : (InstallerMarkerOid, "--signP12File", "Developer ID Application");
        if (Certificate?.Extensions.Any(e => e.Oid?.Value == wrong) == true) {
            throw new UserInfoException($"{option} needs a '{right}' certificate, but '{Certificate.Subject}' is for something else.");
        }
    }

    /// <summary>A detached CMS signature with SHA-256 over <paramref name="content"/>, timestamped if there is an authority.</summary>
    public byte[] SignCms(byte[] content, params IEnumerable<CryptographicAttributeObject> signedAttributes)
    {
        if (Certificate == null) throw new InvalidOperationException("An ad-hoc identity has no certificate to sign with.");

        var signer = new CmsSigner(SubjectIdentifierType.IssuerAndSerialNumber, Certificate) {
            DigestAlgorithm = new Oid(Sha256Oid),
            IncludeOption = X509IncludeOption.EndCertOnly, // the platform's own store does not know Apple's issuers
        };
        signer.Certificates.AddRange(Issuers.ToArray());
        signer.SignedAttributes.Add(new Pkcs9SigningTime());
        foreach (var attribute in signedAttributes) {
            signer.SignedAttributes.Add(attribute);
        }

        var cms = new SignedCms(new ContentInfo(content), detached: true);
        lock (_lock) {
            cms.ComputeSignature(signer); // several files are signed at once, and not every platform's keys allow for that
        }

        if (_timestamper != null) {
            var token = _timestamper.RequestToken(cms.SignerInfos[0]);
            cms.SignerInfos[0].AddUnsignedAttribute(new AsnEncodedData(TimestampTokenOid, token));
        }

        return cms.Encode();
    }

    private static List<X509Certificate2> FindIssuers(X509Certificate2 certificate, List<X509Certificate2> candidates)
    {
        // Apple's two Developer ID intermediates have different names, so the name is enough to find the right one.
        static bool Same(X500DistinguishedName a, X500DistinguishedName b) => a.RawData.AsSpan().SequenceEqual(b.RawData);
        var chain = new List<X509Certificate2>();
        for (var c = certificate; !Same(c.SubjectName, c.IssuerName); chain.Add(c)) {
            var issuer = candidates.FirstOrDefault(i => Same(i.SubjectName, c.IssuerName));
            if (issuer == null || chain.Contains(issuer)) break;
            c = issuer;
        }

        return chain;
    }
}

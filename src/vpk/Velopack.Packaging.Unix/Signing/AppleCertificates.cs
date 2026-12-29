#nullable enable
using System.Security.Cryptography.X509Certificates;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>
/// Apple's public certificates above a Developer ID certificate. A .p12 exported from Keychain Access usually lacks them, and
/// Apple rejects a signature without the intermediate. From https://www.apple.com/certificateauthority:
/// DeveloperIDCA.cer (valid until 2027-02-01, SHA-256 7AFC9D01A62F03A2...), DeveloperIDG2CA.cer (until 2031-09-17,
/// F16CD3C54C7F83CE...) and AppleIncRootCertificate.cer (until 2035-02-09, B0B1730ECBC7FF45...).
/// </summary>
public static class AppleCertificates
{
    private static readonly Lazy<X509Certificate2[]> AllLazy = new(
        () => [.. new[] { "DeveloperIDCA", "DeveloperIDG2CA", "AppleIncRootCertificate" }.Select(Load)]);

    public static IReadOnlyList<X509Certificate2> All => AllLazy.Value;

    private static X509Certificate2 Load(string name)
    {
        var type = typeof(AppleCertificates);
        using var stream = type.Assembly.GetManifestResourceStream($"{type.Namespace}.Certificates.{name}.cer")!;
        using var ms = new MemoryStream();
        stream.CopyTo(ms);
        return X509CertificateLoader.LoadCertificate(ms.ToArray());
    }
}

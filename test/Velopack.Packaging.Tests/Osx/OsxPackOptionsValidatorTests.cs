using Velopack.Packaging.Unix.Commands;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class OsxPackOptionsValidatorTests
{
    [Theory]
    [InlineData("SignP12File,SignInstallP12File,SignP12PasswordFile,NotaryKeyFile,NotaryKeyId,NotaryIssuer", null)]
    [InlineData("SignP12File", null)]
    [InlineData("SignP12File,NotaryKeyFile,NotaryKeyId", null)]
    [InlineData("SignP12File,SignTimestampUrl=none", null)]
    [InlineData("SignP12File,SignTimestampUrl=http://example.com", null)]
    [InlineData("SignP12File,SignTimestampUrl=example", "http / https Uri")]
    [InlineData("SignInstallP12File", "'signP12File' is required")]
    [InlineData("SignP12PasswordFile", "'signP12File' is required")]
    [InlineData("NotaryKeyFile,NotaryKeyId", "'signP12File' is required")]
    [InlineData("SignP12File,NotaryKeyFile", "must be used together")]
    [InlineData("SignP12File,NotaryKeyId", "must be used together")]
    [InlineData("SignP12File,NotaryIssuer", "requires 'notaryKeyFile'")]
    [InlineData("SignP12File,NotaryKeyFile,NotaryKeyId,SignTimestampUrl=none", "with a timestamp")]
    [InlineData("SignP12File=missing", "must exist")]
    [InlineData("SignP12File,SignAppIdentity", "Cannot combine")]
    [InlineData("SignP12File,Keychain", "Cannot combine")]
    public void CertificateFileOptions(string set, string expectedError)
    {
        var errors = Validate(set);
        if (expectedError == null) {
            Assert.Empty(errors);
        } else {
            Assert.Contains(errors, e => e.Contains(expectedError));
        }
    }

    [Theory]
    [InlineData("SignAppIdentity")]
    [InlineData("SignInstallIdentity")]
    [InlineData("NotaryProfile")]
    [InlineData("Keychain")]
    public void KeychainOptionsNeedMacOS(string set)
    {
        Assert.Equal(!VelopackRuntimeInfo.IsOSX, Validate(set).Any(e => e.Contains("only supported on macOS")));
    }

    private static List<string> Validate(string set)
    {
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var file = Path.Combine(dir, "file.p8");
        File.WriteAllText(file, "");
        var options = new OsxPackOptions { PackId = "a", PackVersion = "1.0.0", PackDirectory = dir };
        foreach (var assignment in set.Split(',')) {
            var parts = assignment.Split('=');
            typeof(OsxPackOptions).GetProperty(parts[0])!.SetValue(options, parts.Length > 1 ? parts[1] : file);
        }

        return new OsxPackOptionsValidator().Validate(options).Errors.Select(e => e.ErrorMessage).ToList();
    }
}

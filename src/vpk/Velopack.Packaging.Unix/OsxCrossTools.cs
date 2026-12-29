using Microsoft.Extensions.Logging;
using OsxManaged;
using Velopack.Packaging.Unix.Commands;
using Velopack.Util;

namespace Velopack.Packaging.Unix;

/// <summary>
/// Stands in for <see cref="OsxBuildTools"/> where Apple's tools do not exist, or cannot be used because the certificates
/// are files. Signing and the .pkg are managed code (poc/osx-managed); the bundled 'osx-cross' executable (poc/osx-cross) still
/// does the zip, notarization, stapling and reading a .pkg.
/// </summary>
public class OsxCrossTools(ILogger log, OsxPackOptions options)
{
    public static bool IsUsedFor(OsxPackOptions options)
    {
        return !VelopackRuntimeInfo.IsOSX || options.SignP12File != null || options.SignInstallP12File != null || options.NotaryKeyFile != null;
    }

    private void Run(params string[] args) => log.LogDebug(Exe.InvokeAndThrowIfNonZero(HelperFile.OsxCrossPath, args, null));

    private Identity LoadIdentity(string p12File)
    {
        if (p12File == null) return new Identity(null, [], null);
        var timestampUrl = options.SignTimestampUrl switch { null => "http://timestamp.apple.com/ts01", "none" => null, var url => url };
        return Identity.FromP12(p12File, File.ReadAllText(options.SignP12PasswordFile).TrimEnd('\r', '\n'), timestampUrl);
    }

    private void Notarize(string upload, string staple)
    {
        log.LogInformation("Submitting to Apple for notarization. This usually takes minutes, but could take hours.");
        Run("notarize", upload, "--key", options.NotaryKeyFile, "--key-id", options.NotaryKeyId, "--issuer", options.NotaryIssuer);
        Run("staple", staple);
    }

    public void SignApp(string appPath, string tempDir, Action<int> progress)
    {
        if (options.SignP12File == null) {
            log.LogWarning("The app will only be signed ad-hoc. Apple Silicon needs that much, but Gatekeeper blocks it when downloaded. " +
                           "Provide a certificate with --signP12File.");
        }

        var entitlements = options.SignEntitlements ?? HelperFile.VelopackEntitlements;
        if (options.SignDisableDeep) throw new NotSupportedException("--signDisableDeep is not part of this proof of concept.");
        new Bundle(LoadIdentity(options.SignP12File), File.ReadAllText(entitlements), File.ReadAllText(HelperFile.VelopackEntitlements)).Sign(appPath);
        progress(50);

        if (options.SignP12File != null && options.NotaryKeyFile != null) {
            var zip = Path.Combine(tempDir, "notarize.zip");
            CreateZip(appPath, zip);
            Notarize(zip, appPath);
            File.Delete(zip);
        }

        progress(100);
    }

    public void CreateZip(string appPath, string outputZip) => Run("zip", appPath, outputZip);

    public void CreateInstallerPkg(string appPath, string title, string appId, Dictionary<string, string> pages, string outputPkg)
    {
        using var _1 = TempUtil.GetTempDirectory(out var tmp);
        var postinstall = Path.Combine(tmp, "postinstall");
        File.WriteAllText(postinstall, OsxBuildTools.GetPostInstallScript(appId, Path.GetFileName(appPath)));

        FlatPackage.Build(appPath, title, postinstall, outputPkg, LoadIdentity(options.SignInstallP12File), pages);

        if (options.SignInstallP12File != null && options.NotaryKeyFile != null) {
            Notarize(outputPkg, outputPkg);
        }
    }
}

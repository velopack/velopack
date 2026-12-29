using Microsoft.Extensions.Logging;
using Velopack.Packaging.Unix.Commands;
using Velopack.Util;

namespace Velopack.Packaging.Unix;

/// <summary>
/// Stands in for <see cref="OsxBuildTools"/> where Apple's tools do not exist, or cannot be used because the certificates
/// are files. Everything is done by the bundled 'osx-cross' executable (poc/osx-cross).
/// </summary>
public class OsxCrossTools(ILogger log, OsxPackOptions options)
{
    public static bool IsUsedFor(OsxPackOptions options)
    {
        return !VelopackRuntimeInfo.IsOSX || options.SignP12File != null || options.SignInstallP12File != null || options.NotaryKeyFile != null;
    }

    private void Run(params string[] args) => log.LogDebug(Exe.InvokeAndThrowIfNonZero(HelperFile.OsxCrossPath, args, null));

    private string[] Identity(string p12File)
    {
        if (p12File == null) return [];
        string[] timestamp = options.SignTimestampUrl == null ? [] : ["--timestamp-url", options.SignTimestampUrl];
        return ["--p12-file", p12File, "--p12-password-file", options.SignP12PasswordFile, .. timestamp];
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
        string[] shallow = options.SignDisableDeep ? ["--shallow"] : [];
        Run(["sign", appPath, "--entitlements", entitlements, "--update-entitlements", HelperFile.VelopackEntitlements,
            .. shallow, .. Identity(options.SignP12File)]);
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

        var pageArgs = pages.Where(p => !String.IsNullOrEmpty(p.Value)).SelectMany(p => new[] { "--" + p.Key, p.Value });
        Run(["pkg", "--app", appPath, "--title", title, "--postinstall", postinstall, "--out", outputPkg,
            .. pageArgs, .. Identity(options.SignInstallP12File)]);

        if (options.SignInstallP12File != null && options.NotaryKeyFile != null) {
            Notarize(outputPkg, outputPkg);
        }
    }
}

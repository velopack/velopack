#nullable enable
using Microsoft.Extensions.Logging;
using Velopack.Core;
using Velopack.Packaging.Signing;
using Velopack.Packaging.Unix.Commands;
using Velopack.Packaging.Unix.Notary;
using Velopack.Packaging.Unix.Pkg;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Unix;

/// <summary>
/// Does what <see cref="OsxBuildTools"/> does without Apple's tools: they only exist on macOS, and there they need the
/// certificates in a keychain rather than in files.
/// </summary>
public sealed class OsxManagedTools(OsxPackOptions options, ILogger log, HttpClient? http = null)
{
    // Uploading and Apple's processing take as long as they take; requests which should be short set their own limit.
    private static readonly HttpClient SharedHttp = new() { Timeout = Timeout.InfiniteTimeSpan };

    private readonly HttpClient _http = http ?? SharedHttp;

    /// <summary>The pause between two questions for Apple's verdict.</summary>
    public TimeSpan NotaryPollInterval { get; init; } = TimeSpan.FromSeconds(15);

    public static bool IsUsedFor(OsxPackOptions options)
    {
        return !VelopackRuntimeInfo.IsOSX || !String.IsNullOrEmpty(options.SignP12File);
    }

    public async Task SignAppAsync(string appPath, string tempDir, Action<int> progress)
    {
        var notarize = !String.IsNullOrEmpty(options.NotaryKeyFile);
        if (String.IsNullOrEmpty(options.SignP12File)) {
            log.Warn("The app will only be signed ad-hoc, which Apple Silicon requires, but Gatekeeper blocks it when it is downloaded. " +
                     "Provide a Developer ID Application certificate with --signP12File.");
        } else if (!notarize) {
            log.Warn("Package will be signed but not notarized. Missing the --notaryKeyFile option.");
        }

        if (options.SignDisableDeep) {
            log.Warn("Code signing with --signDisableDeep means that Velopack will only sign binaries it adds, along with the final .app bundle. " +
                     "Please ensure all other binaries and frameworks are signed properly before calling velopack.");
        }

        // The installer is made last. A wrong certificate for it should not show up only after the app was notarized.
        if (!options.NoInst) {
            using var installerIdentity = LoadIdentity(options.SignInstallP12File);
            installerIdentity.EnsureUsableFor(installer: true);
        }

        var updateEntitlements = File.ReadAllText(HelperFile.VelopackEntitlements);
        var entitlements = String.IsNullOrEmpty(options.SignEntitlements) ? updateEntitlements : File.ReadAllText(options.SignEntitlements);
        using var identity = LoadIdentity(options.SignP12File);
        var signer = new BundleSigner(identity, entitlements, updateEntitlements, log) { Deep = !options.SignDisableDeep };

        log.Info("Code signing application bundle...");
        signer.Sign(appPath, CoreUtil.CreateProgressDelegate(progress, 0, notarize ? 50 : 100));

        if (notarize) {
            var zipPath = Path.Combine(tempDir, "notarize.zip");
            CreateZip(appPath, zipPath);
            progress(60);
            await NotarizeAsync(zipPath).ConfigureAwait(false);
            progress(90);
            await new Stapler(_http, log).StapleAppAsync(appPath).ConfigureAwait(false);
            File.Delete(zipPath);
        }

        progress(100);
    }

    public void CreateZip(string appPath, string outputZip) => OsxPortableZip.Create(log, appPath, outputZip);

    public async Task CreateInstallerPkgAsync(string appPath, string title, string appId, Dictionary<string, string?> pages, string outputPkg,
        Action<int> progress)
    {
        var notarize = !String.IsNullOrEmpty(options.SignInstallP12File) && !String.IsNullOrEmpty(options.NotaryKeyFile);
        if (String.IsNullOrEmpty(options.SignInstallP12File)) {
            log.Warn("No Installer signing certificate provided. The '.pkg' will not be signed. This is supported with --signInstallP12File.");
        } else if (!notarize) {
            log.Warn("Package installer (.pkg) will not be Notarized. This is supported with the --notaryKeyFile argument.");
        }

        var package = new FlatPackageOptions {
            AppPath = appPath,
            Title = title,
            PostInstallScript = OsxPostInstallScript.Create(appId, Path.GetFileName(appPath)),
            Pages = pages,
        };
        using var identity = LoadIdentity(options.SignInstallP12File);
        new FlatPackageWriter(identity, log)
            .Write(package, outputPkg, CoreUtil.CreateProgressDelegate(progress, 0, notarize ? 60 : 100));

        if (notarize) {
            progress(-1); // indeterminate
            await NotarizeAsync(outputPkg).ConfigureAwait(false);
            progress(90);
            await new Stapler(_http, log).StaplePackageAsync(outputPkg).ConfigureAwait(false);
        }

        progress(100);
    }

    private Task NotarizeAsync(string filePath)
    {
        log.Info("Preparing to Notarize. This will upload to Apple and usually takes minutes, [underline]but could take hours.[/]");
        var issuer = String.IsNullOrEmpty(options.NotaryIssuer) ? null : options.NotaryIssuer;
        var key = new NotaryKey(options.NotaryKeyFile, options.NotaryKeyId, issuer);
        return new NotaryClient(_http, key, log) { PollInterval = NotaryPollInterval }.NotarizeAsync(filePath);
    }

    private SigningIdentity LoadIdentity(string? p12File)
    {
        if (String.IsNullOrEmpty(p12File)) return SigningIdentity.AdHoc;

        // editors and 'echo' end the file with a newline that is not part of the password
        var password = String.IsNullOrEmpty(options.SignP12PasswordFile) ? null : File.ReadAllText(options.SignP12PasswordFile).TrimEnd('\r', '\n');
        var url = String.IsNullOrEmpty(options.SignTimestampUrl) ? Rfc3161Timestamper.AppleTimestampUrl : options.SignTimestampUrl;
        var timestamper = url == OsxPackOptions.NoTimestamp ? null : new Rfc3161Timestamper(Rfc3161Timestamper.SharedHttpClient, new Uri(url), log);
        return SigningIdentity.FromP12File(p12File, password, timestamper);
    }
}

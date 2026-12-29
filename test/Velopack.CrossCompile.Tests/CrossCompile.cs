using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using Velopack.Core;
using Velopack.Packaging;
using Velopack.Packaging.Tests.Osx;
using Velopack.Packaging.Unix;
using Velopack.Packaging.Unix.Commands;
using Velopack.Util;

using Velopack.TestCommon;

namespace Velopack.CrossCompile.Tests;

public class CrossCompile
{
    private const string OsxSignerName = "Velopack Cross-Compile Test";

    private readonly ITestOutputHelper _output;

    public CrossCompile(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary>
    /// Packs v1 of an app for the target OS and publishes its installer as {id}.exe / {id}.AppImage, plus an
    /// update feed directory {id}-feed holding v2, to the artifacts dir. The "rust" variant packs the rust
    /// testapp, which (unlike the .NET 8 TestApp) also runs on Windows 7; its win-x86 build gets a "-x86" id suffix.
    /// For macOS it publishes {id}.zip and {id}.pkg, signed ad-hoc or ("signed") with a certificate generated here. That app is
    /// self-contained, because its many files which are not Mach-O images are the difficult part of signing it.
    /// </summary>
    [Theory]
    [InlineData("win-x64", "csharp")]
    [InlineData("win-x64", "rust")]
    [InlineData("win-x86", "rust")]
    [InlineData("linux-x64", "csharp")]
    [InlineData("osx-arm64", "csharp")]
    [InlineData("osx-arm64", "signed")]
    public void PackCrossApp(string target, string variant)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        var rid = RID.Parse(target);

        string id = $"from-{VelopackRuntimeInfo.SystemOs.GetOsShortName()}-targets-{rid.BaseRID.GetOsShortName()}";
        if (variant == "rust") id += "-rust";
        if (variant == "rust" && rid.Architecture == RuntimeCpu.x86) {
            id += "-x86";
            // only CI downloads the x86 testapp (testapp_x86.exe); a missing binary there must fail, not skip
            Assert.SkipWhen(
                !PathHelper.IsCI && TestApp.FindRustTestAppWindows(RuntimeCpu.x86) == null,
                "Rust testapp_x86.exe not built locally");
        }

        if (rid.BaseRID == RuntimeOs.OSX) {
            Assert.SkipWhen(VelopackRuntimeInfo.IsOSX && variant != "signed", "macOS packs only sign with a certificate");
            // CI downloads UpdateMac on every OS; a missing binary there must fail, not skip
            Assert.SkipUnless(PathHelper.IsCI || TestApp.CanPackOsxTarget(), "There is no UpdateMac, only the update binary of this OS");
            if (variant == "signed") id += "-signed";
        }

        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        using var _2 = TempUtil.GetTempDirectory(out var signingDir);
        Action<OsxPackOptions> configureOsx = variant == "signed" ? CreateOsxSigningOptions(signingDir) : null;
        void pack(string version, string testString)
        {
            if (variant == "rust") {
                TestApp.PackRustTestAppWindows(id, version, testString, tempDir, logger, rid.Architecture);
            } else {
                TestApp.PackTestApp(
                    id, version, testString, tempDir, logger, targetRid: rid,
                    selfContained: rid.BaseRID == RuntimeOs.OSX, configureOsx: configureOsx);
            }
        }

        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        Directory.CreateDirectory(artifactsDir);

        pack("1.0.0", id);

        (string Source, string Destination)[] installers = rid.BaseRID switch {
            RuntimeOs.Windows => [(id + "-win-Setup.exe", id + ".exe")],
            RuntimeOs.OSX => [(id + "-osx-Portable.zip", id + ".zip"), (id + "-osx-Setup.pkg", id + ".pkg")],
            _ => [(id + ".AppImage", id + ".AppImage")],
        };
        if (variant == "signed") {
            // without the key: what the signatures are compared with on macOS
            File.Copy(Path.Combine(signingDir, "test.cer"), Path.Combine(artifactsDir, id + ".cer"), overwrite: true);
        }

        foreach (var (source, destination) in installers) {
            var src = Path.Combine(tempDir, source);
            Assert.True(File.Exists(src), $"Expected {src} to exist");
            File.Copy(src, Path.Combine(artifactsDir, destination), overwrite: true);
        }

        // v2 lands in the same release dir, so the feed also gets a v1 -> v2 delta
        pack("2.0.0", id + "-v2");

        var feedDir = Path.Combine(artifactsDir, id + "-feed");
        IoUtil.DeleteFileOrDirectoryHard(feedDir);
        Directory.CreateDirectory(feedDir);
        var feedFiles = Directory.GetFiles(tempDir, "releases.*.json").Concat(Directory.GetFiles(tempDir, "*.nupkg")).ToArray();
        // non-Windows channels are part of the file name, e.g. {id}-2.0.0-linux-full.nupkg
        Assert.Contains(feedFiles, f => Path.GetFileName(f).StartsWith($"{id}-2.0.0-") && f.EndsWith("-full.nupkg"));
        foreach (var file in feedFiles) {
            File.Copy(file, Path.Combine(feedDir, Path.GetFileName(file)));
        }
    }

    [Theory]
    [InlineData("from-win-targets-linux")]
    [InlineData("from-linux-targets-linux")]
    [InlineData("from-osx-targets-linux")]
    public void RunCrossAppLinux(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        Assert.SkipWhen(
            String.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("VELOPACK_CROSS_ARTIFACTS")),
            "VELOPACK_CROSS_ARTIFACTS not set");
        Assert.SkipUnless(VelopackRuntimeInfo.IsLinux, "AppImage's can only run on Linux");

        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        var artifactPath = Path.Combine(artifactsDir, artifactId + ".AppImage");
        var feedDir = Path.Combine(artifactsDir, artifactId + "-feed");
        Assert.True(File.Exists(artifactPath), $"Expected {artifactPath} to exist");

        // applying an update replaces the AppImage file, so work on a copy
        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        var appImage = Path.Combine(tempDir, artifactId + ".AppImage");
        File.Copy(artifactPath, appImage);
        Chmod.ChmodFileAsExecutable(appImage);
        IoUtil.DeleteFileOrDirectoryHard($"/var/tmp/velopack/{artifactId}");

        string run(params string[] args)
        {
            var output = Exe.InvokeAndThrowIfNonZero(appImage, args, tempDir);
            logger.LogInformation(output);
            return output.Trim();
        }

        Assert.EndsWith(artifactId, run("test"));
        Assert.EndsWith("update: 2.0.0", run("check", feedDir));
        run("download", feedDir);
        Exe.InvokeProcess(appImage, ["apply", feedDir], tempDir);

        // the update binary swaps the AppImage in a separate process; poll until the new version is live
        TestHelper.WaitUntil(() => Assert.EndsWith("2.0.0", run("version")), timeoutMs: 60_000, pollDelayMs: 1000);
        Assert.EndsWith(artifactId + "-v2", run("test"));
    }

    /// <summary>Uses a certificate of our own, whose root macOS does not trust. The timestamp is left out to not depend on a server.</summary>
    private static Action<OsxPackOptions> CreateOsxSigningOptions(string dir)
    {
        using var key = RSA.Create(2048);
        var request = new CertificateRequest($"CN={OsxSignerName}", key, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
        request.CertificateExtensions.Add(new X509BasicConstraintsExtension(false, false, 0, true));
        request.CertificateExtensions.Add(new X509KeyUsageExtension(X509KeyUsageFlags.DigitalSignature, true));
        request.CertificateExtensions.Add(new X509EnhancedKeyUsageExtension([new Oid("1.3.6.1.5.5.7.3.3")], true)); // code signing
        using var certificate = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddDays(-1), DateTimeOffset.UtcNow.AddDays(30));

        var password = Guid.NewGuid().ToString("N");
        var (p12File, passwordFile) = (Path.Combine(dir, "test.p12"), Path.Combine(dir, "password.txt"));
        File.WriteAllBytes(p12File, certificate.Export(X509ContentType.Pkcs12, password));
        File.WriteAllText(passwordFile, password);
        File.WriteAllBytes(Path.Combine(dir, "test.cer"), certificate.RawData);
        return options => {
            options.SignP12File = p12File;
            options.SignInstallP12File = p12File;
            options.SignP12PasswordFile = passwordFile;
            options.SignTimestampUrl = OsxPackOptions.NoTimestamp;
        };
    }

    /// <summary>
    /// Has Apple's own tools judge the packages, then runs the app, updates it with UpdateMac from a full and from a delta package, and
    /// checks and runs it again. The runner is self-hosted, so the .pkg is only expanded, and the certificate is not made trusted.
    /// </summary>
    [Theory]
    [InlineData("from-win-targets-osx")]
    [InlineData("from-linux-targets-osx")]
    [InlineData("from-win-targets-osx-signed")]
    [InlineData("from-linux-targets-osx-signed")]
    [InlineData("from-osx-targets-osx-signed")]
    public void RunCrossAppOsx(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        Assert.SkipWhen(
            String.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("VELOPACK_CROSS_ARTIFACTS")),
            "VELOPACK_CROSS_ARTIFACTS not set");
        Assert.SkipUnless(VelopackRuntimeInfo.IsOSX, "Mach-O files can only run on macOS");

        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        var feedDir = Path.Combine(artifactsDir, artifactId + "-feed");
        var isSigned = artifactId.EndsWith("-signed");
        using var certificate = isSigned ? X509CertificateLoader.LoadCertificateFromFile(Path.Combine(artifactsDir, artifactId + ".cer")) : null;
        using var _1 = TempUtil.GetTempDirectory(out var tempDir);

        string run(string exe, params string[] args)
        {
            var output = Exe.InvokeAndThrowIfNonZero(exe, args, tempDir);
            logger.LogInformation(output);
            return output.Trim();
        }

        void verifySignature(string path)
        {
            CodeSignatureVerifier.VerifyBundle(path, certificate);
            if (isSigned) {
                // --verify also wants the certificate to be trusted, so its verdict is only logged; codesign writes to stderr
                logger.LogInformation(Exe.InvokeProcess("codesign", ["--verify", "--deep", "--strict", "--verbose=2", path], tempDir).StdErr);
                var display = Exe.InvokeProcess("codesign", ["--display", "--verbose=2", path], tempDir);
                Assert.Contains($"Authority={OsxSignerName}", display.StdErr);
                Assert.Contains("(runtime)", display.StdErr);
            } else {
                run("codesign", "--verify", "--deep", "--strict", "--verbose=2", path);
            }
        }

        // ditto is what Finder extracts a zip with
        run("ditto", "-x", "-k", Path.Combine(artifactsDir, artifactId + ".zip"), Path.Combine(tempDir, "portable"));
        var portableApp = Path.Combine(tempDir, "portable", artifactId + ".app");
        verifySignature(portableApp);
        verifyInstaller();

        var cacheDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Library", "Caches", "velopack", artifactId);
        try {
            update("full");
            update("delta");
        } finally {
            IoUtil.DeleteFileOrDirectoryHard(cacheDir, throwOnFailure: false);
        }

        void verifyInstaller()
        {
            var package = Path.Combine(artifactsDir, artifactId + ".pkg");
            // the exit code says that the package is not signed, or that the certificate is not trusted
            var signature = Exe.InvokeProcess("pkgutil", ["--check-signature", package], tempDir).StdOutput;
            logger.LogInformation(signature);
            Assert.Contains(isSigned ? OsxSignerName : "no signature", signature);

            var (expanded, contents) = (Path.Combine(tempDir, "expanded"), Path.Combine(tempDir, "contents"));
            run("pkgutil", "--expand", package, expanded);
            run("pkgutil", "--expand-full", package, contents);
            var payload = Path.Combine(contents, "1.pkg", "Payload");
            var installedApp = Path.Combine(payload, artifactId + ".app");
            run("diff", "-r", portableApp, installedApp);
            verifySignature(installedApp);

            // the bill of materials has to list the path, mode, size and checksum of everything, like the one which Apple's mkbom writes
            var bom = Path.Combine(tempDir, "mkbom.bom");
            run("mkbom", payload, bom);
            string[] list(string path) => run("lsbom", "-p", "fmsc", path).Split('\n').Order(StringComparer.Ordinal).ToArray();
            Assert.Equal(list(bom), list(Path.Combine(expanded, "1.pkg", "Bom")));
        }

        void update(string kind)
        {
            var app = Path.Combine(tempDir, kind, artifactId + ".app");
            var appExe = Path.Combine(app, "Contents", "MacOS", "TestApp");
            Directory.CreateDirectory(Path.Combine(tempDir, kind));
            run("ditto", portableApp, app);

            // a delta is only used if the full package of the installed version is there
            var packagesDir = Path.Combine(cacheDir, "packages");
            IoUtil.DeleteFileOrDirectoryHard(cacheDir);
            Directory.CreateDirectory(packagesDir);
            if (kind == "delta") {
                var installed = Directory.GetFiles(feedDir, $"{artifactId}-1.0.0-*-full.nupkg").Single();
                File.Copy(installed, Path.Combine(packagesDir, Path.GetFileName(installed)));
            }

            Assert.EndsWith(artifactId, run(appExe, "test"));
            Assert.EndsWith("update: 2.0.0", run(appExe, "check", feedDir));
            var download = run(appExe, "download", feedDir);
            Assert.Contains(kind == "delta" ? "Delta update download complete" : "Full release download complete", download);

            // Not with the app's own 'apply' command: that restarts it, and the restarted TestApp writes a log into the sealed bundle.
            var update = Directory.GetFiles(packagesDir, $"{artifactId}-2.0.0-*-full.nupkg").Single();
            run(Path.Combine(app, "Contents", "MacOS", "UpdateMac"), "--verbose", "--silent", "apply", "--norestart", "--package", update);
            Assert.EndsWith("2.0.0", run(appExe, "version"));
            Assert.EndsWith(artifactId + "-v2", run(appExe, "test"));
            verifySignature(app);
        }
    }

    [Theory]
    [InlineData("from-win-targets-win")]
    [InlineData("from-linux-targets-win")]
    [InlineData("from-osx-targets-win")]
    [InlineData("from-win-targets-win-rust")]
    [InlineData("from-linux-targets-win-rust")]
    [InlineData("from-osx-targets-win-rust")]
    [InlineData("from-win-targets-win-rust-x86")]
    [InlineData("from-linux-targets-win-rust-x86")]
    [InlineData("from-osx-targets-win-rust-x86")]
    public void RunCrossAppWindows(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        Assert.SkipWhen(
            String.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("VELOPACK_CROSS_ARTIFACTS")),
            "VELOPACK_CROSS_ARTIFACTS not set");
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "PE files can only run on Windows");

        InstallUpdateUninstall(new LocalWindowsHost(), artifactId, logger, expectSelfDelete: true);
    }

    /// <summary>
    /// Runs the rust-testapp installers on a Windows 7 VM over SSH (see the win7 job in build-tests.yml);
    /// the .NET 8 TestApp variants are excluded since .NET 8 does not support Windows 7. The VM is x64, so the
    /// x86 packages (x86 update.exe/setup.exe/testapp.exe) run under WOW64.
    /// </summary>
    [Theory]
    [InlineData("from-win-targets-win-rust")]
    [InlineData("from-linux-targets-win-rust")]
    [InlineData("from-osx-targets-win-rust")]
    [InlineData("from-win-targets-win-rust-x86")]
    [InlineData("from-linux-targets-win-rust-x86")]
    [InlineData("from-osx-targets-win-rust-x86")]
    public void RunCrossAppWindows7(string artifactId)
    {
        using var logger = _output.BuildLoggerFor<CrossCompile>();
        var connection = Environment.GetEnvironmentVariable("VELOPACK_WIN7_SSH");
        Assert.SkipWhen(String.IsNullOrWhiteSpace(connection), "VELOPACK_WIN7_SSH not set");

        // the uninstaller's self-delete is not supported on Windows 7, so the install directory is left behind
        InstallUpdateUninstall(new SshWindowsHost(connection!, logger), artifactId, logger, expectSelfDelete: false);
    }

    private static void InstallUpdateUninstall(IWindowsHost host, string artifactId, ILogger logger, bool expectSelfDelete)
    {
        var artifactsDir = PathHelper.GetTestRootPath("artifacts");
        var artifactPath = Path.Combine(artifactsDir, artifactId + ".exe");
        var feedPath = Path.Combine(artifactsDir, artifactId + "-feed");
        Assert.True(File.Exists(artifactPath), $"Expected {artifactPath} to exist");
        Assert.True(Directory.Exists(feedPath), $"Expected {feedPath} to exist");

        var appRoot = host.Combine(host.LocalAppData, artifactId);
        var appExe = host.Combine(appRoot, "current", artifactId.Contains("-rust") ? "testapp.exe" : "TestApp.exe");
        var appUpdate = host.Combine(appRoot, "Update.exe");

        host.Delete(appRoot);
        Assert.False(host.Exists(appExe));

        // install v1
        var setup = host.Stage(artifactPath);
        var feed = host.Stage(feedPath);
        host.RunAndThrowIfNonZero(setup, "--silent");
        Assert.True(host.Exists(appExe), $"Expected {appExe} to exist after install");
        Assert.EndsWith(artifactId, host.RunAndThrowIfNonZero(appExe, "test").Trim());
        logger.Info($"TEST: {artifactId} v1 installed");

        if (artifactId.Contains("-rust")) {
            const string url = "https://dotnetcli.blob.core.windows.net/dotnet/WindowsDesktop/5.0/latest.version";
            Assert.EndsWith("5.0.17", host.RunAndThrowIfNonZero(appExe, "https", url).Trim());
            logger.Info($"TEST: {artifactId} downloaded over HTTPS");
        }

        // update to v2
        Assert.EndsWith("update: 2.0.0", host.RunAndThrowIfNonZero(appExe, "check", feed).Trim());
        host.RunAndThrowIfNonZero(appExe, "download", feed);
        // apply hands off to Update.exe and exits; its exit code is not meaningful
        host.Run(appExe, "apply", feed);

        // Update.exe swaps the app in a separate process; poll until the new version is live
        TestHelper.WaitUntil(
            () => Assert.EndsWith("2.0.0", host.RunAndThrowIfNonZero(appExe, "version").Trim()),
            timeoutMs: 60_000,
            pollDelayMs: 1000);
        Assert.EndsWith(artifactId + "-v2", host.RunAndThrowIfNonZero(appExe, "test").Trim());
        logger.Info($"TEST: {artifactId} updated to v2");

        // uninstall
        host.Run(appUpdate, "--uninstall", "--silent");

        // the uninstaller schedules the rmdir of its own directory ~3s after it exits; poll for it
        if (expectSelfDelete) {
            TestHelper.WaitUntil(() => Assert.False(host.Exists(appRoot)), timeoutMs: 30_000, pollDelayMs: 1000);
        }
    }
}

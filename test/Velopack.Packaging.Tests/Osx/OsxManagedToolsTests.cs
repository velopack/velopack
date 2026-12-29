#nullable enable
using System.IO.Compression;
using System.Security.Cryptography.X509Certificates;
using Microsoft.Extensions.Logging;
using Neovolve.Logging.Xunit;
using Velopack.Core;
using Velopack.Packaging.Tests.Signing;
using Velopack.Packaging.Unix;
using Velopack.Packaging.Unix.Commands;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>Signing, notarizing and stapling in the order in which vpk does it.</summary>
public class OsxManagedToolsTests(ITestOutputHelper output)
{
    private static readonly byte[] Ticket = "s8ch and the rest of a ticket"u8.ToArray();

    private static string CreateApp(string dir)
    {
        var macos = Directory.CreateDirectory(Path.Combine(dir, "MyApp.app", "Contents", "MacOS")).FullName;
        File.WriteAllText(
            Path.Combine(dir, "MyApp.app", "Contents", "Info.plist"),
            """
            <plist version="1.0"><dict><key>CFBundleExecutable</key><string>MyApp</string><key>CFBundleVersion</key><string>1.0</string>
            <key>CFBundleIdentifier</key><string>com.velopack.myapp</string></dict></plist>
            """);
        foreach (var name in new[] { "MyApp", "UpdateMac" }) {
            File.WriteAllBytes(Path.Combine(macos, name), new MachOBuilder { FileType = MachOBuilder.Executable }.Build());
        }

        File.WriteAllText(Path.Combine(macos, "MyApp.dll"), "managed code");
        return Path.Combine(dir, "MyApp.app");
    }

    private static OsxPackOptions CreateOptions(string dir, FakeAppleServer? server)
    {
        var options = new OsxPackOptions {
            SignP12File = Path.Combine(dir, "test.p12"),
            SignInstallP12File = Path.Combine(dir, "test.p12"),
            SignP12PasswordFile = Path.Combine(dir, "password.txt"),
            SignTimestampUrl = OsxPackOptions.NoTimestamp,
        };
        OsxTestCertificates.WriteP12(options.SignP12File);
        File.WriteAllText(options.SignP12PasswordFile, OsxTestCertificates.Password + "\n");
        if (server != null) {
            options.NotaryKeyFile = server.WriteKey(dir);
            options.NotaryKeyId = FakeAppleServer.KeyId;
            options.NotaryIssuer = FakeAppleServer.Issuer;
        }

        return options;
    }

    private static OsxManagedTools CreateTools(string dir, FakeAppleServer server, ILogger logger)
    {
        return new OsxManagedTools(CreateOptions(dir, server), logger, server.Client) { NotaryPollInterval = TimeSpan.FromMilliseconds(10) };
    }

    [Fact]
    public async Task SignsNotarizesAndStaplesTheAppAndThenTheInstaller()
    {
        using var logger = output.BuildLoggerFor<OsxManagedToolsTests>();
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var app = CreateApp(dir);
        using var certificate = X509CertificateLoader.LoadCertificate(TestSigningCertificates.Shared.Leaf.RawData);

        // the app: Apple gets the signed one, and its ticket does not break the signature
        using (var server = new FakeAppleServer { OtherTicket = Ticket }) {
            await CreateTools(dir, server, logger).SignAppAsync(app, dir, _ => { });
            server.AssertRequestsWereValid();

            using var uploaded = new ZipArchive(new MemoryStream(server.Uploaded!));
            using var program = new MemoryStream();
            uploaded.GetEntry("MyApp.app/Contents/MacOS/MyApp")!.Open().CopyTo(program);
            Assert.Equal(File.ReadAllBytes(Path.Combine(app, "Contents", "MacOS", "MyApp")), program.ToArray());
            Assert.NotNull(uploaded.GetEntry("MyApp.app/Contents/_CodeSignature/CodeResources"));

            var cdHash = MachOFile.ReadCdHashes(Path.Combine(app, "Contents", "MacOS", "MyApp"))[0];
            Assert.Equal(["2/2/" + Convert.ToHexStringLower(cdHash)], server.LookedUp);
            Assert.Equal(Ticket, File.ReadAllBytes(Path.Combine(app, "Contents", "CodeResources")));
            Assert.False(File.Exists(Path.Combine(dir, "notarize.zip")));
        }

        CodeSignatureVerifier.VerifyBundle(app, certificate);

        // the installer: it contains the stapled app, and is stapled itself
        using (var server = new FakeAppleServer { OtherTicket = Ticket }) {
            var package = Path.Combine(dir, "test.pkg");
            await CreateTools(dir, server, logger)
                .CreateInstallerPkgAsync(app, "My App", "MyApp", [], package, _ => { });
            server.AssertRequestsWereValid();

            var stapled = File.ReadAllBytes(package);
            Assert.Equal(server.Uploaded, stapled[..server.Uploaded!.Length]);
            Assert.True(stapled.AsSpan(server.Uploaded.Length).IndexOf(Ticket) >= 0);
            File.WriteAllBytes(package, server.Uploaded); // the checker wants nothing after the archive
            var content = new FlatPackageChecker(package, certificate);
            Assert.Equal(Ticket, content.Payload["./MyApp.app/Contents/CodeResources"].Data);
        }
    }

    [Fact]
    public async Task NothingIsStapledWhenAppleRejectsTheApp()
    {
        using var logger = output.BuildLoggerFor<OsxManagedToolsTests>();
        using var server = new FakeAppleServer { OtherTicket = Ticket, Statuses = ["Invalid"] };
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var app = CreateApp(dir);

        var tools = CreateTools(dir, server, logger);
        var error = await Assert.ThrowsAsync<UserInfoException>(() => tools.SignAppAsync(app, dir, _ => { }));

        Assert.Contains("The binary is not signed.", error.Message);
        Assert.Empty(server.LookedUp);
        Assert.False(File.Exists(Path.Combine(app, "Contents", "CodeResources")));
    }

    [Fact]
    public async Task ApplesServersAreOnlyUsedToNotarize()
    {
        using var logger = output.BuildLoggerFor<OsxManagedToolsTests>();
        using var server = new FakeAppleServer();
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var app = CreateApp(dir);
        using var certificate = X509CertificateLoader.LoadCertificate(TestSigningCertificates.Shared.Leaf.RawData);

        await new OsxManagedTools(CreateOptions(dir, null), logger, server.Client).SignAppAsync(app, dir, _ => { });

        CodeSignatureVerifier.VerifyBundle(app, certificate);
        Assert.Null(server.Uploaded);
        Assert.Empty(server.LookedUp);
    }
}

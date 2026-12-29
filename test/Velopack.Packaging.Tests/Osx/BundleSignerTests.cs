#nullable enable
using System.Diagnostics;
using System.Security.Cryptography;
using Velopack.Core;
using Velopack.Packaging.Tests.Signing;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public sealed class BundleSignerTests : IDisposable
{
    private const string AppEntitlements = "<plist version=\"1.0\"><dict><key>app</key><true/></dict></plist>";
    private const string UpdateEntitlements = "<plist version=\"1.0\"><dict><key>update</key><true/></dict></plist>";

    private static readonly byte[] Executable = (new MachOBuilder { FileType = MachOBuilder.Executable }).Build();
    private static readonly byte[] Library = new MachOBuilder().Build();
    private static readonly byte[] UniversalLibrary = MachOBuilder.BuildUniversal(
        new MachOBuilder { CpuType = MachOBuilder.Intel }, new MachOBuilder());

    private readonly IDisposable _temp;
    private readonly string _directory;
    private readonly string _app;

    public BundleSignerTests()
    {
        _temp = TempUtil.GetTempDirectory(out _directory);
        _app = Path.Combine(_directory, "Tést App.app");
        AddBundle("Contents", "Test", "com.test", "Contents/MacOS/Test");
        AddFile("Contents/MacOS/UpdateMac", Executable);
        AddFile("Contents/MacOS/libtest.dylib", UniversalLibrary);
        AddText("Contents/MacOS/Test.dll");
        AddText("Contents/MacOS/Test.runtimeconfig.json");
        AddText("Contents/MacOS/de/Test.resources.dll");
        AddText("Contents/Resources/sq.version");
        AddLink("Contents/MacOS/sq.version", "../Resources/sq.version", isDirectory: false);
    }

    public void Dispose() => _temp.Dispose();

    private string FullPath(string path) => Path.Combine(_app, path);

    private void AddFile(string path, byte[] content)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(FullPath(path))!);
        File.WriteAllBytes(FullPath(path), content);
    }

    private void AddText(string path) => AddFile(path, System.Text.Encoding.UTF8.GetBytes("content of " + path));

    private void AddLink(string path, string target, bool isDirectory)
    {
        // Windows does not follow a link with '/' in it
        SymbolicLink.CreateWithTarget(FullPath(path), target.Replace('/', Path.DirectorySeparatorChar), isDirectory);
    }

    private void AddBundle(string root, string executable, string identifier, string executablePath, string infoPlist = "Info.plist")
    {
        AddFile(root + "/" + infoPlist, System.Text.Encoding.UTF8.GetBytes(
            $"<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>{executable}</string>" +
            $"<key>CFBundleIdentifier</key><string>{identifier}</string><key>CFBundleVersion</key><string>1</string></dict></plist>"));
        AddFile(executablePath, Executable);
    }

    /// <summary>A helper app, a framework, a plug-in, and code and data in places with other rules.</summary>
    private void AddNestedCode()
    {
        AddBundle("Contents/Frameworks/Helper.app/Contents", "Helper", "com.test.helper", "Contents/Frameworks/Helper.app/Contents/MacOS/Helper");
        AddText("Contents/Frameworks/Helper.app/Contents/MacOS/Helper.dll");
        AddText("Contents/Frameworks/Helper.app/Contents/MacOS/with.dots/data.txt");
        AddFile("Contents/Frameworks/libloose.dylib", Library);

        const string framework = "Contents/Frameworks/Test.framework/";
        AddBundle(framework + "Versions/A", "Test", "com.test.framework", framework + "Versions/A/Test", "Resources/Info.plist");
        AddFile(framework + "Versions/A/Test", UniversalLibrary);
        AddText(framework + "Versions/A/Headers/Test.h");
        AddBundle(framework + "Versions/A/XPCServices/Service.xpc/Contents", "Service", "com.test.service",
            framework + "Versions/A/XPCServices/Service.xpc/Contents/MacOS/Service");
        AddLink(framework + "Versions/Current", "A", isDirectory: true);
        AddLink(framework + "Test", "Versions/Current/Test", isDirectory: false);
        AddLink(framework + "Resources", "Versions/Current/Resources", isDirectory: true);

        AddFile("Contents/MonoBundle/libmono.dylib", Library);
        AddText("Contents/MonoBundle/Test.dll");
        AddText("Contents/MonoBundle/some.directory/data");
        AddBundle("Contents/Resources/Extra.app/Contents", "Extra", "com.test.extra", "Contents/Resources/Extra.app/Contents/MacOS/Extra");
        AddText("Contents/Resources/Data.bundle/data");
        AddText("Contents/version.plist");
        AddText("Contents/PkgInfo");
    }

    private static BundleSigner CreateSigner(SigningIdentity? identity = null, bool deep = true)
    {
        return new BundleSigner(identity ?? SigningIdentity.AdHoc, AppEntitlements, UpdateEntitlements, NullLogger.Instance) { Deep = deep };
    }

    private void Sign(SigningIdentity? identity = null, bool deep = true) => CreateSigner(identity, deep).Sign(_app, _ => { });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void SignsEverythingInTheBundle(bool withCertificate)
    {
        AddNestedCode();
        SigningIdentity? identity = null;
        if (withCertificate) {
            using var _ = TempUtil.GetTempFileName(out var p12);
            OsxTestCertificates.WriteP12(p12);
            identity = SigningIdentity.FromP12File(p12, OsxTestCertificates.Password, null);
        }

        using var disposeIdentity = identity;

        var progress = new List<int>();
        CreateSigner(identity).Sign(_app, p => {
            lock (progress) progress.Add(p);
        });

        var result = CodeSignatureVerifier.VerifyBundle(_app, withCertificate ? TestSigningCertificates.Shared.Leaf : null);
        Assert.Equal(100, progress.Max());
        Assert.Equal(5, result.Seals.Count); // the app, Helper.app, the framework, its service and Extra.app
        Assert.Equal("com.test", result.Code["Contents/MacOS/Test"][0].Identifier);
        Assert.Equal("libtest", result.Code["Contents/MacOS/libtest.dylib"][0].Identifier);
        Assert.Equal(AppEntitlements, result.Code["Contents/MacOS/Test"][0].Entitlements);
        Assert.Equal(AppEntitlements, result.Code["Contents/Frameworks/Helper.app/Contents/MacOS/Helper"][0].Entitlements);
        Assert.Equal(UpdateEntitlements, result.Code["Contents/MacOS/UpdateMac"][0].Entitlements);
        Assert.Null(result.Code["Contents/Frameworks/Test.framework/Versions/A/Test"][0].Entitlements);

        var seal = result.Seals["Contents"];
        Assert.DoesNotContain("MacOS/Test", seal.Keys);
        Assert.DoesNotContain("PkgInfo", seal.Keys);
        Assert.Equal(["cdhash", "requirement"], Keys(seal["Frameworks/Test.framework"]));
        Assert.Equal(["cdhash", "requirement"], Keys(seal["Frameworks/libloose.dylib"]));
        Assert.Equal(["hash2"], Keys(seal["MonoBundle/libmono.dylib"]));
        Assert.Equal(["hash2"], Keys(seal["Resources/Extra.app/Contents/MacOS/Extra"]));

        // files which are not code stay where they are, or .NET does not start
        Assert.Null(new FileInfo(FullPath("Contents/MacOS/Test.dll")).LinkTarget);
        Assert.Equal(["hash2"], Keys(seal["MacOS/Test.dll"]));
        Assert.Equal(["symlink"], Keys(seal["MacOS/sq.version"]));
    }

    private static IEnumerable<string> Keys(object entry) => ((Dictionary<string, object>) entry).Keys.Order();

    [Fact]
    public void SigningAgainGivesTheSameResult()
    {
        AddNestedCode();
        AddText("Contents/MacOS/runtimes.v1/data");
        Sign();
        var first = HashFiles();
        AddText("Contents/CodeResources"); // the ticket of an earlier notarization is not valid for the new signature
        Sign();
        Assert.Equal(first, HashFiles());
        CodeSignatureVerifier.VerifyBundle(_app);
    }

    private Dictionary<string, string> HashFiles() => Directory.GetFiles(_app, "*", SearchOption.AllDirectories)
        .ToDictionary(f => f, f => Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(f))));

    [Fact]
    public void MovesOnlyDirectoriesWithDots()
    {
        AddFile("Contents/MacOS/runtimes/osx.10.12-x64/native/libtest.dylib", Library);
        AddText("Contents/MacOS/runtimes/osx.10.12-x64/a.txt");
        AddLink("Contents/MacOS/runtimes/osx.10.12-x64/native/link.txt", "../a.txt", isDirectory: false);
        AddText("Contents/MacOS/runtimes/osx/data.txt");
        AddFile("Contents/MacOS/Test.dSYM/Contents/Resources/DWARF/Test", (new MachOBuilder { FileType = MachOBuilder.DebugSymbols }).Build());
        AddBundle("Contents/MacOS/Tool.app/Contents", "Tool", "com.test.tool", "Contents/MacOS/Tool.app/Contents/MacOS/Tool");
        Sign();

        var result = CodeSignatureVerifier.VerifyBundle(_app);
        Assert.Equal("../../Resources/MacOS/runtimes/osx.10.12-x64",
            new DirectoryInfo(FullPath("Contents/MacOS/runtimes/osx.10.12-x64")).LinkTarget?.Replace('\\', '/'));
        Assert.True(File.Exists(FullPath("Contents/Resources/MacOS/runtimes/osx.10.12-x64/native/libtest.dylib")));
        Assert.True(File.Exists(FullPath("Contents/MacOS/runtimes/osx.10.12-x64/native/link.txt")));
        Assert.Single(Directory.GetDirectories(FullPath("Contents/Resources/MacOS")));
        Assert.Contains("Contents/Resources/MacOS/runtimes/osx.10.12-x64/native/libtest.dylib", result.Code.Keys);
        var seal = result.Seals["Contents"];
        Assert.Equal(["symlink"], Keys(seal["MacOS/runtimes/osx.10.12-x64"]));
        Assert.Equal(["hash2"], Keys(seal["MacOS/runtimes/osx/data.txt"]));
        Assert.Equal(["hash2"], Keys(seal["MacOS/Test.dSYM/Contents/Resources/DWARF/Test"]));
        Assert.Equal(["cdhash", "requirement"], Keys(seal["MacOS/Tool.app"]));
    }

    [Fact]
    public void DirectoryWhichCannotBeMovedIsAReadableError()
    {
        AddText("Contents/MacOS/with.dots/data");
        AddLink("Contents/MacOS/with.dots/link", "../Test.dll", isDirectory: false);
        Assert.Contains("break the link", Assert.Throws<UserInfoException>(() => Sign()).Message);

        File.Delete(FullPath("Contents/MacOS/with.dots/link"));
        AddText("Contents/Resources/MacOS/with.dots/data");
        Assert.Contains("exists already", Assert.Throws<UserInfoException>(() => Sign()).Message);
    }

    [Fact]
    public void SealsLocalizedAndUnusualFiles()
    {
        AddText("Contents/Resources/de.lproj/Main.strings");
        AddText("Contents/Resources/de.lproj/locversion.plist");
        AddText("Contents/Resources/Base.lproj/Main.strings");
        AddText("Contents/Resources/Base.lproj/locversion.plist");
        AddText("Contents/Resources/.DS_Store");
        AddText("Contents/Resources/.hidden");
        AddText("Contents/Resources/a & b's ünï.txt");
        if (!OperatingSystem.IsWindows()) {
            AddText("Contents/Resources/Icon\r");
            AddText("Contents/Resources/<\"quotes\">");
        }

        Sign();
        var seal = CodeSignatureVerifier.VerifyBundle(_app).Seals["Contents"];
        Assert.Equal(["hash2", "optional"], Keys(seal["Resources/de.lproj/Main.strings"]));
        Assert.Equal(["hash2"], Keys(seal["Resources/Base.lproj/Main.strings"]));
        Assert.Contains("Resources/.hidden", seal.Keys);
        Assert.DoesNotContain(seal.Keys, k => k.EndsWith("locversion.plist") || k.EndsWith(".DS_Store"));
    }

    [Fact]
    public void WithoutDeepOnlyUpdateMacAndTheBundleAreSigned()
    {
        AddNestedCode();
        Assert.Contains("--signDisableDeep", Assert.Throws<UserInfoException>(() => Sign(deep: false)).Message);

        Sign();
        AddFile("Contents/MacOS/UpdateMac", Executable);
        AddText("Contents/MacOS/new.dll");
        var before = HashFiles();
        Sign(deep: false);

        var changed = HashFiles().Where(f => before.GetValueOrDefault(f.Key) != f.Value)
            .Select(f => Path.GetRelativePath(_app, f.Key).Replace('\\', '/')).Order(StringComparer.Ordinal);
        Assert.Equal(["Contents/MacOS/Test", "Contents/MacOS/UpdateMac", "Contents/_CodeSignature/CodeResources"], changed);
        CodeSignatureVerifier.VerifyBundle(_app);
    }

    [Fact]
    public void WithoutDeepASignatureOf32BitCodeIsAccepted()
    {
        AddFile("Contents/Frameworks/libold.dylib", Library);
        Sign();
        var signed = File.ReadAllBytes(FullPath("Contents/Frameworks/libold.dylib"));
        var signature = signed[signed.AsSpan().IndexOf((ReadOnlySpan<byte>) [0xfa, 0xde, 0x0c, 0xc0])..];
        var universal = MachOBuilder.BuildUniversal((7, MachOBuilder.Build32Bit(signature)), (MachOBuilder.Arm64, signed));
        AddFile("Contents/Frameworks/libold.dylib", universal);

        Sign(deep: false);
        var hashes = MachOFile.ReadCdHashes(FullPath("Contents/Frameworks/libold.dylib"));
        Assert.Equal(2, hashes.Count);
        Assert.Equal(hashes[1], hashes[0]);
        var seal = File.ReadAllText(FullPath("Contents/_CodeSignature/CodeResources"));
        Assert.Contains($"cdhash H\"{Convert.ToHexStringLower(hashes[0])}\"", seal);
        Assert.Equal(universal, File.ReadAllBytes(FullPath("Contents/Frameworks/libold.dylib")));

        Assert.Contains("lipo", Assert.Throws<UserInfoException>(() => Sign()).Message);
    }

    [Fact]
    public void SealsLinksAsTheUpdaterCreatesThem()
    {
        AddText("Contents/Resources/data/file");
        AddLink("Contents/Resources/link1", "data/", isDirectory: true);
        AddLink("Contents/Resources/link2", "./data/../data", isDirectory: true);
        Sign();

        var seal = File.ReadAllText(FullPath("Contents/_CodeSignature/CodeResources"));
        Assert.Contains("<string>data</string>", seal);
        Assert.Contains("<string>./data/../data</string>", seal);
        Assert.DoesNotContain("<string>data/</string>", seal);
    }

    [Theory]
    [InlineData("Contents/MacOS/Test.dll")]
    [InlineData("Contents/MacOS/libtest.dylib")]
    [InlineData("Contents/Info.plist")]
    [InlineData("Contents/Resources/sq.version")]
    [InlineData("Contents/Resources/new file")]
    public void VerifierNoticesTampering(string path)
    {
        Sign();
        File.AppendAllText(FullPath(path), "\n");
        var verifier = new CodeSignatureVerifier(_app, null);
        verifier.CheckBundle();
        Assert.NotEmpty(verifier.Errors);
    }

    [Fact]
    public void SignsWithRelativePath()
    {
        CreateSigner().Sign(Path.GetRelativePath(Environment.CurrentDirectory, _app), _ => { });
        CodeSignatureVerifier.VerifyBundle(_app);
    }

    [Fact]
    public void InvalidBundlesAreReadableErrors()
    {
        AddText("Contents/Frameworks/data.d/file");
        Assert.Contains("data.d", Assert.Throws<UserInfoException>(() => Sign()).Message);
        Directory.Delete(FullPath("Contents/Frameworks"), true);

        AddFile("Contents/Info.plist", "<plist><dict><key>CFBundleExecutable</key><string>Test</string></dict></plist>"u8.ToArray());
        Assert.Contains("CFBundleIdentifier", Assert.Throws<UserInfoException>(() => Sign()).Message);

        AddBundle("Contents", "Test", "com.test", "Contents/MacOS/Test");
        AddFile("Contents/MacOS/Test", "#!/bin/sh\nexec \"$(dirname \"$0\")/Other\""u8.ToArray());
        Assert.Contains("A script cannot be", Assert.Throws<UserInfoException>(() => Sign()).Message);

        File.Delete(FullPath("Contents/MacOS/Test"));
        Assert.Contains("CFBundleExecutable", Assert.Throws<UserInfoException>(() => Sign()).Message);
    }

    [Fact]
    public void BrokenFileIsReportedByName()
    {
        AddFile("Contents/MacOS/libbroken.dylib", Library[..200]);
        Assert.Contains("libbroken.dylib", Assert.Throws<UserInfoException>(() => Sign()).Message);
    }

    [Fact]
    public void InstallerCertificateIsAReadableError()
    {
        using var certificate = OsxTestCertificates.CreateLikeApple("1.2.840.113635.100.6.1.14");
        var identity = new SigningIdentity(certificate, [], null);
        Assert.Contains("Developer ID Application", Assert.Throws<UserInfoException>(() => Sign(identity)).Message);
        identity.EnsureUsableFor(installer: true);
    }

    [Fact]
    public void AppleAcceptsAnAdHocSignature()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "codesign only exists on macOS");
        AddNestedCode();
        AddFile("Contents/MacOS/runtimes/osx.10.12-x64/native/libtest.dylib", Library);
        AddFile("Contents/MacOS/Test.dSYM/Contents/Resources/DWARF/Test", (new MachOBuilder { FileType = MachOBuilder.DebugSymbols }).Build());
        AddText("Contents/Resources/de.lproj/Main.strings");
        Sign();
        AssertAppleAcceptsIt();

        // Stapling adds a file to the signed app. Its content does not matter here, only that it does not break the seal.
        AddText("Contents/CodeResources");
        AssertAppleAcceptsIt();
    }

    private void AssertAppleAcceptsIt()
    {
        using var process = Process.Start(new ProcessStartInfo("/usr/bin/codesign", ["--verify", "--deep", "--strict", "--verbose=4", _app]) {
            RedirectStandardError = true,
        })!;
        var output = process.StandardError.ReadToEnd();
        process.WaitForExit();
        Assert.True(process.ExitCode == 0, output);
    }
}

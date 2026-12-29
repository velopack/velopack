using System.Diagnostics;
using System.Runtime.Versioning;
using System.Xml;
using System.Xml.Linq;
using Velopack.Core;
using Velopack.NuGet;
using Velopack.Packaging.Unix;
using Velopack.Packaging.Unix.Commands;
using Velopack.Packaging.Windows.Commands;
using Velopack.Packaging.Windows.Msi;
using Velopack.TestCommon;
using Velopack.Util;
using Velopack.Vpk;
using Velopack.Vpk.Logging;
using WixToolset.Dtf.WindowsInstaller;

namespace Velopack.Packaging.Tests;

/// <summary>
/// --packTitle is free text which ends up in XML, shell scripts, .desktop files, MSI tables and file names.
/// These tests pack titles with special characters for each target OS and check that they come out unchanged.
/// </summary>
public class PackTitleTests
{
    private const string PackId = "Test.Title-App";
    private const string PackAuthors = "Smith & Sons <\"'>";

    private readonly ITestOutputHelper _output;

    public PackTitleTests(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary> Titles which are also valid file names on Windows. </summary>
    public static TheoryData<string> WindowsTitles => [
        "Hello & App's",
        "$HOME $(id) `id` ${PATH} $$ %PATH% !PATH!",
        "-dash  two   spaces; #1 100% {{AppId}} ]] &amp; =+,@~^",
        "Café Ünï 日本語 한국어 🚀 [x]",
    ];

    /// <summary> Titles valid in a macOS or Linux file name. </summary>
    public static TheoryData<string> UnixTitles => [
        .. WindowsTitles.Select(t => t.Data),
        "a < b > c \"quoted\" ]]> <title> <![CDATA[ | ? * :",
        @"back\slash \n \s \\ 'it''s' $(touch pwned) `touch pwned`",
    ];

    public static TheoryData<string> LinuxTitles => [
        .. UnixTitles.Select(t => t.Data),
        "slash / and\nExec=line break",
    ];

    [Theory]
    [MemberData(nameof(LinuxTitles))]
    public async Task LinuxPackageKeepsTitle(string title)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsLinux, "Linux only");

        using var logger = _output.BuildLoggerFor<PackTitleTests>();
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        using var _2 = TempUtil.GetTempDirectory(out var releaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var extractDir);

        // the contents do not matter, because the architecture is given with the RID
        var mainExe = "my app";
        File.WriteAllText(Path.Combine(packDir, mainExe), "app");

        var options = new LinuxPackOptions {
            EntryExecutableName = mainExe,
            ReleaseDir = new DirectoryInfo(releaseDir),
            PackId = PackId,
            PackVersion = "1.0.0",
            PackTitle = title,
            PackAuthors = PackAuthors,
            TargetRuntime = RID.Parse("linux-x64"),
            PackDirectory = packDir,
        };
        await new LinuxPackCommandRunner(logger, GetConsole(logger)).Run(options);

        AssertNupkgManifest(releaseDir, title, mainExe);

        var appImage = Path.Combine(releaseDir, PackId + ".AppImage");
        Exe.InvokeAndThrowIfNonZero(appImage, ["--appimage-extract"], extractDir);

        var root = Path.Combine(extractDir, "squashfs-root");
        AssertManifest(PackageManifest.ParseFromFile(Path.Combine(root, "usr", "bin", CoreUtil.SpecVersionFileName)), title);

        var desktop = File.ReadAllLines(Path.Combine(root, PackId + ".desktop"));
        Assert.Equal(title, ReadDesktopEntry(desktop, "Name"));
        Assert.Equal(title + " 1.0.0", ReadDesktopEntry(desktop, "Comment"));
        Assert.Equal(mainExe, ReadDesktopEntry(desktop, "Exec"));
    }

    [Theory]
    [MemberData(nameof(UnixTitles))]
    [SupportedOSPlatform("osx")]
    public void OsxPostInstallScriptOpensBundle(string title)
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Needs a POSIX shell");

        using var _1 = TempUtil.GetTempDirectory(out var tmp);
        var script = Path.Combine(tmp, "postinstall");
        File.WriteAllText(script, OsxBuildTools.GetPostInstallScript(PackId, title + ".app"));
        AssertPostInstallOpens(script, title);
    }

    [Theory]
    [MemberData(nameof(UnixTitles))]
    public void OsxBundleKeepsTitle(string title)
    {
        using var logger = _output.BuildLoggerFor<PackTitleTests>();
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        using var _2 = TempUtil.GetTempDirectory(out var releaseDir);

        // just enough of a mach-o header for the bundler
        var machO = new byte[512];
        BitConverter.GetBytes(0xfeedfacf).CopyTo(machO, 0);
        File.WriteAllBytes(Path.Combine(packDir, "app"), machO);

        var bundle = new OsxBundleCommandRunner(logger).Bundle(
            new OsxBundleOptions {
                EntryExecutableName = "app",
                ReleaseDir = new DirectoryInfo(releaseDir),
                PackId = PackId,
                PackVersion = "1.0.0",
                PackTitle = title,
                PackAuthors = PackAuthors,
                PackDirectory = packDir,
            });

        Assert.Equal(title, ReadPlistString(Path.Combine(bundle, "Contents", "Info.plist"), "CFBundleName"));
    }

    [Theory]
    [MemberData(nameof(UnixTitles))]
    [SupportedOSPlatform("osx")]
    public async Task OsxPackageKeepsTitle(string title)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsOSX, "macOS only");

        using var logger = _output.BuildLoggerFor<PackTitleTests>();
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        using var _2 = TempUtil.GetTempDirectory(out var releaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var extractDir);

        PathHelper.CopyRustAssetTo("testapp", packDir);

        var options = new OsxPackOptions {
            EntryExecutableName = "testapp",
            ReleaseDir = new DirectoryInfo(releaseDir),
            PackId = PackId,
            PackVersion = "1.0.0",
            PackTitle = title,
            PackAuthors = PackAuthors,
            TargetRuntime = RID.Parse(VelopackRuntimeInfo.SystemRid),
            PackDirectory = packDir,
        };
        await new OsxPackCommandRunner(logger, GetConsole(logger)).Run(options);

        AssertNupkgManifest(releaseDir, title, "testapp");

        void AssertBundle(string parentDir)
        {
            var contents = Path.Combine(parentDir, title + ".app", "Contents");
            Assert.True(Directory.Exists(contents), $"Expected {contents} to exist");
            Assert.Equal(title, ReadPlistString(Path.Combine(contents, "Info.plist"), "CFBundleName"));
            AssertManifest(PackageManifest.ParseFromFile(Path.Combine(contents, "MacOS", CoreUtil.SpecVersionFileName)), title);
        }

        var portableDir = Path.Combine(extractDir, "portable");
        Exe.InvokeAndThrowIfNonZero("ditto", ["-xk", Path.Combine(releaseDir, $"{PackId}-osx-Portable.zip"), portableDir], null);
        AssertBundle(portableDir);

        var pkgDir = Path.Combine(extractDir, "pkg");
        Exe.InvokeAndThrowIfNonZero("pkgutil", ["--expand-full", Path.Combine(releaseDir, $"{PackId}-osx-Setup.pkg"), pkgDir], null);
        Assert.Equal(title, XDocument.Load(Path.Combine(pkgDir, "Distribution")).Root!.Element("title")!.Value);
        AssertBundle(Path.Combine(pkgDir, "1.pkg", "Payload"));
        AssertPostInstallOpens(Path.Combine(pkgDir, "1.pkg", "Scripts", "postinstall"), title);
    }

    [Theory]
    [MemberData(nameof(WindowsTitles))]
    [SupportedOSPlatform("windows")]
    public async Task WindowsPackageKeepsTitle(string title)
    {
        var rid = RID.Parse("win-x64");
        var testApp = TestApp.FindRustTestAppWindows(RuntimeCpu.x64);
        Assert.SkipUnless(
            VelopackRuntimeInfo.IsWindows || (testApp != null && TestApp.CanPackWindowsTarget(rid)),
            "Windows rust binaries are not available");

        using var logger = _output.BuildLoggerFor<PackTitleTests>();
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        using var _2 = TempUtil.GetTempDirectory(out var releaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var portableDir);

        Assert.NotNull(testApp);
        File.Copy(testApp, Path.Combine(packDir, "testapp.exe"));

        var options = new WindowsPackOptions {
            EntryExecutableName = "testapp.exe",
            ReleaseDir = new DirectoryInfo(releaseDir),
            PackId = PackId,
            PackVersion = "1.0.0",
            PackTitle = title,
            PackAuthors = PackAuthors,
            TargetRuntime = rid,
            PackDirectory = packDir,
            Shortcuts = "Desktop,StartMenuRoot,Startup",
            BuildMsi = VelopackRuntimeInfo.IsWindows,
        };
        await WindowsTestHelper.GetPackRunner(logger).Run(options);

        AssertNupkgManifest(releaseDir, title, "testapp.exe");

        EasyZip.ExtractZipToDirectory(logger.ToVelopackLogger(), Path.Combine(releaseDir, $"{PackId}-win-Portable.zip"), portableDir);
        Assert.True(File.Exists(Path.Combine(portableDir, title + ".exe")));
        AssertManifest(PackageManifest.ParseFromFile(Path.Combine(portableDir, "current", CoreUtil.SpecVersionFileName)), title);

        if (!VelopackRuntimeInfo.IsWindows) return;
        Assert.Equal(title, FileVersionInfo.GetVersionInfo(Path.Combine(releaseDir, $"{PackId}-win-Setup.exe")).ProductName);
        AssertMsi(Path.Combine(releaseDir, $"{PackId}-win.msi"), title);
    }

    [SupportedOSPlatform("windows")]
    private static void AssertMsi(string msiPath, string title)
    {
        using var db = new Database(msiPath);
        string GetProperty(string name) => db.ExecuteScalar($"SELECT `Value` FROM `Property` WHERE `Property` = '{name}'") as string;

        Assert.Equal(title, GetProperty("ProductName"));
        Assert.Equal(PackAuthors, GetProperty("Manufacturer"));
        Assert.Equal(title, GetProperty("RustAppTitle"));
        Assert.Equal(title + ".exe", GetProperty("RustStubFileName"));

        // Name is "short|long"
        var shortcuts = db.ExecuteStringQuery("SELECT `Name` FROM `Shortcut`");
        Assert.Equal(3, shortcuts.Count);
        Assert.All(shortcuts, n => Assert.Equal(title, n.Split('|').Last()));
        Assert.All(db.ExecuteStringQuery("SELECT `Description` FROM `Shortcut`"), d => Assert.EndsWith(title, d));

        var escapedTitle = MsiBuilder.EscapeMsiFormattedString(title);
        Assert.All(db.ExecuteStringQuery("SELECT `Target` FROM `Shortcut`"), t => Assert.Equal($"[INSTALLFOLDER]{escapedTitle}.exe", t));
        Assert.Equal(escapedTitle, db.ExecuteScalar("SELECT `Value` FROM `Registry` WHERE `Name` = 'DisplayName'") as string);
    }

    // MSIs can only be compiled on Windows, but the WiX source can be checked everywhere
    [Theory]
    [MemberData(nameof(WindowsTitles))]
    public void WixTemplateKeepsTitle(string title)
    {
        var wxs = MsiBuilder.GenerateWixTemplate(
            new MsiTemplateData {
                WixId = "id",
                AppId = PackId,
                AppTitle = title,
                AppPublisher = PackAuthors,
                AppVersion = "1.0.0",
                AppMsiVersion = "1.0.0.0",
                StubFileName = title + ".exe",
                MainExeFileName = "app.exe",
                SourceDirectoryPath = "src",
                RustNativeModulePath = "rust.dll",
                UpgradeCodeGuid = Guid.Empty.ToString(),
                ComponentGenerationSeedGuid = Guid.Empty.ToString(),
                DesktopShortcut = true,
            });

        // a single $ can start a preprocessor variable, $$ is a literal $
        Assert.DoesNotContain("$", wxs.Replace("$$", ""));

        var ns = XNamespace.Get("http://wixtoolset.org/schemas/v4/wxs");
        var package = XDocument.Parse(wxs.Replace("$$", "$")).Root!.Element(ns + "Package")!;
        Assert.Equal(title, package.Attribute("Name")!.Value);
        Assert.Equal(PackAuthors, package.Attribute("Manufacturer")!.Value);
        Assert.Equal(title, package.Descendants(ns + "Shortcut").Single().Attribute("Name")!.Value);
        Assert.Equal(title, package.Elements(ns + "Property").Single(p => p.Attribute("Id")!.Value == "RustAppTitle").Attribute("Value")!.Value);
    }

    [Theory]
    [InlineData("a/b")]
    [InlineData(@"a\b")]
    [InlineData("a: b")]
    [InlineData("a*")]
    [InlineData("a?")]
    [InlineData("\"a\"")]
    [InlineData("a < b")]
    [InlineData("a > b")]
    [InlineData("a|b")]
    [InlineData("a\nb")]
    public void WindowsRejectsTitleWhichIsNotAFileName(string title)
    {
        var validator = new WindowsPackOptionsValidator();
        bool IsRejected(WindowsPackOptions options)
            => validator.Validate(options).Errors.Any(e => e.PropertyName == nameof(WindowsPackOptions.PackTitle));

        Assert.True(IsRejected(new WindowsPackOptions { PackTitle = title }));
        Assert.True(IsRejected(new WindowsPackOptions { PackTitle = title, NoStub = true, BuildMsi = true }));

        // no file in the package is named after the title
        Assert.False(IsRejected(new WindowsPackOptions { PackTitle = title, NoStub = true }));
    }

    private static BasicConsole GetConsole(ILogger logger) => new(logger, new VelopackDefaults(false));

    private static void AssertNupkgManifest(string releaseDir, string title, string mainExe)
    {
        var nupkg = Directory.EnumerateFiles(releaseDir, "*-full.nupkg").Single();
        AssertManifest(new ZipPackage(nupkg), title);

        using var zip = System.IO.Compression.ZipFile.OpenRead(nupkg);
        using var nuspec = zip.Entries.Single(e => e.FullName.EndsWith(".nuspec")).Open();
        Assert.Equal(mainExe, XDocument.Load(nuspec).Descendants().Single(e => e.Name.LocalName == "mainExe").Value);
    }

    private static void AssertManifest(PackageManifest manifest, string title)
    {
        Assert.Equal(PackId, manifest.Id);
        Assert.Equal(title, manifest.Title);
        Assert.Equal(title, manifest.Description);
        Assert.Equal(PackAuthors, manifest.Authors.Single());
    }

    private static string ReadDesktopEntry(string[] lines, string key)
    {
        var value = lines.Single(l => l.StartsWith(key + "="))[(key.Length + 1)..];
        return System.Text.RegularExpressions.Regex.Replace(value, @"\\(.)", m => m.Groups[1].Value switch {
            "s" => " ",
            "n" => "\n",
            "r" => "\r",
            "t" => "\t",
            "\\" => "\\",
            _ => throw new FormatException($"Invalid escape sequence '{m.Value}' in {key}={value}"),
        });
    }

    private static string ReadPlistString(string path, string key)
    {
        using var reader = XmlReader.Create(path, new XmlReaderSettings { DtdProcessing = DtdProcessing.Ignore });
        return XDocument.Load(reader).Descendants("key").Single(k => k.Value == key).ElementsAfterSelf().First().Value;
    }

    /// <summary>
    /// Runs a .pkg postinstall script like the macOS installer does, with stubs for sudo and open,
    /// and checks that it opens the bundle and that nothing in the title was executed.
    /// </summary>
    private static void AssertPostInstallOpens(string script, string title)
    {
        using var _1 = TempUtil.GetTempDirectory(out var bin);
        using var _2 = TempUtil.GetTempDirectory(out var home);

        void WriteStub(string name, string body)
        {
            var path = Path.Combine(bin, name);
            File.WriteAllText(path, "#!/bin/sh\n" + body + "\n");
            Chmod.ChmodFileAsExecutable(path);
        }

        WriteStub("sudo", "shift 2\nexec \"$@\""); // sudo -u "$USER" command...
        WriteStub("open", "printf '%s|' \"$VELOPACK_FIRSTRUN\" \"$@\" > \"$HOME/opened\"");

        var env = new Dictionary<string, string> {
            ["PATH"] = bin + ":" + Environment.GetEnvironmentVariable("PATH"),
            ["HOME"] = home,
        };
        Exe.InvokeAndThrowIfNonZero("/bin/sh", [script, "/tmp/setup.pkg", "/Applications", "/", "/"], home, env);

        Assert.Equal($"1|/Applications/{title}.app/|", File.ReadAllText(Path.Combine(home, "opened")));
        Assert.Equal(["opened"], Directory.EnumerateFileSystemEntries(home).Select(Path.GetFileName));
    }
}

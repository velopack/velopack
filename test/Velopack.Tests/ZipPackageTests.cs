using System.IO.Compression;
using System.IO.Packaging;
using Velopack.Core;
using Velopack.Logging;
using Velopack.NuGet;
using Velopack.Tests.TestHelpers;
using Velopack.Util;
using ZipPackage = Velopack.NuGet.ZipPackage;

namespace Velopack.Tests;

public class ZipPackageTests
{
    private readonly ITestOutputHelper _output;
    public ZipPackageTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public void EazyZipPreservesSymlinks()
    {
        using var logger = _output.BuildLoggerFor<ZipPackageTests>();

        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        using var _2 = TempUtil.GetTempDirectory(out var zipDir);

        var actual = Path.Combine(tempDir, "actual");
        var actualFile = Path.Combine(actual, "file.txt");

        var other = Path.Combine(tempDir, "other");
        var symlink = Path.Combine(other, "syml");
        var symfile = Path.Combine(other, "sym.txt");
        var zipFile = Path.Combine(zipDir, "test.zip");

        Directory.CreateDirectory(actual);
        Directory.CreateDirectory(other);
        File.WriteAllText(actualFile, "hello");
        SymbolicLink.Create(symlink, actual);
        SymbolicLink.Create(symfile, actualFile);

        EasyZip.CreateZipFromDirectoryAsync(logger.ToVelopackLogger(), zipFile, tempDir).GetAwaiterResult();
        using var zip = ZipFile.OpenRead(zipFile);
        string Read(string name) => new StreamReader(zip.GetEntry(name)!.Open()).ReadToEnd();
        Assert.Equal(3, zip.Entries.Count);
        Assert.Equal("hello", Read("actual/file.txt"));
        Assert.Equal("../actual/", Read("other/syml.__symlink"));
        Assert.Equal("../actual/file.txt", Read("other/sym.txt.__symlink"));
    }

    [Fact]
    public async Task LinkThatLeadsOutOfTheDirectoryIsNotZipped()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Creating symbolic links needs a privilege on Windows");
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var root = Directory.CreateDirectory(Path.Combine(dir, "root")).FullName;
        Directory.CreateDirectory(Path.Combine(root, "sub"));
        File.WriteAllText(Path.Combine(root, "file"), "hello");
        File.WriteAllText(Path.Combine(dir, "outside"), "hello");
        var link = Path.Combine(root, "sub", "link");
        var logger = NullVelopackLogger.Instance;

        // "../sub/../file" is inside, but the text does not say so when "sub" is a link
        foreach (var target in new[] { "../../outside", Path.Combine(dir, "outside"), "../../root/file", "../sub/../file" }) {
            File.CreateSymbolicLink(link, target);
            var ex = await Assert.ThrowsAsync<IOException>(() => EasyZip.CreateZipFromDirectoryAsync(logger, Path.Combine(dir, "zip"), root));
            Assert.Contains("'sub/link'", ex.Message);
            File.Delete(link);
        }

        File.CreateSymbolicLink(link, "../file");
        await EasyZip.CreateZipFromDirectoryAsync(logger, Path.Combine(dir, "zip"), root);
    }

    [Fact]
    public void UpdaterIsTheOneAtItsPlaceInThePackage()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var file = Path.Combine(dir, "test.nupkg");
        using (var zip = ZipFile.Open(file, ZipArchiveMode.Create)) {
            foreach (var name in new[] { "tools/Squirrel.exe", "lib/app/NotSquirrel.exe", "lib/app/Squirrel.exe" }) {
                using var writer = new StreamWriter(zip.CreateEntry(name).Open());
                writer.Write(name);
            }

            using var manifest = new StreamWriter(zip.CreateEntry("App.nuspec").Open());
            manifest.Write("<package><metadata><id>App</id><version>1.0.0</version></metadata></package>");
        }

        Assert.Equal("lib/app/Squirrel.exe"u8.ToArray(), new ZipPackage(file, loadUpdateExe: true).UpdateExeBytes);
    }

    [Fact]
    public void HasSameFilesAndDependenciesAsPackaging()
    {
        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        var inputPackage = PathHelper.GetFixture("slack-1.1.8-full.nupkg");
        var copyPackage = Path.Combine(tempDir, "slack-1.1.8-full.nupkg");
        File.Copy(inputPackage, copyPackage);

        var zp = new ZipPackage(inputPackage);
        var zipf = zp.Files.OrderBy(f => f.Path).ToArray();
        var zipfLib = zp.Files.Where(f => f.IsLibFile()).OrderBy(f => f.Path).ToArray();

        using Package package = Package.Open(copyPackage);
        var packaging = GetFiles(package).OrderBy(f => f.Path).ToArray();
        var packagingLib = GetLibFiles(package).OrderBy(f => f.Path).ToArray();

        //for (int i = 0; i < zipf.Length; i++) {
        //    if (zipf[i] != packagingLib[i])
        //        throw new Exception();
        //}

        Assert.Equal(packaging, zipf);
        Assert.Equal(packagingLib, zipfLib);
    }

    [Fact]
    public void ParsesNuspecCorrectly()
    {
        var inputPackage = PathHelper.GetFixture("FullNuspec.1.0.0.nupkg");
        var zp = new ZipPackage(inputPackage);

        var dyn = ExposedObject.From(zp);

        Assert.Equal("FullNuspec", zp.Id);
        Assert.Equal(SemanticVersion.Parse("1.0.0"), zp.Version);
        Assert.Equal(new[] { "Anaïs Betts", "Caelan Sayler" }, dyn.Authors);
        Assert.Equal(new Uri("https://github.com/clowd/Clowd.Squirrel"), zp.ProjectUrl);
        Assert.Equal(new Uri("https://user-images.githubusercontent.com/1287295/131249078-9e131e51-0b66-4dc7-8c0a-99cbea6bcf80.png"), zp.IconUrl);
        Assert.Equal("A test description", dyn.Description);
        Assert.Equal("A summary", dyn.Summary);
        Assert.Equal("release notes\nwith multiple lines", zp.ReleaseNotes);
        Assert.Equal("Copyright ©", dyn.Copyright);
        Assert.Equal("en-US", zp.Language);
        Assert.Equal("Squirrel for Windows", dyn.Title);
    }

    IEnumerable<ZipPackageFile> GetLibFiles(Package package)
    {
        return GetFiles(package, NugetUtil.LibDirectory);
    }

    IEnumerable<ZipPackageFile> GetFiles(Package package, string directory)
    {
        string folderPrefix = directory + Path.DirectorySeparatorChar;
        return GetFiles(package).Where(file => file.Path.StartsWith(folderPrefix, StringComparison.OrdinalIgnoreCase));
    }

    List<ZipPackageFile> GetFiles(Package package)
    {
        return (from part in package.GetParts()
                where IsPackageFile(part)
                select new ZipPackageFile(part.Uri)).ToList();
    }

    bool IsPackageFile(PackagePart part)
    {
        string path = NugetUtil.GetPath(part.Uri);
        string directory = Path.GetDirectoryName(path);
        string[] ExcludePaths = new[] { "_rels", "package" };
        return !ExcludePaths.Any(p => directory.StartsWith(p, StringComparison.OrdinalIgnoreCase)) && !IsManifest(path);
    }

    bool IsManifest(string p)
    {
        return Path.GetExtension(p).Equals(NugetUtil.ManifestExtension, StringComparison.OrdinalIgnoreCase);
    }
}

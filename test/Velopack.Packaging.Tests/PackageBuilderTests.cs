using Velopack.Core;
using Velopack.Packaging.Windows.Commands;
using Velopack.Util;

namespace Velopack.Packaging.Tests;

public class PackageBuilderTests
{
    private readonly ITestOutputHelper _output;

    public PackageBuilderTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public async Task MainExecutableMustBeInThePackDir()
    {
        using var logger = _output.BuildLoggerFor<PackageBuilderTests>();
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        File.WriteAllText(Path.Combine(dir, "app.exe"), "");
        var options = new WindowsPackOptions {
            ReleaseDir = new DirectoryInfo(Path.Combine(dir, "releases")),
            PackId = "TestApp",
            PackVersion = "1.0.0",
            PackDirectory = Directory.CreateDirectory(Path.Combine(dir, "app")).FullName,
            EntryExecutableName = "../app.exe",
        };

        var ex = await Assert.ThrowsAsync<UserInfoException>(() => new TestPackageBuilder(logger).Run(options));
        Assert.Contains("Could not find main application executable", ex.Message);
    }
}

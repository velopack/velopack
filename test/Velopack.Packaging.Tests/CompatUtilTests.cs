using Neovolve.Logging.Xunit;
using Velopack.Core;
using Velopack.Packaging.Exceptions;
using Velopack.Packaging.Windows;
using Velopack.Util;
using Velopack.Vpk;
using Velopack.TestCommon;
using Velopack.Vpk.Logging;

namespace Velopack.Packaging.Tests;

public class CompatUtilTests
{
    private readonly ITestOutputHelper _output;

    public CompatUtilTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private ICacheLogger<CompatUtilTests> GetCompat(out CompatUtil compat)
    {
        var logger = _output.BuildLoggerFor<CompatUtilTests>();
        compat = new CompatUtil(logger, new BasicConsole(logger, new VelopackDefaults(true)));
        return logger;
    }

    [Theory]
    [InlineData("SYNC_MAIN", false)]
    [InlineData("ASYNC_TASK_MAIN", false)]
    [InlineData("ASYNC_TASK_INT_MAIN", false)]
    [InlineData("SYNC_MAIN_CALLING_ASYNC_HELPER", true)]
    [InlineData("ASYNC_MAIN_WITH_UNRELATED_RUN", true)]
    public void PublishEntryPoint(string entryPoint, bool expectWarning)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var sample = PathHelper.GetTestRootPath("TestApp");
        TestApp.WithPublishLock(() => Exe.InvokeAndThrowIfNonZero(
            "dotnet",
            ["publish", "--no-self-contained", "-r", "win-x64", "-o", dir,
                $"-p:TestEntryPoint={entryPoint}"],
            sample));

        compat.VerifyVelopackApp(Path.Combine(dir, "TestApp.exe"));

        var entry = Assert.Single(logger.Entries);
        Assert.Equal(expectWarning ? LogLevel.Warning : LogLevel.Information, entry.LogLevel);
        Assert.Contains("VelopackApp.Run()", entry.Message);
        if (!expectWarning) {
            Assert.Contains("Program::Main()", entry.Message);
        }
    }

    [Fact]
    public void NonDotnetBinaryPasses()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        Assert.Null(compat.Verify(PathHelper.GetRustAsset("testapp.exe")));
    }

    [Fact]
    public void PublishSingleFilePasses()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var sample = PathHelper.GetAvaloniaSample();
        TestApp.WithPublishLock(() => Exe.InvokeAndThrowIfNonZero(
            "dotnet",
            [ "publish", "--no-self-contained", "-r", "win-x64", "-o", dir,
                "-p:UseLocalVelopack=true", "-p:PublishSingleFile=true" ],
            sample));

        var path = Path.Combine(dir, "VelopackCSharpAvalonia.exe");
        Assert.Equal(VelopackRuntimeInfo.VelopackProductVersion, compat.Verify(path));

        var newPath = Path.Combine(dir, "VelopackCSharpAvalonia-asd2.exe");
        File.Move(path, newPath);
        Assert.Equal(VelopackRuntimeInfo.VelopackProductVersion, compat.Verify(newPath));
    }

    [Fact]
    public void PublishDotnet6Passes()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var sample = PathHelper.GetAvaloniaSample();
        TestApp.WithPublishLock(() => Exe.InvokeAndThrowIfNonZero(
            "dotnet",
            [ "publish", "--no-self-contained", "-r", "win-x64", "-o", dir,
                "-p:UseLocalVelopack=true" ],
            sample));

        var path = Path.Combine(dir, "VelopackCSharpAvalonia.exe");
        Assert.Equal(VelopackRuntimeInfo.VelopackProductVersion, compat.Verify(path));

        var newPath = Path.Combine(dir, "VelopackCSharpAvalonia-asd2.exe");
        File.Move(path, newPath);
        Assert.Equal(VelopackRuntimeInfo.VelopackProductVersion, compat.Verify(newPath));
    }

    [Fact]
    public void PublishNet48Passes()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var sample = PathHelper.GetWpfSample();
        TestApp.WithPublishLock(() => Exe.InvokeAndThrowIfNonZero(
            "dotnet",
            ["publish", "-o", dir],
            sample));

        var path = Path.Combine(dir, "VelopackCSharpWpf.exe");
        Assert.NotNull(compat.Verify(path));
        //We do not expect to see the warning about VelopackApp.Run() not being at the start of the main method
        Assert.DoesNotContain(logger.Entries, logEntry =>
            logEntry.LogLevel == LogLevel.Warning &&
            logEntry.Message.Contains("VelopackApp.Run()")
        );
        
        var newPath = Path.Combine(dir, "VelopackCSharpWpf-asd2.exe");
        File.Move(path, newPath);
        Assert.NotNull(compat.Verify(newPath));
    }

    [Fact]
    public void UnawareDotnetAppFails()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var sample = PathHelper.GetTestRootPath("TestApp");
        TestApp.WithPublishLock(() => Exe.InvokeAndThrowIfNonZero(
            "dotnet",
            [ "publish", "--no-self-contained", "-r", "win-x64", "-o", dir,
                "-p:NoVelopackApp=true" ],
            sample));

        var path = Path.Combine(dir, "TestApp.exe");
        Assert.Throws<UserInfoException>(() => compat.Verify(path));
    }

    [Fact]
    public void PublishAsyncMainPasses()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");
        using var logger = GetCompat(out var compat);
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var sample = PathHelper.GetTestRootPath("TestApp");
        TestApp.WithPublishLock(() => Exe.InvokeAndThrowIfNonZero(
            "dotnet",
            [ "publish", "--no-self-contained", "-r", "win-x64", "-o", dir,
                "-p:UseAsyncMain=true" ],
            sample));

        var path = Path.Combine(dir, "TestApp.exe");
        Assert.NotNull(compat.Verify(path));

        var newPath = Path.Combine(dir, "CSharpWpf-asd2.exe");
        File.Move(path, newPath);
        Assert.NotNull(compat.Verify(newPath));

        var entries = logger.Entries.Where(e => e.Message.Contains("VelopackApp")).ToArray();
        Assert.Equal(2, entries.Length);
        Assert.All(entries, e => {
            Assert.Equal(LogLevel.Information, e.LogLevel);
            Assert.Contains("Program::<Main>$(System.String[])", e.Message);
        });
    }
}

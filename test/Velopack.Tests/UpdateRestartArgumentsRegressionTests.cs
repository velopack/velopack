using Velopack.Locators;
using Velopack.Sources;
using Velopack.Util;

namespace Velopack.Tests;

public class UpdateRestartArgumentsRegressionTests
{
    [Fact]
    public void WaitForExitPassesPackagePidAndRestartArgumentsWithoutExiting()
    {
        using var temp = TempUtil.GetTempDirectory(out var root);
        var fixture = new Fixture(root);
        var manager = new UpdateManager(new SimpleFileSource(new DirectoryInfo(root)), locator: fixture.Locator);
        string[] restartArgs = ["with spaces", "--application-option", "日本語", ""];

        manager.WaitExitThenApplyUpdates(fixture.Asset, silent: true, restart: true, restartArgs: restartArgs);

        var call = Assert.Single(fixture.Process.Calls);
        Assert.Equal(fixture.UpdatePath, call.Executable);
        Assert.Equal(root, call.WorkingDirectory);
        Assert.False(call.ShowWindow);
        Assert.Equal(
            ["--silent", "apply", "--package", fixture.PackagePath, "--waitPid", "4242",
                "--rootDir", root, "--packageDir", fixture.PackagesDir, "--",
                "with spaces", "--application-option", "日本語", ""],
            call.Arguments);
        Assert.Empty(fixture.Process.Exits);
    }

    [Fact]
    public void ApplyAndRestartLaunchesBeforeExitingAndPreservesRestartArguments()
    {
        using var temp = TempUtil.GetTempDirectory(out var root);
        var fixture = new Fixture(root);
        var manager = new UpdateManager(new SimpleFileSource(new DirectoryInfo(root)), locator: fixture.Locator);

        manager.ApplyUpdatesAndRestart(fixture.Asset, ["restart argument"]);

        var call = Assert.Single(fixture.Process.Calls);
        Assert.Equal(
            ["apply", "--package", fixture.PackagePath, "--waitPid", "4242",
                "--rootDir", root, "--packageDir", fixture.PackagesDir, "--", "restart argument"],
            call.Arguments);
        Assert.Equal(["start", "exit:0"], fixture.Process.Events);
        Assert.Equal([0], fixture.Process.Exits);
    }

    [Fact]
    public void NoRestartUsesPendingPackageAndDoesNotForwardApplicationArguments()
    {
        using var temp = TempUtil.GetTempDirectory(out var root);
        var fixture = new Fixture(root);
        var manager = new UpdateManager(new SimpleFileSource(new DirectoryInfo(root)), locator: fixture.Locator);

        manager.WaitExitThenApplyUpdates(null, silent: false, restart: false, restartArgs: ["ignored"]);

        var call = Assert.Single(fixture.Process.Calls);
        Assert.Equal(
            ["apply", "--package", fixture.PackagePath, "--waitPid", "4242", "--norestart",
                "--rootDir", root, "--packageDir", fixture.PackagesDir],
            call.Arguments);
        Assert.Empty(fixture.Process.Exits);
    }

    private sealed class Fixture
    {
        public string PackagesDir { get; }
        public string PackagePath { get; }
        public string UpdatePath { get; }
        public VelopackAsset Asset { get; }
        public FakeProcess Process { get; } = new();
        public FakeLocator Locator { get; }

        public Fixture(string root)
        {
            PackagesDir = Path.Combine(root, "packages");
            Directory.CreateDirectory(PackagesDir);
            PackagePath = Path.Combine(PackagesDir, "TestApp-2.0.0-full.nupkg");
            UpdatePath = Path.Combine(root, "Update.exe");
            File.WriteAllBytes(PackagePath, [1]);
            File.WriteAllBytes(UpdatePath, [2]);
            Asset = new VelopackAsset {
                PackageId = "TestApp",
                Version = SemanticVersion.Parse("2.0.0"),
                Type = VelopackAssetType.Full,
                FileName = Path.GetFileName(PackagePath),
            };
            Locator = new FakeLocator(root, PackagesDir, UpdatePath, Asset, Process);
        }
    }

    private sealed class FakeLocator(
        string root,
        string packagesDir,
        string updatePath,
        VelopackAsset asset,
        FakeProcess process)
        : TestVelopackLocator("TestApp", "1.0.0", packagesDir,
            appDir: Path.Combine(root, "current"), rootDir: root, updateExe: updatePath, localPackage: asset)
    {
        public override IProcessImpl Process => process;
    }

    private sealed record Invocation(string Executable, string[] Arguments, string WorkingDirectory, bool ShowWindow);

    private sealed class FakeProcess : IProcessImpl
    {
        public List<Invocation> Calls { get; } = [];
        public List<int> Exits { get; } = [];
        public List<string> Events { get; } = [];

        public string GetCurrentProcessPath() => throw new NotSupportedException();
        public uint GetCurrentProcessId() => 4242;

        public void StartProcess(string exePath, IEnumerable<string> args, string workDir, bool showWindow)
        {
            Calls.Add(new Invocation(exePath, args.ToArray(), workDir, showWindow));
            Events.Add("start");
        }

        public void Exit(int exitCode)
        {
            Exits.Add(exitCode);
            Events.Add($"exit:{exitCode}");
        }
    }
}

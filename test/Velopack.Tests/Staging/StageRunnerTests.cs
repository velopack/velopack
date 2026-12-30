#nullable enable
using System.Diagnostics;
using Velopack.Core;
using Velopack.Logging;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack.Tests.Staging;

public class StageRunnerTests
{
    private readonly ITestOutputHelper _output;

    public StageRunnerTests(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary> Runs a script instead of the updater. It does not read its input. </summary>
    private async Task<StageResult> RunAsync(string[] lines, Action<int>? progress = null, CancellationToken cancelToken = default)
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var isWindows = VelopackRuntimeInfo.IsWindows;
        var script = Path.Combine(dir, isWindows ? "stage.cmd" : "stage.sh");
        File.WriteAllLines(script, isWindows ? lines.Prepend("@echo off") : lines);
        // more than fits into the pipe
        var asset = new VelopackAsset { Version = new SemanticVersion(1, 0, 0), NotesMarkdown = new string('x', 200_000) };
        return await StageRunner.RunAsync(
            _output.BuildLoggerFor<StageRunnerTests>().ToVelopackLogger(),
            isWindows ? Environment.GetEnvironmentVariable("ComSpec")! : "/bin/sh",
            isWindows ? ["/c", script] : [script],
            asset,
            progress ?? (_ => { }),
            cancelToken);
    }

    [Fact]
    public async Task ReadsOnlyTheLinesForTheLibrary()
    {
        var progress = new List<int>();
        var result = await RunAsync([
            "echo [INFO] a log line comes first",
            "echo VPK:STAGE 1",
            "echo VPK:AREA /a folder/.velopack-0",
            "echo [INFO] not VPK:ERROR at the start",
            "echo VPK:PROGRESS 40",
            "echo VPK:LATER 1 2 3",
            "echo VPK:NEED 4294967296 2097152",
            "echo VPK:NEED 7 8",
            "exit 3",
        ], progress.Add);

        Assert.True(result.IsSupported);
        Assert.Equal(3, result.ExitCode);
        Assert.Equal("/a folder/.velopack-0", result.Dir);
        Assert.Equal([40], progress);
        Assert.Equal([(4294967296, 2097152), (7, 8)], result.Needs.Select(range => (range.Offset, range.Length)));
        Assert.False(result.NeedsPackage);
        Assert.Null(result.Error);
    }

    [Fact]
    public async Task ReadsWhyItFailed()
    {
        var result = await RunAsync(["echo VPK:STAGE 1", "echo VPK:NEED-PACKAGE", "echo VPK:ERROR The disk is full.", "exit 4"]);
        Assert.True(result.IsSupported);
        Assert.True(result.NeedsPackage);
        Assert.Equal(4, result.ExitCode);
        Assert.Equal("The disk is full.", result.Error);
    }

    [Theory]
    [InlineData("echo No known subcommand was used.")]
    [InlineData("echo VPK:STAGE 2")]
    [InlineData("echo VPK:PROGRESS 10")]
    public async Task AnotherUpdaterDoesNotHaveTheCommand(string line)
    {
        var result = await RunAsync([line, "exit 1"]);
        Assert.False(result.IsSupported);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task UpdaterIsStoppedWhenTheCallerCancelsOrFails(bool cancel)
    {
        using var cts = new CancellationTokenSource();
        var clock = Stopwatch.StartNew();
        // the script itself waits, because only it is stopped
        string[] wait = VelopackRuntimeInfo.IsWindows ? [":wait", "goto wait"] : ["while :; do :; done"];
        var run = RunAsync(
            ["echo VPK:STAGE 1", "echo VPK:PROGRESS 1", .. wait],
            _ => {
                if (!cancel) throw new InvalidOperationException();
                cts.Cancel();
            },
            cts.Token);
        if (cancel) {
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => run);
        } else {
            await Assert.ThrowsAsync<InvalidOperationException>(() => run);
        }

        Assert.True(clock.Elapsed < TimeSpan.FromSeconds(30));
    }
}

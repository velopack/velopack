#nullable enable
using Velopack.TestCommon;

namespace Velopack.Pack.Tests;

/// <summary>
/// Updates of an installed app from a folder with releases, on every OS and for each kind of app: C# and Rust, and on
/// Windows also .NET Framework.
/// </summary>
[Collection(Collection)]
public class UpdateE2ETests(ITestOutputHelper output)
{
    [Theory]
    [InlineData(InstalledTestApp.CSharp)]
    [InlineData(InstalledTestApp.CSharpNet48)]
    [InlineData(InstalledTestApp.Rust)]
    public void AppIsUpdatedToAnyVersionByRanges(string variant)
    {
        using var logger = output.BuildLoggerFor<UpdateE2ETests>();
        using var app = CreateApp(variant, logger);
        app.Install();
        app.AssertInstalled("1.0.0");
        app.Publish(["1.0.0"]);
        Assert.Equal("no updates", app.Run("check", app.FeedDir));
        Assert.Equal("not pending restart", app.Run(["apply", app.FeedDir], exitCode: null));

        // a version is skipped
        app.Publish(["1.0.0", "2.0.0", "3.0.0"]);
        app.Update("3.0.0");
        AssertHooksRan(app, variant);
        if (OperatingSystem.IsLinux() && variant == InstalledTestApp.CSharp) {
            // the library and the updater have one log
            Assert.Contains("[lib-csharp:", TestHelper.ReadAllTextShared(TestHelper.GetUpdaterLogPath(app.Id)));
        }

        // the last release was taken back
        app.Publish(["1.0.0", "2.0.0"]);
        Assert.Equal("no updates", app.Run("check", app.FeedDir));
        app.Update("2.0.0", InstalledTestApp.DefaultChannel);

        // the other channel is the one of the app from then on
        app.PublishTo("beta", "2.5.0");
        app.Update("2.5.0", "beta");
        app.Publish(["3.0.0"]);
        Assert.Equal("no updates", app.Run("check", app.FeedDir));

        app.AssertNothingLeft();
    }

    /// <summary> The updater of Windows runs hooks of the app before and after an update, and then starts it again. </summary>
    private static void AssertHooksRan(InstalledTestApp app, string variant)
    {
        if (!OperatingSystem.IsWindows()) return;
        TestHelper.WaitUntil(() => {
            if (variant == InstalledTestApp.Rust) {
                // it writes to the folder that it runs in, so only what the new version wrote is still there
                Assert.Contains("--veloapp-updated 3.0.0", TestHelper.ReadAllTextShared(Path.Combine(app.ContentDir, "args.txt")));
            } else {
                Assert.Equal(
                    [
                        "OnAfterInstallFastCallback: --veloapp-install 1.0.0",
                        "OnBeforeUpdateFastCallback: --veloapp-obsolete 1.0.0",
                        "OnAfterUpdateFastCallback: --veloapp-updated 3.0.0",
                    ],
                    File.ReadAllLines(Path.Combine(app.Root, "args.txt")));
                Assert.Equal("OnRestarted: 3.0.0,test,args !!", File.ReadAllText(Path.Combine(app.Root, "restarted")).Trim());
            }
        });
    }

    [Theory]
    [InlineData(InstalledTestApp.CSharp)]
    [InlineData(InstalledTestApp.Rust)]
    public void StartOfTheAppAppliesThePreparedUpdate(string variant)
    {
        using var logger = output.BuildLoggerFor<UpdateE2ETests>();
        using var app = CreateApp(variant, logger);
        app.Install();
        app.Publish(["2.0.0"]);
        app.Run("download", app.FeedDir);
        app.AssertPrepared();

        app.Run(["--autoupdate"], exitCode: null);
        app.AssertUpdatedTo("2.0.0");
        app.AssertNothingLeft();
    }

    /// <summary>
    /// While one process of the app downloads an update, another cannot download, a sweep deletes nothing, and the update
    /// that is ready is applied as soon as the download has ended. The next download goes on from what the first one had.
    /// </summary>
    [Theory]
    [InlineData(InstalledTestApp.CSharp)]
    [InlineData(InstalledTestApp.Rust)]
    public void OtherProcessesWaitForTheOneThatDownloads(string variant)
    {
        using var logger = output.BuildLoggerFor<UpdateE2ETests>();
        using var app = CreateApp(variant, logger);
        app.Install();
        app.Publish(["2.0.0"]);
        app.Run("download", app.FeedDir);
        var ready = app.AssertPrepared();

        app.Publish(["3.0.0"]);
        using var server = new StaticFileServer(app.FeedDir, logger);
        bool isStalled = true;
        // the first range is the index of the package
        server.Faults.AddRule((_, n) => isStalled && n > 1 ? Fault.Stall(TimeSpan.FromMinutes(5)) : null);
        using (var download = app.Start("download", server.BaseUrl)) {
            try {
                TestHelper.WaitUntil(() => Assert.True(server.Faults.Applied > 0), timeoutMs: 60_000);

                Assert.Contains("lock", app.RunFull(["download", server.BaseUrl], exitCode: null), StringComparison.OrdinalIgnoreCase);

                var started = DateTime.UtcNow;
                app.RunForTheFirstTime();
                TestHelper.WaitUntil(() => Assert.True(TestHelper.GetTimeOfLastSweep() >= started));
                Assert.Equal(2, Directory.GetDirectories(app.InstallDir, ".velopack-*").Length);
                Assert.Equal(2, TestHelper.GetUpdateRecords(app.Id).Length);

                // started without a log of its output, which the waiting updater would keep open on Windows
                using (var apply = app.Start("apply", app.FeedDir)) {
                    apply.WaitForExit();
                    Assert.Equal(0, apply.ExitCode);
                }

                // time enough for an updater that does not wait
                Thread.Sleep(5000);
                Assert.True(Directory.Exists(ready));
            } finally {
                download.Kill(entireProcessTree: true);
            }
        }

        TestHelper.WaitUntil(() => Assert.False(Directory.Exists(ready)), timeoutMs: 60_000);
        app.AssertInstalled("2.0.0");

        isStalled = false;
        app.Run("download", server.BaseUrl);
        var index = app.GetAsset("3.0.0").ChunkIndexOffset;
        Assert.Single(server.Requests, request => request.Range?.StartsWith($"bytes={index}-") == true);
        app.Run(["apply", server.BaseUrl], exitCode: null);
        app.AssertUpdatedTo("3.0.0");
        app.AssertNothingLeft();
    }

    [Fact]
    public void AppsThatSweepAtOnceDeleteOnlyWhatNobodyNeeds()
    {
        Assert.SkipWhen(Environment.IsPrivilegedProcess, "The sweep of a privileged process leaves everything alone that is not of its own app");
        using var logger = output.BuildLoggerFor<UpdateE2ETests>();
        using var app = CreateApp(InstalledTestApp.CSharp, logger);
        using var movedApp = CreateApp(InstalledTestApp.Rust, logger);
        foreach (var each in new[] { app, movedApp }) {
            each.Install();
            each.Publish(["2.0.0"]);
            each.Run("download", each.FeedDir);
            each.AssertPrepared();
        }

        // its update was for the place where it was
        var movedFrom = movedApp.InstallDir;
        movedApp.Move();
        Parallel.Invoke(app.RunForTheFirstTime, movedApp.RunForTheFirstTime);
        TestHelper.WaitUntil(() => Assert.Empty(TestHelper.GetUpdateRecords(movedApp.Id)));
        if (Directory.Exists(movedFrom)) Assert.Empty(Directory.GetDirectories(movedFrom, ".velopack-*"));

        app.AssertPrepared();
        app.Run(["apply", app.FeedDir], exitCode: null);
        app.AssertUpdatedTo("2.0.0");
        app.AssertNothingLeft();
    }

    /// <summary> The tests that use the same apps, which therefore run one after another. </summary>
    public const string Collection = "installed test apps";

    internal static InstalledTestApp CreateApp(string variant, ILogger logger)
        => new($"UpdateTest-{variant}", variant, ["1.0.0", "2.0.0", "3.0.0"], logger);
}

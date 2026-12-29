#pragma warning disable CA1416 // Validate platform compatibility
using System.Diagnostics;
using Velopack;
using Velopack.Locators;
#if !LEGACY_VELOPACK_API
using Velopack.Logging;
#endif

#if !TEST_ENTRY_POINT
#if LEGACY_VELOPACK_API
var locator = VelopackLocator.GetDefault(null);
#else
var locator = VelopackLocator.CreateDefaultForPlatform(logger: new ConsoleVelopackLogger());
#endif

try {
    bool shouldExit = false;
    bool shouldAutoUpdate = args.Any(a => a.Equals("--autoupdate", StringComparison.OrdinalIgnoreCase));

#if USE_ASYNC_MAIN
    await Task.Delay(10).ConfigureAwait(false);
#endif

#if !NO_VELO_BUILDER
#if LEGACY_VELOPACK_API
    VelopackApp.Build()
        .SetAutoApplyOnStartup(shouldAutoUpdate)
        .WithFirstRun(
            (v) => {
                debugFile("firstrun", v.ToString(), "OnFirstRun");
                Console.WriteLine("was first run");
                shouldExit = true;
            })
        .WithRestarted(
            (v) => {
                debugFile("restarted", v.ToString() + "," + String.Join(",", args), "OnRestarted");
                Console.WriteLine("app just restarted");
                shouldExit = true;
            })
        .SetLocator(locator)
        .WithAfterInstallFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnAfterInstallFastCallback"))
        .WithBeforeUpdateFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnBeforeUpdateFastCallback"))
        .WithAfterUpdateFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnAfterUpdateFastCallback"))
        .WithBeforeUninstallFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnBeforeUninstallFastCallback"))
        .Run();
#else
    VelopackApp.Build()
        .SetAutoApplyOnStartup(shouldAutoUpdate)
        .OnFirstRun(
            (v) => {
                debugFile("firstrun", v.ToString(), "OnFirstRun");
                Console.WriteLine("was first run");
                shouldExit = true;
            })
        .OnRestarted(
            (v) => {
                debugFile("restarted", v.ToString() + "," + String.Join(",", args), "OnRestarted");
                Console.WriteLine("app just restarted");
                shouldExit = true;
            })
        .SetLocator(locator)
        .OnAfterInstallFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnAfterInstallFastCallback"))
        .OnBeforeUpdateFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnBeforeUpdateFastCallback"))
        .OnAfterUpdateFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnAfterUpdateFastCallback"))
        .OnBeforeUninstallFastCallback((v) => debugFile("args.txt", String.Join(" ", args), "OnBeforeUninstallFastCallback"))
        .Run();
#endif

    if (shouldAutoUpdate) {
        // this shouldn't be reached
        return -1;
    }

    if (shouldExit) {
        return 0;
    }
#endif

    if (args.Length == 1 && args[0] == "version") {
        Console.WriteLine(locator.CurrentlyInstalledVersion?.ToString() ?? "unknown_version");
        return 0;
    }

    if (args.Length == 1 && args[0] == "test") {
        // The test string is written to a file next to the exe at pack time (same convention as the
        // rust testapp, see src/bins/src/testapp.rs), so tests never need to recompile this app.
        var testStringFile = Path.Combine(AppContext.BaseDirectory, "test_string.txt");
        Console.WriteLine(File.Exists(testStringFile) ? File.ReadAllText(testStringFile).Trim() : "no_test_string");
        return 0;
    }

    if (args.Length is 2 or 3) {
        UpdateManager CreateManager()
        {
#if LEGACY_VELOPACK_API
            return new UpdateManager(args[1], null, null, locator);
#else
            // a third argument is the channel to update from, whose newest version can be lower than the installed one
            var options = args.Length == 3 ? new UpdateOptions { ExplicitChannel = args[2], AllowVersionDowngrade = true } : null;
            return new UpdateManager(args[1], options, locator);
#endif
        }

        if (args[0] == "check") {
            var info = CreateManager().CheckForUpdates();
            if (info == null) {
                Console.WriteLine("no updates");
                return 0;
            } else {
                Console.WriteLine("update: " + info.TargetFullRelease.Version);
                return 0;
            }
        }

        if (args[0] == "download") {
            var um = CreateManager();
            var info = um.CheckForUpdates();
            if (info == null) {
                Console.WriteLine("no updates");
                return -1;
            }

#if LEGACY_VELOPACK_API
            um.DownloadUpdates(info);
#else
            // printed so tests can assert the reported progress (it must never decrease)
            um.DownloadUpdates(info, p => Console.WriteLine("progress: " + p));
#endif
            return 0;
        }

#if !LEGACY_VELOPACK_API
        if (args[0] == "pending") {
            var pending = CreateManager().UpdatePendingRestart;
            if (pending == null) {
                Console.WriteLine("no pending");
                return 0;
            }

            var chunkIndex = String.IsNullOrEmpty(pending.ChunkIndexSHA256) ? "-" : pending.ChunkIndexSHA256;
            Console.WriteLine($"pending: {pending.Version} {pending.FileName} {chunkIndex}");
            return 0;
        }
#endif

        if (args[0] == "apply") {
            var um = CreateManager();
#if LEGACY_VELOPACK_API
            if (!um.IsUpdatePendingRestart) {
                Console.WriteLine("not pending restart");
                return -1;
            }

            Console.WriteLine("applying...");
            Velopack.UpdateExe.Apply(locator, null, false, true, ["test", "args !!"]);
#else
            // only an update to a higher version is ever pending, another one has to be named
            var update = args.Length == 3 ? um.CheckForUpdates()?.TargetFullRelease : um.UpdatePendingRestart;
            if (update == null) {
                Console.WriteLine("not pending restart");
                return -1;
            }

            Console.WriteLine("applying...");
            um.ApplyUpdatesAndRestart(update, ["test", "args !!"]);
#endif
            return 0;
        }
    }
} catch (Exception ex) {
    Console.WriteLine("exception: " + ex.ToString());
    if (Debugger.IsAttached) throw;
    return -1;
}

Console.WriteLine("Invalid args: " + String.Join(", ", args));
return -1;

static void debugFile(string name, string message, string hook)
{
    string dir;
    var appImage = Environment.GetEnvironmentVariable("APPIMAGE");
    if (!string.IsNullOrEmpty(appImage) && File.Exists(appImage)) {
        dir = Path.GetDirectoryName(appImage)!;
    } else {
        dir = Path.Combine(AppContext.BaseDirectory, "..");
    }
    var path = Path.Combine(dir, name);
    File.AppendAllText(path, $"{hook}: {message}{Environment.NewLine}");

    // Also write to temp so hook output survives MSI uninstall (which deletes the install dir)
    try {
        var resolvedDir = new DirectoryInfo(dir).Name;
        var tempDir = Path.Combine(Path.GetTempPath(), $"velopack_hooks_{resolvedDir}");
        Directory.CreateDirectory(tempDir);
        File.AppendAllText(Path.Combine(tempDir, name), $"{hook}: {message}{Environment.NewLine}");
    } catch {
        // best effort
    }
}
#endif
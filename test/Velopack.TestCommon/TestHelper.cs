#nullable enable
using System.Diagnostics;
using System.Threading;
using Velopack.Core;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack.TestCommon;

public static class TestHelper
{
    /// <summary>
    /// Repeatedly runs assertion until it stops throwing or timeoutMs elapses (the last attempt's
    /// exception propagates). Use instead of a fixed Thread.Sleep when waiting on work that happens
    /// in a separate process (e.g. update.exe applying an update) — the test continues as soon as
    /// the expected state is observable.
    /// </summary>
    public static void WaitUntil(Action assertion, int timeoutMs = 30_000, int pollDelayMs = 500)
    {
        var sw = Stopwatch.StartNew();
        while (true) {
            try {
                assertion();
                return;
            } catch when (sw.ElapsedMilliseconds < timeoutMs) {
                Thread.Sleep(pollDelayMs);
            }
        }
    }

    /// <summary> The records of the updates of an app in the directory of Velopack for this user. </summary>
    public static string[] GetUpdateRecords(string id)
    {
        var updates = new DirectoryInfo(Path.Combine(StorePaths.GetDefaultStoreDir()!, "updates"));
        if (!updates.Exists) return [];
        return updates.GetFiles("*.json").Select(file => file.FullName).Where(IsOfApp).ToArray();

        bool IsOfApp(string record)
        {
            try {
                return ReadAllTextShared(record).Contains($"\"AppId\": \"{id}\"");
            } catch (IOException) {
                // the updater of another app deleted it just now
                return false;
            }
        }
    }

    /// <summary> When an updater last removed what no app of this user needs. </summary>
    public static DateTime GetTimeOfLastSweep() => File.GetLastWriteTimeUtc(Path.Combine(StorePaths.GetDefaultStoreDir()!, "sweep.stamp"));

    /// <summary> What the libraries keep of an app in the directory of Velopack for this user. </summary>
    public static string GetAppStateDir(string id) => StorePaths.GetAppDir(StorePaths.GetDefaultStoreDir()!, id);

    /// <summary> The log of the updater of an app. </summary>
    public static string GetUpdaterLogPath(string id)
    {
        var folder = VelopackRuntimeInfo.SystemOs switch {
            RuntimeOs.Windows => StorePaths.GetDefaultStoreDir()!,
            RuntimeOs.OSX => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Library", "Logs"),
            _ => Path.GetTempPath(),
        };
        return Path.Combine(folder, $"velopack_{id}.log");
    }

    /// <summary> Where versions before 2.0 kept the packages of an app when they did not keep them in the install folder. </summary>
    public static string GetOldPackagesDir(string id) => VelopackRuntimeInfo.SystemOs switch {
        RuntimeOs.Windows => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), id, "packages"),
        RuntimeOs.OSX => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Library", "Caches", "velopack", id),
        _ => Path.Combine("/var/tmp/velopack", id),
    };

    /// <summary> Deletes what the libraries keep of an app outside of its install (best effort). </summary>
    public static void DeleteAppState(string id)
    {
        try {
            foreach (var record in GetUpdateRecords(id)) File.Delete(record);
        } catch (IOException) {
            // a sweep is at it
        }

        IoUtil.DeleteFileOrDirectoryHard(GetAppStateDir(id), throwOnFailure: false);
        IoUtil.DeleteFileOrDirectoryHard(GetOldPackagesDir(id), throwOnFailure: false);
    }

    /// <summary>
    /// Waits until the updater has applied an update: it deletes the prepared directory in <paramref name="installDir"/> when
    /// everything else is done. Nothing may be started in an install folder on Windows before that, not even to ask for the
    /// version, because the updater stops whatever runs there and has to move the files.
    /// </summary>
    public static void WaitUntilApplied(string installDir)
    {
        WaitUntil(
            () => {
                var prepared = Directory.GetDirectories(installDir, ".velopack-*");
                if (prepared.Length > 0) throw new TimeoutException($"The updater has not deleted {String.Join(", ", prepared)}.");
            },
            timeoutMs: 60_000);
    }

    private static readonly Random _random = Random.Shared;

    public static string RandomString(int length)
    {
        string chars = "abcdefghijklmnopqrstuvwxyz0123456789";
        return new string(
            [.. Enumerable.Repeat(chars, length).Select(s => s[_random.Next(s.Length)])]);
    }

    /// <summary>
    /// Reads a file's text while allowing other processes to keep it open for writing or deletion. Use for files an
    /// app or update.exe may still be writing to (e.g. velopack logs, which are opened with FileShare.ReadWrite):
    /// File.ReadAllText only shares Read, so it fails with a sharing violation while any writer holds the file.
    /// </summary>
    public static string ReadAllTextShared(string path)
    {
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }

    public static string ReadFileWithRetry(string path, ILogger logger)
    {
        return IoUtil.Retry(
            () => ReadAllTextShared(path),
            logger: logger.ToVelopackLogger(),
            retries: 10,
            retryDelay: 1000);
    }

    public static string RunImpl(ProcessStartInfo psi, ILogger logger, int? exitCode = 0)
    {
        var outputFile = PathHelper.GetTestRootPath($"run.{RandomString(8)}.log");

        try {
            var args = new string[psi.ArgumentList.Count];
            psi.ArgumentList.CopyTo(args, 0);
            new ProcessStartInfo().AppendArgumentListSafe(args, out var debug);

            ProcessStartInfo fix;
            if (VelopackRuntimeInfo.IsWindows) {
                fix = new ProcessStartInfo("cmd.exe");
                fix.CreateNoWindow = true;
                fix.WorkingDirectory = psi.WorkingDirectory;
                fix.Arguments = $"/s /c \"\"{psi.FileName}\" {debug} > \"{outputFile}\" 2>&1\"";
            } else {
                fix = new ProcessStartInfo("/bin/bash");
                fix.CreateNoWindow = true;
                fix.WorkingDirectory = psi.WorkingDirectory;
                // Use ArgumentList so .NET passes each item as a discrete argv entry
                // instead of re-tokenizing a single Arguments string.
                fix.ArgumentList.Add("-c");
                fix.ArgumentList.Add($"\"{psi.FileName}\" {debug} > \"{outputFile}\" 2>&1");
            }

            // Copy environment variables from the original PSI
            foreach (string key in psi.EnvironmentVariables.Keys) {
                fix.EnvironmentVariables[key] = psi.EnvironmentVariables[key];
            }

            Stopwatch sw = new Stopwatch();
            sw.Start();

            new ProcessStartInfo().AppendArgumentListSafe(
                [.. fix.ArgumentList], out var fixDebug);
            logger.Info($"TEST: Running {fix.FileName} {fix.Arguments}{fixDebug}");
            using var p = Process.Start(fix)!;

            var timeout = TimeSpan.FromMinutes(3);
            if (!p.WaitForExit(timeout))
                throw new TimeoutException($"Process did not exit within {timeout.TotalSeconds}s.");

            var elapsed = sw.Elapsed;
            sw.Stop();

            logger.Info($"TEST: Process exited with code {p.ExitCode} in {elapsed.TotalSeconds}s");

            using var fs = IoUtil.Retry(
                () => File.Open(outputFile, FileMode.Open, FileAccess.ReadWrite, FileShare.None),
                20,
                1000,
                logger.ToVelopackLogger());

            using var reader = new StreamReader(fs);
            var output = reader.ReadToEnd();

            if (String.IsNullOrWhiteSpace(output)) {
                logger.Warn($"TEST: Process output was empty");
            } else {
                logger.Info($"TEST: Process output: {Environment.NewLine}{output.Trim()}{Environment.NewLine}");
            }

            if (exitCode.HasValue && p.ExitCode != exitCode.Value) {
                throw new Exception($"Process exited with code {p.ExitCode} but expected {exitCode.Value}");
            }

            return String.Join(
                Environment.NewLine,
                output
                    .Split('\n')
                    .Where(l => !l.Contains("Code coverage results"))
                    .Select(l => l.Trim())
            ).Trim();
        } finally {
            try {
                File.Delete(outputFile);
            } catch { }
        }
    }

    public static string RunNoCoverage(string exe, string[] args, string workingDir, ILogger logger,
        int? exitCode = 0, IDictionary<string, string>? envVars = null)
    {
        if (!File.Exists(exe))
            throw new Exception($"File {exe} does not exist.");

        var psi = new ProcessStartInfo(exe);
        psi.WorkingDirectory = workingDir;
        psi.CreateNoWindow = true;
        psi.RedirectStandardOutput = true;
        psi.RedirectStandardError = true;
        foreach (var arg in args) psi.ArgumentList.Add(arg);

        if (envVars != null) {
            foreach (var kvp in envVars) {
                psi.EnvironmentVariables[kvp.Key] = kvp.Value;
            }
        }

        return RunImpl(psi, logger, exitCode);
    }
}

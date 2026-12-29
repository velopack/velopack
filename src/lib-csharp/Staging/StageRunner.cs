using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Logging;
using Velopack.Util;

namespace Velopack.Staging
{
    /// <summary> A part of the package that has to be downloaded. </summary>
    internal readonly struct NeededRange
    {
        public long Offset { get; }
        public int Length { get; }

        public NeededRange(long offset, int length)
        {
            Offset = offset;
            Length = length;
        }
    }

    /// <summary> What one run of the <c>stage</c> command said. </summary>
    internal sealed class StageResult
    {
        /// <summary> False when the updater does not have the command. </summary>
        public bool IsSupported { get; set; }

        /// <summary> 0: the update is ready. 3: something has to be downloaded first. 2: the package cannot be used. </summary>
        public int ExitCode { get; set; }

        /// <summary> The prepared directory of the update. </summary>
        public string? Dir { get; set; }

        /// <summary> The parts of the package to append to <c>ranges.bin</c> in <see cref="Dir"/>. </summary>
        public List<NeededRange> Needs { get; } = new();

        /// <summary> True when the whole package has to be downloaded to <c>package.nupkg</c> in <see cref="Dir"/>. </summary>
        public bool NeedsPackage { get; set; }

        public string? Error { get; set; }
    }

    /// <summary>
    /// Runs the <c>stage</c> command of the installed updater, which builds the new version of the app from what is on disk.
    /// Of its output only the lines that start with <c>VPK:</c> count, the others are its log.
    /// </summary>
    internal static class StageRunner
    {
        public static async Task<StageResult> RunAsync(IVelopackLogger log, string updateExe, IEnumerable<string> args, VelopackAsset asset,
            Action<int> progress, CancellationToken cancelToken)
        {
            var psi = new ProcessStartInfo(updateExe) {
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardInput = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8,
                StandardErrorEncoding = Encoding.UTF8,
            };
            psi.AppendArgumentListSafe(args, out var debugArgs);
            log.Debug($"Running: {updateExe} {debugArgs}");

            using var process = new Process { StartInfo = psi };
            process.ErrorDataReceived += (_, e) => {
                if (e.Data != null) log.Warn($"Updater: {e.Data}");
            };
            process.Start();
            process.BeginErrorReadLine();
            using var kill = cancelToken.Register(() => Kill(process, log));

            // at the same time as reading, because the updater writes its log before it reads the asset
            var sending = Task.Run(() => SendAsset(process, asset, log), CancellationToken.None);

            var result = new StageResult();
            try {
                await ReadLinesAsync(process.StandardOutput, result, progress, log).ConfigureAwait(false);
            } catch {
                // the callback of the app failed, and the updater must not go on without the lock of the app
                Kill(process, log);
                throw;
            }

            await sending.ConfigureAwait(false);
            result.ExitCode = await process.GetExitCodeAsync().ConfigureAwait(false);
            cancelToken.ThrowIfCancellationRequested();
            log.Debug($"The updater exited with code {result.ExitCode}.");
            return result;
        }

        private static void SendAsset(Process process, VelopackAsset asset, IVelopackLogger log)
        {
            var json = Encoding.UTF8.GetBytes(CompiledJson.SerializeVelopackAsset(asset.ToPlainAsset()));
            try {
                using var stdin = process.StandardInput.BaseStream;
                stdin.Write(json, 0, json.Length);
            } catch (IOException ex) {
                // an updater without the command ends without reading it
                log.Debug($"The updater did not read the asset ({ex.Message}).");
            }
        }

        private static async Task ReadLinesAsync(StreamReader output, StageResult result, Action<int> progress, IVelopackLogger log)
        {
            bool isFirst = true;
            while (await output.ReadLineAsync().ConfigureAwait(false) is { } line) {
                if (!line.StartsWith("VPK:", StringComparison.Ordinal)) {
                    log.Debug($"Updater: {line}");
                } else if (isFirst) {
                    isFirst = false;
                    result.IsSupported = line == "VPK:STAGE 1";
                } else {
                    ReadLine(line, result, progress);
                }
            }
        }

        private static void ReadLine(string line, StageResult result, Action<int> progress)
        {
            var space = line.IndexOf(' ');
            var name = space < 0 ? line : line.Substring(0, space);
            var value = space < 0 ? "" : line.Substring(space + 1);
            switch (name) {
            case "VPK:AREA":
                result.Dir = value;
                break;
            case "VPK:PROGRESS":
                progress(int.Parse(value, CultureInfo.InvariantCulture));
                break;
            case "VPK:NEED":
                var range = value.Split(' ');
                result.Needs.Add(new NeededRange(
                    long.Parse(range[0], CultureInfo.InvariantCulture),
                    int.Parse(range[1], CultureInfo.InvariantCulture)));
                break;
            case "VPK:NEED-PACKAGE":
                result.NeedsPackage = true;
                break;
            case "VPK:ERROR":
                result.Error = value;
                break;
            }
        }

        private static void Kill(Process process, IVelopackLogger log)
        {
            try {
                process.Kill();
            } catch (Exception ex) {
                log.Debug($"The updater could not be stopped ({ex.Message}).");
            }
        }
    }
}

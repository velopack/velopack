#pragma warning disable CS1591 // Missing XML comment for publicly visible type or member

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Diagnostics.CodeAnalysis;
using System.IO;
using System.Runtime.InteropServices;
using Velopack.Logging;
using Velopack.Util;

namespace Velopack.Locators
{
    public class DefaultProcessImpl : IProcessImpl
    {
        [DllImport("user32", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool AllowSetForegroundWindow(int dwProcessId);

        private Process? _currentProcess;
        private readonly IVelopackLogger _logger;

        public DefaultProcessImpl(IVelopackLogger logger)
        {
            _logger = logger;
        }

        public string GetCurrentProcessPath()
        {
            _currentProcess ??= Process.GetCurrentProcess();
            var fileName = _currentProcess.MainModule?.FileName ??
                           throw new InvalidOperationException(
                               $"Could not determine process path, please construct {nameof(IVelopackLocator)} manually.");
            return Path.GetFullPath(fileName);
        }

        public uint GetCurrentProcessId()
        {
            _currentProcess ??= Process.GetCurrentProcess();
            return (uint) _currentProcess.Id;
        }

        public void StartProcess(string exePath, IEnumerable<string> args, string? workDir, bool showWindow)
        {
            var psi = new ProcessStartInfo() {
                CreateNoWindow = true,
                FileName = exePath,
                // Mac Catalyst has no posix_spawn_file_actions_addchdir_np, so .NET fails Process.Start
                // with "Operation not supported" whenever a working directory is set. UpdateMac
                // changes to its own directory at startup, so it is safe to leave it unset there.
                WorkingDirectory = VelopackRuntimeInfo.IsMacCatalyst ? null : workDir,
            };

            psi.AppendArgumentListSafe(args, out var debugArgs);
            _logger.Debug($"Running: {psi.FileName} {debugArgs}");

            var p = Process.Start(psi) ?? throw new Exception("Failed to launch process.");

            _logger.Info($"Process started with ID: {p.Id}");

            if (VelopackRuntimeInfo.IsWindows) {
                try {
                    // this is an attempt to work around a bug where the restarted app fails to come to foreground.
                    if (!AllowSetForegroundWindow(p.Id))
                        _logger.LogWarning("Failed to allow Update.exe to set foreground window. (This is not generally concerning.)");
                } catch (Exception ex) {
                    _logger.LogWarning(ex, "Error occurred while trying to allow Update.exe to set foreground window.");
                }
            }

            if (p.HasExited) {
                _logger.Error($"Process {p.Id} has already exited.");
            }
        }

        public void Exit(int exitCode)
        {
            if (!VelopackRuntimeInfo.InUnitTestRunner) {
                Environment.Exit(exitCode);
            }
        }
    }
}
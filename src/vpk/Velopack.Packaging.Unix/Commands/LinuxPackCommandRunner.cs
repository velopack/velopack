using ELFSharp.ELF;
using Microsoft.Extensions.Logging;
using Velopack.Core;
using Velopack.Core.Abstractions;
using Velopack.Packaging.Compression;
using Velopack.Util;

namespace Velopack.Packaging.Unix.Commands;

public class LinuxPackCommandRunner : PackageBuilder<LinuxPackOptions, LinuxPackOptionsValidator>
{
    protected string PortablePackagePath { get; set; }

    public LinuxPackCommandRunner(ILogger logger, IFancyConsole console)
        : base(RuntimeOs.Linux, logger, console)
    {
    }

    protected override Task<string> PreprocessPackDir(Action<int> progress, string packDir)
    {
        var dir = TempDir.CreateSubdirectory("PreprocessPackDir.AppDir");
        var bin = dir.CreateSubdirectory("usr").CreateSubdirectory("bin");

        var normalizedPackDir = Options.PackDirectory.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
        if (Path.GetFileName(normalizedPackDir).EndsWith(".AppDir", StringComparison.OrdinalIgnoreCase)) {
            Log.Info("Pack directory ends with .AppDir, will skip building new one.");
            CopyFiles(new DirectoryInfo(normalizedPackDir), dir, progress, true);
        } else {
            Log.Info("Building new AppDir from pack directory contents");
            var appRunPath = Path.Combine(dir.FullName, "AppRun");

            // app icon
            var icon = Options.Icon ?? HelperFile.GetDefaultAppIcon(RuntimeOs.Linux);
            var iconFilename = Options.PackId + Path.GetExtension(icon);
            File.Copy(icon, Path.Combine(dir.FullName, iconFilename), true);
            File.Copy(icon, Path.Combine(dir.FullName, ".DirIcon"), true);

            string iconDirPath = Path.Combine(dir.FullName, "usr", "share", "icons", "hicolor", "scalable", "apps");
            Directory.CreateDirectory(iconDirPath);
            File.Copy(icon, Path.Combine(iconDirPath, iconFilename), true);

            var categories = String.IsNullOrWhiteSpace(Options.Categories)
                ? "Utility"
                : Options.Categories.TrimEnd(';');

            File.WriteAllText(
                appRunPath,
                $$"""
                    #!/bin/sh
                    if [ ! -z "$APPIMAGE" ] && [ ! -z "$APPDIR" ]; then
                        MD5=$(echo -n "file://$APPIMAGE" | md5sum | cut -d' ' -f1)
                        cp "$APPDIR/{{iconFilename}}" "$HOME/.cache/thumbnails/normal/$MD5.png" >/dev/null 2>&1
                        cp "$APPDIR/{{iconFilename}}" "$HOME/.cache/thumbnails/large/$MD5.png" >/dev/null 2>&1
                        xdg-icon-resource forceupdate >/dev/null 2>&1
                    fi
                    HERE="$(dirname "$(readlink -f "${0}")")"
                    export PATH="${HERE}"/usr/bin/:"${PATH}"
                    EXEC=$(grep -e '^Exec=.*' "${HERE}"/*.desktop | head -n 1 | cut -d "=" -f 2 | cut -d " " -f 1 | sed 's/\\s/ /g')
                    exec "${EXEC}" "$@"
                    """.Replace("\r", ""));
            Chmod.ChmodFileAsExecutable(appRunPath);

            var mainExeName = Options.EntryExecutableName ?? Options.PackId;
            var mainExePath = Path.Combine(packDir, mainExeName);
            if (!File.Exists(mainExePath))
                throw new Exception($"Could not find main executable at '{mainExePath}'. Please specify with --exeName.");

            // spaces should be represented by \s
            // https://specifications.freedesktop.org/desktop-entry-spec/desktop-entry-spec-1.0.html
            mainExeName = mainExeName.Replace(" ", "\\s");

            var desktopTitle = EscapeDesktopEntryString(GetEffectiveTitle());

            File.WriteAllText(
                Path.Combine(dir.FullName, Options.PackId + ".desktop"),
                $"""
                    [Desktop Entry]
                    Type=Application
                    Name={desktopTitle}
                    X-AppImage-Version={Options.PackVersion}
                    Comment={desktopTitle} {Options.PackVersion}
                    Icon={Options.PackId}
                    Exec={mainExeName}
                    StartupWMClass={Options.PackId}
                    Categories={categories};
                    """.Replace("\r", ""));

            // copy existing app files 
            CopyFiles(new DirectoryInfo(packDir), bin, progress, true);
        }

        Options.TargetRuntime.Architecture = Options.TargetRuntime.HasArchitecture
            ? Options.TargetRuntime.Architecture
            : GetMachineForBinary(MainExePath);

        // velopack required files
        File.WriteAllText(Path.Combine(bin.FullName, CoreUtil.SpecVersionFileName), GenerateNuspecContent());
        var updateNixPath = Path.Combine(bin.FullName, "UpdateNix");
        File.Copy(HelperFile.GetUpdatePath(Options.TargetRuntime, Log), updateNixPath, true);
        Chmod.ChmodFileAsExecutable(updateNixPath);
        progress(100);
        return Task.FromResult(dir.FullName);
    }

    // In desktop entry strings a backslash starts an escape sequence and a line break ends the value.
    // https://specifications.freedesktop.org/desktop-entry-spec/latest/value-types.html
    private static string EscapeDesktopEntryString(string value)
        => value.Replace("\\", "\\\\").Replace("\r", "\\r").Replace("\n", "\\n");

    protected override string[] GetMainExeSearchPaths(string packDirectory, string mainExeName)
    {
        return new[] {
            Path.Combine(packDirectory, mainExeName),
            Path.Combine(packDirectory, "usr", "bin", mainExeName),
        };
    }

    protected override Task CreatePortablePackage(Action<int> progress, string packDir, string outputPath)
    {
        progress(-1);
        AppImageTool.CreateLinuxAppImage(packDir, outputPath, Options.TargetRuntime.Architecture, Log, Options.Compression);
        PortablePackagePath = outputPath;
        progress(100);
        return Task.CompletedTask;
    }

    protected virtual RuntimeCpu GetMachineForBinary(string path)
    {
        var elf = ELFReader.Load(path);

        var machine = elf.Machine switch {
            Machine.AArch64 => RuntimeCpu.arm64,
            Machine.AMD64 => RuntimeCpu.x64,
            Machine.Intel386 => RuntimeCpu.x86,
            Machine.ARM => RuntimeCpu.arm,
            _ => throw new Exception($"Unsupported ELF machine type '{elf.Machine}'.")
        };

        return machine;
    }

    protected override Task CreateReleasePackage(Action<int> progress, string packDir, string outputPath)
    {
        var dir = TempDir.CreateSubdirectory("CreateReleasePackage.Linux");
        File.Copy(PortablePackagePath, Path.Combine(dir.FullName, Options.PackId + ".AppImage"), true);
        return base.CreateReleasePackage(progress, dir.FullName, outputPath);
    }

    protected override Task<string> CreateDeltaPackage(Action<int> progress, string releasePkg, string prevReleasePkg, string outputPkg, DeltaMode mode)
    {
        progress(-1); // there is only one "file", so progress will not work
        return base.CreateDeltaPackage(progress, releasePkg, prevReleasePkg, outputPkg, mode);
    }
}
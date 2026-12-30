using System.Diagnostics;
using Velopack;
using Velopack.Core;

public static class PathHelper
{
    public static bool IsCI => Environment.GetEnvironmentVariable("CI") != null;
    
    public static string GetFixturesDir()
        => Path.Combine(GetTestRoot(), "fixtures");

    public static string GetProjectDir()
        => Path.Combine(GetTestRoot(), "..");

    public static string GetAvaloniaSample()
        => Path.Combine(GetProjectDir(), "samples", "CSharpAvalonia");

    public static string GetWpfSample()
        => Path.Combine(GetProjectDir(), "samples", "CSharpWpf");

    public static string GetVendorLibDir()
        => Path.Combine(GetProjectDir(), "vendor");

    public static string GetArtworkDir()
        => Path.Combine(GetProjectDir(), "artwork");

    public static string GetFixture(params string[] names)
        => Path.Combine([GetTestRoot(), "fixtures", .. names]);

    public static string GetTestRootPath(params string[] names)
        => Path.Combine([GetTestRoot(), .. names]);

#if DEBUG
    public static string GetRustBuildOutputDir()
        => Path.Combine(GetProjectDir(), "target", "debug");
#else
    public static string GetRustBuildOutputDir()
        => Path.Combine(GetProjectDir(), "target", "release");
#endif

    public static string GetRustAsset(params string[] names)
        => Path.Combine([GetRustBuildOutputDir(), .. names]);

    public static string CopyRustAssetTo(string assetName, string dir)
    {
        var path = GetRustAsset(assetName);
        if (!File.Exists(path))
            throw new FileNotFoundException($"File not found: {path}");
        var newPath = Path.Combine(dir, assetName);
        File.Copy(path, newPath);
        return newPath;
    }

    public static string CopyFixtureTo(string fixtureName, string dir)
    {
        var path = GetFixture(fixtureName);
        if (!File.Exists(path))
            throw new FileNotFoundException($"File not found: {path}");
        var newPath = Path.Combine(dir, fixtureName);
        File.Copy(path, newPath);
        return newPath;
    }

    /// <summary> Copies the update binary of this OS to <paramref name="path"/>. CI has it under the name it is released with. </summary>
    public static void CopyUpdateTo(string path)
    {
        string[] names = VelopackRuntimeInfo.SystemOs switch {
            RuntimeOs.Windows => ["update.exe"],
            RuntimeOs.OSX => ["update", "UpdateMac"],
            _ => ["update", $"UpdateNix_{VelopackRuntimeInfo.SystemArch}"],
        };
        var built = names.Select(name => GetRustAsset(name)).FirstOrDefault(File.Exists)
            ?? throw new FileNotFoundException("The updater was not built. Run 'cargo build' (on Windows with '--features windows') first.");
        CopyExecutable(built, path);
    }

    /// <summary>
    /// Copies a program that the test starts afterwards. Linux does not start a file that any process has open for writing, and a process
    /// that another test starts during the copy inherits what this process has open. So this process never opens the copy.
    /// </summary>
    public static void CopyExecutable(string source, string path)
    {
        if (VelopackRuntimeInfo.IsWindows) {
            File.Copy(source, path);
            return;
        }

        using var cp = Process.Start("cp", [source, path]);
        cp.WaitForExit();
        if (cp.ExitCode != 0) throw new IOException($"Could not copy {source} to {path}.");
        Chmod.ChmodFileAsExecutable(path);
    }

    public static string GetTestRoot()
    {
        // XXX: This is an evil hack, but it's okay for a unit test
        // We can't use Assembly.Location because unit test runners love
        // to move stuff to temp directories
        var st = new StackFrame(true);
#pragma warning disable CS8604 // Possible null reference argument.
        var di = new DirectoryInfo(Path.Combine(Path.GetDirectoryName(st.GetFileName())));
#pragma warning restore CS8604 // Possible null reference argument.
        return di.Parent!.FullName;
    }
}
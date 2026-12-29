using System.Runtime.Versioning;
using System.Text;
using Microsoft.Extensions.Logging;

namespace Velopack.Packaging;

public static class HelperFile
{
    public static string GetUpdatePath(RID target, ILogger log)
    {
        switch (target.BaseRID) {
#if DEBUG
        case RuntimeOs.Windows:
            return FindHelperFile("update.exe");
        case RuntimeOs.Linux:
            return FindHelperFile("update");
        case RuntimeOs.OSX:
            return FindDebugUpdateMac();
#else
        case RuntimeOs.Windows:
            if (!target.HasArchitecture) {
                log.LogWarning("No architecture specified with --runtime, defaulting to x86. If this was not intended please specify via the --runtime parameter");
                return FindHelperFile("update.exe");
            }

            return target.Architecture switch {
                RuntimeCpu.arm64 => FindHelperFile("update_arm64.exe"),
                RuntimeCpu.x64 => FindHelperFile("update_x64.exe"),
                RuntimeCpu.x86 => FindHelperFile("update.exe"),
                _ => throw new PlatformNotSupportedException($"Update binary is not available for this platform ({target})."),
            };
        case RuntimeOs.Linux:
            if (!target.HasArchitecture) {
                log.LogWarning("No architecture specified with --runtime, defaulting to x64. If this was not intended please specify via the --runtime parameter");
                return FindHelperFile("UpdateNix_x64");
            }

            return target.Architecture switch {
                RuntimeCpu.arm64 => FindHelperFile("UpdateNix_arm64"),
                RuntimeCpu.x64 => FindHelperFile("UpdateNix_x64"),
                RuntimeCpu.arm => FindHelperFile("UpdateNix_arm"),
                _ => throw new PlatformNotSupportedException($"Update binary is not available for this platform ({target}).")
            };
        case RuntimeOs.OSX:
            return FindHelperFile("UpdateMac");
#endif
        }

        throw new PlatformNotSupportedException($"Update binary is not available for this platform ({target}).");
    }

    public static string GetWixNativeModulePath(RID target)
    {
#if DEBUG
        return FindHelperFile("velopack_wix.dll");
#else
        return target.Architecture switch {
            RuntimeCpu.Unknown => FindHelperFile("velopack_wix_x86.dll"),
            RuntimeCpu.x86 => FindHelperFile("velopack_wix_x86.dll"),
            RuntimeCpu.x64 => FindHelperFile("velopack_wix_x64.dll"),
            RuntimeCpu.arm64 => FindHelperFile("velopack_wix_arm64.dll"),
            _ => throw new PlatformNotSupportedException($"Wix binary is not available for this platform ({target}).")
        };
#endif
    }

    public static string GetZstdPath()
    {
        if (VelopackRuntimeInfo.IsWindows)
            return FindHelperFile("zstd.exe");
        Exe.AssertSystemBinaryExists("zstd", "sudo apt install zstd", "brew install zstd");
        return "zstd";
    }

    public static string GetMkSquashFsPath()
    {
        if (VelopackRuntimeInfo.IsWindows)
            return FindHelperFile("mksquashfs.exe");
        Exe.AssertSystemBinaryExists("mksquashfs", "sudo apt install squashfs-tools", "brew install squashfs");
        return "mksquashfs";
    }

    public static string VelopackEntitlements => FindHelperFile("Velopack.entitlements");

    public static string AppImageRuntimeArm64 => FindHelperFile("appimagekit-runtime-aarch64");

    public static string AppImageRuntimeX64 => FindHelperFile("appimagekit-runtime-x86_64");

    public static string AppImageRuntimeX86 => FindHelperFile("appimagekit-runtime-i686");

    public static string AppImageRuntimeArm => FindHelperFile("appimagekit-runtime-armhf");

    public static string GetSetupPath(RID target, ILogger log)
    {
#if DEBUG
        return FindHelperFile("setup.exe");
#else
        if (!target.HasArchitecture) {
            log.LogWarning("No architecture specified with --runtime, defaulting to x86. If this was not intended please specify via the --runtime parameter");
            return FindHelperFile("setup.exe");
        }

        return target.Architecture switch {
            RuntimeCpu.arm64 => FindHelperFile("setup_arm64.exe"),
            RuntimeCpu.x64 => FindHelperFile("setup_x64.exe"),
            RuntimeCpu.x86 => FindHelperFile("setup.exe"),
            _ => throw new PlatformNotSupportedException($"Setup binary is not available for this platform ({target})."),
        };
#endif
    }

    public static string GetStubExecutablePath(RID target, ILogger log)
    {
#if DEBUG
        return FindHelperFile("stub.exe");
#else
        if (!target.HasArchitecture) {
            log.LogWarning("No architecture specified with --runtime, defaulting to x86. If this was not intended please specify via the --runtime parameter");
            return FindHelperFile("stub.exe");
        }

        return target.Architecture switch {
            RuntimeCpu.arm64 => FindHelperFile("stub_arm64.exe"),
            RuntimeCpu.x64 => FindHelperFile("stub_x64.exe"),
            RuntimeCpu.x86 => FindHelperFile("stub.exe"),
            _ => throw new PlatformNotSupportedException($"Stub binary is not available for this platform ({target})."),
        };
#endif
    }

    [SupportedOSPlatform("windows")]
    public static string WixPath => FindHelperFile($"wix\\wixc7.exe");

    [SupportedOSPlatform("windows")]
    public static string SignToolPath => FindHelperFile("signing\\signtool.exe");

    public static string GetDefaultAppIcon(RuntimeOs os)
    {
        switch (os) {
        case RuntimeOs.Windows:
            return null;
        case RuntimeOs.Linux:
            return FindHelperFile("DefaultApp.png");
        case RuntimeOs.OSX:
            return FindHelperFile("DefaultApp.icns");
        default:
            throw new PlatformNotSupportedException("Default Icon is not available for this platform.");
        }
    }

    private static readonly List<string> _searchPaths = [];

    static HelperFile()
    {
#if DEBUG
        AddSearchPath(AppContext.BaseDirectory, "..", "..", "..", "target", "debug");
        AddSearchPath(AppContext.BaseDirectory, "..", "..", "..", "vendor");
        AddSearchPath(AppContext.BaseDirectory, "..", "..", "..", "artwork");
#else
        AddSearchPath(AppContext.BaseDirectory, "..", "..", "..", "vendor");
#endif
    }

    public static void ClearSearchPaths() => _searchPaths.Clear();

    public static void AddSearchPath(params string[] pathParts)
    {
        AddSearchPath(Path.Combine(pathParts));
    }

    public static void AddSearchPath(string path)
    {
        if (Directory.Exists(path))
            _searchPaths.Insert(0, path);
    }

#if DEBUG
    /// <summary>
    /// A local cargo build only produces an update binary for the host OS. Prefer it when it is a Mach-O image (a build on
    /// macOS), so local Rust changes get packed; elsewhere fall back to a prebuilt UpdateMac (e.g. dropped into vendor/), and
    /// never pack anything that is not Mach-O.
    /// </summary>
    private static string FindDebugUpdateMac()
    {
        var path = FindHelperFile("update", BinDetect.IsMachOImage, throwWhenNotFound: false)
                   ?? FindHelperFile("UpdateMac", BinDetect.IsMachOImage, throwWhenNotFound: false);
        if (path != null) {
            return path;
        }

        StringBuilder msg = new();
        msg.AppendLine("HelperFile could not find a macOS (Mach-O) 'update' or 'UpdateMac' binary.");
        msg.AppendLine("Debug builds of vpk only have one when built on macOS; elsewhere, copy a prebuilt UpdateMac into vendor/.");
        AppendSearchPaths(msg);
        throw new Exception(msg.ToString());
    }
#endif

    private static void AppendSearchPaths(StringBuilder msg)
    {
        msg.AppendLine("Search paths:");
        foreach (var path in _searchPaths)
            msg.AppendLine($"  {Path.GetFullPath(path)}");
    }

    public static string FindHelperFile(string toFind, Func<string, bool> predicate = null, bool throwWhenNotFound = true)
    {
        //var baseDirs = new[] {
        //    AppContext.BaseDirectory,
        //    Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location),
        //    Environment.CurrentDirectory,
        //};

        var files = _searchPaths
            .Where(d => !String.IsNullOrEmpty(d))
            .Distinct()
            .Select(d => Path.Combine(d, toFind))
            .Where(d => File.Exists(d))
            .Select(Path.GetFullPath);

        if (predicate != null)
            files = files.Where(predicate);

        var result = files.FirstOrDefault();
        if (result == null && throwWhenNotFound) {
            StringBuilder msg = new();
            msg.AppendLine($"HelperFile could not find '{toFind}'.");
            AppendSearchPaths(msg);
            throw new Exception(msg.ToString());
        }

        return result;
    }
}
#nullable enable
using System.IO.Compression;
using Microsoft.Extensions.Logging;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Pkg;

/// <summary>
/// pkgutil --expand-full for the one .app in an installer package. The package is not trusted: nothing is written outside the output.
/// </summary>
public static class FlatPackageReader
{
    /// <summary>Extracts the payloads to <paramref name="outputDirectory"/>, which must not exist, and returns the path of the .app.</summary>
    public static string ExtractApp(string packagePath, string outputDirectory, ILogger log)
    {
        if (Path.Exists(outputDirectory)) throw new ArgumentException($"'{outputDirectory}' already exists.", nameof(outputDirectory));

        log.Debug($"Extracting '{packagePath}' to '{outputDirectory}'");
        Directory.CreateDirectory(outputDirectory);
        try {
            using var archive = new XarReader(packagePath);
            // The names in the xar are not used as paths, so they can do no harm.
            var payloads = archive.Names.Where(n => n == "Payload" || n.EndsWith("/Payload", StringComparison.Ordinal)).ToList();
            for (int i = 0; i < payloads.Count; i++) {
                ExtractPayload(archive, payloads[i], Path.Combine(outputDirectory, i.ToString()));
            }

            var apps = FindApps(outputDirectory);
            return apps.Count switch {
                1 => apps[0],
                0 => throw new InvalidDataException("It does not contain an .app bundle."),
                _ => throw new InvalidDataException("It contains more than one .app bundle, which is not supported."),
            };
        } catch (Exception ex) {
            Directory.Delete(outputDirectory, true);
            if (ex is InvalidDataException or IOException or UnauthorizedAccessException) {
                throw new UserInfoException($"Could not extract the app from '{packagePath}'. {ex.Message}", ex);
            }

            throw;
        }
    }

    private static void ExtractPayload(XarReader archive, string name, string outputDirectory)
    {
        var magic = new byte[4];
        using (var start = archive.OpenMember(name)) {
            start.ReadAtLeast(magic, magic.Length, throwOnEndOfStream: false);
        }

        if (magic.AsSpan().StartsWith("pbzx"u8)) {
            throw new InvalidDataException("Its payload is compressed with xz, which vpk can only read on macOS. " +
                                           "Please pack the .app itself instead.");
        }

        if (!magic.AsSpan().StartsWith((ReadOnlySpan<byte>) [0x1F, 0x8B])) {
            throw new InvalidDataException("Its payload is not compressed with gzip. Please pack the .app itself instead.");
        }

        using var payload = new BufferedStream(new GZipStream(archive.OpenMember(name), CompressionMode.Decompress), 81920);
        CpioReader.Extract(payload, outputDirectory);
    }

    /// <summary>Does not look inside an .app, which may have helper apps, nor behind links.</summary>
    private static List<string> FindApps(string directory)
    {
        var options = new EnumerationOptions { AttributesToSkip = FileAttributes.ReparsePoint };
        var apps = new List<string>();
        var pending = new Stack<string>([directory]);
        while (pending.TryPop(out var current)) {
            foreach (var child in Directory.EnumerateDirectories(current, "*", options)) {
                if (child.EndsWith(".app", StringComparison.OrdinalIgnoreCase)) {
                    apps.Add(child);
                } else {
                    pending.Push(child);
                }
            }
        }

        return apps;
    }
}

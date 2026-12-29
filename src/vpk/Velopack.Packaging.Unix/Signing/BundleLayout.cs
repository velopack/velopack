#nullable enable
namespace Velopack.Packaging.Unix.Signing;

/// <summary>Where the parts of an .app, a framework or another bundle are that matter to its signature.</summary>
/// <param name="Root">The directory which is sealed: Contents, or the current version of a framework.</param>
/// <param name="InfoPlistPath">The full path of Info.plist.</param>
/// <param name="Info">The strings in Info.plist.</param>
/// <param name="MainExecutable">The path of the main executable relative to <paramref name="Root"/>, separated by '/'.</param>
public sealed record BundleLayout(string Root, string InfoPlistPath, IReadOnlyDictionary<string, string> Info, string MainExecutable)
{
    public string MainExecutablePath => Path.Combine(Root, MainExecutable);

    /// <summary>Null if the directory has no code to sign as a unit, e.g. a .bundle which only has resources.</summary>
    public static BundleLayout? Find(string path)
    {
        var versions = Path.Combine(path, "Versions");
        var isVersioned = Directory.Exists(versions);
        var root = Path.Combine(path, "Contents");
        if (isVersioned) {
            // codesign seals the directory of the version itself, not the link to it
            var current = new DirectoryInfo(Path.Combine(versions, "Current"));
            if (!current.Exists) return null;
            root = current.ResolveLinkTarget(returnFinalTarget: true)?.FullName ?? current.FullName;
        }

        var infoPath = new[] { "Info.plist", "Resources/Info.plist" }.Select(p => Path.Combine(root, p)).FirstOrDefault(File.Exists);
        if (infoPath == null) return null;
        var info = InfoPlist.Read(infoPath);
        if (!info.TryGetValue("CFBundleExecutable", out var name)) return null;
        var main = isVersioned ? name : "MacOS/" + name;
        return File.Exists(Path.Combine(root, main)) ? new BundleLayout(root, infoPath, info, main) : null;
    }
}

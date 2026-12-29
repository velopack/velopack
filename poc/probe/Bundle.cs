using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml.Linq;

namespace OsxManaged;

/// <summary>codesign --deep for a bundle: signs the code in it from the inside out, then seals the rest in CodeResources.</summary>
public class Bundle(Identity id, string entitlements, string updateEntitlements)
{
    private static readonly Regex NestedDir = new("^(Frameworks|SharedFrameworks|PlugIns|Plug-ins|XPCServices|Helpers|MacOS|Library/(Automator|Spotlight|LoginItems))/");
    private static readonly string[] Extensions = [".app", ".framework", ".appex", ".xpc", ".bundle", ".plugin"];

    private static bool IsBundle(string dir) => Extensions.Contains(Path.GetExtension(dir).ToLowerInvariant());

    private const string Rules = """
        <key>rules</key><dict>
        <key>^Resources/</key><true/>
        <key>^Resources/.*\.lproj/</key><dict><key>optional</key><true/><key>weight</key><real>1000</real></dict>
        <key>^Resources/.*\.lproj/locversion.plist$</key><dict><key>omit</key><true/><key>weight</key><real>1100</real></dict>
        <key>^Resources/Base\.lproj/</key><dict><key>weight</key><real>1010</real></dict>
        <key>^version.plist$</key><true/>
        </dict>
        <key>rules2</key><dict>
        <key>.*\.dSYM($|/)</key><dict><key>weight</key><real>11</real></dict>
        <key>^(.*/)?\.DS_Store$</key><dict><key>omit</key><true/><key>weight</key><real>2000</real></dict>
        <key>^(Frameworks|SharedFrameworks|PlugIns|Plug-ins|XPCServices|Helpers|MacOS|Library/(Automator|Spotlight|LoginItems))/</key><dict><key>nested</key><true/><key>weight</key><real>10</real></dict>
        <key>^.*</key><true/>
        <key>^Info\.plist$</key><dict><key>omit</key><true/><key>weight</key><real>20</real></dict>
        <key>^PkgInfo$</key><dict><key>omit</key><true/><key>weight</key><real>20</real></dict>
        <key>^Resources/</key><dict><key>weight</key><real>20</real></dict>
        <key>^Resources/.*\.lproj/</key><dict><key>optional</key><true/><key>weight</key><real>1000</real></dict>
        <key>^Resources/.*\.lproj/locversion.plist$</key><dict><key>omit</key><true/><key>weight</key><real>1100</real></dict>
        <key>^Resources/Base\.lproj/</key><dict><key>weight</key><real>1010</real></dict>
        <key>^[^/]+$</key><dict><key>nested</key><true/><key>weight</key><real>10</real></dict>
        <key>^embedded\.provisionprofile$</key><dict><key>weight</key><real>20</real></dict>
        <key>^version\.plist$</key><dict><key>weight</key><real>20</real></dict>
        </dict>
        """;

    public static Dictionary<string, string> ReadPlist(string path) =>
        XDocument.Load(path).Root!.Element("dict")!.Elements().Chunk(2).ToDictionary(p => p[0].Value, p => p[1].Value);

    public List<string> Sign(string path, bool isHelper = false)
    {
        path = Path.GetFullPath(path);
        var versions = Path.Combine(path, "Versions");
        var root = Directory.Exists(versions) ? Path.Combine(versions, new DirectoryInfo(Path.Combine(versions, "Current")).LinkTarget!) : Path.Combine(path, "Contents");
        var infoPath = new[] { "Info.plist", "Resources/Info.plist" }.Select(p => Path.Combine(root, p)).First(File.Exists);
        var info = ReadPlist(infoPath);
        var main = Path.Combine(root, Directory.Exists(versions) ? "" : "MacOS", info["CFBundleExecutable"]);
        if (!isHelper && Environment.GetEnvironmentVariable("RELOCATE") != null) Relocate(Path.Combine(root, "MacOS"), Path.Combine(root, "Resources", "MacOS"));

        StringBuilder files = new(), files2 = new();
        Seal(root, "");
        var seal = Encoding.UTF8.GetBytes(
            $"""
            <?xml version="1.0" encoding="UTF-8"?>
            <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
            <plist version="1.0"><dict>
            <key>files</key><dict>{files}</dict>
            <key>files2</key><dict>{files2}</dict>
            {Rules}
            </dict></plist>
            """);
        Directory.CreateDirectory(Path.Combine(root, "_CodeSignature"));
        File.WriteAllBytes(Path.Combine(root, "_CodeSignature", "CodeResources"), seal);
        var isApp = !Directory.Exists(versions);
        return MachO.Sign(main, info["CFBundleIdentifier"], id, isApp ? entitlements : null, File.ReadAllBytes(infoPath), seal);

        void Seal(string dir, string prefix)
        {
            foreach (var e in new DirectoryInfo(dir).EnumerateFileSystemInfos().OrderBy(e => e.Name, StringComparer.Ordinal)) {
                var rel = prefix + e.Name;
                var nested = (NestedDir.IsMatch(rel) || prefix == "") && !rel.StartsWith("Resources/", StringComparison.Ordinal);
                if (e.LinkTarget is { } link) {
                    Entry(rel, $"<key>symlink</key><string>{Xml(link.Replace('\\', '/'))}</string>");
                } else if (e is DirectoryInfo) {
                    if (rel == "_CodeSignature") continue;
                    if (IsBundle(rel)) {
                        var hashes = Sign(e.FullName, true);
                        if (nested) { Code(rel, hashes); continue; }
                    }
                    Seal(e.FullName, rel + "/");
                } else if (e.FullName != main && rel is not ("Info.plist" or "PkgInfo") && e.Name != ".DS_Store") {
                    if (MachO.Is(e.FullName) && !InSignedBundle(rel)) {
                        var own = !MachO.IsExecutable(File.ReadAllBytes(e.FullName)) ? null : e.Name == "UpdateMac" ? updateEntitlements : entitlements;
                        var hashes = MachO.Sign(e.FullName, Path.GetFileNameWithoutExtension(e.Name), id, own);
                        if (nested) { Code(rel, hashes); continue; }
                    }
                    var data = File.ReadAllBytes(e.FullName);
                    if (rel.StartsWith("Resources/", StringComparison.Ordinal))
                        files.Append($"<key>{Xml(rel)}</key><data>{Convert.ToBase64String(SHA1.HashData(data))}</data>\n");
                    Entry(rel, $"<key>hash2</key><data>{Convert.ToBase64String(SHA256.HashData(data))}</data>");
                }
            }
        }

        bool InSignedBundle(string rel) => rel.Split('/').SkipLast(1).Any(IsBundle);
        void Entry(string rel, string xml) => files2.Append($"<key>{Xml(rel)}</key><dict>{xml}</dict>\n");
        void Code(string rel, List<string> hashes) => Entry(rel,
            $"<key>cdhash</key><data>{Convert.ToBase64String(Convert.FromHexString(hashes[0]))}</data>" +
            $"<key>requirement</key><string>{string.Join(" or ", hashes.Select(h => $"cdhash H\"{h}\""))}</string>");
    }

    public static string Xml(string s) => new XText(s).ToString().Replace("\"", "&quot;");

    /// <summary>Moves what is not code out of Contents/MacOS and links to it, see relocate() in poc/osx-cross/src/sign.rs.</summary>
    private static void Relocate(string dir, string dest, int depth = 0)
    {
        bool HasCode(DirectoryInfo d) => d.EnumerateFileSystemInfos().Any(e =>
            e.LinkTarget == null && (e is DirectoryInfo s ? IsBundle(s.Name) || HasCode(s) : MachO.Is(e.FullName)));

        foreach (var e in new DirectoryInfo(dir).EnumerateFileSystemInfos().ToList()) {
            if (e.LinkTarget != null) continue;
            string from = e.FullName, to = Path.Combine(dest, e.Name), up = string.Concat(Enumerable.Repeat("../", depth + 1));
            var tail = string.Join('/', to.Split(Path.DirectorySeparatorChar, '/').TakeLast(depth + 1));
            if (e is DirectoryInfo d) {
                if (IsBundle(e.Name)) continue;
                if (HasCode(d)) { Relocate(from, to, depth + 1); continue; }
                Directory.CreateDirectory(dest);
                Directory.Move(from, to);
                Directory.CreateSymbolicLink(from, $"{up}Resources/MacOS/{tail}");
            } else if (!MachO.Is(from)) {
                Directory.CreateDirectory(dest);
                File.Move(from, to);
                File.CreateSymbolicLink(from, $"{up}Resources/MacOS/{tail}");
            }
        }
    }
}

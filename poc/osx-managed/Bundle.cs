#nullable enable
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml.Linq;

namespace OsxManaged;

/// <summary>codesign --deep for a bundle: signs the code in it from the inside out, then seals the rest in CodeResources.</summary>
public class Bundle(Identity id, string entitlements, string updateEntitlements)
{
    private static readonly Regex NestedDir = new("^(Frameworks|SharedFrameworks|PlugIns|Plug-ins|XPCServices|Helpers|MacOS|Library/(Automator|Spotlight|LoginItems))/");
    private static readonly string[] Extensions = [".app", ".framework", ".appex", ".xpc", ".bundle", ".plugin", ".kext", ".systemextension"];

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

    public static Dictionary<string, string> ReadPlist(string path)
    {
        if (File.ReadAllBytes(path).AsSpan().StartsWith("bplist"u8)) throw new NotSupportedException($"{path} is a binary property list");
        return XDocument.Load(path).Root!.Element("dict")!.Elements().Chunk(2).ToDictionary(p => p[0].Value, p => p[1].Value);
    }

    private record Layout(string Root, string InfoPath, Dictionary<string, string> Info, string Main);

    /// <summary>Null if there is nothing to sign, e.g. a .bundle which only has resources.</summary>
    private static Layout? Find(string path)
    {
        var versions = Path.Combine(path, "Versions");
        var isFramework = Directory.Exists(versions);
        var root = isFramework ? new DirectoryInfo(Path.Combine(versions, "Current")).ResolveLinkTarget(true)?.FullName : Path.Combine(path, "Contents");
        if (root == null) return null;
        var infoPath = new[] { "Info.plist", "Resources/Info.plist" }.Select(p => Path.Combine(root, p)).FirstOrDefault(File.Exists);
        if (infoPath == null) return null;
        var info = ReadPlist(infoPath);
        return info.TryGetValue("CFBundleExecutable", out var exe) ? new(root, infoPath, info, Path.Combine(root, isFramework ? "" : "MacOS", exe)) : null;
    }

    public List<string> Sign(string path)
    {
        path = Path.GetFullPath(path);
        return Sign(Find(path) ?? throw new InvalidDataException($"{path} is not a bundle with an executable"));
    }

    private List<string> Sign(Layout bundle)
    {
        var (root, infoPath, info, main) = bundle;
        if (Directory.Exists(Path.Combine(root, "MacOS"))) Relocate(Path.Combine(root, "MacOS"), Path.Combine(root, "Resources", "MacOS"));

        StringBuilder files = new(), files2 = new();
        Seal(root, "", false);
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
        return MachO.Sign(main, info["CFBundleIdentifier"], id, MachO.IsExecutable(File.ReadAllBytes(main)) ? entitlements : null,
            File.ReadAllBytes(infoPath), seal);

        void Seal(string dir, string prefix, bool isSigned)
        {
            foreach (var e in new DirectoryInfo(dir).EnumerateFileSystemInfos().OrderBy(e => e.Name, StringComparer.Ordinal)) {
                var rel = prefix + e.Name;
                var isSymbols = Regex.IsMatch(rel, @"\.dSYM($|/)");
                var nested = (NestedDir.IsMatch(rel) || prefix == "") && !isSymbols;
                var isLocalized = Regex.IsMatch(rel, @"^Resources/.*\.lproj/") && !rel.StartsWith("Resources/Base.lproj/", StringComparison.Ordinal);
                var optional = isLocalized ? "<key>optional</key><true/>" : "";
                if (e.LinkTarget is { } link) {
                    Entry(rel, $"<key>symlink</key><string>{Xml(link.Replace('\\', '/'))}</string>{optional}");
                } else if (e is DirectoryInfo) {
                    if (rel == "_CodeSignature") continue;
                    var isCode = false;
                    if (!isSigned && !isSymbols && IsBundle(rel)) {
                        if (Find(e.FullName) is { } inner) {
                            var hashes = Sign(inner);
                            isCode = true;
                            if (nested) { Code(rel, hashes); continue; }
                        } else if (nested) {
                            throw new NotSupportedException($"{e.FullName} is where code belongs, but is not a bundle with an executable and an Info.plist");
                        }
                    }
                    Seal(e.FullName, rel + "/", isSigned || isCode);
                } else if (e.FullName != main && rel is not ("Info.plist" or "PkgInfo") && !(isLocalized && e.Name == "locversion.plist")) {
                    if (!isSigned && !isSymbols && MachO.Is(e.FullName)) {
                        var own = !MachO.IsExecutable(File.ReadAllBytes(e.FullName)) ? null : e.Name == "UpdateMac" ? updateEntitlements : entitlements;
                        var hashes = MachO.Sign(e.FullName, Path.GetFileNameWithoutExtension(e.Name), id, own);
                        if (nested) { Code(rel, hashes); continue; }
                    }
                    var data = File.ReadAllBytes(e.FullName);
                    if (rel.StartsWith("Resources/", StringComparison.Ordinal) || rel == "version.plist") {
                        var hash = $"<data>{Convert.ToBase64String(SHA1.HashData(data))}</data>";
                        files.Append($"<key>{Xml(rel)}</key>{(isLocalized ? $"<dict><key>hash</key>{hash}{optional}</dict>" : hash)}\n");
                    }
                    if (e.Name != ".DS_Store") Entry(rel, $"<key>hash2</key><data>{Convert.ToBase64String(SHA256.HashData(data))}</data>{optional}");
                }
            }
        }

        void Entry(string rel, string xml) => files2.Append($"<key>{Xml(rel)}</key><dict>{xml}</dict>\n");
        void Code(string rel, List<string> hashes) => Entry(rel,
            $"<key>cdhash</key><data>{Convert.ToBase64String(Convert.FromHexString(hashes[0]))}</data>" +
            $"<key>requirement</key><string>{string.Join(" or ", hashes.Select(h => $"cdhash H\"{h}\""))}</string>");
    }

    public static string Xml(string s) => new XText(s).ToString().Replace("\"", "&quot;");

    /// <summary>
    /// Moves directories with a dot in their name from Contents/MacOS to Contents/Resources/MacOS and links to them, because
    /// codesign takes those for bundles. Everything else stays: a file that is not code is sealed by its hash where it is.
    /// Apple's codesign writes a signature to the file's extended attributes instead, which zips and nupkgs lose, but accepts
    /// this. Moving single files is not an option: .NET resolves the link to App.dll and looks for the runtime next to its target.
    /// </summary>
    private static void Relocate(string dir, string dest, int depth = 0)
    {
        foreach (var e in new DirectoryInfo(dir).EnumerateDirectories().ToList()) {
            if (e.LinkTarget != null) continue;
            string from = e.FullName, to = Path.Combine(dest, e.Name), up = string.Concat(Enumerable.Repeat("../", depth + 1));
            var tail = string.Join('/', to.Split(Path.DirectorySeparatorChar, '/').TakeLast(depth + 1));
            if (IsBundle(e.Name)) continue;
            if (!e.Name.Contains('.')) { Relocate(from, to, depth + 1); continue; }
            Directory.CreateDirectory(dest);
            Directory.Move(from, to);
            Directory.CreateSymbolicLink(from, $"{up}Resources/MacOS/{tail}");
        }
    }
}

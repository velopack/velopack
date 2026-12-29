#nullable enable
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml;
using System.Xml.Linq;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>
/// The seal over everything in a bundle but its main executable: _CodeSignature/CodeResources. It lists the hash of each file, the
/// target of each link, and for nested code the hash of its signature.
/// </summary>
internal static class CodeResources
{
    /// <summary>Applies to the paths which <paramref name="Pattern"/> matches, unless a rule with a higher weight does too.</summary>
    /// <param name="Pattern">A regular expression for a path relative to the bundle's root.</param>
    /// <param name="Weight">The rule with the highest one counts.</param>
    /// <param name="Omit">The entry is not sealed.</param>
    /// <param name="Optional">The entry may be deleted without breaking the seal, e.g. a language.</param>
    /// <param name="Nested">Code belongs here, and is sealed by its signature.</param>
    private sealed record Rule(string Pattern, int Weight = 1, bool Omit = false, bool Optional = false, bool Nested = false)
    {
        public Regex Regex { get; } = new(Pattern, RegexOptions.CultureInvariant);
    }

    // Both sets are what codesign uses and writes itself. The first is for versions of OS X before 10.9.5, and codesign still wants it.
    private static readonly Rule[] Rules = [
        new("^Resources/"),
        new(@"^Resources/.*\.lproj/", 1000, Optional: true),
        new(@"^Resources/.*\.lproj/locversion.plist$", 1100, Omit: true),
        new(@"^Resources/Base\.lproj/", 1010),
        new("^version.plist$"),
    ];

    private static readonly Rule[] Rules2 = [
        new(@".*\.dSYM($|/)", 11),
        new(@"^(.*/)?\.DS_Store$", 2000, Omit: true),
        new("^(Frameworks|SharedFrameworks|PlugIns|Plug-ins|XPCServices|Helpers|MacOS|Library/(Automator|Spotlight|LoginItems))/", 10, Nested: true),
        new("^.*"),
        new(@"^Info\.plist$", 20, Omit: true),
        new("^PkgInfo$", 20, Omit: true),
        new("^Resources/", 20),
        new(@"^Resources/.*\.lproj/", 1000, Optional: true),
        new(@"^Resources/.*\.lproj/locversion.plist$", 1100, Omit: true),
        new(@"^Resources/Base\.lproj/", 1010),
        new("^[^/]+$", 10, Nested: true),
        new(@"^embedded\.provisionprofile$", 20),
        new(@"^version\.plist$", 20),
    ];

    /// <summary>
    /// Whether code belongs at this place, given relative to the root of the bundle. There, codesign takes every directory with a dot
    /// in its name for a nested bundle.
    /// </summary>
    public static bool IsCodeLocation(string relativePath) => FindRule(Rules2, relativePath)?.Nested == true;

    /// <summary>Creates the seal. The code in the bundle must be signed already.</summary>
    public static byte[] Create(BundleLayout bundle)
    {
        XElement files = new("dict"), files2 = new("dict");
        SealDirectory(new DirectoryInfo(bundle.Root), "");

        var plist = new XDocument(
            new XDocumentType("plist", "-//Apple//DTD PLIST 1.0//EN", "http://www.apple.com/DTDs/PropertyList-1.0.dtd", null),
            new XElement("plist", new XAttribute("version", "1.0"), new XElement("dict",
                new XElement("key", "files"), files,
                new XElement("key", "files2"), files2,
                new XElement("key", "rules"), DescribeRules(Rules),
                new XElement("key", "rules2"), DescribeRules(Rules2))));
        using var stream = new MemoryStream();
        // Entitize keeps a carriage return in a name, which the icon file of a folder has ("Icon\r").
        var settings = new XmlWriterSettings {
            Encoding = new UTF8Encoding(false), Indent = true, NewLineChars = "\n", NewLineHandling = NewLineHandling.Entitize,
        };
        using (var writer = XmlWriter.Create(stream, settings)) {
            plist.Save(writer);
        }

        return stream.ToArray();

        void SealDirectory(DirectoryInfo directory, string prefix)
        {
            foreach (var entry in directory.EnumerateFileSystemInfos().OrderBy(e => e.Name, StringComparer.Ordinal)) {
                var path = prefix + entry.Name;
                if (path == "_CodeSignature" || path.Equals(bundle.MainExecutable, VelopackRuntimeInfo.PathStringComparison)) continue;

                var rule = FindRule(Rules2, path);
                var target = UnixMetadata.GetLinkTarget(entry);
                if (target == null && entry is DirectoryInfo subDirectory) {
                    if (rule?.Nested == true && entry.Name.Contains('.')) {
                        var nested = BundleLayout.Find(entry.FullName) ?? throw new UserInfoException(
                            $"'{entry.FullName}' cannot be signed: macOS expects code here, and takes a directory with a dot in its name for a " +
                            "bundle, but it has no Info.plist with a CFBundleExecutable that exists. Move it to Contents/Resources.");
                        AddCode(path, nested.MainExecutablePath);
                    } else {
                        SealDirectory(subDirectory, path + "/");
                    }

                    continue;
                }

                if (target == null && FindRule(Rules, path) is { Omit: false } oldRule) {
                    var hash = Data(HashFile(entry, SHA1.HashData));
                    files.Add(new XElement("key", path), oldRule.Optional ? Dict(new XElement("key", "hash"), hash, Optional()) : hash);
                }

                if (rule is null or { Omit: true }) {
                    continue;
                }

                var optional = rule.Optional ? Optional() : null;
                if (target != null) {
                    files2.Add(new XElement("key", path), Dict(new XElement("key", "symlink"), new XElement("string", target), optional));
                } else if (rule.Nested && MachOFile.IsSignable(entry.FullName)) {
                    AddCode(path, entry.FullName);
                } else {
                    // Also for a file that is not code where code belongs, as the .dll files of a .NET app. codesign writes a signature
                    // to its extended attributes instead, which a zip or nupkg would lose, but accepts this.
                    files2.Add(new XElement("key", path), Dict(new XElement("key", "hash2"), Data(HashFile(entry, SHA256.HashData)), optional));
                }
            }
        }

        void AddCode(string path, string executable)
        {
            // the requirement has to hold on every architecture
            var hashes = MachOFile.ReadCdHashes(executable);
            var requirement = String.Join(" or ", hashes.Select(h => $"cdhash H\"{Convert.ToHexStringLower(h)}\""));
            files2.Add(new XElement("key", path), Dict(
                new XElement("key", "cdhash"), Data(hashes[0]), new XElement("key", "requirement"), new XElement("string", requirement)));
        }
    }

    private static Rule? FindRule(Rule[] rules, string path) => rules.Where(r => r.Regex.IsMatch(path)).MaxBy(r => r.Weight);

    private static XElement DescribeRules(Rule[] rules)
    {
        var result = new XElement("dict");
        foreach (var rule in rules) {
            var description = new XElement("dict");
            if (rule.Nested) description.Add(new XElement("key", "nested"), new XElement("true"));
            if (rule.Omit) description.Add(new XElement("key", "omit"), new XElement("true"));
            if (rule.Optional) description.Add(Optional());
            if (rule.Weight != 1) description.Add(new XElement("key", "weight"), new XElement("real", rule.Weight));
            result.Add(new XElement("key", rule.Pattern), description.HasElements ? description : new XElement("true"));
        }

        return result;
    }

    private static byte[] HashFile(FileSystemInfo file, Func<Stream, byte[]> hash)
    {
        using var stream = File.OpenRead(file.FullName);
        return hash(stream);
    }

    private static XElement[] Optional() => [new("key", "optional"), new("true")];

    private static XElement Data(byte[] value) => new("data", Convert.ToBase64String(value));

    private static XElement Dict(params object?[] content) => new("dict", content);
}

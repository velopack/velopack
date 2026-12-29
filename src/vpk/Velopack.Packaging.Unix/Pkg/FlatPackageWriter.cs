#nullable enable
using System.IO.Compression;
using System.Text;
using System.Xml.Linq;
using Microsoft.Extensions.Logging;
using Velopack.Core;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Unix.Pkg;

public sealed class FlatPackageOptions
{
    /// <summary>The .app, which is installed to /Applications under its own name.</summary>
    public required string AppPath { get; init; }

    public required string Title { get; init; }

    /// <summary>The text of the postinstall script.</summary>
    public required string PostInstallScript { get; init; }

    /// <summary>welcome, license, readme or conclusion, and the path of the file to show. A null path is skipped.</summary>
    public IReadOnlyDictionary<string, string?> Pages { get; init; } = new Dictionary<string, string?>();
}

/// <summary>
/// Writes an installer like pkgbuild and productbuild do: a xar with a Distribution, and one component package of a gzip
/// compressed cpio Payload and its bill of materials.
/// </summary>
/// <param name="identity">A Developer ID Installer certificate. <see cref="SigningIdentity.AdHoc"/> leaves the package unsigned.</param>
/// <param name="log">Receives debug output.</param>
public sealed class FlatPackageWriter(SigningIdentity identity, ILogger log)
{
    private const int Mode755 = 0x1ED; // rwxr-xr-x

    private sealed record SourceEntry(FileSystemInfo Info, int Parent, string Name, string Path);

    public void Write(FlatPackageOptions options, string outputPath, Action<int> progress)
    {
        identity.EnsureUsableFor(installer: true);
        var app = new DirectoryInfo(Path.TrimEndingDirectorySeparator(options.AppPath));
        var info = InfoPlist.Read(Path.Combine(app.FullName, "Contents", "Info.plist"));
        if (!info.TryGetValue("CFBundleIdentifier", out var identifier) || identifier == "") {
            throw new UserInfoException($"The Info.plist of '{app.FullName}' has no CFBundleIdentifier, which an installer needs.");
        }

        log.Debug($"Creating installer '{outputPath}' for '{app.FullName}'");
        using var _1 = TempUtil.GetTempFileName(out var payloadPath);
        var entries = WritePayload(app, payloadPath, CoreUtil.CreateProgressDelegate(progress, 0, 85));
        using var bom = new MemoryStream();
        BomWriter.Write(bom, entries);

        var bytes = entries.Where(e => (e.Mode & 0xF000) == UnixMetadata.FileType).Sum(e => (long) e.Size);
        var (shortVersion, version) = (info.GetValueOrDefault("CFBundleShortVersionString"), info.GetValueOrDefault("CFBundleVersion"));
        var bundle = new BundleInfo(app.Name, identifier, shortVersion, version, entries.Count, (bytes + 1023) / 1024);
        // Named after the page rather than the file, because two of the files may have the same name.
        var pages = options.Pages
            .Where(p => !String.IsNullOrEmpty(p.Value))
            .Select(p => (Page: p.Key, FileName: p.Key + PackageXml.Clean(Path.GetExtension(p.Value!)), Path: p.Value!))
            .ToList();

        static XarMember InMemory(string name, byte[] content) => new(name, () => new MemoryStream(content));
        var distribution = CreateDistribution(bundle, options.Title, pages.Select(p => (p.Page, p.FileName)));
        List<XarMember> members = [
            InMemory("Distribution", PackageXml.ToBytes(distribution, indent: true)),
            .. pages.Select(p => new XarMember("Resources/" + p.FileName, () => File.OpenRead(p.Path))),
            InMemory("1.pkg/Bom", bom.ToArray()),
            new XarMember("1.pkg/Payload", () => File.OpenRead(payloadPath)),
            InMemory("1.pkg/Scripts", CreateScripts(options.PostInstallScript)),
            InMemory("1.pkg/PackageInfo", PackageXml.ToBytes(CreatePackageInfo(bundle), indent: true)),
        ];
        XarWriter.Write(outputPath, members, identity);
        progress(100);
    }

    /// <summary>Compresses the app to a file and returns what the bill of materials has to list.</summary>
    private static List<PayloadEntry> WritePayload(DirectoryInfo app, string outputPath, Action<int> progress)
    {
        var sources = FindEntries(app);
        // The bill of materials would need another level in its index, or a list of large files whose format is not known.
        if (sources.Count > BomWriter.MaxEntries) {
            throw new UserInfoException($"The app has {sources.Count} files and directories, but a .pkg can have at most {BomWriter.MaxEntries}.");
        }

        if (sources.FirstOrDefault(s => s.Info is FileInfo { LinkTarget: null, Length: > UInt32.MaxValue }) is { } large) {
            throw new UserInfoException($"'{large.Info.FullName}' is larger than 4 GiB, which vpk cannot put into a .pkg.");
        }

        var entries = new List<PayloadEntry>(sources.Count);
        using var file = File.Create(outputPath);
        using var gzip = new GZipStream(file, CompressionLevel.Optimal);
        using var buffer = new BufferedStream(gzip, 81920);
        var cpio = new CpioWriter(buffer);
        for (int i = 0; i < sources.Count; i++) {
            entries.Add(WriteEntry(cpio, sources[i]));
            progress((int) (i * 100L / sources.Count));
        }

        cpio.Complete();
        return entries;
    }

    private static PayloadEntry WriteEntry(CpioWriter cpio, SourceEntry source)
    {
        var time = (uint) Math.Clamp(new DateTimeOffset(source.Info.LastWriteTimeUtc).ToUnixTimeSeconds(), 0, UInt32.MaxValue);

        PayloadEntry Add(int mode, Stream content, string? linkTarget = null)
        {
            var checksum = 0u;
            if (content != Stream.Null) {
                checksum = PosixChecksum.Compute(content);
                content.Position = 0;
            }

            cpio.WriteEntry(source.Path, mode, time, content.Length, content);
            return new PayloadEntry(source.Parent, source.Name, mode, time, (uint) content.Length, checksum, linkTarget);
        }

        if (UnixMetadata.GetLinkTarget(source.Info) is { } target) {
            return Add(UnixMetadata.LinkType | Mode755, new MemoryStream(Encoding.UTF8.GetBytes(target)), target);
        }

        if (source.Info is DirectoryInfo) {
            // "." is where the app is installed to, not a directory of the app
            var mode = source.Path == "." ? Mode755 : UnixMetadata.GetPermissions(source.Info, source.Path);
            return Add(UnixMetadata.DirectoryType | mode, Stream.Null);
        }

        using var stream = File.OpenRead(source.Info.FullName);
        return Add(UnixMetadata.FileType | UnixMetadata.GetPermissions(source.Info, source.Path), stream);
    }

    /// <summary>Lists the app with its parent ".", a directory always before its content.</summary>
    private static List<SourceEntry> FindEntries(DirectoryInfo app)
    {
        var entries = new List<SourceEntry> { new(app, 0, ".", ".") };
        void Add(FileSystemInfo info, int parent, string path)
        {
            entries.Add(new SourceEntry(info, parent, info.Name, path));
            if (info is DirectoryInfo { LinkTarget: null } directory) {
                var self = entries.Count - 1;
                foreach (var child in directory.EnumerateFileSystemInfos().OrderBy(c => c.Name, StringComparer.Ordinal)) {
                    Add(child, self, path + "/" + child.Name);
                }
            }
        }

        Add(app, 0, "./" + app.Name);
        return entries;
    }

    private static byte[] CreateScripts(string postInstall)
    {
        using var scripts = new MemoryStream();
        using (var gzip = new GZipStream(scripts, CompressionLevel.Optimal, leaveOpen: true)) {
            var cpio = new CpioWriter(gzip);
            var content = Encoding.UTF8.GetBytes(postInstall);
            cpio.WriteEntry(".", UnixMetadata.DirectoryType | Mode755, 0, 0, Stream.Null);
            cpio.WriteEntry("./postinstall", UnixMetadata.FileType | Mode755, 0, content.Length, new MemoryStream(content));
            cpio.Complete();
        }

        return scripts.ToArray();
    }

    private sealed record BundleInfo(string FileName, string Identifier, string? ShortVersion, string? Version, int EntryCount, long KiloBytes)
    {
        /// <summary>pkgbuild prefers CFBundleVersion as well.</summary>
        public string PackageVersion => Version ?? ShortVersion ?? "0";
    }

    private static XAttribute? Attribute(string name, object? value)
    {
        return value == null ? null : new XAttribute(name, PackageXml.Clean(value.ToString()!));
    }

    private static XElement CreatePackageInfo(BundleInfo bundle)
    {
        XElement Reference(string name) => new(name, new XElement("bundle", Attribute("id", bundle.Identifier)));

        return new XElement("pkg-info",
            Attribute("overwrite-permissions", "true"),
            Attribute("relocatable", "false"),
            Attribute("identifier", bundle.Identifier),
            Attribute("postinstall-action", "none"),
            Attribute("version", bundle.PackageVersion),
            Attribute("format-version", "2"),
            Attribute("install-location", "/Applications"),
            Attribute("auth", "root"),
            new XElement("payload", Attribute("numberOfFiles", bundle.EntryCount), Attribute("installKBytes", bundle.KiloBytes)),
            new XElement("bundle",
                Attribute("path", "./" + bundle.FileName),
                Attribute("id", bundle.Identifier),
                Attribute("CFBundleShortVersionString", bundle.ShortVersion),
                Attribute("CFBundleVersion", bundle.Version)),
            Reference("bundle-version"),
            Reference("upgrade-bundle"),
            new XElement("update-bundle"),
            new XElement("atomic-update-bundle"),
            Reference("strict-identifier"),
            new XElement("relocate"),
            new XElement("scripts", new XElement("postinstall", Attribute("file", "./postinstall"), Attribute("timeout", "600"))));
    }

    // https://developer.apple.com/library/archive/documentation/DeveloperTools/Reference/DistributionDefinitionRef/Chapters/Distribution_XML_Ref.html
    private static XElement CreateDistribution(BundleInfo bundle, string title, IEnumerable<(string Page, string FileName)> pages)
    {
        XElement PackageReference(params object?[] content) => new("pkg-ref", Attribute("id", bundle.Identifier), content);

        return new XElement("installer-gui-script",
            Attribute("minSpecVersion", "1"),
            new XElement("title", PackageXml.Clean(title)),
            // also allows to install to the home directory
            new XElement("domains",
                Attribute("enable_anywhere", "false"), Attribute("enable_currentUserHome", "true"), Attribute("enable_localSystem", "true")),
            pages.Select(p => new XElement(p.Page, Attribute("file", p.FileName))),
            PackageReference(
                new XElement("bundle-version",
                    new XElement("bundle",
                        Attribute("CFBundleShortVersionString", bundle.ShortVersion),
                        Attribute("CFBundleVersion", bundle.Version),
                        Attribute("id", bundle.Identifier),
                        Attribute("path", bundle.FileName)))),
            // Without arm64 the installer asks for Rosetta on Apple Silicon. productbuild writes both, whatever the app supports.
            new XElement("options",
                Attribute("customize", "never"), Attribute("require-scripts", "false"), Attribute("hostArchitectures", "x86_64,arm64")),
            new XElement("choices-outline",
                new XElement("line", Attribute("choice", "default"), new XElement("line", Attribute("choice", bundle.Identifier)))),
            new XElement("choice", Attribute("id", "default")),
            new XElement("choice", Attribute("id", bundle.Identifier), Attribute("visible", "false"), PackageReference()),
            PackageReference(
                Attribute("version", bundle.PackageVersion),
                Attribute("onConclusion", "none"),
                Attribute("installKBytes", bundle.KiloBytes),
                Attribute("updateKBytes", "0"),
                "#1.pkg"));
    }
}

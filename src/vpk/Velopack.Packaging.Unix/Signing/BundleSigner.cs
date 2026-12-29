#nullable enable
using System.Runtime.ExceptionServices;
using Microsoft.Extensions.Logging;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>codesign --deep for a bundle: signs the code in it from the inside out, then seals the rest in CodeResources.</summary>
/// <param name="identity">The certificate, or <see cref="SigningIdentity.AdHoc"/>.</param>
/// <param name="entitlements">An XML property list for the app and the programs in it.</param>
/// <param name="updateEntitlements">The same for UpdateMac.</param>
/// <param name="log">Receives what is signed, moved or left alone.</param>
public sealed class BundleSigner(SigningIdentity identity, string entitlements, string updateEntitlements, ILogger log)
{
    private const string UpdateMac = "UpdateMac";

    // Every signature waits for a timestamp from a server.
    private const int MaxParallelism = 4;

    private readonly MachOSigner _signer = new(identity);

    /// <summary>
    /// False for --signDisableDeep: only UpdateMac and the bundle itself are signed. Other code has to be signed already, keeps its
    /// signature and is sealed by the cdhash in it.
    /// </summary>
    public bool Deep { get; init; } = true;

    public void Sign(string bundlePath, Action<int> progress)
    {
        identity.EnsureUsableFor(installer: false);
        bundlePath = Path.GetFullPath(bundlePath);
        var bundle = BundleLayout.Find(bundlePath) ?? throw new UserInfoException(
            $"'{bundlePath}' cannot be signed: it has no Contents/Info.plist with a CFBundleExecutable that exists in Contents/MacOS.");
        SignBundle(bundle, progress);
    }

    private void SignBundle(BundleLayout bundle, Action<int>? progress)
    {
        if (!bundle.Info.TryGetValue("CFBundleIdentifier", out var identifier) || String.IsNullOrEmpty(identifier)) {
            throw new UserInfoException($"'{bundle.InfoPlistPath}' has no CFBundleIdentifier, which a signature needs.");
        }

        // the ticket from an earlier notarization, and the old seal
        File.Delete(Path.Combine(bundle.Root, "CodeResources"));
        var signatureDirectory = Path.Combine(bundle.Root, "_CodeSignature");
        if (Directory.Exists(signatureDirectory)) Directory.Delete(signatureDirectory, recursive: true);

        MoveDirectoriesWithDots(bundle.Root, "MacOS");

        var files = new List<FileInfo>();
        var nestedBundles = new List<BundleLayout>();
        if (Deep) {
            FindCode(bundle, new DirectoryInfo(bundle.Root), "", files, nestedBundles);
        } else {
            files.AddRange(new[] { new FileInfo(Path.Combine(bundle.Root, "MacOS", UpdateMac)) }.Where(f => f.Exists));
        }

        int done = 0, total = files.Count + nestedBundles.Count + 1;
        SignFiles(files, () => progress?.Invoke(Interlocked.Increment(ref done) * 100 / total));
        foreach (var nested in nestedBundles) {
            SignBundle(nested, null);
            progress?.Invoke(++done * 100 / total);
        }

        var seal = CodeResources.Create(bundle);
        Directory.CreateDirectory(signatureDirectory);
        File.WriteAllBytes(Path.Combine(signatureDirectory, "CodeResources"), seal);

        log.Debug($"Signing bundle '{bundle.Root}'");
        _signer.Sign(bundle.MainExecutablePath, new MachOSignOptions(identifier) {
            Entitlements = MachOFile.IsExecutable(bundle.MainExecutablePath) ? entitlements : null,
            InfoPlist = File.ReadAllBytes(bundle.InfoPlistPath),
            CodeResources = seal,
        });
        progress?.Invoke(100);
    }

    private void SignFiles(List<FileInfo> files, Action onSigned)
    {
        try {
            Parallel.ForEach(files, new ParallelOptions { MaxDegreeOfParallelism = MaxParallelism }, file => {
                log.Debug($"Signing '{file.FullName}'");
                _signer.Sign(file.FullName, new MachOSignOptions(Path.GetFileNameWithoutExtension(file.Name)) {
                    Entitlements = !MachOFile.IsExecutable(file.FullName) ? null : file.Name == UpdateMac ? updateEntitlements : entitlements,
                });
                onSigned();
            });
        } catch (AggregateException ex) {
            ExceptionDispatchInfo.Throw(ex.InnerExceptions[0]); // one is enough, and its message is meant for the user
        }
    }

    /// <summary>Finds the code to sign before the main executable, but not what is in a nested bundle.</summary>
    private static void FindCode(BundleLayout bundle, DirectoryInfo directory, string prefix, List<FileInfo> files, List<BundleLayout> nestedBundles)
    {
        foreach (var entry in directory.EnumerateFileSystemInfos()) {
            var path = prefix + entry.Name;
            if (entry.LinkTarget != null || path.Equals(bundle.MainExecutable, VelopackRuntimeInfo.PathStringComparison)) continue;
            if (entry is FileInfo file) {
                if (MachOFile.IsSignable(file.FullName)) files.Add(file);
            } else if (entry.Name.Contains('.') && BundleLayout.Find(entry.FullName) is { } nested) {
                nestedBundles.Add(nested);
            } else {
                FindCode(bundle, (DirectoryInfo) entry, path + "/", files, nestedBundles);
            }
        }
    }

    /// <summary>
    /// Moves directories with a dot in their name (e.g. runtimes/osx.10.12-x64) from Contents/MacOS to Contents/Resources/MacOS and links
    /// to them, because codesign takes them for broken bundles. Files must stay, even if they are not code: .NET resolves a link to
    /// App.dll and then looks for the runtime next to its target.
    /// </summary>
    private void MoveDirectoriesWithDots(string root, string path)
    {
        var directory = new DirectoryInfo(Path.Combine(root, path));
        if (!directory.Exists) return;
        foreach (var child in directory.GetDirectories()) {
            var childPath = path + "/" + child.Name;
            if (child.LinkTarget != null) continue;
            if (!child.Name.Contains('.')) {
                MoveDirectoriesWithDots(root, childPath);
                continue;
            }

            if (!CodeResources.IsCodeLocation(childPath) || BundleLayout.Find(child.FullName) != null) continue;

            EnsureLinksStayInside(child, child.FullName);
            string source = child.FullName, target = Path.Combine(root, "Resources", childPath);
            if (Path.Exists(target)) {
                throw new UserInfoException($"'{source}' has to be moved to '{target}' so that the app can be signed, but that exists already.");
            }

            log.Info($"Moving '{childPath}' to 'Resources/{childPath}' and linking to it, as code signing requires.");
            Directory.CreateDirectory(Path.GetDirectoryName(target)!);
            Directory.Move(source, target);
            FileUtil.CreateRelativeSymlink(source, target);
        }
    }

    private static void EnsureLinksStayInside(DirectoryInfo directory, string top)
    {
        foreach (var entry in directory.EnumerateFileSystemInfos()) {
            if (UnixMetadata.GetLinkTarget(entry) is { } linkTarget) {
                var resolved = Path.GetFullPath(Path.Combine(directory.FullName, linkTarget)) + Path.DirectorySeparatorChar;
                if (!resolved.StartsWith(top + Path.DirectorySeparatorChar, VelopackRuntimeInfo.PathStringComparison)) {
                    throw new UserInfoException(
                        $"'{entry.FullName}' links to '{linkTarget}', but '{top}' has to be moved to Contents/Resources because of the dot in " +
                        "its name, which would break the link.");
                }
            } else if (entry is DirectoryInfo child) {
                EnsureLinksStayInside(child, top);
            }
        }
    }
}

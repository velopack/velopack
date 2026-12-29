using System.Runtime.Versioning;
using Microsoft.Extensions.Logging;
using Velopack.Core;
using Velopack.Core.Abstractions;
using Velopack.Packaging.Unix.Pkg;
using Velopack.Util;

namespace Velopack.Packaging.Unix.Commands;

public class OsxPackCommandRunner : PackageBuilder<OsxPackOptions, OsxPackOptionsValidator>
{
    public OsxPackCommandRunner(ILogger logger, IFancyConsole console)
        : base(RuntimeOs.OSX, logger, console)
    {
    }

    protected override string ExtractPackDir(string packDirectory)
    {
        if (packDirectory.EndsWith(".pkg", StringComparison.OrdinalIgnoreCase)) {
            Log.Warn("Extracting application bundle from .pkg installer. This is not recommended for production use.");
            var dir = Path.Combine(TempDir.FullName, "pkg_extract");
            // pkgutil also knows the formats which vpk cannot read, so it is always used where it exists
            return VelopackRuntimeInfo.IsOSX
                ? new OsxBuildTools(Log).ExtractPkgToAppBundle(packDirectory, dir)
                : FlatPackageReader.ExtractApp(packDirectory, dir, Log);
        }
        
        return packDirectory;
    }

    protected override Task<string> PreprocessPackDir(Action<int> progress, string packDir)
    {
        var packTitle = Options.PackTitle ?? Options.PackId;
        var dir = TempDir.CreateSubdirectory(packTitle + ".app");
        bool deleteAppBundle = false;
        string appBundlePath = packDir;
        if (!packDir.EndsWith(".app", StringComparison.OrdinalIgnoreCase)) {
            appBundlePath = new OsxBundleCommandRunner(Log).Bundle(Options);
            deleteAppBundle = true;
        }

        CopyFiles(new DirectoryInfo(appBundlePath), dir, progress, true);

        if (deleteAppBundle) {
            Log.Debug("Removing temporary .app bundle.");
            IoUtil.DeleteFileOrDirectoryHard(appBundlePath);
        }

        var structure = new OsxStructureBuilder(dir.FullName);
        var macosdir = structure.MacosDirectory;
        var updateMac = Path.Combine(macosdir, "UpdateMac");
        File.Delete(updateMac); // if the app came with a link here, the copy must not overwrite what it points to
        File.Copy(HelperFile.GetUpdatePath(Options.TargetRuntime, Log), updateMac);

        // Symlinked directories are not descended into, so a link cycle cannot recurse forever.
        foreach (var f in FileUtil.EnumerateFilesWithoutFollowingSymlinks(new DirectoryInfo(macosdir))) {
            if (BinDetect.IsMachOImage(f.FullName)) {
                Log.Debug(f.FullName + " is a mach-o binary, chmod as executable.");
                Chmod.ChmodFileAsExecutable(f.FullName);
            }
        }

        // An .app packed by vpk before already has these. Writing to a link would also write to what it points to.
        var manifest = Path.Combine(macosdir, "sq.version");
        var resourcesManifest = Path.Combine(structure.ResourcesDirectory, "sq.version");
        File.Delete(manifest);
        File.Delete(resourcesManifest);
        if (UseAppleTools) {
            // Files in the MacOS directory need to be signed, but codesign signs text files via xattrs, which we don't yet preserve
            // in nupkg releases. Instead we can put it in the Resources dir and symlink to it. Symlinks don't need to be signed.
            File.WriteAllText(resourcesManifest, GenerateNuspecContent());
            FileUtil.CreateRelativeSymlink(manifest, resourcesManifest);
        } else {
            // The managed signer seals it as it is. This way an app without links can be packed without the symlink privilege on Windows.
            File.WriteAllText(manifest, GenerateNuspecContent());
        }

        progress(100);
        return Task.FromResult(dir.FullName);
    }

    protected override string[] GetMainExeSearchPaths(string packDirectory, string mainExeName)
    {
        if (packDirectory.EndsWith(".app", StringComparison.OrdinalIgnoreCase)) {
            // if the user pre-bundled the app, we need to look in the Contents/MacOS directory
            return new[] { Path.Combine(packDirectory, "Contents", "MacOS", mainExeName) };
        }

        return new[] { Path.Combine(packDirectory, mainExeName) };
    }

    [SupportedOSPlatformGuard("osx")]
    private bool UseAppleTools => !OsxManagedTools.IsUsedFor(Options);

    protected override async Task CodeSign(Action<int> progress, string packDir)
    {
        if (!UseAppleTools) {
            await new OsxManagedTools(Options, Log).SignAppAsync(packDir, TempDir.FullName, progress);
        } else {
            CodeSignWithAppleTools(progress, packDir);
        }
    }

    [SupportedOSPlatform("osx")]
    private void CodeSignWithAppleTools(Action<int> progress, string packDir)
    {
        var helper = new OsxBuildTools(Log);
        var keychainPath = Options.Keychain;

        string entitlements = Options.SignEntitlements;
        if (String.IsNullOrEmpty(entitlements)) {
            Log.Info("No entitlements specified, using default: " +
                     "https://docs.microsoft.com/dotnet/core/install/macos-notarization-issues");
            entitlements = HelperFile.VelopackEntitlements;
        }

        void InnerSign(Action<int> signProgress)
        {
            if (Options.SignDisableDeep) {
                // when --signDisableDeep is used, we expect the user to have signed everything before calling velopack
                // we only need to sign what we added (UpdateMac) and then the final .app bundle
                
                Log.Warn("Code signing with --signDisableDeep means that Velopack will only sign binaries it adds, " +
                         "along with the final .app bundle. Please ensure all other binaries and frameworks are signed " +
                         "properly before calling velopack.");
                
                Log.Info("Code signing Velopack binaries...");
                var structure = new OsxStructureBuilder(packDir);
                var updateMacPath = Path.Combine(structure.MacosDirectory, "UpdateMac");
                helper.CodeSign(Options.SignAppIdentity, HelperFile.VelopackEntitlements, updateMacPath, false, keychainPath);
                signProgress(50);
                
                Log.Info("Code signing application bundle...");
                helper.CodeSign(Options.SignAppIdentity, entitlements, packDir, false, keychainPath);
                signProgress(100);
            } else {
                // dotnet macos tfm's (xamarin) incorrectly store binaries in "MonoBundle" so are not signed by --deep
                var monoBundlePath = Path.Combine(packDir, "Contents", "MonoBundle");
                if (Directory.Exists(monoBundlePath)) {
                    Log.Warn("Detected invalid Xamarin MonoBundle, fixing code signing...");
                    var files = Directory.EnumerateFiles(monoBundlePath).ToArray();
                    int processed = 0;
                    Parallel.ForEach(
                        files,
                        new ParallelOptions() { MaxDegreeOfParallelism = 4 },
                        (file) => {
                            helper.CodeSign(Options.SignAppIdentity, entitlements, file, false, keychainPath);
                            Interlocked.Increment(ref processed);
                            signProgress(Math.Min((int) (processed * 100d / files.Length), 90));
                        });
                    Thread.Sleep(100); // not sure why but things break without this
                }
                
                // sign the rest of the .app with --deep to recursively sign
                // this does not work 100% of the time, but it does work in a surprising number of cases so it is the default
                // use --signDisableDeep to disable this behavior, which requires you to sign things before calling velopack
                Log.Info("Code signing application bundle recursively (with --deep)...");
                signProgress(90);
                helper.CodeSign(Options.SignAppIdentity, entitlements, packDir, true, keychainPath);
                signProgress(100);
            }
        }
        
        if (!string.IsNullOrEmpty(Options.SignAppIdentity) && !string.IsNullOrEmpty(Options.NotaryProfile)) {
            var zipPath = Path.Combine(TempDir.FullName, "notarize.zip");
            InnerSign(CoreUtil.CreateProgressDelegate(progress, 0, 50));
            helper.CreateDittoZip(packDir, zipPath);
            progress(60);
            helper.Notarize(zipPath, Options.NotaryProfile, keychainPath);
            progress(90);
            helper.Staple(packDir);
            progress(95);
            helper.SpctlAssessCode(packDir);
            File.Delete(zipPath);
            progress(100);
        } else if (!string.IsNullOrEmpty(Options.SignAppIdentity)) {
            Log.Warn("Package will be signed but not notarized. Missing the --notaryProfile option.");
            InnerSign(progress);
            progress(100);
        } else {
            Log.Warn("Package will not be signed or notarized. Missing the --signAppIdentity and --notaryProfile options.");
        }
    }

    protected override async Task CreateSetupPackage(Action<int> progress, string releasePkg, string packDir, string pkgPath,
        Func<string, VelopackAssetType, string> createAsset)
    {
        // create installer package, sign and notarize
        if (!Options.NoInst) {
            Dictionary<string, string> pkgContent = new() {
                {"welcome", Options.InstWelcome },
                {"license", Options.InstLicense },
                {"readme", Options.InstReadme },
                {"conclusion", Options.InstConclusion },
            };

            var packTitle = Options.PackTitle ?? Options.PackId;
            var packId = Options.PackId;

            if (!UseAppleTools) {
                await new OsxManagedTools(Options, Log).CreateInstallerPkgAsync(packDir, packTitle, packId, pkgContent, pkgPath, progress);
                return;
            }

            var helper = new OsxBuildTools(Log);
            if (!string.IsNullOrEmpty(Options.SignInstallIdentity) && !string.IsNullOrEmpty(Options.NotaryProfile)) {
                helper.CreateInstallerPkg(packDir, packTitle, packId, pkgContent, pkgPath, Options.SignInstallIdentity, CoreUtil.CreateProgressDelegate(progress, 0, 60));
                progress(-1); // indeterminate
                helper.Notarize(pkgPath, Options.NotaryProfile, Options.Keychain);
                progress(80);
                helper.Staple(pkgPath);
                progress(90);
                helper.SpctlAssessInstaller(pkgPath);
            } else {
                Log.Warn("Package installer (.pkg) will not be Notarized. " +
                         "This is supported with the --signInstallIdentity and --notaryProfile arguments.");
                helper.CreateInstallerPkg(packDir, packTitle, packId, pkgContent, pkgPath, Options.SignInstallIdentity, progress);
            }
        }
        progress(100);
    }

    protected override Task CreatePortablePackage(Action<int> progress, string packDir, string outputPath)
    {
        progress(-1); // indeterminate
        if (!UseAppleTools) {
            new OsxManagedTools(Options, Log).CreateZip(packDir, outputPath);
        } else {
            new OsxBuildTools(Log).CreateDittoZip(packDir, outputPath);
        }

        progress(100);
        return Task.CompletedTask;
    }
}
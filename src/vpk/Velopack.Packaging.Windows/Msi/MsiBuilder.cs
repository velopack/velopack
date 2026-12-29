using System.Globalization;
using System.Reflection;
using System.Runtime.Versioning;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml;
using HandlebarsDotNet;
using Markdig;
using Microsoft.Extensions.Logging;
using Velopack.Core;
using Velopack.Packaging.Rtf;
using Velopack.Packaging.Windows.Commands;
using Velopack.Util;
using Velopack.Windows;

namespace Velopack.Packaging.Windows.Msi;

public static class MsiBuilder
{
    private static readonly string[] DialogFiles = [
        "WelcomeDlg.wxs", "ExitDialog.wxs", "VerifyReadyDlg.wxs", "ProgressDlg.wxs",
        "PrepareDlg.wxs", "LicenseAgreementDlg.wxs", "InstallScopeDlg.wxs",
        "MaintenanceWelcomeDlg.wxs", "MaintenanceTypeDlg.wxs", "BrowseDlg.wxs",
        "InvalidDirDlg.wxs", "DiskCostDlg.wxs", "ErrorDlg.wxs", "FatalError.wxs",
        "UserExit.wxs", "FilesInUse.wxs", "MsiRMFilesInUse.wxs", "ResumeDlg.wxs",
        "CancelDlg.wxs", "OutOfRbDiskDlg.wxs", "OutOfDiskDlg.wxs",
        "ReadmeDlg.wxs",
    ];

    public static string GenerateWixTemplate(MsiTemplateData data)
    {
        if (data is null)
            throw new ArgumentNullException(nameof(data));

        var templateContent = GetResourceContent("MsiTemplate.hbs");
        var template = Handlebars.Compile(templateContent);

        // The WiX preprocessor expands $(...) in our values (eg. a pack title), and reads $$ as a literal $.
        // The template itself does not use any preprocessor variables.
        return template(data).Replace("$", "$$");
    }

    private static string GetPlainTextMessage(string? filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath))
            return "";

        if (!File.Exists(filePath))
            throw new FileNotFoundException("File not found", filePath);

        var extension = Path.GetExtension(filePath);
        var content = File.ReadAllText(filePath, Encoding.UTF8);

        // if extension is .md render it to plain text
        if (extension.Equals(".md", StringComparison.OrdinalIgnoreCase)) {
            content = Markdown.ToPlainText(content);
        } else if (extension.Equals(".txt", StringComparison.OrdinalIgnoreCase)) {
            // do nothing but it's valid
        } else {
            throw new ArgumentException("Installer plain-text messages must be .md or .txt", nameof(filePath));
        }

        return FormatXmlMessage(content);
    }

    private static string GetRtfPath(string? filePath, string outputFileName, DirectoryInfo tempDir)
    {
        if (string.IsNullOrWhiteSpace(filePath))
            return "";

        if (!File.Exists(filePath))
            throw new FileNotFoundException("File not found", filePath);

        var extension = Path.GetExtension(filePath);
        var content = File.ReadAllText(filePath, Encoding.UTF8);

        if (extension.Equals(".md", StringComparison.OrdinalIgnoreCase)
            || extension.Equals(".txt", StringComparison.OrdinalIgnoreCase)) {
            filePath = Path.Combine(tempDir.FullName, outputFileName);
            using var writer = new StreamWriter(filePath);
            var renderer = new RtfRenderer(writer);
            renderer.WriteRtfStart();
            _ = Markdown.Convert(content, renderer);
            renderer.WriteRtfEnd();
        } else if (extension.Equals(".rtf", StringComparison.OrdinalIgnoreCase)) {
            // do nothing but it's valid
        } else {
            throw new ArgumentException("Installer rich-text content must be .txt, .md, or .rtf", nameof(filePath));
        }

        return filePath;
    }

    public static string SanitizeDirectoryString(string name)
        => string.Join("_", name.Split(Path.GetInvalidPathChars()));

    // In MSI "Formatted" columns (shortcut targets, registry keys/values, etc.), square brackets
    // delimit property references, so literal brackets must be written as [\[] and [\]].
    public static string EscapeMsiFormattedString(string value)
    {
        if (string.IsNullOrEmpty(value))
            return value;

        StringBuilder sb = new(value.Length);
        foreach (var c in value) {
            switch (c) {
            case '[':
                sb.Append(@"[\[]");
                break;
            case ']':
                sb.Append(@"[\]]");
                break;
            default:
                sb.Append(c);
                break;
            }
        }

        return sb.ToString();
    }

    public static string FormatXmlMessage(string message)
    {
        if (string.IsNullOrWhiteSpace(message))
            return "";

        StringBuilder sb = new();
        XmlWriterSettings settings = new() {
            ConformanceLevel = ConformanceLevel.Fragment,
            NewLineHandling = NewLineHandling.None,
        };
        using XmlWriter writer = XmlWriter.Create(sb, settings);
        writer.WriteString(message);
        writer.Flush();
        var rv = sb.ToString();
        rv = rv.Replace("\"", "&quot;");
        rv = rv.Replace("\r\n", "&#xD;&#xA;").Replace("\r", "&#xD;").Replace("\n", "&#xA;");
        return rv;
    }

    public static MsiTemplateData ConvertOptionsToTemplateData(DirectoryInfo portableDir, ShortcutLocation shortcuts,
        string runtimeDeps, WindowsPackOptions options)
    {
        // WiX Identifiers may contain ASCII characters A-Z, a-z, digits, underscores (_), or
        // periods(.). Every identifier must begin with either a letter or an underscore.
        var wixId = Regex.Replace(options.PackId, @"[^\w\.]", "_");
        if (char.GetUnicodeCategory(wixId[0]) == UnicodeCategory.DecimalDigitNumber)
            wixId = "_" + wixId;

        var parsedVersion = SemanticVersion.Parse(options.PackVersion);
        var msiVersion = options.MsiVersionOverride;
        if (string.IsNullOrWhiteSpace(msiVersion)) {
            msiVersion = $"{parsedVersion.Major}.{parsedVersion.Minor}.{parsedVersion.Patch}.0";
        }
        
        return new MsiTemplateData() {
            WixId = wixId,
            AppId = options.PackId,
            AppPublisher = options.PackAuthors ?? options.PackId,
            AppTitle = options.PackTitle ?? options.PackId,
            AppMsiVersion = msiVersion,
            AppVersion = parsedVersion.ToFullString(),
            SourceDirectoryPath = portableDir.FullName,
            Is64Bit = options.TargetRuntime!.Architecture is not RuntimeCpu.x86 and not RuntimeCpu.Unknown,
            IsArm64 = options.TargetRuntime.Architecture is RuntimeCpu.arm64,
            InstallForAllUsers = options.InstLocation.HasFlag(InstallLocation.PerMachine),
            InstallForCurrentUser = options.InstLocation.HasFlag(InstallLocation.PerUser),
            UpgradeCodeGuid = GuidUtil.CreateGuidFromHash($"{options.PackId}:UpgradeCode").ToString(),
            ComponentGenerationSeedGuid = GuidUtil.CreateGuidFromHash($"{options.PackId}:INSTALLFOLDER").ToString(),
            IconPath = options.Icon,
            StubFileName = (options.PackTitle ?? options.PackId) + ".exe",
            MainExeFileName = options.EntryExecutableName!,
            NoStub = options.NoStub,
            DesktopShortcut = shortcuts.HasFlag(ShortcutLocation.Desktop),
            StartMenuShortcut = shortcuts.HasFlag(ShortcutLocation.StartMenu),
            StartMenuRootShortcut = shortcuts.HasFlag(ShortcutLocation.StartMenuRoot),
            StartupShortcut = shortcuts.HasFlag(ShortcutLocation.Startup),
            RustNativeModulePath = HelperFile.GetWixNativeModulePath(options.TargetRuntime),
            BannerBmpPath = options.MsiTopBanner,
            DialogBmpPath = options.MsiDialogBackground,
            RuntimeDependencies = runtimeDeps,
            ConclusionMessage = GetPlainTextMessage(options.InstConclusion),
            ReadmeRtfFilePath = GetRtfPath(options.InstReadme, "rendered_readme.rtf", portableDir.Parent!),
            WelcomeMessage = GetPlainTextMessage(options.InstWelcome),
            LicenseRtfFilePath = GetRtfPath(options.InstLicense, "rendered_license.rtf", portableDir.Parent!),
        };
    }

    [SupportedOSPlatform("windows")]
    public static void CompileWixMsi(ILogger Log, MsiTemplateData data, Action<int> progress, string outputFilePath)
    {
        var wixArch = data.IsArm64 ? "arm64" : data.Is64Bit ? "x64" : "x86";
        Log.Info($"Configuring WiX in {wixArch} mode");

        using var _1 = TempUtil.GetTempDirectory(out var outputDir);
        var wixId = data.WixId;
        var wxsPath = Path.Combine(outputDir, wixId + ".wxs");

        if (!data.HasBannerBmp) data.BannerBmpPath = ExtractResource("banner.bmp", outputDir);
        if (!data.HasDialogBmp) data.DialogBmpPath = ExtractResource("dialog.bmp", outputDir);
        data.ExclamIcoPath = ExtractResource("exclam.ico", outputDir);
        data.UpIcoPath = ExtractResource("up.ico", outputDir);
        data.NewIcoPath = ExtractResource("new.ico", outputDir);

        var wxsContent = GenerateWixTemplate(data);
        File.WriteAllText(wxsPath, wxsContent, Encoding.UTF8);

        var dialogPaths = new List<string>();
        foreach (var dialogFile in DialogFiles) {
            var content = GetResourceContent(dialogFile);
            var dialogPath = Path.Combine(outputDir, dialogFile);
            File.WriteAllText(dialogPath, content, Encoding.UTF8);
            dialogPaths.Add(dialogPath);
        }

        progress(30);

        Log.Info("Compiling WiX Template");

        var allSources = $"\"{wxsPath}\" {string.Join(" ", dialogPaths.Select(p => $"\"{p}\""))}";
        var buildCommand =
            $"\"{HelperFile.WixPath}\" build -arch {wixArch} -outputType Package " +
            $"-pdbType none -out \"{outputFilePath}\" {allSources}";

        _ = Exe.RunHostedCommand(buildCommand);

        progress(100);
    }

    private static string ExtractResource(string resourceName, string outputDir)
    {
        var assy = Assembly.GetExecutingAssembly();
        var suffix = "." + resourceName;
        var resourceNameFull = assy.GetManifestResourceNames().SingleOrDefault(name => name.EndsWith(suffix) || name == resourceName);
        if (string.IsNullOrEmpty(resourceNameFull))
            throw new InvalidOperationException($"Resource '{resourceName}' not found in assembly.");

        var outputPath = Path.Combine(outputDir, resourceName);
        using var stream = assy.GetManifestResourceStream(resourceNameFull)!;
        using var fs = File.Create(outputPath);
        stream.CopyTo(fs);
        return outputPath;
    }

    private static string GetResourceContent(string resourceName)
    {
        var assy = Assembly.GetExecutingAssembly();

        string[] manifestResourceNames = assy.GetManifestResourceNames();
        var suffix = "." + resourceName;
        string? resourceNameFull = manifestResourceNames.SingleOrDefault(name => name.EndsWith(suffix) || name == resourceName);
        if (string.IsNullOrEmpty(resourceNameFull))
            throw new InvalidOperationException(
                $"Resource '{resourceName}' not found in assembly. Available resources: {string.Join(", ", manifestResourceNames)}");

        using var stream = assy.GetManifestResourceStream(resourceNameFull);
        if (stream == null)
            throw new InvalidOperationException($"Resource '{resourceName}' not found in assembly.");

        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }
}
using Velopack.Packaging.Abstractions;

namespace Velopack.Packaging.Windows.Commands;

public class WindowsPackOptions : WindowsReleasifyOptions, INugetPackCommand, IPackOptions
{
    // Validator ensures that PackId is not null or empty.
    public string PackId { get; set; } = null!;

    // Validator ensures that PackVersion is not null or empty.
    public string PackVersion { get; set; } = null!;

    // Validator ensures that PackDirectory is not null or empty.
    public string PackDirectory { get; set; } = null!;

    public string? PackAuthors { get; set; }

    public string? PackTitle { get; set; }

    public string? ReleaseNotes { get; set; }

    public string? Exclude { get; set; } = @".*\.pdb";

    public bool NoDefaultExclude { get; set; }

    public bool NoPortable { get; set; }

    public bool NoInst { get; set; }

    public bool NoStub { get; set; }

    public string? Shortcuts { get; set; } = "Desktop,StartMenuRoot";

    public string? InstWelcome { get; set; }

    public string? InstReadme { get; set; }

    public string? InstLicense { get; set; }

    public string? InstConclusion { get; set; }

    public InstallLocation InstLocation { get; set; } = InstallLocation.Either;

    public string? MsiTopBanner { get; set; }
    public string? MsiDialogBackground { get; set; }

    public bool BuildMsi { get; set; }

    public string? MsiVersionOverride { get; set; }

    public string? Aumid { get; set; }
}

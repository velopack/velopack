namespace Velopack.Vpk.Commands.Packaging;

public class OsxPackCommand : OsxBundleCommand
{
    public string InstWelcome { get; private set; }

    public string InstReadme { get; private set; }

    public string InstLicense { get; private set; }

    public string InstConclusion { get; private set; }

    public string SignAppIdentity { get; private set; }

    public string SignInstallIdentity { get; private set; }

    public string SignEntitlements { get; private set; }
    
    public bool SignDisableDeep { get; private set; }

    public string NotaryProfile { get; private set; }

    public string Keychain { get; private set; }

    public string SignP12File { get; private set; }

    public string SignInstallP12File { get; private set; }

    public string SignP12PasswordFile { get; private set; }

    public string SignTimestampUrl { get; private set; }

    public string NotaryKeyFile { get; private set; }

    public string NotaryKeyId { get; private set; }

    public string NotaryIssuer { get; private set; }

    public OsxPackCommand()
        : base("pack", "Converts application files into a release and installer.")
    {
        AddOption<FileInfo>((v) => InstWelcome = v.ToFullNameOrNull(), ["--instWelcome"])
            .SetDescription("Set the installer package welcome content.")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => InstReadme = v.ToFullNameOrNull(), ["--instReadme"])
            .SetDescription("Set the installer package readme content.")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => InstLicense = v.ToFullNameOrNull(), ["--instLicense"])
            .SetDescription("Set the installer package license content.")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => InstConclusion = v.ToFullNameOrNull(), ["--instConclusion"])
            .SetDescription("Set the installer package conclusion content.")
            .SetArgumentHelpName("PATH");

        AddOption<string>((v) => SignAppIdentity = v, ["--signAppIdentity"])
            .SetDescription("The subject name of the cert in the keychain to use for app code signing (macOS only).")
            .SetArgumentHelpName("SUBJECT");

        AddOption<string>((v) => SignInstallIdentity = v, ["--signInstallIdentity"])
            .SetDescription("The subject name of the cert in the keychain to use for installation packages (macOS only).")
            .SetArgumentHelpName("SUBJECT");

        AddOption<FileInfo>((v) => SignEntitlements = v.ToFullNameOrNull(), ["--signEntitlements"])
            .SetDescription("Path to entitlements file for hardened runtime signing.")
            .SetArgumentHelpName("PATH");

        AddOption<bool>((v) => SignDisableDeep = v, ["--signDisableDeep"])
            .SetDescription("Disable deep signing, requires you to pre-sign your binaries.");

        AddOption<string>((v) => NotaryProfile = v, ["--notaryProfile"])
            .SetDescription("Name of profile containing Apple credentials stored with notarytool (macOS only).")
            .SetArgumentHelpName("NAME");

        AddOption<FileInfo>((v) => Keychain = v.ToFullNameOrNull(), ["--keychain"])
            .SetDescription("Path to keychain file to use for codesign and notarytool.")
            .SetArgumentHelpName("PATH")
            .SetHidden(true);

        AddOption<FileInfo>((v) => SignP12File = v.ToFullNameOrNull(), ["--signP12File"])
            .SetDescription("A .p12 with a Developer ID Application cert and key for app code signing, usable on any OS.")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => SignInstallP12File = v.ToFullNameOrNull(), ["--signInstallP12File"])
            .SetDescription("A .p12 with a Developer ID Installer cert and key for installation packages, usable on any OS.")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => SignP12PasswordFile = v.ToFullNameOrNull(), ["--signP12PasswordFile"])
            .SetDescription("A text file with the password of the .p12 file(s).")
            .SetArgumentHelpName("PATH");

        AddOption<string>((v) => SignTimestampUrl = v, ["--signTimestampUrl"])
            .SetDescription("RFC 3161 server to use with a .p12 instead of Apple's, or 'none'.")
            .SetArgumentHelpName("URL")
            .SetHidden(true);

        AddOption<FileInfo>((v) => NotaryKeyFile = v.ToFullNameOrNull(), ["--notaryKeyFile"])
            .SetDescription("App Store Connect API key (.p8) to notarize with, usable on any OS.")
            .SetArgumentHelpName("PATH");

        AddOption<string>((v) => NotaryKeyId = v, ["--notaryKeyId"])
            .SetDescription("The ID of the App Store Connect API key.")
            .SetArgumentHelpName("ID");

        AddOption<string>((v) => NotaryIssuer = v, ["--notaryIssuer"])
            .SetDescription("The issuer ID of the App Store Connect API key (not needed for individual keys).")
            .SetArgumentHelpName("ID");
    }
}
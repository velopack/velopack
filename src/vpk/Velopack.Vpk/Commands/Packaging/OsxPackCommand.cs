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
            .SetDescription("The subject name of the cert to use for app code signing.")
            .SetArgumentHelpName("SUBJECT");

        AddOption<string>((v) => SignInstallIdentity = v, ["--signInstallIdentity"])
            .SetDescription("The subject name of the cert to use for installation packages.")
            .SetArgumentHelpName("SUBJECT");

        AddOption<FileInfo>((v) => SignEntitlements = v.ToFullNameOrNull(), ["--signEntitlements"])
            .SetDescription("Path to entitlements file for hardened runtime signing.")
            .SetArgumentHelpName("PATH");

        AddOption<bool>((v) => SignDisableDeep = v, ["--signDisableDeep"])
            .SetDescription("Disable deep signing, requires you to pre-sign your binaries.");

        AddOption<string>((v) => NotaryProfile = v, ["--notaryProfile"])
            .SetDescription("Name of profile containing Apple credentials stored with notarytool.")
            .SetArgumentHelpName("NAME");

        AddOption<FileInfo>((v) => Keychain = v.ToFullNameOrNull(), ["--keychain"])
            .SetDescription("Path to keychain file to use for codesign and notarytool.")
            .SetArgumentHelpName("PATH")
            .SetHidden(true);

        AddOption<FileInfo>((v) => SignP12File = v.ToFullNameOrNull(), ["--signP12File"])
            .SetDescription("Developer ID Application certificate file, for signing without a keychain (on any OS).")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => SignInstallP12File = v.ToFullNameOrNull(), ["--signInstallP12File"])
            .SetDescription("Developer ID Installer certificate file, for signing the .pkg without a keychain.")
            .SetArgumentHelpName("PATH");

        AddOption<FileInfo>((v) => SignP12PasswordFile = v.ToFullNameOrNull(), ["--signP12PasswordFile"])
            .SetDescription("File containing the password of the certificate files.")
            .SetArgumentHelpName("PATH");

        AddOption<string>((v) => SignTimestampUrl = v, ["--signTimestampUrl"])
            .SetDescription("Timestamp server for certificate files, or 'none'. Defaults to Apple's.")
            .SetArgumentHelpName("URL")
            .SetHidden(true);

        AddOption<FileInfo>((v) => NotaryKeyFile = v.ToFullNameOrNull(), ["--notaryKeyFile"])
            .SetDescription("App Store Connect API key (.p8) to notarize with.")
            .SetArgumentHelpName("PATH");

        AddOption<string>((v) => NotaryKeyId = v, ["--notaryKeyId"])
            .SetDescription("The id of the App Store Connect API key.")
            .SetArgumentHelpName("ID");

        AddOption<string>((v) => NotaryIssuer = v, ["--notaryIssuer"])
            .SetDescription("The issuer id of the App Store Connect API key.")
            .SetArgumentHelpName("UUID");
    }
}
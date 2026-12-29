using FluentValidation;
using Velopack.Core.Validation;

namespace Velopack.Packaging.Unix.Commands;

public sealed class OsxPackOptionsValidator : OsxBundleOptionsValidator<OsxPackOptions>
{
    public OsxPackOptionsValidator()
    {
        RuleFor(x => x.Channel).MustBeValidNuGetId();
        RuleFor(x => x.TargetRuntime).MustBeSupportedRid();
        RuleFor(x => x.ReleaseNotes).MustBeExistingFile();
        RuleFor(x => x.Exclude).MustBeValidRegex();
        RuleFor(x => x.NoPortable)
            .Must((opt, noPortable) => !(noPortable && opt.NoInst))
            .WithMessage("Cannot use 'noPortable' and 'noInst' options together, please choose one.");
        RuleFor(x => x.InstWelcome).MustBeExistingFile();
        RuleFor(x => x.InstReadme).MustBeExistingFile();
        RuleFor(x => x.InstLicense).MustBeExistingFile();
        RuleFor(x => x.InstConclusion).MustBeExistingFile();
        RuleFor(x => x.SignEntitlements).MustBeExistingFile().MustHaveExtension(".entitlements");
        RuleFor(x => x.Keychain).MustBeExistingFile();

        // Certificates are either in a keychain, which only Apple's tools can use, or in files.
        const string keychainOptions = "signAppIdentity, signInstallIdentity, notaryProfile and keychain";
        RuleFor(x => x)
            .Must(x => VelopackRuntimeInfo.IsOSX || !UsesKeychain(x))
            .WithMessage($"{keychainOptions} are only supported on macOS. Please use signP12File, signInstallP12File and notaryKeyFile instead.");
        RuleFor(x => x)
            .Must(x => !UsesKeychain(x) || !UsesFiles(x))
            .WithMessage($"Cannot combine {keychainOptions} with certificate or key files, please choose one.");

        RuleFor(x => x.SignP12File).MustBeExistingFile();
        RuleFor(x => x.SignInstallP12File).MustBeExistingFile();
        RuleFor(x => x.SignP12PasswordFile).MustBeExistingFile();
        RuleFor(x => x.NotaryKeyFile).MustBeExistingFile().MustHaveExtension(".p8");
        RuleFor(x => x.SignTimestampUrl).MustBeValidHttpUri().When(x => x.SignTimestampUrl != OsxPackOptions.NoTimestamp);
        RuleFor(x => x) // not NotEmpty(), which the help shows as a required option
            .Must(x => !UsesFiles(x) || !String.IsNullOrEmpty(x.SignP12File))
            .WithMessage("'signP12File' is required to use 'signInstallP12File', 'signP12PasswordFile', 'signTimestampUrl' or a notary key.");
        RuleFor(x => x)
            .Must(x => String.IsNullOrEmpty(x.NotaryKeyFile) == String.IsNullOrEmpty(x.NotaryKeyId))
            .WithMessage("'notaryKeyFile' and 'notaryKeyId' must be used together.");
        RuleFor(x => x.NotaryIssuer)
            .Must((opt, issuer) => String.IsNullOrEmpty(issuer) || !String.IsNullOrEmpty(opt.NotaryKeyFile))
            .WithMessage("'notaryIssuer' requires 'notaryKeyFile'.");
        RuleFor(x => x.SignTimestampUrl)
            .Must((opt, url) => url != OsxPackOptions.NoTimestamp || String.IsNullOrEmpty(opt.NotaryKeyFile))
            .WithMessage("Apple only notarizes signatures with a timestamp, so 'signTimestampUrl' cannot be 'none'.");
    }

    private static bool UsesKeychain(OsxPackOptions x)
    {
        return new[] { x.SignAppIdentity, x.SignInstallIdentity, x.NotaryProfile, x.Keychain }.Any(v => !String.IsNullOrEmpty(v));
    }

    private static bool UsesFiles(OsxPackOptions x)
    {
        string[] options = [
            x.SignP12File, x.SignInstallP12File, x.SignP12PasswordFile, x.SignTimestampUrl, x.NotaryKeyFile, x.NotaryKeyId, x.NotaryIssuer,
        ];
        return options.Any(v => !String.IsNullOrEmpty(v));
    }
}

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
        RuleFor(x => x.SignP12File).MustBeExistingFile();
        RuleFor(x => x.SignInstallP12File).MustBeExistingFile();
        RuleFor(x => x.SignP12PasswordFile).MustBeExistingFile().NotEmpty()
            .When(x => x.SignP12File != null || x.SignInstallP12File != null);
        RuleFor(x => x.NotaryKeyFile).MustBeExistingFile();
        RuleFor(x => x.NotaryKeyId).NotEmpty().When(x => x.NotaryKeyFile != null);
        RuleFor(x => x.NotaryIssuer).NotEmpty().When(x => x.NotaryKeyFile != null);
        RuleFor(x => x).Must(x => String.IsNullOrEmpty(x.SignAppIdentity ?? x.SignInstallIdentity ?? x.NotaryProfile ?? x.Keychain))
            .When(x => OsxCrossTools.IsUsedFor(x))
            .WithMessage("Keychain options need Apple's tools. Use --signP12File, --signInstallP12File and --notaryKeyFile instead.");
    }
}

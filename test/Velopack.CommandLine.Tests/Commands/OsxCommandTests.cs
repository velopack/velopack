using System.CommandLine;
using Velopack.Core.Validation;
using Velopack.Packaging.Unix.Commands;
using Velopack.Vpk;
using Velopack.Vpk.Commands;
using Velopack.Vpk.Commands.Packaging;

namespace Velopack.CommandLine.Tests.Commands;

public class OsxPackCommandTests : BaseCommandTests<OsxPackCommand>
{
    [Theory]
    [InlineData("--signP12File", nameof(OsxPackOptions.SignP12File), true)]
    [InlineData("--signInstallP12File", nameof(OsxPackOptions.SignInstallP12File), true)]
    [InlineData("--signP12PasswordFile", nameof(OsxPackOptions.SignP12PasswordFile), true)]
    [InlineData("--signTimestampUrl", nameof(OsxPackOptions.SignTimestampUrl), false)]
    [InlineData("--notaryKeyFile", nameof(OsxPackOptions.NotaryKeyFile), true)]
    [InlineData("--notaryKeyId", nameof(OsxPackOptions.NotaryKeyId), false)]
    [InlineData("--notaryIssuer", nameof(OsxPackOptions.NotaryIssuer), false)]
    [InlineData("--signAppIdentity", nameof(OsxPackOptions.SignAppIdentity), false)]
    [InlineData("--notaryProfile", nameof(OsxPackOptions.NotaryProfile), false)]
    public void SigningOptionIsMappedOnEveryOs(string option, string property, bool isPath)
    {
        var command = new OsxPackCommand();
        ParseResult result = command.ParseAndApply(GetRequiredDefaultOptions() + option + " value");

        Assert.Empty(result.Errors);
        var options = OptionMapper.Map<OsxPackOptions>(command);
        Assert.Equal(isPath ? Path.GetFullPath("value") : "value", typeof(OsxPackOptions).GetProperty(property)!.GetValue(options));
    }

    [Fact]
    public void HelpOnlyMarksWhatIsAlwaysRequired()
    {
        var command = new OsxPackCommand();
        command.ApplyRequiredHints(new OsxPackOptionsValidator().GetRequiredProperties());

        var required = command.Options.Where(o => o.IsRequiredHint()).Select(o => o.Name).Order(StringComparer.Ordinal);
        Assert.Equal(["--packDir", "--packId", "--packVersion"], required);
    }

    protected override string GetRequiredDefaultOptions()
    {
        DirectoryInfo packDir = CreateTempDirectory();
        CreateTempFile(packDir);
        return $"-u Clowd.Squirrel -v 1.0.0 -p \"{packDir.FullName}\" -e MyApp ";
    }
}

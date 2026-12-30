#nullable enable
namespace Velopack.Tests;

/// <summary> Preparing an update is one module: this pins who may use it, and what it uses. </summary>
public class ModuleBoundaryTests
{
    private static readonly string LibDir = Path.Combine(PathHelper.GetProjectDir(), "src", "lib-csharp");

    private static string[] FilesThatContain(string text, string folder = "")
    {
        return Directory.GetFiles(Path.Combine(LibDir, folder), "*.cs", SearchOption.AllDirectories)
            .Where(file => !file.Contains(Path.DirectorySeparatorChar + "obj" + Path.DirectorySeparatorChar) && File.ReadAllText(file).Contains(text))
            .Select(file => Path.GetRelativePath(LibDir, file).Replace('\\', '/'))
            .Order(StringComparer.Ordinal)
            .ToArray();
    }

    [Fact]
    public void OnlyTheEntryPointsPrepareAndApplyUpdates()
    {
        // CompiledJson has the serializer of the record, and TempUtil checks the owner of its folder like that of the store
        Assert.Equal(
            ["Locators/VelopackLocator.cs", "UpdateExe.cs", "UpdateManager.cs", "Util/CompiledJson.cs", "Util/TempUtil.cs", "VelopackApp.cs"],
            FilesThatContain("using Velopack.Staging;"));
        foreach (var type in new[] { "UpdateDownloader", "StageRunner", "RangeFetcher", "LegacyUpdater", "PendingUpdate" }) {
            Assert.Empty(FilesThatContain(type, "Locators"));
            Assert.Empty(FilesThatContain(type, "Sources"));
        }
    }

    [Fact]
    public void StagingKnowsNoKindOfSource()
    {
        foreach (var type in new[] { "HttpClient", "FileDownloader", "WebSource", "FileSource", "GitBase", "FlowSource", "HttpRangeReader" }) {
            Assert.DoesNotContain(FilesThatContain(type), file => file.StartsWith("Staging/"));
        }
    }
}

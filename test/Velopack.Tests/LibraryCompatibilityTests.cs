using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;

namespace Velopack.Tests;

public class LibraryCompatibilityTests
{
    [Fact]
    public void LibraryDoesNotReferenceValueTuple()
    {
        // System.ValueTuple is not part of every .NET Framework version Velopack may be loaded on, and a missing
        // System.ValueTuple.dll crashes the app inside VelopackApp.Run(). Scan type references rather than reflecting
        // over members so tuples that only appear in method bodies (locals, deconstruction) are also caught.
        // Read lib-csharp's own build output: code coverage on Linux/macOS rewrites the copy in this test's bin directory,
        // and the injected tracking code references ValueTuple.
        var tfmDir = new DirectoryInfo(AppContext.BaseDirectory);
        var assemblyName = Path.GetFileName(typeof(UpdateManager).Assembly.Location);
        var assemblyPath = Path.Combine(PathHelper.GetProjectDir(), "build", tfmDir.Parent!.Name, tfmDir.Name, assemblyName);
        using var stream = File.OpenRead(assemblyPath);
        using var peReader = new PEReader(stream);
        var metadata = peReader.GetMetadataReader();

        var tupleReferences = metadata.TypeReferences
            .Select(h => metadata.GetTypeReference(h))
            .Where(t => metadata.GetString(t.Namespace) == "System" && metadata.GetString(t.Name).StartsWith("ValueTuple"))
            .Select(t => metadata.GetString(t.Name))
            .ToArray();

        Assert.Empty(tupleReferences);
    }
}

using System.Linq;
using System.Reflection;

#nullable enable
internal static class SampleHelper
{
    public static string? GetReleasesDir() => Assembly.GetEntryAssembly()?
        .GetCustomAttributes<AssemblyMetadataAttribute>()
        .Single(x => x.Key == "VelopackSampleReleaseDir").Value;
}

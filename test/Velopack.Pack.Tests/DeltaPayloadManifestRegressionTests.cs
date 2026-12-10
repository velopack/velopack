using System.IO.Compression;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Velopack.Core;
using Velopack.Packaging.Commands;
using Velopack.Packaging.Compression;
using Velopack.Packaging.Windows.Commands;
using Velopack.TestCommon;
using Velopack.Util;
using Velopack.Vpk;
using Velopack.Vpk.Logging;

namespace Velopack.Pack.Tests;

[SupportedOSPlatform("windows")]
public class DeltaPayloadManifestRegressionTests(ITestOutputHelper output)
{
    [Fact]
    public async Task ReconstructedDeltaContainsTargetManifestMatchingEveryPayloadFile()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");

        using var logger = output.BuildLoggerFor<DeltaPayloadManifestRegressionTests>();
        using var input = TempUtil.GetTempDirectory(out var inputDir);
        using var releases = TempUtil.GetTempDirectory(out var releaseDir);
        PathHelper.CopyRustAssetTo("testapp.exe", inputDir);
        var dataDir = Directory.CreateDirectory(Path.Combine(inputDir, "data")).FullName;
        File.WriteAllText(Path.Combine(dataDir, "unchanged.txt"), "unchanged");
        File.WriteAllText(Path.Combine(dataDir, "changed.txt"), "old content");
        File.WriteAllText(Path.Combine(dataDir, "removed.txt"), "removed content");
        var id = "DeltaManifestRegression-" + Guid.NewGuid().ToString("N");

        async Task Pack(string version)
        {
            await WindowsTestHelper.GetPackRunner(logger).Run(new WindowsPackOptions {
                EntryExecutableName = "testapp.exe",
                ReleaseDir = new DirectoryInfo(releaseDir),
                PackId = id,
                PackVersion = version,
                TargetRuntime = RID.Parse("win-x64"),
                PackDirectory = inputDir,
                DeltaMode = DeltaMode.BestSpeed,
                NoInst = true,
            });
        }

        await Pack("1.0.0");
        File.WriteAllText(Path.Combine(dataDir, "changed.txt"), "new content");
        File.Delete(Path.Combine(dataDir, "removed.txt"));
        File.WriteAllText(Path.Combine(dataDir, "added.txt"), "added content");
        await Pack("2.0.0");

        var oldPackage = Path.Combine(releaseDir, $"{id}-1.0.0-full.nupkg");
        var targetPackage = Path.Combine(releaseDir, $"{id}-2.0.0-full.nupkg");
        var deltaPackage = Path.Combine(releaseDir, $"{id}-2.0.0-delta.nupkg");
        Assert.True(File.Exists(deltaPackage), "The second pack must generate a delta.");

        // A pre-manifest full package is a valid base for the same payload delta.
        var legacyBase = Path.Combine(releaseDir, "legacy-base.nupkg");
        File.Copy(oldPackage, legacyBase);
        using (var legacy = ZipFile.Open(legacyBase, ZipArchiveMode.Update)) {
            var oldManifest = Assert.Single(legacy.Entries, e => e.FullName == "velopack.payload.v1.json");
            oldManifest.Delete();
        }

        using var target = ZipFile.OpenRead(targetPackage);
        var targetManifestEntry = Assert.Single(target.Entries, e => e.FullName == "velopack.payload.v1.json");
        string targetManifest;
        using (var reader = new StreamReader(targetManifestEntry.Open(), Encoding.UTF8)) {
            targetManifest = await reader.ReadToEndAsync();
        }

        foreach (var (basePackage, outputName) in new[] {
            (oldPackage, "reconstructed.nupkg"),
            (legacyBase, "legacy-reconstructed.nupkg"),
        }) {
            var reconstructedPath = Path.Combine(releaseDir, outputName);
            var runner = new DeltaPatchCommandRunner(logger, new BasicConsole(logger, new VelopackDefaults(false)));
            await runner.Run(new DeltaPatchOptions {
                BasePackage = basePackage,
                OutputFile = reconstructedPath,
                PatchFiles = [new FileInfo(deltaPackage)],
            });

            using var reconstructed = ZipFile.OpenRead(reconstructedPath);
            var manifestEntry = Assert.Single(reconstructed.Entries, e => e.FullName == "velopack.payload.v1.json");
            using var manifestStream = manifestEntry.Open();
            using var manifest = await JsonDocument.ParseAsync(manifestStream);
            Assert.Equal(targetManifest, manifest.RootElement.GetRawText());
            Assert.Equal(1, manifest.RootElement.GetProperty("version").GetInt32());

            var records = new Dictionary<string, string>(StringComparer.Ordinal);
            foreach (var record in manifest.RootElement.GetProperty("files").EnumerateArray()) {
                var path = record.GetProperty("path").GetString();
                var sha256 = record.GetProperty("sha256").GetString();
                Assert.NotNull(path);
                Assert.NotNull(sha256);
                Assert.True(records.TryAdd(path, sha256), $"Duplicate manifest path: {path}");
            }

            var payload = reconstructed.Entries
                .Where(e => e.FullName.StartsWith("lib/app/", StringComparison.Ordinal) && !e.FullName.EndsWith('/'))
                .ToArray();
            Assert.Equal(payload.Length, records.Count);
            foreach (var entry in payload) {
                Assert.True(records.TryGetValue(entry.FullName, out var expected), $"Manifest missing {entry.FullName}");
                using var stream = entry.Open();
                Assert.Equal(Convert.ToHexString(SHA256.HashData(stream)), expected, ignoreCase: true);
            }

            Assert.Null(reconstructed.GetEntry("lib/app/data/removed.txt"));
            Assert.Equal("unchanged", ReadEntry(reconstructed, "lib/app/data/unchanged.txt"));
            Assert.Equal("new content", ReadEntry(reconstructed, "lib/app/data/changed.txt"));
            Assert.Equal("added content", ReadEntry(reconstructed, "lib/app/data/added.txt"));
        }
    }

    private static string ReadEntry(ZipArchive archive, string name)
    {
        var entry = Assert.Single(archive.Entries, e => e.FullName == name);
        using var reader = new StreamReader(entry.Open(), Encoding.UTF8);
        return reader.ReadToEnd();
    }
}

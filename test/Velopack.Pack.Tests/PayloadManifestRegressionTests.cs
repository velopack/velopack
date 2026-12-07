using System.IO.Compression;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Velopack.Core;
using Velopack.NuGet;
using Velopack.Packaging.Windows.Commands;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Pack.Tests;

[SupportedOSPlatform("windows")]
public class PayloadManifestRegressionTests(ITestOutputHelper output)
{
    [Fact]
    public async Task WindowsFullPackageManifestCoversAndHashesExactlyTheArchivedPayload()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");

        using var logger = output.BuildLoggerFor<PayloadManifestRegressionTests>();
        using var input = TempUtil.GetTempDirectory(out var inputDir);
        using var releases = TempUtil.GetTempDirectory(out var releaseDir);
        PathHelper.CopyRustAssetTo("testapp.exe", inputDir);
        Directory.CreateDirectory(Path.Combine(inputDir, "data"));
        File.WriteAllBytes(Path.Combine(inputDir, "data", "binary.dat"), [0, 1, 2, 0xff]);
        File.WriteAllBytes(Path.Combine(inputDir, "data", "empty.dat"), []);

        var id = "PayloadManifestRegression-" + Guid.NewGuid().ToString("N");
        var options = new WindowsPackOptions {
            EntryExecutableName = "testapp.exe",
            ReleaseDir = new DirectoryInfo(releaseDir),
            PackId = id,
            PackVersion = "1.0.0",
            TargetRuntime = RID.Parse("win-x64"),
            PackDirectory = inputDir,
        };
        await WindowsTestHelper.GetPackRunner(logger).Run(options);

        var packagePath = Path.Combine(releaseDir, $"{id}-1.0.0-full.nupkg");
        // Existing readers must still be able to find the original nuspec.
        var legacyReader = new ZipPackage(packagePath);
        Assert.Equal(id, legacyReader.Id);
        Assert.Equal("1.0.0", legacyReader.Version.ToString());

        using var archive = ZipFile.OpenRead(packagePath);
        var manifestEntry = Assert.Single(archive.Entries, e => e.FullName == "velopack.payload.v1.json");
        using var manifestStream = manifestEntry.Open();
        using var manifest = await JsonDocument.ParseAsync(manifestStream);
        Assert.Equal(1, manifest.RootElement.GetProperty("version").GetInt32());

        var files = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var item in manifest.RootElement.GetProperty("files").EnumerateArray()) {
            var path = item.GetProperty("path").GetString();
            var hash = item.GetProperty("sha256").GetString();
            Assert.NotNull(path);
            Assert.NotNull(hash);
            Assert.True(files.TryAdd(path, hash), $"Duplicate manifest path: {path}");
        }

        var payload = archive.Entries
            .Where(e => e.FullName.StartsWith("lib/app/", StringComparison.Ordinal) && !e.FullName.EndsWith('/'))
            .ToArray();
        Assert.Contains(payload, e => e.FullName == "lib/app/data/binary.dat");
        Assert.Contains(payload, e => e.FullName == "lib/app/data/empty.dat");
        Assert.Equal(payload.Length, files.Count);
        foreach (var entry in payload) {
            Assert.True(files.TryGetValue(entry.FullName, out var expectedHash), $"Manifest missing {entry.FullName}");
            using var contents = entry.Open();
            var actualHash = Convert.ToHexString(SHA256.HashData(contents));
            Assert.Equal(actualHash, expectedHash, ignoreCase: true);
        }
    }

    [Fact]
    public async Task WindowsPackageHashesTheBytesProducedFromASymlinkInput()
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsWindows, "Windows only");

        using var logger = output.BuildLoggerFor<PayloadManifestRegressionTests>();
        using var input = TempUtil.GetTempDirectory(out var inputDir);
        using var releases = TempUtil.GetTempDirectory(out var releaseDir);
        PathHelper.CopyRustAssetTo("testapp.exe", inputDir);
        var dataDir = Directory.CreateDirectory(Path.Combine(inputDir, "data"));
        File.WriteAllText(Path.Combine(dataDir.FullName, "target.txt"), "target contents");
        try {
            File.CreateSymbolicLink(Path.Combine(dataDir.FullName, "alias.txt"), "target.txt");
        } catch (UnauthorizedAccessException) {
            Assert.Skip("Creating symlinks requires Windows Developer Mode or the symlink privilege.");
        } catch (IOException ex) when ((ex.HResult & 0xFFFF) == 1314) {
            Assert.Skip("Creating symlinks requires Windows Developer Mode or the symlink privilege.");
        }

        var id = "PayloadSymlinkRegression-" + Guid.NewGuid().ToString("N");
        await WindowsTestHelper.GetPackRunner(logger).Run(new WindowsPackOptions {
            EntryExecutableName = "testapp.exe",
            ReleaseDir = new DirectoryInfo(releaseDir),
            PackId = id,
            PackVersion = "1.0.0",
            TargetRuntime = RID.Parse("win-x64"),
            PackDirectory = inputDir,
            NoInst = true,
        });

        using var archive = ZipFile.OpenRead(Path.Combine(releaseDir, $"{id}-1.0.0-full.nupkg"));
        // Windows packaging currently materializes this input link as a regular file.
        var alias = Assert.Single(archive.Entries, e => e.FullName == "lib/app/data/alias.txt");
        using var aliasStream = alias.Open();
        using var bytes = new MemoryStream();
        await aliasStream.CopyToAsync(bytes);
        Assert.Equal("target contents", Encoding.UTF8.GetString(bytes.ToArray()));

        var manifestEntry = Assert.Single(archive.Entries, e => e.FullName == "velopack.payload.v1.json");
        using var manifestStream = manifestEntry.Open();
        using var manifest = await JsonDocument.ParseAsync(manifestStream);
        var record = Assert.Single(
            manifest.RootElement.GetProperty("files").EnumerateArray(),
            item => item.GetProperty("path").GetString() == alias.FullName);
        var expectedHash = Convert.ToHexString(SHA256.HashData(bytes.ToArray()));
        Assert.Equal(expectedHash, record.GetProperty("sha256").GetString(), ignoreCase: true);
    }
}

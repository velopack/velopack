using System.IO.Compression;
using System.Text;
using Velopack.Packaging.Chunking;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Chunking;

/// <summary>
/// Produces the packed golden fixtures in <c>test/fixtures/chunk-index</c> with the chunk-aligned writer. Windows: two versions
/// and <c>releases.win.json</c>, from a synthetic tree (a modified large file, a renamed file, a deleted file, an added file,
/// a stub, a Squirrel.exe placeholder; no empty directories, no symlinks). macOS: a bundle with symlinks. Linux: one file.
/// Compressed
/// bytes depend on the runtime's zlib, so <see cref="ChunkTestAppFixturesMatchGenerator"/> checks the runtime-independent
/// parts (Section A, the file contents, the feed pointers) and <see cref="RegenerateChunkTestAppFixtures"/> (explicit)
/// rewrites the files.
/// </summary>
public class ChunkIndexFixtures
{
    public const string Id = "ChunkTestApp";
    public static readonly string[] Versions = { "1.0.0", "1.1.0" };

    public static string FixtureDir => PathHelper.GetFixture("chunk-index");

    public static string NupkgName(string version, string os = "win") => $"{Id}-{version}-{os}-full.nupkg";

    /// <summary>Writes the synthetic pack directory of one version and returns its nuspec.</summary>
    public static string CreateTree(string packDir, string version)
    {
        var nuspec = ChunkTestTree.Nuspec(Id, version, mainExe: Id + ".exe");
        ChunkTestTree.WriteFile(packDir, Id + ".exe", ChunkTestTree.CompressibleBytes(100, 200_000));
        ChunkTestTree.WriteFile(packDir, "Squirrel.exe", ChunkTestTree.RandomBytes(101, 120_000)); // updater placeholder
        ChunkTestTree.WriteFile(packDir, Id + "_ExecutionStub.exe", ChunkTestTree.CompressibleBytes(102, 30_000));
        ChunkTestTree.WriteFile(packDir, "sq.version", Encoding.UTF8.GetBytes(nuspec));
        ChunkTestTree.WriteFile(packDir, "assets/random.bin", ChunkTestTree.RandomBytes(108, 100_000)); // incompressible, stored
        ChunkTestTree.WriteFile(packDir, "empty.txt", Array.Empty<byte>());

        var large = ChunkTestTree.CompressibleBytes(103, 1_500_000);
        if (version == "1.1.0") {
            // the modified large file: 1 KiB inserted in the middle, so most chunks are shared with 1.0.0
            var insert = ChunkTestTree.CompressibleBytes(104, 1024);
            var modified = new byte[large.Length + insert.Length];
            Buffer.BlockCopy(large, 0, modified, 0, 500_000);
            Buffer.BlockCopy(insert, 0, modified, 500_000, insert.Length);
            Buffer.BlockCopy(large, 500_000, modified, 500_000 + insert.Length, large.Length - 500_000);
            large = modified;
        }

        ChunkTestTree.WriteFile(packDir, "data/large.bin", large);

        var renamed = ChunkTestTree.CompressibleBytes(105, 50_000);
        if (version == "1.0.0") {
            ChunkTestTree.WriteFile(packDir, "data/renamed-v1.txt", renamed);
            ChunkTestTree.WriteFile(packDir, "data/deleted.txt", ChunkTestTree.CompressibleBytes(106, 40_000));
        } else {
            ChunkTestTree.WriteFile(packDir, "data/renamed-v2.txt", renamed);
            ChunkTestTree.WriteFile(packDir, "data/added.txt", ChunkTestTree.CompressibleBytes(107, 45_000));
        }

        return nuspec;
    }

    /// <summary>
    /// Writes a small .app bundle and returns its nuspec: <c>sq.version</c> is a symlink as vpk writes it, and a framework has
    /// a link to a directory and one through it.
    /// </summary>
    public static string CreateOsxBundle(string packDir)
    {
        var nuspec = ChunkTestTree.Nuspec(Id, "1.0.0", os: "osx", mainExe: Id);
        ChunkTestTree.WriteFile(packDir, "Contents/Info.plist", ChunkTestTree.CompressibleBytes(200, 2_000));
        // incompressible, and most of the package, so a download that reuses the installed one is much smaller than the package
        ChunkTestTree.WriteFile(packDir, "Contents/MacOS/" + Id, ChunkTestTree.RandomBytes(201, 200_000));
        ChunkTestTree.WriteFile(packDir, "Contents/MacOS/UpdateMac", ChunkTestTree.RandomBytes(202, 70_000));
        ChunkTestTree.WriteFile(packDir, "Contents/Resources/sq.version", Encoding.UTF8.GetBytes(nuspec));
        ChunkTestTree.WriteFile(packDir, "Contents/Frameworks/Foo.framework/Versions/A/Foo", ChunkTestTree.CompressibleBytes(203, 90_000));
        File.CreateSymbolicLink(Path.Combine(packDir, "Contents/MacOS/sq.version"), "../Resources/sq.version");
        Directory.CreateSymbolicLink(Path.Combine(packDir, "Contents/Frameworks/Foo.framework/Versions/Current"), "A");
        File.CreateSymbolicLink(Path.Combine(packDir, "Contents/Frameworks/Foo.framework/Foo"), "Versions/Current/Foo");
        return nuspec;
    }

    /// <summary>Writes the content of a Linux package, one AppImage, and returns its nuspec.</summary>
    public static string CreateLinuxTree(string packDir)
    {
        ChunkTestTree.WriteFile(packDir, Id + ".AppImage", ChunkTestTree.RandomBytes(210, 300_000));
        return ChunkTestTree.Nuspec(Id, "1.0.0", os: "linux", mainExe: Id);
    }

    private static ChunkTestTree.Packed PackUnix(string workDir, RuntimeOs os)
    {
        var stagingDir = Path.Combine(workDir, "staging-" + os);
        var packDir = Path.Combine(stagingDir, "lib", "app");
        var nuspec = os == RuntimeOs.OSX ? CreateOsxBundle(packDir) : CreateLinuxTree(packDir);
        return ChunkTestTree.PackInPlace(workDir, stagingDir, nuspec, Id, os);
    }

    /// <summary>Packs every version and OS into <paramref name="outputDir"/> and writes releases.win.json there.</summary>
    public static async Task GenerateAsync(string outputDir, string workDir)
    {
        Directory.CreateDirectory(outputDir);
        var assets = new List<VelopackAsset>();
        foreach (var version in Versions) {
            var packDir = Path.Combine(workDir, "pack-" + version);
            var nuspec = CreateTree(packDir, version);
            var packed = ChunkTestTree.Pack(workDir, packDir, nuspec, Id);
            var target = Path.Combine(outputDir, NupkgName(version));
            File.Copy(packed.NupkgPath, target, true);
            assets.Add(await VelopackAsset.FromNupkgGenerateChecksumAsync(target));
        }

        var feed = new VelopackAssetFeed { Assets = assets.OrderByDescending(a => a.Version).ToArray() };
        File.WriteAllText(Path.Combine(outputDir, "releases.win.json"), ReleaseEntryHelper.GetAssetFeedJson(feed).Replace("\r\n", "\n") + "\n");

        foreach (var os in new[] { RuntimeOs.OSX, RuntimeOs.Linux }) {
            File.Copy(PackUnix(workDir, os).NupkgPath, Path.Combine(outputDir, NupkgName("1.0.0", os.GetOsShortName())), true);
        }
    }

    [Theory]
    [InlineData(RuntimeOs.OSX)]
    [InlineData(RuntimeOs.Linux)]
    public void UnixFixturesMatchGenerator(RuntimeOs os)
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows && os == RuntimeOs.OSX, "The macOS tree has symlinks");
        using var _1 = TempUtil.GetTempDirectory(out var workDir);
        var expected = PackUnix(workDir, os);
        using var zip = ZipFile.OpenRead(Path.Combine(FixtureDir, NupkgName("1.0.0", os.GetOsShortName())));
        var index = ChunkIndex.Parse(ReadEntry(zip, ZipCentralDirectory.ChunkIndexEntryName));
        Assert.Equal(expected.Index.SerializeSectionA(), index.Content.SerializeSectionA());
        using var expectedZip = ZipFile.OpenRead(expected.NupkgPath);
        Assert.Equal(expectedZip.Entries.Select(e => e.FullName), zip.Entries.Select(e => e.FullName));
        Assert.Equal(ZipCentralDirectory.ChunkIndexEntryName, zip.Entries[^1].FullName);
    }

    [Fact(Explicit = true)]
    public async Task RegenerateChunkTestAppFixtures()
    {
        using var _1 = TempUtil.GetTempDirectory(out var workDir);
        await GenerateAsync(FixtureDir, workDir);
    }

    [Fact]
    public async Task ChunkTestAppFixturesMatchGenerator()
    {
        using var _1 = TempUtil.GetTempDirectory(out var workDir);
        var feed = VelopackAssetFeed.FromJson(File.ReadAllText(Path.Combine(FixtureDir, "releases.win.json")));
        Assert.Equal(Versions.Length, feed.Assets.Length);

        foreach (var version in Versions) {
            var nupkg = Path.Combine(FixtureDir, NupkgName(version));
            Assert.True(File.Exists(nupkg), $"fixture missing: {nupkg} (run RegenerateChunkTestAppFixtures)");

            // the content index of the fixture equals the one the generator's tree produces today (runtime independent)
            var packDir = Path.Combine(workDir, "pack-" + version);
            var nuspec = CreateTree(packDir, version);
            var index = ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows);
            var asset = VelopackAsset.FromNupkgNoChecksum(nupkg);
            Assert.True(asset.HasChunkIndex);
            var zipBytes = File.ReadAllBytes(nupkg);
            var trailer = zipBytes.AsSpan((int) asset.ChunkIndexOffset!.Value, (int) asset.ChunkIndexLength!.Value).ToArray();
            var parsed = ChunkIndex.Parse(trailer);
            Assert.True(
                parsed.Content.SerializeSectionA().AsSpan().SequenceEqual(index.SerializeSectionA()),
                $"{NupkgName(version)} is out of date (run RegenerateChunkTestAppFixtures)");

            using var zip = ZipFile.OpenRead(nupkg);
            Assert.Equal(Encoding.UTF8.GetBytes(nuspec), ReadEntry(zip, Id + ".nuspec"));
            var appEntries = zip.Entries.Select(e => e.FullName).Where(name => name.StartsWith("lib/app/"));
            Assert.Equal(index.Files.Select(file => "lib/app/" + file.Path).Order(), appEntries.Order());
            foreach (var file in index.Files) {
                Assert.Equal(File.ReadAllBytes(Path.Combine(packDir, file.Path)), ReadEntry(zip, "lib/app/" + file.Path));
            }

            Assert.Equal(ZipCentralDirectory.ChunkIndexEntryName, zip.Entries[^1].FullName);

            // the feed carries the pointer and checksums of exactly this file
            var feedAsset = feed.Assets.Single(a => a.Version.ToString() == version);
            Assert.Equal(NupkgName(version), feedAsset.FileName);
            Assert.Equal(asset.ChunkIndexOffset, feedAsset.ChunkIndexOffset);
            Assert.Equal(asset.ChunkIndexLength, feedAsset.ChunkIndexLength);
            Assert.Equal(asset.ChunkIndexSHA256, feedAsset.ChunkIndexSHA256);
            Assert.Equal(zipBytes.Length, feedAsset.Size);
            var (sha1, sha256) = await IoUtil.CalculateFileSHA1AndSHA256Async(nupkg);
            Assert.Equal(sha256, feedAsset.SHA256, ignoreCase: true);
            Assert.Equal(sha1, feedAsset.SHA1, ignoreCase: true);
        }

        // the two versions share most chunks of the large file: that is what makes the pair a useful delta fixture
        var v1 = ChunkIndexBuilder.Build(Path.Combine(workDir, "pack-1.0.0"), RuntimeOs.Windows);
        var v2 = ChunkIndexBuilder.Build(Path.Combine(workDir, "pack-1.1.0"), RuntimeOs.Windows);
        var v1Hashes = v1.Chunks.Select(c => Convert.ToHexString(c.Sha256)).ToHashSet();
        int shared = v2.Chunks.Count(c => v1Hashes.Contains(Convert.ToHexString(c.Sha256)));
        Assert.True(shared >= v2.Chunks.Count - 6, $"only {shared} of {v2.Chunks.Count} chunks are shared between the fixture versions");
        Assert.True(v2.FindFile("data/added.txt") != null && v2.FindFile("data/deleted.txt") == null);
        Assert.True(v1.FindFile("data/renamed-v1.txt") != null && v2.FindFile("data/renamed-v2.txt") != null);
    }

    private static byte[] ReadEntry(ZipArchive zip, string name)
    {
        var entry = zip.GetEntry(name);
        Assert.NotNull(entry);
        using var s = entry.Open();
        var ms = new MemoryStream();
        s.CopyTo(ms);
        return ms.ToArray();
    }
}

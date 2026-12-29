using System.IO.Compression;
using System.Text;
using Velopack.Core;
using Velopack.Packaging.Abstractions;
using Velopack.Packaging.Chunking;
using Velopack.TestCommon;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Chunking;

public class ChunkIndexWriterTests
{
    private readonly ITestOutputHelper _output;

    public ChunkIndexWriterTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public void IndexRoundTrips()
    {
        using var _1 = TempUtil.GetTempDirectory(out var workDir);
        var packed = ChunkTestTree.PackDefault(workDir);
        var index = packed.Index;
        var parsed = packed.ParsedTrailer;
        Assert.Equal(packed.Trailer, parsed.Serialize());
        Assert.Equal(packed.Trailer.Length, index.ChunkIndexLength);
        Assert.Equal(index.Files.Count, parsed.Content.Files.Count);
        Assert.Equal(index.Chunks.Count, parsed.Content.Chunks.Count);

        for (int i = 0; i < index.Files.Count; i++) {
            var expected = index.Files[i];
            var actual = parsed.Content.Files[i];
            Assert.Equal(expected.Path, actual.Path);
            Assert.Equal(expected.Disposition, actual.Disposition);
            Assert.Equal(expected.Length, actual.Length);
            Assert.Equal(expected.FirstChunk, actual.FirstChunk);
            Assert.Equal(expected.ChunkCount, actual.ChunkCount);
            Assert.Null(actual.SymlinkTarget);
            Assert.Equal(expected.Sha256, actual.Sha256);

            // the hashes describe the real file contents
            var bytes = File.ReadAllBytes(Path.Combine(packed.PackDir, expected.Path));
            Assert.Equal(ChunkTestTree.Sha256(bytes), expected.Sha256);
            int offset = 0;
            for (int c = 0; c < expected.ChunkCount; c++) {
                var chunk = parsed.Content.Chunks[expected.FirstChunk + c];
                Assert.Equal(index.Chunks[expected.FirstChunk + c].Length, chunk.Length);
                Assert.Equal(ChunkTestTree.Sha256(bytes.AsSpan(offset, chunk.Length).ToArray()), chunk.Sha256);
                offset += chunk.Length;
            }

            Assert.Equal(expected.Length, offset);
        }
    }

    [Fact]
    public void DispositionsAssigned()
    {
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.CreateDefaultPackDir(packDir);
        var index = ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows);

        Assert.Equal(PackFileDisposition.Updater, index.FindFile("Squirrel.exe")!.Disposition);
        Assert.Equal(PackFileDisposition.Stub, index.FindFile("MyApp_ExecutionStub.exe")!.Disposition);
        Assert.Equal(PackFileDisposition.AppFile, index.FindFile("MyApp.exe")!.Disposition);
        Assert.Equal(PackFileDisposition.AppFile, index.FindFile("sq.version")!.Disposition);
        Assert.Equal(PackFileDisposition.AppFile, index.FindFile("data/nested/deep.bin")!.Disposition);
        Assert.Single(index.Files, f => f.Disposition == PackFileDisposition.Updater);
        Assert.Single(index.Files, f => f.Disposition == PackFileDisposition.Stub);

        // records are in ordinal UTF-8 order
        var paths = index.Files.Select(f => f.Path).ToList();
        Assert.Equal(paths.OrderBy(p => Encoding.UTF8.GetBytes(p), new ByteArrayComparer()).ToList(), paths);
    }

    private sealed class ByteArrayComparer : IComparer<byte[]>
    {
        public int Compare(byte[] x, byte[] y) => PackContentIndex.CompareBytes(x, y);
    }

    [Fact]
    public void SqVersionEqualsNuspec()
    {
        // a real pack through WindowsPackCommandRunner: the installed sq.version must be byte-identical to the .nuspec
        Assert.SkipUnless(TestApp.CanPackWindowsTarget(RID.Parse("win-x64")), "Windows target binaries are not available on this host");
        using var logger = _output.BuildLoggerFor<ChunkIndexWriterTests>();
        using var _1 = TempUtil.GetTempDirectory(out var tmpOutput);
        using var _2 = TempUtil.GetTempDirectory(out var tmpReleaseDir);
        using var _3 = TempUtil.GetTempDirectory(out var unzipDir);

        // a checked-in x64 PE: testapp.exe only exists in the rust output dir on Windows
        var exe = "PublishSingleFileAwareApp.exe";
        PathHelper.CopyFixtureTo(exe, tmpOutput);
        var options = new Velopack.Packaging.Windows.Commands.WindowsPackOptions {
            EntryExecutableName = exe,
            ReleaseDir = new DirectoryInfo(tmpReleaseDir),
            PackId = "SqVersionTest",
            PackVersion = "1.2.3",
            TargetRuntime = RID.Parse("win-x64"),
            PackDirectory = tmpOutput,
            NoInst = true,
            SkipVelopackAppCheck = true,
        };
        var console = new Velopack.Vpk.Logging.BasicConsole(logger, new Velopack.Vpk.VelopackDefaults(false));
        new Velopack.Packaging.Windows.Commands.WindowsPackCommandRunner(logger, console).Run(options).GetAwaiterResult();

        var nupkg = Path.Combine(tmpReleaseDir, "SqVersionTest-1.2.3-full.nupkg");
        using var zip = ZipFile.OpenRead(nupkg);
        var nuspec = ReadEntry(zip, "SqVersionTest.nuspec");
        var sqVersion = ReadEntry(zip, "lib/app/sq.version");
        Assert.Equal(nuspec, sqVersion);
        Assert.Contains("<machineArchitecture>x64</machineArchitecture>", Encoding.UTF8.GetString(sqVersion));

        // and the index record for sq.version describes exactly those bytes
        var index = ChunkIndex.Parse(ReadEntry(zip, ZipCentralDirectory.ChunkIndexEntryName));
        Assert.Equal(ChunkTestTree.Sha256(sqVersion), index.Content.FindFile("sq.version")!.Sha256);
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

    [Theory]
    [InlineData("bad name.", "ends with '.'")]
    [InlineData("data/CON.txt", "reserved name")]
    [InlineData("data/a|b.txt", "illegal character")]
    [InlineData("SQ.CHUNKS", "may not be a record")]
    public void PathSafetyViolationFailsPack(string path, string reason)
    {
        var ex = Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.AssignDispositions(["MyApp.exe", path], RuntimeOs.Windows));
        Assert.Contains(path, ex.Message);
        Assert.Contains(reason, ex.Message);

        // the same violation on disk (where the file system allows the name)
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.WriteFile(packDir, "MyApp.exe", new byte[10]);
        try {
            ChunkTestTree.WriteFile(packDir, path, new byte[10]);
        } catch (Exception) {
            return; // the host file system refuses the name; the list-based check above covers the rule
        }

        // Windows silently strips a trailing '.' from file names; only assert when the name really exists as given
        var onDisk = Directory.EnumerateFiles(packDir, "*", SearchOption.AllDirectories)
            .Select(f => Path.GetRelativePath(packDir, f).Replace('\\', '/'));
        if (!onDisk.Contains(path, StringComparer.Ordinal)) return;
        var ex2 = Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows));
        Assert.Contains(reason, ex2.Message);
    }

    [Fact]
    public void NestedSquirrelExeFailsPack()
    {
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.CreateDefaultPackDir(packDir);
        ChunkTestTree.WriteFile(packDir, "Plugins/Squirrel.exe", new byte[10]);
        var ex = Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows));
        Assert.Contains("Plugins/Squirrel.exe", ex.Message);

        // the suffix match is what old extractors use, so a top-level decoy is rejected too
        Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.AssignDispositions(["NotSquirrel.exe"], RuntimeOs.Windows));
        // ...but only case-sensitively (the extractor's ends_with is case-sensitive)
        Assert.Equal([PackFileDisposition.AppFile], ChunkIndexBuilder.AssignDispositions(["Plugins/squirrel.exe"], RuntimeOs.Windows));
    }

    [Fact]
    public void NestedStubFailsPack()
    {
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.CreateDefaultPackDir(packDir);
        ChunkTestTree.WriteFile(packDir, "tools/Other_ExecutionStub.exe", new byte[10]);
        var ex = Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows));
        Assert.Contains("tools/Other_ExecutionStub.exe", ex.Message);

        Assert.Equal([PackFileDisposition.AppFile], ChunkIndexBuilder.AssignDispositions(["tools/Other_executionstub.exe"], RuntimeOs.Windows));
    }

    [Fact]
    public void SymlinkInPackDirFailsPack()
    {
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.CreateDefaultPackDir(packDir);
        var link = Path.Combine(packDir, "data", "link.dll");
        try {
            File.CreateSymbolicLink(link, Path.Combine(packDir, "MyApp.dll"));
        } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) {
            Assert.Skip("Creating symbolic links requires Developer Mode or elevation: " + ex.Message);
        }

        var ex2 = Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows));
        Assert.Contains("data/link.dll", ex2.Message);
    }

    [Theory]
    [InlineData(RuntimeOs.OSX)]
    [InlineData(RuntimeOs.Linux)]
    public void UnixPathRules(RuntimeOs os)
    {
        // names that only NTFS or a Windows package forbids
        string[] paths = ["CON", "a:b|c?.txt", "ends with ", "Foo.dll", "foo.dll", "Plugins/Squirrel.exe", "App_ExecutionStub.exe", "sq.chunks"];
        Assert.All(ChunkIndexBuilder.AssignDispositions(paths, os), d => Assert.Equal(PackFileDisposition.AppFile, d));

        ChunkIndexBuilder.AssignDispositions([new string('ü', 127)], os);
        foreach (var path in new[] { "a//b", "../a", "a/./b", new string('ü', 128), string.Join('/', Enumerable.Repeat("abc", 257)) }) {
            Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.AssignDispositions([path], os));
        }
    }

    [Theory]
    [InlineData("Contents/MacOS/sq.version", "../Resources/sq.version", true)]
    [InlineData("Foo.framework/Versions/Current", "A/", true)]
    [InlineData("a/b", "./../c", true)]
    [InlineData("a/b", "/etc/passwd", false)]
    [InlineData("a/b", "../../c", false)]
    [InlineData("a/b", "c//d", false)]
    public void SymlinkTargetRules(string link, string target, bool valid)
    {
        Assert.Equal(valid, ChunkIndex.ValidateSymlinkTarget(link, target) == null);
    }

    [Fact]
    public void SymlinksAreIndexedAndStoredLikeEasyZip()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Symlinks are only packed on macOS and Linux");
        using var _1 = TempUtil.GetTempDirectory(out var workDir);
        var stagingDir = Path.Combine(workDir, "staging");
        var nuspec = DeltaV2PackageFixtures.CreateOsxBundle(Path.Combine(stagingDir, "lib", "app"));
        File.WriteAllText(Path.Combine(stagingDir, "lib", "app", "back\\slash"), "x");
        var packed = ChunkTestTree.PackInPlace(workDir, stagingDir, nuspec, "MyApp", RuntimeOs.OSX);

        var content = packed.ParsedTrailer.Content;
        Assert.Equal("../Resources/sq.version", content.FindFile("Contents/MacOS/sq.version")!.SymlinkTarget);
        Assert.Equal("A/", content.FindFile("Contents/Frameworks/Foo.framework/Versions/Current")!.SymlinkTarget);
        Assert.Equal("Versions/Current/Foo", content.FindFile("Contents/Frameworks/Foo.framework/Foo")!.SymlinkTarget);
        Assert.NotNull(content.FindFile("back\\slash"));
        Assert.All(content.Files, f => Assert.Equal(PackFileDisposition.AppFile, f.Disposition));

        var easyZipPath = Path.Combine(workDir, "easy.zip");
        EasyZip.CreateZipFromDirectoryAsync(NullLogger.Instance.ToVelopackLogger(), easyZipPath, stagingDir).GetAwaiterResult();
        using var easyZip = ZipFile.OpenRead(easyZipPath);
        using var zip = ZipFile.OpenRead(packed.NupkgPath);
        var names = zip.Entries.Select(e => e.FullName).Where(n => n != ZipCentralDirectory.ChunkIndexEntryName);
        Assert.Equal(easyZip.Entries.Select(e => e.FullName).Order(StringComparer.Ordinal), names.Order(StringComparer.Ordinal));
        Assert.Contains("lib/app/Contents/MacOS/sq.version.__symlink", names);
        foreach (var entry in easyZip.Entries) Assert.Equal(ReadEntry(easyZip, entry.FullName), ReadEntry(zip, entry.FullName));
    }

    private sealed class OsxIndexer(ILogger logger) : PackageBuilder<IPackOptions, PackOptionsValidator<IPackOptions>>(RuntimeOs.OSX, logger, null)
    {
        public Task<PackContentIndex> Index(string packDir) => BuildChunkIndex(_ => { }, packDir);
        protected override string[] GetMainExeSearchPaths(string packDirectory, string mainExeName) => throw new NotSupportedException();
        protected override Task<string> PreprocessPackDir(Action<int> progress, string packDir) => throw new NotSupportedException();
        protected override Task CreatePortablePackage(Action<int> progress, string packDir, string outputPath) => throw new NotSupportedException();
    }

    [Fact]
    public async Task UnixAppThatBreaksARuleIsPackedWithoutIndex()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Symlinks are only packed on macOS and Linux");
        using var logger = _output.BuildLoggerFor<ChunkIndexWriterTests>();
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        var indexer = new OsxIndexer(logger);
        ChunkTestTree.WriteFile(packDir, "file", new byte[10]);
        Assert.NotNull(await indexer.Index(packDir));

        // inside the package on disk, so it can be packed, but not when read as text
        File.CreateSymbolicLink(Path.Combine(packDir, "link"), $"../{Path.GetFileName(packDir)}/file");
        Assert.Null(await indexer.Index(packDir));
    }

    [Fact]
    public void CaseInsensitiveDuplicateFailsPack()
    {
        var ex = Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.AssignDispositions(["lib/Foo.dll", "lib/foo.DLL"], RuntimeOs.Windows));
        Assert.Contains("differ only by case", ex.Message);

        // paths that differ by more than ASCII case are accepted by this rule
        ChunkIndexBuilder.AssignDispositions(["lib/Foo.dll", "lib/Foo2.dll"], RuntimeOs.Windows);

        // the same on disk. Case sensitivity belongs to the file system, not the OS (macOS is usually case-insensitive):
        // where the second write lands in the first file there is no duplicate to reject, and the dir must index as one file
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.WriteFile(packDir, "Foo.dll", new byte[10]);
        ChunkTestTree.WriteFile(packDir, "foo.dll", new byte[10]);
        if (Directory.GetFiles(packDir).Length == 2) {
            Assert.Throws<UserInfoException>(() => ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows));
        } else {
            Assert.Equal("Foo.dll", Assert.Single(ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows).Files).Path, ignoreCase: true);
        }
    }

    [Fact]
    public void SqChunksExcludedFromIndex()
    {
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.CreateDefaultPackDir(packDir);
        var first = ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows);
        ChunkIndexBuilder.WriteSqChunks(first, packDir);
        Assert.True(File.Exists(Path.Combine(packDir, "sq.chunks")));

        // re-indexing a pack dir that already holds sq.chunks (eg. a second pack) ignores it and yields the same index
        var second = ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows);
        Assert.Null(second.FindFile("sq.chunks"));
        Assert.Equal(first.SerializeSectionA(), second.SerializeSectionA());

        // a nested file of that name is an ordinary app file
        ChunkTestTree.WriteFile(packDir, "data/sq.chunks", new byte[10]);
        Assert.NotNull(ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows).FindFile("data/sq.chunks"));
    }

    [Fact]
    public void OnlyFileRecordsEmitted()
    {
        using var _1 = TempUtil.GetTempDirectory(out var packDir);
        ChunkTestTree.CreateDefaultPackDir(packDir);
        Directory.CreateDirectory(Path.Combine(packDir, "emptydir"));
        Directory.CreateDirectory(Path.Combine(packDir, "data", "another-empty", "nested-empty"));

        var index = ChunkIndexBuilder.Build(packDir, RuntimeOs.Windows);
        var files = Directory.EnumerateFiles(packDir, "*", SearchOption.AllDirectories).Count();
        Assert.Equal(files, index.Files.Count);
        Assert.DoesNotContain(index.Files, f => f.Path.Contains("empty", StringComparison.OrdinalIgnoreCase) && f.Path != "empty.txt");

        var empty = index.FindFile("empty.txt")!;
        Assert.Equal(0, empty.Length);
        Assert.Equal(0, empty.ChunkCount);
        Assert.Equal(0, empty.FirstChunk);
        Assert.Equal(0u, empty.Crc32);
        Assert.Equal(ChunkTestTree.Sha256(Array.Empty<byte>()), empty.Sha256);
    }

    [Fact]
    public void Crc32MatchesZipHeader()
    {
        using var _1 = TempUtil.GetTempDirectory(out var workDir);
        var packed = ChunkTestTree.PackDefault(workDir);
        using var zip = ZipFile.OpenRead(packed.NupkgPath);
        foreach (var file in packed.Index.Files) {
            var entry = zip.GetEntry("lib/app/" + file.Path);
            Assert.NotNull(entry);
            Assert.Equal(file.Crc32, entry.Crc32);
            Assert.Equal(file.Length, entry.Length);
            Assert.Equal(System.IO.Hashing.Crc32.HashToUInt32(File.ReadAllBytes(Path.Combine(packed.PackDir, file.Path))), file.Crc32);
        }
    }
}

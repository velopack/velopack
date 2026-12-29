#nullable enable
using System.Diagnostics;
using System.Text;
using Velopack.Locators;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack.Tests.Staging;

/// <summary> What the library reads of the store, whose rules are those of <c>src/lib-rust/src/store.rs</c>. </summary>
public class StorePathsTests
{
    private const string GoldenId = "0123456789abcdef0123456789abcdef";

    [Fact]
    public void DefaultStoreIsTheOneOfTheUpdater()
    {
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        if (VelopackRuntimeInfo.IsWindows) {
            Assert.Equal(Path.Combine(Environment.GetEnvironmentVariable("LOCALAPPDATA")!, "velopack"), StorePaths.GetDefaultStoreDir());
        } else if (VelopackRuntimeInfo.IsOSX) {
            Assert.Equal(Path.Combine(home, "Library/Application Support/velopack"), StorePaths.GetDefaultStoreDir());
        } else {
            var before = Environment.GetEnvironmentVariable("XDG_STATE_HOME");
            try {
                foreach (var (value, expected) in new[] {
                             ("/custom/state", "/custom/state/velopack"),
                             ("", Path.Combine(home, ".local/state/velopack")),
                             ("relative", Path.Combine(home, ".local/state/velopack")),
                         }) {
                    Environment.SetEnvironmentVariable("XDG_STATE_HOME", value);
                    Assert.Equal(expected, StorePaths.GetDefaultStoreDir());
                }
            } finally {
                Environment.SetEnvironmentVariable("XDG_STATE_HOME", before);
            }
        }
    }

    [Fact]
    public void EmptyPackagesDirectoryIsTheDefaultStore()
    {
        Assert.Equal("/own", StorePaths.GetStoreDir(new TestVelopackLocator("App", "1.0.0", "/own")));
        Assert.Equal(StorePaths.GetDefaultStoreDir(), StorePaths.GetStoreDir(new TestVelopackLocator("App", "1.0.0", "")));
        Assert.Equal(StorePaths.GetDefaultStoreDir(), StorePaths.GetStoreDir(new TestVelopackLocator("App", "1.0.0", null!)));
    }

    [Fact]
    public void GoldenRecordIsRead()
    {
        var updates = PathHelper.GetFixture("store-v1", "updates");
        var record = CompiledJson.DeserializeUpdateRecord(File.ReadAllText(Path.Combine(updates, GoldenId + ".json")))!;
        Assert.Equal(1, record.Format);
        Assert.Equal(@"C:\Users\velopack\AppData\Local\StoreTestApp", record.Root);
        Assert.Equal("Ready", record.State);
        Assert.Equal("412:1766966400", record.BaseStamp);
        Assert.Equal("1.2.3", record.Asset!.Version.ToString());
        Assert.Equal(VelopackAssetType.Full, record.Asset.Type);
        Assert.Equal("StoreTestApp-1.2.3-full.nupkg", record.Asset.FileName);
        Assert.Equal("2CF24DBA5FB0A30E26E83B2AC5B9E29E1B161E5C1FA7425E73043362938B9824", record.Asset.SHA256);
        Assert.Equal(1048576, record.Asset.Size);
        Assert.Equal("<p>A &quot;quoted&quot; note</p>", record.Asset.NotesHTML);
        Assert.Equal(1040000, record.Asset.ChunkIndexOffset);
        Assert.True(record.Asset.HasChunkIndex);
    }

    /// <summary> An app whose manifest file has the size and the time that the golden record has. </summary>
    private static string InstallGoldenApp(string dir)
    {
        var root = Path.Combine(dir, "App");
        var manifest = VelopackRuntimeInfo.IsWindows ? Path.Combine(root, "current", "sq.version")
            : VelopackRuntimeInfo.IsOSX ? Path.Combine(root, "Contents", "Resources", "sq.version")
            : root;
        Directory.CreateDirectory(Path.GetDirectoryName(manifest)!);
        File.WriteAllBytes(manifest, new byte[412]);
        File.SetLastWriteTimeUtc(manifest, DateTime.UnixEpoch.AddMilliseconds(1766966400_999));
        if (VelopackRuntimeInfo.IsOSX) {
            // vpk puts the manifest of a bundle into Resources and a link to it into MacOS
            Directory.CreateDirectory(Path.Combine(root, "Contents", "MacOS"));
            File.CreateSymbolicLink(Path.Combine(root, "Contents", "MacOS", "sq.version"), "../Resources/sq.version");
        }

        return root;
    }

    [Fact]
    public void BaseStampIsTheSizeAndTheWholeSecondsOfTheManifest()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        Assert.Equal("412:1766966400", StorePaths.GetBaseStamp(InstallGoldenApp(dir)));
        Assert.Equal("", StorePaths.GetBaseStamp(Path.Combine(dir, "missing")));
    }

    [Fact]
    public void OnlyAReadyRecordOfTheInstalledAppIsPending()
    {
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        var root = InstallGoldenApp(dir);
        var updates = Directory.CreateDirectory(Path.Combine(dir, "store", "updates")).FullName;
        var golden = File.ReadAllText(PathHelper.GetFixture("store-v1", "updates", GoldenId + ".json"))
            .Replace(@"C:\\Users\\velopack\\AppData\\Local\\StoreTestApp", new FileInfo(root).FullName.Replace(@"\", @"\\"));
        if (VelopackRuntimeInfo.IsOSX) {
            // the temporary folder is behind a link, and the updater writes the real path
            golden = golden.Replace("\"/var/", "\"/private/var/");
        }

        PendingUpdate? Find(string root) => PendingUpdate.Find(new TestVelopackLocator("App", "1.0.0", Path.Combine(dir, "store"), null, root, null));

        foreach (var (name, text) in new[] {
                     ("later format", golden.Replace("\"Format\": 1", "\"Format\": 2")),
                     ("downloading", golden.Replace("\"Ready\"", "\"Downloading\"")),
                     ("another version", golden.Replace("412:1766966400", "412:1766966401")),
                     ("another app", golden.Replace("App\"", "Other\"")),
                     ("broken", "{"),
                 }) {
            File.WriteAllText(Path.Combine(updates, $"{name}.json"), text);
        }

        Assert.Null(Find(root));
        File.WriteAllText(Path.Combine(updates, GoldenId + ".json"), golden);
        Assert.Equal(GoldenId, Find(root)?.Id);

        if (!VelopackRuntimeInfo.IsWindows) {
            // an app that was started through a link is the same install
            var link = Path.Combine(dir, "Link");
            File.CreateSymbolicLink(link, root);
            Assert.Equal(GoldenId, Find(link)?.Id);
        }
    }

    [Fact]
    public void StoreOfAnotherUserIsRefused()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Linux and macOS only");
        using var _1 = TempUtil.GetTempDirectory(out var dir);
        StorePaths.CheckOwner(dir);
        StorePaths.CheckOwner(Path.Combine(dir, "missing"));

        // everybody but root finds one, and root can make one
        var foreign = "/usr";
        if (Environment.UserName == "root") {
            GiveToAnotherUser(dir);
            foreign = dir;
        }

        var ex = Assert.Throws<InvalidOperationException>(() => StorePaths.CheckOwner(foreign));
        Assert.Contains("belongs to another user", ex.Message);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void OldPackagesDirectoryIsOnlyUsedWhenItIsTheUsersOwn(bool foreign)
    {
        Assert.SkipUnless(VelopackRuntimeInfo.IsLinux, "Only on Linux it was in a folder that everybody can write");
        Assert.SkipWhen(foreign && Environment.UserName != "root", "Only root can give a directory away");
        var appId = "StorePathsTests-" + Guid.NewGuid().ToString("N");
        var appDir = Path.Combine("/var/tmp/velopack", appId);
        var packages = Path.Combine(appDir, "packages");
        Assert.Equal(["/store"], StorePaths.GetOldPackagesDirs("/store", appId, null));
        Directory.CreateDirectory(packages);
        try {
            if (foreign) GiveToAnotherUser(packages);
            string[] expected = foreign ? ["/store"] : ["/store", packages];
            Assert.Equal(expected, StorePaths.GetOldPackagesDirs("/store", appId, null));
        } finally {
            Directory.Delete(appDir, true);
        }
    }

    private static void GiveToAnotherUser(string dir) => Process.Start("chown", ["12345", dir]).WaitForExit();

    /// <summary> CI has these tests run with the released updater in a release build, and otherwise with a debug one. </summary>
    [Fact]
    public void OnlyADebugBuildOfTheUpdaterReadsTheTestVariables()
    {
#if DEBUG
        const bool isDebug = true;
#else
        const bool isDebug = false;
#endif
        using var _1 = TempUtil.GetTempFileName(out var updater);
        PathHelper.CopyUpdateTo(updater);
        var binary = File.ReadAllBytes(updater);
        // the kill points and the store of the tests
        foreach (var variable in new[] { "VELOPACK_FAILPOINT", "VELOPACK_TEST_STORE" }) {
            Assert.Equal(isDebug, binary.AsSpan().IndexOf(Encoding.ASCII.GetBytes(variable)) >= 0);
        }
    }
}

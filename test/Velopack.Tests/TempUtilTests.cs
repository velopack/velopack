using Velopack.Util;

namespace Velopack.Tests;

public class TempUtilTests
{
    [Fact]
    public void EntryAndLockFileAreDeletedOnDispose()
    {
        string file, dir;
        using (TempUtil.GetTempFileName(out file))
        using (TempUtil.GetTempDirectory(out dir)) {
            Assert.False(File.Exists(file));
            File.WriteAllText(file, "data");
            File.WriteAllText(Path.Combine(dir, "file"), "data");
            Assert.True(File.Exists(file + ".lock"));
            Assert.True(File.Exists(dir + ".lock"));
        }

        Assert.False(File.Exists(file));
        Assert.False(Directory.Exists(dir));
        Assert.False(File.Exists(file + ".lock"));
        Assert.False(File.Exists(dir + ".lock"));
    }

    [Fact]
    public async Task SweepDeletesOnlyUnlockedEntries()
    {
        using var _1 = TempUtil.GetTempDirectory(out var root);
        var held = CreateEntry("11111111111111111111111111111111");
        var dead = CreateEntry("22222222222222222222222222222222");
        var foreign = CreateEntry("package-manager");
        using var lockFile = new LockFile(held + ".lock");
        await lockFile.LockAsync();

        TempUtil.Sweep(root);

        Assert.True(Directory.Exists(held));
        Assert.True(File.Exists(held + ".lock"));
        Assert.False(Directory.Exists(dead));
        Assert.False(File.Exists(dead + ".lock"));
        Assert.True(Directory.Exists(foreign));
        Assert.True(File.Exists(foreign + ".lock"));

        string CreateEntry(string name)
        {
            var path = Path.Combine(root, name);
            Directory.CreateDirectory(path);
            File.WriteAllText(Path.Combine(path, "file"), "data");
            File.WriteAllText(path + ".lock", "");
            return path;
        }
    }

    [Fact]
    public void DefaultTempFolderIsPerUserOnUnix()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Unix only");
        Assert.SkipWhen(Environment.GetEnvironmentVariable("VELOPACK_TEMP") != null, "VELOPACK_TEMP is set");
        Assert.Equal("velopack-" + Environment.UserName, Path.GetFileName(TempUtil.GetDefaultTempBaseDirectory()));
    }
}

using System.Runtime.InteropServices;
using Velopack.Util;

namespace Velopack.Tests;

public class LockFileTests
{
    [Fact]
    public async Task LockCreatesCorrectFileForUnicodePaths()
    {
        using var _1 = TempUtil.GetTempDirectory(out var tempDir);

        // the length is varied because a missing NUL terminator can be hidden by the padding after an array (#1246)
        for (int i = 1; i <= 16; i++) {
            var dir = Path.Combine(tempDir, $"dir{i}-Ünï-日本語-Привет-🚀");
            Directory.CreateDirectory(dir);
            var path = Path.Combine(dir, "ロック-é-🔒-" + new string('x', i));

            using (var created = new LockFile(path)) {
                await created.LockAsync();
                Assert.True(created.IsLocked);
                Assert.Equal(path, Assert.Single(Directory.GetFileSystemEntries(dir)));
            }

            using (var reopened = new LockFile(path)) {
                await reopened.LockAsync();
                Assert.True(reopened.IsLocked);
                Assert.Equal(path, Assert.Single(Directory.GetFileSystemEntries(dir)));
            }
        }
    }

    [Fact]
    public async Task HeldLockKeepsOtherHoldersOut()
    {
        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        var path = Path.Combine(tempDir, "lock");
        using var held = new LockFile(path);
        await held.LockAsync();

        // the second round checks that closing the failed attempt did not release the held lock
        for (int i = 0; i < 2; i++) {
            using var other = new LockFile(path);
            Assert.False(other.TryLock());
            Assert.False(other.IsLocked);
        }

        held.Dispose();
        Assert.True(File.Exists(path));
        using var next = new LockFile(path);
        Assert.True(next.TryLock());
    }

    [Fact]
    public async Task LockFileDescriptorIsNotInheritedByChildProcess()
    {
        Assert.SkipWhen(VelopackRuntimeInfo.IsWindows, "Unix only");
        using var _1 = TempUtil.GetTempDirectory(out var tempDir);
        var path = Path.Combine(tempDir, $"lock-{Guid.NewGuid():N}");
        File.WriteAllText(path, "");

        using var lockFile = new LockFile(path);
        await lockFile.LockAsync();

        Assert.False(ChildHasFileOpen(path, tempDir));

        // verify that a descriptor without O_CLOEXEC would have been detected
        var inheritablePath = Path.Combine(tempDir, $"inheritable-{Guid.NewGuid():N}");
        int fd = creat(inheritablePath, 0x1B6 /* 0666 */);
        Assert.NotEqual(-1, fd);
        try {
            Assert.True(ChildHasFileOpen(inheritablePath, tempDir));
        } finally {
            close(fd);
        }
    }

    // uses system() because Process.Start can close inherited descriptors itself, which would hide a missing O_CLOEXEC
    private static bool ChildHasFileOpen(string path, string tempDir)
    {
        var outputPath = Path.Combine(tempDir, "open-files.txt");
        var listOpenFiles = VelopackRuntimeInfo.IsLinux ? "ls -l /proc/$$/fd" : "/usr/sbin/lsof -n -P -p $$";
        system($"{listOpenFiles} > '{outputPath}'");
        return File.ReadAllText(outputPath).Contains(Path.GetFileName(path));
    }

    [DllImport("libc")]
    private static extern int system(string command);

    [DllImport("libc")]
    private static extern int creat(string pathname, uint mode);

    [DllImport("libc")]
    private static extern int close(int fd);
}

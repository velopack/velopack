using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Velopack.Util;
using Xunit;

namespace Velopack.Tests;

// These tests touch only their uniquely named temporary trees. A runner must opt in
// after verifying that its volume is local NTFS, its token is not elevated, and
// its temporary-directory ancestors meet the private-root trust requirements.
public class PrivateUpdateRootRegressionTests
{
    [Fact]
    public void ElevatedTokenIsRejectedWithoutAnyFilesystemOperation()
    {
        Assert.SkipUnless(OperatingSystem.IsWindows(), "Windows only");
        PrivateUpdateRoot.EnsureNotElevated(false);
        Assert.Throws<IOException>(() => PrivateUpdateRoot.EnsureNotElevated(true));
    }

    [Fact]
    public void PrivateRootAndPackagesAreAcceptedOnQualifiedRunner()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        using var guard = PrivateUpdateRoot.Open(fixture.Root, fixture.Packages);
    }

    [Fact]
    public void PrivateDirectChildAlternateDownloadDirectoryIsAccepted()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var alternate = Path.Combine(fixture.Root, "alternate");
        Directory.CreateDirectory(alternate);

        using var guard = PrivateUpdateRoot.OpenDownload(fixture.Root, alternate);
        Assert.ThrowsAny<IOException>(() => Directory.Move(alternate, alternate + "-moved"));
    }

    [Fact]
    public void AlternateDownloadDirectoryRejectsUntrustedWriteAccess()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var alternate = Path.Combine(fixture.Root, "alternate");
        Directory.CreateDirectory(alternate);
        using (PrivateUpdateRoot.OpenDownload(fixture.Root, alternate)) { }
        var directory = new DirectoryInfo(alternate);
        var security = directory.GetAccessControl();
        security.AddAccessRule(new FileSystemAccessRule(
            new SecurityIdentifier(WellKnownSidType.WorldSid, null),
            FileSystemRights.CreateFiles, AccessControlType.Allow));
        directory.SetAccessControl(security);

        Assert.Throws<IOException>(() => {
            using var guard = PrivateUpdateRoot.OpenDownload(fixture.Root, alternate);
        });
        Assert.True(Directory.Exists(alternate));
    }

    [Fact]
    public void DownloadDirectoryMustBeDirectChildOfPrivateRoot()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var nested = Path.Combine(fixture.Packages, "nested");
        var outside = Path.Combine(fixture.Parent, "outside");
        Directory.CreateDirectory(nested);
        Directory.CreateDirectory(outside);
        using (PrivateUpdateRoot.OpenDownload(fixture.Root, fixture.Packages)) { }

        foreach (var path in new[] { nested, outside }) {
            Assert.Throws<IOException>(() => {
                using var guard = PrivateUpdateRoot.OpenDownload(fixture.Root, path);
            });
            Assert.True(Directory.Exists(path));
        }
    }

    [Theory]
    [InlineData("root", FileSystemRights.CreateFiles)]
    [InlineData("root", FileSystemRights.ChangePermissions)]
    [InlineData("packages", FileSystemRights.CreateDirectories)]
    [InlineData("packages", FileSystemRights.TakeOwnership)]
    [InlineData("ancestor", FileSystemRights.Delete)]
    [InlineData("ancestor", FileSystemRights.DeleteSubdirectoriesAndFiles)]
    [InlineData("ancestor", FileSystemRights.WriteAttributes)]
    [InlineData("ancestor", FileSystemRights.WriteExtendedAttributes)]
    // Effective Authenticated Users ACE observed on a Windows Sandbox volume root.
    [InlineData("ancestor", (FileSystemRights) 0x1301bf)]
    public void UntrustedDirectoryMutationRightsAreRejected(string location, FileSystemRights rights)
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var target = location switch {
            "root" => fixture.Root,
            "packages" => fixture.Packages,
            "ancestor" => fixture.Parent,
            _ => throw new ArgumentOutOfRangeException(nameof(location)),
        };
        var directory = new DirectoryInfo(target);
        var security = directory.GetAccessControl();
        security.AddAccessRule(new FileSystemAccessRule(
            new SecurityIdentifier(WellKnownSidType.WorldSid, null), rights, AccessControlType.Allow));
        directory.SetAccessControl(security);

        var error = Record.Exception(() => {
            using var guard = PrivateUpdateRoot.Open(fixture.Root, fixture.Packages);
        });

        Assert.IsType<IOException>(error);
    }

    [Fact]
    public void AncestorAddDirectoryAndInheritOnlyWriteAreAcceptedWhenChildIsPrivate()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var directory = new DirectoryInfo(fixture.Parent);
        var security = directory.GetAccessControl();
        var everyone = new SecurityIdentifier(WellKnownSidType.WorldSid, null);
        security.AddAccessRule(new FileSystemAccessRule(
            everyone, FileSystemRights.CreateDirectories, AccessControlType.Allow));
        security.AddAccessRule(new FileSystemAccessRule(
            everyone, FileSystemRights.Modify,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
            PropagationFlags.InheritOnly, AccessControlType.Allow));
        directory.SetAccessControl(security);

        using var guard = PrivateUpdateRoot.Open(fixture.Root, fixture.Packages);
    }

    [Fact]
    public void AncestorRootAndPackagesCannotBeRenamedWhileGuardIsHeld()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        using (PrivateUpdateRoot.Open(fixture.Root, fixture.Packages)) {
            Assert.ThrowsAny<IOException>(() => Directory.Move(fixture.Parent, fixture.Parent + "-moved"));
            Assert.ThrowsAny<IOException>(() => Directory.Move(fixture.Packages, fixture.Packages + "-moved"));
            Assert.ThrowsAny<IOException>(() => Directory.Move(fixture.Root, fixture.Root + "-moved"));
        }
        Directory.Move(fixture.Parent, fixture.Parent + "-moved");
        Directory.Move(fixture.Parent + "-moved", fixture.Parent);
        Directory.Move(fixture.Packages, fixture.Packages + "-moved");
        Directory.Move(fixture.Packages + "-moved", fixture.Packages);
        Directory.Move(fixture.Root, fixture.Root + "-moved");
        Directory.Move(fixture.Root + "-moved", fixture.Root);
    }

    [Fact]
    public void InputHandleDeniesNewWritesAndRenamesUntilDisposed()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var path = Path.Combine(fixture.Packages, "base.nupkg");
        File.WriteAllText(path, "authenticated bytes");

        using (PrivateUpdateRoot.OpenFile(path)) {
            Assert.ThrowsAny<IOException>(() => {
                using var writer = new FileStream(path, FileMode.Open, FileAccess.Write, FileShare.ReadWrite | FileShare.Delete);
            });
            Assert.ThrowsAny<IOException>(() => File.Move(path, path + ".moved"));
        }

        File.WriteAllText(path, "replacement");
        File.Move(path, path + ".moved");
        Assert.Equal("replacement", File.ReadAllText(path + ".moved"));
    }

    [Fact]
    public void UpdaterWithUntrustedWriteAccessIsRejected()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var path = Path.Combine(fixture.Root, "Update.exe");
        File.WriteAllText(path, "updater");
        using (PrivateUpdateRoot.OpenTrustedFile(path)) { }
        var file = new FileInfo(path);
        var security = file.GetAccessControl();
        security.AddAccessRule(new FileSystemAccessRule(
            new SecurityIdentifier(WellKnownSidType.WorldSid, null),
            FileSystemRights.WriteData, AccessControlType.Allow));
        file.SetAccessControl(security);

        Assert.Throws<IOException>(() => {
            using var updater = PrivateUpdateRoot.OpenTrustedFile(path);
        });
        Assert.Equal("updater", File.ReadAllText(path));
    }

    [Fact]
    public void UpdaterWithHardLinkAliasIsRejectedWithoutChangingEitherName()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var path = Path.Combine(fixture.Root, "Update.exe");
        var alias = Path.Combine(fixture.Root, "alias.exe");
        File.WriteAllText(path, "updater");
        using (PrivateUpdateRoot.OpenTrustedFile(path)) { }
        if (!CreateHardLink(alias, path, IntPtr.Zero)) {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        Assert.Throws<IOException>(() => {
            using var updater = PrivateUpdateRoot.OpenTrustedFile(path);
        });
        Assert.Equal("updater", File.ReadAllText(path));
        Assert.Equal("updater", File.ReadAllText(alias));
    }

    [Fact]
    public void FullPackageWithUntrustedWriteAccessIsRejected()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var path = Path.Combine(fixture.Packages, "full.nupkg");
        File.WriteAllText(path, "authenticated package");
        using (PrivateUpdateRoot.OpenTrustedFile(path)) { }
        var file = new FileInfo(path);
        var security = file.GetAccessControl();
        security.AddAccessRule(new FileSystemAccessRule(
            new SecurityIdentifier(WellKnownSidType.WorldSid, null),
            FileSystemRights.WriteData, AccessControlType.Allow));
        file.SetAccessControl(security);

        Assert.Throws<IOException>(() => {
            using var package = PrivateUpdateRoot.OpenTrustedFile(path);
        });
        Assert.Equal("authenticated package", File.ReadAllText(path));
    }

    [Fact]
    public void FullPackageWithHardLinkAliasIsRejectedWithoutChangingEitherName()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var path = Path.Combine(fixture.Packages, "full.nupkg");
        var alias = Path.Combine(fixture.Packages, "alias.nupkg");
        File.WriteAllText(path, "authenticated package");
        using (PrivateUpdateRoot.OpenTrustedFile(path)) { }
        if (!CreateHardLink(alias, path, IntPtr.Zero)) {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        Assert.Throws<IOException>(() => {
            using var package = PrivateUpdateRoot.OpenTrustedFile(path);
        });
        Assert.Equal("authenticated package", File.ReadAllText(path));
        Assert.Equal("authenticated package", File.ReadAllText(alias));
    }

    [Fact]
    public void SymlinkInputIsRejected()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var target = Path.Combine(fixture.Packages, "target.nupkg");
        var link = Path.Combine(fixture.Packages, "link.nupkg");
        File.WriteAllText(target, "bytes");
        try {
            File.CreateSymbolicLink(link, target);
        } catch (Exception ex) when (ex is UnauthorizedAccessException or IOException) {
            Assert.Skip($"INCONCLUSIVE: creating a symbolic link is unavailable: {ex.Message}");
        }

        var error = Record.Exception(() => {
            using var input = PrivateUpdateRoot.OpenFile(link);
        });
        Assert.True(error is IOException or Win32Exception, $"Expected safe rejection; got {error?.ToString() ?? "success"}");
    }

    [Fact]
    public void SymlinkedPackagesDirectoryIsRejected()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var target = Path.Combine(fixture.Root, "real-packages");
        Directory.Move(fixture.Packages, target);
        try {
            Directory.CreateSymbolicLink(fixture.Packages, target);
        } catch (Exception ex) when (ex is UnauthorizedAccessException or IOException) {
            Assert.Skip($"INCONCLUSIVE: creating a directory symbolic link is unavailable: {ex.Message}");
        }

        var error = Record.Exception(() => {
            using var guard = PrivateUpdateRoot.Open(fixture.Root, fixture.Packages);
        });
        Assert.True(error is IOException or Win32Exception, $"Expected safe rejection; got {error?.ToString() ?? "success"}");
    }

    [Fact]
    public void JunctionPackagesDirectoryIsRejectedWithoutTouchingTarget()
    {
        RequireQualifiedRunner();
        using var fixture = new Fixture();
        fixture.AssertBaselineAccepted();
        var target = Path.Combine(fixture.Root, "real-packages");
        Directory.Move(fixture.Packages, target);
        var canary = Path.Combine(target, "canary");
        File.WriteAllText(canary, "untouched target");
        var startInfo = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "cmd.exe")) {
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            CreateNoWindow = true,
        };
        foreach (var argument in new[] { "/d", "/c", "mklink", "/J", fixture.Packages, target })
            startInfo.ArgumentList.Add(argument);
        using var process = Process.Start(startInfo) ?? throw new IOException("Could not start mklink.");
        var output = process.StandardOutput.ReadToEnd();
        var errorOutput = process.StandardError.ReadToEnd();
        process.WaitForExit();
        Assert.True(process.ExitCode == 0, $"Could not create an isolated NTFS junction: {output} {errorOutput}");
        Assert.True((File.GetAttributes(fixture.Packages) & FileAttributes.ReparsePoint) != 0);

        var error = Record.Exception(() => {
            using var guard = PrivateUpdateRoot.Open(fixture.Root, fixture.Packages);
        });
        Assert.True(error is IOException or Win32Exception, $"Expected safe rejection; got {error?.ToString() ?? "success"}");
        Assert.Equal("untouched target", File.ReadAllText(canary));
    }

    private static void RequireQualifiedRunner() =>
        Assert.SkipUnless(OperatingSystem.IsWindows() &&
            Environment.GetEnvironmentVariable("VELOPACK_RUN_PRIVATE_ROOT_TESTS") == "1",
            "INCONCLUSIVE: requires an opted-in non-elevated local-NTFS runner with trusted ancestors.");

    [DllImport("kernel32.dll", EntryPoint = "CreateHardLinkW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CreateHardLink(string newFileName, string existingFileName, IntPtr securityAttributes);

    private sealed class Fixture : IDisposable
    {
        public string Parent { get; } = Path.Combine(Path.GetTempPath(), $"velopack-private-root-{Guid.NewGuid():N}");
        public string Root => Path.Combine(Parent, "install");
        public string Packages => Path.Combine(Root, "packages");

        public Fixture()
        {
            Directory.CreateDirectory(Packages);
            SetPrivate(Parent);
            SetPrivate(Root);
            SetPrivate(Packages);
        }

        public void AssertBaselineAccepted()
        {
            using var guard = PrivateUpdateRoot.Open(Root, Packages);
        }

        private static void SetPrivate(string path)
        {
            using var identity = WindowsIdentity.GetCurrent();
            var user = identity.User ?? throw new InvalidOperationException("The test token has no user SID.");
            var security = new DirectorySecurity();
            security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
            security.SetOwner(user);
            foreach (var sid in new[] {
                user,
                new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null),
                new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
            }) {
                security.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.FullControl,
                    InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                    PropagationFlags.None, AccessControlType.Allow));
            }
            new DirectoryInfo(path).SetAccessControl(security);
        }

        public void Dispose()
        {
            if (!ExistsWithoutFollowing(Parent))
                return;
            // Recursive delete follows a packages junction and can throw
            // UnauthorizedAccessException, or delete a target outside this fixture.
            // Remove each reparse point as a link, then delete the real tree once.
            RemoveReparsePointsWithoutFollowing(Parent);
            if (IsReparsePoint(Parent)) {
                Directory.Delete(Parent, recursive: false);
                return;
            }
            Directory.Delete(Parent, recursive: true);
        }

        private static void RemoveReparsePointsWithoutFollowing(string directory)
        {
            if (IsReparsePoint(directory))
                return;
            foreach (var child in new DirectoryInfo(directory).EnumerateFileSystemInfos()) {
                if ((child.Attributes & FileAttributes.ReparsePoint) != 0) {
                    if ((child.Attributes & FileAttributes.Directory) != 0)
                        Directory.Delete(child.FullName, recursive: false);
                    else
                        child.Delete();
                    continue;
                }
                if ((child.Attributes & FileAttributes.Directory) != 0)
                    RemoveReparsePointsWithoutFollowing(child.FullName);
            }
        }

        private static bool ExistsWithoutFollowing(string path)
        {
            try {
                File.GetAttributes(path);
                return true;
            } catch (Exception ex) when (ex is FileNotFoundException or DirectoryNotFoundException) {
                return false;
            }
        }

        private static bool IsReparsePoint(string path) =>
            (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0;
    }
}

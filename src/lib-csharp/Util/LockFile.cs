using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using Velopack.Exceptions;

namespace Velopack.Util
{
    /// <summary>
    /// An exclusive lock on a file, which keeps other processes and other holders in this process out.
    /// Disposing releases the lock, it does not delete the file.
    /// </summary>
    internal sealed class LockFile : IDisposable
    {
        public bool IsLocked => _fileStream != null;

        private readonly string _filePath;
        private FileStream? _fileStream;

        public LockFile(string path)
        {
            _filePath = path;
        }

        /// <summary>
        /// Acquires the lock, retrying for about a second while it is held.
        /// </summary>
        public async Task LockAsync()
        {
            try {
                await IoUtil.RetryAsync(
                    () => {
                        Lock();
                        return Task.CompletedTask;
                    }).ConfigureAwait(false);
            } catch (Exception ex) {
                throw new AcquireLockFailedException(ex);
            }
        }

        /// <summary>
        /// Tries to acquire the lock once, without retrying. Returns false when it is held.
        /// </summary>
        public bool TryLock()
        {
            try {
                Lock();
                return true;
            } catch (Exception) {
                return false;
            }
        }

        private void Lock()
        {
            if (IsLocked) {
                return;
            }

            var stream = new FileStream(_filePath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None, bufferSize: 1);
            try {
                if (!VelopackRuntimeInfo.IsWindows) {
                    UnixExclusiveLock(stream);
                }
            } catch {
                stream.Dispose();
                throw;
            }

            _fileStream = stream;
        }

        // .NET takes this lock for FileShare.None too, but it ignores some failures, and other runtimes may not take it
        private static void UnixExclusiveLock(FileStream stream)
        {
            const int LOCK_EX = 2;
            const int LOCK_NB = 4;
            if (flock(stream.SafeFileHandle, LOCK_EX | LOCK_NB) != 0) {
                int errno = Marshal.GetLastWin32Error();
                throw new IOException($"flock failed, errno: {errno}", new Win32Exception(errno));
            }
        }

        [DllImport("libc", SetLastError = true)]
        private static extern int flock(SafeHandle fd, int operation);

        public void Dispose()
        {
            _fileStream?.Dispose();
            _fileStream = null;
        }
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Logging;
using Velopack.Util;

namespace Velopack.Util
{
    internal static class EasyZip
    {
        internal const string SYMLINK_EXT = ".__symlink";

        public static async Task CreateZipFromDirectoryAsync(IVelopackLogger logger, string outputFile, string directoryToCompress, Action<int>? progress = null,
            CompressionLevel compressionLevel = CompressionLevel.Optimal, CancellationToken cancelToken = default)
        {
            progress ??= (x => { });
            logger.Debug($"Compressing '{directoryToCompress}' to '{outputFile}' using System.IO.Compression...");

            // we have stopped using ZipFile so we can add async and determinism.
            // ZipFile.CreateFromDirectory(directoryToCompress, outputFile);
            try {
                await DeterministicCreateFromDirectoryAsync(directoryToCompress, outputFile, compressionLevel, progress, cancelToken).ConfigureAwait(false);
            } catch {
                try { File.Delete(outputFile); } catch { }

                throw;
            }
        }

        private static char s_pathSeperator = '/';
        public static readonly DateTime ZipFormatMinDate = new DateTime(1980, 1, 1, 0, 0, 0, DateTimeKind.Utc);

        private static async Task DeterministicCreateFromDirectoryAsync(string sourceDirectoryName, string destinationArchiveFileName,
            CompressionLevel compressionLevel,
            Action<int> progress, CancellationToken cancelToken)
        {
            Encoding entryNameEncoding = Encoding.UTF8;
            sourceDirectoryName = Path.GetFullPath(sourceDirectoryName);
            destinationArchiveFileName = Path.GetFullPath(destinationArchiveFileName);
            using ZipArchive zipArchive = ZipFile.Open(destinationArchiveFileName, ZipArchiveMode.Create, entryNameEncoding);
            DirectoryInfo directoryInfo = new DirectoryInfo(sourceDirectoryName);
            string fullName = directoryInfo.FullName;

            long totalBytes = directoryInfo.EnumerateFiles("*", SearchOption.AllDirectories).Sum(f => f.Length);
            long processedBytes = 0L;

            var dirsToProcess = new Stack<DirectoryInfo>();
            dirsToProcess.Push(directoryInfo);

            while (dirsToProcess.Count > 0) {
                cancelToken.ThrowIfCancellationRequested();
                var dir = dirsToProcess.Pop();

                // if dir is a symlink, write it as a file containing path to target
                if (SymbolicLink.Exists(dir.FullName)) {
                    string entryName = EntryFromPath(dir.FullName, fullName.Length, dir.FullName.Length - fullName.Length);
                    string symlinkTarget = GetSymlinkEntryTarget(dir, sourceDirectoryName);
                    var entry = zipArchive.CreateEntry(entryName + SYMLINK_EXT);
                    using (var writer = new StreamWriter(entry.Open())) {
                        await writer.WriteAsync(symlinkTarget).ConfigureAwait(false);
                    }

                    continue;
                }

                // if directory is empty, write it as an empty entry ending in s_pathSeperator
                if (IsDirEmpty(dir)) {
                    string entryName = EntryFromPath(dir.FullName, fullName.Length, dir.FullName.Length - fullName.Length);
                    var entry = zipArchive.CreateEntry(entryName + s_pathSeperator);
                    entry.LastWriteTime = ZipFormatMinDate;
                    continue;
                }

                // if none of the above, this is just a regular folder - so we'll enumerate dirs and add them to the search stack and
                // enumerate files and add them to the archive
                foreach (var subdir in dir.EnumerateDirectories("*", SearchOption.TopDirectoryOnly)) {
                    dirsToProcess.Push(subdir);
                }

                var files = dir
                    .EnumerateFiles("*", SearchOption.TopDirectoryOnly)
                    .OrderBy(f => f.FullName)
                    .ToArray();

                for (var i = 0; i < files.Length; i++) {
                    cancelToken.ThrowIfCancellationRequested();
                    var fileInfo = files[i];
                    int length = fileInfo.FullName.Length - fullName.Length;
                    string entryName = EntryFromPath(fileInfo.FullName, fullName.Length, length);

                    if (SymbolicLink.Exists(fileInfo.FullName)) {
                        // Handle symlink: Store the symlink target instead of its content
                        string symlinkTarget = GetSymlinkEntryTarget(fileInfo, sourceDirectoryName);
                        var entry = zipArchive.CreateEntry(entryName + SYMLINK_EXT);
                        using (var writer = new StreamWriter(entry.Open())) {
                            await writer.WriteAsync(symlinkTarget).ConfigureAwait(false);
                        }

                        continue;
                    }

                    // Regular file handling
                    var sourceFileName = fileInfo.FullName;
                    using Stream stream = File.Open(sourceFileName, FileMode.Open, FileAccess.Read, FileShare.Read);
                    ZipArchiveEntry zipArchiveEntry = zipArchive.CreateEntry(entryName, compressionLevel);
                    zipArchiveEntry.LastWriteTime = ZipFormatMinDate;

                    byte[] buffer = new byte[81920];
                    int bytesRead;
                    using (Stream destination = zipArchiveEntry.Open()) {
                        while ((bytesRead = await stream.ReadAsync(buffer, 0, buffer.Length, cancelToken).ConfigureAwait(false)) > 0) {
                            cancelToken.ThrowIfCancellationRequested();
                            await destination.WriteAsync(buffer, 0, bytesRead, cancelToken).ConfigureAwait(false);
                            processedBytes += bytesRead;
                            progress((int) ((double) ++processedBytes / totalBytes * 100));
                        }
                    }
                }
            }
        }

        /// <summary>
        /// The content of a symlink's zip entry: its target relative to the link, with '/' separators and one trailing '/' for a
        /// directory. Throws if the target leads out of <paramref name="rootDirectory"/>.
        /// </summary>
        internal static string GetSymlinkEntryTarget(FileSystemInfo link, string rootDirectory)
        {
            string target = SymbolicLink.GetTarget(link.FullName, relative: true).Replace(Path.DirectorySeparatorChar, s_pathSeperator);
            if (link is DirectoryInfo) target = target.TrimEnd(s_pathSeperator) + s_pathSeperator;

            string linkPath = PathUtil.MakePathRelativeTo(rootDirectory, link.FullName).Replace(Path.DirectorySeparatorChar, s_pathSeperator);
            if (!PathUtil.IsFileInDirectory(SymbolicLink.GetTarget(link.FullName, relative: false), rootDirectory)
                || !IsSymlinkTargetInPackage(linkPath, target)) {
                throw new IOException(
                    $"The symbolic link '{linkPath}' -> '{target}' cannot be packaged. Its target must be in the package, "
                    + "without a tab or line break, and '..' can only be at the start of the target.");
            }

            return target;
        }

        /// <summary>
        /// The rule of the update binary for the target of a link, which refuses the whole package otherwise. A '..' after a name is
        /// not allowed, because that name can be a link itself, and then the text does not say where the target is.
        /// </summary>
        internal static bool IsSymlinkTargetInPackage(string linkPath, string target)
        {
            if (target.EndsWith("/")) target = target.Substring(0, target.Length - 1); // a directory link
            var segments = target.Split('/');
            var start = segments.TakeWhile(segment => segment is "." or "..").ToArray();
            return target.IndexOfAny(new[] { '\t', '\n' }) == -1
                && start.Count(segment => segment == "..") <= linkPath.Count(c => c == '/')
                && segments.Skip(start.Length).All(segment => segment is not ("" or ".."));
        }

        private static string EntryFromPath(string entry, int offset, int length)
        {
            while (length > 0 && (entry[offset] == Path.DirectorySeparatorChar || entry[offset] == Path.AltDirectorySeparatorChar)) {
                offset++;
                length--;
            }

            if (length == 0) {
                return string.Empty;
            }

            char[] array = entry.ToCharArray(offset, length);
            for (int i = 0; i < array.Length; i++) {
                if (array[i] == Path.DirectorySeparatorChar || array[i] == Path.AltDirectorySeparatorChar) {
                    array[i] = s_pathSeperator;
                }
            }

            return new string(array);
        }

        private static bool IsDirEmpty(DirectoryInfo possiblyEmptyDir)
        {
            using (IEnumerator<FileSystemInfo> enumerator = possiblyEmptyDir.EnumerateFileSystemInfos("*", SearchOption.AllDirectories).GetEnumerator()) {
                if (enumerator.MoveNext()) {
                    FileSystemInfo current = enumerator.Current;
                    return false;
                }
            }

            return true;
        }
    }
}
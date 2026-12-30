using System;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Logging;

namespace Velopack.Sources
{
    /// <summary>
    /// Abstraction for finding and downloading updates from a package source / repository.
    /// An implementation may copy a file from a local repository, download from a web address, 
    /// or even use third party services and parse proprietary data to produce a package feed.
    /// </summary>
    public interface IUpdateSource
    {
        /// <summary>
        /// Retrieve the list of available remote releases from the package source. These releases
        /// can subsequently be downloaded with <see cref="DownloadReleaseEntry(IVelopackLogger, VelopackAsset, string, Action{int}, CancellationToken)"/>.
        /// </summary>
        /// <param name="logger">The logger to use for any diagnostic messages.</param>
        /// <param name="appId"></param>
        /// <param name="channel">Release channel to filter packages by. Can be null, which is the 
        ///     default channel for this operating system.</param>
        /// <param name="stagingId">A persistent user-id, used for calculating whether a specific
        ///     release should be available to this user or not. (eg, for the purposes of rolling out
        ///     an update to only a small portion of users at a time).</param>
        /// <param name="latestLocalRelease">The latest / current local release. If specified,
        ///     metadata from this package may be provided to the remote server (such as package id,
        ///     or cpu architecture) to ensure that the correct package is downloaded for this user.
        /// </param>
        /// <returns>An array of <see cref="VelopackAsset"/> objects that are available for download
        /// and are applicable to this user.</returns>
        Task<VelopackAssetFeed> GetReleaseFeed(IVelopackLogger logger, string? appId, string channel, Guid? stagingId = null, VelopackAsset? latestLocalRelease = null);

        /// <summary>
        /// Download the specified <see cref="VelopackAsset"/> to the provided local file path.
        /// </summary>
        /// <param name="releaseEntry">The release to download.</param>
        /// <param name="localFile">The path on the local disk to store the file. If this file exists,
        /// it will be overwritten.</param>
        /// <param name="progress">This delegate will be executed with values from 0-100 as the
        /// download is being processed.</param>
        /// <param name="logger">The logger to use for any diagnostic messages.</param>
        /// <param name="cancelToken">A token to use to cancel the request.</param>
        Task DownloadReleaseEntry(IVelopackLogger logger, VelopackAsset releaseEntry, string localFile, Action<int> progress, CancellationToken cancelToken = default);

        /// <summary>
        /// Download a part of the specified <see cref="VelopackAsset"/>: exactly <paramref name="length"/> bytes, starting at
        /// <paramref name="offset"/>. With this method an update downloads only what differs from the installed app; without it,
        /// the whole package is downloaded with
        /// <see cref="DownloadReleaseEntry(IVelopackLogger, VelopackAsset, string, Action{int}, CancellationToken)"/>.
        /// </summary>
        /// <remarks>
        /// <list type="bullet">
        /// <item>Make one plain request, without retries, resuming or checksums: the caller tries a failed call again, and every
        /// byte is verified later.</item>
        /// <item>The method is called from up to 4 threads at once.</item>
        /// <item>A call asks for at most 1 MiB, except for a part that cannot be split (at most 64 MiB).</item>
        /// <item>Throw <see cref="NotSupportedException"/> or <see cref="NotImplementedException"/> when the source has no ranges.
        /// Another number of bytes than <paramref name="length"/> means the same (for example a server that sent the whole file).
        /// Any other exception is a failure, and the call is tried again.</item>
        /// <item>An <see cref="OperationCanceledException"/> cancels the update only if <paramref name="cancelToken"/> was
        /// cancelled, otherwise it is a failure.</item>
        /// <item>A request that the server leaves hanging must fail by itself: the caller sets no time limit.</item>
        /// </list>
        /// </remarks>
        /// <param name="logger">The logger to use for any diagnostic messages.</param>
        /// <param name="releaseEntry">The release to download from.</param>
        /// <param name="offset">The position of the first byte in the package.</param>
        /// <param name="length">The number of bytes.</param>
        /// <param name="cancelToken">A token to use to cancel the request.</param>
        Task<byte[]> DownloadReleaseEntryRange(IVelopackLogger logger, VelopackAsset releaseEntry, long offset, int length,
            CancellationToken cancelToken = default);
    }
}

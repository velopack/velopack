using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Logging;
using Velopack.Sources;

namespace Velopack.Staging
{
    /// <summary> Downloads ranges of one package from a source and appends them to the <c>ranges.bin</c> of the update. </summary>
    internal sealed class RangeFetcher
    {
        private const int Parallelism = 4;
        private const int MaxRetries = 8;
        private const double MaxWaitSeconds = 30;

        private readonly IVelopackLogger _log;
        private readonly IUpdateSource _source;
        private readonly VelopackAsset _asset;
        private readonly Func<TimeSpan, CancellationToken, Task> _delay;
        private readonly Random _random = new();
        private int _arrived;

        public RangeFetcher(IVelopackLogger log, IUpdateSource source, VelopackAsset asset, Func<TimeSpan, CancellationToken, Task> delay)
        {
            _log = log;
            _source = source;
            _asset = asset;
            _delay = delay;
        }

        /// <summary>
        /// Downloads <paramref name="ranges"/> and appends each to <paramref name="file"/> as one record. Returns false when the
        /// source has no ranges: it says so, returns something else, or fails until this gives up without one range since this
        /// object was made. Once a range has arrived, giving up throws the failure, and a later call continues.
        /// </summary>
        /// <param name="ranges">What to download.</param>
        /// <param name="file">The file to append to.</param>
        /// <param name="progress">Called with the number of bytes that have arrived.</param>
        /// <param name="cancelToken">A token to use to cancel the download.</param>
        public async Task<bool> FetchAsync(IReadOnlyCollection<NeededRange> ranges, string file, Action<long> progress, CancellationToken cancelToken)
        {
            using var writer = new BinaryWriter(new FileStream(file, FileMode.Append, FileAccess.Write, FileShare.Read));
            using var stop = CancellationTokenSource.CreateLinkedTokenSource(cancelToken);
            var queue = new ConcurrentQueue<NeededRange>(ranges);
            long bytesArrived = 0;
            Exception? failure = null;

            async Task Work()
            {
                try {
                    while (!stop.IsCancellationRequested && queue.TryDequeue(out var range)) {
                        var bytes = await DownloadAsync(range, stop.Token, cancelToken).ConfigureAwait(false);
                        if (bytes == null) return;
                        lock (writer) {
                            Append(writer, range, bytes);
                            bytesArrived += bytes.Length;
                            progress(bytesArrived);
                        }
                    }
                } catch (Exception ex) {
                    // the other workers finish the request they are at
                    Interlocked.CompareExchange(ref failure, ex, null);
                    stop.Cancel();
                }
            }

            await Task.WhenAll(Enumerable.Range(0, Math.Min(Parallelism, ranges.Count)).Select(_ => Task.Run(Work))).ConfigureAwait(false);

            cancelToken.ThrowIfCancellationRequested();
            if (failure == null) return true;
            if (IsNotSupported(failure) || _arrived == 0) {
                _log.Info($"The update source does not provide ranges of the package: {failure.Message}");
                return false;
            }

            throw new IOException($"The download of the update was interrupted: {failure.Message}", failure);
        }

        /// <summary> Downloads one range. Returns null when another worker has given up while this one waited to try again. </summary>
        private async Task<byte[]?> DownloadAsync(NeededRange range, CancellationToken stop, CancellationToken cancelToken)
        {
            int failures = 0;
            int arrivedBefore = _arrived;
            while (true) {
                try {
                    var bytes = await _source.DownloadReleaseEntryRange(_log, _asset, range.Offset, range.Length, cancelToken)
                        .ConfigureAwait(false);
                    if (bytes?.Length != range.Length) {
                        throw new NotSupportedException($"{bytes?.Length ?? 0} bytes came instead of {range.Length}.");
                    }

                    Interlocked.Increment(ref _arrived);
                    return bytes;
                } catch (Exception ex) when (!cancelToken.IsCancellationRequested && !IsNotSupported(ex)) {
                    // whatever arrives shows that the connection works, so it is a new beginning for all workers
                    int arrived = Volatile.Read(ref _arrived);
                    failures = arrived == arrivedBefore ? failures + 1 : 1;
                    arrivedBefore = arrived;
                    if (failures > MaxRetries) throw;

                    var wait = GetWait(failures);
                    _log.Debug($"Range {range.Offset}+{range.Length} failed ({ex.Message}). Retry {failures} in {wait.TotalSeconds:0.#} s.");
                    try {
                        await _delay(wait, stop).ConfigureAwait(false);
                        stop.ThrowIfCancellationRequested();
                    } catch (OperationCanceledException) {
                        return null;
                    }
                }
            }
        }

        /// <summary> Half of the wait is random, so many clients do not come back at the same time. </summary>
        private TimeSpan GetWait(int retry)
        {
            double cap = Math.Min(MaxWaitSeconds, Math.Pow(2, retry));
            lock (_random) {
                return TimeSpan.FromSeconds(cap / 2 * (1 + _random.NextDouble()));
            }
        }

        // the stub that an IDE generates for the method throws NotImplementedException
        private static bool IsNotSupported(Exception ex) => ex is NotSupportedException or NotImplementedException;

        /// <summary> The format is that of <c>src/bins/src/delta/ranges.rs</c>. BinaryWriter is little-endian on every machine. </summary>
        private static void Append(BinaryWriter writer, NeededRange range, byte[] bytes)
        {
            writer.Write(Encoding.ASCII.GetBytes("VRNG"));
            writer.Write((ulong) range.Offset);
            writer.Write((uint) bytes.Length);
            writer.Write(bytes);
            writer.Flush();
        }
    }
}

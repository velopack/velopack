using System;
using System.Collections.Generic;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Util;

namespace Velopack.Sources
{
    /// <inheritdoc cref="IFileDownloader"/>
    public class HttpClientFileDownloader : IFileDownloader
    {
        /// <summary>
        /// The User-Agent sent with requests
        /// </summary>
        public static ProductInfoHeaderValue UserAgent => new("Velopack", VelopackRuntimeInfo.VelopackNugetVersion.ToFullString());

        /// <summary> The waits before the second and the third attempt of a small request (a release feed). </summary>
        private static readonly TimeSpan[] SmallRequestRetryDelays = { TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(3) };

        private const string StatusCodeKey = "StatusCode";

        /// <summary> Set while <see cref="GetRangeReader"/> creates a client. </summary>
        [ThreadStatic]
        private static bool _creatingRangeClient;

        private readonly object _rangeReaderLock = new();
        private HttpRangeReader? _rangeReader;

        /// <summary> How long a server may send nothing before a request fails. </summary>
        internal TimeSpan StallTimeout { get; set; } = TimeSpan.FromSeconds(30);

        /// <summary> Waits before a request is tried again. Tests replace this. </summary>
        internal Func<TimeSpan, CancellationToken, Task> RetryDelay { get; set; } = Task.Delay;

        /// <inheritdoc />
        public virtual async Task DownloadFile(string url, string targetFile, Action<int> progress, IDictionary<string, string>? headers, double timeout,
            CancellationToken cancelToken = default)
        {
            using var client = CreateHttpClient(headers, timeout);
            await TryDownloadThenLowercase(
                async (reqUrl) => {
                    using (var fs = File.Open(targetFile, FileMode.Create)) {
                        await DownloadToStreamInternal(client, reqUrl, fs, progress, cancelToken).ConfigureAwait(false);
                    }

                    return true;
                },
                url).ConfigureAwait(false);
        }

        /// <inheritdoc />
        public virtual async Task<byte[]> DownloadBytes(string url, IDictionary<string, string>? headers, double timeout)
        {
            return await DownloadWithRetriesAsync(url, headers, timeout).ConfigureAwait(false);
        }

        /// <inheritdoc />
        public virtual async Task<string> DownloadString(string url, IDictionary<string, string>? headers, double timeout)
        {
            var bytes = await DownloadWithRetriesAsync(url, headers, timeout).ConfigureAwait(false);
            return CoreUtil.RemoveByteOrderMarkerIfPresent(bytes);
        }

        /// <summary> Downloads a small file. A failure that may be temporary is retried twice. </summary>
        private async Task<byte[]> DownloadWithRetriesAsync(string url, IDictionary<string, string>? headers, double timeout)
        {
            using var client = CreateHttpClient(headers, timeout);
            using var cts = new CancellationTokenSource(client.Timeout);
            for (int attempt = 0;; attempt++) {
                try {
                    return await TryDownloadThenLowercase(
                        async (reqUrl) => {
                            using var ms = new MemoryStream();
                            await DownloadToStreamInternal(client, reqUrl, ms, cancelToken: cts.Token).ConfigureAwait(false);
                            return ms.ToArray();
                        },
                        url).ConfigureAwait(false);
                } catch (Exception ex) when (attempt < SmallRequestRetryDelays.Length && IsTemporary(ex)) {
                    await RetryDelay(SmallRequestRetryDelays[attempt], CancellationToken.None).ConfigureAwait(false);
                }
            }
        }

        /// <inheritdoc />
        public virtual async Task<byte[]> DownloadRange(string url, long offset, int length, IDictionary<string, string>? headers = null,
            double timeout = 30, CancellationToken cancelToken = default)
        {
            var reader = GetRangeReader(url, headers, timeout);
            try {
                return await reader.ReadAsync(offset, length, cancelToken).ConfigureAwait(false);
            } catch (NotSupportedException) {
                // the next update begins with a new client, whose authentication can be another one
                lock (_rangeReaderLock) {
                    _rangeReader = null;
                }

                throw;
            }
        }

        /// <summary> The reader of the last range is kept, so the ranges of one file share a client and its connections. </summary>
        private HttpRangeReader GetRangeReader(string url, IDictionary<string, string>? headers, double timeout)
        {
            lock (_rangeReaderLock) {
                if (_rangeReader == null || !_rangeReader.IsFor(url, headers)) {
                    _creatingRangeClient = true;
                    try {
                        _rangeReader = new HttpRangeReader(CreateHttpClient(headers, timeout), url, headers, StallTimeout, RetryDelay);
                    } finally {
                        _creatingRangeClient = false;
                    }
                }

                return _rangeReader;
            }
        }

        /// <summary>
        /// Tries to download a string from the specified url. If it fails, it will attempt to
        /// download the string again with the url lowercased. This is useful for services that
        /// are case-sensitive yet corrupt the case on upload.
        /// </summary>
        protected virtual async Task<T> TryDownloadThenLowercase<T>(Func<string, Task<T>> downloadFunc, string url)
        {
            try {
                return await downloadFunc(url).ConfigureAwait(false);
            } catch when (url != url.ToLower()) {
                try {
                    // NB: Some super brain-dead services are case-sensitive yet 
                    // corrupt case on upload. I can't even.
                    return await downloadFunc(url.ToLower()).ConfigureAwait(false);
                } catch {
                    // we don't want to throw the "fallback" exception
                }

                throw; // rethrow the original exception
            }
        }

        /// <summary>
        /// Asynchronously downloads a remote url to the specified destination stream while 
        /// providing progress updates.
        /// </summary>
        protected virtual async Task DownloadToStreamInternal(HttpClient client, string requestUri, Stream destination, Action<int>? progress = null,
            CancellationToken cancelToken = default)
        {
            try {
                using var response = await GetResponseAsync(client, requestUri, cancelToken).ConfigureAwait(false);
                using var download = await response.Content.ReadAsStreamAsync().ConfigureAwait(false);
                await CopyWithProgressAsync(response, download, destination, progress, cancelToken).ConfigureAwait(false);
            } catch (OperationCanceledException ex) when (!cancelToken.IsCancellationRequested) {
                throw new TimeoutException($"The request to '{requestUri}' timed out.", ex);
            }
        }

        private async Task<HttpResponseMessage> GetResponseAsync(HttpClient client, string requestUri, CancellationToken cancelToken)
        {
            using var headersCts = CancellationTokenSource.CreateLinkedTokenSource(cancelToken);
            headersCts.CancelAfter(StallTimeout);

            // https://stackoverflow.com/a/46497896/184746
            // Get the http headers first to examine the content length
            var response = await client.GetAsync(requestUri, HttpCompletionOption.ResponseHeadersRead, headersCts.Token).ConfigureAwait(false);
            try {
                return response.EnsureSuccessStatusCode();
            } catch (HttpRequestException ex) {
                ex.Data[StatusCodeKey] = (int) response.StatusCode;
                response.Dispose();
                throw;
            }
        }

        private async Task CopyWithProgressAsync(HttpResponseMessage response, Stream download, Stream destination, Action<int>? progress,
            CancellationToken cancelToken)
        {
            var contentLength = response.Content.Headers.ContentLength;
            var buffer = new byte[81920];
            long totalBytesRead = 0;
            int bytesRead;
            int lastProgress = 0;
            while ((bytesRead = await HttpUtil.ReadWithStallTimeoutAsync(response, download, buffer, 0, buffer.Length, StallTimeout, cancelToken)
                       .ConfigureAwait(false)) != 0) {
                await destination.WriteAsync(buffer, 0, bytesRead, cancelToken).ConfigureAwait(false);
                totalBytesRead += bytesRead;
                cancelToken.ThrowIfCancellationRequested();

                // Ignore progress reporting when no progress reporter was
                // passed or when the content length is unknown
                if (progress == null || !contentLength.HasValue)
                    continue;

                // Convert absolute progress (bytes downloaded) into relative progress (0% - 100%)
                // and don't report progress < 3% difference, kind of like a shitty debounce.
                var curProgress = (int) ((double) totalBytesRead / contentLength.Value * 100);
                if (curProgress - lastProgress >= 3) {
                    lastProgress = curProgress;
                    progress(curProgress);
                }
            }

            if (progress != null && contentLength.HasValue && lastProgress < 100)
                progress(100);
        }

        /// <summary> True if the same request may succeed when it is sent again. </summary>
        private static bool IsTemporary(Exception ex)
        {
            if (ex.Data[StatusCodeKey] is int status)
                return status is 408 or 429 or >= 500;
            return ex is HttpRequestException or IOException or TimeoutException;
        }

        /// <summary>
        /// Creates a new <see cref="HttpClientHandler"/> with default settings, used for
        /// new <see cref="HttpClient"/>'s. Override this function to add client certificates,
        /// proxy configurations, cookies, or change other http behaviors.
        /// </summary>
        protected virtual HttpClientHandler CreateHttpClientHandler()
        {
            // a range reader follows redirects itself and needs the bytes as they are stored
            var handler = new HttpClientHandler() {
                AllowAutoRedirect = !_creatingRangeClient,
                AutomaticDecompression = _creatingRangeClient ? DecompressionMethods.None : DecompressionMethods.GZip | DecompressionMethods.Deflate,
            };

            try {
                handler.MaxAutomaticRedirections = 10;
            } catch (ArgumentOutOfRangeException) {
                // NSUrlSessionHandler (Mac Catalyst) does not allow lowering the redirect limit
            }

            try {
                handler.MaxConnectionsPerServer = 8; // only 2 by default on .NET Framework
            } catch (PlatformNotSupportedException) {
                // not supported on some runtimes (eg. Mono / Unity)
            }

            return handler;
        }

        /// <summary>
        /// Creates a new <see cref="HttpClient"/> for every request.
        /// </summary>
        protected virtual HttpClient CreateHttpClient(IDictionary<string, string>? headers, double timeout)
        {
            var client = new HttpClient(CreateHttpClientHandler());
            client.DefaultRequestHeaders.UserAgent.Add(UserAgent);

            foreach (var header in headers ?? new Dictionary<string, string>()) {
                client.DefaultRequestHeaders.Add(header.Key, header.Value);
            }

            client.Timeout = TimeSpan.FromMinutes(timeout);
            return client;
        }
    }
}
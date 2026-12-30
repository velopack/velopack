using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Threading;
using System.Threading.Tasks;
using Velopack.Util;

namespace Velopack.Sources
{
    /// <summary>
    /// Reads byte ranges of one URL over HTTP, from several threads at once. The URL that the original one redirects to is
    /// used for all later requests, until the server refuses it.
    /// </summary>
    internal sealed class HttpRangeReader
    {
        private const int MaxRedirects = 10;
        private static readonly TimeSpan MaxRetryAfter = TimeSpan.FromSeconds(60);

        private readonly HttpClient _client;
        private readonly string _url;
        private readonly Uri _originalUri;
        private readonly IDictionary<string, string>? _headers;
        private readonly List<KeyValuePair<string, IEnumerable<string>>> _clientHeaders;
        private readonly TimeSpan _stallTimeout;
        private readonly Func<TimeSpan, CancellationToken, Task> _delay;
        private readonly object _notBeforeLock = new();
        private volatile Uri? _redirectedUri;
        private DateTime _notBefore;

        /// <summary>
        /// The default headers of <paramref name="client"/> are sent per request instead, so that <c>Authorization</c> never
        /// goes to another origin than the one of <paramref name="url"/>.
        /// </summary>
        public HttpRangeReader(HttpClient client, string url, IDictionary<string, string>? headers, TimeSpan stallTimeout,
            Func<TimeSpan, CancellationToken, Task> delay)
        {
            _client = client;
            _url = url;
            _originalUri = new Uri(url, UriKind.Absolute);
            _headers = headers;
            _clientHeaders = client.DefaultRequestHeaders.ToList();
            client.DefaultRequestHeaders.Clear();
            _stallTimeout = stallTimeout;
            _delay = delay;
        }

        /// <summary> Whether this reader was made for the given URL and headers. </summary>
        public bool IsFor(string url, IDictionary<string, string>? headers)
        {
            return url == _url
                && (headers?.Count ?? 0) == (_headers?.Count ?? 0)
                && (headers == null || headers.All(h => _headers!.TryGetValue(h.Key, out var value) && value == h.Value));
        }

        /// <summary>
        /// Sends one request for <paramref name="length"/> bytes from <paramref name="offset"/>. Throws
        /// <see cref="NotSupportedException"/> when the server does not serve ranges of this file.
        /// </summary>
        public async Task<byte[]> ReadAsync(long offset, int length, CancellationToken cancelToken)
        {
            TimeSpan wait;
            lock (_notBeforeLock) wait = _notBefore - DateTime.UtcNow;
            if (wait > TimeSpan.Zero) {
                await _delay(wait, cancelToken).ConfigureAwait(false);
            }

            try {
                var redirected = _redirectedUri;
                var response = await SendAsync(redirected ?? _originalUri, offset, length, cancelToken).ConfigureAwait(false);
                if (redirected != null && (int) response.StatusCode is 401 or 403 or 404) {
                    // a signed URL has expired
                    response.Dispose();
                    _redirectedUri = null;
                    response = await SendAsync(_originalUri, offset, length, cancelToken).ConfigureAwait(false);
                }

                using (response) {
                    CheckResponse(response, offset, length);
                    return await ReadBodyAsync(response, length, cancelToken).ConfigureAwait(false);
                }
            } catch (OperationCanceledException ex) when (!cancelToken.IsCancellationRequested) {
                throw new TimeoutException($"The request for {length} bytes of '{_url}' timed out.", ex);
            }
        }

        /// <summary> Requests a range from <paramref name="uri"/> and follows redirects. </summary>
        private async Task<HttpResponseMessage> SendAsync(Uri uri, long offset, int length, CancellationToken cancelToken)
        {
            for (int redirects = 0;; redirects++) {
                using var request = new HttpRequestMessage(HttpMethod.Get, uri);
                request.Headers.Range = new RangeHeaderValue(offset, offset + length - 1);
                request.Headers.AcceptEncoding.Add(new StringWithQualityHeaderValue("identity"));
                foreach (var header in _clientHeaders) {
                    if (IsSameOrigin(uri, _originalUri) || !header.Key.Equals("Authorization", StringComparison.OrdinalIgnoreCase)) {
                        request.Headers.TryAddWithoutValidation(header.Key, header.Value);
                    }
                }

                using var headersCts = CancellationTokenSource.CreateLinkedTokenSource(cancelToken);
                headersCts.CancelAfter(_stallTimeout);
                var response = await _client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, headersCts.Token).ConfigureAwait(false);
                var location = response.Headers.Location;
                if ((int) response.StatusCode is not (301 or 302 or 303 or 307 or 308) || location == null || redirects == MaxRedirects) {
                    // a client that follows redirects by itself ended up at the URL of the response
                    uri = response.RequestMessage?.RequestUri ?? uri;
                    if (uri != _originalUri) {
                        _redirectedUri = uri;
                    }

                    return response;
                }

                response.Dispose();
                uri = new Uri(uri, location);
            }
        }

        private void CheckResponse(HttpResponseMessage response, long offset, int length)
        {
            int status = (int) response.StatusCode;
            if (status is 408 or 429 or >= 500) {
                var now = DateTime.UtcNow;
                var retryAfter = response.Headers.RetryAfter;
                var wait = retryAfter?.Date - now ?? retryAfter?.Delta ?? TimeSpan.Zero;
                var notBefore = now + (wait < MaxRetryAfter ? wait : MaxRetryAfter);
                lock (_notBeforeLock) {
                    // another request can have been told to wait longer
                    if (notBefore > _notBefore) _notBefore = notBefore;
                }

                throw new HttpRequestException($"The server answered {status} to a request for a range of '{_url}'.");
            }

            var range = response.Content.Headers.ContentRange;
            bool isRange = status == 206 && range?.Unit == "bytes" && range.From == offset && range.To == offset + length - 1;
            if (!isRange || response.Content.Headers.ContentEncoding.Any(e => !e.Equals("identity", StringComparison.OrdinalIgnoreCase))) {
                throw new NotSupportedException($"The server does not serve ranges of '{_url}' (status {status}, content range '{range}').");
            }
        }

        private async Task<byte[]> ReadBodyAsync(HttpResponseMessage response, int length, CancellationToken cancelToken)
        {
            using var stream = await response.Content.ReadAsStreamAsync().ConfigureAwait(false);
            var bytes = new byte[length];
            for (int read = 0; read < length;) {
                int n = await HttpUtil.ReadWithStallTimeoutAsync(response, stream, bytes, read, length - read, _stallTimeout, cancelToken)
                    .ConfigureAwait(false);
                if (n == 0) {
                    throw new IOException($"The server sent {read} of {length} bytes of '{_url}'.");
                }

                read += n;
            }

            return bytes;
        }

        private static bool IsSameOrigin(Uri a, Uri b)
        {
            return a.Scheme == b.Scheme && a.Host == b.Host && a.Port == b.Port;
        }
    }
}

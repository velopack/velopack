using System;
using System.Collections.Generic;
using System.IO;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;

namespace Velopack.Util
{
    internal static class HttpUtil
    {
        public static Uri AddQueryParamsToUri(Uri uri, IEnumerable<KeyValuePair<string, string>> newQuery)
        {
            var query = System.Web.HttpUtility.ParseQueryString(uri.Query);

            foreach (var entry in newQuery) {
                query[entry.Key] = entry.Value;
            }

            var builder = new UriBuilder(uri);
            builder.Query = query.ToString();

            return builder.Uri;
        }
        
        public static bool IsHttpUrl(string urlOrPath)
        {
            if (!Uri.TryCreate(urlOrPath, UriKind.Absolute, out Uri? uri)) {
                return false;
            }

            return uri.Scheme == Uri.UriSchemeHttp || uri.Scheme == Uri.UriSchemeHttps;
        }
        
        public static Sources.IFileDownloader CreateDefaultDownloader()
        {
            return new Sources.HttpClientFileDownloader();
        }

        public static Uri AppendPathToUri(Uri uri, string path)
        {
            var builder = new UriBuilder(uri);
            if (!builder.Path.EndsWith("/")) {
                builder.Path += "/";
            }

            builder.Path += path;
            return builder.Uri;
        }

        public static Uri EnsureTrailingSlash(Uri uri)
        {
            return AppendPathToUri(uri, "");
        }

        /// <summary>
        /// One body read bounded by <paramref name="stallTimeout"/> and <paramref name="ct"/>. The token alone is not enough:
        /// on .NET Framework the response stream does not observe it once a read is blocked (the base
        /// <c>Stream.ReadAsync</c> only checks it before starting), so a silent connection would hang until
        /// <c>HttpWebRequest.ReadWriteTimeout</c> (5 minutes) and a cancel would wait as long. When the token fires first,
        /// the response is disposed to tear the connection down and the read is abandoned.
        /// </summary>
        public static async Task<int> ReadWithStallTimeoutAsync(HttpResponseMessage response, Stream stream, byte[] buffer, int offset, int count,
            TimeSpan stallTimeout, CancellationToken ct)
        {
            using var readCts = CancellationTokenSource.CreateLinkedTokenSource(ct);
            readCts.CancelAfter(stallTimeout);
            var readTask = stream.ReadAsync(buffer, offset, count, readCts.Token);
            if (!readTask.IsCompleted) {
                var cancelled = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
                using (readCts.Token.Register(() => cancelled.TrySetResult(true))) {
                    if (await Task.WhenAny(readTask, cancelled.Task).ConfigureAwait(false) != readTask) {
                        try {
                            response.Dispose();
                        } catch {
                            // best effort: the read is abandoned either way
                        }
                        // the abandoned read fails (or completes) later; observe it so it is never an unobserved exception
                        _ = readTask.ContinueWith(t => _ = t.Exception, CancellationToken.None,
                            TaskContinuationOptions.OnlyOnFaulted | TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
                        readCts.Token.ThrowIfCancellationRequested();
                    }
                }
            }
            return await readTask.ConfigureAwait(false);
        }
    }
}
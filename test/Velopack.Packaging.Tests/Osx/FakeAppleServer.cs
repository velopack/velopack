#nullable enable
using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace Velopack.Packaging.Tests.Osx;

/// <summary>
/// Stands in for the notary API, for S3 and for the ticket service, on a local port. It checks what the real ones would check:
/// tokens, the signature of the upload, and the hash of what arrives.
/// </summary>
public sealed class FakeAppleServer : IDisposable
{
    public const string KeyId = "KEY1";
    public const string Issuer = "ISSUER";
    public const string SubmissionId = "3d8d1c5b-0000";
    public const string AccessKey = "AKID", SecretKey = "secret-key", SessionToken = "session/token+=";
    private const string Bucket = "notary-bucket", Object = "prod/AROA:3d8d1c5b file"; // colons as in Apple's names

    private readonly HttpListener _listener;
    private readonly ECDsa _key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
    private readonly ConcurrentQueue<Exception> _errors = new();
    private readonly CancellationTokenSource _stop = new();
    private JsonElement _submission;

    /// <summary>A client whose requests to any host end up here.</summary>
    public HttpClient Client { get; }

    /// <summary>What a poll answers, one after the other: a status, an HTTP error code, "hang" or "garbage". The last one repeats.</summary>
    public string[] Statuses { get; init; } = ["Accepted"];

    /// <summary>Tickets by the name of their record, after a number of lookups which do not find them.</summary>
    public Dictionary<string, byte[]> Tickets { get; } = [];

    /// <summary>The ticket for everything that is not in <see cref="Tickets"/>.</summary>
    public byte[]? OtherTicket { get; init; }

    /// <summary>The names of the records which were looked up.</summary>
    public ConcurrentQueue<string> LookedUp { get; } = [];

    public int LookupsBeforeTicket { get; init; }

    public bool HasIssuer { get; init; } = true;

    public HttpStatusCode SubmissionAnswer { get; init; } = HttpStatusCode.OK;

    public HttpStatusCode UploadAnswer { get; init; } = HttpStatusCode.OK;

    public HttpStatusCode LogAnswer { get; init; } = HttpStatusCode.OK;

    public HttpStatusCode LookupAnswer { get; init; } = HttpStatusCode.OK;

    public byte[]? Uploaded { get; private set; }

    public int Polls { get; private set; }

    public int Lookups { get; private set; }

    public FakeAppleServer()
    {
        for (var attempt = 0;; attempt++) {
            var url = $"http://127.0.0.1:{Random.Shared.Next(20000, 60000)}/";
            _listener = new HttpListener { Prefixes = { url } };
            try {
                _listener.Start();
                Client = new HttpClient(new Redirect(url)) { Timeout = Timeout.InfiniteTimeSpan };
                break;
            } catch (Exception ex) when (ex is HttpListenerException or SocketException && attempt < 50) { }
        }

        _ = Task.Run(AcceptAsync);
    }

    public string WriteKey(string directory)
    {
        var path = Path.Combine(directory, "AuthKey_KEY1.p8");
        File.WriteAllText(path, _key.ExportPkcs8PrivateKeyPem());
        return path;
    }

    /// <summary>Rethrows what was wrong with a request.</summary>
    public void AssertRequestsWereValid()
    {
        if (_errors.TryPeek(out var error)) throw new AggregateException(error);
    }

    public void Dispose()
    {
        _stop.Cancel();
        _listener.Close();
        Client.Dispose();
        _key.Dispose();
    }

    private async Task AcceptAsync()
    {
        while (true) {
            HttpListenerContext context;
            try {
                context = await _listener.GetContextAsync();
            } catch (Exception) {
                return; // disposed
            }

            _ = Task.Run(async () => {
                try {
                    var (status, body) = await AnswerAsync(context.Request);
                    context.Response.StatusCode = (int) status;
                    context.Response.Close(Encoding.UTF8.GetBytes(body), willBlock: true);
                } catch (Exception ex) {
                    if (!_stop.IsCancellationRequested) _errors.Enqueue(ex);
                    try { context.Response.Abort(); } catch { }
                }
            });
        }
    }

    private async Task<(HttpStatusCode Status, string Body)> AnswerAsync(HttpListenerRequest request)
    {
        var parts = request.RawUrl!.TrimStart('/').Split('/', 2);
        var (host, path) = (parts[0], "/" + parts[1]);
        switch (request.HttpMethod + " " + host + path) {
        case "POST appstoreconnect.apple.com/notary/v2/submissions":
            CheckToken(request);
            if (SubmissionAnswer != HttpStatusCode.OK) {
                return (SubmissionAnswer, """{"errors":[{"status":"403","title":"Forbidden","detail":"A required agreement is missing."}]}""");
            }

            _submission = await JsonSerializer.DeserializeAsync<JsonElement>(request.InputStream);
            return (HttpStatusCode.OK, JsonSerializer.Serialize(new {
                data = new {
                    id = SubmissionId,
                    attributes = new {
                        awsAccessKeyId = AccessKey, awsSecretAccessKey = SecretKey, awsSessionToken = SessionToken,
                        bucket = Bucket, @object = Object,
                    },
                },
            }));
        case var put when put.StartsWith($"PUT {Bucket}.s3.us-west-2.amazonaws.com/"):
            CheckS3Signature(request, host, path);
            if (UploadAnswer != HttpStatusCode.OK) {
                return (UploadAnswer, $"<Error><Code>X</Code><Message>S3 &amp; says no</Message><Token>{SessionToken}</Token></Error>");
            }

            var content = new MemoryStream();
            await request.InputStream.CopyToAsync(content);
            Uploaded = content.ToArray();
            Assert.Equal(request.Headers["Content-Length"], Uploaded.Length.ToString()); // S3 does not accept chunks
            Assert.Equal(_submission.GetProperty("sha256").GetString(), Convert.ToHexStringLower(SHA256.HashData(Uploaded)));
            return (HttpStatusCode.OK, "");
        case $"GET appstoreconnect.apple.com/notary/v2/submissions/{SubmissionId}":
            CheckToken(request);
            Assert.NotNull(Uploaded);
            var status = Statuses[Math.Min(Polls++, Statuses.Length - 1)];
            if (status == "hang") await Task.Delay(Timeout.Infinite, _stop.Token);
            if (status == "garbage") return (HttpStatusCode.OK, "<html>");
            if (Int32.TryParse(status, out var code)) return ((HttpStatusCode) code, "not now");
            return (HttpStatusCode.OK, JsonSerializer.Serialize(new { data = new { attributes = new { status } } }));
        case $"GET appstoreconnect.apple.com/notary/v2/submissions/{SubmissionId}/logs":
            CheckToken(request);
            return (HttpStatusCode.OK, """{"data":{"attributes":{"developerLogUrl":"https://logs.example.com/log?signature=a%2Fb"}}}""");
        case "GET logs.example.com/log?signature=a%2Fb":
            Assert.Null(request.Headers["Authorization"]);
            return (LogAnswer, """{"issues":[{"message":"The binary is not signed."}]}""");
        case "POST api.apple-cloudkit.com/database/1/com.apple.gk.ticket-delivery/production/public/records/lookup":
            var lookup = await JsonSerializer.DeserializeAsync<JsonElement>(request.InputStream);
            var recordName = Assert.Single(lookup.GetProperty("records").EnumerateArray()).GetProperty("recordName").GetString()!;
            if (LookupAnswer != HttpStatusCode.OK) return (LookupAnswer, """{"reason":"bad request"}""");
            LookedUp.Enqueue(recordName);
            var ticket = Tickets.GetValueOrDefault(recordName, OtherTicket!);
            object record = Lookups++ >= LookupsBeforeTicket && ticket != null
                ? new { recordName, fields = new { signedTicket = new { value = Convert.ToBase64String(ticket), type = "BYTES" } } }
                : new { recordName, reason = "Record not found", serverErrorCode = "NOT_FOUND" };
            return (HttpStatusCode.OK, JsonSerializer.Serialize(new { records = new[] { record } }));
        case var unexpected:
            throw new InvalidOperationException("Unexpected request: " + unexpected);
        }
    }

    private void CheckToken(HttpListenerRequest request)
    {
        var parts = request.Headers["Authorization"]!.Split(' ', '.');
        Assert.Equal("Bearer", parts[0]);
        JsonElement Decode(string part) => JsonSerializer.Deserialize<JsonElement>(System.Buffers.Text.Base64Url.DecodeFromChars(part));

        var header = Decode(parts[1]);
        Assert.Equal("ES256", header.GetProperty("alg").GetString());
        Assert.Equal(KeyId, header.GetProperty("kid").GetString());

        var claims = Decode(parts[2]);
        Assert.Equal("appstoreconnect-v1", claims.GetProperty("aud").GetString());
        Assert.Equal(HasIssuer, claims.TryGetProperty("iss", out var issuer));
        Assert.Equal(!HasIssuer, claims.TryGetProperty("sub", out var subject));
        Assert.Equal(HasIssuer ? Issuer : "user", (HasIssuer ? issuer : subject).GetString());
        Assert.InRange(claims.GetProperty("exp").GetInt64() - DateTimeOffset.UtcNow.ToUnixTimeSeconds(), 1, 20 * 60);

        var signature = System.Buffers.Text.Base64Url.DecodeFromChars(parts[3]);
        Assert.True(_key.VerifyData(Encoding.ASCII.GetBytes($"{parts[1]}.{parts[2]}"), signature, HashAlgorithmName.SHA256));
    }

    private static void CheckS3Signature(HttpListenerRequest request, string host, string path)
    {
        var fields = request.Headers["Authorization"]!.Split([' ', ','], StringSplitOptions.RemoveEmptyEntries);
        Assert.Equal("AWS4-HMAC-SHA256", fields[0]);
        var values = fields.Skip(1).Select(f => f.Split('=', 2)).ToDictionary(f => f[0], f => f[1]);
        var credential = values["Credential"].Split('/', 2);
        Assert.Equal(AccessKey, credential[0]);

        // S3 decodes the path and escapes it again, so the client has to escape as S3 does
        var key = Uri.UnescapeDataString(path);
        Assert.Equal("/" + Object, key);
        static bool IsKept(byte b) => (char) b is '/' or '-' or '_' or '.' or '~' || Char.IsAsciiLetterOrDigit((char) b);
        var canonicalPath = String.Concat(Encoding.UTF8.GetBytes(key).Select(b => IsKept(b) ? ((char) b).ToString() : $"%{b:X2}"));

        var names = values["SignedHeaders"].Split(';');
        Assert.Contains("host", names);
        var amazonHeaders = request.Headers.AllKeys.Select(n => n!.ToLowerInvariant()).Where(n => n.StartsWith("x-amz-"));
        Assert.All(amazonHeaders, n => Assert.Contains(n, names));
        var headers = String.Concat(names.Select(n => $"{n}:{(n == "host" ? host : request.Headers[n])}\n"));
        var canonical = $"PUT\n{canonicalPath}\n\n{headers}\n{values["SignedHeaders"]}\n{request.Headers["x-amz-content-sha256"]}";

        var time = request.Headers["x-amz-date"]!;
        var scope = credential[1].Split('/');
        Assert.Equal([time[..8], "us-west-2", "s3", "aws4_request"], scope);
        byte[] Hmac(byte[] k, string text) => HMACSHA256.HashData(k, Encoding.UTF8.GetBytes(text));
        var signingKey = Hmac(Hmac(Hmac(Hmac(Encoding.UTF8.GetBytes("AWS4" + SecretKey), scope[0]), scope[1]), scope[2]), scope[3]);
        var hash = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(canonical)));
        var expected = Convert.ToHexStringLower(Hmac(signingKey, $"AWS4-HMAC-SHA256\n{time}\n{credential[1]}\n{hash}"));
        Assert.Equal(expected, values["Signature"]);
    }

    /// <summary>Sends https://host/path to the server as /host/path.</summary>
    private sealed class Redirect(string serverUrl) : DelegatingHandler(new SocketsHttpHandler { UseProxy = false })
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            var url = request.RequestUri!;
            Assert.Equal("https", url.Scheme);
            request.RequestUri = new Uri(serverUrl + url.Host + url.PathAndQuery);
            return base.SendAsync(request, cancellationToken);
        }
    }
}

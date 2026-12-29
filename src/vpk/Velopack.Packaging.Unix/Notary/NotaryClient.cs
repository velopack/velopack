#nullable enable
using System.Buffers.Text;
using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Notary;

/// <summary>An App Store Connect API key.</summary>
/// <param name="KeyFile">The AuthKey_XXXX.p8 file.</param>
/// <param name="KeyId">The id of the key.</param>
/// <param name="IssuerId">The issuer of a team key. Null for an individual key.</param>
public sealed record NotaryKey(string KeyFile, string KeyId, string? IssuerId);

/// <summary>
/// xcrun notarytool submit --wait, over the REST API which Apple documents for hosts without Xcode:
/// https://developer.apple.com/documentation/notaryapi
/// </summary>
public sealed class NotaryClient(HttpClient http, NotaryKey key, ILogger log)
{
    private const string SubmissionsUrl = "https://appstoreconnect.apple.com/notary/v2/submissions";
    private const string BucketRegion = "us-west-2";
    private const long MaxUploadSize = 5L * 1024 * 1024 * 1024; // of a single PUT to S3

    public TimeSpan PollInterval { get; init; } = TimeSpan.FromSeconds(15);

    /// <summary>How long to wait for Apple's verdict. It usually takes minutes, but can take hours.</summary>
    public TimeSpan Timeout { get; init; } = TimeSpan.FromHours(4);

    /// <summary>The limit of a single request other than the upload.</summary>
    public TimeSpan RequestTimeout { get; init; } = AppleHttp.DefaultTimeout;

    /// <summary>Uploads a .zip or .pkg and waits. Throws a <see cref="UserInfoException"/> with Apple's log unless it is accepted.</summary>
    public async Task NotarizeAsync(string filePath, CancellationToken cancellationToken = default)
    {
        if (new FileInfo(filePath).Length > MaxUploadSize) {
            throw new UserInfoException($"'{filePath}' is larger than 5 GB and cannot be uploaded for notarization.");
        }

        using var privateKey = LoadPrivateKey();
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        deadline.CancelAfter(Timeout);
        string? id = null;
        try {
            var submission = await CreateSubmissionAsync(filePath, privateKey, deadline.Token).ConfigureAwait(false);
            id = Required(submission, "data", "id");
            log.Info($"Uploading '{Path.GetFileName(filePath)}' to Apple. The submission ID is {id}");
            await UploadAsync(filePath, submission, deadline.Token).ConfigureAwait(false);
            await WaitForVerdictAsync(id, privateKey, deadline.Token).ConfigureAwait(false);
        } catch (HttpRequestException ex) {
            throw new UserInfoException($"Notarization{Describe(id)} failed. {ex.Message}", ex);
        } catch (OperationCanceledException ex) when (!cancellationToken.IsCancellationRequested) {
            throw new UserInfoException($"Notarization{Describe(id)} has not finished after {Timeout}.", ex);
        }

        log.Info("Notarization completed successfully");
    }

    private static string Describe(string? submissionId) => submissionId == null ? "" : $" (submission {submissionId})";

    private async Task<JsonElement> CreateSubmissionAsync(string filePath, ECDsa privateKey, CancellationToken cancellationToken)
    {
        string hash;
        await using (var file = File.OpenRead(filePath)) {
            hash = Convert.ToHexStringLower(await SHA256.HashDataAsync(file, cancellationToken).ConfigureAwait(false));
        }

        var body = JsonSerializer.Serialize(new { sha256 = hash, submissionName = Path.GetFileName(filePath) });
        using var request = new HttpRequestMessage(HttpMethod.Post, SubmissionsUrl);
        request.Content = new StringContent(body, Encoding.UTF8, "application/json");
        return await SendAsync(request, privateKey, cancellationToken).ConfigureAwait(false);
    }

    private async Task UploadAsync(string filePath, JsonElement submission, CancellationToken cancellationToken)
    {
        string Attribute(string name) => Required(submission, "data", "attributes", name);

        // S3 signs the path with everything escaped but the slashes, and the names which Apple chooses contain colons.
        var host = $"{Attribute("bucket")}.s3.{BucketRegion}.amazonaws.com";
        var path = "/" + String.Join('/', Attribute("object").Split('/').Select(Uri.EscapeDataString));
        await using var file = File.OpenRead(filePath);
        using var request = new HttpRequestMessage(HttpMethod.Put, $"https://{host}{path}");
        request.Content = new StreamContent(file);
        SignS3Request(request, host, path, Attribute("awsAccessKeyId"), Attribute("awsSecretAccessKey"), Attribute("awsSessionToken"));
        await AppleHttp.SendAsync(http, request, System.Threading.Timeout.InfiniteTimeSpan, cancellationToken).ConfigureAwait(false);
    }

    /// <summary>
    /// AWS signature version 4: https://docs.aws.amazon.com/AmazonS3/latest/API/sig-v4-header-based-auth.html. The content is not
    /// part of it, so that the file is only read once more: TLS protects it, and Apple compares it with the hash in the submission.
    /// </summary>
    private static void SignS3Request(HttpRequestMessage request, string host, string path, string accessKey, string secretKey, string token)
    {
        const string payload = "UNSIGNED-PAYLOAD";
        const string signedHeaders = "host;x-amz-content-sha256;x-amz-date;x-amz-security-token";
        var time = DateTime.UtcNow.ToString("yyyyMMdd'T'HHmmss'Z'", CultureInfo.InvariantCulture);
        var date = time[..8];
        var scope = $"{date}/{BucketRegion}/s3/aws4_request";
        var canonicalRequest = $"PUT\n{path}\n\nhost:{host}\nx-amz-content-sha256:{payload}\nx-amz-date:{time}\n" +
                               $"x-amz-security-token:{token}\n\n{signedHeaders}\n{payload}";
        var requestHash = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(canonicalRequest)));

        var signature = Encoding.UTF8.GetBytes("AWS4" + secretKey);
        foreach (var part in new[] { date, BucketRegion, "s3", "aws4_request", $"AWS4-HMAC-SHA256\n{time}\n{scope}\n{requestHash}" }) {
            signature = HMACSHA256.HashData(signature, Encoding.UTF8.GetBytes(part));
        }

        request.Headers.Add("x-amz-content-sha256", payload);
        request.Headers.Add("x-amz-date", time);
        request.Headers.Add("x-amz-security-token", token);
        request.Headers.TryAddWithoutValidation(
            "Authorization",
            $"AWS4-HMAC-SHA256 Credential={accessKey}/{scope}, SignedHeaders={signedHeaders}, Signature={Convert.ToHexStringLower(signature)}");
    }

    private async Task WaitForVerdictAsync(string id, ECDsa privateKey, CancellationToken cancellationToken)
    {
        log.Info("Upload finished, waiting for Apple's verdict...");
        var url = $"{SubmissionsUrl}/{Uri.EscapeDataString(id)}";
        while (true) {
            await Task.Delay(PollInterval, cancellationToken).ConfigureAwait(false);
            string? status;
            try {
                status = (await GetAsync(url, privateKey, cancellationToken).ConfigureAwait(false)).GetString("data", "attributes", "status");
            } catch (HttpRequestException ex) when (AppleHttp.IsTransient(ex)) {
                log.Warn($"Could not get the status of the notarization, will try again. {ex.Message}");
                continue;
            }

            log.Debug($"Notarization status: {status}");
            if (status == "Accepted") return;
            if (status != "In Progress") {
                var appleLog = await GetAppleLogAsync(url, privateKey, cancellationToken).ConfigureAwait(false);
                throw new UserInfoException($"Notarization{Describe(id)} failed with the status '{status}'.{Environment.NewLine}{appleLog}");
            }
        }
    }

    private async Task<string> GetAppleLogAsync(string submissionUrl, ECDsa privateKey, CancellationToken cancellationToken)
    {
        try {
            var answer = await GetAsync(submissionUrl + "/logs", privateKey, cancellationToken).ConfigureAwait(false);
            // the link has its own authorization, so the token is not sent along
            using var request = new HttpRequestMessage(HttpMethod.Get, Required(answer, "data", "attributes", "developerLogUrl"));
            return await AppleHttp.SendAsync(http, request, RequestTimeout, cancellationToken).ConfigureAwait(false);
        } catch (HttpRequestException ex) {
            return $"Apple's log is not available. {ex.Message}"; // the verdict matters more
        }
    }

    private async Task<JsonElement> GetAsync(string url, ECDsa privateKey, CancellationToken cancellationToken)
    {
        using var request = new HttpRequestMessage(HttpMethod.Get, url);
        return await SendAsync(request, privateKey, cancellationToken).ConfigureAwait(false);
    }

    private Task<JsonElement> SendAsync(HttpRequestMessage request, ECDsa privateKey, CancellationToken cancellationToken)
    {
        request.Headers.Authorization = new("Bearer", CreateToken(privateKey));
        return AppleHttp.SendForJsonAsync(http, request, RequestTimeout, cancellationToken);
    }

    /// <summary>
    /// A new token for every request, as Apple only accepts tokens which are valid for up to 20 minutes:
    /// https://developer.apple.com/documentation/appstoreconnectapi/generating-tokens-for-api-requests
    /// </summary>
    private string CreateToken(ECDsa privateKey)
    {
        static string Encode(object part) => Base64Url.EncodeToString(JsonSerializer.SerializeToUtf8Bytes(part));

        var iat = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        var exp = iat + 15 * 60;
        const string aud = "appstoreconnect-v1";
        var claims = key.IssuerId == null
            ? Encode(new { sub = "user", iat, exp, aud }) // an individual key belongs to a user instead of an issuer
            : Encode(new { iss = key.IssuerId, iat, exp, aud });
        var content = Encode(new { alg = "ES256", kid = key.KeyId, typ = "JWT" }) + "." + claims;
        return content + "." + Base64Url.EncodeToString(privateKey.SignData(Encoding.ASCII.GetBytes(content), HashAlgorithmName.SHA256));
    }

    private ECDsa LoadPrivateKey()
    {
        var privateKey = ECDsa.Create();
        try {
            privateKey.ImportFromPem(File.ReadAllText(key.KeyFile));
            if (privateKey.KeySize == 256) return privateKey;
        } catch (Exception ex) when (ex is ArgumentException or CryptographicException) {
            privateKey.Dispose();
            throw new UserInfoException($"'{key.KeyFile}' is not an App Store Connect API key (.p8). {ex.Message}", ex);
        }

        privateKey.Dispose();
        throw new UserInfoException($"'{key.KeyFile}' is not an App Store Connect API key (.p8), which has 256 bits.");
    }

    private static string Required(JsonElement answer, params ReadOnlySpan<string> path)
    {
        return answer.GetString(path) ?? throw new HttpRequestException($"Apple's answer has no '{path[^1]}'.");
    }
}

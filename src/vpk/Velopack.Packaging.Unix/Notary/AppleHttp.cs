#nullable enable
using System.Net;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace Velopack.Packaging.Unix.Notary;

/// <summary>Requests to Apple's services. Every failure is an <see cref="HttpRequestException"/> with a message for the user.</summary>
internal static class AppleHttp
{
    /// <summary>For everything but uploads, as one connection which hangs would otherwise outlive every other limit.</summary>
    public static readonly TimeSpan DefaultTimeout = TimeSpan.FromSeconds(60);

    public static async Task<string> SendAsync(HttpClient http, HttpRequestMessage request, TimeSpan timeout, CancellationToken cancellationToken)
    {
        var host = request.RequestUri!.Host;
        request.Headers.UserAgent.ParseAdd("vpk");
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        limit.CancelAfter(timeout);
        try {
            using var response = await http.SendAsync(request, limit.Token).ConfigureAwait(false);
            var body = await response.Content.ReadAsStringAsync(limit.Token).ConfigureAwait(false);
            if (response.IsSuccessStatusCode) return body;
            var message = $"{host} answered {(int) response.StatusCode} {response.ReasonPhrase}. {GetErrorDetail(body)}".TrimEnd();
            throw new HttpRequestException(message, null, response.StatusCode);
        } catch (OperationCanceledException ex) when (!cancellationToken.IsCancellationRequested) {
            throw new HttpRequestException($"{host} did not answer within {timeout.TotalSeconds:0.#} seconds.", ex);
        }
    }

    public static async Task<JsonElement> SendForJsonAsync(HttpClient http, HttpRequestMessage request, TimeSpan timeout,
        CancellationToken cancellationToken)
    {
        var body = await SendAsync(http, request, timeout, cancellationToken).ConfigureAwait(false);
        return TryParse(body) ?? throw new HttpRequestException($"{request.RequestUri!.Host} did not answer with JSON.");
    }

    /// <summary>Whether the same request may succeed later: no answer, a broken one, too many requests, or a fault of the server.</summary>
    public static bool IsTransient(HttpRequestException ex)
    {
        return ex.StatusCode is null or HttpStatusCode.RequestTimeout or HttpStatusCode.TooManyRequests or >= HttpStatusCode.InternalServerError;
    }

    /// <summary>The string at a path of property names, or null if there is none.</summary>
    public static string? GetString(this JsonElement element, params ReadOnlySpan<string> path)
    {
        foreach (var name in path) {
            if (element.ValueKind != JsonValueKind.Object || !element.TryGetProperty(name, out element)) return null;
        }

        return element.ValueKind == JsonValueKind.String ? element.GetString() : null;
    }

    private static string? GetErrorDetail(string body)
    {
        if (TryParse(body) is { } json) {
            if (json.ValueKind != JsonValueKind.Object || !json.TryGetProperty("errors", out var errors) || errors.ValueKind != JsonValueKind.Array) {
                return json.GetString("reason");
            }

            return String.Join(" ", errors.EnumerateArray().Select(e => e.GetString("detail") ?? e.GetString("title")));
        }

        // Only the message of an S3 error: other elements repeat the credentials of the upload.
        if (body.TrimStart().StartsWith('<')) {
            return WebUtility.HtmlDecode(Regex.Match(body, "<Message>(.*?)</Message>", RegexOptions.Singleline).Groups[1].Value);
        }

        return body.Length > 300 ? body[..300] : body;
    }

    private static JsonElement? TryParse(string body)
    {
        try {
            using var document = JsonDocument.Parse(body);
            return document.RootElement.Clone();
        } catch (JsonException) {
            return null;
        }
    }
}

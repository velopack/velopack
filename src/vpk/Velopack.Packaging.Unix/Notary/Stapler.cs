#nullable enable
using System.Text;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Velopack.Core;
using Velopack.Packaging.Unix.Pkg;
using Velopack.Packaging.Unix.Signing;

namespace Velopack.Packaging.Unix.Notary;

/// <summary>xcrun stapler: attaches the ticket of a notarized .app or .pkg, so that Gatekeeper accepts it without a network.</summary>
public sealed class Stapler(HttpClient http, ILogger log)
{
    private const string LookupUrl =
        "https://api.apple-cloudkit.com/database/1/com.apple.gk.ticket-delivery/production/public/records/lookup";

    private const int MaxAttempts = 10;

    // How Apple names the algorithm of a hash in the name of a ticket. Hashes are cut to 20 bytes.
    private const int Sha1 = 1;
    private const int Sha256 = 2;

    /// <summary>The pause before a ticket which is not published yet is looked up again.</summary>
    public TimeSpan RetryDelay { get; init; } = TimeSpan.FromSeconds(10);

    public async Task StapleAppAsync(string appPath, CancellationToken cancellationToken = default)
    {
        var layout = BundleLayout.Find(appPath) ?? throw new UserInfoException($"'{appPath}' is not an application bundle.");
        // Apple's ticket covers every architecture and can be found by the hash of any of them
        var cdHash = MachOFile.ReadCdHashes(layout.MainExecutablePath)[0];
        var ticket = await FetchTicketAsync(Sha256, cdHash, cancellationToken).ConfigureAwait(false);
        await File.WriteAllBytesAsync(Path.Combine(layout.Root, "CodeResources"), ticket, cancellationToken).ConfigureAwait(false);
        log.Info($"Stapled the notarization ticket to '{Path.GetFileName(appPath)}'");
    }

    public async Task StaplePackageAsync(string packagePath, CancellationToken cancellationToken = default)
    {
        int algorithm;
        byte[] checksum;
        using (var xar = new XarReader(packagePath)) {
            checksum = xar.Checksum;
            algorithm = xar.ChecksumStyle switch {
                "sha1" => Sha1,
                "sha256" => Sha256,
                var style => throw new UserInfoException($"'{packagePath}' has a checksum of the unsupported type '{style}'."),
            };
        }

        var ticket = await FetchTicketAsync(algorithm, checksum, cancellationToken).ConfigureAwait(false);

        // The ticket follows the archive, between two trailers: the system finds it by the last 16 bytes of the file.
        await using var file = new FileStream(packagePath, FileMode.Append);
        await using var writer = new BinaryWriter(file);
        WriteTrailer(writer, type: 1, length: 0);
        writer.Write(ticket);
        WriteTrailer(writer, type: 2, ticket.Length);
        log.Info($"Stapled the notarization ticket to '{Path.GetFileName(packagePath)}'");
    }

    private static void WriteTrailer(BinaryWriter writer, ushort type, int length)
    {
        writer.Write("t8lr"u8);
        writer.Write((ushort) 1); // version
        writer.Write(type);
        writer.Write(length);
        writer.Write(0); // unused
    }

    private async Task<byte[]> FetchTicketAsync(int algorithm, byte[] hash, CancellationToken cancellationToken)
    {
        var name = $"2/{algorithm}/{Convert.ToHexStringLower(hash.AsSpan(0, 20))}";
        for (var attempt = 1;; attempt++) {
            string problem;
            try {
                var (ticket, reason) = await LookUpAsync(name, cancellationToken).ConfigureAwait(false);
                if (ticket != null) return ticket;
                problem = reason;
            } catch (HttpRequestException ex) when (AppleHttp.IsTransient(ex)) {
                problem = ex.Message;
            } catch (HttpRequestException ex) {
                throw new UserInfoException($"Could not get the notarization ticket {name}. {ex.Message}", ex);
            }

            // it can take a moment after the verdict until the ticket is published
            if (attempt == MaxAttempts) throw new UserInfoException($"Could not get the notarization ticket {name}. {problem}");
            log.Info($"The notarization ticket is not available yet, will try again. {problem}");
            await Task.Delay(RetryDelay, cancellationToken).ConfigureAwait(false);
        }
    }

    private async Task<(byte[]? Ticket, string Problem)> LookUpAsync(string recordName, CancellationToken cancellationToken)
    {
        using var request = new HttpRequestMessage(HttpMethod.Post, LookupUrl);
        var body = JsonSerializer.Serialize(new { records = new[] { new { recordName } } });
        request.Content = new StringContent(body, Encoding.UTF8, "application/json");
        var answer = await AppleHttp.SendForJsonAsync(http, request, AppleHttp.DefaultTimeout, cancellationToken).ConfigureAwait(false);

        if (answer.ValueKind != JsonValueKind.Object || !answer.TryGetProperty("records", out var records)
            || records.ValueKind != JsonValueKind.Array) {
            return (null, "Apple's answer has no records.");
        }

        var record = records.EnumerateArray().FirstOrDefault(r => r.GetString("recordName") == recordName);
        var base64 = record.GetString("fields", "signedTicket", "value") ?? "";
        var ticket = new byte[base64.Length];
        return Convert.TryFromBase64String(base64, ticket, out var length) && length > 0
            ? (ticket[..length], "")
            : (null, record.GetString("reason") ?? "Apple's answer has no ticket.");
    }
}

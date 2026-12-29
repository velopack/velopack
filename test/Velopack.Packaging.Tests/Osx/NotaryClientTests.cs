#nullable enable
using System.Net;
using Neovolve.Logging.Xunit;
using Velopack.Core;
using Velopack.Packaging.Unix.Notary;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class NotaryClientTests(ITestOutputHelper output)
{
    private static readonly byte[] Content = Enumerable.Range(0, 300_000).Select(i => (byte) (i * 31)).ToArray();

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task UploadsAndWaitsUntilAccepted(bool teamKey)
    {
        using var server = new FakeAppleServer { HasIssuer = teamKey, Statuses = ["In Progress", "In Progress", "Accepted"] };
        await Notarize(server);
        Assert.Equal(Content, server.Uploaded);
        Assert.Equal(3, server.Polls);
    }

    [Fact]
    public async Task KeepsPollingAfterTransientErrors()
    {
        using var server = new FakeAppleServer { Statuses = ["503", "429", "garbage", "hang", "Accepted"] };
        await Notarize(server, requestTimeout: TimeSpan.FromSeconds(3));
        Assert.Equal(5, server.Polls);
    }

    [Fact]
    public async Task RejectionHasApplesLog()
    {
        using var server = new FakeAppleServer { Statuses = ["In Progress", "Invalid"] };
        var error = await Fails(server);
        Assert.Contains("'Invalid'", error);
        Assert.Contains("The binary is not signed.", error);
        Assert.Contains(FakeAppleServer.SubmissionId, error);
    }

    [Fact]
    public async Task RejectionIsReportedWithoutALog()
    {
        using var server = new FakeAppleServer { Statuses = ["Rejected"], LogAnswer = HttpStatusCode.NotFound };
        Assert.Contains("'Rejected'", await Fails(server));
    }

    [Fact]
    public async Task RefusedSubmissionHasApplesMessage()
    {
        using var server = new FakeAppleServer { SubmissionAnswer = HttpStatusCode.Forbidden };
        Assert.Contains("A required agreement is missing.", await Fails(server));
        Assert.Null(server.Uploaded);
    }

    [Fact]
    public async Task RefusedPollEndsTheWait()
    {
        using var server = new FakeAppleServer { Statuses = ["401", "Accepted"] };
        Assert.Contains("401", await Fails(server));
        Assert.Equal(1, server.Polls);
    }

    [Fact]
    public async Task RefusedUploadDoesNotShowCredentials()
    {
        using var server = new FakeAppleServer { UploadAnswer = HttpStatusCode.Forbidden };
        Assert.Contains("S3 & says no", await Fails(server));
        Assert.Equal(0, server.Polls);
    }

    [Theory]
    [InlineData("In Progress")]
    [InlineData("hang")]
    public async Task GivesUpAfterTheTimeout(string status)
    {
        using var server = new FakeAppleServer { Statuses = [status] };
        var error = await Fails(server, timeout: TimeSpan.FromSeconds(3));
        Assert.Contains("has not finished", error);
        Assert.Contains(FakeAppleServer.SubmissionId, error);
    }

    [Fact]
    public async Task CanBeCancelled()
    {
        using var server = new FakeAppleServer { Statuses = ["In Progress"] };
        using var cancel = new CancellationTokenSource(TimeSpan.FromSeconds(2));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => Notarize(server, cancellationToken: cancel.Token));
    }

    [Theory]
    [InlineData("not a key")]
    [InlineData("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----")]
    public async Task InvalidKeyFileIsAReadableError(string content)
    {
        using var server = new FakeAppleServer();
        using var logger = output.BuildLoggerFor<NotaryClientTests>();
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var file = Path.Combine(dir, "key.p8");
        File.WriteAllText(file, content);
        var client = new NotaryClient(server.Client, new NotaryKey(file, FakeAppleServer.KeyId, null), logger);
        var error = await Assert.ThrowsAsync<UserInfoException>(() => client.NotarizeAsync(file));
        Assert.Contains("key.p8", error.Message);
    }

    private async Task<string> Fails(FakeAppleServer server, TimeSpan? timeout = null)
    {
        var error = await Assert.ThrowsAsync<UserInfoException>(() => Notarize(server, timeout));
        AssertNoSecrets(error.ToString());
        return error.Message;
    }

    private async Task Notarize(FakeAppleServer server, TimeSpan? timeout = null, TimeSpan? requestTimeout = null,
        CancellationToken cancellationToken = default)
    {
        using var logger = output.BuildLoggerFor<NotaryClientTests>();
        using var _ = TempUtil.GetTempDirectory(out var dir);
        var file = Path.Combine(dir, "My App.zip");
        File.WriteAllBytes(file, Content);
        var key = new NotaryKey(server.WriteKey(dir), FakeAppleServer.KeyId, server.HasIssuer ? FakeAppleServer.Issuer : null);
        var client = new NotaryClient(server.Client, key, logger) {
            PollInterval = TimeSpan.FromMilliseconds(20),
            Timeout = timeout ?? TimeSpan.FromMinutes(2),
            RequestTimeout = requestTimeout ?? TimeSpan.FromMinutes(1),
        };

        try {
            await client.NotarizeAsync(file, cancellationToken);
        } finally {
            server.AssertRequestsWereValid();
            Assert.All(logger.Entries, e => AssertNoSecrets(e.Message));
        }
    }

    private static void AssertNoSecrets(string text)
    {
        Assert.DoesNotContain(FakeAppleServer.SecretKey, text);
        Assert.DoesNotContain(FakeAppleServer.SessionToken, text);
        Assert.DoesNotContain("Bearer", text);
    }
}

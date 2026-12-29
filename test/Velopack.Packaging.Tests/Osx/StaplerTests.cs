#nullable enable
using System.Buffers.Binary;
using System.IO.Compression;
using System.Net;
using System.Security.Cryptography;
using System.Text;
using Neovolve.Logging.Xunit;
using Velopack.Core;
using Velopack.Packaging.Unix.Notary;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class StaplerTests(ITestOutputHelper output)
{
    private static readonly byte[] Ticket = "s8ch and the rest of a ticket"u8.ToArray();

    [Fact]
    public async Task WritesTheTicketIntoAnApp()
    {
        using var logger = output.BuildLoggerFor<StaplerTests>();
        using var server = new FakeAppleServer();
        using var _ = TempUtil.GetTempDirectory(out var app);
        var contents = Path.Combine(app, "Contents");
        var program = Path.Combine(contents, "MacOS", "MyApp");
        Directory.CreateDirectory(Path.GetDirectoryName(program)!);
        File.WriteAllText(
            Path.Combine(contents, "Info.plist"),
            """
            <plist version="1.0"><dict><key>CFBundleExecutable</key><string>MyApp</string>
            <key>CFBundleIdentifier</key><string>com.velopack.myapp</string></dict></plist>
            """);
        var universal = MachOBuilder.BuildUniversal(
            new MachOBuilder { FileType = MachOBuilder.Executable, CpuType = MachOBuilder.Intel, LinkeditSize = 6001 },
            new MachOBuilder { FileType = MachOBuilder.Executable });
        File.WriteAllBytes(program, universal);
        const string entitlements = "<plist version=\"1.0\"><dict/></plist>";
        new BundleSigner(SigningIdentity.AdHoc, entitlements, entitlements, logger).Sign(app, _ => { });

        // the hash of the first code directory in the file, as Apple identifies code
        var signed = File.ReadAllBytes(program);
        var start = signed.AsSpan().IndexOf(new byte[] { 0xfa, 0xde, 0x0c, 0x02 });
        var length = (int) BinaryPrimitives.ReadUInt32BigEndian(signed.AsSpan(start + 4));
        server.Tickets.Add("2/2/" + Convert.ToHexStringLower(SHA256.HashData(signed.AsSpan(start, length))[..20]), Ticket);

        await new Stapler(server.Client, logger).StapleAppAsync(app);

        server.AssertRequestsWereValid();
        Assert.Equal(1, server.Lookups);
        Assert.Equal(Ticket, File.ReadAllBytes(Path.Combine(contents, "CodeResources")));
    }

    [Theory]
    [InlineData("sha1", "2/1/")]
    [InlineData("sha256", "2/2/")]
    public async Task AppendsTheTicketToAPackage(string checksumStyle, string recordPrefix)
    {
        using var server = new FakeAppleServer { LookupsBeforeTicket = 2 };
        using var _ = TempUtil.GetTempFileName(out var path);
        var checksum = WriteXar(path, checksumStyle);
        var original = File.ReadAllBytes(path);
        server.Tickets.Add(recordPrefix + Convert.ToHexStringLower(checksum[..20]), Ticket);

        await StaplePackage(server, path);

        Assert.Equal(3, server.Lookups);
        var expected = new List<byte>(original);
        expected.AddRange(Convert.FromHexString("74386C7201000100" + "0000000000000000"));
        expected.AddRange(Ticket);
        expected.AddRange(Convert.FromHexString("74386C7201000200" + $"{Ticket.Length:X2}00000000000000"));
        Assert.Equal(expected, File.ReadAllBytes(path));
    }

    [Theory]
    [InlineData(HttpStatusCode.OK, "Record not found")]
    [InlineData(HttpStatusCode.ServiceUnavailable, "503")]
    [InlineData(HttpStatusCode.BadRequest, "bad request")]
    public async Task MissingTicketLeavesThePackageAsItWas(HttpStatusCode answer, string expectedError)
    {
        using var server = new FakeAppleServer { LookupAnswer = answer };
        using var _ = TempUtil.GetTempFileName(out var path);
        WriteXar(path, "sha1");
        var original = File.ReadAllBytes(path);

        var error = await Assert.ThrowsAsync<UserInfoException>(() => StaplePackage(server, path));

        Assert.Contains(expectedError, error.Message);
        Assert.Equal(original, File.ReadAllBytes(path));
    }

    private async Task StaplePackage(FakeAppleServer server, string path)
    {
        using var logger = output.BuildLoggerFor<StaplerTests>();
        await new Stapler(server.Client, logger) { RetryDelay = TimeSpan.Zero }.StaplePackageAsync(path);
        server.AssertRequestsWereValid();
    }

    /// <summary>A xar without files. Returns the checksum of its table of contents.</summary>
    private static byte[] WriteXar(string path, string checksumStyle)
    {
        var size = checksumStyle == "sha1" ? 20 : 32;
        var toc = Encoding.UTF8.GetBytes(
            $"<?xml version=\"1.0\" encoding=\"UTF-8\"?><xar><toc><checksum style=\"{checksumStyle}\"><offset>0</offset><size>{size}</size>" +
            "</checksum></toc></xar>");
        var compressed = new MemoryStream();
        using (var zlib = new ZLibStream(compressed, CompressionLevel.Optimal, leaveOpen: true)) {
            zlib.Write(toc);
        }

        var header = new byte[28];
        "xar!"u8.CopyTo(header);
        BinaryPrimitives.WriteUInt16BigEndian(header.AsSpan(4), 28);
        BinaryPrimitives.WriteUInt16BigEndian(header.AsSpan(6), 1);
        BinaryPrimitives.WriteUInt64BigEndian(header.AsSpan(8), (ulong) compressed.Length);
        BinaryPrimitives.WriteUInt64BigEndian(header.AsSpan(16), (ulong) toc.Length);
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(24), checksumStyle == "sha1" ? 1u : 2u);
        var checksum = checksumStyle == "sha1" ? SHA1.HashData(compressed.ToArray()) : SHA256.HashData(compressed.ToArray());
        File.WriteAllBytes(path, [.. header, .. compressed.ToArray(), .. checksum]);
        return checksum;
    }
}

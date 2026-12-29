#nullable enable
using Velopack.Core;
using Velopack.Logging;
using Velopack.Staging;
using Velopack.Util;

namespace Velopack.Tests.Staging;

public class RangeFetcherTests
{
    private readonly ITestOutputHelper _output;

    public RangeFetcherTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private sealed class Env : IDisposable
    {
        private readonly IDisposable _tempDir;

        public Env(ITestOutputHelper output, int ranges = 12)
        {
            _tempDir = TempUtil.GetTempDirectory(out var dir);
            File = Path.Combine(dir, "ranges.bin");
            Package = new byte[ranges * 100];
            new Random(5).NextBytes(Package);
            Ranges = Enumerable.Range(0, ranges).Select(i => new NeededRange(i * 100, 100)).ToList();
            Source = new ScriptedSource(new VelopackAsset(), Package);
            Fetcher = new RangeFetcher(output.BuildLoggerFor<RangeFetcherTests>().ToVelopackLogger(), Source, new VelopackAsset(), (wait, _) => {
                lock (Waits) Waits.Add(wait.TotalSeconds);
                return Task.CompletedTask;
            });
        }

        public string File { get; }
        public byte[] Package { get; }
        public List<NeededRange> Ranges { get; }
        public ScriptedSource Source { get; }
        public RangeFetcher Fetcher { get; }
        public List<double> Waits { get; } = new();

        public Task<bool> FetchAsync(Action<long>? progress = null, CancellationToken cancelToken = default)
        {
            return Fetcher.FetchAsync(Ranges, File, progress ?? (_ => { }), cancelToken);
        }

        /// <summary> The offsets of the records in the file. Every record must hold the bytes of the package. </summary>
        public List<long> ReadOffsets()
        {
            var offsets = new List<long>();
            using var reader = new BinaryReader(System.IO.File.OpenRead(File));
            while (reader.BaseStream.Position < reader.BaseStream.Length) {
                Assert.Equal("VRNG"u8.ToArray(), reader.ReadBytes(4));
                long offset = (long) reader.ReadUInt64();
                int length = (int) reader.ReadUInt32();
                Assert.Equal(Package.AsSpan((int) offset, length).ToArray(), reader.ReadBytes(length));
                offsets.Add(offset);
            }

            return offsets;
        }

        public void Dispose() => _tempDir.Dispose();
    }

    [Fact]
    public async Task EveryRangeBecomesOneRecord()
    {
        using var env = new Env(_output);
        // a range of any size is one record
        env.Ranges[0] = new NeededRange(0, 1000);
        var progress = new List<long>();

        Assert.True(await env.FetchAsync(progress.Add));
        Assert.Equal(env.Ranges.Select(range => range.Offset), env.ReadOffsets().Order());
        Assert.Equal(progress.Order(), progress);
        Assert.Equal(1000 + 1100, progress.Last());

        // a later call appends
        Assert.True(await env.FetchAsync());
        Assert.Equal(24, env.ReadOffsets().Count);
    }

    [Fact]
    public async Task FormatIsThatOfTheUpdater()
    {
        using var env = new Env(_output);
        var bytes = new Dictionary<long, byte[]> { [1000] = "hello"u8.ToArray(), [4294967296] = "big offset"u8.ToArray() };
        var fetcher = new RangeFetcher(NullVelopackLogger.Instance, new OffsetSource(bytes), new VelopackAsset(), Task.Delay);
        foreach (var (offset, content) in bytes) {
            Assert.True(await fetcher.FetchAsync([new NeededRange(offset, content.Length)], env.File, _ => { }, CancellationToken.None));
        }

        Assert.Equal(File.ReadAllBytes(PathHelper.GetFixture("store-v1", "ranges.bin")), File.ReadAllBytes(env.File));
    }

    private sealed class OffsetSource(Dictionary<long, byte[]> bytes) : ScriptedSource(new VelopackAsset(), [])
    {
        public override Task<byte[]> DownloadReleaseEntryRange(IVelopackLogger logger, VelopackAsset releaseEntry, long offset, int length,
            CancellationToken cancelToken = default) => Task.FromResult(bytes[offset]);
    }

    [Fact]
    public async Task FourRequestsRunAtOnce()
    {
        using var env = new Env(_output);
        using var four = new Barrier(4);
        int running = 0;
        env.Source.OnRange = (_, _, bytes) => {
            Assert.InRange(Interlocked.Increment(ref running), 1, 4);
            Assert.True(four.SignalAndWait(TimeSpan.FromSeconds(30)));
            Interlocked.Decrement(ref running);
            return bytes;
        };

        Assert.True(await env.FetchAsync());
        Assert.Equal(12, env.ReadOffsets().Count);
    }

    [Fact]
    public async Task ARangeThatArrivesIsANewBeginningForAll()
    {
        using var env = new Env(_output, ranges: 2);
        using var firstFailedEightTimes = new ManualResetEventSlim();
        using var secondArrived = new ManualResetEventSlim();
        int calls = 0;
        env.Source.OnRange = (offset, _, bytes) => {
            if (offset == 100) {
                firstFailedEightTimes.Wait(TimeSpan.FromSeconds(30));
                return bytes;
            }

            int call = Interlocked.Increment(ref calls);
            if (call == 9) {
                // the ninth failure in a row would be the end
                firstFailedEightTimes.Set();
                SpinWait.SpinUntil(() => env.Source.Delivered.Count == 1, TimeSpan.FromSeconds(30));
                Thread.Sleep(100);
            }

            return call == 17 ? bytes : throw new IOException("reset");
        };

        Assert.True(await env.FetchAsync());
        Assert.Equal(17, calls);
        Assert.Equal(2, env.ReadOffsets().Count);
        // the wait begins again too
        double[] caps = [2, 4, 8, 16, 30, 30, 30, 30, 2, 4, 8, 16, 30, 30, 30, 30];
        Assert.Equal(caps.Length, env.Waits.Count);
        Assert.All(env.Waits.Zip(caps), wait => Assert.InRange(wait.First, wait.Second / 2, wait.Second));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task OneAnswerStopsTheOtherWorkers(bool notSupported)
    {
        using var env = new Env(_output, ranges: 100);
        env.Source.OnRange = (offset, _, bytes) => {
            if (offset != 1000) return bytes;
            throw notSupported ? new NotSupportedException() : new IOException("reset");
        };

        if (notSupported) {
            Assert.False(await env.FetchAsync());
        } else {
            var ex = await Assert.ThrowsAsync<IOException>(() => env.FetchAsync());
            Assert.Contains("reset", ex.Message);
        }

        // whatever arrived is kept
        Assert.Equal(env.Source.Delivered.Select(range => range.Offset).Order(), env.ReadOffsets().Order());
        Assert.DoesNotContain(1000, env.ReadOffsets());
    }

    [Fact]
    public async Task GivingUpIsAFailureOnceARangeHasArrived()
    {
        using var env = new Env(_output, ranges: 1);
        Assert.True(await env.FetchAsync());
        env.Source.OnRange = (_, _, _) => throw new OperationCanceledException("a timeout of HttpClient");
        await Assert.ThrowsAsync<IOException>(() => env.FetchAsync());
        Assert.Equal(1 + 9, env.Source.RangeCalls);
    }

    [Fact]
    public async Task CancelReachesTheCaller()
    {
        using var env = new Env(_output);
        using var cts = new CancellationTokenSource();
        env.Source.OnRange = (_, call, bytes) => {
            if (call == 6) cts.Cancel();
            return call < 6 ? bytes : throw new IOException("reset");
        };

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => env.FetchAsync(cancelToken: cts.Token));
        Assert.True(env.ReadOffsets().Count >= 5);
        Assert.Empty(env.Waits);
    }

    [Fact]
    public async Task FullDiskIsAFailure()
    {
        Assert.SkipUnless(File.Exists("/dev/full"), "needs /dev/full");
        using var env = new Env(_output, ranges: 1);
        await Assert.ThrowsAsync<IOException>(() => env.Fetcher.FetchAsync(env.Ranges, "/dev/full", _ => { }, CancellationToken.None));
        Assert.Equal(1, env.Source.RangeCalls);
    }
}

#nullable enable
using Velopack.Logging;
using Velopack.Sources;

namespace Velopack.Tests.Staging;

/// <summary> An update source with one package, which counts what is asked for and can be told to fail. </summary>
internal class ScriptedSource : IUpdateSource
{
    private readonly VelopackAsset _asset;
    private readonly byte[] _package;
    private int _rangeCalls;
    private int _wholeDownloads;

    public ScriptedSource(VelopackAsset asset, byte[] package)
    {
        _asset = asset;
        _package = package;
    }

    public int RangeCalls => _rangeCalls;

    public int WholeDownloads => _wholeDownloads;

    /// <summary> The ranges that were delivered, as (offset, length). </summary>
    public List<(long Offset, int Length)> Delivered { get; } = new();

    /// <summary> Called before a range is delivered with its offset and the number of this call. May throw or change the bytes. </summary>
    public Func<long, int, byte[], byte[]> OnRange { get; set; } = (_, _, bytes) => bytes;

    /// <summary> Called before the whole package is delivered with the number of this call. May throw or change the bytes. </summary>
    public Func<int, byte[], byte[]> OnWhole { get; set; } = (_, bytes) => bytes;

    public Task<VelopackAssetFeed> GetReleaseFeed(IVelopackLogger logger, string? appId, string channel, Guid? stagingId = null,
        VelopackAsset? latestLocalRelease = null)
    {
        return Task.FromResult(new VelopackAssetFeed { Assets = [_asset] });
    }

    public virtual Task DownloadReleaseEntry(IVelopackLogger logger, VelopackAsset releaseEntry, string localFile, Action<int> progress,
        CancellationToken cancelToken = default)
    {
        File.WriteAllBytes(localFile, OnWhole(Interlocked.Increment(ref _wholeDownloads), _package));
        progress(100);
        return Task.CompletedTask;
    }

    public virtual Task<byte[]> DownloadReleaseEntryRange(IVelopackLogger logger, VelopackAsset releaseEntry, long offset, int length,
        CancellationToken cancelToken = default)
    {
        int call = Interlocked.Increment(ref _rangeCalls);
        var bytes = OnRange(offset, call, _package.AsSpan((int) offset, length).ToArray());
        lock (Delivered) Delivered.Add((offset, length));
        return Task.FromResult(bytes);
    }
}

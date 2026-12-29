"""The generated binding types keep the constructor shapes of earlier releases: fields added later (the chunk index
pointer) are trailing keyword arguments with defaults."""

import velopack


def test_update_options_shape_is_unchanged():
    options = velopack.UpdateOptions(False, 10, "beta")
    assert options.AllowVersionDowngrade is False
    assert options.MaximumDeltasBeforeFallback == 10
    assert options.ExplicitChannel == "beta"

    options = velopack.UpdateOptions(AllowVersionDowngrade=True, MaximumDeltasBeforeFallback=-1)
    assert options.AllowVersionDowngrade is True
    assert options.MaximumDeltasBeforeFallback == -1
    assert options.ExplicitChannel is None


def test_update_info_shape_is_unchanged():
    asset = velopack.VelopackAsset("app", "1.0.0", "Full", "app-1.0.0-full.nupkg", "sha1", "sha256", 10, "", "")
    info = velopack.UpdateInfo(asset, [], False)
    assert info.TargetFullRelease.FileName == "app-1.0.0-full.nupkg"
    assert info.BaseRelease is None
    assert info.DeltasToTarget == []
    assert info.IsDowngrade is False

    info = velopack.UpdateInfo(asset, [asset], True, asset)
    assert info.BaseRelease.Version == "1.0.0"
    assert len(info.DeltasToTarget) == 1


def test_velopack_asset_without_chunk_index_fields():
    asset = velopack.VelopackAsset("app", "1.0.0", "Full", "app-1.0.0-full.nupkg", "sha1", "sha256", 10, "", "")
    assert asset.FileName == "app-1.0.0-full.nupkg"
    assert asset.Size == 10
    assert asset.ChunkIndexOffset == 0
    assert asset.ChunkIndexLength == 0
    assert asset.ChunkIndexSHA256 == ""

    asset = velopack.VelopackAsset("app", "1.0.0", "Full", "f", "", "", 10, "", "", ChunkIndexOffset=5, ChunkIndexLength=3, ChunkIndexSHA256="AB")
    assert (asset.ChunkIndexOffset, asset.ChunkIndexLength, asset.ChunkIndexSHA256) == (5, 3, "AB")

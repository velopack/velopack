"""The constructors of the generated types take optional fields as keyword arguments with defaults."""

import velopack


def test_update_options():
    options = velopack.UpdateOptions(True)
    assert options.AllowVersionDowngrade is True
    assert options.ExplicitChannel is None

    options = velopack.UpdateOptions(False, "beta")
    assert options.AllowVersionDowngrade is False
    assert options.ExplicitChannel == "beta"


def test_velopack_asset_without_chunk_index_fields():
    asset = velopack.VelopackAsset("app", "1.0.0", "Full", "app-1.0.0-full.nupkg", "sha1", "sha256", 10, "", "")
    assert asset.FileName == "app-1.0.0-full.nupkg"
    assert asset.Size == 10
    assert asset.ChunkIndexOffset == 0
    assert asset.ChunkIndexLength == 0
    assert asset.ChunkIndexSHA256 == ""
    assert velopack.UpdateInfo(asset, False).TargetFullRelease.FileName == asset.FileName

    asset = velopack.VelopackAsset("app", "1.0.0", "Full", "f", "", "", 10, "", "", ChunkIndexOffset=5, ChunkIndexLength=3, ChunkIndexSHA256="AB")
    assert (asset.ChunkIndexOffset, asset.ChunkIndexLength, asset.ChunkIndexSHA256) == (5, 3, "AB")

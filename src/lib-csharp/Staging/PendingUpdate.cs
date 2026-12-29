using System;
using System.IO;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Util;

namespace Velopack.Staging
{
    /// <summary>
    /// The record of one prepared update: <c>updates/{id}.json</c> in the store. The update binary writes it, see
    /// <c>src/lib-rust/src/store.rs</c>.
    /// </summary>
    internal sealed class UpdateRecord
    {
        public int Format { get; set; }
        public string? Root { get; set; }
        public string? State { get; set; }
        public string? BaseStamp { get; set; }
        public VelopackAsset? Asset { get; set; }
    }

    /// <summary> An update that is ready to be applied to the installed app. </summary>
    internal sealed class PendingUpdate
    {
        /// <summary> The format of the records this version reads. A record of another format is left alone. </summary>
        private const int RecordFormat = 1;

        public string Id { get; }

        public VelopackAsset Asset { get; }

        private PendingUpdate(string id, VelopackAsset asset)
        {
            Id = id;
            Asset = asset;
        }

        /// <summary> Finds the update that was prepared for the app of <paramref name="locator"/> as it is installed now. </summary>
        public static PendingUpdate? Find(IVelopackLocator locator)
        {
            var root = StorePaths.GetRoot(locator);
            var recordsDir = Path.Combine(StorePaths.GetStoreDir(locator), "updates");
            if (root == null || !Directory.Exists(recordsDir)) return null;

            string? stamp = null;
            foreach (var path in Directory.GetFiles(recordsDir, "*.json")) {
                try {
                    var record = CompiledJson.DeserializeUpdateRecord(File.ReadAllText(path));
                    if (record is { Format: RecordFormat, State: "Ready", Root: not null, Asset: not null }
                        && StorePaths.IsSameRoot(record.Root, root)
                        && record.BaseStamp == (stamp ??= StorePaths.GetBaseStamp(root))) {
                        return new PendingUpdate(Path.GetFileNameWithoutExtension(path), record.Asset);
                    }
                } catch (Exception ex) {
                    locator.Log.Debug(ex, $"The record '{path}' cannot be read.");
                }
            }

            return null;
        }

        /// <summary> Whether this is the update to <paramref name="asset"/>. A release can be published again with the same version. </summary>
        public bool IsFor(VelopackAsset asset)
        {
            return string.IsNullOrEmpty(asset.SHA256)
                ? !string.IsNullOrEmpty(asset.SHA1) && string.Equals(asset.SHA1, Asset.SHA1, StringComparison.OrdinalIgnoreCase)
                : string.Equals(asset.SHA256, Asset.SHA256, StringComparison.OrdinalIgnoreCase);
        }
    }
}

#nullable enable
using System.Buffers.Binary;
using System.Text;

namespace Velopack.Packaging.Unix.Pkg;

/// <summary>
/// Writes the bill of materials of a component package (mkbom). The installer uses it to know what it installed. Apple does not
/// document the format, which is known from the open source tools bomutils and apple-bom: numbered blocks of data, an index of their
/// offsets, and named variables which refer to a block. All numbers are big-endian.
/// </summary>
public static class BomWriter
{
    private const int HeaderSize = 512;
    private const int NodeSize = 4096;
    private const int EntriesPerLeaf = 256;
    private const int LeavesPerRoot = (NodeSize - 12) / 8;

    /// <summary>What fits below a single index node. More would need another level.</summary>
    public const int MaxEntries = LeavesPerRoot * EntriesPerLeaf;

    public static void Write(Stream output, IReadOnlyList<PayloadEntry> entries)
    {
        if (entries.Count > MaxEntries) {
            throw new ArgumentException($"A bill of materials can only have {MaxEntries} entries.", nameof(entries));
        }

        // The number of a block is its position in this list + 1, since 0 means no block.
        var blocks = new List<byte[]>();
        uint Add(params byte[] block)
        {
            blocks.Add(block);
            return (uint) blocks.Count;
        }

        uint AddTree(uint root, int nodeSize, int count) => Add([.. "tree"u8, .. Integers(1, root, (uint) nodeSize, (uint) count), 0]);
        uint AddEmptyTree(int nodeSize) => AddTree(Add(CreateNode(true, 0, 0, [], nodeSize)), nodeSize, 0);

        var info = Add(Integers(1, (uint) entries.Count + 1, 0));
        var paths = AddTree(AddPaths(entries, blocks, b => Add(b)), NodeSize, entries.Count);
        (string Name, uint Block)[] variables = [
            ("BomInfo", info),
            ("Paths", paths),
            ("HLIndex", AddEmptyTree(NodeSize)), // hard links
            ("VIndex", Add([.. Integers(1, AddEmptyTree(128), 0), 0])),
            ("Size64", AddEmptyTree(NodeSize)), // files over 4 GiB
        ];

        var offset = (uint) HeaderSize;
        var index = new List<byte>(Integers((uint) blocks.Count + 1, 0, 0));
        foreach (var block in blocks) {
            index.AddRange(Integers(offset, (uint) block.Length));
            offset += (uint) block.Length;
        }

        index.AddRange(Integers(2, 0, 0, 0, 0)); // the free blocks
        var variableData = new List<byte>(Integers((uint) variables.Length));
        foreach (var (name, block) in variables) {
            variableData.AddRange([.. Integers(block), (byte) name.Length, .. Encoding.ASCII.GetBytes(name)]);
        }

        var header = new byte[HeaderSize];
        byte[] fields = [
            .. "BOMStore"u8, .. Integers(1, (uint) blocks.Count, offset + (uint) variableData.Count, (uint) index.Count),
            .. Integers(offset, (uint) variableData.Count),
        ];
        fields.CopyTo(header, 0);
        output.Write(header);
        blocks.ForEach(b => output.Write(b));
        output.Write([.. variableData]);
        output.Write([.. index]);
    }

    /// <summary>Adds a B-tree whose keys are the parent and the name of an entry, and returns its root node.</summary>
    private static uint AddPaths(IReadOnlyList<PayloadEntry> entries, List<byte[]> blocks, Func<byte[], uint> add)
    {
        static uint ParentId(PayloadEntry entry, uint id) => id == 1 ? 0 : (uint) entry.Parent + 1;
        var sorted = entries
            .Select((entry, i) => (Entry: entry, Id: (uint) i + 1, Name: Encoding.UTF8.GetBytes(entry.Name)))
            .OrderBy(e => ParentId(e.Entry, e.Id))
            .ThenBy(e => e.Name, Comparer<byte[]>.Create((a, b) => a.AsSpan().SequenceCompareTo(b)));

        var items = new List<(uint Value, uint Key)>();
        foreach (var (entry, id, name) in sorted) {
            var record = add(CreateRecord(entry));
            items.Add((add(Integers(id, record)), add([.. Integers(ParentId(entry, id)), .. name, 0])));
        }

        var leaves = items.Chunk(EntriesPerLeaf).ToList();
        var first = (uint) blocks.Count + 1; // the leaves follow each other, and know their neighbours
        for (int i = 0; i < leaves.Count; i++) {
            var number = first + (uint) i;
            add(CreateNode(true, i == leaves.Count - 1 ? 0 : number + 1, i == 0 ? 0 : number - 1, leaves[i], NodeSize));
        }

        // an index node has the last key of each leaf
        return leaves.Count == 1 ? first : add(CreateNode(false, 0, 0, leaves.Select((leaf, i) => (first + (uint) i, leaf[^1].Key)), NodeSize));
    }

    private static byte[] CreateRecord(PayloadEntry entry)
    {
        byte type = (entry.Mode & 0xF000) switch {
            UnixMetadata.FileType => 1,
            UnixMetadata.DirectoryType => 2,
            UnixMetadata.LinkType => 3,
            _ => throw new ArgumentException($"'{entry.Name}' has no valid file type."),
        };
        byte[] link = entry.LinkTarget == null ? [] : [.. Encoding.UTF8.GetBytes(entry.LinkTarget), 0];
        return [
            type, 1, 0, 3, (byte) (entry.Mode >> 8), (byte) entry.Mode, // 3: any architecture
            .. Integers(0, 0, entry.ModifiedTime, entry.Size), 1, // owned by root
            .. Integers(entry.Checksum, (uint) link.Length), .. link,
        ];
    }

    private static byte[] CreateNode(bool isLeaf, uint next, uint previous, IEnumerable<(uint, uint)> items, int size)
    {
        var all = items.ToList();
        byte[] content = [
            0, (byte) (isLeaf ? 1 : 0), (byte) (all.Count >> 8), (byte) all.Count, .. Integers(next, previous),
            .. all.SelectMany(i => Integers(i.Item1, i.Item2)),
        ];
        Array.Resize(ref content, size);
        return content;
    }

    private static byte[] Integers(params ReadOnlySpan<uint> values)
    {
        var bytes = new byte[values.Length * 4];
        for (int i = 0; i < values.Length; i++) {
            BinaryPrimitives.WriteUInt32BigEndian(bytes.AsSpan(i * 4), values[i]);
        }

        return bytes;
    }
}

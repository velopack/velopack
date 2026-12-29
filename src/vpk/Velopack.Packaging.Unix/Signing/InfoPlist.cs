#nullable enable
using System.Buffers.Binary;
using System.Text;
using System.Xml;
using System.Xml.Linq;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>Reads the top level strings of an Info.plist, in the XML or the binary format. Xcode writes both.</summary>
public static class InfoPlist
{
    public static IReadOnlyDictionary<string, string> Read(string path)
    {
        var data = File.ReadAllBytes(path);
        try {
            return data.AsSpan().StartsWith("bplist00"u8) ? ReadBinary(data) : ReadXml(data);
        } catch (Exception ex) when (ex is XmlException or InvalidDataException or ArgumentException or IndexOutOfRangeException
                                       or OverflowException) {
            throw new UserInfoException($"'{path}' is not a valid property list: {ex.Message}", ex);
        }
    }

    private static Dictionary<string, string> ReadXml(byte[] data)
    {
        // the document type refers to a DTD on apple.com, which is never needed
        using var reader = XmlReader.Create(new MemoryStream(data), new XmlReaderSettings { DtdProcessing = DtdProcessing.Ignore });
        var dict = XDocument.Load(reader).Root?.Element("dict") ?? throw new InvalidDataException("It has no dictionary.");
        var result = new Dictionary<string, string>();
        foreach (var key in dict.Elements("key")) {
            if (key.ElementsAfterSelf().FirstOrDefault() is { } value && value.Name == "string") {
                result[key.Value] = value.Value;
            }
        }

        return result;
    }

    // Layout: objects, a table of their offsets, and a trailer of 32 bytes. https://opensource.apple.com/source/CF (CFBinaryPList.c)
    private static Dictionary<string, string> ReadBinary(byte[] data)
    {
        var trailer = data.AsSpan(data.Length - 32);
        int offsetSize = trailer[6], referenceSize = trailer[7];
        int root = checked((int) BinaryPrimitives.ReadUInt64BigEndian(trailer[16..]));
        int offsetTable = checked((int) BinaryPrimitives.ReadUInt64BigEndian(trailer[24..]));

        int ReadInt(int at, int size)
        {
            long value = 0;
            foreach (var b in data.AsSpan(at, size)) {
                value = checked(value * 256 + b);
            }

            return checked((int) value);
        }

        (int Type, int Count, int Start) ReadObject(int index)
        {
            int at = ReadInt(offsetTable + index * offsetSize, offsetSize);
            int type = data[at] >> 4, count = data[at] & 15;
            if (count != 15) return (type, count, at + 1);
            int size = 1 << (data[at + 1] & 15); // longer counts follow as an integer object
            return (type, ReadInt(at + 2, size), at + 2 + size);
        }

        string? ReadString(int index)
        {
            var (type, count, start) = ReadObject(index);
            return type switch {
                5 => Encoding.ASCII.GetString(data, start, count),
                6 => Encoding.BigEndianUnicode.GetString(data, start, checked(count * 2)),
                _ => null,
            };
        }

        var (rootType, pairs, references) = ReadObject(root);
        if (rootType != 13) throw new InvalidDataException("It has no dictionary.");
        var result = new Dictionary<string, string>();
        for (int i = 0; i < pairs; i++) {
            var key = ReadString(ReadInt(references + i * referenceSize, referenceSize));
            var value = ReadString(ReadInt(references + (pairs + i) * referenceSize, referenceSize));
            if (key != null && value != null) result[key] = value;
        }

        return result;
    }
}

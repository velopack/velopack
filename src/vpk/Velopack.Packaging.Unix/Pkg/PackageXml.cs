#nullable enable
using System.Text;
using System.Xml;
using System.Xml.Linq;

namespace Velopack.Packaging.Unix.Pkg;

/// <summary>The XML files of a package. Their values come from Info.plist and the command line, and may have any characters.</summary>
internal static class PackageXml
{
    public static byte[] ToBytes(XElement root, bool indent)
    {
        // the same bytes on every OS, and no byte order mark, as Apple's tools write it
        var settings = new XmlWriterSettings { Encoding = new UTF8Encoding(false), Indent = indent, IndentChars = "    ", NewLineChars = "\n" };
        using var stream = new MemoryStream();
        using (var writer = XmlWriter.Create(stream, settings)) {
            root.Save(writer);
        }

        return stream.ToArray();
    }

    /// <summary>Drops the characters that XML cannot represent, even escaped, such as most control characters.</summary>
    public static string Clean(string value)
    {
        return String.Concat(value.EnumerateRunes().Where(r => !r.IsBmp || XmlConvert.IsXmlChar((char) r.Value)));
    }
}

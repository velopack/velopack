#nullable enable
using System.Formats.Asn1;
using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml;
using System.Xml.Linq;
using Velopack.Core;

namespace Velopack.Packaging.Unix.Signing;

/// <summary>Entitlements in the two formats of a signature: older versions of macOS read the XML, and since macOS 12 the DER counts.</summary>
internal sealed record Entitlements(byte[] Xml, byte[] Der)
{
    public static Entitlements Parse(string xml)
    {
        // The kernel's own XML parser refuses comments.
        xml = Regex.Replace(xml, "<!--.*?-->", "", RegexOptions.Singleline).ReplaceLineEndings("\n");
        try {
            using var reader = XmlReader.Create(new StringReader(xml), new XmlReaderSettings { DtdProcessing = DtdProcessing.Ignore });
            var root = XDocument.Load(reader).Root?.Element("dict") ?? throw new InvalidDataException("It has no dictionary.");
            var writer = new AsnWriter(AsnEncodingRules.DER);
            using (writer.PushSequence(new Asn1Tag(TagClass.Application, 16))) {
                writer.WriteInteger(1); // version
                WriteValue(writer, root);
            }

            return new Entitlements(Encoding.UTF8.GetBytes(xml), writer.Encode());
        } catch (Exception ex) when (ex is XmlException or InvalidDataException or FormatException or OverflowException) {
            throw new UserInfoException($"The entitlements are not a valid property list: {ex.Message}", ex);
        }
    }

    private static void WriteValue(AsnWriter writer, XElement element)
    {
        switch (element.Name.LocalName) {
        case "true":
            writer.WriteBoolean(true);
            break;
        case "false":
            writer.WriteBoolean(false);
            break;
        case "string":
            writer.WriteCharacterString(UniversalTagNumber.UTF8String, element.Value);
            break;
        case "integer":
            writer.WriteInteger(Int64.Parse(element.Value, CultureInfo.InvariantCulture));
            break;
        case "array":
            using (writer.PushSequence()) {
                foreach (var item in element.Elements()) {
                    WriteValue(writer, item);
                }
            }

            break;
        case "dict":
            using (writer.PushSequence(new Asn1Tag(TagClass.ContextSpecific, 16))) {
                foreach (var pair in element.Elements().Chunk(2).OrderBy(p => p[0].Value, StringComparer.Ordinal)) {
                    if (pair is not [{ Name.LocalName: "key" } key, var value]) throw new InvalidDataException("A key has no value.");
                    using (writer.PushSequence()) {
                        writer.WriteCharacterString(UniversalTagNumber.UTF8String, key.Value);
                        WriteValue(writer, value);
                    }
                }
            }

            break;
        default:
            throw new InvalidDataException($"<{element.Name.LocalName}> is not supported in entitlements.");
        }
    }
}

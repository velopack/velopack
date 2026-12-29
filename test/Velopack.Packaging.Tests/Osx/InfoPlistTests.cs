using Velopack.Core;
using Velopack.Packaging.Unix.Signing;
using Velopack.Util;

namespace Velopack.Packaging.Tests.Osx;

public class InfoPlistTests
{
    // python: plistlib.dumps({...}, fmt=plistlib.FMT_BINARY), with an integer, an array and a boolean that are skipped
    private const string Binary =
        "YnBsaXN0MDDWAQIDBAUGBwgJCgwNXxASQ0ZCdW5kbGVFeGVjdXRhYmxlXxASQ0ZCdW5kbGVJZGVudGlmaWVyXENGQnVuZGxlTmFtZVFMUU5RVF" +
        "VIZWxsb18QJGNvbS52ZWxvcGFjay5hLXF1aXRlLWxvbmctaWRlbnRpZmllcmMA3ABuAO+hC1F4EAMJCBUqP0xOUFJYf4aIiowAAAAAAAABAQAA" +
        "AAAAAAAOAAAAAAAAAAAAAAAAAAAAjQ==";

    [Fact]
    public void ReadsBinary()
    {
        var info = Read(Convert.FromBase64String(Binary));
        Assert.Equal(3, info.Count);
        Assert.Equal("Hello", info["CFBundleExecutable"]);
        Assert.Equal("com.velopack.a-quite-long-identifier", info["CFBundleIdentifier"]);
        Assert.Equal("Ünï", info["CFBundleName"]);
    }

    [Fact]
    public void ReadsXml()
    {
        var info = Read(
            """
            <?xml version="1.0" encoding="UTF-8"?>
            <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
            <plist version="1.0"><dict><!-- a comment --><key>A</key><true/><key>CFBundleName</key><string>a &amp; b</string>
            <key>D</key><dict><key>CFBundleName</key><string>nested</string></dict></dict></plist>
            """u8.ToArray());
        Assert.Equal("a & b", Assert.Single(info).Value);
    }

    [Theory]
    [InlineData("")]
    [InlineData("<plist/>")]
    [InlineData("bplist00")]
    [InlineData("bplist00 and then no trailer that makes any sense at all")]
    public void InvalidFileIsAReadableError(string content)
    {
        Assert.Throws<UserInfoException>(() => Read(System.Text.Encoding.ASCII.GetBytes(content)));
    }

    private static IReadOnlyDictionary<string, string> Read(byte[] content)
    {
        using var _ = TempUtil.GetTempFileName(out var path);
        File.WriteAllBytes(path, content);
        return InfoPlist.Read(path);
    }
}

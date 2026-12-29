namespace Velopack.Packaging.Tests;

public class BinDetectTests
{
    [Theory]
    [InlineData("CFFAEDFE0C000001", true)] // arm64
    [InlineData("CAFEBABE00000002", true)] // universal, 2 architectures
    [InlineData("CAFEBABE00000034", false)] // a Java 8 class
    [InlineData("CAFEBABE00000000", false)]
    [InlineData("CFFAEDFE", false)] // too short
    [InlineData("7F454C4602010100", false)]
    public void DetectsMachO(string header, bool expected)
    {
        Assert.Equal(expected, BinDetect.HasMachOMagic(Convert.FromHexString(header)));
    }
}

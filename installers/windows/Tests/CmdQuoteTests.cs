using Anathema.Kit;
using Xunit;

namespace Anathema.Tests;

public class CmdQuoteTests
{
    [Theory]
    [InlineData("plain", "\"plain\"")]
    [InlineData("two words", "\"two words\"")]
    [InlineData("C:\\Users\\a b\\x.img", "\"C:\\Users\\a b\\x.img\"")]
    [InlineData("a&b|c<d>e^f", "\"a&b|c<d>e^f\"")]
    [InlineData("C:\\dir\\", "\"C:\\dir\\\\\"")]
    [InlineData("", "\"\"")]
    public void Wraps_in_quotes(string input, string expected)
    {
        Assert.Equal(expected, CmdQuote.Arg(input));
    }

    [Theory]
    [InlineData("say \"hi\"")]
    [InlineData("%PATH%")]
    [InlineData("line\nbreak")]
    public void Refuses_what_cannot_be_quoted(string input)
    {
        Assert.Throws<ArgumentException>(() => CmdQuote.Arg(input));
        Assert.False(CmdQuote.IsSafe(input));
    }

    [Fact]
    public void Builds_the_cmd_parameters()
    {
        var p = CmdQuote.CmdParameters(
            "C:\\Program Files\\Anathema\\anathema-flash.exe",
            new[] { "write", "--json", "--model", "SanDisk Ultra", "--size", "123" },
            "C:\\Users\\a\\AppData\\Local\\Temp\\anathema-1\\events.jsonl");
        Assert.Equal(
            "/d /c \"\"C:\\Program Files\\Anathema\\anathema-flash.exe\" \"write\" \"--json\" \"--model\" \"SanDisk Ultra\" \"--size\" \"123\" > \"C:\\Users\\a\\AppData\\Local\\Temp\\anathema-1\\events.jsonl\"\"",
            p);
        Assert.StartsWith("/d /c \"\"", p);
        Assert.EndsWith("\"\"", p);
    }

    [Fact]
    public void Cmd_path_is_the_system_one()
    {
        Assert.EndsWith("cmd.exe", ElevatedWriter.CmdPath);
        Assert.True(Path.IsPathRooted(ElevatedWriter.CmdPath));
    }

    [Fact]
    public void A_helper_cmd_cannot_name_runs_as_a_copy()
    {
        var root = Path.Combine(Path.GetTempPath(), "anathema-test-" + Guid.NewGuid().ToString("N"));
        var plain = Directory.CreateDirectory(Path.Combine(root, "app")).FullName;
        var odd = Directory.CreateDirectory(Path.Combine(root, "100% mine")).FullName;
        var dir = Directory.CreateDirectory(Path.Combine(root, "out")).FullName;
        try
        {
            var a = Path.Combine(plain, "anathema-flash.exe");
            var b = Path.Combine(odd, "anathema-flash.exe");
            File.WriteAllText(a, "a");
            File.WriteAllText(b, "b");
            Assert.Equal(a, ElevatedWriter.Reachable(a, dir));
            Assert.Empty(Directory.GetFiles(dir));
            var copy = ElevatedWriter.Reachable(b, dir);
            Assert.Equal(Path.Combine(dir, "anathema-flash.exe"), copy);
            Assert.Equal("b", File.ReadAllText(copy));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void The_name_in_the_way_is_the_one_that_is_named()
    {
        const string dir = "C:\\Users\\a\\AppData\\Local\\Temp\\anathema-1";
        Assert.Contains("drive's name", ElevatedWriter.UnsafeText(new[] { "write", "--model", "50% off", "C:\\Users\\a\\x.img" }, dir));
        Assert.Contains("user folder", ElevatedWriter.UnsafeText(new[] { "write", "--model", "SanDisk", "C:\\Users\\a%b\\x.img" }, dir));
        Assert.Contains("user folder", ElevatedWriter.UnsafeText(new[] { "write" }, "C:\\Users\\a%b\\Temp"));
    }
}

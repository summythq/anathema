using Anathema.Kit;
using Xunit;

namespace Anathema.Tests;

public class ParserTests
{
    [Fact]
    public void Step_and_progress()
    {
        var s = FlashEvent.Parse("{\"event\":\"step\",\"id\":\"download\",\"title\":\"Downloading the installer\"}");
        Assert.NotNull(s);
        Assert.Equal("step", s!.Kind);
        Assert.Equal("download", s.Id);
        Assert.Equal("Downloading the installer", s.Title);

        var p = FlashEvent.Parse("{\"event\":\"progress\",\"done\":5,\"total\":10,\"unit\":\"bytes\"}");
        Assert.Equal(5, p!.Done);
        Assert.Equal(10, p.Total);
        Assert.Equal("bytes", p.Unit);
    }

    [Fact]
    public void Disk_fields()
    {
        var line = "{\"event\":\"disk\",\"id\":\"2\",\"model\":\"SanDisk Ultra\",\"size\":31914983424,\"bus\":\"usb\",\"removable\":true," +
                   "\"system\":false,\"ok\":true,\"serial\":\"SN0C41\",\"identity\":\"aa\",\"confirm\":\"SanDisk Ultra 0C41\",\"why\":\"\",\"volumes\":[\"STICK\"],\"partitions\":[{\"id\":\"p1\",\"size\":5}],\"extra\":1}";
        var e = FlashEvent.Parse(line);
        Assert.NotNull(e?.Disk);
        var d = e!.Disk!;
        Assert.Equal("2", d.Id);
        Assert.Equal("SanDisk Ultra", d.Model);
        Assert.Equal(31914983424L, d.Size);
        Assert.True(d.Ok);
        Assert.True(d.Removable);
        Assert.False(d.System);
        Assert.Equal(new[] { "STICK" }, d.Volumes);
        Assert.Equal(1, d.Partitions);
        Assert.Equal(("SN0C41", "aa", "SanDisk Ultra 0C41"), (d.Serial, d.Identity, d.Confirm));
    }

    [Fact]
    public void Fetched_next_error_done()
    {
        var f = FlashEvent.Parse("{\"event\":\"fetched\",\"path\":\"C:\\\\x\\\\a.img\",\"sha256\":\"abc\",\"version\":\"1.2.3\"}");
        Assert.Equal("C:\\x\\a.img", f!.Path);
        Assert.Equal("abc", f.Sha256);
        Assert.Equal("1.2.3", f.Version);

        var n = FlashEvent.Parse("{\"event\":\"next\",\"steps\":[\"one\",\"two\"]}");
        Assert.Equal(new[] { "one", "two" }, n!.Steps);

        var er = FlashEvent.Parse("{\"event\":\"error\",\"code\":\"disk-gone\",\"text\":\"The drive went away.\",\"hint\":\"Nothing was written.\"}");
        Assert.Equal("disk-gone", er!.Code);
        Assert.Equal("The drive went away.", er.Text);
        Assert.Equal("Nothing was written.", er.Hint);

        Assert.Equal("done", FlashEvent.Parse("{\"event\":\"done\"}")!.Kind);
    }

    [Theory]
    [InlineData("")]
    [InlineData("   ")]
    [InlineData("not json at all")]
    [InlineData("{\"event\":")]
    [InlineData("[1,2,3]")]
    [InlineData("42")]
    [InlineData("{\"no_event\":true}")]
    [InlineData("{\"event\":\"something-new\",\"x\":1}")]
    [InlineData("{\"event\":5}")]
    public void Ignores_what_it_does_not_know(string line)
    {
        Assert.Null(FlashEvent.Parse(line));
    }

    [Fact]
    public void Unknown_fields_are_ignored()
    {
        var e = FlashEvent.Parse("{\"event\":\"warn\",\"text\":\"careful\",\"level\":\"x\",\"more\":{\"a\":[1]}}");
        Assert.Equal("warn", e!.Kind);
        Assert.Equal("careful", e.Text);
    }

    [Fact]
    public void Wrong_types_do_not_throw()
    {
        var e = FlashEvent.Parse("{\"event\":\"progress\",\"done\":\"x\",\"total\":null,\"unit\":3}");
        Assert.NotNull(e);
        Assert.Equal(0, e!.Done);
        Assert.Equal(0, e.Total);
        Assert.Equal("", e.Unit);
    }
}

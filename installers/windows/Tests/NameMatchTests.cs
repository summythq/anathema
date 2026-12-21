using Anathema.Kit;
using Xunit;

namespace Anathema.Tests;

public class NameMatchTests
{
    private static Drive D(string id, string model, bool ok = true) =>
        new() { Id = id, Model = model, Size = 16_000_000_000, Ok = ok, Serial = "SN0C41", Identity = "aa", Confirm = (model.Trim() + " 0C41").Trim() };

    [Fact]
    public void Model_must_match_exactly()
    {
        var d = D("2", "SanDisk Ultra");
        Assert.True(NameMatch.Matches(d, "SanDisk Ultra 0C41"));
        Assert.True(NameMatch.Matches(d, "  SanDisk Ultra 0C41  "));
        Assert.False(NameMatch.Matches(d, "sandisk ultra 0c41"));
        Assert.False(NameMatch.Matches(d, "SanDisk Ultra"));
        Assert.False(NameMatch.Matches(d, "2"));
        Assert.False(NameMatch.Matches(d, ""));
        Assert.False(NameMatch.Matches(d, null));
    }

    [Fact]
    public void Id_is_the_name_when_the_model_is_empty()
    {
        var d = D("PhysicalDrive3", "");
        Assert.Equal("PhysicalDrive3", d.DisplayName);

        var blank = D("PhysicalDrive4", "   ");
        Assert.Equal("PhysicalDrive4", blank.DisplayName);
    }

    [Fact]
    public void A_helper_that_does_not_say_what_to_type_confirms_nothing()
    {
        var d = new Drive { Id = "2", Model = "Stick", Ok = true };
        Assert.False(NameMatch.Matches(d, ""));
        Assert.False(NameMatch.Matches(d, "Stick"));
    }

    [Fact]
    public void Ok_false_drives_are_never_listed()
    {
        var lines = new[]
        {
            "{\"event\":\"disk\",\"id\":\"0\",\"model\":\"Internal SSD\",\"size\":512000000000,\"ok\":false,\"why\":\"This drive is inside this PC.\"}",
            "{\"event\":\"disk\",\"id\":\"2\",\"model\":\"Stick\",\"size\":16000000000,\"ok\":true}",
            "{\"event\":\"disk\",\"id\":\"3\",\"model\":\"Missing ok\",\"size\":16000000000}",
            "garbage",
        };
        var events = lines.Select(FlashEvent.Parse).Where(e => e is not null).Select(e => e!).ToList();
        var drives = DriveList.From(events);
        Assert.Single(drives);
        Assert.Equal("Stick", drives[0].Model);
        Assert.Empty(DriveList.AlikeFrom(events));
    }

    [Fact]
    public void Drives_that_look_the_same_are_kept_apart_from_those_to_choose()
    {
        var e = FlashEvent.Parse("{\"event\":\"disk\",\"id\":\"4\",\"model\":\"Twin\",\"size\":16000000000,\"ok\":false,\"reason\":\"not-alone\",\"why\":\"Leave only this one plugged in.\"}")!;
        Assert.Empty(DriveList.From(new[] { e }));
        Assert.Equal("Leave only this one plugged in.", Assert.Single(DriveList.AlikeFrom(new[] { e })).Why);
    }

    [Fact]
    public void Changed_drive_is_refused()
    {
        var picked = D("2", "Stick");
        Assert.True(DriveList.StillThere(picked, new[] { D("2", "Stick") }));
        Assert.False(DriveList.StillThere(picked, Array.Empty<Drive>()));
        Assert.False(DriveList.StillThere(picked, new[] { D("2", "Other stick") }));
        Assert.False(DriveList.StillThere(picked, new[] { new Drive { Id = "2", Model = "Stick", Size = 8_000_000_000, Ok = true } }));
        Assert.False(DriveList.StillThere(picked, new[] { D("2", "Stick", ok: false) }));
        // another stick of the same make, and one plugged in that ends in the same characters
        Drive Like(string identity, string confirm) => new() { Id = "2", Model = "Stick", Size = 16_000_000_000, Ok = true, Identity = identity, Confirm = confirm };
        Assert.True(DriveList.StillThere(picked, new[] { Like("aa", "Stick 0C41") }));
        Assert.False(DriveList.StillThere(picked, new[] { Like("bb", "Stick 0C41") }));
        Assert.False(DriveList.StillThere(picked, new[] { Like("aa", "Stick N0C41") }));
    }
}

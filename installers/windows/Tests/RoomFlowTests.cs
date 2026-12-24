using Anathema.Kit;
using Xunit;

namespace Anathema.Tests;

public class RoomFlowTests
{
    private const long Gb = 1_000_000_000;
    private const string Done = "{\"event\":\"done\"}";

    private static string Room(bool ok = true, string reason = "", bool bitlocker = false) =>
        "{\"event\":\"room\",\"disk\":0,\"volume\":\"dg.pg.1048576.900000000000\",\"letter\":\"C\",\"model\":\"Disk\",\"disk_size\":1000000000000,\"size\":900000000000," +
        "\"least\":114000000000,\"most\":622000000000,\"suggest\":150000000000,\"confirm\":\"shrink C\",\"why\":\"" + (ok ? "" : "No.") + "\",\"reason\":\"" + reason + "\"," +
        "\"bitlocker\":" + (bitlocker ? "true" : "false") + ",\"ok\":" + (ok ? "true" : "false") + ",\"parts\":[{\"offset\":1048576,\"size\":900000000000,\"kind\":\"this\",\"letter\":\"C\"}]}";

    private static readonly string[] Made =
    {
        "{\"event\":\"step\",\"id\":\"room-shrink\",\"title\":\"Making room\"}",
        "{\"event\":\"room-made\",\"freed\":150000000000,\"size\":750000000000}",
        "{\"event\":\"next\",\"steps\":[\"Restart.\"]}",
        Done,
    };

    private static (RoomFlow, FakeRunner) Make(Func<IReadOnlyList<string>, IEnumerable<string>>? script = null)
    {
        var r = new FakeRunner { Script = script ?? (a => a[1] == "list" ? new[] { Room(), Done } : Made) };
        return (new RoomFlow(r, () => { }), r);
    }

    private static async Task<(RoomFlow, FakeRunner)> AtPlan(bool bitlocker = false)
    {
        var (f, r) = Make(a => a[1] == "list" ? new[] { Room(bitlocker: bitlocker), Done } : Made);
        await f.LookAsync();
        f.Continue();
        return (f, r);
    }

    [Fact]
    public async Task Looking_offers_150_gb_and_the_slider_stays_inside()
    {
        var (f, r) = Make();
        Assert.Equal(RoomStage.Offer, f.Stage);
        await f.LookAsync();
        Assert.Equal(RoomStage.Choose, f.Stage);
        Assert.Equal(150 * Gb, f.Bytes);
        f.SetBytes(1);
        Assert.Equal(114 * Gb, f.Bytes);
        f.SetBytes(long.MaxValue / 2);
        Assert.Equal(622 * Gb, f.Bytes);
        f.SetBytes(200 * Gb + 1);
        Assert.Equal(200 * Gb, f.Bytes);
        Assert.Single(r.Calls);
    }

    [Fact]
    public async Task Nothing_is_asked_of_Windows_without_the_tick_and_the_words()
    {
        var (f, r) = await AtPlan();
        foreach (var (tick, typed) in new[] { (false, "shrink C"), (true, ""), (true, "shrink D"), (true, "shrink") })
        {
            f.SetBackup(tick);
            f.SetTyped(typed);
            Assert.False(f.CanMake);
            await f.MakeAsync();
        }
        Assert.Single(r.Calls);
        f.SetBackup(true);
        f.SetTyped(" Shrink c ");
        Assert.True(f.CanMake);
        // going back and forth forgets both
        f.Back();
        f.Continue();
        Assert.False(f.CanMake);
        Assert.False(f.Backup);
    }

    [Fact]
    public async Task Room_is_made_with_what_was_chosen()
    {
        var (f, r) = await AtPlan();
        f.SetBackup(true);
        f.SetTyped("shrink C");
        await f.MakeAsync();
        Assert.Equal(RoomStage.Done, f.Stage);
        Assert.Equal(150 * Gb, f.Freed);
        Assert.Equal(new[] { "room", "make", "--json", "--disk", "0", "--volume", "dg.pg.1048576.900000000000", "--bytes", "150000000000", "--confirm", "shrink C", "--have-backup" }, r.Calls[1]);
        Assert.Equal(new[] { "Restart." }, f.NextSteps);
    }

    [Fact]
    public async Task BitLocker_also_needs_the_recovery_key_tick()
    {
        var (f, r) = await AtPlan(bitlocker: true);
        f.SetBackup(true);
        f.SetTyped("shrink C");
        Assert.False(f.CanMake);
        f.SetRecoveryKey(true);
        Assert.True(f.CanMake);
        await f.MakeAsync();
        Assert.Contains("--have-recovery-key", r.Calls[1]);
    }

    [Fact]
    public async Task A_refusal_shows_and_has_no_way_on()
    {
        var (f, r) = Make(_ => new[] { Room(ok: false, reason: "too-little"), Done });
        await f.LookAsync();
        f.Continue();
        Assert.Equal(RoomStage.Choose, f.Stage);
        Assert.Equal("No.", f.Room!.Why);
        Assert.Single(r.Calls);
    }

    [Fact]
    public async Task Looking_asks_for_rights_only_when_it_has_to()
    {
        var asked = 0;
        var (f, r) = Make(_ => new[] { asked++ == 0 ? Room(ok: false, reason: "needs-admin") : Room(), Done });
        await f.LookAsync();
        Assert.Equal(2, r.Calls.Count);
        Assert.True(f.Room!.Ok);
    }

    [Fact]
    public async Task A_declined_prompt_goes_back_to_the_plan()
    {
        var (f, r) = await AtPlan();
        f.SetBackup(true);
        f.SetTyped("shrink C");
        r.Declined = true;
        await f.MakeAsync();
        Assert.Equal(RoomStage.Plan, f.Stage);
        Assert.Equal(RoomFlow.MakeDeclinedText, f.Problem!.Message);
        // the button still works: nothing has to be typed again
        Assert.True(f.CanMake);
        r.Declined = false;
        await f.MakeAsync();
        Assert.Equal(RoomStage.Done, f.Stage);
    }

    [Fact]
    public async Task An_error_or_silence_is_never_shown_as_done()
    {
        foreach (var answer in new[] { new[] { "{\"event\":\"error\",\"code\":\"room-windows\",\"text\":\"Windows didn't make the drive smaller.\",\"hint\":\"Nothing was changed.\"}" }, Array.Empty<string>(), new[] { Done } })
        {
            var (f, _) = Make(a => a[1] == "list" ? new[] { Room(), Done } : answer);
            await f.LookAsync();
            f.Continue();
            f.SetBackup(true);
            f.SetTyped("shrink C");
            await f.MakeAsync();
            Assert.Equal(RoomStage.Working, f.Stage);
            Assert.NotNull(f.Problem);
            Assert.False(f.IsWorking);
        }
    }

    [Fact]
    public async Task Room_that_is_there_already_goes_to_the_next_steps_and_shrinks_nothing()
    {
        var (f, r) = Make(_ => new[] { "{\"event\":\"room\",\"letter\":\"C\",\"ok\":false,\"reason\":\"already\",\"free\":200000000000,\"steps\":[\"Save the key.\",\"Restart.\"]}", Done });
        await f.LookAsync();
        Assert.Equal(RoomStage.Done, f.Stage);
        Assert.True(f.Already);
        Assert.Equal(200 * Gb, f.Freed);
        Assert.Equal(new[] { "Save the key.", "Restart." }, f.NextSteps);
        Assert.Single(r.Calls);
    }

    [Fact]
    public async Task The_offer_comes_after_the_write_and_can_be_left()
    {
        var r = new FakeRunner
        {
            Script = a => a[0] switch
            {
                "fetch" => new[] { "{\"event\":\"fetched\",\"path\":\"i\",\"sha256\":\"a\"}", Done },
                "disks" => new[] { FakeRunner.Disk("2", "Stick", true) },
                _ => new[] { Done },
            },
        };
        using var c = new Controller(r, "cache", TimeSpan.Zero) { OfferRoom = true };
        await c.BeginAsync();
        c.Select(c.Drives[0]);
        c.SetTyped(c.Selected!.Confirm);
        await c.EraseAsync();
        Assert.Equal(Screen.Room, c.Screen);
        c.LeaveRoom();
        Assert.Equal(Screen.Done, c.Screen);
    }

    [Fact]
    public void Room_can_be_opened_again_without_writing_a_drive()
    {
        using var c = new Controller(new FakeRunner(), "cache", TimeSpan.Zero) { OfferRoom = true };
        c.OpenRoom();
        Assert.Equal(Screen.Room, c.Screen);
        c.LeaveRoom();
        Assert.Equal(Screen.Welcome, c.Screen);
    }
}

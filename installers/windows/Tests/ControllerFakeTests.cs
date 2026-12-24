using Anathema.Kit;
using Xunit;

namespace Anathema.Tests;

public class ControllerFakeTests
{
    private const string Fetched = "{\"event\":\"fetched\",\"path\":\"C:\\\\img.zst\",\"sha256\":\"abc\",\"version\":\"0.0.1\"}";

    private static Controller Make(FakeRunner r) => new(r, "C:\\cache", TimeSpan.Zero);

    [Fact]
    public async Task Missing_helper_cannot_begin()
    {
        using var c = new Controller(null, "C:\\cache", TimeSpan.Zero);
        Assert.True(c.HelperMissing);
        await c.BeginAsync();
        Assert.Equal(Screen.Welcome, c.Screen);
    }

    [Fact]
    public async Task Fetch_then_only_ok_drives_are_shown()
    {
        var r = new FakeRunner
        {
            Script = a => a[0] == "fetch"
                ? new[] { "{\"event\":\"step\",\"id\":\"sums\",\"title\":\"Checking\"}", Fetched, "{\"event\":\"done\"}" }
                : new[] { FakeRunner.Disk("0", "Internal SSD", false), FakeRunner.Disk("2", "Stick", true) },
        };
        using var c = Make(r);
        await c.BeginAsync();
        Assert.Equal(Screen.ChooseDrive, c.Screen);
        Assert.Single(c.Drives);
        Assert.Equal("Stick", c.Drives[0].Model);
        Assert.Equal("fetch", r.Calls[0][0]);
        Assert.Contains("--cache", r.Calls[0]);
        Assert.Contains("C:\\cache", r.Calls[0]);
    }

    [Fact]
    public async Task Fetch_failure_shows_the_helper_text()
    {
        var r = new FakeRunner
        {
            Script = _ => new[] { "{\"event\":\"error\",\"code\":\"fetch\",\"text\":\"No connection.\",\"hint\":\"Check the cable.\"}" },
        };
        using var c = Make(r);
        await c.BeginAsync();
        Assert.Equal(Screen.Fetching, c.Screen);
        Assert.Equal("No connection.", c.Problem!.Message);
        Assert.Equal("Check the cable.", c.Problem.Hint);
    }

    private static async Task<(Controller, FakeRunner)> AtConfirm(Func<IReadOnlyList<string>, IEnumerable<string>>? disks = null)
    {
        var r = new FakeRunner
        {
            Script = a => a[0] == "fetch"
                ? new[] { Fetched, "{\"event\":\"done\"}" }
                : a[0] == "disks"
                    ? (disks?.Invoke(a) ?? new[] { FakeRunner.Disk("2", "Stick", true) })
                    : new[] { "{\"event\":\"step\",\"id\":\"write\",\"title\":\"Writing\"}", "{\"event\":\"next\",\"steps\":[\"Boot from it.\"]}", "{\"event\":\"done\"}" },
        };
        var c = Make(r);
        await c.BeginAsync();
        c.Select(c.Drives[0]);
        return (c, r);
    }

    [Fact]
    public async Task Erase_needs_the_exact_name()
    {
        var (c, _) = await AtConfirm();
        using (c)
        {
            Assert.Equal(Screen.Confirm, c.Screen);
            Assert.False(c.CanErase);
            c.SetTyped("stick 0c41");
            Assert.False(c.CanErase);
            c.SetTyped("Stick");
            Assert.False(c.CanErase);
            c.SetTyped("Stick 0C41");
            Assert.True(c.CanErase);
        }
    }

    [Fact]
    public async Task Erase_with_wrong_name_does_nothing()
    {
        var (c, r) = await AtConfirm();
        using (c)
        {
            c.SetTyped("Nope");
            await c.EraseAsync();
            Assert.Equal(Screen.Confirm, c.Screen);
            Assert.DoesNotContain(r.Calls, x => x[0] == "write");
        }
    }

    [Fact]
    public async Task Changed_drive_is_refused_before_writing()
    {
        var calls = 0;
        var (c, r) = await AtConfirm(_ =>
        {
            calls++;
            return calls == 1
                ? new[] { FakeRunner.Disk("2", "Stick", true) }
                : new[] { FakeRunner.Disk("2", "Another stick", true) };
        });
        using (c)
        {
            c.SetTyped("Stick 0C41");
            await c.EraseAsync();
            Assert.Equal(Screen.ChooseDrive, c.Screen);
            Assert.Equal(Controller.DriveChangedText, c.Notice);
            Assert.DoesNotContain(r.Calls, x => x[0] == "write");
        }
    }

    [Fact]
    public async Task Drive_no_longer_ok_is_refused()
    {
        var calls = 0;
        var (c, r) = await AtConfirm(_ =>
        {
            calls++;
            return calls == 1
                ? new[] { FakeRunner.Disk("2", "Stick", true) }
                : new[] { FakeRunner.Disk("2", "Stick", false) };
        });
        using (c)
        {
            c.SetTyped("Stick 0C41");
            await c.EraseAsync();
            Assert.Equal(Screen.ChooseDrive, c.Screen);
            Assert.Equal(Controller.DriveChangedText, c.Notice);
            Assert.Empty(c.Drives);
            Assert.DoesNotContain(r.Calls, x => x[0] == "write");
        }
    }

    [Fact]
    public async Task Write_arguments_and_done()
    {
        var (c, r) = await AtConfirm();
        using (c)
        {
            c.SetTyped("Stick 0C41");
            await c.EraseAsync();
            Assert.Equal(Screen.Done, c.Screen);
            Assert.Equal(new[] { "Boot from it." }, c.NextSteps);
            var w = r.Calls.Last(x => x[0] == "write");
            Assert.Equal("C:\\img.zst", w[w.ToList().IndexOf("--image") + 1]);
            Assert.Equal("abc", w[w.ToList().IndexOf("--sha256") + 1]);
            Assert.Equal("2", w[w.ToList().IndexOf("--disk") + 1]);
            Assert.Equal("Stick", w[w.ToList().IndexOf("--model") + 1]);
            Assert.Equal("16000000000", w[w.ToList().IndexOf("--size") + 1]);
            Assert.Equal("aa", w[w.ToList().IndexOf("--identity") + 1]);
            Assert.Equal("Stick 0C41", w[w.ToList().IndexOf("--confirm") + 1]);
        }
    }

    [Fact]
    public async Task Declined_prompt_says_nothing_was_written()
    {
        var (c, r) = await AtConfirm();
        using (c)
        {
            r.Declined = true;
            c.SetTyped("Stick 0C41");
            await c.EraseAsync();
            Assert.Equal(Screen.Writing, c.Screen);
            Assert.Equal("Administrator access is needed to write the drive. Nothing was written.", c.Problem!.Message);
            Assert.False(c.IsWriting);
            await c.TryAgainAsync();
            Assert.Equal(Screen.Confirm, c.Screen);
            Assert.Null(c.Problem);
        }
    }

    [Fact]
    public async Task Write_error_is_shown_and_try_again_goes_back_to_choosing()
    {
        var r = new FakeRunner
        {
            Script = a => a[0] == "fetch"
                ? new[] { Fetched, "{\"event\":\"done\"}" }
                : a[0] == "disks"
                    ? new[] { FakeRunner.Disk("2", "Stick", true) }
                    : new[] { "{\"event\":\"error\",\"code\":\"disk-gone\",\"text\":\"The drive went away.\",\"hint\":\"Nothing was written.\"}" },
        };
        using var c = Make(r);
        await c.BeginAsync();
        c.Select(c.Drives[0]);
        c.SetTyped("Stick 0C41");
        await c.EraseAsync();
        Assert.Equal(Screen.Writing, c.Screen);
        Assert.Equal("The drive went away.", c.Problem!.Message);
        await c.TryAgainAsync();
        Assert.Equal(Screen.ChooseDrive, c.Screen);
    }

    [Fact]
    public async Task Autorun_with_fake_runner()
    {
        var r = new FakeRunner
        {
            Script = a => a[0] == "fetch"
                ? new[] { Fetched, "{\"event\":\"done\"}" }
                : a[0] == "disks"
                    ? new[] { FakeRunner.Disk("0", "Internal", false), FakeRunner.Disk("testfile", "Stick", true) }
                    : new[] { "{\"event\":\"next\",\"steps\":[\"Boot from it.\"]}", "{\"event\":\"done\"}" },
        };
        var log = Path.Combine(Path.GetTempPath(), "anathema-autorun-" + Guid.NewGuid().ToString("N") + ".txt");
        try
        {
            var code = await Autorun.RunAsync(r, "C:\\cache", log);
            Assert.Equal(0, code);
            Assert.Contains("Boot from it.", File.ReadAllText(log));
            Assert.Equal("Stick 0C41", r.Calls.Last(x => x[0] == "write")[r.Calls.Last(x => x[0] == "write").ToList().IndexOf("--confirm") + 1]);
        }
        finally
        {
            File.Delete(log);
        }
    }

    [Fact]
    public async Task Autorun_fails_without_a_drive()
    {
        var r = new FakeRunner
        {
            Script = a => a[0] == "fetch" ? new[] { Fetched } : new[] { FakeRunner.Disk("0", "Internal", false) },
        };
        Assert.Equal(1, await Autorun.RunAsync(r, "C:\\cache", null));
    }

    [Fact]
    public void Autorun_request_flags()
    {
        Assert.True(Autorun.Requested(new[] { "--autorun" }, _ => null));
        Assert.True(Autorun.Requested(Array.Empty<string>(), k => k == "ANATHEMA_FLASH_AUTORUN" ? "1" : null));
        Assert.False(Autorun.Requested(Array.Empty<string>(), _ => null));
    }
}

using Anathema.Kit;
using Xunit;

namespace Anathema.Tests;

public class MacOsCopyTests
{
    private const long GB = 1_000_000_000;

    /// <summary>A helper that knows the macOS copy and records every command.</summary>
    private sealed class CopyRunner : IFlashRunner
    {
        public List<IReadOnlyList<string>> Calls { get; } = new();
        public string Info { get; set; } = "{\"event\":\"macos\",\"available\":true,\"build\":\"26C62\",\"download\":6000000000,\"drive\":15000000000}";
        public int InfoExit { get; set; }
        public string[] Copy { get; set; } =
        {
            "{\"event\":\"step\",\"id\":\"macos\",\"title\":\"x\"}",
            "{\"event\":\"progress\",\"done\":1,\"total\":2,\"unit\":\"bytes\"}",
            "{\"event\":\"macos-fetched\",\"path\":\"C:\\\\pack\",\"bytes\":2}",
        };
        public int CopyExit { get; set; }
        /// <summary>The copy's download runs until it is cancelled.</summary>
        public bool Hang { get; set; }
        public string[] Write { get; set; } = { "{\"event\":\"done\"}" };
        public Action<FlashEvent>? Seen { get; set; }

        public async Task<FlashResult> RunAsync(IReadOnlyList<string> args, Action<FlashEvent> onEvent, CancellationToken ct)
        {
            Calls.Add(args);
            switch (args[0])
            {
                case "macos-info":
                    return Play(new[] { Info }, onEvent, InfoExit);
                case "disks":
                    return Play(new[] { FakeRunner.Disk("1", "Big", true, 16 * GB), FakeRunner.Disk("2", "Small", true, 8 * GB) }, onEvent, 0);
                default:
                    if (!args.Contains("--macos"))
                    {
                        return Play(new[] { "{\"event\":\"fetched\",\"path\":\"C:\\\\img\",\"sha256\":\"ab\"}" }, onEvent, 0);
                    }
                    if (Hang)
                    {
                        var stop = new TaskCompletionSource();
                        using var reg = ct.Register(() => stop.SetResult());
                        await stop.Task;
                        return new FlashResult { ExitCode = -1, Cancelled = true };
                    }
                    return Play(Copy, onEvent, CopyExit);
            }
        }

        public Task<FlashResult> WriteAsync(IReadOnlyList<string> args, Action<FlashEvent> onEvent)
        {
            Calls.Add(args);
            return Task.FromResult(Play(Write, onEvent, 0));
        }

        private FlashResult Play(IEnumerable<string> lines, Action<FlashEvent> onEvent, int exit)
        {
            FlashEvent? error = null;
            var done = false;
            foreach (var line in lines)
            {
                if (FlashEvent.Parse(line) is not { } e)
                {
                    continue;
                }
                error = e.Kind == "error" ? e : error;
                done |= e.Kind == "done";
                onEvent(e);
                Seen?.Invoke(e);
            }
            return new FlashResult { ExitCode = error is null ? exit : 1, SawDone = done, LastError = error };
        }
    }

    private static async Task<(Controller, CopyRunner)> AtDrives(CopyRunner? runner = null)
    {
        var r = runner ?? new CopyRunner();
        var c = new Controller(r, "C:\\cache", TimeSpan.Zero);
        await c.BeginAsync();
        return (c, r);
    }

    private static Drive Big(Controller c) => c.Drives.Single(d => d.Model == "Big");

    private static Drive Small(Controller c) => c.Drives.Single(d => d.Model == "Small");

    private static async Task Erase(Controller c)
    {
        c.SetTyped("Big 0C41");
        await c.EraseAsync();
    }

    private static readonly string[] TodaysWrite =
    {
        "write", "--json", "--image", "C:\\img", "--sha256", "ab", "--disk", "1", "--model", "Big",
        "--size", "16000000000", "--identity", "aa", "--confirm", "Big 0C41",
    };

    [Fact]
    public async Task Unticked_passes_todays_arguments()
    {
        var (c, r) = await AtDrives();
        using (c)
        {
            Assert.False(c.WantsMacOs);
            Assert.NotNull(c.MacOs);
            await c.ChooseAsync(Big(c));
            await Erase(c);
            Assert.Equal(Screen.Done, c.Screen);
            Assert.Equal(new[] { "fetch", "--json", "--cache", "C:\\cache" }, r.Calls.Single(x => x[0] == "fetch"));
            Assert.Equal(TodaysWrite, r.Calls.Last());
        }
    }

    [Fact]
    public async Task Ticked_downloads_the_copy_then_writes_it()
    {
        var (c, r) = await AtDrives();
        using (c)
        {
            c.SetWantsMacOs(true);
            Assert.DoesNotContain(r.Calls, x => x.Contains("--macos"));
            await c.ChooseAsync(Big(c));
            Assert.Equal(Screen.Confirm, c.Screen);
            Assert.Equal(new[] { "fetch", "--json", "--cache", "C:\\cache", "--macos" }, r.Calls.Last());
            await Erase(c);
            Assert.Equal(TodaysWrite.Concat(new[] { "--macos", "C:\\pack" }), r.Calls.Last());
        }
    }

    [Theory]
    [InlineData("{\"event\":\"macos\",\"available\":false,\"build\":\"\",\"download\":0,\"drive\":0}", 0)]
    [InlineData("", 2)] // an older helper does not know the command
    public async Task Not_offered(string info, int exit)
    {
        var (c, _) = await AtDrives(new CopyRunner { Info = info, InfoExit = exit });
        using (c)
        {
            Assert.Null(c.MacOs);
            Assert.Null(c.Problem);
            c.SetWantsMacOs(true);
            Assert.False(c.WantsMacOs);
            Assert.Equal(2, c.Drives.Count);
        }
    }

    [Fact]
    public async Task A_small_drive_is_unusable_only_while_ticked()
    {
        var (c, r) = await AtDrives();
        using (c)
        {
            c.SetWantsMacOs(true);
            Assert.True(c.TooSmall(Small(c)));
            Assert.False(c.TooSmall(Big(c)));
            await c.ChooseAsync(Small(c));
            Assert.Equal(Screen.ChooseDrive, c.Screen);
            Assert.Null(c.CopyingFor);
            Assert.DoesNotContain(r.Calls, x => x.Contains("--macos"));
            c.SetWantsMacOs(false);
            await c.ChooseAsync(Small(c));
            Assert.Equal(Screen.Confirm, c.Screen);
        }
    }

    [Fact]
    public async Task The_new_steps_come_in_order_with_plain_titles()
    {
        var r = new CopyRunner
        {
            Write = new[] { "write", "readback", "write-macos", "readback-macos", "table" }
                .Select(id => "{\"event\":\"step\",\"id\":\"" + id + "\",\"title\":\"" + id + "\"}")
                .Append("{\"event\":\"done\"}").ToArray(),
        };
        var (c, _) = await AtDrives(r);
        using (c)
        {
            var titles = new List<string>();
            r.Seen = e => { if (e.Kind == "step") { titles.Add(c.StepTitle); } };
            c.SetWantsMacOs(true);
            await c.ChooseAsync(Big(c));
            await Erase(c);
            Assert.Equal(new[] { "Downloading macOS", "write", "readback", "Copying macOS to the drive", "Checking the copy", "Finishing the drive" }, titles);
        }
    }

    [Fact]
    public async Task The_download_can_be_cancelled_and_tried_again()
    {
        var (c, r) = await AtDrives(new CopyRunner { Hang = true });
        using (c)
        {
            c.SetWantsMacOs(true);
            var choosing = c.ChooseAsync(Big(c));
            Assert.True(c.IsCopying);
            c.CancelCopy();
            await choosing;
            Assert.Equal(Screen.ChooseDrive, c.Screen);
            Assert.Null(c.CopyingFor);
            Assert.Null(c.Problem);
            Assert.True(c.WantsMacOs);

            r.Hang = false;
            var good = r.Copy;
            r.Copy = new[] { "{\"event\":\"error\",\"code\":\"fetch\",\"text\":\"No connection.\",\"hint\":\"Try again.\"}" };
            await c.ChooseAsync(Big(c));
            Assert.Equal("No connection.", c.Problem!.Message);
            Assert.False(c.IsCopying);

            r.Copy = good;
            await c.TryAgainAsync();
            Assert.Null(c.Problem);
            Assert.Equal(Screen.Confirm, c.Screen);
        }
    }

    [Fact]
    public async Task A_failed_copy_keeps_the_helpers_words_and_can_be_written_again()
    {
        var r = new CopyRunner
        {
            Write = new[]
            {
                "{\"event\":\"step\",\"id\":\"write-macos\",\"title\":\"x\"}",
                "{\"event\":\"error\",\"code\":\"macos\",\"text\":\"The copy of macOS failed.\",\"hint\":\"The drive is still a good installer.\"}",
            },
        };
        var (c, _) = await AtDrives(r);
        using (c)
        {
            c.SetWantsMacOs(true);
            await c.ChooseAsync(Big(c));
            await Erase(c);
            Assert.True(c.CopyWriteFailed);
            Assert.Equal("The copy of macOS failed.", c.Problem!.Message);
            Assert.Equal("The drive is still a good installer.", c.Problem.Hint);
            await c.TryAgainAsync();
            Assert.Equal(Screen.ChooseDrive, c.Screen);
            Assert.Equal("", c.Notice);
            r.Write = new[] { "{\"event\":\"done\"}" };
            await c.ChooseAsync(Big(c));
            await Erase(c);
            Assert.Equal(Screen.Done, c.Screen);
            Assert.False(c.CopyWriteFailed);
            Assert.Equal("C:\\pack", r.Calls.Last().Last());
            Assert.Single(r.Calls, x => x.Count == 5 && x[4] == "--macos");
        }
    }

    /// <summary>Only the code "macos" says the drive is still a good installer, whichever step it came after.</summary>
    [Theory]
    [InlineData("macos-table", true)]
    [InlineData("io", true)]
    [InlineData("disk-gone", false)]
    public async Task Other_codes_during_the_copy_do_not_call_the_drive_good(string code, bool wrote)
    {
        var r = new CopyRunner
        {
            Write = new[]
            {
                "{\"event\":\"step\",\"id\":\"table\",\"title\":\"x\"}",
                "{\"event\":\"error\",\"code\":\"" + code + "\",\"text\":\"No.\",\"hint\":\"Again.\",\"wrote\":" + (wrote ? "true" : "false") + "}",
            },
        };
        var (c, _) = await AtDrives(r);
        using (c)
        {
            c.SetWantsMacOs(true);
            await c.ChooseAsync(Big(c));
            await Erase(c);
            Assert.False(c.CopyWriteFailed);
            await c.TryAgainAsync();
            // said only when the helper says something was written
            Assert.Equal(wrote, c.Notice.Contains("is incomplete"));
        }
    }

    [Fact]
    public async Task A_refused_pack_is_downloaded_again()
    {
        var r = new CopyRunner { Write = new[] { "{\"event\":\"error\",\"code\":\"macos-pack\",\"text\":\"Bad.\",\"hint\":\"Again.\"}" } };
        var (c, _) = await AtDrives(r);
        using (c)
        {
            c.SetWantsMacOs(true);
            await c.ChooseAsync(Big(c));
            await Erase(c);
            await c.TryAgainAsync();
            await c.ChooseAsync(Big(c));
            Assert.Equal(2, r.Calls.Count(x => x[0] == "fetch" && x.Contains("--macos")));
        }
    }

    [Fact]
    public void Sizes_and_resumed_estimates()
    {
        Assert.Equal("16 GB", Format.SoldSize(8_100_000_000));
        Assert.Equal("16 GB", Format.SoldSize(15_500_000_000));
        Assert.Equal("32 GB", Format.SoldSize(15_600_000_000));
        Assert.Equal("6 GB", Format.RoundBytes(6_400_000_000));
        // half was there already: 60 s for a quarter means 60 s for the last quarter
        Assert.Contains("about a minute", Format.ProgressLine(3 * GB, 4 * GB, TimeSpan.FromSeconds(60), 2 * GB));
    }
}

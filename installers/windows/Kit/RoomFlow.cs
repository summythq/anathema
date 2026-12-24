using System.Globalization;

namespace Anathema.Kit;

public enum RoomStage
{
    /// <summary>"Make room for macOS": Make room, or Not now.</summary>
    Offer,
    Looking,
    /// <summary>The drive as it is and how much to free, or why it can't be done.</summary>
    Choose,
    /// <summary>Before and after, the backup tick, the typed words.</summary>
    Plan,
    /// <summary>Windows works. Nothing cancels it.</summary>
    Working,
    Done,
}

/// <summary>
/// "Make room for macOS", after the drive is written. The app only asks and shows: <c>anathema-flash room</c> decides
/// what is allowed and Windows does the work.
/// </summary>
public sealed class RoomFlow
{
    public const string LookDeclinedText = "Administrator access is needed to look at your drive. Nothing was changed.";
    public const string MakeDeclinedText = "Administrator access is needed to make room. Nothing was changed.";
    private const long Gb = 1_000_000_000;

    private readonly IFlashRunner _runner;
    private readonly Action _raise;

    public RoomFlow(IFlashRunner runner, Action raise)
    {
        _runner = runner;
        _raise = raise;
    }

    public RoomStage Stage { get; private set; } = RoomStage.Offer;
    public Problem? Problem { get; private set; }
    public RoomInfo? Room { get; private set; }
    public long Bytes { get; private set; }
    public bool Backup { get; private set; }
    public bool RecoveryKey { get; private set; }
    public string Typed { get; private set; } = "";
    public long Freed { get; private set; }
    /// <summary>Done without anything being changed: the room was there.</summary>
    public bool Already { get; private set; }
    public string StepTitle { get; private set; } = "";
    public IReadOnlyList<string> NextSteps { get; private set; } = Array.Empty<string>();
    public string Details { get; private set; } = "";

    public bool IsLooking => Stage == RoomStage.Looking && Problem is null;
    public bool IsWorking => Stage == RoomStage.Working && Problem is null;

    public bool CanMake =>
        Stage == RoomStage.Plan && Room is { Ok: true } r && Problem is null or { Declined: true } && Backup && (!r.BitLocker || RecoveryKey) &&
        string.Equals(Typed.Trim(), r.Confirm, StringComparison.OrdinalIgnoreCase);

    public async Task LookAsync()
    {
        if (IsLooking || IsWorking || Stage == RoomStage.Done)
        {
            return;
        }
        Stage = RoomStage.Looking;
        Problem = null;
        Room = null;
        Already = false;
        _raise();

        var args = new[] { "room", "list", "--json" };
        var (result, rooms) = await ListAsync(e => _runner.RunAsync(args, e, CancellationToken.None)).ConfigureAwait(false);
        // without rights Windows says little or nothing: ask for them and look again
        var needsAdmin = result.LastError?.Code == "room-look" || (result.Success && (rooms.Count == 0 || rooms[0].Reason == "needs-admin"));
        if (needsAdmin)
        {
            (result, rooms) = await ListAsync(e => _runner.WriteAsync(args, e)).ConfigureAwait(false);
        }

        if (result.Declined)
        {
            Problem = new Problem { Message = LookDeclinedText, Declined = true };
        }
        else if (!result.Success)
        {
            Problem = FromResult(result, "Windows couldn't look at the drive.", "Nothing was changed. Try again.");
        }
        else
        {
            // the helper puts the volume Windows runs from first; another one is never taken in its place
            Room = rooms.FirstOrDefault();
            if (Room is null)
            {
                Problem = new Problem { Message = "There is no Windows drive here that can be made smaller.", Hint = "Nothing was changed. You can still use the USB drive to put macOS on another drive or another PC." };
            }
            else if (Room.Reason == "already")
            {
                Stage = RoomStage.Done;
                Already = true;
                Freed = Room.Free;
                NextSteps = Room.Steps;
            }
            else
            {
                Stage = RoomStage.Choose;
                Bytes = Room.Suggest;
            }
        }
        _raise();
    }

    private static async Task<(FlashResult, List<RoomInfo>)> ListAsync(Func<Action<FlashEvent>, Task<FlashResult>> run)
    {
        var rooms = new List<RoomInfo>();
        var result = await run(e =>
        {
            if (e.Room is { } r)
            {
                lock (rooms)
                {
                    rooms.Add(r);
                }
            }
        }).ConfigureAwait(false);
        lock (rooms)
        {
            return (result, new List<RoomInfo>(rooms));
        }
    }

    /// <summary>Whole GB, inside what was offered.</summary>
    public void SetBytes(long bytes)
    {
        if (Stage != RoomStage.Choose || Room is not { Ok: true } r)
        {
            return;
        }
        var want = Math.Clamp((bytes + Gb / 2) / Gb * Gb, r.Least, r.Most);
        if (want != Bytes)
        {
            Bytes = want;
            _raise();
        }
    }

    public void Continue()
    {
        if (Stage != RoomStage.Choose || Room is not { Ok: true })
        {
            return;
        }
        Stage = RoomStage.Plan;
        Backup = false;
        RecoveryKey = false;
        Typed = "";
        Problem = null;
        _raise();
    }

    public void Back()
    {
        if (Stage != RoomStage.Plan)
        {
            return;
        }
        Stage = RoomStage.Choose;
        Problem = null;
        _raise();
    }

    public void SetBackup(bool on) => Set(() => Backup = on);
    public void SetRecoveryKey(bool on) => Set(() => RecoveryKey = on);
    public void SetTyped(string text) => Set(() => Typed = text ?? "");

    private void Set(Action change)
    {
        if (Stage != RoomStage.Plan)
        {
            return;
        }
        change();
        _raise();
    }

    public async Task MakeAsync()
    {
        if (!CanMake || Room is not { } room)
        {
            return;
        }
        Stage = RoomStage.Working;
        Problem = null;
        StepTitle = "";
        NextSteps = Array.Empty<string>();
        Freed = 0;
        _raise();

        var args = new List<string>
        {
            "room", "make", "--json",
            "--disk", room.Disk.ToString(CultureInfo.InvariantCulture),
            "--volume", room.Volume,
            "--bytes", Bytes.ToString(CultureInfo.InvariantCulture),
            "--confirm", room.Confirm,
            "--have-backup",
        };
        if (RecoveryKey)
        {
            args.Add("--have-recovery-key");
        }
        var notes = new List<string>();
        var r = await _runner.WriteAsync(args, e =>
        {
            switch (e.Kind)
            {
                case "step":
                    StepTitle = e.Title;
                    break;
                case "log":
                    notes.Add(e.Text);
                    break;
                case "room-made":
                    Freed = e.Freed;
                    break;
                case "next":
                    NextSteps = e.Steps;
                    break;
            }
            _raise();
        }).ConfigureAwait(false);

        if (r.Success && r.SawDone && Freed > 0)
        {
            Stage = RoomStage.Done;
        }
        else if (r.Declined)
        {
            Stage = RoomStage.Plan;
            Problem = new Problem { Message = MakeDeclinedText, Declined = true };
        }
        else
        {
            // silence is not success, and not proof that nothing happened
            Problem = FromResult(r, "Anathema stopped before it finished.",
                "Restart the PC. If Windows asks to check the drive, let it. Then look again before you install macOS.", notes);
        }
        _raise();
    }

    /// <summary>"Try again": a declined prompt goes back to the plan, anything else looks at the drive anew.</summary>
    public async Task TryAgainAsync()
    {
        if (Problem is not { } p)
        {
            return;
        }
        if (p.Declined && Stage == RoomStage.Plan)
        {
            Problem = null;
            _raise();
            return;
        }
        Stage = RoomStage.Offer;
        await LookAsync().ConfigureAwait(false);
    }

    private static Problem FromResult(FlashResult r, string message, string hint, IEnumerable<string>? notes = null)
    {
        var details = new List<string> { "Anathema " + typeof(RoomFlow).Assembly.GetName().Version?.ToString(3) + ", " + Environment.OSVersion.VersionString };
        details.AddRange(notes ?? Array.Empty<string>());
        if (r.LastError is { } e)
        {
            message = e.Text;
            hint = e.Hint;
            details.Add("Code: " + e.Code);
            details.Add(e.Details);
        }
        else if (r.StartError is not null)
        {
            message = "Windows couldn't start this step.";
            hint = "Nothing was changed. Restart the PC and try again.";
            details.Add(r.StartError);
        }
        details.Add("Exit code: " + r.ExitCode);
        details.Add(r.StderrTail);
        return new Problem { Message = message, Hint = hint, Wrote = r.LastError?.Wrote ?? false, Details = string.Join("\n", details.Where(l => l.Length > 0)) };
    }
}

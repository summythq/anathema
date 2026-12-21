using System.Diagnostics;
using System.Text;

namespace Anathema.Kit;

public enum Screen
{
    Welcome,
    Fetching,
    ChooseDrive,
    Confirm,
    Writing,
    Done,
}

/// <summary>Why something stopped, in plain words, plus the technical text for Details.</summary>
public sealed class Problem
{
    public string Message { get; init; } = "";
    public string Hint { get; init; } = "";
    public string Details { get; init; } = "";
    public bool Declined { get; init; }
}

/// <summary>
/// The flow: Welcome, Getting the installer, Choose a USB drive, Confirm the erase, Writing, Done.
/// No UI types here. Views read the properties and listen to <see cref="Changed"/>, which can fire on any thread.
/// </summary>
public sealed class Controller : IDisposable
{
    public const string DriveChangedText = "That drive changed. Pick it again.";

    private readonly IFlashRunner? _runner;
    private readonly string _cacheDir;
    private readonly TimeSpan _refresh;
    private readonly object _gate = new();
    private readonly Stopwatch _stepClock = new();
    private CancellationTokenSource? _cts;
    private Timer? _timer;
    private int _refreshing;
    private string _imagePath = "";
    private string _imageSha = "";
    private readonly List<string> _notes = new();

    /// <param name="runner">Null when the helper program is missing.</param>
    /// <param name="refreshInterval">How often the drive list updates by itself. Zero turns it off.</param>
    public Controller(IFlashRunner? runner, string cacheDir, TimeSpan? refreshInterval = null)
    {
        _runner = runner;
        _cacheDir = cacheDir;
        _refresh = refreshInterval ?? TimeSpan.FromSeconds(2);
    }

    public event Action? Changed;

    public bool HelperMissing => _runner is null;
    public Screen Screen { get; private set; } = Screen.Welcome;
    public Problem? Problem { get; private set; }
    /// <summary>A calm one line message on the Choose screen (for example "That drive changed. Pick it again.").</summary>
    public string Notice { get; private set; } = "";
    public string StepId { get; private set; } = "";
    public string StepTitle { get; private set; } = "";
    public long ProgressDone { get; private set; }
    public long ProgressTotal { get; private set; }
    public IReadOnlyList<Drive> Drives { get; private set; } = Array.Empty<Drive>();
    /// <summary>Plugged in, but they look like another drive: shown, never to be picked.</summary>
    public IReadOnlyList<Drive> Alike { get; private set; } = Array.Empty<Drive>();
    public bool DriveListLoaded { get; private set; }
    public Drive? Selected { get; private set; }
    public string Typed { get; private set; } = "";
    public IReadOnlyList<string> NextSteps { get; private set; } = Array.Empty<string>();
    public string FetchedVersion { get; private set; } = "";
    public bool Cancelling { get; private set; }
    public bool Checking { get; private set; }

    public IReadOnlyList<string> Notes
    {
        get
        {
            lock (_gate)
            {
                return _notes.ToArray();
            }
        }
    }

    public int ProgressPercent => Format.Percent(ProgressDone, ProgressTotal);
    public string ProgressLine => Format.ProgressLine(ProgressDone, ProgressTotal, _stepClock.Elapsed);

    /// <summary>The window must not close: the drive is half written.</summary>
    public bool IsWriting => Screen == Screen.Writing && Problem is null;
    public bool IsFetching => Screen == Screen.Fetching && Problem is null;
    public bool CanErase => Screen == Screen.Confirm && Selected is not null && !Checking && NameMatch.Matches(Selected, Typed);

    private void Raise() => Changed?.Invoke();

    private void ResetProgress()
    {
        StepId = "";
        StepTitle = "";
        ProgressDone = 0;
        ProgressTotal = 0;
        _stepClock.Restart();
        lock (_gate)
        {
            _notes.Clear();
        }
    }

    private void OnProgressEvent(FlashEvent e)
    {
        switch (e.Kind)
        {
            case "step":
                StepId = e.Id;
                StepTitle = e.Title;
                ProgressDone = 0;
                ProgressTotal = 0;
                _stepClock.Restart();
                break;
            case "progress":
                ProgressDone = e.Done;
                ProgressTotal = e.Total;
                break;
            case "log":
            case "warn":
                lock (_gate)
                {
                    if (_notes.Count < 500)
                    {
                        _notes.Add(e.Text);
                    }
                }
                break;
            case "next":
                NextSteps = e.Steps;
                break;
        }
        Raise();
    }

    // Welcome, then getting the installer

    /// <summary>Welcome: Begin. Completes when the installer is ready (and the Choose screen is up) or it failed.</summary>
    public async Task BeginAsync()
    {
        if (_runner is null)
        {
            return;
        }
        if (Screen == Screen.Fetching && Problem is null)
        {
            return;
        }
        if (Screen != Screen.Welcome && Screen != Screen.Fetching)
        {
            return;
        }

        Problem = null;
        Cancelling = false;
        Screen = Screen.Fetching;
        ResetProgress();
        _imagePath = "";
        _imageSha = "";
        var cts = new CancellationTokenSource();
        _cts = cts;
        Raise();

        string path = "", sha = "", version = "";
        FlashResult r;
        try
        {
            r = await _runner.RunAsync(
                new[] { "fetch", "--json", "--cache", _cacheDir },
                e =>
                {
                    if (e.Kind == "fetched")
                    {
                        path = e.Path;
                        sha = e.Sha256;
                        version = e.Version;
                    }
                    OnProgressEvent(e);
                },
                cts.Token).ConfigureAwait(false);
        }
        finally
        {
            cts.Dispose();
            _cts = null;
        }

        if (r.Cancelled)
        {
            Cancelling = false;
            Screen = Screen.Welcome;
            Raise();
            return;
        }
        if (r.Success && path.Length > 0 && sha.Length > 0)
        {
            _imagePath = path;
            _imageSha = sha;
            FetchedVersion = version;
            Notice = "";
            DriveListLoaded = false;
            Drives = Array.Empty<Drive>();
            Alike = Array.Empty<Drive>();
            Screen = Screen.ChooseDrive;
            Raise();
            StartTimer();
            await RefreshDrivesAsync().ConfigureAwait(false);
            return;
        }
        Problem = r.Success ? FromResult(r, "The installer did not arrive.") : FromResult(r, null);
        Raise();
    }

    /// <summary>Cancel while getting the installer. The download resumes next time.</summary>
    public void CancelFetch()
    {
        if (!IsFetching)
        {
            return;
        }
        Cancelling = true;
        Raise();
        try
        {
            _cts?.Cancel();
        }
        catch (ObjectDisposedException)
        {
        }
    }

    // Choose a USB drive

    private void StartTimer()
    {
        StopTimer();
        if (_refresh <= TimeSpan.Zero)
        {
            return;
        }
        _timer = new Timer(_ => { _ = RefreshDrivesAsync(); }, null, _refresh, _refresh);
    }

    private void StopTimer()
    {
        var t = _timer;
        _timer = null;
        t?.Dispose();
    }

    /// <summary>Looks for drives again ("Look again" and the 2 second timer). Only drives with ok true are kept.</summary>
    public async Task RefreshDrivesAsync()
    {
        if (_runner is null || Screen != Screen.ChooseDrive)
        {
            return;
        }
        if (Interlocked.Exchange(ref _refreshing, 1) == 1)
        {
            return;
        }
        try
        {
            var events = new List<FlashEvent>();
            var r = await _runner.RunAsync(
                new[] { "disks", "--json" },
                e => { lock (events) { events.Add(e); } },
                CancellationToken.None).ConfigureAwait(false);
            if (Screen != Screen.ChooseDrive)
            {
                return;
            }
            if (r.Success)
            {
                List<FlashEvent> copy;
                lock (events)
                {
                    copy = new List<FlashEvent>(events);
                }
                var drives = DriveList.From(copy);
                var alike = DriveList.AlikeFrom(copy);
                var changed = !DriveListLoaded || DriveList.Signature(drives) != DriveList.Signature(Drives)
                    || DriveList.Signature(alike) != DriveList.Signature(Alike);
                Drives = drives;
                Alike = alike;
                DriveListLoaded = true;
                if (Notice == "Could not look for drives. Try Look again.")
                {
                    Notice = "";
                    changed = true;
                }
                if (changed)
                {
                    Raise();
                }
            }
            else
            {
                DriveListLoaded = true;
                Notice = "Could not look for drives. Try Look again.";
                Raise();
            }
        }
        catch (Exception)
        {
            // the next refresh tries again
        }
        finally
        {
            Interlocked.Exchange(ref _refreshing, 0);
        }
    }

    public void Select(Drive drive)
    {
        if (Screen != Screen.ChooseDrive || !drive.Ok)
        {
            return;
        }
        StopTimer();
        Selected = drive;
        Typed = "";
        Notice = "";
        Screen = Screen.Confirm;
        Raise();
    }

    // Confirm the erase

    public void SetTyped(string text)
    {
        if (Screen != Screen.Confirm)
        {
            return;
        }
        Typed = text ?? "";
        Raise();
    }

    public void BackToChoose()
    {
        if (Screen != Screen.Confirm)
        {
            return;
        }
        Selected = null;
        Typed = "";
        Notice = "";
        Screen = Screen.ChooseDrive;
        Raise();
        StartTimer();
        _ = RefreshDrivesAsync();
    }

    /// <summary>
    /// "Erase and write". Looks at the drives once more, then writes. Completes at Done or at a failure shown on the
    /// Writing screen.
    /// </summary>
    public async Task EraseAsync()
    {
        if (_runner is null || !CanErase || Selected is null)
        {
            return;
        }
        var picked = Selected;

        Checking = true;
        Raise();
        var events = new List<FlashEvent>();
        FlashResult look;
        try
        {
            look = await _runner.RunAsync(
                new[] { "disks", "--json" },
                e => { lock (events) { events.Add(e); } },
                CancellationToken.None).ConfigureAwait(false);
        }
        finally
        {
            Checking = false;
        }

        if (!look.Success)
        {
            Notice = "Could not check the drive. Try again.";
            Selected = null;
            Typed = "";
            Screen = Screen.ChooseDrive;
            Raise();
            StartTimer();
            return;
        }
        List<Drive> fresh;
        lock (events)
        {
            fresh = DriveList.From(events);
        }
        if (!DriveList.StillThere(picked, fresh))
        {
            Drives = fresh;
            DriveListLoaded = true;
            Selected = null;
            Typed = "";
            Notice = DriveChangedText;
            Screen = Screen.ChooseDrive;
            Raise();
            StartTimer();
            return;
        }

        Problem = null;
        NextSteps = Array.Empty<string>();
        Screen = Screen.Writing;
        ResetProgress();
        Raise();

        var args = new List<string>
        {
            "write", "--json",
            "--image", _imagePath,
            "--sha256", _imageSha,
            "--disk", picked.Id,
            "--model", picked.Model,
            "--size", picked.Size.ToString(System.Globalization.CultureInfo.InvariantCulture),
            "--identity", picked.Identity,
            "--confirm", picked.Confirm,
        };
        var r = await _runner.WriteAsync(args, OnProgressEvent).ConfigureAwait(false);

        if (r.Success && r.SawDone)
        {
            if (NextSteps.Count == 0)
            {
                NextSteps = FallbackSteps;
            }
            Screen = Screen.Done;
            Raise();
            return;
        }
        Problem = r.Declined
            ? new Problem { Message = ElevatedWriter.DeclinedText, Declined = true }
            : FromResult(r, r.Success ? "The drive was not confirmed as written." : null);
        Raise();
    }

    /// <summary>"Try again" after a failure on the Getting or Writing screen.</summary>
    public async Task TryAgainAsync()
    {
        var p = Problem;
        if (p is null)
        {
            return;
        }
        if (Screen == Screen.Fetching)
        {
            await BeginAsync().ConfigureAwait(false);
            return;
        }
        if (Screen == Screen.Writing)
        {
            Problem = null;
            if (p.Declined && Selected is not null)
            {
                Screen = Screen.Confirm;
                Raise();
                return;
            }
            Selected = null;
            Typed = "";
            Notice = "If writing had started, the drive may be incomplete. Unplug it, plug it back in and pick it again.";
            Screen = Screen.ChooseDrive;
            Raise();
            StartTimer();
            await RefreshDrivesAsync().ConfigureAwait(false);
        }
    }

    public static readonly IReadOnlyList<string> FallbackSteps = new[]
    {
        "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.",
        "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the USB drive.",
    };

    private static Problem FromResult(FlashResult r, string? fallbackMessage)
    {
        var details = new StringBuilder();
        string message;
        string hint;
        if (r.StartError is not null)
        {
            message = r.StartError;
            hint = "Download the installer again.";
        }
        else if (r.LastError is { } e)
        {
            message = e.Text.Length > 0 ? e.Text : "Something went wrong.";
            hint = e.Hint;
            details.AppendLine("Code: " + e.Code);
            details.AppendLine(e.Text);
            if (e.Hint.Length > 0)
            {
                details.AppendLine(e.Hint);
            }
        }
        else
        {
            message = fallbackMessage ?? "It stopped before it finished.";
            hint = "Try again. It picks up where it stopped.";
        }
        details.AppendLine("Exit code: " + r.ExitCode);
        if (r.StderrTail.Length > 0)
        {
            details.AppendLine(r.StderrTail);
        }
        return new Problem { Message = message, Hint = hint, Details = details.ToString().TrimEnd() };
    }

    public void Dispose()
    {
        StopTimer();
        try
        {
            _cts?.Cancel();
        }
        catch (ObjectDisposedException)
        {
        }
    }
}

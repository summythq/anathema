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
    /// <summary>"Make room for macOS", optional, between the written drive and Done.</summary>
    Room,
    Done,
}

/// <summary>Why something stopped, in plain words, plus the technical text for Details.</summary>
public sealed class Problem
{
    public string Message { get; init; } = "";
    public string Hint { get; init; } = "";
    public string Details { get; init; } = "";
    public bool Declined { get; init; }
    public bool Wrote { get; init; }
}

/// <summary>What <c>macos-info</c> said the copy of macOS needs, in bytes: its download and the smallest drive.</summary>
public sealed record MacOsInfo(long Download, long Drive);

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
    private string _macPath = "";
    private bool _askedMacOs;
    private long _stepFrom = -1;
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

    /// <summary>After a written drive, offer to make room on this PC. Off for the auto mode.</summary>
    public bool OfferRoom { get; init; }
    /// <summary>Set while <see cref="Screen"/> is Room.</summary>
    public RoomFlow? Room { get; private set; }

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

    /// <summary>Null when the copy of macOS is not offered (also by a helper too old to know it).</summary>
    public MacOsInfo? MacOs { get; private set; }
    public bool WantsMacOs { get; private set; }
    /// <summary>The chosen drive, while its copy downloads or after that failed. The screen stays ChooseDrive.</summary>
    public Drive? CopyingFor { get; private set; }
    public bool IsCopying => CopyingFor is not null && Problem is null;
    /// <summary>The write stopped after the installer itself was written and checked.</summary>
    public bool CopyWriteFailed { get; private set; }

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
    public string ProgressLine => Format.ProgressLine(ProgressDone, ProgressTotal, _stepClock.Elapsed, Math.Max(0, _stepFrom));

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
        _stepFrom = -1;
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
                // the steps of the macOS copy have the app's own titles
                StepTitle = e.Id switch
                {
                    "macos" => "Downloading macOS",
                    "write-macos" => "Copying macOS to the drive",
                    "readback-macos" => "Checking the copy",
                    "table" => "Finishing the drive",
                    _ => e.Title,
                };
                ProgressDone = 0;
                ProgressTotal = 0;
                _stepFrom = -1;
                _stepClock.Restart();
                break;
            case "progress":
                if (_stepFrom < 0)
                {
                    _stepFrom = e.Done;
                }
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
        _macPath = "";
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
            await AskMacOsAsync().ConfigureAwait(false);
            Screen = Screen.ChooseDrive;
            Raise();
            StartTimer();
            await RefreshDrivesAsync().ConfigureAwait(false);
            return;
        }
        Problem = r.Success ? FromResult(r, "The installer didn’t download completely. Nothing was written.") : FromResult(r, null);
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

    // The copy of macOS

    /// <summary>Asked once, without network. A helper that does not know the command fails: not offered.</summary>
    private async Task AskMacOsAsync()
    {
        if (_askedMacOs || _runner is null)
        {
            return;
        }
        _askedMacOs = true;
        FlashEvent? info = null;
        var r = await _runner.RunAsync(
            new[] { "macos-info", "--json" },
            e => { if (e.Kind == "macos") { info = e; } },
            CancellationToken.None).ConfigureAwait(false);
        MacOs = r.Success && info is { Available: true } ? new MacOsInfo(info.Download, info.DriveBytes) : null;
    }

    public void SetWantsMacOs(bool on)
    {
        if (Screen != Screen.ChooseDrive || CopyingFor is not null)
        {
            return;
        }
        WantsMacOs = on && MacOs is not null;
        Raise();
    }

    /// <summary>The copy is wanted and this drive cannot hold it.</summary>
    public bool TooSmall(Drive drive) => WantsMacOs && MacOs is { } m && drive.Size < m.Drive;

    /// <summary>A drive was chosen: on to Confirm, downloading the copy first when it is wanted and not here yet.</summary>
    public async Task ChooseAsync(Drive drive)
    {
        if (WantsMacOs && _macPath.Length == 0)
        {
            await FetchCopyAsync(drive).ConfigureAwait(false);
            return;
        }
        Select(drive);
    }

    /// <summary>Also "Try again": the helper carries on with the download by itself.</summary>
    private async Task FetchCopyAsync(Drive drive)
    {
        if (_runner is null || Screen != Screen.ChooseDrive || !drive.Ok || TooSmall(drive) || _cts is not null)
        {
            return;
        }
        StopTimer();
        CopyingFor = drive;
        Problem = null;
        Cancelling = false;
        Notice = "";
        ResetProgress();
        var cts = new CancellationTokenSource();
        _cts = cts;
        Raise();

        var macPath = "";
        FlashResult r;
        try
        {
            r = await _runner.RunAsync(
                new[] { "fetch", "--json", "--cache", _cacheDir, "--macos" },
                e =>
                {
                    if (e.Kind == "fetched" && e.Path.Length > 0 && e.Sha256.Length > 0)
                    {
                        _imagePath = e.Path;
                        _imageSha = e.Sha256;
                    }
                    else if (e.Kind == "macos-fetched")
                    {
                        macPath = e.Path;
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
            LeaveCopy();
            return;
        }
        if (r.Success && macPath.Length > 0)
        {
            _macPath = macPath;
            CopyingFor = null;
            Select(drive);
            return;
        }
        Problem = FromResult(r, r.Success ? "macOS didn’t download completely. Nothing was written." : null);
        Raise();
    }

    /// <summary>Stops the download (it resumes next time), or puts away its failure: back to the drives.</summary>
    public void CancelCopy()
    {
        if (CopyingFor is null)
        {
            return;
        }
        if (_cts is null)
        {
            LeaveCopy();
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

    private void LeaveCopy()
    {
        CopyingFor = null;
        Problem = null;
        Cancelling = false;
        Raise();
        StartTimer();
        _ = RefreshDrivesAsync();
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
                if (Notice == "Couldn’t look for drives. Nothing was written. Choose Look again.")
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
                Notice = "Couldn’t look for drives. Nothing was written. Choose Look again.";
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
        if (Screen != Screen.ChooseDrive || !drive.Ok || CopyingFor is not null || TooSmall(drive) ||
            (WantsMacOs && _macPath.Length == 0))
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
            Notice = "Couldn’t check the drive. Nothing was written. Pick it again.";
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
        CopyWriteFailed = false;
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
        if (WantsMacOs)
        {
            args.Add("--macos");
            args.Add(_macPath);
        }
        var r = await _runner.WriteAsync(args, OnProgressEvent).ConfigureAwait(false);

        if (r.Success && r.SawDone)
        {
            if (NextSteps.Count == 0)
            {
                NextSteps = FallbackSteps;
            }
            if (OfferRoom)
            {
                Room = new RoomFlow(_runner, Raise);
                Screen = Screen.Room;
            }
            else
            {
                Screen = Screen.Done;
            }
            Raise();
            return;
        }
        // the installer is already good then: the helper says so, and nothing here may say otherwise
        // `macos` only: after `macos-table` the drive is not a good installer
        CopyWriteFailed = !r.Declined && r.LastError?.Code == "macos";
        if (r.LastError?.Code == "macos-pack")
        {
            _macPath = "";
        }
        Problem = r.Declined
            ? new Problem { Message = ElevatedWriter.DeclinedText, Declined = true }
            : FromResult(r, r.Success ? "The drive was not confirmed as written." : null, Notes,
                // it ended without saying why: the drive was cleared when the write step was announced
                StepId is "write" or "readback" or "write-macos" or "readback-macos" or "table" ? "The drive is incomplete and will not start a PC. Your other drives were not touched. Unplug it, plug it back in and write it again. If it keeps happening, copy the details and ask in the Anathema Discord." : "Nothing was written to any drive. Try again. If it keeps happening, copy the details and ask in the Anathema Discord.",
                (Selected is { } d ? ", " + d.Model + " " + d.Size + " bytes" : "") + (StepId.Length > 0 ? ", step: " + StepId : ""));
        Raise();
    }

    /// <summary>
    /// "Make room for macOS" from the first screen, for someone who has the USB drive already: a refusal can ask for a
    /// restart, and making the drive again would be no way back.
    /// </summary>
    public void OpenRoom()
    {
        if (!OfferRoom || _runner is null || Screen != Screen.Welcome)
        {
            return;
        }
        Room = new RoomFlow(_runner, Raise);
        Screen = Screen.Room;
        Raise();
    }

    /// <summary>"Not now", or "Close" on a screen of making room that is over: back to where it was opened.</summary>
    public void LeaveRoom()
    {
        if (Screen != Screen.Room || Room is { IsWorking: true } or { IsLooking: true })
        {
            return;
        }
        Room = null;
        // without a written drive it was opened from the first screen
        Screen = Selected is null ? Screen.Welcome : Screen.Done;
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
        if (Screen == Screen.ChooseDrive && CopyingFor is { } drive)
        {
            await FetchCopyAsync(drive).ConfigureAwait(false);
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
            Notice = CopyWriteFailed || !p.Wrote ? "" : "The drive is incomplete and will not start a PC. Unplug it, plug it back in and pick it again.";
            Screen = Screen.ChooseDrive;
            Raise();
            StartTimer();
            await RefreshDrivesAsync().ConfigureAwait(false);
        }
    }

    public static readonly IReadOnlyList<string> FallbackSteps = new[]
    {
        "If the PC you want to put Anathema on has Windows, save its BitLocker recovery key first: Windows can ask for it later.",
        "Turn Secure Boot off in that PC's setup screen (BIOS), then restart the PC with the USB drive plugged in.",
        "Open the boot menu while it starts (usually F12, F11, F10, Esc or Del) and choose the USB drive.",
        "Follow the steps on screen. The installer sets up macOS on that PC.",
    };

    /// <param name="notes">What the helper logged, such as where the read back differed: part of what a person sends.</param>
    private static Problem FromResult(FlashResult r, string? fallbackMessage, IReadOnlyList<string>? notes = null, string? stopped = null, string what = "")
    {
        var details = new StringBuilder();
        // what a person sends starts with what it ran on
        var version = typeof(Controller).Assembly.GetName().Version?.ToString(3) ?? "";
        details.AppendLine("Anathema " + version + ", " + Environment.OSVersion.VersionString + what);
        foreach (var note in notes ?? Array.Empty<string>())
        {
            details.AppendLine(note);
        }
        string message;
        string hint;
        var wrote = false;
        if (r.StartError is not null)
        {
            // these are the app's own words about why the helper did not start
            message = r.StartError;
            hint = r.StartError.Contains("missing", StringComparison.Ordinal) ? "Download the installer again."
                : r.StartError.Contains("name has characters", StringComparison.Ordinal) ? "Rename the drive in File Explorer, then pick it again."
                : "Restart Windows and try again.";
        }
        else if (r.LastError is { } e)
        {
            message = e.Text.Length > 0 ? e.Text : "Anathema stopped before it finished.";
            hint = e.Hint;
            wrote = e.Wrote;
            details.AppendLine("Code: " + e.Code);
            if (e.Details.Length > 0)
            {
                details.AppendLine(e.Details);
            }
            details.AppendLine(e.Text);
            if (e.Hint.Length > 0)
            {
                details.AppendLine(e.Hint);
            }
        }
        else
        {
            message = fallbackMessage ?? "Anathema stopped before it finished.";
            hint = stopped ?? "Try again. It picks up where it stopped.";
        }
        details.AppendLine("Exit code: " + r.ExitCode);
        if (r.StderrTail.Length > 0)
        {
            details.AppendLine(r.StderrTail);
        }
        return new Problem { Message = message, Hint = hint, Wrote = wrote, Details = details.ToString().TrimEnd() };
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

using System.Text.RegularExpressions;

namespace Anathema;

/// Every sentence the app says, in one table (DESIGN.md sections 6 and 7), so it can be translated later without
/// touching layout. Apostrophes are typographic. The separator in compound lines is two spaces, a slash, two spaces.
internal static class Texts
{
    internal const string Separator = "  /  ";
    internal const string Ellipsis = "…";

    // welcome
    internal const string WelcomeLead = "Make an installer USB.";
    internal const string WelcomeBody = "Anathema checks your PC, downloads macOS 27.3 from Apple and builds a USB drive you can start up from.";
    internal const string BeforeYouBegin = "Before you begin";
    internal static readonly string[] BeforeItems = [
        "A 32 GB or larger USB drive. Back it up first. Writing erases it.",
        "WSL 2 with a Linux distribution. We’ll check this PC before the build.",
        "A fast connection and room to build. The download is about 19 GB.",
    ];
    internal static readonly string[] BeforeItemsNative = [
        BeforeItems[0],
        "Windows 10 or 11, 64-bit. Everything the build needs comes with the installer.",
        BeforeItems[2],
    ];
    internal const string EarlyResearch = "Early research software. Graphics acceleration, Wi-Fi and sound are limited. Some PCs won’t boot.";
    internal const string CoreMissing = "A part of this app is missing. Download the installer again.";
    internal const string OpenDownloadPage = "Open the download page";
    internal const string KnownLimitations = "Known limitations";
    internal const string ProjectFaq = "Project FAQ";
    internal const string UsbDrives = "USB drives";
    internal const string VersionLabel = "Version";
    internal const string BuiltInVersion = "Built into this installer · macOS 27.3 (26C62)";
    internal static string CoreDownloading(string version) => $"Downloading version {version}…";
    internal static string CoreDownloaded(long percent) => $"{percent}% downloaded";
    internal const string LicensesTitle = "Licenses";
    internal const string LicensesBody = "Anathema and the open source software it includes.";
    internal const string LimitationsTitle = "What does not work yet";
    internal static readonly string[] LimitationsFallback = [
        "The desktop uses software rendering, so graphics are slow.",
        "Wi-Fi, Bluetooth and sound do not work on most PCs.",
        "Most Ethernet adapters are untested.",
        "Spotlight has no search window and speech is silent.",
        "Apple Account services do not work.",
    ];
    internal const string LimitationsWarning = "Use a test account and keep personal data off this system. The loader is unsigned, and some macOS protections are incomplete.";

    // read-only drive list
    internal const string BackToSteps = "Back to steps";
    internal const string UsbDrivesHeadline = "Your USB drives.";
    internal const string UsbDrivesIntro = "This is a read-only list. You’ll choose the destination after the installer is ready.";

    // check
    internal const string ReadingHardware = "Reading this PC’s hardware…";
    internal const string FewSeconds = "This takes a few seconds.";
    internal const string ThisPc = "This PC";
    internal const string BuildForAnotherPc = "I’m building the USB drive for another PC.";
    internal const string CheckingWsl = "Checking WSL 2 and free space…";
    internal const string WslUnavailable = "The build needs a working WSL 2 Linux installation.";
    internal const string HowToSetUpWsl = "How to set up WSL 2";
    internal const string StillReviewLicense = "You can still review the license.";
    internal const string BlockedTitle = "This PC can’t run macOS 27 yet.";
    internal const string BlockedBody = "The processor or the firmware isn’t supported. You can still build the USB drive here for another PC.";
    internal const string Rescan = "Rescan";
    internal const string AddMyHardware = "Add my hardware";
    internal const string AddHardwareBody = "Open a GitHub issue draft with the board, CPU, device names and PCI IDs shown here. You can edit the draft before posting it publicly.";
    internal const string AddHardwareNote = "GitHub receives the draft text when you open the link. Nothing else is sent, and nothing is posted until you post it on GitHub.";
    internal const string OpenDraft = "Open draft";
    internal const string Cancel = "Cancel";
    internal const string NoPartsMessage = "We couldn’t read this PC’s hardware.";
    internal const string NoPartsNext = "Try again, or build for another PC.";
    internal const string BuildForAnotherPcLink = "Build for another PC";

    // license
    internal const string LicenseLoading = "Getting Apple’s license…";
    internal const string LicenseLead = "Read Apple’s terms before continuing. Choose Agree only if you accept them.";
    internal const string LicenseAfter = "The download starts after you set up your local account.";
    internal const string LicenseBoxName = "Apple software license";

    // account
    internal const string AccountTitle = "Choose a login for the installed Mac.";
    internal const string AccountSub = "Keep it separate from your Apple Account and use a password you don’t use anywhere else.";
    internal const string UserName = "User name";
    internal const string UserNamePlaceholder = "e.g. alex";
    internal const string Password = "Password";
    internal const string RepeatPassword = "Repeat password";
    internal const string UserProblem = "Start with a letter. Use up to 31 letters, numbers or underscores.";
    internal const string PasswordShort = "Use at least 4 characters.";
    internal const string PasswordMismatch = "The two passwords don’t match.";
    internal const string PasswordStays = "Your password stays on this PC. It is never saved or logged.";
    internal const string CheckingSpace = "Checking free space…";
    internal static string SpaceEnough(string free, string need) => $"Windows has {free} free. The finished image needs about {need}.";
    internal static string SpaceWsl(string free, string need) =>
        $"The macOS download and the build stay in WSL, which has {free} free and needs about {need}.";
    internal static string NativeReady(int clang, int jobs) =>
        $"Ready to build on this PC with the bundled compiler (Clang {clang}), {jobs} programs at a time.";
    internal static string NativeSpace(string need, string drive, string free) =>
        $"The build uses {need} on {drive}, which has {free} free.";
    internal const string SpaceNativeReady = "A finished build is already on this PC, so it is reused.";
    internal const string SpaceWslReady = "A finished build is already in WSL, so it is reused.";
    internal const string CheckSpaceAgain = "Check space again";

    // build
    internal const string GettingReady = "Getting ready…";
    internal const string BuildKeepAwake = "Keep this PC awake and plugged in. You can cancel and carry on later. Nothing is written to your USB drive during this step.";
    internal const string BuildBigDownload = "The first download is about 19 GB. This can take a while.";
    internal static string InstallerReady(long? bytes) => bytes is long b ? "Installer ready" + Separator + Rules.GB(b) : "Installer ready";
    internal const string BuildNext = "Next, choose the USB drive to write it to.";
    internal const string BuildCancelled = "Build cancelled. What was downloaded is kept. Enter your password again to carry on.";
    internal const string BackToAccount = "Back to account";
    internal const string Stopping = "Stopping…";
    internal const string Working = "Working…";
    internal const string Estimating = "Estimating the time…";
    internal const string StopBuildingTitle = "Stop building?";
    internal const string StopBuildingBody = "What was downloaded and finished is kept, so you can carry on later.";
    internal const string KeepBuilding = "Keep building";
    internal const string StopBuild = "Stop build";
    internal const string DownloadAndBuildProgress = "Download and build progress";
    internal const string WriteProgress = "Write progress";

    // choose a drive
    internal static string ChooseDriveLead(long? bytes) =>
        $"Choose the USB drive for the {(bytes is long b ? Rules.GB(b) + " " : "")}installer. Only removable drives of 32 GB or more can be chosen. Nothing is erased until you confirm.";
    internal const string LookingForDrives = "Looking for USB drives…";
    internal const string DrivesHidden = "This PC’s own drives are hidden. The list updates when you plug a drive in or take it out.";
    internal const string ShowInternal = "Show internal drives (advanced)";
    internal const string NoDrives = "No USB drives found. Plug in a USB drive of 32 GB or more. This list updates by itself, or choose Rescan.";
    internal const string Select = "Select";
    internal const string Selected = "Selected";
    internal const string Unavailable = "Unavailable";
    internal const string Eligible = "Eligible";
    internal const string NoVolumes = "No volumes";
    internal const string InternalWord = "Internal";

    // confirm
    internal const string EraseNotice = "Warning. This erases the selected drive completely. Everything on it will be lost.";
    internal const string InternalWarning = "This is a drive inside a computer, not a USB drive. Check that it is the right one.";
    internal static string OnItNow(IReadOnlyList<string> volumes) =>
        volumes.Count == 0 ? "On it now: nothing we can read." : "On it now: " + string.Join(", ", volumes) + ".";
    internal const string EraseTick = "Writing erases the drive I choose. All files, other systems and partitions on it will be permanently lost. I have a backup.";
    internal static string EraseType(string name, string size) => $"Type {name} to confirm you want to erase this {size} drive.";
    internal const string ExactDriveName = "Exact drive name";
    internal const string TypeExactly = "Type it exactly, including capitals and spaces.";
    internal const string AdminPrompt = "Windows will ask you to approve administrator access.";
    internal const string CantCancel = "You can’t cancel once writing starts.";
    internal const string EraseAndWrite = "Erase and write";

    // write
    internal const string WaitingAdmin = "Waiting for administrator access…";
    internal const string WaitingAdminBody = "Windows asks for your approval so the USB drive can be written. Only the write is given that access.";
    internal const string WriteNotice = "Keep the USB drive connected and the PC awake until checking finishes. You can’t cancel a write once it has started.";
    internal const string WriteIncomplete = "If writing had started, the drive may be incomplete. Unplug it, plug it back in and confirm again before trying again.";
    internal const string KeepWritingTitle = "The USB drive is still being written";
    internal const string KeepWritingBody = "Closing now would leave it half written, and it won’t start up. Keep this window open until it finishes.";
    internal const string KeepWriting = "Keep writing";

    // done
    internal static string DoneState(string name) => $"{name} is written and checked.";
    internal static string DoneSub(string? user) =>
        "You can unplug it now. Use your PC’s boot menu to start from it." + (user is { Length: > 0 } ? $" Your login on the new system is “{user}”." : "");
    internal const string NotTestedBooting = "The drive was checked, but we haven’t tested booting on your hardware yet.";
    internal const string MakeReport = "Make a report";
    internal const string MakingReport = "Making the report…";
    internal const string ShowInExplorer = "Show in Explorer";
    internal const string InstallationGuide = "Installation guide";
    internal const string Finish = "Finish";

    // update banner
    internal const string UpdateAvailable = "A new version of Anathema is available.";
    internal const string UpdateWorking = "Updating… Anathema will restart.";
    internal const string UpdateFellBack = "We couldn’t install the update here, so the download page is open in your browser.";
    internal const string Update = "Update";
    internal const string Later = "Later";

    // shared
    internal const string Close = "Close";
    internal const string CopyDetails = "Copy details";
    internal const string Back = "Back";
    internal const string Next = "Next";
    internal const string Begin = "Begin";
    internal const string Agree = "Agree";
    internal const string DownloadAndBuild = "Download & build";
    internal const string ChooseUsbDrive = "Choose a USB drive";
    internal const string OsName = "Windows";
    internal const string WindowTitle = "Anathema USB Installer";

    internal static readonly string[] Names = [
        "Welcome", "Check this PC", "License", "Account", "Download & build",
        "Choose a USB drive", "Confirm", "Write & verify", "Done"
    ];
    internal static readonly string[] Headlines = [
        "macOS 27, on a PC.", "Will it run here?", "Apple’s terms.", "Choose a login.",
        "Building the installer.", "Choose a USB drive.", "This erases it.", "Writing the USB drive.", "Ready to boot."
    ];

    /// Used when the core sends no `next` event (DESIGN.md 7.5).
    internal static string[] NextSteps(bool storageUnsupported) => [
        "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.",
        storageUnsupported
            ? "Switch the SATA mode to AHCI. This PC’s storage controller isn’t supported in its current mode."
            : "SATA mode: AHCI. Intel RAID mode works as it is.",
        "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the USB drive.",
        "If it fails: plug the USB drive back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.",
        "The install onto the internal drive happens from the booted USB drive, not in this app.",
    ];

    // 7.3 reasons a drive is unavailable
    internal const string ReasonNotRemovable = "This isn’t a removable USB drive.";
    internal const string ReasonCannotWrite = "Windows can’t write to this drive right now. It may be read-only or still starting up.";
    internal const string ReasonCannotIdentify = "Windows can’t identify this drive reliably.";
    internal const string ReasonSectorSize = "This drive uses a sector size the installer can’t write.";
    internal const string ReasonTooSmall = "Use a drive of 32 GB or larger.";
    internal const string ReasonImageTooBig = "The installer is larger than this drive.";

    // 7.4 space and environment problems
    internal static string SpaceShort(string need, string free) => $"The build needs {need} free. You have {free}.";
    internal static string WindowsProfileShort(string need, string free) =>
        $"The finished image needs about {need} in your Windows profile. You have {free}.";
    internal static string WslFreeShort(string need) => $"The Linux workspace needs at least {need} free before starting.";
    internal static string WslHostShort(string drive, string free, string need) =>
        $"Your WSL drive ({drive}) has {free} free. Allow at least {need} there before starting.";
    internal const string BusyShort = "Anathema is already building in WSL. Finish or cancel that build before starting another.";
    internal static string NativeSpaceShort(string need, string free) =>
        $"The build needs {need} free on this PC. You have {free}.";
    internal const string NativeBusyShort = "Anathema is already building on this PC.";
    internal const string NativeNotReady = "The bundled compiler can’t run on this PC.";

    internal static string VerdictSpoken(string status) => status switch {
        "supported" => "works", "partial" => "partly works", "unsupported" => "not supported yet", _ => "untested"
    };
}

internal enum ErrorAction { TryAgain, ChooseAnother, GoBack, CheckAgain }

/// An error as the user sees it: a plain message, what to do, one button. The raw text sits under Details.
internal sealed record UserFailure(string Code, string Message, string Todo, ErrorAction Action, string Details)
{
    internal string ActionLabel => Action switch {
        ErrorAction.TryAgain => "Try again", ErrorAction.ChooseAnother => "Choose another USB drive",
        ErrorAction.CheckAgain => "Check again", _ => "Go back"
    };
}

/// A failed core, bridge or writer step. The raw text is kept for Details and never shown as body text.
internal class CoreFailure(string code, string text, string hint = "", int? exit = null, string stderr = "", bool incomplete = false)
    : InvalidOperationException(text.Length > 0 ? text : code)
{
    internal string Code { get; } = code;
    internal string CoreText { get; } = text;
    internal string Hint { get; } = hint;
    internal int? ExitCode { get; } = exit;
    internal string StderrTail { get; } = stderr;
    /// The step ended without the facts the app needs, for example a hardware check that returned no parts.
    internal bool Incomplete { get; } = incomplete;
}

internal static class Failures
{
    private static readonly UserFailure Fallback = new("", "Something went wrong.",
        "Try again. If it keeps happening, copy the details below and ask on the Anathema Discord.", ErrorAction.TryAgain, "");

    /// Every error code, in one table (DESIGN.md 7.1).
    private static readonly Dictionary<string,(string Message, string Todo, ErrorAction Action)> Table = new() {
        ["core"] = ("That version couldn’t be downloaded.",
            "Check your connection and try again, or go back to Welcome and choose the built-in version.", ErrorAction.TryAgain),
        ["license"] = ("Apple’s license couldn’t be checked.", "Check your internet connection, then try again.", ErrorAction.TryAgain),
        ["network"] = ("You appear to be offline.", "Connect to the internet, then try again.", ErrorAction.TryAgain),
        ["timeout"] = ("This step is taking too long.", "Check your connection, then try again.", ErrorAction.TryAgain),
        ["space"] = ("There isn’t enough free space.", "Free up some space, then come back to this step.", ErrorAction.GoBack),
        ["assets"] = ("This app is missing some files it needs.", "Download the installer again.", ErrorAction.GoBack),
        ["fetch"] = ("macOS couldn’t be downloaded from Apple.",
            "Check your internet connection, then try again. What was already downloaded is kept.", ErrorAction.TryAgain),
        ["args"] = ("The app asked for something it couldn’t do.",
            "Try again. If it keeps happening, download the installer again.", ErrorAction.TryAgain),
        ["platform"] = ("This PC can’t do this step.", "Go back and check your choices.", ErrorAction.GoBack),
        ["confirm"] = ("The safety check didn’t pass, so nothing was written.", "Go back and confirm the USB drive again.", ErrorAction.GoBack),
        ["disk"] = ("That drive couldn’t be used.", "Choose another USB drive.", ErrorAction.ChooseAnother),
        ["system-disk"] = ("That is the drive this PC runs from.", "Choose another USB drive. Nothing was written.", ErrorAction.ChooseAnother),
        ["fixed-disk"] = ("That drive is built into a computer, not a removable USB drive.",
            "Choose another USB drive. Nothing was written.", ErrorAction.ChooseAnother),
        ["too-small"] = ("That USB drive is too small.", "Choose a drive of 32 GB or more. Nothing was written.", ErrorAction.ChooseAnother),
        ["drive-gone"] = ("The USB drive was removed or changed.", "Nothing was written. Choose the drive again.", ErrorAction.ChooseAnother),
        ["admin"] = ("Administrator access is needed to write the USB drive.",
            "Nothing was written. Try again and approve the prompt when Windows asks.", ErrorAction.TryAgain),
        ["wsl"] = ("WSL 2 isn’t ready.", "Install WSL 2 and a Linux distribution, then check again.", ErrorAction.CheckAgain),
        ["native"] = ("This PC isn’t ready to build.", "Check the free space and try again.", ErrorAction.CheckAgain),
        ["failed"] = ("It stopped before it finished.", "Try again. It picks up where it stopped.", ErrorAction.TryAgain),
    };

    internal static bool Known(string code) => Table.ContainsKey(code);

    internal static UserFailure For(string? code, string text = "", string hint = "", int? exit = null, string stderr = "")
    {
        // The Windows helper uses its own generic codes. They mean "it stopped".
        if (code is "windows" or "write") code = "failed";
        var entry = code != null && Table.TryGetValue(code, out var found)
            ? (found.Message, found.Todo, found.Action) : (Fallback.Message, Fallback.Todo, Fallback.Action);
        var lines = new List<string>();
        if (!string.IsNullOrEmpty(code)) lines.Add("Code: " + code);
        if (text.Length > 0) lines.Add(text);
        if (hint.Length > 0) lines.Add(hint);
        if (exit is int e) lines.Add("Exit code: " + e);
        var tail = stderr.Trim();
        if (tail.Length > 0) lines.Add(tail);
        return new UserFailure(code ?? "", entry.Item1, entry.Item2, entry.Item3, string.Join("\n", lines));
    }

    /// Turns anything thrown by a step into the error panel. `context` is the code to use when nothing better is known.
    internal static UserFailure From(Exception e, string? context = null)
    {
        switch (e) {
            case CoreFailure core:
                return For(Known(core.Code) || core.Code is "windows" or "write" ? core.Code : context ?? core.Code,
                    core.CoreText, core.Hint, core.ExitCode, core.StderrTail);
            case TimeoutException:
                return For("timeout", e.Message);
            case FileNotFoundException or DirectoryNotFoundException:
                return For("assets", e.Message);
            default:
                return For(context, e.Message);
        }
    }
}

/// Plain names for the core's step ids. Unknown ids show `Working…`, never the core's own text (DESIGN.md 7.2).
internal static class StepNames
{
    private static readonly Dictionary<string,string> Names = new() {
        ["catalog"] = "Looking for macOS on Apple’s servers…",
        ["license"] = "Checking Apple’s license…",
        ["download"] = "Downloading macOS from Apple…",
        ["checksum"] = "Checking the download…",
        ["source"] = "Checking the saved download…",
        ["seal"] = "Checking the finished image…",
        ["extract"] = "Unpacking macOS…",
        ["aot"] = "Preparing macOS for this PC…",
        ["root"] = "Putting the system together…",
        ["apfs"] = "Writing the macOS volume…",
        ["kernel"] = "Preparing the startup files…",
        ["esp"] = "Setting up the boot partition…",
        ["validate"] = "Checking the installer…",
        ["write"] = "Writing the USB drive…",
        ["verify"] = "Reading the USB drive back…",
    };

    internal static string Title(string id) => Names.TryGetValue(id, out var title) ? title : Texts.Working;

    /// During the build the core writes and reads back an image file, not the USB drive, with the same ids.
    internal static string Title(string id, bool imageOnly) => (imageOnly, id) switch {
        (true, "write") => "Saving the installer image…",
        (true, "verify") => "Checking the installer image…",
        _ => Title(id),
    };
}

/// A rough time-left guess from a moving average of how fast the current step is going.
internal sealed class Eta
{
    internal const double WarmUp = 10, Window = 30;
    private double? start;
    /// Snapshots only: a fixed estimate, because ten seconds of real data are not there.
    internal string? Fixed;
    private readonly List<(double t, double f)> samples = [];

    internal void Reset() { start = null; samples.Clear(); }

    internal void Add(double fraction, double t)
    {
        start ??= t;
        samples.Add((t, fraction));
        samples.RemoveAll(s => t - s.t > Window);
    }

    /// "about N minutes left", or null until there are ten seconds of data and the guess is sensible.
    internal string? Text(double t)
    {
        if (Fixed != null) return Fixed;
        if (start is not double s || t - s < WarmUp || samples.Count < 2) return null;
        var first = samples[0]; var last = samples[^1];
        if (last.t - first.t <= 1 || last.f <= first.f || last.f >= 1) return null;
        double seconds = (1 - last.f) / ((last.f - first.f) / (last.t - first.t));
        if (!double.IsFinite(seconds) || seconds <= 0) return null;
        int minutes = Math.Max(1, (int)Math.Round(seconds / 60));
        return minutes == 1 ? "about 1 minute left" : $"about {minutes} minutes left";
    }
}

/// What a long command has shown so far: its steps, the latest progress and the raw notes for Details.
internal sealed class Activity
{
    internal readonly List<(string Id, string Title, bool Done)> Steps = [];
    internal (long Done, long Total, string Unit)? Progress;
    internal readonly List<string> Notes = [];
    internal readonly Eta Estimate = new();
    /// Set on the build page, where write and verify refer to the image file.
    internal bool ImageOnly;

    internal string? CurrentTitle => Steps.Count > 0 ? Steps[^1].Title : null;

    internal void Apply(string kind, string id, string text, long done, long total, string unit, double now)
    {
        switch (kind) {
            case "step":
                for (int i = 0; i < Steps.Count; i++) Steps[i] = Steps[i] with { Done = true };
                Steps.Add((id, StepNames.Title(id, ImageOnly), false));
                Progress = null;
                Estimate.Reset();
                break;
            case "progress":
                Progress = (done, total, unit);
                if (total > 0) Estimate.Add(Math.Min(1.0, (double)done / total), now);
                break;
            case "log" or "warn":
                if (text.Length > 0 && !Notes.Contains(text)) {
                    Notes.Add(text);
                    if (Notes.Count > 60) Notes.RemoveAt(0);
                }
                break;
        }
    }

    internal void Finish() { for (int i = 0; i < Steps.Count; i++) Steps[i] = Steps[i] with { Done = true }; }

    internal double? Fraction => Progress is { Total: > 0 } p ? Math.Min(1.0, (double)p.Done / p.Total) : null;

    internal string? ProgressText => Progress is { } p ? p.Unit switch {
        "bytes" => $"{Rules.GB(p.Done)} of {Rules.GB(p.Total)}",
        "binaries" => $"{p.Done:N0} of {p.Total:N0} programs",
        "files" => $"{p.Done:N0} of {p.Total:N0} files",
        _ => $"{p.Done:N0} of {p.Total:N0} {p.Unit}"
    } : null;

    /// `{done} of {total}  /  {percent}%  /  about {n} minutes left`, dropping the parts that are unknown.
    internal string ProgressLine(double now, bool estimate = true)
    {
        var parts = new List<string>();
        if (ProgressText is { } t) parts.Add(t);
        if (Fraction is double f) {
            parts.Add($"{Math.Floor(f * 100):0}%");
            if (estimate) parts.Add(Estimate.Text(now) ?? Texts.Estimating);
        }
        return string.Join(Texts.Separator, parts);
    }
}

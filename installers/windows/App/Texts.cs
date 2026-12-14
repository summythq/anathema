namespace Anathema;

/// Wording from apps/shared/CONTRACT.md, same as the macOS installer.
static class Texts
{
    public const string Welcome = "Anathema boots macOS 27 on a regular PC. This app downloads macOS from Apple, builds an installer stick and writes it. It is early research software.";
    public const string FaqUrl = "https://github.com/summythq/anathema/blob/main/FAQ.md";
    public const string EraseTick = "Writing ERASES the disk I choose. Everything on it (files, other systems, and all its partitions) is permanently lost. I have a backup.";
    public const string EraseWarning = "Warning: this erases the selected disk completely. Everything on it is lost.";
    public static string EraseType(string name, string size) => $"Type {name} to confirm that {name} ({size}) will be erased:";
    public const string AdminNeeded = "Administrator access is needed to write the stick";
    public const string WriteCannotCancel = "The write cannot be cancelled once it has started.";
    public const string CancelledResumes = "Cancelled. Running it again resumes where it stopped.";
    public const string AccountIntro = "The installed PC never logs in by itself. Choose the name and password you will use at its login window.";
    public const string PasswordNote = "The password stays in this app's memory while the stick is built. It is never saved or logged.";
    public const string BuildIntro = "Downloading macOS from Apple and building the stick. This takes a while and needs about 40 GB.";
    public const string BuildKeepAwake = "You can leave this running. Keep this PC awake while it works.";
    public const string BuildDone = "The stick is built. Next you choose where to write it.";
    public const string StickIntro = "Choose the USB stick to write. Only removable disks of 32 GB or more are listed. The disk this PC runs from is never listed.";
    public const string WriteDone = "The stick is written and checked. You can unplug it once you have read the next steps.";
    public const string LicenseIntro = "Apple's license for macOS. Read it, then press Agree if you accept it.";
    public const string UpdateBanner = "A new version of Anathema is available.";
    public const long MinStick = 30_500_000_000;
    public const long RequiredFree = 40_000_000_000;

    public static string Size(long bytes)
    {
        double gb = bytes / 1e9;
        return gb >= 100 ? $"{gb:0} GB" : gb >= 1 ? $"{gb:0.#} GB" : $"{bytes / 1e6:0} MB";
    }

    public static string[] NextSteps(bool storageUnsupported) => new[]
    {
        "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.",
        storageUnsupported
            ? "Switch the SATA mode to AHCI. This PC's storage controller is not supported in its current mode."
            : "SATA mode: AHCI. Intel RAID mode works as it is.",
        "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the stick.",
        "If it fails: plug the stick back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.",
        "The install onto the internal disk happens from the booted stick, not in this app.",
    };
}

import Foundation

/// Every sentence the app says, in one table (apps/shared/DESIGN.md and FLASHER.md). Apostrophes are typographic.
/// Separator in compound lines is two spaces, a slash, two spaces.
public enum Texts {
    public static let windowTitle = "Anathema USB Installer"
    public static let separator = "  /  "
    public static let ellipsis = "\u{2026}"

    // MARK: steps

    public static let stepNames = ["Welcome", "Get the installer", "Choose a USB drive", "Confirm", "Write & verify", "Done"]
    public static let headlines = ["macOS 27, on a PC.", "Getting the installer.", "Choose a USB drive.", "This erases it.",
                                   "Writing the USB drive.", "Ready to boot."]

    // MARK: welcome

    public static let welcomeLead = "Make an installer USB."
    public static let welcomeBody = "This puts the Anathema installer on a USB drive. Start another PC from that drive and it downloads and sets up macOS there. Writing erases everything on the drive."
    public static let beforeYouBegin = "Before you begin"
    public static let beforeItems = [
        "A USB drive of 2 GB or bigger. Back it up first. Writing erases it.",
        "An administrator account. macOS asks for your password once, when the drive is written.",
        "An internet connection. The installer is about 150 MB.",
    ]
    public static let earlyResearch = "Early research software. Graphics, Wi-Fi and sound are limited. It needs an Intel 4th to 10th generation processor. AMD Ryzen is experimental. Intel 11th generation and newer do not work yet."
    public static let helperMissing = "A part of this app is missing. Download the installer again."
    public static let openDownloadPage = "Open the download page"
    public static let begin = "Begin"

    // MARK: getting the installer

    public static let gettingReady = "Getting ready\u{2026}"
    public static let fetchPlugIn = "You can plug in your USB drive while this runs. The download picks up where it stopped if you cancel."
    public static let installerReady = "The installer is ready."
    public static let cancel = "Cancel"
    public static let tryAgain = "Try again"
    public static let driveChoice = "Choose another USB drive"

    // MARK: choose a drive

    public static let chooseLead = "Choose the USB drive for the installer. You don't need to format or partition it first. Nothing is erased until you confirm."
    public static let lookingForDrives = "Looking for USB drives\u{2026}"
    public static let noDrives = "No USB drive found. Plug one in (2 GB or bigger). If it is plugged in, try another port. It does not need to be formatted."
    public static let drivesHidden = "Drives inside this computer are never offered."
    public static let lookAgain = "Look again"
    public static let select = "Select"
    public static let driveChanged = "That drive changed. Pick it again."

    // MARK: macOS on the drive too

    public static let macTick = "Also put macOS on this drive"
    /// Ends in the words of `appleLicense`, which is a link.
    public static func macBody(download: String, drive: String) -> String {
        "Downloads about \(download) more now. The PC you install on then doesn\u{2019}t have to download macOS. Needs a drive of \(drive) or more. By adding it you agree to"
    }
    public static let appleLicense = "Apple\u{2019}s software license."
    public static let copyNote = "The download picks up where it stopped if you cancel."
    public static func macTooSmall(drive: String) -> String { "Use a drive of \(drive) or larger to hold macOS too." }
    public static func macTooSmallTodo(drive: String) -> String { "Choose a drive of \(drive) or more. Nothing was written." }
    public static let unavailable = "Unavailable"

    // MARK: confirm

    public static let eraseNotice = "This erases the whole drive. Everything on it is lost."
    public static func unreadablePartitions(_ n: Int) -> String {
        n == 1 ? "1 partition whose name we can\u{2019}t read. It may hold files."
            : "\(n) partitions whose names we can\u{2019}t read. They may hold files."
    }
    public static func onItNow(_ volumes: [String], partitions: Int = 0) -> String {
        if !volumes.isEmpty { return "On it now: " + volumes.joined(separator: ", ") + "." }
        return "On it now: " + (partitions == 0 ? "nothing we can read." : unreadablePartitions(partitions))
    }
    public static func eraseType(name: String, size: String) -> String { "Type \(name) to confirm you want to erase this \(size) drive." }
    public static let exactDriveName = "Name and end of serial number"
    public static let driveNameLabel = "Drive name and end of serial number"
    public static let typeExactly = "Type it exactly, including capitals and spaces."
    public static let adminPrompt = "macOS will ask for your password."
    public static let cantCancel = "You can\u{2019}t cancel once writing starts."
    public static let eraseAndWrite = "Erase and write"
    public static let back = "Back"

    // MARK: write

    public static let waitingAdmin = "Waiting for administrator access\u{2026}"
    public static let waitingAdminBody = "macOS asks for your approval so the USB drive can be written. Only the write is given that access."
    public static let writeNotice = "Keep the USB drive connected and the Mac awake until checking finishes. You can\u{2019}t cancel a write once it has started."
    public static let stoppedWhileWriting = "The drive is incomplete and will not start a PC. Your other drives were not touched. Unplug it, plug it back in and write it again. If it keeps happening, copy the details and ask in the Anathema Discord."
    public static let keepWritingTitle = "The USB drive is still being written"
    public static let keepWritingBody = "Closing now would leave it half written, and it won\u{2019}t start up. Keep this window open until it finishes."
    public static let keepWriting = "Keep writing"

    public static let stepTitles: [String: String] = [
        "sums": "Checking the release\u{2026}",
        "download": "Downloading the installer\u{2026}",
        "verify-image": "Checking the installer\u{2026}",
        "disks": "Looking at the USB drive\u{2026}",
        "unmount": "Getting the USB drive ready\u{2026}",
        "write": "Writing the USB drive\u{2026}",
        "readback": "Reading the USB drive back\u{2026}",
        "macos": "Downloading macOS\u{2026}",
        "write-macos": "Copying macOS to the drive\u{2026}",
        "readback-macos": "Checking the copy\u{2026}",
        "table": "Finishing the drive\u{2026}",
    ]
    public static let working = "Working\u{2026}"
    public static func stepTitle(_ id: String) -> String { stepTitles[id] ?? working }

    // MARK: done

    public static func doneState(name: String) -> String { "\(name) is written and checked." }
    public static let doneSub = "You can unplug it now. Use your PC\u{2019}s boot menu to start from it."
    public static let notTestedBooting = "The drive was checked, but we haven\u{2019}t tested booting on your hardware yet."
    public static let close = "Close"
    public static let installationGuide = "Installation guide"
    /// Used only when the helper sends no `next` event.
    public static let fallbackNextSteps = [
        "If the PC you want to put Anathema on has Windows, save its BitLocker recovery key first: Windows can ask for it later.",
        "Turn Secure Boot off in that PC's setup screen (BIOS), then restart the PC with the USB drive plugged in.",
        "Open the boot menu while it starts (usually F12, F11, F10, Esc or Del) and choose the USB drive.",
        "Follow the steps on screen. The installer sets up macOS on that PC.",
    ]

    // MARK: menus and dialogs

    public static let faqMenu = "Anathema FAQ"
    public static let licenses = "Licenses"
    public static let licensesLead = "Anathema and the open source software it includes."
    public static let rustLicenses = "The Rust packages in this app are listed with their licenses in a file inside it, THIRD_PARTY_CRATES.txt. To see it, right-click Anathema in the Finder, choose Show Package Contents, then open Contents and Resources."
    public static let licensesUnavailable = "The license texts are not available in this build."
    public static let copyDetails = "Copy details"
}

/// The few pages the app opens in the browser. All on github.com but Apple's license.
public enum InstallerLinks {
    public static let faq = URL(string: "https://github.com/summythq/anathema/blob/main/FAQ.md")!
    public static let installGuide = URL(string: "https://github.com/summythq/anathema/blob/main/docs/install.md")!
    public static let downloads = URL(string: "https://github.com/summythq/anathema/releases")!
    /// The one page not on github.com.
    public static let appleLicense = URL(string: "https://www.apple.com/legal/sla/")!
}

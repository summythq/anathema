import Foundation

/// Every sentence the app says, in one table (DESIGN.md sections 6 and 7), so it can be translated later without
/// touching layout. Apostrophes are typographic. Separator in compound lines is two spaces, a slash, two spaces.
public enum Texts {
    public static let separator = "  /  "
    public static let ellipsis = "\u{2026}"

    // MARK: welcome

    public static let welcomeLead = "Make an installer USB."
    public static let welcomeBody = "Anathema checks your PC, downloads macOS 27.3 from Apple and builds a USB drive you can start up from."
    public static let beforeYouBegin = "Before you begin"
    public static let beforeItems = [
        "A 32 GB or larger USB drive. Back it up first. Writing erases it.",
        "An administrator account. macOS asks for your password once, when the drive is written.",
        "A fast connection and room to build. The download is about 19 GB.",
        "Apple\u{2019}s command line tools, which hold the compiler. We\u{2019}ll check before the build.",
    ]
    public static let earlyResearch = "Early research software. Graphics acceleration, Wi-Fi and sound are limited. Some PCs won\u{2019}t boot."
    public static let coreMissing = "A part of this app is missing. Download the installer again."
    public static let openDownloadPage = "Open the download page"
    public static let knownLimitations = "Known limitations"
    public static let projectFAQ = "Project FAQ"
    public static let usbDrives = "USB drives"

    public static let limitationsTitle = "What does not work yet"
    public static let limitationsFallback = [
        "The desktop uses software rendering, so graphics are slow.",
        "Wi-Fi, Bluetooth and sound do not work on most PCs.",
        "Most Ethernet adapters are untested.",
        "Spotlight has no search window and speech is silent.",
        "Apple Account services do not work.",
    ]
    public static let limitationsWarning = "Use a test account and keep personal data off this system. The loader is unsigned, and some macOS protections are incomplete."

    // MARK: read-only drive list

    public static let backToSteps = "Back to steps"
    public static let usbDrivesHeadline = "Your USB drives."
    public static let usbDrivesIntro = "This is a read-only list. You\u{2019}ll choose the destination after the installer is ready."

    // MARK: check

    public static let readingHardware = "Reading this Mac\u{2019}s hardware\u{2026}"
    public static let fewSeconds = "This takes a few seconds."
    public static let thisPC = "This PC"
    public static let thisMac = "This Mac"
    public static let macCheckNotice = "This is the Mac that builds the drive. It can\u{2019}t see the PC you\u{2019}ll start from it, so nothing here says that PC will work."
    public static let buildForAnotherPC = "I\u{2019}m building the USB drive for another PC."
    public static let blockedTitle = "This PC can\u{2019}t run macOS 27 yet."
    public static let blockedBody = "The processor or the firmware isn\u{2019}t supported. You can still build the USB drive here for another PC."
    public static let rescan = "Rescan"
    public static let addMyHardware = "Add my hardware"
    public static let addHardwareBody = "Open a GitHub issue draft with the board, CPU, device names and PCI IDs shown here. You can edit the draft before posting it publicly."
    public static let addHardwareNote = "GitHub receives the draft text when you open the link. Nothing else is sent, and nothing is posted until you post it on GitHub."
    public static let openDraft = "Open draft"
    public static let cancel = "Cancel"
    public static let noPartsMessage = "We couldn\u{2019}t read this PC\u{2019}s hardware."
    public static let noPartsNext = "Try again, or build for another PC."
    public static let buildForAnotherPCLink = "Build for another PC"

    // MARK: license

    /// The build the core targets, shown until a `fetched` event says it itself (the license step ends before one).
    public static let targetBuild = "26C62"

    public static let licenseLoading = "Getting Apple\u{2019}s license\u{2026}"
    public static let licenseLead = "Read Apple\u{2019}s terms before continuing. Choose Agree only if you accept them."
    public static let licenseAfter = "The download starts after you set up your local account."
    public static let licenseBoxName = "Apple software license"

    // MARK: account

    public static let accountTitle = "Choose a login for the installed Mac."
    public static let accountSub = "Keep it separate from your Apple Account and use a password you don\u{2019}t use anywhere else."
    public static let userName = "User name"
    public static let userNamePlaceholder = "e.g. alex"
    public static let password = "Password"
    public static let repeatPassword = "Repeat password"
    public static let userProblem = "Start with a letter. Use up to 31 letters, numbers or underscores."
    public static let passwordShort = "Use at least 4 characters."
    public static let passwordMismatch = "The two passwords don\u{2019}t match."
    public static let passwordStays = "Your password stays on this Mac. It is never saved or logged."
    public static let checkingSpace = "Checking free space\u{2026}"
    public static func spaceEnough(free: String, need: String) -> String { "You have \(free) free. The build needs at least \(need) to start." }
    public static func spaceShort(free: String, need: String) -> String { "The build needs \(need) free. You have \(free)." }
    public static let spaceWhere = "The macOS download (about 19 GB) stays in Library/Caches/Anathema and the build in Library/Application Support/Anathema, both on this Mac. A full build can need about 90 GB."
    public static let compilerMissing = "Apple\u{2019}s command line tools aren\u{2019}t installed, and the build needs their compiler."
    public static let compilerHowTo = "Open Terminal, run xcode-select --install, then choose Check again."
    public static let checkAgain = "Check again"
    public static let checkSpaceAgain = "Check again"

    // MARK: build

    public static let gettingReady = "Getting ready\u{2026}"
    public static let buildKeepAwake = "Keep this Mac awake and plugged in. You can cancel and carry on later. Nothing is written to your USB drive during this step."
    public static let buildBigDownload = "The first download is about 19 GB. This can take a while."
    public static func installerReady(size: String?) -> String { size.map { "Installer ready\(separator)\($0)" } ?? "Installer ready" }
    public static let buildNext = "Next, choose the USB drive to write it to."
    public static let buildCancelled = "Build cancelled. What was downloaded is kept. Enter your password again to carry on."
    public static let backToAccount = "Back to account"
    public static let stopping = "Stopping\u{2026}"
    public static let working = "Working\u{2026}"
    public static let estimating = "Estimating the time\u{2026}"
    public static let stopBuildingTitle = "Stop building?"
    public static let stopBuildingBody = "What was downloaded and finished is kept, so you can carry on later."
    public static let keepBuilding = "Keep building"
    public static let stopBuild = "Stop build"

    // MARK: choose a drive

    public static func chooseDriveLead(size: String?) -> String {
        "Choose the USB drive for the \(size.map { $0 + " " } ?? "")installer. Only removable drives of 32 GB or more can be chosen. Nothing is erased until you confirm."
    }
    public static let lookingForDrives = "Looking for USB drives\u{2026}"
    public static let drivesHidden = "This Mac\u{2019}s own drives are hidden. The list updates when you plug a drive in or take it out."
    public static let showInternal = "Show internal drives (advanced)"
    public static let noDrives = "No USB drives found. Plug in a USB drive of 32 GB or more. This list updates by itself, or choose Rescan."
    public static let select = "Select"
    public static let selected = "Selected"
    public static let unavailable = "Unavailable"
    public static let eligible = "Eligible"
    public static let noVolumes = "No volumes"
    public static let internalWord = "Internal"

    // MARK: confirm

    public static let eraseNotice = "Warning. This erases the selected drive completely. Everything on it will be lost."
    public static let internalWarning = "This is a drive inside a computer, not a USB drive. Check that it is the right one."
    /// For a drive with partitions of which none has a readable name.
    public static func unreadablePartitions(_ n: Int) -> String {
        n == 1 ? "1 partition whose name we can\u{2019}t read. It may hold files."
            : "\(n) partitions whose names we can\u{2019}t read. They may hold files."
    }
    public static func onItNow(_ volumes: [String], partitions: Int = 0) -> String {
        if !volumes.isEmpty { return "On it now: " + volumes.joined(separator: ", ") + "." }
        return "On it now: " + (partitions == 0 ? "nothing we can read." : unreadablePartitions(partitions))
    }
    public static let eraseTick = "Writing erases the drive I choose. All files, other systems and partitions on it will be permanently lost. I have a backup."
    public static func eraseType(name: String, size: String) -> String { "Type \(name) to confirm you want to erase this \(size) drive." }
    public static let exactDriveName = "Exact drive name"
    public static let typeExactly = "Type it exactly, including capitals and spaces."
    public static let adminPrompt = "macOS will ask for your password."
    public static let cantCancel = "You can\u{2019}t cancel once writing starts."
    public static let eraseAndWrite = "Erase and write"

    // MARK: write

    public static let waitingAdmin = "Waiting for administrator access\u{2026}"
    public static let waitingAdminBody = "macOS asks for your approval so the USB drive can be written. Only the write is given that access."
    public static let writeNotice = "Keep the USB drive connected and the Mac awake until checking finishes. You can\u{2019}t cancel a write once it has started."
    public static let writeIncomplete = "If writing had started, the drive may be incomplete. Unplug it, plug it back in and confirm again before trying again."
    public static let keepWritingTitle = "The USB drive is still being written"
    public static let keepWritingBody = "Closing now would leave it half written, and it won\u{2019}t start up. Keep this window open until it finishes."
    public static let keepWriting = "Keep writing"
    /// The sentence macOS shows in its own password prompt.
    public static let authorizationPrompt = "Anathema needs to write the installer to your USB drive."

    // MARK: done

    public static func doneState(name: String) -> String { "\(name) is written and checked." }
    public static func doneSub(user: String?) -> String {
        "You can unplug it now. Use your PC\u{2019}s boot menu to start from it." + (user.map { " Your login on the new system is \u{201C}\($0)\u{201D}." } ?? "")
    }
    public static let notTestedBooting = "The drive was checked, but we haven\u{2019}t tested booting on your hardware yet."
    public static let makeReport = "Make a report"
    public static let makingReport = "Making the report\u{2026}"
    public static let showInFinder = "Show in Finder"
    public static let installationGuide = "Installation guide"
    public static let finish = "Finish"

    // MARK: updates and menus

    public static let latestVersion = "You have the latest version."
    public static let checkForUpdates = "Check for Updates\u{2026}"
    public static let faqMenu = "Anathema FAQ"
    public static let close = "Close"
    public static let licenses = "Licenses"
    public static let licensesLead = "Anathema and the open source software it includes."
    public static let licensesUnavailable = "The license texts are not available in this build."
    public static let copyDetails = "Copy details"

    // MARK: machine, and used by the mock and older callers

    public static let adminNeeded = "Administrator access is needed to write the USB drive"

    /// Used when the core sends no `next` event (DESIGN.md 7.5).
    public static func nextSteps(storageUnsupported: Bool) -> [String] {
        let sata = storageUnsupported
            ? "Switch the SATA mode to AHCI. This PC\u{2019}s storage controller isn\u{2019}t supported in its current mode."
            : "SATA mode: AHCI. Intel RAID mode works as it is."
        return [
            "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.",
            sata,
            "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the USB drive.",
            "If it fails: plug the USB drive back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.",
            "The install onto the internal drive happens from the booted USB drive, not in this app.",
        ]
    }

    /// Plain words for the part verdicts. Never colour only.
    public static func verdictLabel(_ s: CheckStatus) -> String {
        switch s {
        case .supported: return "Works"
        case .partial: return "Partly"
        case .unsupported: return "Not yet"
        case .unknown: return "Untested"
        }
    }

    public static func partTitle(_ item: String) -> String {
        switch item {
        case "cpu": return "Processor"
        case "ram": return "Memory"
        case "firmware": return "Firmware"
        case "secure-boot": return "Secure Boot"
        case "storage": return "Storage"
        case "network": return "Network"
        case "gpu": return "Graphics"
        case "audio": return "Audio"
        case "usb": return "USB"
        default: return item
        }
    }
}

/// The few pages the app opens in the browser. All on github.com.
public enum InstallerLinks {
    public static let faq = URL(string: "https://github.com/summythq/anathema/blob/main/FAQ.md")!
    public static let installGuide = URL(string: "https://github.com/summythq/anathema/blob/main/docs/install.md")!
    public static let downloads = URL(string: "https://github.com/summythq/anathema/releases")!
}

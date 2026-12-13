import Foundation

/// Wording from apps/shared/CONTRACT.md.
public enum Texts {
    public static let faqURL = URL(string: "https://github.com/summythq/anathema/blob/main/FAQ.md")!

    public static let welcome = "Anathema boots macOS 27 on a regular PC. This app downloads macOS from Apple, builds an installer stick and writes it. It is early research software."

    public static let eraseWarning = "Warning: this erases the selected disk completely. Everything on it is lost."
    public static let eraseTick = "Writing ERASES the disk I choose. Everything on it (files, other systems, and all its partitions) is permanently lost. I have a backup."
    public static func eraseType(name: String, size: String) -> String {
        "Type \(name) to confirm that \(name) (\(size)) will be erased:"
    }

    public static let adminNeeded = "Administrator access is needed to write the stick"
    public static let writeCannotCancel = "The write cannot be cancelled once it has started."
    public static let cancelledResumes = "Cancelled. Running it again resumes where it stopped."

    /// Used when the core sends no `next` event.
    public static func nextSteps(storageUnsupported: Bool) -> [String] {
        let sata = storageUnsupported
            ? "Switch the SATA mode to AHCI. This PC's storage controller is not supported in its current mode."
            : "SATA mode: AHCI. Intel RAID mode works as it is."
        return [
            "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.",
            sata,
            "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the stick.",
            "If it fails: plug the stick back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.",
            "The install onto the internal disk happens from the booted stick, not in this app.",
        ]
    }

    /// Plain words for the part verdicts. Never colour only.
    public static func verdictLabel(_ s: CheckStatus) -> String {
        switch s {
        case .supported: return "works"
        case .partial: return "partly"
        case .unsupported: return "not yet"
        case .unknown: return "unknown"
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

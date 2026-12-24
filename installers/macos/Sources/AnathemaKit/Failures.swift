import Foundation

/// The one button an error offers.
public enum ErrorAction: Equatable, Sendable {
    case tryAgain, chooseAnotherDrive, goBack
    /// After a failed write: back to the Confirm screen, so nothing is erased without a fresh confirmation.
    case confirmAgain

    public var label: String {
        switch self {
        case .tryAgain: return "Try again"
        case .chooseAnotherDrive: return "Choose another USB drive"
        case .goBack: return "Go back"
        case .confirmAgain: return "Confirm again"
        }
    }
}

/// An error as the person sees it: a plain message, what to do, one button. The raw text sits under "Details".
public struct UserFailure: Equatable, Sendable {
    public var message: String
    public var todo: String
    public var action: ErrorAction
    public var details: String

    public init(message: String, todo: String, action: ErrorAction, details: String = "") {
        self.message = message; self.todo = todo; self.action = action; self.details = details
    }

    /// For the write screen: "Try again" there would erase without asking.
    public var afterWrite: UserFailure {
        var f = self
        if f.action == .tryAgain { f.action = .confirmAgain }
        return f
    }
}

public enum FailureMessages {
    public static let fallback = (message: "Anathema stopped before it finished.",
                                  todo: "Nothing was written to any drive. Try again. If it keeps happening, copy the details and ask in the Anathema Discord.",
                                  action: ErrorAction.tryAgain)

    /// Every code `anathema-flash` sends, plus the app's own, in one table. Apostrophes are typographic.
    public static let table: [String: (message: String, todo: String, action: ErrorAction)] = [
        "fetch": ("The installer couldn\u{2019}t be downloaded.",
                  "Check your internet connection, then try again. What was already downloaded is kept.", .tryAgain),
        "release": ("The installer couldn\u{2019}t be found.", "Check your internet connection, then try again.", .tryAgain),
        "app-old": ("This app is too old for the newest installer.",
                    "Nothing was written. Get the new app from anathema.summyt.net/download and open it.", .goBack),
        "macos-other": ("This app\u{2019}s copy of macOS doesn\u{2019}t go with the installer.",
                        "Nothing was written. Get the new app from anathema.summyt.net/download, or leave the copy out.", .goBack),
        "image": ("The downloaded installer couldn\u{2019}t be read.", "Try again. It will be downloaded again if needed.", .tryAgain),
        "image-hash": ("The downloaded installer didn\u{2019}t pass its check.", "Try again. It will be downloaded again.", .tryAgain),
        "image-changed": ("The downloaded installer changed while it was being written.", "Try again.", .tryAgain),
        "disks": ("The USB drives couldn\u{2019}t be listed.",
                  "If your Mac asks whether Anathema may access files on a removable volume, choose Allow, then try again. If it doesn\u{2019}t ask, restart the Mac.", .tryAgain),
        "unmount": ("The USB drive couldn\u{2019}t be released.", "Close anything using it, then try again.", .tryAgain),
        "io": ("The USB drive couldn\u{2019}t be written.", "Try a different drive or USB port.", .chooseAnotherDrive),
        "privacy": ("macOS didn\u{2019}t let Anathema open the USB drive.",
                    "In System Settings, open Privacy & Security, then Files and Folders, and turn on Removable Volumes for Anathema. Or turn on Anathema under Full Disk Access. Then quit Anathema and open it again. The terminal app also works.", .tryAgain),
        "readback": ("What was read back from the USB drive is not what was written.",
                     "It can be the drive, the port, or another program changing it. Try again, then another USB port or drive. The details say where it differs.", .tryAgain),
        "system-disk": ("That is the drive this Mac runs from.", "Choose another USB drive. Nothing was written.", .chooseAnotherDrive),
        "internal-disk": ("That drive is built into a computer, not a removable USB drive.",
                          "Choose another USB drive. Nothing was written.", .chooseAnotherDrive),
        "too-small": ("That USB drive is too small.", "Choose a drive of 2 GB or more. Nothing was written.", .chooseAnotherDrive),
        "disk-gone": ("The USB drive was removed.", "Nothing was written. Choose the drive again.", .chooseAnotherDrive),
        "disk-changed": ("Another drive is plugged in now than the one you chose.", "Nothing was written. Leave only the drive you want to erase plugged in, then choose it again.", .chooseAnotherDrive),
        "not-alone": ("That USB drive looks the same as another drive.",
                      "Nothing was written. Leave only the drive you want to erase plugged in, then choose it again.", .chooseAnotherDrive),
        "disk-unknown": ("This Mac can\u{2019}t tell that drive apart from another one.",
                         "Nothing was written. Leave only the drive you want to erase plugged in, then choose it again.", .chooseAnotherDrive),
        "not-confirmed": ("What was typed doesn\u{2019}t match the USB drive, so nothing was written.", "Leave only the drive you want to erase plugged in, then confirm it again.", .goBack),
        "admin": ("Administrator access is needed to write the drive.", "Nothing was written. Try again and approve the prompt when macOS asks.", .tryAgain),
        "drive-changed": ("That drive changed.", "Pick it again.", .chooseAnotherDrive),
        "sector-size": ("The copy of macOS can\u{2019}t be put on that drive.",
                        "Nothing was written. Write the drive without the copy of macOS.", .goBack),
        "macos-unavailable": ("This version can\u{2019}t put macOS on the drive.", "Leave the copy out.", .goBack),
        "macos-fetch": ("macOS couldn\u{2019}t be downloaded.",
                        "Check your internet connection, then try again. What was downloaded is kept.", .tryAgain),
        "macos-space": ("There isn\u{2019}t room on this Mac to download macOS.", "Free some space and try again.", .tryAgain),
        "macos-pack": ("The downloaded copy of macOS can\u{2019}t be used.",
                       "Nothing was written. Choose the drive again to download it again, or leave the copy out.", .goBack),
        "macos": ("The copy of macOS couldn\u{2019}t be added.", "The drive is still a good installer.", .tryAgain),
        "macos-table": ("The USB drive couldn\u{2019}t be finished.",
                        "Write the drive again without the copy of macOS. If it keeps failing, use another drive.", .goBack),
        "missing-helper": ("A part of this app is missing.", "Download the installer again.", .goBack),
    ]

    public static func failure(code: String?, text: String = "", hint: String = "", details: String = "", exitCode: Int32? = nil, stderrTail: String = "") -> UserFailure {
        let entry = code.flatMap { table[$0] } ?? fallback
        var lines: [String] = []
        if let code, !code.isEmpty { lines.append("Code: \(code)") }
        if !details.isEmpty { lines.append(details) }
        if !text.isEmpty { lines.append(text) }
        if !hint.isEmpty { lines.append(hint) }
        if let exitCode { lines.append("Exit code: \(exitCode)") }
        let tail = stderrTail.trimmingCharacters(in: .whitespacesAndNewlines)
        if !tail.isEmpty { lines.append(tail) }
        // the helper's words are the same in every app; the table's are for what the app says itself
        return UserFailure(message: text.isEmpty ? entry.message : text, todo: hint.isEmpty ? entry.todo : hint, action: entry.action, details: lines.joined(separator: "\n"))
    }
}

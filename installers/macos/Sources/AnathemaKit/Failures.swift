import Foundation

/// The one button an error offers.
public enum ErrorAction: Equatable, Sendable {
    case tryAgain, chooseAnotherStick, goBack
    /// After a failed write: back to the Confirm screen, so nothing is erased without a fresh confirmation.
    case confirmAgain

    public var label: String {
        switch self {
        case .tryAgain: return "Try again"
        case .chooseAnotherStick: return "Choose another USB drive"
        case .goBack: return "Go back"
        case .confirmAgain: return "Confirm again"
        }
    }
}

/// An error as the user sees it: a plain message, what to do, one button. The raw text sits under "Details".
public struct UserFailure: Equatable, Sendable {
    public var message: String
    public var todo: String
    public var action: ErrorAction
    /// Core code, raw text, hint, exit code and the end of stderr. Shown only when the user opens Details.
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
    public static let fallback = (message: "Something went wrong.",
                                  todo: "Try again. If it keeps happening, copy the details below and ask on the Anathema Discord.",
                                  action: ErrorAction.tryAgain)

    /// Every error code the core sends, in one table (DESIGN.md 7.1). Apostrophes are typographic.
    public static let table: [String: (message: String, todo: String, action: ErrorAction)] = [
        "license": ("Apple\u{2019}s license couldn\u{2019}t be checked.", "Check your internet connection, then try again.", .tryAgain),
        "network": ("You appear to be offline.", "Connect to the internet, then try again.", .tryAgain),
        "timeout": ("This step is taking too long.", "Check your connection, then try again.", .tryAgain),
        "space": ("There isn\u{2019}t enough free space.", "Free up some space, then come back to this step.", .goBack),
        "assets": ("This app is missing some files it needs.", "Download the installer again.", .goBack),
        "rt": ("This copy of the app has parts it can\u{2019}t use.", "Download the installer again.", .goBack),
        "fetch": ("macOS couldn\u{2019}t be downloaded from Apple.",
                  "Check your internet connection, then try again. What was already downloaded is kept.", .tryAgain),
        "args": ("The app asked for something it couldn\u{2019}t do.", "Try again. If it keeps happening, download the installer again.", .tryAgain),
        "platform": ("This Mac can\u{2019}t do this step.", "Go back and check your choices.", .goBack),
        "confirm": ("The safety check didn\u{2019}t pass, so nothing was written.", "Go back and confirm the USB drive again.", .goBack),
        "disk": ("That drive couldn\u{2019}t be used.", "Choose another USB drive.", .chooseAnotherStick),
        "system-disk": ("That is the drive this Mac runs from.", "Choose another USB drive. Nothing was written.", .chooseAnotherStick),
        "fixed-disk": ("That drive is built into a computer, not a removable USB drive.", "Choose another USB drive. Nothing was written.", .chooseAnotherStick),
        "too-small": ("That USB drive is too small.", "Choose a drive of 32 GB or more. Nothing was written.", .chooseAnotherStick),
        "drive-gone": ("The USB drive was removed or changed.", "Nothing was written. Choose the drive again.", .chooseAnotherStick),
        "admin": ("Administrator access is needed to write the USB drive.",
                  "Nothing was written. Try again and approve the prompt when macOS asks.", .tryAgain),
        "verify": ("The USB drive didn\u{2019}t save the data correctly.", "Try a different drive or USB port.", .chooseAnotherStick),
        "failed": ("It stopped before it finished.", "Try again. It picks up where it stopped.", .tryAgain),
    ]

    public static func failure(code: String?, text: String = "", hint: String = "", exitCode: Int32? = nil, stderrTail: String = "") -> UserFailure {
        let entry = code.flatMap { table[$0] } ?? fallback
        var lines: [String] = []
        if let code, !code.isEmpty { lines.append("Code: \(code)") }
        if !text.isEmpty { lines.append(text) }
        if !hint.isEmpty { lines.append(hint) }
        if let exitCode { lines.append("Exit code: \(exitCode)") }
        let tail = stderrTail.trimmingCharacters(in: .whitespacesAndNewlines)
        if !tail.isEmpty { lines.append(tail) }
        return UserFailure(message: entry.message, todo: entry.todo, action: entry.action, details: lines.joined(separator: "\n"))
    }
}

extension RunSummary {
    /// Like `failure`, but turned into words for a person.
    public func userFailure(_ command: CoreCommand) -> UserFailure? {
        guard let exit, !succeeded(command), !exit.cancelled else { return nil }
        if exit.adminRefused { return FailureMessages.failure(code: "admin", exitCode: exit.code, stderrTail: exit.stderrTail) }
        if let e = lastError {
            return FailureMessages.failure(code: e.code, text: e.text, hint: e.hint, exitCode: exit.code, stderrTail: exit.stderrTail)
        }
        return FailureMessages.failure(code: nil, exitCode: exit.code, stderrTail: exit.stderrTail)
    }
}

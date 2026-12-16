import Foundation

/// The one button an error offers.
public enum ErrorAction: Equatable, Sendable {
    case tryAgain, chooseAnotherStick, goBack

    public var label: String {
        switch self {
        case .tryAgain: return "Try again"
        case .chooseAnotherStick: return "Choose another stick"
        case .goBack: return "Go back"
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
}

public enum FailureMessages {
    public static let fallback = (message: "Something went wrong.", todo: "Try again. If it keeps happening, make a report on the last screen.",
                                  action: ErrorAction.tryAgain)

    /// Every error code the core sends, in one table.
    public static let table: [String: (message: String, todo: String, action: ErrorAction)] = [
        "license": ("Apple's license could not be checked.", "Check your internet connection, then try again.", .tryAgain),
        "space": ("There is not enough free space on this Mac.", "Free up some space, then come back to this step.", .goBack),
        "assets": ("This app is missing some files it needs.", "Download the installer again.", .goBack),
        "fetch": ("macOS could not be downloaded from Apple.", "Check your internet connection, then try again.", .tryAgain),
        "args": ("The app asked for something it could not do.", "Try again. If it keeps happening, download the installer again.", .tryAgain),
        "platform": ("This Mac cannot do this step.", "Go back and check your choices.", .goBack),
        "confirm": ("The safety check did not pass, so nothing was written.", "Go back and confirm the stick again.", .goBack),
        "disk": ("That disk could not be used.", "Choose another stick.", .chooseAnotherStick),
        "system-disk": ("That is the disk this Mac runs from.", "Choose another stick. Nothing was written.", .chooseAnotherStick),
        "fixed-disk": ("That disk is built into a computer, not a removable stick.", "Choose another stick. Nothing was written.", .chooseAnotherStick),
        "too-small": ("That stick is too small.", "Choose a stick of 32 GB or more. Nothing was written.", .chooseAnotherStick),
        "admin": ("Administrator access is needed to write the stick.", "Nothing was written. Try again and enter your password when macOS asks.", .tryAgain),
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

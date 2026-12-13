import Foundation

public enum Screen: Int, CaseIterable, Sendable {
    case welcome, check, license, account, build, stick, confirm, write, done

    public var title: String {
        switch self {
        case .welcome: return "Welcome"
        case .check: return "Check this PC"
        case .license: return "License"
        case .account: return "Account"
        case .build: return "Download and build"
        case .stick: return "Choose the stick"
        case .confirm: return "Confirm"
        case .write: return "Write"
        case .done: return "Done"
        }
    }

    public var next: Screen? { Screen(rawValue: rawValue + 1) }
    public var previous: Screen? { Screen(rawValue: rawValue - 1) }
}

/// Everything the Next button depends on, so the rules can be tested without UI.
public struct FlowContext: Equatable, Sendable {
    public var checkFinished = false
    public var checkResults: [CheckResult] = []
    public var skipCheck = false
    public var licenseLoaded = false
    public var username = ""
    public var password = ""
    public var passwordAgain = ""
    public var spaceOK = false
    public var buildFinished = false
    public var selectedDisk: Disk?
    public var showFixed = false
    public var backupTicked = false
    public var typedName = ""
    public var writeFinished = false

    public init() {}

    public var accountValid: Bool {
        Safety.usernameProblem(username) == nil && Safety.passwordProblem(password, again: passwordAgain) == nil
    }
}

public enum Flow {
    /// Whether the forward button of `screen` may be used.
    public static func canAdvance(from screen: Screen, _ c: FlowContext) -> Bool {
        switch screen {
        case .welcome:
            return true
        case .check:
            if c.skipCheck { return true }
            return c.checkFinished && !Safety.checkBlocksNext(c.checkResults)
        case .license:
            return c.licenseLoaded
        case .account:
            return c.accountValid && c.spaceOK
        case .build:
            return c.buildFinished
        case .stick:
            guard let d = c.selectedDisk else { return false }
            return Safety.isEligible(d, showFixed: c.showFixed)
        case .confirm:
            guard let d = c.selectedDisk else { return false }
            return c.backupTicked && Safety.confirmationMatches(typed: c.typedName, disk: d)
        case .write:
            return c.writeFinished
        case .done:
            return false
        }
    }

    /// Only the license screen has no default button: Return must never accept it.
    /// The erase screen has none either, so Return in the name field cannot start a write.
    public static func hasDefaultButton(_ screen: Screen) -> Bool {
        screen != .license && screen != .confirm
    }

    public static func nextLabel(_ screen: Screen) -> String {
        switch screen {
        case .license: return "Agree"
        case .confirm: return "Erase and write"
        case .done: return "Finish"
        default: return "Next"
        }
    }

    /// Back is never offered once a write has started or finished.
    public static func canGoBack(from screen: Screen, running: Bool) -> Bool {
        if running { return false }
        switch screen {
        case .welcome, .write, .done: return false
        default: return true
        }
    }
}

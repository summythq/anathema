import Foundation

public struct ExitInfo: Equatable, Sendable {
    public var code: Int32
    public var stderrTail: String
    public var cancelled: Bool
    /// The elevation prompt was refused or dismissed.
    public var adminRefused: Bool

    public init(code: Int32, stderrTail: String = "", cancelled: Bool = false, adminRefused: Bool = false) {
        self.code = code; self.stderrTail = stderrTail; self.cancelled = cancelled; self.adminRefused = adminRefused
    }
}

public enum CoreOutput: Equatable, Sendable {
    case event(CoreEvent)
    case exited(ExitInfo)
}

/// A running core command. `outputs` ends right after the single `.exited` value.
public final class CoreRun: @unchecked Sendable {
    public let outputs: AsyncStream<CoreOutput>
    public let canCancel: Bool
    private let onCancel: @Sendable () -> Void

    public init(outputs: AsyncStream<CoreOutput>, canCancel: Bool, onCancel: @escaping @Sendable () -> Void) {
        self.outputs = outputs; self.canCancel = canCancel; self.onCancel = onCancel
    }

    public func cancel() {
        if canCancel { onCancel() }
    }
}

public protocol CoreBackend: AnyObject {
    var paths: AppPaths { get }
    var isMock: Bool { get }
    func start(_ command: CoreCommand, password: String?) -> CoreRun
    func freeBytes(atOrAbove path: String) -> Int64?
    func doneEspExists(out: String) -> Bool
    var assetsPath: String? { get }
}

/// What a finished command means for the user.
public struct RunSummary: Sendable {
    public private(set) var lastError: (code: String, text: String, hint: String)?
    public private(set) var exit: ExitInfo?

    public init() {}

    public mutating func add(_ output: CoreOutput) {
        switch output {
        case .event(.error(let code, let text, let hint)): lastError = (code, text, hint)
        case .event: break
        case .exited(let info): exit = info
        }
    }

    public func succeeded(_ command: CoreCommand) -> Bool {
        guard let exit else { return false }
        return !exit.cancelled && !exit.adminRefused && command.isExpected(exit: exit.code)
    }

    /// The error shown after a failure: the last `error` event, else the exit code and the end of stderr.
    public func failure(_ command: CoreCommand) -> (text: String, hint: String)? {
        guard let exit, !succeeded(command), !exit.cancelled else { return nil }
        if exit.adminRefused { return (Texts.adminNeeded, "") }
        if let e = lastError { return (e.text, e.hint) }
        let tail = exit.stderrTail.trimmingCharacters(in: .whitespacesAndNewlines)
        return ("The core stopped with exit code \(exit.code).", tail)
    }
}

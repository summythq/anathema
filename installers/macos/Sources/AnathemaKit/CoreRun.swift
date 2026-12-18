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

public protocol CoreBackend: AnyObject, Sendable {
    var paths: AppPaths { get }
    var isMock: Bool { get }
    func start(_ command: CoreCommand, password: String?) -> CoreRun
    func freeBytes(atOrAbove path: String) -> Int64?
    func doneEspExists(out: String) -> Bool
    var assetsPath: String? { get }
    /// The build compiles with Apple's clang.
    func compilerAvailable() -> Bool
    /// How big the finished installer is, for "Installer ready / 30.3 GB". Nil when it cannot be measured.
    func installerBytes(out: String) -> Int?
}

extension CoreBackend {
    public func compilerAvailable() -> Bool { true }

    /// The size of everything in the out folder, which is what gets written to the USB drive.
    public func installerBytes(out: String) -> Int? {
        guard let files = FileManager.default.enumerator(at: URL(fileURLWithPath: out), includingPropertiesForKeys: [.fileSizeKey, .isRegularFileKey]) else { return nil }
        var total = 0
        for case let url as URL in files {
            guard let v = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]), v.isRegularFile == true else { continue }
            total += v.fileSize ?? 0
        }
        return total > 0 ? total : nil
    }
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

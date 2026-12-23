import Foundation

public struct ExitInfo: Equatable, Sendable {
    public var code: Int32
    public var stderrTail: String
    /// The administrator prompt was declined or could not be shown.
    public var adminRefused = false
    public var cancelled = false

    public init(code: Int32, stderrTail: String = "", adminRefused: Bool = false, cancelled: Bool = false) {
        self.code = code; self.stderrTail = stderrTail; self.adminRefused = adminRefused; self.cancelled = cancelled
    }
}

public enum FlashOutput: Equatable, Sendable {
    case event(FlashEvent)
    case exited(ExitInfo)
}

/// A running child: its events, then how it ended.
public struct FlashRun: Sendable {
    public var outputs: AsyncStream<FlashOutput>
    public var canCancel: Bool
    public var cancel: @Sendable () -> Void

    public init(outputs: AsyncStream<FlashOutput>, canCancel: Bool, cancel: @escaping @Sendable () -> Void) {
        self.outputs = outputs; self.canCancel = canCancel; self.cancel = cancel
    }
}

/// What the controller needs from the helper, so tests can swap it.
public protocol FlashRunning: Sendable {
    func run(_ arguments: [String]) -> FlashRun
    /// `write`: it asks for the password itself (`--authopen`), and cannot be cancelled.
    func runElevated(_ arguments: [String]) -> FlashRun
}

private final class Lock<T>: @unchecked Sendable {
    private let l = NSLock()
    private var value: T
    init(_ v: T) { value = v }
    func with<R>(_ f: (inout T) -> R) -> R { l.lock(); defer { l.unlock() }; return f(&value) }
}

/// Reads complete lines as a file or pipe grows.
struct LineSplitter {
    private var pending = Data()

    mutating func feed(_ data: Data) -> [String] {
        pending.append(data)
        var lines: [String] = []
        while let nl = pending.firstIndex(of: 10) {
            lines.append(String(decoding: pending[pending.startIndex..<nl], as: UTF8.self))
            pending.removeSubrange(pending.startIndex...nl)
        }
        return lines
    }

    mutating func rest() -> String? {
        defer { pending = Data() }
        return pending.isEmpty ? nil : String(decoding: pending, as: UTF8.self)
    }
}

/// Runs `anathema-flash` as a child process. No download, hash, signature, disk or write logic lives here.
public struct Flasher: FlashRunning {
    public var executable: String
    public var environment: [String: String]

    public init(executable: String, environment: [String: String] = ProcessInfo.processInfo.environment) {
        self.executable = executable; self.environment = environment
    }

    /// `Contents/MacOS` next to the app executable, then `Contents/Helpers`, then `ANATHEMA_FLASH`.
    public static func locate(executableDirectory: URL? = Bundle.main.executableURL?.deletingLastPathComponent(),
                              environment: [String: String] = ProcessInfo.processInfo.environment) -> String? {
        let fm = FileManager.default
        var candidates: [String] = []
        if let dir = executableDirectory {
            candidates.append(dir.appendingPathComponent("anathema-flash").path)
            candidates.append(dir.deletingLastPathComponent().appendingPathComponent("Helpers/anathema-flash").path)
        }
        if let env = environment["ANATHEMA_FLASH"], !env.isEmpty { candidates.append(env) }
        return candidates.first { fm.isExecutableFile(atPath: $0) }
    }

    /// Where `fetch` keeps its download. An elevated process has another home, so the path is always passed.
    public static var cacheDirectory: String {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Caches/Anathema/flash").path
    }

    // MARK: plain child

    public func run(_ arguments: [String]) -> FlashRun {
        let (stream, continuation) = AsyncStream.makeStream(of: FlashOutput.self)
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: executable)
        proc.arguments = arguments
        proc.environment = environment
        let out = Pipe(), err = Pipe()
        proc.standardOutput = out
        proc.standardError = err
        proc.standardInput = FileHandle.nullDevice
        let cancelled = Lock(false)
        do { try proc.run() } catch {
            continuation.yield(.exited(ExitInfo(code: 127, stderrTail: "could not start \(executable): \(error.localizedDescription)")))
            continuation.finish()
            return FlashRun(outputs: stream, canCancel: true, cancel: {})
        }
        let tail = Lock("")
        let errDone = DispatchSemaphore(value: 0)
        let errHandle = err.fileHandleForReading
        Thread {
            while true {
                let d = errHandle.availableData
                if d.isEmpty { break }
                tail.with { $0 = String(($0 + String(decoding: d, as: UTF8.self)).suffix(4000)) }
            }
            errDone.signal()
        }.start()
        let outHandle = out.fileHandleForReading
        Thread {
            var splitter = LineSplitter()
            func emit(_ line: String) { if let e = EventParser.parse(line: line) { continuation.yield(.event(e)) } }
            while true {
                let d = outHandle.availableData
                if d.isEmpty { break }
                splitter.feed(d).forEach(emit)
            }
            if let rest = splitter.rest() { emit(rest) }
            proc.waitUntilExit()
            errDone.wait()
            let wasCancelled = cancelled.with { $0 }
            continuation.yield(.exited(ExitInfo(code: proc.terminationStatus, stderrTail: tail.with { $0 }, cancelled: wasCancelled)))
            continuation.finish()
        }.start()
        return FlashRun(outputs: stream, canCancel: true) {
            cancelled.with { $0 = true }
            if proc.isRunning { proc.terminate() }
        }
    }

    // MARK: the write

    public func runElevated(_ arguments: [String]) -> FlashRun {
        var writing = run(arguments)
        // half a written drive is useless
        writing.canCancel = false
        writing.cancel = {}
        return writing
    }
}

import Foundation

/// Runs anathema-core as a subprocess in its own process group, so cancel can kill the core and its children.
public final class CoreRunner: CoreBackend {
    public let paths: AppPaths
    public let isMock = false
    public let assetsPath: String?
    private let location: CoreLocation

    public init(location: CoreLocation, paths: AppPaths = .standard) {
        self.location = location
        self.paths = paths
        self.assetsPath = location.assets?.path
    }

    public func freeBytes(atOrAbove path: String) -> Int64? { Safety.freeBytes(atOrAbove: path) }
    public func doneEspExists(out: String) -> Bool { Safety.doneEspExists(out: out) }
    public func compilerAvailable() -> Bool { Safety.compilerInstalled() }

    public func start(_ command: CoreCommand, password: String?) -> CoreRun {
        if case .writeStick = command, location.mayElevate {
            return ElevatedRunner.start(core: location.url.path, arguments: command.arguments)
        }
        return Self.spawnDirect(executable: location.url.path, arguments: command.arguments,
                                stdinText: command.needsPassword ? password : nil)
    }

    /// Public so the tests can run it against a stand-in script.
    public static func spawnDirect(executable: String, arguments: [String], stdinText: String?) -> CoreRun {
        let box = ProcessBox()
        let stream = AsyncStream<CoreOutput> { continuation in
            let thread = Thread {
                guard let proc = SpawnedProcess.spawn(executable: executable, arguments: arguments) else {
                    continuation.yield(.exited(ExitInfo(code: 127, stderrTail: "could not start \(executable)")))
                    continuation.finish()
                    return
                }
                box.pid = proc.pid
                if let stdinText {
                    // The password: written once, then stdin is closed. Never logged.
                    proc.writeStdinAndClose(stdinText + "\n")
                } else {
                    proc.closeStdin()
                }
                let group = DispatchGroup()
                let tailBox = TailBox()
                group.enter()
                Thread {
                    proc.readLines(fd: proc.stdoutFD) { line in
                        if let event = EventParser.parse(line: line) { continuation.yield(.event(event)) }
                    }
                    group.leave()
                }.start()
                group.enter()
                Thread {
                    proc.readChunks(fd: proc.stderrFD) { chunk in
                        tailBox.append(chunk)
                    }
                    group.leave()
                }.start()
                let status = proc.wait()
                // A grandchild may keep the pipes open: do not wait for ever.
                _ = group.wait(timeout: .now() + 1)
                let tail = tailBox.value
                continuation.yield(.exited(ExitInfo(code: status, stderrTail: tail, cancelled: box.cancelled)))
                continuation.finish()
            }
            thread.start()
        }
        return CoreRun(outputs: stream, canCancel: true) {
            box.cancel()
        }
    }
}

/// The end of stderr, written by a reader thread and read once after it.
final class TailBox: @unchecked Sendable {
    private let lock = NSLock()
    private var text = ""
    func append(_ chunk: String) { lock.lock(); text = String((text + chunk).suffix(2000)); lock.unlock() }
    var value: String { lock.lock(); defer { lock.unlock() }; return text }
}

final class ProcessBox: @unchecked Sendable {
    private let lock = NSLock()
    private var _pid: pid_t = 0
    private var _cancelled = false
    var pid: pid_t {
        get { lock.lock(); defer { lock.unlock() }; return _pid }
        set { lock.lock(); _pid = newValue; lock.unlock() }
    }
    var cancelled: Bool { lock.lock(); defer { lock.unlock() }; return _cancelled }

    func cancel() {
        lock.lock()
        _cancelled = true
        let pid = _pid
        lock.unlock()
        guard pid > 0 else { return }
        kill(-pid, SIGTERM)
        DispatchQueue.global().asyncAfter(deadline: .now() + 2) { kill(-pid, SIGKILL) }
    }
}

final class SpawnedProcess: @unchecked Sendable {
    let pid: pid_t
    private var stdinFD: Int32
    let stdoutFD: Int32
    let stderrFD: Int32

    private init(pid: pid_t, stdinFD: Int32, stdoutFD: Int32, stderrFD: Int32) {
        self.pid = pid; self.stdinFD = stdinFD; self.stdoutFD = stdoutFD; self.stderrFD = stderrFD
    }

    static func spawn(executable: String, arguments: [String]) -> SpawnedProcess? {
        var inPipe: [Int32] = [0, 0], outPipe: [Int32] = [0, 0], errPipe: [Int32] = [0, 0]
        guard pipe(&inPipe) == 0, pipe(&outPipe) == 0, pipe(&errPipe) == 0 else { return nil }

        var actions: posix_spawn_file_actions_t?
        posix_spawn_file_actions_init(&actions)
        defer { posix_spawn_file_actions_destroy(&actions) }
        posix_spawn_file_actions_adddup2(&actions, inPipe[0], 0)
        posix_spawn_file_actions_adddup2(&actions, outPipe[1], 1)
        posix_spawn_file_actions_adddup2(&actions, errPipe[1], 2)
        for fd in inPipe + outPipe + errPipe { posix_spawn_file_actions_addclose(&actions, fd) }

        var attr: posix_spawnattr_t?
        posix_spawnattr_init(&attr)
        defer { posix_spawnattr_destroy(&attr) }
        posix_spawnattr_setflags(&attr, Int16(POSIX_SPAWN_SETPGROUP))
        posix_spawnattr_setpgroup(&attr, 0)

        let argv: [UnsafeMutablePointer<CChar>?] = ([executable] + arguments).map { strdup($0) } + [nil]
        defer { argv.forEach { free($0) } }
        var pid: pid_t = 0
        let rc = posix_spawn(&pid, executable, &actions, &attr, argv, environ)
        close(inPipe[0]); close(outPipe[1]); close(errPipe[1])
        guard rc == 0 else {
            close(inPipe[1]); close(outPipe[0]); close(errPipe[0])
            return nil
        }
        _ = fcntl(inPipe[1], F_SETNOSIGPIPE, 1)
        return SpawnedProcess(pid: pid, stdinFD: inPipe[1], stdoutFD: outPipe[0], stderrFD: errPipe[0])
    }

    func writeStdinAndClose(_ text: String) {
        let bytes = Array(text.utf8)
        var offset = 0
        while offset < bytes.count {
            let n = bytes[offset...].withUnsafeBytes { write(stdinFD, $0.baseAddress, $0.count) }
            if n <= 0 { break }
            offset += n
        }
        closeStdin()
    }

    func closeStdin() {
        if stdinFD >= 0 { close(stdinFD); stdinFD = -1 }
    }

    func readChunks(fd: Int32, _ handle: (String) -> Void) {
        var buffer = [UInt8](repeating: 0, count: 8192)
        while true {
            let n = read(fd, &buffer, buffer.count)
            if n <= 0 { break }
            handle(String(decoding: buffer[0..<n], as: UTF8.self))
        }
        close(fd)
    }

    func readLines(fd: Int32, _ handle: (String) -> Void) {
        var pending = Data()
        var buffer = [UInt8](repeating: 0, count: 8192)
        while true {
            let n = read(fd, &buffer, buffer.count)
            if n <= 0 { break }
            pending.append(buffer, count: n)
            while let nl = pending.firstIndex(of: 10) {
                let line = pending[pending.startIndex..<nl]
                pending.removeSubrange(pending.startIndex...nl)
                handle(String(decoding: line, as: UTF8.self))
            }
        }
        if !pending.isEmpty { handle(String(decoding: pending, as: UTF8.self)) }
        close(fd)
    }

    func wait() -> Int32 {
        var status: Int32 = 0
        while waitpid(pid, &status, 0) < 0 && errno == EINTR {}
        if status & 0x7f == 0 { return (status >> 8) & 0xff }
        return 128 + (status & 0x7f)
    }
}

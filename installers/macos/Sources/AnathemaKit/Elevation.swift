import Foundation

/// write-stick on macOS: osascript "do shell script ... with administrator privileges".
/// osascript only returns output at the end, so the core writes to files and we follow them. Root must not redirect
/// into a folder the user controls (a link planted there would be written through), so the root shell makes its own
/// fresh folder under /var/run, which only root can write, and removes it afterwards.
public enum Elevation {
    /// POSIX single quotes: safe for any text.
    public static func shellQuote(_ s: String) -> String {
        "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// An AppleScript string literal.
    public static func appleScriptLiteral(_ s: String) -> String {
        var out = "\""
        for ch in s {
            switch ch {
            case "\\": out += "\\\\"
            case "\"": out += "\\\""
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            default: out.append(ch)
            }
        }
        return out + "\""
    }

    /// Fails before running anything when `outputDirectory` is already there. The folder is left for `cleanupDelay`
    /// seconds after the core ends so the app can read the last lines: the user cannot delete it.
    public static func shellCommand(core: String, arguments: [String], outputDirectory: String, cleanupDelay: Int = 60) -> String {
        let run = ([core] + arguments).map(shellQuote).joined(separator: " ")
        let dir = shellQuote(outputDirectory)
        let events = shellQuote(outputDirectory + "/events.jsonl"), stderr = shellQuote(outputDirectory + "/stderr.txt")
        let exit = shellQuote(outputDirectory + "/exit")
        return "umask 022; /bin/mkdir -m 755 \(dir) || exit 1; \(run) > \(events) 2> \(stderr); echo $? > \(exit); "
            + "(/bin/sleep \(cleanupDelay); /bin/rm -rf \(dir)) < /dev/null > /dev/null 2>&1 &"
    }

    /// `administrator: false` exists so the tests can run the whole quoting chain without a prompt.
    public static func osascriptArguments(shellCommand: String, administrator: Bool = true) -> [String] {
        // `with prompt` is the sentence macOS shows in its own password dialog. The dialog itself is the system's.
        let script = "do shell script " + appleScriptLiteral(shellCommand)
            + (administrator ? " with prompt " + appleScriptLiteral(Texts.authorizationPrompt) + " with administrator privileges" : "")
        return ["-e", script]
    }
}

enum ElevatedRunner {
    static func start(core: String, arguments: [String]) -> CoreRun {
        let stream = AsyncStream<CoreOutput> { continuation in
            Thread {
                run(core: core, arguments: arguments, continuation: continuation)
            }.start()
        }
        // The elevated process is not ours to kill, and half a written drive is useless.
        return CoreRun(outputs: stream, canCancel: false) {}
    }

    private static func run(core: String, arguments: [String], continuation: AsyncStream<CoreOutput>.Continuation) {
        let dir = "/var/run/anathema-\(UUID().uuidString)"
        let events = dir + "/events.jsonl", stderrFile = dir + "/stderr.txt", exitFile = dir + "/exit"

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        proc.arguments = Elevation.osascriptArguments(shellCommand:
            Elevation.shellCommand(core: core, arguments: arguments, outputDirectory: dir))
        let errPipe = Pipe()
        proc.standardError = errPipe
        proc.standardOutput = FileHandle.nullDevice
        do { try proc.run() } catch {
            continuation.yield(.exited(ExitInfo(code: 1, stderrTail: "could not start osascript")))
            continuation.finish()
            return
        }

        var offset: UInt64 = 0
        var pending = Data()
        func drain() {
            guard let h = FileHandle(forReadingAtPath: events) else { return }
            defer { try? h.close() }
            try? h.seek(toOffset: offset)
            let data = h.readDataToEndOfFile()
            offset += UInt64(data.count)
            pending.append(data)
            while let nl = pending.firstIndex(of: 10) {
                let line = String(decoding: pending[pending.startIndex..<nl], as: UTF8.self)
                pending.removeSubrange(pending.startIndex...nl)
                if let e = EventParser.parse(line: line) { continuation.yield(.event(e)) }
            }
        }
        while proc.isRunning {
            drain()
            Thread.sleep(forTimeInterval: 0.15)
        }
        drain()
        if !pending.isEmpty, let e = EventParser.parse(line: String(decoding: pending, as: UTF8.self)) {
            continuation.yield(.event(e))
        }

        let osaErr = String(decoding: errPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        let coreStderr = (try? String(contentsOfFile: stderrFile, encoding: .utf8)) ?? ""
        if let text = try? String(contentsOfFile: exitFile, encoding: .utf8), let code = Int32(text.trimmingCharacters(in: .whitespacesAndNewlines)) {
            continuation.yield(.exited(ExitInfo(code: code, stderrTail: String(coreStderr.suffix(2000)))))
        } else {
            // No exit file: the prompt was refused or dismissed (osascript error -128), or osascript failed.
            let refused = osaErr.contains("-128") || osaErr.lowercased().contains("user canceled")
            continuation.yield(.exited(ExitInfo(code: proc.terminationStatus == 0 ? 1 : proc.terminationStatus,
                                               stderrTail: String(osaErr.suffix(2000)), adminRefused: refused || proc.terminationStatus != 0)))
        }
        continuation.finish()
    }
}

import Foundation

/// write-stick on macOS: osascript "do shell script ... with administrator privileges".
/// osascript only returns output at the end, so the core writes to files in a private folder and we follow them.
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

    public static func shellCommand(core: String, arguments: [String], eventsFile: String,
                                    stderrFile: String, exitFile: String) -> String {
        let run = ([core] + arguments).map(shellQuote).joined(separator: " ")
        return "umask 022; \(run) > \(shellQuote(eventsFile)) 2> \(shellQuote(stderrFile)); echo $? > \(shellQuote(exitFile))"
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
        var template = Array((NSTemporaryDirectory() + "anathema-XXXXXX").utf8CString)
        guard mkdtemp(&template) != nil else {
            continuation.yield(.exited(ExitInfo(code: 1, stderrTail: "could not make a private temporary folder")))
            continuation.finish()
            return
        }
        let dir = String(cString: template)
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let events = dir + "/events.jsonl", stderrFile = dir + "/stderr.txt", exitFile = dir + "/exit"
        // Made by us so the user can read it while root appends to it.
        FileManager.default.createFile(atPath: events, contents: nil, attributes: [.posixPermissions: 0o600])

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        proc.arguments = Elevation.osascriptArguments(shellCommand:
            Elevation.shellCommand(core: core, arguments: arguments, eventsFile: events, stderrFile: stderrFile, exitFile: exitFile))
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

import Foundation

/// `write` on macOS: osascript "do shell script ... with administrator privileges". osascript only returns output at
/// the end, so the helper's events go to files in a private (0700) folder that the app made, and the app follows them.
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

    /// The root shell line: run the helper with its events and stderr in the given files, then leave its exit code in
    /// `exitFile`. The files already exist (the app made them), so the shell only fills them.
    public static func shellCommand(executable: String, arguments: [String], eventsFile: String, stderrFile: String, exitFile: String) -> String {
        let run = ([executable] + arguments).map(shellQuote).joined(separator: " ")
        return "\(run) > \(shellQuote(eventsFile)) 2> \(shellQuote(stderrFile)); echo $? > \(shellQuote(exitFile))"
    }

    /// `administrator: false` exists so the tests can run the whole quoting chain without a prompt.
    public static func osascriptArguments(shellCommand: String, administrator: Bool = true) -> [String] {
        // `with prompt` is the sentence macOS shows in its own password dialog. The dialog itself is the system's.
        let script = "do shell script " + appleScriptLiteral(shellCommand)
            + (administrator ? " with prompt " + appleScriptLiteral(Texts.authorizationPrompt) + " with administrator privileges" : "")
        return ["-e", script]
    }

    /// The arguments of `anathema-flash write`.
    public static func writeArguments(image: String, sha256: String, drive: Drive) -> [String] {
        ["write", "--json", "--image", image, "--sha256", sha256, "--disk", drive.id, "--model", drive.model,
         "--size", String(drive.size), "--identity", drive.identity, "--confirm", drive.confirm]
    }
}

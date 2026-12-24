import AppKit
import Foundation
import AnathemaKit

enum Links {
    static let discord = URL(string: "https://discord.gg/ZSQxYC8RT7")!
    static let github = URL(string: "https://github.com/summythq/anathema")!
    static let releaseNotes = URL(string: "https://github.com/summythq/anathema/releases")!
    static let faq = URL(string: "https://github.com/summythq/anathema/blob/main/FAQ.md")!
    static let site = URL(string: "https://anathema.summyt.net")!

    static let all: [(title: String, detail: String, url: URL)] = [
        ("Discord", "Chat with other people running Anathema.", discord),
        ("Website", "News, guides and downloads.", site),
        ("GitHub", "The project and where to report problems.", github),
        ("Release notes", "What changed in each version.", releaseNotes),
        ("FAQ", "Answers to common questions.", faq),
    ]
}

/// The text of the dashboard, for issues and for hardware.txt.
enum Summary {
    static func hardware(info: SystemInfo, appVersion: String, rows: [CheckRow]) -> String {
        // the installed system, not the app: they are different things with their own versions
        let system = info.install.map { InstallInfo.shown($0.system) } ?? "version not known"
        let build = info.install?.build.flatMap { $0.isEmpty ? nil : $0 } ?? "not known"
        var lines = ["Anathema \(system), \(info.header)",
                     "App \(appVersion), build \(build)",
                     "Loader \(info.loader), drivers \(info.drivers), core files \(info.core)", ""]
        for r in rows {
            let note = r.detail.isEmpty ? "" : " (\(r.detail))"
            lines.append("\(Texts.partTitle(r.item)): \(r.displayName), \(r.verdict.spokenLabel)\(note)")
            for t in r.technical { lines.append("    \(t)") }
        }
        return lines.joined(separator: "\n") + "\n"
    }
}

enum IssueURLs {
    static let repo = "https://github.com/summythq/anathema"

    /// A prefilled new issue in summythq/anathema. The user reads and edits it in the browser.
    static func problem(appVersion: String, info: SystemInfo, rows: [CheckRow]) -> URL {
        let body = """
        **What happened?**


        **What did you expect?**


        **About this Mac** (you can delete anything you do not want to share)

        ```
        \(Summary.hardware(info: info, appVersion: appVersion, rows: rows))```
        """
        let s = "\(repo)/issues/new?title=\(Hwdb.urlEncode("Problem: "))&body=\(Hwdb.urlEncode(body))"
        return URL(string: s)!
    }

    /// The hardware report page of summythq/anathema-hwdb, parts filled in from the dashboard.
    static func hardware(info: SystemInfo, parts: [PartVerdict]) -> URL {
        URL(string: Hwdb.issueURL(repo: Hwdb.repoURL, machine: info.machine, parts: parts))!
    }
}

struct LogFile: Equatable, Identifiable {
    enum Kind: Equatable { case diagnostic, anathemaLog, hardwareText }
    var name: String
    var size: Int
    /// Where it is now. Empty for the generated hardware.txt.
    var path: String
    var modified: Date
    var kind: Kind
    var id: String { kind == .hardwareText ? "hardware.txt" : path }
    var location: String { kind == .hardwareText ? "A summary of this Mac, made just now" : (path as NSString).deletingLastPathComponent }
}

enum AttachLogs {
    static let days = 14

    /// Crash and panic reports that could matter: ours, launchd's and the kernel's, from the last 14 days.
    static func isRelevantDiagnostic(name: String, modified: Date, now: Date) -> Bool {
        guard now.timeIntervalSince(modified) <= Double(days) * 86400 else { return false }
        let n = name.lowercased()
        return n.contains("anathema") || n.contains("launchd") || n.contains("kernel") || n.hasSuffix(".panic") || n.hasPrefix("panic-")
    }

    /// The exact list shown to the user: diagnostics that matter, every Anathema log, and the generated hardware.txt.
    static func candidates(diagnostics: [LogFile], anathemaLogs: [LogFile], hardwareText: String, now: Date) -> [LogFile] {
        let d = diagnostics.filter { isRelevantDiagnostic(name: $0.name, modified: $0.modified, now: now) }
            .sorted { $0.modified > $1.modified }
        let l = anathemaLogs.filter { $0.name.lowercased().hasSuffix(".log") }.sorted { $0.name < $1.name }
        let hw = LogFile(name: "hardware.txt", size: hardwareText.utf8.count, path: "", modified: now, kind: .hardwareText)
        return [hw] + l + d
    }

    static func folderName(date: Date, existing: Set<String> = [], calendar: Calendar = Calendar(identifier: .gregorian)) -> String {
        let c = calendar.dateComponents([.year, .month, .day], from: date)
        let base = String(format: "Anathema report %04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0)
        if !existing.contains(base) { return base }
        var n = 2
        while existing.contains("\(base) \(n)") { n += 1 }
        return "\(base) \(n)"
    }

    /// What is on disk now. Only names, sizes and dates are read here, never the contents.
    static func scan(home: URL, fm: FileManager = .default) -> (diagnostics: [LogFile], logs: [LogFile]) {
        func list(_ dir: URL, kind: LogFile.Kind) -> [LogFile] {
            let keys: [URLResourceKey] = [.fileSizeKey, .contentModificationDateKey, .isRegularFileKey]
            guard let urls = try? fm.contentsOfDirectory(at: dir, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles]) else { return [] }
            return urls.compactMap { u in
                guard let v = try? u.resourceValues(forKeys: Set(keys)), v.isRegularFile == true else { return nil }
                return LogFile(name: u.lastPathComponent, size: v.fileSize ?? 0, path: u.path, modified: v.contentModificationDate ?? .distantPast, kind: kind)
            }
        }
        let lib = home.appendingPathComponent("Library/Logs")
        return (list(lib.appendingPathComponent("DiagnosticReports"), kind: .diagnostic),
                list(lib.appendingPathComponent("Anathema"), kind: .anathemaLog))
    }

    enum CollectError: Error { case cannotCreateFolder }

    /// Copies the ticked files into a new folder and returns it. Nothing is uploaded or moved.
    static func collect(_ files: [LogFile], hardwareText: String, into parent: URL, date: Date, fm: FileManager = .default) throws -> URL {
        let existing = Set((try? fm.contentsOfDirectory(atPath: parent.path)) ?? [])
        let folder = parent.appendingPathComponent(folderName(date: date, existing: existing))
        try fm.createDirectory(at: folder, withIntermediateDirectories: false)
        var used = Set<String>()
        for f in files {
            var name = f.name
            var n = 2
            while !used.insert(name).inserted { name = "\(n)-\(f.name)"; n += 1 }
            let dest = folder.appendingPathComponent(name)
            if f.kind == .hardwareText {
                try Data(hardwareText.utf8).write(to: dest)
            } else {
                try fm.copyItem(at: URL(fileURLWithPath: f.path), to: dest)
            }
        }
        return folder
    }
}

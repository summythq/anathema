import Foundation
import AnathemaKit

/// One file of the zip, already cleaned: what is shown is what is saved.
struct LogItem: Equatable, Identifiable, Sendable {
    var name: String
    var what: String
    var text: String
    var id: String { name }
    var size: Int { text.utf8.count }
}

struct LogBundle: Equatable, Sendable {
    var items: [LogItem]
    /// What could not be put in, in words for the person.
    var missing: [String]

    static let crashLimit = 1 << 20

    /// `system` holds what the helper handed over (boot.log, installer.log), nil when it did not answer.
    static func make(report: String, system: [String: Data]?, crashes: [URL], scrubber: Scrubber) -> LogBundle {
        var items = [LogItem(name: "hardware-report.txt", what: "The hardware report", text: report)]
        var missing: [String] = []
        for (file, name, what) in [("boot.log", "start-log.txt", "The start log"), ("installer.log", "install-log.txt", "The install log")] {
            if let data = system?[file] {
                items.append(LogItem(name: name, what: what, text: scrubber.clean(String(decoding: data, as: UTF8.self))))
            } else {
                missing.append(system == nil ? "\(what) could not be read. Update the app in Updates, then try again." : "\(what) is not on this PC.")
            }
        }
        var used = Set<String>()
        var unread = 0
        for url in crashes {
            guard let handle = try? FileHandle(forReadingFrom: url), let data = try? handle.read(upToCount: crashLimit) else {
                unread += 1
                continue
            }
            var name = scrubber.cleanName(url.lastPathComponent)
            var n = 2
            while !used.insert(name.lowercased()).inserted { name = "\(n)-\(scrubber.cleanName(url.lastPathComponent))"; n += 1 }
            items.append(LogItem(name: "crash-reports/" + name, what: "Crash report", text: scrubber.clean(String(decoding: data, as: UTF8.self))))
        }
        if unread > 0 { missing.append(unread == 1 ? "1 crash report could not be read." : "\(unread) crash reports could not be read.") }
        if crashes.isEmpty { missing.append("There are no crash reports from the last seven days.") }
        return LogBundle(items: items, missing: missing)
    }

    func zip(date: Date) -> Data {
        Zip.make(items.map { ($0.name, Data($0.text.utf8)) }, date: date)
    }
}

/// Asks the root helper for the two logs on the boot partition, reads them and removes the copies.
struct SystemLogs: Sendable {
    var channel: HelperChannel
    var timeout: TimeInterval = 30

    var folder: URL { channel.paths.status.deletingLastPathComponent().appendingPathComponent("logs") }

    func fetch() async -> [String: Data]? {
        guard let request = try? channel.write(HelperRequest(action: .exportLogs)) else { return nil }
        let index = folder.appendingPathComponent("index.json")
        let started = channel.now()
        while channel.now().timeIntervalSince(started) < timeout {
            if let data = try? Data(contentsOf: index), let o = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               o["request"] as? String == request.file.lastPathComponent {
                defer { for name in ["boot.log", "installer.log", "index.json"] { try? FileManager.default.removeItem(at: folder.appendingPathComponent(name)) } }
                guard o["read"] as? Bool == true else { return nil }
                var out: [String: Data] = [:]
                for name in o["files"] as? [String] ?? [] where name == "boot.log" || name == "installer.log" {
                    out[name] = try? Data(contentsOf: folder.appendingPathComponent(name))
                }
                return out
            }
            await channel.sleep(HelperChannel.interval)
        }
        // nobody took it: it must not be answered long after the person has moved on
        try? FileManager.default.removeItem(at: request.file)
        return nil
    }
}

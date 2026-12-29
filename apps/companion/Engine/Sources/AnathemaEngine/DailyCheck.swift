import AnathemaKit
import Foundation
#if canImport(ServiceManagement)
import ServiceManagement
#endif

/// When updates were last looked for and which ones the person has heard of. In the app's settings, so the app and the daily check know
/// the same.
public struct UpdateNotes {
    static let day: TimeInterval = 24 * 3600
    /// After a look that didn't work (no network, a rate limit), the next try comes sooner than a day later.
    static let retry: TimeInterval = 6 * 3600

    let defaults: UserDefaults
    public init(_ defaults: UserDefaults) { self.defaults = defaults }

    /// "Automatic updates" and "Tell me when one is ready". On until somebody turns them off.
    public var automatic: Bool { defaults.object(forKey: "checkForUpdates") as? Bool ?? true }
    public var tells: Bool { defaults.object(forKey: "tellAboutUpdates") as? Bool ?? true }

    /// The last look that worked, which the Updates page shows.
    public var lastChecked: Date? { defaults.object(forKey: "lastUpdateCheck") as? Date }

    public func looked(at date: Date, failed: Bool) {
        defaults.set(date, forKey: "lastUpdateTry")
        defaults.set(failed, forKey: "lastUpdateTryFailed")
        if !failed { defaults.set(date, forKey: "lastUpdateCheck") }
    }

    /// A last look in the future means the clock was wrong then, or is now.
    public func isDue(at now: Date) -> Bool {
        guard let last = defaults.object(forKey: "lastUpdateTry") as? Date ?? lastChecked, last <= now else { return true }
        return now.timeIntervalSince(last) >= (defaults.bool(forKey: "lastUpdateTryFailed") ? Self.retry : Self.day)
    }

    /// Whether the daily check has anything to do now. launchd starts it far more often than once a day.
    public func wantsLook(at now: Date) -> Bool { automatic && tells && isDue(at: now) }

    /// "app-0.1.4": the person saw this one, on the Updates page or in a message.
    public func told(_ name: String) -> Bool { (defaults.stringArray(forKey: "toldVersions") ?? []).contains(name) }

    public func tell(_ names: [String]) {
        let new = names.filter { !told($0) }
        guard !new.isEmpty else { return }
        defaults.set(Array(((defaults.stringArray(forKey: "toldVersions") ?? []) + new).suffix(40)), forKey: "toldVersions")
    }
}

public extension UpdateAnswer {
    /// What was found, by the names `UpdateNotes` knows them by.
    var names: [String] { found.map(\.name) }

    internal var found: [(name: String, version: String)] {
        (system.map { [("system-\($0.version)", $0.version)] } ?? []) + (app.map { [("app-\($0.version)", $0.version)] } ?? [])
    }
}

/// `Anathema --check-updates`, started by launchd (`CheckJob`). It looks at most once a day, says something at most once per version,
/// downloads nothing and installs nothing. With the switch off it ends before any request.
@MainActor public struct DailyCheck {
    public nonisolated static let argument = "--check-updates"

    var notes: UpdateNotes
    var ask: () async -> UpdateAnswer
    var now: () -> Date = { .now }
    /// Puts the message on the screen. False: it couldn't be shown, so it is tried again another day.
    var show: (_ versions: [String]) async -> Bool

    public init(defaults: UserDefaults, ask: @escaping () async -> UpdateAnswer, show: @escaping ([String]) async -> Bool) {
        notes = UpdateNotes(defaults); self.ask = ask; self.show = show
    }

    public func run() async {
        guard notes.wantsLook(at: now()) else { return }
        // noted before the first request: a look that crashes must not come back every time launchd starts it
        notes.looked(at: now(), failed: true)
        let answer = await ask()
        notes.looked(at: now(), failed: answer.failed)
        let new = answer.found.filter { !notes.told($0.name) }
        // switched off while the answers were on their way
        guard !new.isEmpty, notes.automatic, notes.tells else { return }
        var versions: [String] = []
        for n in new where !versions.contains(n.version) { versions.append(n.version) }
        if await show(versions) { notes.tell(new.map(\.name)) }
    }
}

/// The launchd job of the daily check. It belongs to the person and runs as the person: no root, nothing stays running.
/// SMAppService would need a signature this app does not have, so the file is written the old way, and the job is handed to launchd with
/// the older calls of the same framework.
public struct CheckJob: Sendable {
    static let label = "net.summyt.anathema.update-check"
    /// How long the check waits before it does anything: longer than the app waits for its first look after a login.
    public static let settle: TimeInterval = 3 * 60

    /// `~/Library/LaunchAgents`, written by the app.
    var folder = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/LaunchAgents", isDirectory: true)
    /// The one for everybody that new installations come with. Where it exists the app writes none of its own.
    var preinstalled = URL(fileURLWithPath: "/Library/LaunchAgents/\(CheckJob.label).plist")
    var program = "/Applications/Anathema.app/Contents/MacOS/Anathema"
    /// For this login. From the next one on launchd reads the file by itself.
    var load: @Sendable ([String: Any]) -> Void
    var unload: @Sendable (String) -> Void

    #if canImport(ServiceManagement)
    public init() {
        load = { SMJobSubmit(kSMDomainUserLaunchd, $0 as CFDictionary, nil, nil) }
        unload = { SMJobRemove(kSMDomainUserLaunchd, $0 as CFString, nil, false, nil) }
    }
    #endif

    init(folder: URL, preinstalled: URL, load: @escaping @Sendable ([String: Any]) -> Void, unload: @escaping @Sendable (String) -> Void) {
        self.folder = folder; self.preinstalled = preinstalled; self.load = load; self.unload = unload
    }

    var file: URL { folder.appendingPathComponent("\(Self.label).plist") }

    /// At login and every two hours; `DailyCheck` decides whether a day has passed. A calendar time would never come on a PC that is off
    /// at that hour, and a timer of a day would never end on one that is switched off every evening.
    var job: [String: Any] {
        [
            "Label": Self.label,
            "ProgramArguments": [program, DailyCheck.argument],
            "AssociatedBundleIdentifiers": ["net.summyt.anathema"],
            "RunAtLoad": true,
            "StartInterval": 7200,
            "ProcessType": "Background",
            "LimitLoadToSessionType": "Aqua",
        ]
    }

    /// Puts the job in place, or takes it away when automatic checks were switched off.
    public func set(on: Bool) {
        let fm = FileManager.default
        if on && !fm.fileExists(atPath: preinstalled.path) {
            guard let want = try? PropertyListSerialization.data(fromPropertyList: job, format: .xml, options: 0),
                  (try? Data(contentsOf: file)) != want else { return }
            let replaces = fm.fileExists(atPath: file.path)
            try? fm.createDirectory(at: folder, withIntermediateDirectories: true)
            guard (try? want.write(to: file, options: .atomic)) != nil else { return }
            if replaces { unload(Self.label) }
            load(job)
        } else if fm.fileExists(atPath: file.path) {
            try? fm.removeItem(at: file)
            unload(Self.label)
        }
    }
}

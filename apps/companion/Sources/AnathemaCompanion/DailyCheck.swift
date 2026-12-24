import Foundation
import ServiceManagement
import AnathemaKit

/// When updates were last looked for and which versions the user has heard of. In the preferences, so the app and the
/// daily check know the same.
extension Preferences {
    static let day: TimeInterval = 24 * 3600
    /// After a check that could not be done (no network, a rate limit), the next try comes sooner than a day later.
    static let retry: TimeInterval = 6 * 3600

    private static let lastKey = "lastUpdateCheck", failedKey = "lastUpdateCheckFailed", toldKey = "toldVersions"

    func noteCheck(at date: Date, failed: Bool) {
        defaults.set(date, forKey: Self.lastKey)
        defaults.set(failed, forKey: Self.failedKey)
    }

    /// A last check in the future means the clock was wrong then, or is now.
    func checkIsDue(at now: Date) -> Bool {
        guard let last = defaults.object(forKey: Self.lastKey) as? Date, last <= now else { return true }
        return now.timeIntervalSince(last) >= (defaults.bool(forKey: Self.failedKey) ? Self.retry : Self.day)
    }

    /// "app-0.1.4": the user saw this offer, on the Updates screen or in a message.
    func toldOf(_ offer: String) -> Bool { (defaults.stringArray(forKey: Self.toldKey) ?? []).contains(offer) }

    func tell(_ offers: [String]) {
        let new = offers.filter { !toldOf($0) }
        guard !new.isEmpty else { return }
        defaults.set(Array(((defaults.stringArray(forKey: Self.toldKey) ?? []) + new).suffix(40)), forKey: Self.toldKey)
    }
}

extension CompanionModel {
    /// The offers on the Updates screen right now, by the names `Preferences.toldOf` knows them by.
    var offers: [String] {
        var out: [String] = []
        if case .available(let u) = update { out.append(DailyCheck.name(.system, u)) }
        if let u = appOffer { out.append(DailyCheck.name(.app, u)) }
        return out
    }

    /// Opening the app or pressing Check now counts as today's check.
    func noteCheck() {
        func failed(_ s: UpdateStatus) -> Bool { s == .unchecked || s == .couldNotCheck }
        prefs.noteCheck(at: now(), failed: (checker != nil && failed(update)) || (appChecker != nil && failed(appStatus)))
    }
}

/// `Anathema --check-updates`, started by launchd (`CheckJob`). It looks at most once a day, says something at most once per
/// version, downloads nothing and installs nothing. With the switch off it ends before any request.
@MainActor
struct DailyCheck {
    enum Kind: String { case system, app }

    nonisolated static let argument = "--check-updates"

    var prefs: Preferences
    var checkers: [(kind: Kind, checker: UpdateChecker)]
    var now: () -> Date = { Date() }
    /// Puts the message on the screen. False: it could not be shown, so it is tried again another day.
    var show: (_ versions: [String]) async -> Bool

    /// With the checkers of the app itself, so both always agree on what is new.
    static func real(show: @escaping ([String]) async -> Bool) -> DailyCheck {
        let model = CompanionBuild.make(mock: nil)
        let checkers: [(Kind, UpdateChecker?)] = [(.system, model.checker), (.app, model.appChecker)]
        return DailyCheck(prefs: model.prefs, checkers: checkers.compactMap { k, c in c.map { (k, $0) } }, show: show)
    }

    nonisolated static func name(_ kind: Kind, _ u: AvailableUpdate) -> String { "\(kind.rawValue)-\(u.version)" }

    func run() async {
        guard prefs.autoCheck, prefs.checkIsDue(at: now()) else { return }
        // noted before the first request: a check that crashes must not come back every time launchd starts it
        prefs.noteCheck(at: now(), failed: true)
        var failed = false
        var new: [(name: String, version: String)] = []
        for (kind, checker) in checkers {
            switch await checker.outcome(useCache: false) {
            case .available(let u) where !prefs.toldOf(Self.name(kind, u)): new.append((Self.name(kind, u), u.version))
            case .available, .upToDate: break
            case .failed: failed = true
            }
        }
        prefs.noteCheck(at: now(), failed: failed)
        // switched off while the answers were on their way
        guard !new.isEmpty, prefs.autoCheck else { return }
        var versions: [String] = []
        for n in new where !versions.contains(n.version) { versions.append(n.version) }
        if await show(versions) { prefs.tell(new.map(\.name)) }
    }
}

/// The launchd job of the daily check. It belongs to the user and runs as the user: no root, nothing stays running.
/// SMAppService would need a signature this app does not have, so the file is written the old way, and the job is handed to
/// launchd with the older calls of the same framework.
struct CheckJob: Sendable {
    static let label = "net.summyt.anathema.update-check"

    /// `~/Library/LaunchAgents`, written by the app.
    var folder = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/LaunchAgents", isDirectory: true)
    /// The one for every user that new installations come with. Where it exists the app writes none of its own.
    var preinstalled = URL(fileURLWithPath: "/Library/LaunchAgents/\(CheckJob.label).plist")
    var program = "/Applications/Anathema.app/Contents/MacOS/Anathema"
    /// For this login. From the next one on launchd reads the file by itself.
    var load: @Sendable ([String: Any]) -> Void = { SMJobSubmit(kSMDomainUserLaunchd, $0 as CFDictionary, nil, nil) }
    var unload: @Sendable (String) -> Void = { SMJobRemove(kSMDomainUserLaunchd, $0 as CFString, nil, false, nil) }

    var file: URL { folder.appendingPathComponent("\(Self.label).plist") }

    /// At login and every two hours; `DailyCheck` decides whether a day has passed. A calendar time would never come on a
    /// PC that is off at that hour, and a timer of a day would never end on one that is switched off every evening.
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

    /// Puts the job in place, or takes it away when the user switched automatic checks off.
    func set(on: Bool) {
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

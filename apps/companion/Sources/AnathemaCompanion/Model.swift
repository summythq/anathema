import AppKit
import Observation
import AnathemaKit

enum Pane: Int, CaseIterable, Identifiable, Hashable, Sendable {
    case thisMac, updates, report, links
    var id: Int { rawValue }

    var title: String {
        switch self {
        case .thisMac: return "This Mac"
        case .updates: return "Updates"
        case .report: return "Report"
        case .links: return "Links"
        }
    }

    var statement: String {
        switch self {
        case .thisMac: return "What this PC runs."
        case .updates: return "Staying current."
        case .report: return "Tell us."
        case .links: return "Find us."
        }
    }
}

enum UpdateStatus: Equatable, Sendable {
    case unchecked, checking, upToDate
    case available(AvailableUpdate)
    case couldNotCheck
}

/// The only setting. On by default.
struct Preferences {
    static let autoCheckKey = "checkForUpdatesAutomatically"
    var defaults: UserDefaults

    var autoCheck: Bool {
        get { defaults.object(forKey: Self.autoCheckKey) as? Bool ?? true }
        nonmutating set { defaults.set(newValue, forKey: Self.autoCheckKey) }
    }
}

/// Asks for the attach-logs sheet. A new value each time, so `.sheet(item:)` shows it fresh.
struct AttachLogsRequest: Identifiable {
    let id = UUID()
}

@Observable @MainActor
final class CompanionModel {
    let appVersion: String
    let provider: any SystemInfoProvider
    let compatProvider: CompatProvider
    let checker: UpdateChecker?
    let prefs: Preferences
    /// AppKit: SwiftUI has no "show this file in Finder" action (openURL only opens). Replaceable in tests.
    let reveal: (URL) -> Void
    let home: URL
    let desktop: URL
    let now: () -> Date

    var section: Pane = .thisMac
    var info: SystemInfo = .empty
    var compat: Compat?
    var update: UpdateStatus = .unchecked
    var attachLogs: AttachLogsRequest?
    var logFiles: [LogFile] = []
    var unticked: Set<String> = []
    var collectedFolder: URL?
    var collectError: String?
    /// Snapshots only: the row whose Details start open.
    @ObservationIgnored var openDetails: String?

    /// Stored in UserDefaults, so it is computed. The two calls tell Observation when it is read and changed.
    var autoCheck: Bool {
        get { access(keyPath: \.autoCheck); return prefs.autoCheck }
        set { withMutation(keyPath: \.autoCheck) { prefs.autoCheck = newValue } }
    }

    init(appVersion: String, provider: any SystemInfoProvider, compatProvider: CompatProvider, checker: UpdateChecker?,
         prefs: Preferences,
         reveal: @escaping (URL) -> Void = { NSWorkspace.shared.activateFileViewerSelecting([$0]) },
         home: URL = FileManager.default.homeDirectoryForCurrentUser,
         desktop: URL = FileManager.default.urls(for: .desktopDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Desktop"),
         now: @escaping () -> Date = { Date() }) {
        self.appVersion = appVersion; self.provider = provider; self.compatProvider = compatProvider; self.checker = checker
        self.prefs = prefs; self.reveal = reveal; self.home = home; self.desktop = desktop; self.now = now
    }

    // MARK: hardware

    var verdicts: any HardwareVerdicts {
        compat.map { HwdbVerdicts(compat: $0, host: FixedHostCPU(info.host)) } ?? EventStatusVerdicts()
    }
    var rows: [CheckRow] { verdicts.rows(for: info.parts) }
    var hardwareText: String { Summary.hardware(info: info, appVersion: appVersion, rows: rows) }

    /// The registry and sysctl reads run off the main actor, so the window never waits for them.
    func loadHardware() async {
        let provider = provider
        info = await Task.detached(priority: .userInitiated) { provider.read() }.value
        compat = await compatProvider.load()
    }

    // MARK: updates

    /// Runs on launch. Does nothing at all when the switch is off.
    func launch() async {
        await loadHardware()
        if autoCheck { await checkForUpdates(manual: false) }
    }

    func checkForUpdates(manual: Bool) async {
        guard let checker else { return }
        if manual { update = .checking }
        switch await checker.outcome(useCache: !manual) {
        case .available(let u): update = .available(u)
        case .upToDate: update = .upToDate
        case .failed: update = manual ? .couldNotCheck : .unchecked
        }
    }

    // MARK: pages to open (the views open them with the openURL action)

    var releasePageURL: URL {
        if case .available(let u) = update { return u.page }
        return Links.releaseNotes
    }
    var problemURL: URL { IssueURLs.problem(appVersion: appVersion, info: info, rows: rows) }
    var hardwareIssueURL: URL { IssueURLs.hardware(info: info, parts: verdicts.parts(for: info.parts)) }

    // MARK: attach logs

    func prepareAttachLogs() {
        let found = AttachLogs.scan(home: home)
        logFiles = AttachLogs.candidates(diagnostics: found.diagnostics, anathemaLogs: found.logs, hardwareText: hardwareText, now: now())
        unticked = []
        collectedFolder = nil; collectError = nil
        attachLogs = AttachLogsRequest()
    }

    var ticked: [LogFile] { logFiles.filter { !unticked.contains($0.id) } }

    func toggle(_ file: LogFile) {
        if unticked.contains(file.id) { unticked.remove(file.id) } else { unticked.insert(file.id) }
    }

    func collect() {
        do {
            let folder = try AttachLogs.collect(ticked, hardwareText: hardwareText, into: desktop, date: now())
            collectedFolder = folder; collectError = nil
            reveal(folder)
        } catch {
            collectError = "The folder could not be made on your Desktop."
        }
    }
}

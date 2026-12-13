import AppKit
import SwiftUI
import AnathemaKit

enum Pane: Int, CaseIterable, Identifiable {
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

enum UpdateStatus: Equatable {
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

@MainActor
final class CompanionModel: ObservableObject {
    let appVersion: String
    let provider: SystemInfoProvider
    let compatProvider: CompatProvider
    let checker: UpdateChecker?
    let prefs: Preferences
    let open: (URL) -> Void
    let reveal: (URL) -> Void
    let home: URL
    let desktop: URL
    let now: () -> Date

    @Published var section: Pane = .thisMac
    @Published var info: SystemInfo
    @Published var compat: Compat?
    @Published var update: UpdateStatus = .unchecked
    @Published var autoCheck: Bool { didSet { prefs.autoCheck = autoCheck } }
    @Published var showAttachLogs = false
    @Published var logFiles: [LogFile] = []
    @Published var unticked: Set<String> = []
    @Published var collectedFolder: URL?
    @Published var collectError: String?
    /// Snapshots only: the row whose Details start open.
    var openDetails: String?

    init(appVersion: String, provider: SystemInfoProvider, compatProvider: CompatProvider, checker: UpdateChecker?,
         prefs: Preferences, open: @escaping (URL) -> Void = { NSWorkspace.shared.open($0) },
         reveal: @escaping (URL) -> Void = { NSWorkspace.shared.activateFileViewerSelecting([$0]) },
         home: URL = FileManager.default.homeDirectoryForCurrentUser,
         desktop: URL = FileManager.default.urls(for: .desktopDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Desktop"),
         now: @escaping () -> Date = { Date() }) {
        self.appVersion = appVersion; self.provider = provider; self.compatProvider = compatProvider; self.checker = checker
        self.prefs = prefs; self.open = open; self.reveal = reveal; self.home = home; self.desktop = desktop; self.now = now
        self.info = provider.read()
        self.autoCheck = prefs.autoCheck
    }

    // MARK: hardware

    var verdicts: HardwareVerdicts {
        compat.map { HwdbVerdicts(compat: $0, host: FixedHostCPU(info.host)) } ?? EventStatusVerdicts()
    }
    var rows: [CheckRow] { verdicts.rows(for: info.parts) }
    var hardwareText: String { Summary.hardware(info: info, appVersion: appVersion, rows: rows) }

    func loadHardware() async {
        info = provider.read()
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

    func openReleasePage() {
        if case .available(let u) = update { open(u.page) } else { open(Links.releaseNotes) }
    }

    // MARK: report

    func reportProblem() { open(IssueURLs.problem(appVersion: appVersion, info: info, rows: rows)) }
    func reportHardware() { open(IssueURLs.hardware(info: info, parts: verdicts.parts(for: info.parts))) }
    func openLink(_ url: URL) { open(url) }

    // MARK: attach logs

    func prepareAttachLogs() {
        let found = AttachLogs.scan(home: home)
        logFiles = AttachLogs.candidates(diagnostics: found.diagnostics, anathemaLogs: found.logs, hardwareText: hardwareText, now: now())
        unticked = []
        collectedFolder = nil; collectError = nil
        showAttachLogs = true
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

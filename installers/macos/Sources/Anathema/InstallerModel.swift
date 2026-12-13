import AppKit
import SwiftUI
import AnathemaKit

enum RunState: Equatable {
    case idle
    case running
    case finished
    case failed(UserFailure)
    case cancelled
    /// write only: the administrator prompt is open.
    case waitingAdmin
    case adminRefused
}

enum UpdateState: Equatable {
    case idle, working
    /// The update could not be done here, so the release page was opened in the browser.
    case openedPage
}

enum MockUpdateMode { case succeed, fail }

enum LicenseState: Equatable {
    case idle, loading, ready
    case failed(UserFailure)
}

@MainActor
final class InstallerModel: ObservableObject {
    let backend: CoreBackend
    let compatProvider: CompatProvider
    let limitsProvider: LimitsProvider
    let updateChecker: UpdateChecker?
    let updateInstaller: UpdateInstaller
    /// `--mock-update`: the install is pretended. `--mock-update=fail` pretends it failed.
    let mockUpdate: MockUpdateMode?
    let appVersionLabel: String
    let host: HostCPU

    @Published var screen: Screen = .welcome

    // welcome and check
    @Published var limitations: [LimitItem] = []
    @Published var checkResults: [CheckResult] = []
    @Published var checkRunning = false
    @Published var checkFinished = false
    @Published var checkError: UserFailure?
    @Published var skipCheck = false
    /// Snapshots only: the part whose Details start open.
    var openDetailsItem: String?
    @Published var compat: Compat?

    // updates
    @Published var availableUpdate: AvailableUpdate?
    @Published var updateLater = false
    @Published var updateState: UpdateState = .idle
    private var updateChecksLeft = 2

    // license
    @Published var licenseText = ""
    @Published var licenseState: LicenseState = .idle

    // account
    @Published var username = ""
    @Published var password = ""
    @Published var passwordAgain = ""
    @Published var freeBytes: Int64?
    @Published var spaceOK = false

    // build
    @Published var buildState: RunState = .idle
    @Published var buildActivity = Activity()
    /// "about N minutes left", or nil while there is not enough data to guess.
    @Published var buildEstimate: String?
    private var estimator = ETAEstimator()
    private var buildStarted = Date()
    private var awakeToken: NSObjectProtocol?
    private var builtUser: String?

    // stick
    @Published var allDisks: [Disk] = []
    @Published var disksLoading = false
    @Published var disksError: UserFailure?
    @Published var showFixed = false { didSet { dropSelectionIfNotOffered() } }
    @Published var selectedDiskID: String?

    // confirm and write
    @Published var backupTicked = false
    @Published var typedName = ""
    @Published var writeState: RunState = .idle
    @Published var writeActivity = Activity()
    @Published var recheckMessage: String?
    @Published var nextSteps: [String] = []

    // done
    @Published var reportPath: String?
    @Published var reportError: UserFailure?
    @Published var reportRunning = false

    private var buildRun: CoreRun?

    init(backend: CoreBackend, compatProvider: CompatProvider, limitsProvider: LimitsProvider = LimitsProvider(),
         host: HostCPU = SysctlHostCPU(), updateChecker: UpdateChecker? = nil, updateInstaller: UpdateInstaller = UpdateInstaller(),
         mockUpdate: MockUpdateMode? = nil, appVersionLabel: String = "dev") {
        self.updateChecker = updateChecker
        self.updateInstaller = updateInstaller
        self.mockUpdate = mockUpdate
        self.appVersionLabel = appVersionLabel
        self.backend = backend
        self.host = host
        self.compatProvider = compatProvider
        self.limitsProvider = limitsProvider
        if !backend.isMock { backend.paths.ensureExists() }
    }

    var paths: AppPaths { backend.paths }

    // MARK: derived state

    var context: FlowContext {
        var c = FlowContext()
        c.checkFinished = checkFinished
        c.checkRows = checkRows
        c.skipCheck = skipCheck
        c.licenseLoaded = licenseState == .ready
        c.username = username; c.password = password; c.passwordAgain = passwordAgain
        c.spaceOK = spaceOK
        c.buildFinished = buildState == .finished
        c.selectedDisk = selectedDisk
        c.showFixed = showFixed
        c.backupTicked = backupTicked
        c.typedName = typedName
        c.writeFinished = writeState == .finished
        return c
    }

    var canAdvance: Bool { Flow.canAdvance(from: screen, context) }
    var isBusy: Bool { buildState == .running || writeState == .running || writeState == .waitingAdmin }
    var canGoBack: Bool { Flow.canGoBack(from: screen, running: isBusy) }
    /// The write cannot be cancelled, so closing the window is warned about.
    var isWriting: Bool { writeState == .running || writeState == .waitingAdmin }

    var selectedDisk: Disk? { allDisks.first { $0.id == selectedDiskID } }
    var offeredDisks: [Disk] { Safety.eligibleDisks(allDisks, showFixed: showFixed) }
    var orderedChecks: [CheckResult] {
        checkResults.sorted {
            (CheckResult.partOrder.firstIndex(of: $0.item) ?? 99) < (CheckResult.partOrder.firstIndex(of: $1.item) ?? 99)
        }
    }
    /// Verdicts from the hardware database once it is loaded, the core's own status until then.
    var verdicts: HardwareVerdicts {
        compat.map { HwdbVerdicts(compat: $0, host: host) } ?? EventStatusVerdicts()
    }
    var checkRows: [CheckRow] { verdicts.rows(for: orderedChecks) }
    var checkBlocked: Bool { checkFinished && Safety.checkBlocksNext(checkRows) }

    var usernameProblem: String? { username.isEmpty ? nil : Safety.usernameProblem(username) }
    var passwordProblem: String? { password.isEmpty && passwordAgain.isEmpty ? nil : Safety.passwordProblem(password, again: passwordAgain) }

    // MARK: updates

    var showUpdateBanner: Bool { UpdateGate.showBanner(available: availableUpdate != nil, later: updateLater, busy: isBusy) }

    /// At most one check at launch and one when Welcome shows (the second one is usually answered from the cache).
    func checkForUpdate() async {
        guard let updateChecker, updateChecksLeft > 0 else { return }
        updateChecksLeft -= 1
        if let found = await updateChecker.check() { availableUpdate = found }
    }

    func startUpdate() async {
        guard let update = availableUpdate, UpdateGate.canStart(busy: isBusy, working: updateState == .working) else { return }
        updateState = .working
        let outcome: UpdateOutcome
        switch mockUpdate {
        case .some(.succeed): outcome = .relaunching
        case .some(.fail): outcome = .openPage(update.page, reason: "this is a test of the fallback")
        case .none:
            outcome = await updateInstaller.install(update, appURL: Bundle.main.bundleURL, pid: ProcessInfo.processInfo.processIdentifier)
        }
        switch outcome {
        case .relaunching:
            if mockUpdate == nil { NSApp.terminate(nil) } else { availableUpdate = nil; updateState = .idle }
        case .openPage(let url, _):
            updateState = .openedPage
            if mockUpdate == nil { NSWorkspace.shared.open(url) }
        }
    }

    func dismissUpdate() { updateLater = true }

    // MARK: navigation

    func advance() {
        guard canAdvance, let next = screen.next else {
            if screen == .done { NSApp.terminate(nil) }
            return
        }
        go(to: next)
    }

    func back() {
        guard canGoBack, let prev = screen.previous else { return }
        screen = prev
    }

    func go(to s: Screen) {
        screen = s
        switch s {
        case .welcome, .done: break
        case .check: if !checkFinished && !checkRunning { Task { await runCheck() } }
        case .license: if licenseState != .ready && licenseState != .loading { Task { await loadLicense() } }
        case .account: refreshSpace()
        case .build: if buildState != .running && !(buildState == .finished && builtUser == username) { Task { await startBuild() } }
        case .stick: Task { await loadDisks() }
        case .confirm: backupTicked = false; typedName = ""
        case .write: Task { await startWrite() }
        }
    }

    func backToStick() {
        writeState = .idle
        writeActivity = Activity()
        recheckMessage = nil
        go(to: .stick)
    }

    // MARK: step 1 and 2: check

    func loadCompat() async { compat = await compatProvider.load() }

    func loadLimits() async { limitations = await limitsProvider.load() }

    func runCheck() async {
        checkRunning = true; checkFinished = false; checkError = nil; checkResults = []
        var summary = RunSummary()
        for await o in backend.start(.check, password: nil).outputs {
            summary.add(o)
            switch o {
            case .event(.check(let c)):
                checkResults.removeAll { $0.item == c.item }
                checkResults.append(c)
            default: break
            }
        }
        checkRunning = false
        if let f = summary.userFailure(.check) {
            checkError = f
        } else {
            checkFinished = true
        }
    }

    // MARK: step 3: license

    func loadLicense() async {
        licenseState = .loading
        let cmd = CoreCommand.showLicense(cache: paths.cache)
        var summary = RunSummary(), text: String?
        for await o in backend.start(cmd, password: nil).outputs {
            summary.add(o)
            if case .event(.license(_, let t)) = o { text = t }
        }
        if summary.succeeded(cmd), let text, !text.isEmpty {
            licenseText = text
            licenseState = .ready
        } else if let f = summary.userFailure(cmd) {
            licenseState = .failed(f)
        } else {
            licenseState = .failed(FailureMessages.failure(code: "license", text: "The license text did not arrive."))
        }
    }

    // MARK: step 4: account, download and build

    func refreshSpace() {
        freeBytes = backend.freeBytes(atOrAbove: paths.out)
        spaceOK = Safety.enoughSpace(freeBytes: freeBytes, doneEspExists: backend.doneEspExists(out: paths.out))
    }

    func applyBuild(_ e: CoreEvent) { buildActivity.apply(e) }

    func startBuild() async {
        buildState = .running
        buildActivity = Activity()
        buildEstimate = nil
        estimator = ETAEstimator()
        buildStarted = Date()
        keepAwake(true)
        defer { keepAwake(false) }
        let fetch = CoreCommand.fetch(cache: paths.cache)
        let build = CoreCommand.build(cache: paths.cache, out: paths.out, user: username, assets: backend.assetsPath)
        for (command, pw) in [(fetch, nil), (build, password)] as [(CoreCommand, String?)] {
            let run = backend.start(command, password: pw)
            buildRun = run
            var summary = RunSummary()
            for await o in run.outputs {
                summary.add(o)
                if case .event(let e) = o { noteBuild(e) }
            }
            buildRun = nil
            if summary.exit?.cancelled == true { buildState = .cancelled; return }
            if let f = summary.userFailure(command) { buildState = .failed(f); return }
        }
        buildActivity.finish()
        builtUser = username
        buildState = .finished
        // The password is not needed any more.
        password = ""; passwordAgain = ""
    }

    private func noteBuild(_ e: CoreEvent) {
        buildActivity.apply(e)
        let now = Date().timeIntervalSince(buildStarted)
        switch e {
        case .step: estimator.reset(); buildEstimate = nil
        case .progress:
            if let f = buildActivity.fraction { estimator.add(fraction: f, at: now) }
            buildEstimate = estimator.text(at: now)
        default: break
        }
    }

    /// Stops idle sleep while the build runs.
    private func keepAwake(_ on: Bool) {
        if on, awakeToken == nil, !backend.isMock {
            awakeToken = ProcessInfo.processInfo.beginActivity(options: [.idleSystemSleepDisabled, .userInitiated],
                                                               reason: "Building the Anathema installer stick")
        } else if !on, let token = awakeToken {
            ProcessInfo.processInfo.endActivity(token); awakeToken = nil
        }
    }

    func cancelBuild() { buildRun?.cancel() }

    // MARK: step 5: stick

    func loadDisks() async {
        disksLoading = true; disksError = nil
        var list: [Disk] = []
        var summary = RunSummary()
        for await o in backend.start(.disks, password: nil).outputs {
            summary.add(o)
            if case .event(.disk(let d)) = o { list.append(d) }
        }
        disksLoading = false
        if let f = summary.userFailure(.disks) { disksError = f; return }
        allDisks = list
        dropSelectionIfNotOffered()
    }

    private func dropSelectionIfNotOffered() {
        if let d = selectedDisk, !Safety.isEligible(d, showFixed: showFixed) { selectedDiskID = nil }
        if selectedDiskID != nil && selectedDisk == nil { selectedDiskID = nil }
    }

    // MARK: step 7: write

    func applyWrite(_ e: CoreEvent) { writeActivity.apply(e) }

    func startWrite() async {
        guard let disk = selectedDisk else { return }
        writeState = .running
        writeActivity = Activity()
        recheckMessage = nil

        // Right before writing: ask again, and stop if the disk is not the one the user saw.
        var current: [Disk] = []
        for await o in backend.start(.disks, password: nil).outputs {
            if case .event(.disk(let d)) = o { current.append(d) }
        }
        let verdict = Safety.recheck(selected: disk, current: current)
        if let message = Safety.recheckMessage(verdict) {
            recheckMessage = message
            writeState = .failed(UserFailure(message: message, todo: "Choose the stick again.", action: .chooseAnotherStick))
            return
        }

        let command = CoreCommand.writeStick(disk: disk.id, out: paths.out, allowFixed: !disk.removable)
        writeState = backend.isMock ? .running : .waitingAdmin
        var summary = RunSummary()
        for await o in backend.start(command, password: nil).outputs {
            summary.add(o)
            if case .event(let e) = o {
                if writeState == .waitingAdmin { writeState = .running }
                writeActivity.apply(e)
                if case .next(let steps) = e { nextSteps = steps }
            }
        }
        if summary.lastError?.code == "admin" || summary.exit?.adminRefused == true {
            writeState = .adminRefused
        } else if let f = summary.userFailure(command) {
            writeState = .failed(f)
        } else {
            writeActivity.finish()
            if nextSteps.isEmpty { nextSteps = Texts.nextSteps(storageUnsupported: Safety.storageUnsupported(checkResults)) }
            writeState = .finished
        }
    }

    // MARK: step 8: report

    func makeReport() async {
        reportRunning = true; reportError = nil; reportPath = nil
        let downloads = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Downloads").path
        let zip = backend.isMock ? "~/Downloads/Anathema report.zip" : downloads + "/Anathema report.zip"
        let cmd = CoreCommand.report(out: paths.out, zip: zip)
        var summary = RunSummary(), path: String?
        for await o in backend.start(cmd, password: nil).outputs {
            summary.add(o)
            if case .event(.report(let p, _)) = o { path = p }
        }
        reportRunning = false
        if let f = summary.userFailure(cmd) { reportError = f } else { reportPath = path ?? zip }
    }

    func revealReport() {
        guard let p = reportPath, !backend.isMock else { return }
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: p)])
    }

    func openAddHardware() {
        let url = Hwdb.issueURL(repo: Hwdb.repoURL, machine: MachineInfo(), parts: verdicts.parts(for: orderedChecks))
        if let u = URL(string: url) { NSWorkspace.shared.open(u) }
    }
}

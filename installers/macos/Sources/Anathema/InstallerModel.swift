import AppKit
import Observation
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
    /// The release has no good signature: nothing was installed, and the page is offered.
    case unsigned
}

enum AccountField { case user, password, repeatPassword }

enum MockUpdateMode { case succeed, fail }

enum LicenseState: Equatable {
    case idle, loading, ready
    case failed(UserFailure)
}

/// A modal dialog in the app's own style, shown as a sheet.
enum AppDialog: Equatable {
    case limitations, addHardware, stopBuilding, keepWriting, latestVersion, licenses
}

/// What the window shows besides the nine steps.
enum Page: Equatable {
    case steps, usbDrives
}

@MainActor
@Observable
final class InstallerModel {
    let backend: CoreBackend
    let compatProvider: CompatProvider
    let limitsProvider: LimitsProvider
    let updateChecker: UpdateChecker?
    let updateInstaller: UpdateInstaller
    /// `--mock-update`: the install is pretended. `--mock-update=fail` pretends it failed.
    let mockUpdate: MockUpdateMode?
    let appVersionLabel: String
    let host: HostCPU

    var screen: Screen = .welcome

    // welcome and check
    var limitations: [LimitItem] = []
    var checkResults: [CheckResult] = []
    var checkRunning = false
    var checkFinished = false
    var checkError: UserFailure?
    /// The core said it is looking at a Mac, not at the PC that will boot the drive.
    var checkedThisMac = false
    var skipCheck = false
    /// Snapshots only: the part whose Details start open.
    @ObservationIgnored var openDetailsItem: String?
    var compat: Compat?

    // updates
    var availableUpdate: AvailableUpdate?
    var updateLater = false
    var updateState: UpdateState = .idle
    @ObservationIgnored private var updateChecksLeft = 2

    // license
    var licenseText = ""
    var licenseState: LicenseState = .idle
    /// Apple's build id, when the core has said it. Shown beside `macOS 27.3`.
    var licenseBuild: String?

    // account
    var username = ""
    var password = ""
    var passwordAgain = ""
    var freeBytes: Int64?
    var spaceOK = false
    var spaceChecked = false
    var compilerOK = true
    /// Which fields were edited or left, and whether the quiet period has passed (DESIGN.md 6.4).
    var touched: Set<AccountField> = []
    var problemRevealed = false
    @ObservationIgnored private var validation: Task<Void, Never>?

    // build
    var buildState: RunState = .idle
    var buildActivity = Activity(imageOnly: true)
    /// "about N minutes left", or nil while there is not enough data to guess.
    var buildEstimate: String?
    @ObservationIgnored private var estimator = ETAEstimator()
    @ObservationIgnored private var buildStarted = Date()
    @ObservationIgnored private var awakeToken: NSObjectProtocol?
    private var builtUser: String?
    /// The login the installer was built with, for the Done screen.
    var builtUsername: String? { builtUser }
    func builtUserForSnapshot(_ u: String) { builtUser = u }

    // stick
    var allDisks: [Disk] = []
    var disksLoading = false
    var disksError: UserFailure?
    var showFixed = false
    var selectedDiskID: String?

    // confirm and write
    var backupTicked = false
    var typedName = ""
    var writeState: RunState = .idle
    var writeActivity = Activity()
    var recheckMessage: String?
    var nextSteps: [String] = []

    // done
    var reportPath: String?
    var reportError: UserFailure?
    var reportRunning = false

    @ObservationIgnored private var buildRun: CoreRun?

    // window state
    var page: Page = .steps
    var dialog: AppDialog?
    /// "Stopping…" on the Cancel button after it was pressed.
    var stopping = false
    /// Set once the person confirmed stopping the build from the close button or Quit, so quitting goes through.
    var mayQuit = false
    /// The size of the finished installer, measured when the build ends.
    var installerBytes: Int?
    /// How long the full bar shows before the Write screen moves on by itself.
    @ObservationIgnored var finishDelay: Duration = .seconds(1)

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
    var coreMissing: Bool { backend is MissingCoreBackend }

    // MARK: account line

    var freeText: String { freeBytes.map { Safety.formatSize(Int($0)) } ?? "an unknown amount" }
    var needText: String { Safety.formatSize(Int(Safety.requiredFreeBytes)) }

    /// The one line under the fields: a problem after a pause or on leaving a field, the reassurance when all is well.
    var accountLine: (text: String?, isGood: Bool) {
        if Flow.accountValidNow(username: username, password: password, again: passwordAgain) { return (Texts.passwordStays, true) }
        guard problemRevealed else { return (nil, false) }
        if touched.contains(.user), let p = usernameProblem { return (p, false) }
        if touched.contains(.password) || touched.contains(.repeatPassword),
           let p = Safety.passwordProblem(password, again: passwordAgain) { return (p, false) }
        return (nil, false)
    }

    /// Hides the problem while the person is mid-word and shows it after 600 ms of quiet.
    func accountEdited(_ f: AccountField) {
        touched.insert(f)
        problemRevealed = false
        validation?.cancel()
        validation = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(600))
            if !Task.isCancelled { self?.problemRevealed = true }
        }
    }

    func accountBlurred(_ f: AccountField) {
        guard touched.contains(f) else { return }
        validation?.cancel()
        problemRevealed = true
    }

    // MARK: disks watching

    var listedDisks: [Disk] { Safety.listedDisks(allDisks, showFixed: showFixed) }
    @ObservationIgnored private var diskDebounce: Task<Void, Never>?

    /// A drive was plugged in or taken out: read the list again once things settle.
    func disksChanged() {
        guard screen == .stick || page == .usbDrives, !disksLoading else { return }
        diskDebounce?.cancel()
        diskDebounce = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(700))
            if !Task.isCancelled { await self?.loadDisks() }
        }
    }

    // MARK: derived state

    var context: FlowContext {
        var c = FlowContext()
        c.checkFinished = checkFinished
        c.checkRows = checkRows
        c.skipCheck = skipCheck
        c.licenseLoaded = licenseState == .ready
        c.username = username; c.password = password; c.passwordAgain = passwordAgain
        c.spaceOK = spaceOK && compilerOK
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
    /// What the Check screen lists: one row for parts that read the same.
    var checkGroups: [CheckRow] { CheckRow.grouped(checkRows) }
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
        case .unsigned:
            updateState = .unsigned
        }
    }

    /// The button beside the "isn't signed" message.
    func openUpdatePage() {
        guard let page = availableUpdate?.page else { return }
        updateState = .openedPage
        if mockUpdate == nil { NSWorkspace.shared.open(page) }
    }

    func dismissUpdate() { updateLater = true }

    /// "Check for Updates…" in the app menu: the banner when there is one, a dialog when there is not.
    func checkForUpdateNow() async {
        guard !isBusy else { return }
        updateLater = false
        if let updateChecker, let found = await updateChecker.check() { availableUpdate = found }
        if availableUpdate == nil { dialog = .latestVersion }
    }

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
        // The password is wiped when the person leaves the account step backwards or comes back to it.
        if screen == .account || prev == .account { clearPasswords() }
        screen = prev
    }

    /// "Stop build" in the close or quit dialog: the build is cancelled, then the app quits.
    func stopBuildAndQuit() {
        mayQuit = true
        dialog = nil
        cancelBuild()
        NSApp.terminate(nil)
    }

    func clearPasswords() { password = ""; passwordAgain = "" }

    /// "Back to account" after a cancelled build: the password was not kept.
    func backToAccount() {
        buildState = .idle
        clearPasswords()
        go(to: .account)
    }

    /// The Escape key: Back where Back exists and is safe, nothing on Build, Write and Done.
    func escape() {
        if dialog != nil { return }
        if page != .steps { page = .steps; return }
        guard screen != .build, canGoBack else { return }
        back()
    }

    // MARK: pages and links

    func showPage(_ p: Page) {
        page = p
        if p == .usbDrives { Task { await loadDisks() } }
    }

    /// Anything that opens a link goes to the default browser, after the link is checked to be on github.com.
    func openLink(_ url: URL) {
        guard url.scheme == "https", url.host == "github.com" || url.host?.hasSuffix(".github.com") == true else { return }
        if !backend.isMock { NSWorkspace.shared.open(url) }
    }

    func openFAQ() { openLink(Links.faq) }
    func openInstallGuide() { openLink(Links.installGuide) }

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

    /// After a failed write. `go(to:)` clears the tick and the typed name.
    func backToConfirm() {
        writeState = .idle
        writeActivity = Activity()
        recheckMessage = nil
        go(to: .confirm)
    }

    // MARK: step 1 and 2: check

    func loadCompat() async { compat = await compatProvider.load() }

    func loadLimits() async { limitations = await limitsProvider.load() }

    func runCheck() async {
        checkRunning = true; checkFinished = false; checkError = nil; checkResults = []; checkedThisMac = false
        var summary = RunSummary()
        for await o in backend.start(.check, password: nil).outputs {
            summary.add(o)
            switch o {
            // Several parts of one kind (two storage controllers) are all kept.
            case .event(.check(let c)): checkResults.append(c)
            // The only thing `check` warns about is being run on a Mac.
            case .event(.warn): checkedThisMac = true
            default: break
            }
        }
        checkRunning = false
        if let f = summary.userFailure(.check) {
            checkError = f
        } else {
            checkFinished = true
            // A Mac only builds the drive, so its own processor must not block: the drive is for another PC.
            if checkedThisMac { skipCheck = true }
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
            if case .event(.fetched(_, let b)) = o { licenseBuild = b }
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
        spaceChecked = true
        let built = backend.doneEspExists(out: paths.out)
        spaceOK = Safety.enoughSpace(freeBytes: freeBytes, doneEspExists: built)
        compilerOK = built || backend.compilerAvailable()
    }

    func applyBuild(_ e: CoreEvent) { buildActivity.apply(e) }

    func startBuild() async {
        buildState = .running
        stopping = false
        buildActivity = Activity(imageOnly: true)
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
            if summary.exit?.cancelled == true { stopping = false; clearPasswords(); buildState = .cancelled; return }
            if let f = summary.userFailure(command) { buildState = .failed(f); return }
        }
        buildActivity.finish()
        builtUser = username
        let (backend, out) = (self.backend, paths.out)
        installerBytes = await Task.detached { backend.installerBytes(out: out) }.value
        buildState = .finished
        // The password is not needed any more.
        password = ""; passwordAgain = ""
    }

    private func noteBuild(_ e: CoreEvent) {
        buildActivity.apply(e)
        if case .fetched(_, let build) = e, !build.isEmpty { licenseBuild = build }
        let now = Date().timeIntervalSince(buildStarted)
        switch e {
        case .step: estimator.reset(); buildEstimate = nil
        case .progress:
            if let f = buildActivity.fraction { estimator.add(fraction: f, at: now) }
            buildEstimate = estimator.text(at: now)
        default: break
        }
    }

    /// Stops idle sleep while the build or the write runs.
    private func keepAwake(_ on: Bool, reason: String = "Building the Anathema installer") {
        if on, awakeToken == nil, !backend.isMock {
            awakeToken = ProcessInfo.processInfo.beginActivity(options: [.idleSystemSleepDisabled, .userInitiated], reason: reason)
        } else if !on, let token = awakeToken {
            ProcessInfo.processInfo.endActivity(token); awakeToken = nil
        }
    }

    func cancelBuild() {
        guard buildState == .running else { return }
        stopping = true
        buildRun?.cancel()
    }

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

    func dropSelectionIfNotOffered() {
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
            writeState = .failed(FailureMessages.failure(code: Safety.recheckCode(verdict), text: message))
            return
        }

        let command = CoreCommand.writeStick(disk: disk.id, out: paths.out, allowFixed: !disk.removable)
        keepAwake(true, reason: "Writing the Anathema installer to a USB drive")
        defer { keepAwake(false) }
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
            // One second at 100 percent, then the next screen by itself.
            try? await Task.sleep(for: finishDelay)
            if screen == .write, writeState == .finished { go(to: .done) }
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
        if let u = URL(string: url) { openLink(u) }
    }
}

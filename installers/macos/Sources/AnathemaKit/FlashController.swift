import Foundation
import Observation

public enum Stage: Int, CaseIterable, Sendable {
    case welcome, fetch, drives, confirm, write, done

    public var title: String { Texts.stepNames[rawValue] }
    public var headline: String { Texts.headlines[rawValue] }
}

public enum AppDialog: Hashable, Sendable { case keepWriting, licenses }

/// The whole flow of FLASHER.md, with no views in it: the windows only show it and press its buttons.
@MainActor @Observable
public final class FlashController {
    public struct Image: Equatable, Sendable {
        public var path: String
        public var sha256: String
        public var version: String
    }

    /// What `macos-info` said the copy of macOS needs, in bytes.
    public struct MacOSInfo: Equatable, Sendable {
        public var download: Int
        /// The smallest drive that will do.
        public var drive: Int
    }

    private let runner: FlashRunning?
    private let cacheDirectory: String

    public private(set) var stage = Stage.welcome
    public private(set) var fetchActivity = Activity()
    public private(set) var writeActivity = Activity()
    /// Why the current stage stopped, in plain words.
    public private(set) var failure: UserFailure?
    /// Only drives the helper marked `ok`.
    public private(set) var drives: [Drive] = []
    /// Plugged in, but they look like another drive.
    public private(set) var alike: [Drive] = []
    public private(set) var drivesLoaded = false
    public private(set) var selected: Drive?
    public var typedName = ""
    /// A line above the drive list, for example after the drive changed.
    public private(set) var notice: String?
    public private(set) var image: Image?
    public private(set) var waitingAdmin = false
    public private(set) var writing = false
    public private(set) var adminRefused = false
    public private(set) var nextSteps: [String] = []
    public var dialog: AppDialog?
    /// Nil until asked, and when the copy is not offered (also by a helper too old to know it).
    public private(set) var macOS: MacOSInfo?
    public private(set) var wantsMacOS = false
    /// The downloaded copy. Kept when the box is unticked, so ticking it again downloads nothing.
    public private(set) var macOSPath: String?
    /// The drive that was chosen, while its copy downloads (or after that failed).
    public private(set) var copyingFor: Drive?
    public private(set) var copyActivity = Activity()
    public private(set) var copyFailure: UserFailure?
    /// The write stopped after the installer itself was written and checked.
    public private(set) var copyWriteFailed = false

    /// "Erase and write" was pressed and the drives are being looked at once more.
    public private(set) var checking = false

    private var askedMacOS = false
    private var copyRun: FlashRun?
    private var currentRun: FlashRun?
    private var refreshing = false

    public init(runner: FlashRunning?, cacheDirectory: String = Flasher.cacheDirectory) {
        self.runner = runner
        self.cacheDirectory = cacheDirectory
    }

    public var helperMissing: Bool { runner == nil }

    /// Enough typed to press "Erase and write".
    public var canErase: Bool {
        guard stage == .confirm, !checking, !writing, let selected else { return false }
        return Safety.nameMatches(typed: typedName, drive: selected)
    }

    // MARK: summary of one child

    private struct Summary {
        var exit: ExitInfo?
        var error: (code: String, text: String, hint: String, details: String)?
        /// the last step it announced
        var step = ""
        var done = false
        var fetched: Image?
        var next: [String] = []
        var drives: [Drive] = []
        var macOS: MacOSInfo?
        var macOSPath: String?
    }

    private func collect(_ run: FlashRun, onEvent: (FlashEvent) -> Void = { _ in }) async -> Summary {
        var s = Summary()
        currentRun = run
        await withTaskCancellationHandler {
            for await output in run.outputs {
                switch output {
                case .exited(let info): s.exit = info
                case .event(let e):
                    onEvent(e)
                    switch e {
                    case .error(let code, let text, let hint, let details, _): s.error = (code, text, hint, details)
                    case .step(let id, _): s.step = id
                    case .done: s.done = true
                    case .fetched(let path, let sha, let version): s.fetched = Image(path: path, sha256: sha, version: version)
                    case .next(let steps): s.next = steps
                    case .disk(let d): s.drives.append(d)
                    case .macos(let available, _, let download, let drive):
                        s.macOS = available ? MacOSInfo(download: download, drive: drive) : nil
                    case .macosFetched(let path, _): s.macOSPath = path
                    default: break
                    }
                }
            }
        } onCancel: { run.cancel() }
        currentRun = nil
        return s
    }

    private func failure(from s: Summary) -> UserFailure {
        guard let exit = s.exit else { return FailureMessages.failure(code: nil) }
        if exit.adminRefused { return FailureMessages.failure(code: "admin", exitCode: exit.code, stderrTail: exit.stderrTail) }
        var f = s.error.map { FailureMessages.failure(code: $0.code, text: $0.text, hint: $0.hint, details: $0.details, exitCode: exit.code, stderrTail: exit.stderrTail) }
            ?? FailureMessages.failure(code: nil, exitCode: exit.code, stderrTail: exit.stderrTail)
        // it ended without saying why: the drive was cleared when the write step was announced
        if s.error == nil, ["write", "readback", "write-macos", "readback-macos", "table"].contains(s.step) { f.todo = Texts.stoppedWhileWriting }
        // what a person sends starts with what it ran on
        var head = ["Anathema \(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")", "macOS \(ProcessInfo.processInfo.operatingSystemVersionString)"]
        if let d = selected { head.append("\(Safety.name(for: d)) \(Safety.formatSize(d.size))") }
        if !s.step.isEmpty { head.append("step: \(s.step)") }
        f.details = head.joined(separator: ", ") + "\n" + f.details
        return f
    }

    private func keepAwake(_ reason: String) -> NSObjectProtocol {
        ProcessInfo.processInfo.beginActivity(options: [.idleSystemSleepDisabled, .userInitiated], reason: reason)
    }

    // MARK: 1 and 2: welcome, getting the installer

    /// "Begin": gets the installer, then moves on to the drives.
    public func begin() async {
        guard runner != nil else { failure = FailureMessages.failure(code: "missing-helper"); return }
        stage = .fetch
        await fetch()
    }

    public func fetch() async {
        guard let runner else { return }
        failure = nil
        fetchActivity = Activity()
        macOSPath = nil
        let token = keepAwake("Downloading the installer")
        defer { ProcessInfo.processInfo.endActivity(token) }
        let s = await collect(runner.run(["fetch", "--json", "--cache", cacheDirectory])) { [self] in fetchActivity.apply($0) }
        if s.exit?.cancelled == true { stage = .welcome; return }
        if let fetched = s.fetched, s.exit?.code == 0 {
            fetchActivity.finish()
            image = fetched
            stage = .drives
        } else {
            failure = failure(from: s)
        }
    }

    /// Stops the download (it resumes next time) and goes back to the start.
    public func cancelFetch() { currentRun?.cancel() }

    // MARK: 3: choose a drive

    public func refreshDrives() async {
        guard let runner, !refreshing, stage == .drives else { return }
        refreshing = true
        defer { refreshing = false }
        if !askedMacOS {
            // No network. A helper that does not know the command exits with an error: not offered.
            let info = await collect(runner.run(["macos-info", "--json"]))
            guard info.exit?.cancelled != true, stage == .drives else { return }
            askedMacOS = true
            if info.exit?.code == 0 { macOS = info.macOS }
        }
        let s = await collect(runner.run(["disks", "--json"]))
        guard s.exit?.cancelled != true, stage == .drives else { return }
        if s.exit?.code == 0 {
            drives = Safety.listed(s.drives)
            alike = Safety.alike(s.drives)
            drivesLoaded = true
            failure = nil
        } else {
            failure = failure(from: s)
        }
    }

    /// Looks again every `interval` until the caller's task is cancelled (the drive screen going away).
    public func pollDrives(interval: Duration = .seconds(2)) async {
        while !Task.isCancelled {
            await refreshDrives()
            try? await Task.sleep(for: interval)
        }
    }

    public func setWantsMacOS(_ on: Bool) {
        guard stage == .drives, copyingFor == nil else { return }
        wantsMacOS = on && macOS != nil
    }

    /// The copy is wanted and this drive cannot hold it.
    public func tooSmall(_ drive: Drive) -> Bool {
        guard wantsMacOS, let macOS else { return false }
        return drive.size < macOS.drive
    }

    /// A drive was chosen: on to Confirm, downloading the copy first when it is wanted and not here yet.
    public func choose(_ drive: Drive) async {
        if wantsMacOS && macOSPath == nil { await fetchCopy(for: drive) } else { select(drive) }
    }

    /// Also "Try again": the helper carries on with the download by itself.
    public func fetchCopy(for drive: Drive) async {
        guard let runner, stage == .drives, drive.ok, !tooSmall(drive), copyRun == nil else { return }
        copyingFor = drive
        copyFailure = nil
        copyActivity = Activity()
        notice = nil
        let token = keepAwake("Downloading macOS")
        defer { ProcessInfo.processInfo.endActivity(token) }
        let run = runner.run(["fetch", "--json", "--cache", cacheDirectory, "--macos"])
        copyRun = run
        let s = await collect(run) { [self] in copyActivity.apply($0) }
        copyRun = nil
        if s.exit?.cancelled == true { copyingFor = nil; return }
        if let path = s.macOSPath, s.exit?.code == 0 {
            if let fetched = s.fetched { image = fetched }
            copyActivity.finish()
            macOSPath = path
            copyingFor = nil
            select(drive)
        } else if let e = s.error, e.code.hasPrefix("macos") {
            // Past the installer: the helper's own words are about macOS, the table's are not.
            copyFailure = UserFailure(message: e.text, todo: e.hint, action: .tryAgain, details: failure(from: s).details)
        } else {
            copyFailure = failure(from: s)
        }
    }

    /// Stops the download (it resumes next time), or puts away its failure: back to the drives.
    public func cancelCopy() {
        if let copyRun { copyRun.cancel(); return }
        copyingFor = nil
        copyFailure = nil
    }

    public func select(_ drive: Drive) {
        guard drive.ok, stage == .drives, copyingFor == nil, !tooSmall(drive),
              !wantsMacOS || macOSPath != nil else { return }
        selected = drive
        typedName = ""
        notice = nil
        failure = nil
        stage = .confirm
    }

    public func backToDrives() {
        guard !writing else { return }
        selected = nil
        typedName = ""
        failure = nil
        stage = .drives
    }

    public func backToConfirm() {
        guard !writing, selected != nil else { return backToDrives() }
        typedName = ""
        failure = nil
        stage = .confirm
    }

    // MARK: 4 and 5: confirm, write

    /// "Erase and write": looks at the drives once more, then writes with administrator rights.
    public func erase() async {
        guard let runner, canErase, let picked = selected, image != nil else { return }
        checking = true
        let s = await collect(runner.run(["disks", "--json"]))
        checking = false
        // Back was pressed, or another drive chosen, while the list was read
        guard stage == .confirm, selected == picked else { return }
        let current = s.exit?.code == 0 ? s.drives : []
        guard Safety.recheck(selected: picked, current: current) == .same else {
            drives = Safety.listed(current)
            alike = Safety.alike(current)
            drivesLoaded = true
            selected = nil
            typedName = ""
            notice = Texts.driveChanged
            stage = .drives
            return
        }
        await runWrite()
    }

    /// Also the way back after a declined administrator prompt: nothing was written, the confirmation still stands.
    public func runWrite() async {
        guard !writing, let runner, let picked = selected, let image,
              Safety.nameMatches(typed: typedName, drive: picked) else { return }
        stage = .write
        failure = nil
        adminRefused = false
        copyWriteFailed = false
        writeActivity = Activity()
        waitingAdmin = true
        writing = true
        let token = keepAwake("Writing the USB drive")
        defer { ProcessInfo.processInfo.endActivity(token) }
        let args = Elevation.writeArguments(image: image.path, sha256: image.sha256, drive: picked,
                                            macOS: wantsMacOS ? macOSPath : nil)
        let s = await collect(runner.runElevated(args)) { [self] in
            waitingAdmin = false
            writeActivity.apply($0)
        }
        waitingAdmin = false
        writing = false
        if s.exit?.code == 0, s.done {
            writeActivity.finish()
            nextSteps = s.next.isEmpty ? Texts.fallbackNextSteps : s.next
            stage = .done
        } else {
            var f = failure(from: s)
            // what the helper logged, such as where the read back differed, goes with the details a person sends
            if !writeActivity.logs.isEmpty { f.details = (writeActivity.logs + [f.details]).joined(separator: "\n") }
            adminRefused = s.exit?.adminRefused == true || s.error?.code == "admin"
            // The downloaded copy was refused: choosing the drive again fetches it again.
            if s.error?.code == "macos-pack" { macOSPath = nil }
            // `macos` only: after `macos-table` the drive is not a good installer.
            if let e = s.error, e.code == "macos" {
                // The installer is already good: the helper says so, and its words are shown as they are.
                copyWriteFailed = true
                f = UserFailure(message: e.text, todo: e.hint, action: .confirmAgain, details: f.details)
            } else if s.error?.code == "too-small", wantsMacOS, let macOS {
                f.todo = Texts.macTooSmallTodo(drive: Safety.soldSize(macOS.drive))
            }
            failure = f.afterWrite
        }
    }

    /// The primary button of a failure: what the failure's action says, for the stage it happened in.
    public func performFailureAction() async {
        guard let failure else { return }
        switch (stage, failure.action) {
        case (.fetch, _): await fetch()
        case (.welcome, _): break
        case (.drives, _): self.failure = nil; await refreshDrives()
        case (.write, _) where adminRefused: await runWrite()
        case (_, .confirmAgain): backToConfirm()
        case (_, .tryAgain): backToConfirm()
        case (_, .chooseAnotherDrive), (_, .goBack): backToDrives()
        }
    }

    // MARK: auto mode

    /// The whole flow with no clicks, for CI: first drive, its name typed, written. 0 at Done, 1 on any failure.
    public func autorun(report: (String) -> Void = { print($0) }) async -> Int32 {
        await begin()
        guard stage == .drives else { report(failure?.message ?? "Could not get the installer."); return 1 }
        await refreshDrives()
        guard let first = drives.first else { report(failure?.message ?? Texts.noDrives); return 1 }
        // Only the plain file a debug helper lists in place of a drive. Nobody confirms anything here, so never a real one.
        guard first.id == "testfile" else { report("Auto mode only writes the test drive. Nothing was written."); return 1 }
        select(first)
        typedName = first.confirm
        await erase()
        guard stage == .done else { report(failure?.message ?? notice ?? "Writing did not finish."); return 1 }
        report(Texts.doneState(name: Safety.name(for: first)))
        for (i, step) in nextSteps.enumerated() { report("\(i + 1). \(step)") }
        return 0
    }
}

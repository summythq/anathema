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

    private var currentRun: FlashRun?
    private var refreshing = false

    public init(runner: FlashRunning?, cacheDirectory: String = Flasher.cacheDirectory) {
        self.runner = runner
        self.cacheDirectory = cacheDirectory
    }

    public var helperMissing: Bool { runner == nil }

    /// Enough typed to press "Erase and write".
    public var canErase: Bool {
        guard stage == .confirm, let selected else { return false }
        return Safety.nameMatches(typed: typedName, drive: selected)
    }

    // MARK: summary of one child

    private struct Summary {
        var exit: ExitInfo?
        var error: (code: String, text: String, hint: String)?
        var done = false
        var fetched: Image?
        var next: [String] = []
        var drives: [Drive] = []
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
                    case .error(let code, let text, let hint): s.error = (code, text, hint)
                    case .done: s.done = true
                    case .fetched(let path, let sha, let version): s.fetched = Image(path: path, sha256: sha, version: version)
                    case .next(let steps): s.next = steps
                    case .disk(let d): s.drives.append(d)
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
        if let e = s.error { return FailureMessages.failure(code: e.code, text: e.text, hint: e.hint, exitCode: exit.code, stderrTail: exit.stderrTail) }
        return FailureMessages.failure(code: nil, exitCode: exit.code, stderrTail: exit.stderrTail)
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

    public func select(_ drive: Drive) {
        guard drive.ok, stage == .drives else { return }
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
        let s = await collect(runner.run(["disks", "--json"]))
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
        guard let runner, let picked = selected, let image,
              Safety.nameMatches(typed: typedName, drive: picked) else { return }
        stage = .write
        failure = nil
        adminRefused = false
        writeActivity = Activity()
        waitingAdmin = true
        writing = true
        let token = keepAwake("Writing the USB drive")
        defer { ProcessInfo.processInfo.endActivity(token) }
        let args = Elevation.writeArguments(image: image.path, sha256: image.sha256, drive: picked)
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
            let f = failure(from: s)
            adminRefused = s.exit?.adminRefused == true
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
        select(first)
        typedName = first.confirm
        await erase()
        guard stage == .done else { report(failure?.message ?? notice ?? "Writing did not finish."); return 1 }
        report(Texts.doneState(name: Safety.name(for: first)))
        for (i, step) in nextSteps.enumerated() { report("\(i + 1). \(step)") }
        return 0
    }
}

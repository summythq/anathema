import Foundation
import AnathemaKit

/// Where an update of the app itself is. `idle` means the Updates screen shows the result of the check.
enum AppInstallPhase: Equatable, Sendable {
    case idle
    case preparing
    case needsApproval
    case downloading(done: Int, total: Int)
    case verifying
    case installing(step: String?, progress: Double)
    case relaunching
    case failed(UpdateFailure)

    var busy: Bool {
        switch self {
        case .preparing, .downloading, .verifying, .installing, .relaunching: return true
        default: return false
        }
    }
}

extension UpdateFailure {
    static func full(needs: Int?, details: String, retry: HelperAction) -> UpdateFailure {
        let space = needs.map { "at least \(Safety.formatSize($0))" } ?? "some space"
        return UpdateFailure(message: StageError.full(needs: needs).plain, todo: "Nothing was installed. Free up \(space), then try again.",
                             details: details, retry: retry)
    }
}

extension CompanionModel {
    /// The new version of the app, while it is offered.
    var appOffer: AvailableUpdate? { if case .available(let u) = appStatus { return u } else { return nil } }

    /// Something waits on the Updates screen: the sidebar marks it, and the screen does not say "up to date".
    var somethingNew: Bool {
        if case .available = update { return true }
        return appOffer != nil
    }

    /// Only the app has something new: then the screen is about that, not about being up to date.
    var appLeads: Bool { update == .upToDate && (appOffer != nil || appInstall != .idle) }

    /// Only administrators may ask the helper for something, so only they can write into its folder. Someone else is told
    /// before the download. A missing folder is another problem, which the install itself reports.
    var needsAdmin: Bool {
        guard let path = services?.channel.paths.requests.path else { return false }
        return FileManager.default.fileExists(atPath: path) && !FileManager.default.isWritableFile(atPath: path)
    }

    /// The same kind of check as for the system, against the `app-v` releases. Nothing is downloaded.
    func checkForAppUpdate(manual: Bool) async {
        guard let appChecker, !busy, !appRetryHeld else { return }
        if manual { appStatus = .checking; appInstall = .idle }
        switch await appChecker.outcome(useCache: !manual) {
        case .available(let u): appStatus = .available(u)
        case .upToDate: appStatus = .upToDate
        case .failed: appStatus = manual ? .couldNotCheck : .unchecked
        }
    }

    /// Downloads and verifies the new app, has the root helper put it in place, then opens it and quits.
    func installAppUpdate() async {
        guard let services, case .available(let u) = appStatus, !busy, !appRetryHeld, !needsAdmin else { return }
        notice = nil
        appInstall = .preparing
        switch services.helper.prepare() {
        case .ready: break
        case .needsApproval: appInstall = .needsApproval; return
        case .unavailable(let why):
            appInstall = .failed(UpdateFailure(message: "Anathema could not start the update.", todo: "Restart your Mac and try again.", details: why))
            return
        }
        do {
            let staged = try await services.stager.stage(
                assets: u.assets ?? [], expectedVersion: u.version, installed: appVersion, kind: SystemUpdate.appKind,
                into: services.cacheRoot.appendingPathComponent("app-\(u.version)", isDirectory: true)
            ) { [self] p in await appStageProgress(p) }
            try await clearance(appChecker, for: u.version).write(into: staged.dir)
            appInstall = .installing(step: nil, progress: 0)
            let (_, at) = try services.channel.write(HelperRequest(action: .applyApp, staged: staged.dir.path))
            let end = try await services.channel.wait(for: .applyApp, since: at) { [self] s in await appHelperProgress(s) }
            guard end.state == .relaunch || end.state == .done else {
                // the system's own words for a full drive, as the helper passes them on
                if end.message.contains("os error 28") || end.message.contains("No space left") {
                    appInstall = .failed(.full(needs: nil, details: end.message, retry: .applyApp))
                    return
                }
                // the helper's own words when it is about a withdrawn update
                let refusals = [RevocationError.withdrawn.plain, RevocationError.unavailable("").plain]
                appInstall = .failed(UpdateFailure(message: refusals.contains(end.message) ? end.message : "The app could not be updated.",
                                                   todo: "Press Try again. If it keeps happening, tell us in Report.",
                                                   details: end.message.isEmpty ? "state: \(end.state.rawValue)" : end.message))
                return
            }
            appInstall = .relaunching
            if await services.app.openNewInstance() {
                services.app.quit()
            } else {
                // The helper waits for the new app and puts this one back when it does not show up.
                appInstall = .failed(UpdateFailure(message: "The new version of the app could not be opened.",
                                                   todo: "Your previous version will be put back in about two minutes.",
                                                   details: "macOS did not open /Applications/Anathema.app"))
                appRetryHeld = true
                Task {
                    await services.wait(120)
                    appRetryHeld = false
                }
            }
        } catch is CancellationError {
            appInstall = .idle
        } catch {
            if error as? RevocationError == .withdrawn { appStatus = .unchecked }
            appInstall = .failed(Self.failure(error, retry: .applyApp))
        }
    }

    func tryAppUpdateAgain() async {
        guard !appRetryHeld else { return }
        appInstall = .idle
        if case .available = appStatus { await installAppUpdate() } else { await checkForAppUpdate(manual: true) }
    }

    private func appStageProgress(_ p: StageProgress) {
        switch p {
        case .verifyingManifest, .verifyingFiles: appInstall = .verifying
        case .downloading(let done, let total): appInstall = .downloading(done: done, total: total)
        }
    }

    private func appHelperProgress(_ s: HelperStatus) {
        if s.state == .working { appInstall = .installing(step: s.step, progress: s.progress) }
    }

    /// After an app update the helper keeps the new app only if it says it started.
    func confirmLaunch() {
        guard let paths = services?.channel.paths, let data = try? Data(contentsOf: paths.appPending),
              let pending = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              pending["version"] as? String == appVersion else { return }
        // written under another dot name and renamed, so the helper reads all of it or nothing
        let tmp = paths.requests.appendingPathComponent(".\(UUID().uuidString.lowercased()).tmp")
        guard (try? Data(appVersion.utf8).write(to: tmp)) != nil else { return }
        guard rename(tmp.path, paths.launchedMarker.path) == 0 else { try? FileManager.default.removeItem(at: tmp); return }
        Task { await startNewHelper() }
    }

    /// The old helper puts the new one in place as its last step and ends. What the new one has to repair on this Mac
    /// (the rights of the home folders, for one) would then wait for the next restart. launchd starts it for any file in
    /// its folder, and it takes a dot file for a request still being written: it does what it does at every start, no more.
    func startNewHelper() async {
        guard let services else { return }
        let paths = services.channel.paths, fm = FileManager.default
        var waited = 0.0
        while fm.fileExists(atPath: paths.appPending.path) {
            guard waited < 60 else { return }
            await services.wait(0.5); waited += 0.5
        }
        let bell = paths.requests.appendingPathComponent(".\(UUID().uuidString.lowercased()).tmp")
        guard (try? Data().write(to: bell)) != nil else { return }
        // launchd leaves ten seconds between two starts. If the app quits before, the helper clears the file itself.
        await services.wait(15)
        try? fm.removeItem(at: bell)
    }
}

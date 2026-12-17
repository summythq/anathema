import Foundation
import AnathemaKit

/// The matching drivers of a release.
struct DriverOffer: Equatable, Sendable {
    var update: AvailableUpdate
    var files: [UpdateFile]
    var names: [String] { files.map { String($0.name.dropLast(".kext.tar".count)) } }
}

enum DriversStatus: Equatable, Sendable {
    case unchecked, checking
    /// Nothing new that fits this PC.
    case nothingNew
    case available(DriverOffer)
    case couldNotCheck
}

/// Leaving something on the boot partition for Anathema Installer. `ready` means it is there.
enum HandoffPhase: Equatable, Sendable {
    case idle
    case preparing
    case needsApproval
    case downloading(done: Int, total: Int)
    case working(step: String?, progress: Double)
    case ready
    case failed(UpdateFailure)

    var busy: Bool {
        switch self {
        case .preparing, .downloading, .working: return true
        default: return false
        }
    }
}

private enum Handoff: Sendable { case drivers, build }

extension CompanionModel {
    var driversEnabled: Bool { prefs.driverUpdates }
    var buildUpdatesEnabled: Bool { prefs.buildUpdates }

    var wantedBuild: String? {
        get { access(keyPath: \.wantedBuild); return prefs.wantedBuild }
        set { withMutation(keyPath: \.wantedBuild) { prefs.wantedBuild = newValue } }
    }

    /// The build handoff as it stands: ready while a build is wanted, unless another one is on offer.
    func resetBuild() {
        // this Mac runs it now, so the installer is done with it
        if wantedBuild != nil && wantedBuild == info.macOSBuild { wantedBuild = nil }
        let offered = buildOffer?.build
        buildPhase = wantedBuild != nil && (offered == nil || offered == wantedBuild) ? .ready : .idle
    }

    /// The drivers handoff after "Not now" or a failure: ready while drivers are staged and nothing newer is on offer.
    func resetDrivers() {
        if case .available = driversStatus { driversPhase = .idle } else { driversPhase = prefs.stagedDrivers == nil ? .idle : .ready }
    }

    func continueDrivers() async {
        if driversAction == .unstageDrivers { await removeDrivers() } else { await installDrivers() }
    }

    func retryDrivers() async {
        if driversAction == .unstageDrivers { await removeDrivers() } else { await checkForDrivers(manual: true) }
    }

    func retryBuild() async {
        if buildAction == .cancelBuild { await cancelBuild() } else { await prepareBuild() }
    }

    /// The macOS build the available system update is for, when this Mac runs another one.
    var buildOffer: MacOSBuild? {
        guard case .available(let u) = update, let manifest, manifest.version == u.version,
              let mac = manifest.macos, mac.build != info.macOSBuild else { return nil }
        return mac
    }

    /// Does nothing at all, and asks nobody, while the feature is off.
    func checkForDrivers(manual: Bool) async {
        guard driversEnabled, let driversChecker, let services, !busy else { return }
        let staged = prefs.stagedDrivers
        driversPhase = staged == nil ? .idle : .ready
        if manual { driversStatus = .checking }
        switch await driversChecker.outcome(useCache: !manual) {
        case .upToDate: driversStatus = .nothingNew
        case .failed: driversStatus = manual ? .couldNotCheck : .unchecked
        case .available(let u):
            // the helper refuses anything not newer than what was ever added, removed or not
            let added = [staged, prefs.driversHighWater].compactMap { $0.flatMap(SemVer.init) }
            if let new = SemVer(u.version), added.contains(where: { new <= $0 }) {
                driversStatus = .nothingNew
                return
            }
            do {
                let manifest = try await services.stager.loadManifest(assets: u.assets ?? [], expectedVersion: u.version, installed: staged,
                                                                      kind: SystemUpdate.driversKind).manifest
                let read = services.hardware
                let hardware = await Task.detached(priority: .userInitiated) { read() }.value
                let files = manifest.files.filter { $0.match.map(hardware.matches) ?? false }
                if files.isEmpty {
                    driversStatus = .nothingNew
                } else {
                    driversStatus = .available(DriverOffer(update: u, files: files))
                    driversPhase = .idle
                }
            } catch {
                driversStatus = manual ? .couldNotCheck : .unchecked
            }
        }
    }

    /// Downloads the matching drivers only and has the helper leave them for the installer.
    func installDrivers() async {
        guard driversEnabled, let services, case .available(let offer) = driversStatus, !busy else { return }
        let version = offer.update.version
        let done = await handOff(.stageDrivers, for: .drivers) { [self] in
            let staged = try await services.stager.stage(
                assets: offer.update.assets ?? [], expectedVersion: version, installed: prefs.stagedDrivers, kind: SystemUpdate.driversKind,
                into: services.cacheRoot.appendingPathComponent("drivers-\(version)", isDirectory: true), only: Set(offer.files.map(\.name))
            ) { [self] p in await driversStageProgress(p) }
            // fetched now, not when the drivers were offered: they may have been withdrawn since
            do { try await clearance(driversChecker, for: version).write(into: staged.dir) } catch {
                if error as? RevocationError == .withdrawn { driversStatus = .unchecked }
                throw error
            }
            return staged.dir
        }
        if done {
            prefs.stagedDrivers = version
            prefs.driversHighWater = version
            driversStatus = .nothingNew
            driversPhase = .ready
        }
    }

    func removeDrivers() async {
        guard prefs.stagedDrivers != nil, !busy else { return }
        guard await handOff(.unstageDrivers, for: .drivers, staging: { nil }) else { return }
        prefs.stagedDrivers = nil
        driversPhase = .idle
        await checkForDrivers(manual: true)
    }

    /// Sends the signed manifest only: no file of the new build is put on the old macOS.
    func prepareBuild() async {
        guard buildUpdatesEnabled, let services, case .available(let u) = update, let mac = buildOffer, !busy else { return }
        let done = await handOff(.wantBuild, for: .build) { [self] in
            let dir = try await services.stager.stage(
                assets: u.assets ?? [], expectedVersion: u.version, installed: info.install?.system,
                into: services.cacheRoot.appendingPathComponent("build-\(u.version)", isDirectory: true), only: []
            ) { _ in }.dir
            try await clearance(checker, for: u.version).write(into: dir)
            return dir
        }
        if done {
            wantedBuild = mac.build
            buildPhase = .ready
        }
    }

    func cancelBuild() async {
        guard wantedBuild != nil, !busy else { return }
        guard await handOff(.cancelBuild, for: .build, staging: { nil }) else { return }
        wantedBuild = nil
        buildPhase = .idle
    }

    func openInstaller() async {
        guard let services else { return }
        installerOpenFailed = !(await services.installer.open())
    }

    /// One helper request, its progress and its failure shown in that job's phase. True when the helper said done.
    private func handOff(_ action: HelperAction, for job: Handoff, staging: () async throws -> URL?) async -> Bool {
        guard let services else { return false }
        installerOpenFailed = false
        switch job {
        case .drivers: driversAction = action
        case .build: buildAction = action
        }
        set(job, .preparing)
        switch services.helper.prepare() {
        case .ready: break
        case .needsApproval: set(job, .needsApproval); return false
        case .unavailable(let why):
            set(job, .failed(UpdateFailure(message: "Anathema could not start the update.", todo: "Restart your Mac and try again.", details: why)))
            return false
        }
        do {
            let dir = try await staging()
            set(job, .working(step: nil, progress: 0))
            let (_, at) = try services.channel.write(HelperRequest(action: action, staged: dir?.path))
            let end = try await services.channel.wait(for: action, since: at) { [self] s in
                await handOffProgress(s, job)
            }
            guard end.state == .done else {
                set(job, .failed(Self.helperFailure(end, retry: action)))
                return false
            }
            return true
        } catch is CancellationError {
            set(job, .idle)
        } catch {
            if job == .build, error as? RevocationError == .withdrawn {
                // no offer is left to show this on, so it goes where a withdrawn update does
                update = .unchecked; manifest = nil
                install = .failed(Self.failure(error, retry: action))
                set(job, .idle)
            } else {
                set(job, .failed(Self.failure(error, retry: action)))
            }
        }
        return false
    }

    private func handOffProgress(_ s: HelperStatus, _ job: Handoff) {
        if s.state == .working { set(job, .working(step: s.step, progress: s.progress)) }
    }

    private func set(_ job: Handoff, _ phase: HandoffPhase) {
        switch job {
        case .drivers: driversPhase = phase
        case .build: buildPhase = phase
        }
    }

    private func driversStageProgress(_ p: StageProgress) {
        if case .downloading(let done, let total) = p { driversPhase = .downloading(done: done, total: total) }
    }
}

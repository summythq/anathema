import AnathemaKit
import Foundation

/// The USB installer, made the way the installer app for Mac makes it: `anathema-flash` downloads, checks the signature,
/// asks for the password through macOS's `authopen`, writes and reads back. It also has the last word on which drive may be
/// written.
@MainActor public final class PCUSBInstaller {
    /// The newest published installer.
    public struct Offer: Equatable, Sendable {
        public var version: String
        public var bytes: Int64
    }

    /// Why nothing can be offered, or why making the drive stopped, in words for the person.
    public struct Trouble: Error, Equatable, Sendable {
        public var text: String
        public init(_ text: String) { self.text = text }
    }

    public enum Outcome: Equatable, Sendable { case done, stopped, failed(String) }

    /// Writing starts at this much of the whole, and from then on there is no stopping.
    public nonisolated static let writingFrom = 0.4

    private let runner: FlashRunning
    private let cache: String
    private let checker: UpdateChecker
    private let withdrawals: UpdateChecker
    /// Free bytes where the download goes.
    var room: @Sendable (String) -> Int64? = PCUSBInstaller.freeSpace
    private var seen: [Drive] = []
    private var current: FlashController?
    private var stopped = false
    private var writing = false

    /// The helper beside the app's program. Without one the app can't make a drive.
    public convenience init?(defaults: UserDefaults = .standard) {
        guard let helper = Flasher.locate() else { return nil }
        self.init(runner: Flasher(executable: helper), defaults: defaults)
    }

    init(runner: FlashRunning, cache: String = Flasher.cacheDirectory, defaults: UserDefaults = .standard,
         transport: UpdateTransport = .network, key: Data = SystemUpdate.projectKey) {
        self.runner = runner
        self.cache = cache
        func checker(_ flavor: UpdateFlavor) -> UpdateChecker {
            UpdateChecker(appVersion: "0.0.0", bundle: BundleInfo(installer: "0.0.0"), transport: transport, cacheFile: nil,
                          flavor: flavor, key: key, serials: .defaults(defaults))
        }
        self.checker = checker(UpdateFlavor(tagPrefix: "installer-v", assetStem: "Anathema-macos", manifestName: nil))
        withdrawals = checker(.system)
    }

    public func offer() async -> Result<Offer, Trouble> {
        var found = await checker.outcome(useCache: false)
        // the first request after a start can take longer than it is given
        if found == .failed { found = await checker.outcome(useCache: false) }
        guard case .available(let release) = found,
              let image = release.assets?.first(where: { $0.name == Self.imageName(release.version) }) else {
            return .failure(Trouble("Anathema couldn't look for the installer. Check your internet connection."))
        }
        if let trouble = await withdrawn(release.version) { return .failure(trouble) }
        return .success(Offer(version: release.version, bytes: image.size ?? 0))
    }

    /// An installer puts the system of its own number on a PC, so it is withdrawn with that system.
    private func withdrawn(_ version: String) async -> Trouble? {
        do { _ = try await withdrawals.clearance(for: version) }
        catch RevocationError.withdrawn { return Trouble("Anathema \(version) was withdrawn. Try again when a newer one is out.") }
        catch { return Trouble("Anathema couldn't check whether this version was withdrawn. Try again later.") }
        return nil
    }

    /// The USB drives the helper lists, never the one macOS runs from. Those it won't write say why.
    /// Not asked while a drive is written: the last answer stands. Nil when they couldn't be listed.
    public func drives() async -> [Drive]? {
        if writing { return seen }
        var found: [Drive] = []
        var code: Int32?
        for await output in runner.run(["disks", "--json"]).outputs {
            switch output {
            case .event(.disk(let drive)): found.append(drive)
            case .exited(let info): code = info.code
            default: break
            }
        }
        guard code == 0 else { return nil }
        seen = found.filter { !$0.system && $0.removable && $0.bus == "usb" }.sorted { ($0.model, $0.id) < ($1.model, $1.id) }
        return seen
    }

    /// Downloads the offered installer and writes it to `drive`, the drive as the person saw it. `progress` goes from 0 to 1.
    public func make(_ offer: Offer, on drive: Drive, progress: @escaping @MainActor (Double) -> Void) async -> Outcome {
        guard current == nil else { return .stopped }
        if let trouble = lackOfRoom(for: offer) { return .failed(trouble.text) }
        let controller = FlashController(runner: Pinned(runner: runner, version: offer.version), cacheDirectory: cache)
        current = controller
        stopped = false
        let watch = Task { [weak self] in
            while !Task.isCancelled, let self {
                progress(self.writing ? Self.written(controller.writeActivity) : Self.downloaded(controller.fetchActivity))
                try? await Task.sleep(for: .milliseconds(200))
            }
        }
        defer {
            watch.cancel()
            current = nil
            writing = false
        }

        await controller.begin()
        if stopped { return .stopped }
        guard controller.stage == .drives else { return .failed(Self.words(controller)) }
        if let trouble = await withdrawn(offer.version) { return .failed(trouble.text) }
        await controller.refreshDrives()
        if stopped { return .stopped }
        guard Safety.recheck(selected: drive, current: controller.drives + controller.alike) == .same,
              drive.ok, drive.removable, drive.bus == "usb" else {
            return .failed("The drive was unplugged, or the one plugged in now is not the one you picked. Nothing was written.")
        }
        writing = true
        progress(Self.writingFrom)
        controller.select(drive)
        controller.typedName = drive.confirm
        await controller.erase()
        return controller.stage == .done ? .done : .failed(Self.words(controller))
    }

    /// Only the download can be stopped.
    public func stop() {
        guard !writing else { return }
        stopped = true
        current?.cancelFetch()
    }

    private func lackOfRoom(for offer: Offer) -> Trouble? {
        let file = URL(fileURLWithPath: cache).appendingPathComponent(Self.imageName(offer.version)).path
        func size(_ path: String) -> Int64 { (try? FileManager.default.attributesOfItem(atPath: path)[.size] as? NSNumber)?.int64Value ?? 0 }
        let have = max(size(file), size(file + ".part"))
        let need = max(offer.bytes - have, 0) + 200_000_000
        guard let free = room(cache), free < need else { return nil }
        return Trouble("Not enough free space on this PC. Free up \((need - free).formatted(.byteCount(style: .file))) and try again.")
    }

    private nonisolated static func freeSpace(at path: String) -> Int64? {
        var url = URL(fileURLWithPath: path)
        while !FileManager.default.fileExists(atPath: url.path), url.path != "/" { url.deleteLastPathComponent() }
        return (try? FileManager.default.attributesOfFileSystem(forPath: url.path)[.systemFreeSize] as? NSNumber)?.int64Value
    }

    static func imageName(_ version: String) -> String { "anathema-online-installer-\(version)-x86_64.img.zst" }

    private static func part(_ activity: Activity) -> Double {
        guard let p = activity.progress, p.total > 0 else { return 0 }
        return min(Double(p.done) / Double(p.total), 1)
    }

    private static func downloaded(_ activity: Activity) -> Double {
        activity.steps.last?.id == "download" ? part(activity) * (writingFrom - 0.02) : activity.steps.last?.id == "verify-image" ? writingFrom - 0.01 : 0
    }

    private static func written(_ activity: Activity) -> Double {
        switch activity.steps.last?.id {
        case "write": writingFrom + part(activity) * 0.45
        case "readback": 0.85 + part(activity) * 0.14
        default: writingFrom
        }
    }

    private static func words(_ controller: FlashController) -> String {
        if let failure = controller.failure { return "\(failure.message) \(failure.todo)" }
        return controller.notice ?? "Anathema stopped before it finished. Try again."
    }
}

/// Downloads the version that was offered and no other.
private struct Pinned: FlashRunning {
    let runner: FlashRunning
    let version: String
    func run(_ arguments: [String]) -> FlashRun { runner.run(arguments.first == "fetch" ? arguments + ["--version", version] : arguments) }
    func runElevated(_ arguments: [String]) -> FlashRun { runner.runElevated(arguments) }
}

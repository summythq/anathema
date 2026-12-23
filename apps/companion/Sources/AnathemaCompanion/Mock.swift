import CryptoKit
import Foundation
import AnathemaKit

/// `none`, `available` and `fail` are about the check. The others show a state of the install itself.
enum MockUpdateVariant: String {
    case current = "none", available, fail, installing, installed, failed, undo
}

/// A whole signed release made in memory with a key made on the spot, so mock mode runs the real download, verify and
/// request code without a network and without the project key.
final class MockRelease: @unchecked Sendable {
    static let shared = MockRelease()
    static let version = "1.1.0"
    static let base = "https://github.com/summythq/anathema/releases/download/system-v\(version)/"

    let key = Curve25519.Signing.PrivateKey()
    private(set) var served: [String: Data] = [:]
    /// The `revoked` release: an empty list, signed with the same key.
    private(set) var revocations: [String: Data] = [:]
    static let revokedBase = "https://github.com/summythq/anathema/releases/download/revoked/"

    init() {
        func blob(_ n: Int, _ salt: Int) -> Data { Data((0..<n).map { UInt8(truncatingIfNeeded: ($0 &* 31) &+ salt) }) }
        let files: [(name: String, target: String, component: String, data: Data)] = [
            ("BOOTX64.EFI", "esp:EFI/BOOT/BOOTX64.EFI", "loader", blob(480_000, 3)),
            ("xkc.bin", "esp:anathema/xkc.bin", "kexts", blob(3_100_000, 7)),
        ]
        func hex(_ d: Data) -> String { SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined() }
        let entries = files.map {
            #"{"name":"\#($0.name)","target":"\#($0.target)","sha256":"\#(hex($0.data))","size":\#($0.data.count),"component":"\#($0.component)"}"#
        }.joined(separator: ",")
        let manifest = Data(#"{"format":1,"version":"\#(Self.version)","released":"2026-12-15","notes":"Better support for Intel graphics. A fix for the login window on slow disks.","min_from":"0.9.0","files":[\#(entries)]}"#.utf8)
        for f in files { served[f.name] = f.data }
        served["manifest.json"] = manifest
        served["manifest.json.sig"] = Data(((try? key.signature(for: manifest)) ?? Data()).base64EncodedString().utf8)
        let list = Data(#"{"format":1,"kind":"revoked","serial":1,"revoked":{"system":[],"app":[],"drivers":[]}}"#.utf8)
        revocations = [RevocationList.listName: list,
                       RevocationList.signatureName: Data(((try? key.signature(for: list)) ?? Data()).base64EncodedString().utf8)]
    }

    var assets: [ReleaseAsset] { served.keys.sorted().map { ReleaseAsset(name: $0, url: Self.base + $0) } }

    var transport: DownloadTransport {
        DownloadTransport { [served] url in
            guard let data = served[url.lastPathComponent] else { return (404, AsyncThrowingStream { $0.finish() }) }
            return (200, AsyncThrowingStream { c in
                let task = Task {
                    var i = 0
                    while i < data.count {
                        // A little pause per piece, so the progress bar can be watched.
                        try? await Task.sleep(nanoseconds: 12_000_000)
                        c.yield(data.subdata(in: i..<min(data.count, i + 65_536))); i += 65_536
                    }
                    c.finish()
                }
                c.onTermination = { _ in task.cancel() }
            })
        }
    }
}

struct MockHelper: UpdateHelper {
    func prepare() -> HelperAvailability { .ready }
    func openApprovalSettings() {}
}

struct MockRestarter: Restarter {
    func restart() -> Bool { true }
}

enum MockUpdates {
    static let appVersion = "1.0.0"

    static var revokedJSON: String {
        let list = [RevocationList.listName, RevocationList.signatureName]
            .map { #"{"name":"\#($0)","browser_download_url":"\#(MockRelease.revokedBase + $0)"}"# }.joined(separator: ",")
        return #"{"tag_name":"revoked","html_url":"https://github.com/summythq/anathema/releases/tag/revoked","assets":[\#(list)]}"#
    }

    static var availableJSON: String {
        let assets = MockRelease.shared.assets.map { #"{"name":"\#($0.name)","browser_download_url":"\#($0.url)"}"# }.joined(separator: ",")
        return """
        [{"tag_name":"system-v1.1.0","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/system-v1.1.0",
          "body":"Better support for Intel graphics. A fix for the login window on slow disks.",
          "assets":[\(assets)]}]
        """
    }

    static let currentJSON = """
    [{"tag_name":"system-v1.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/system-v1.0.0","assets":[]}]
    """

    static func transport(_ variant: MockUpdateVariant) -> UpdateTransport {
        UpdateTransport { request in
            if let file = MockRelease.shared.revocations[request.url?.lastPathComponent ?? ""] { return (file, 200) }
            if variant != .fail, request.url == UpdateLogic.revokedURL { return (Data(revokedJSON.utf8), 200) }
            switch variant {
            case .available, .installing, .installed, .failed: return (Data(availableJSON.utf8), 200)
            case .current, .undo: return (Data(currentJSON.utf8), 200)
            case .fail: throw URLError(.notConnectedToInternet)
            }
        }
    }

    /// Pretends to be the root helper: a job takes 2.5 seconds and goes through the five steps.
    static func helperStatus(_ action: HelperAction, _ requestedAt: Date) -> HelperStatus? {
        let p = Date().timeIntervalSince(requestedAt) / 2.5
        let steps = ["verify", "copy", "write", "swap", "check"]
        if p >= 1 {
            return HelperStatus(state: action == .rollback ? .rolledBack : .done, action: action, version: MockRelease.version,
                                message: "Done.", step: "check", progress: 1, at: Date())
        }
        return HelperStatus(state: .working, action: action, version: MockRelease.version, message: "Working.",
                            step: steps[min(4, max(0, Int(p * 5)))], progress: max(0, p), at: Date())
    }

    static func services() -> UpdateServices {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("anathema-mock-\(UUID().uuidString)", isDirectory: true)
        let paths = HelperPaths(requests: dir.appendingPathComponent("requests"), status: dir.appendingPathComponent("status.json"),
                                installJSON: dir.appendingPathComponent("install.json"), preinstalledDaemon: dir.appendingPathComponent("none.plist"))
        return UpdateServices(helper: MockHelper(), restarter: MockRestarter(),
                              stager: UpdateStager(transport: MockRelease.shared.transport, key: MockRelease.shared.key.publicKey.rawRepresentation),
                              channel: HelperChannel(paths: paths, readStatus: { helperStatus($0, $1) }),
                              cacheRoot: dir.appendingPathComponent("updates"))
    }

    static let sampleFailure = UpdateFailure(
        message: "A downloaded file did not match what was announced, so nothing was installed.",
        todo: "Nothing was installed. Try again later.",
        details: "xkc.bin: sha256 differs from the manifest\nversion 1.1.0, manifest.json verified", retry: .apply)

    /// `--mock-update=installing|installed|failed` start on that screen.
    @MainActor static func preset(_ variant: MockUpdateVariant, on model: CompanionModel) {
        switch variant {
        case .installing: model.install = .installing(step: "copy", progress: 0.55)
        case .installed: model.install = .installed(version: MockRelease.version)
        case .failed: model.install = .failed(sampleFailure)
        default: break
        }
    }
}

@MainActor
enum CompanionBuild {
    /// The one place the model is put together. In mock mode `network` is never used.
    static func make(mock: MockUpdateVariant?, defaults: UserDefaults = .standard,
                     network: UpdateTransport = .network, version: String? = AppVersion.current,
                     paths: HelperPaths = .system, services: UpdateServices? = nil) -> CompanionModel {
        // The hardware list is read from the copy inside the app: the app itself never downloads it.
        let offline = CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil)
        let prefs = Preferences(defaults: defaults)
        func model(_ v: String, _ p: any SystemInfoProvider, _ c: UpdateChecker?, _ s: UpdateServices, app: UpdateChecker? = nil,
                   drivers: UpdateChecker? = nil) -> CompanionModel {
            CompanionModel(appVersion: v, provider: p, compatProvider: offline, checker: c, appChecker: app, driversChecker: drivers,
                           prefs: prefs, services: s,
                           probe: mock == nil ? RealHardwareProbe() as any HardwareProbe : MockHardwareProbe())
        }
        if let mock {
            let checker = UpdateChecker(appVersion: MockUpdates.appVersion, bundle: BundleInfo(installer: MockUpdates.appVersion),
                                        transport: MockUpdates.transport(mock), cacheFile: nil, flavor: .system,
                                        key: MockRelease.shared.key.publicKey.rawRepresentation, serials: SerialStore(load: { 0 }, save: { _ in }))
            let m = model(MockUpdates.appVersion, MockSystemInfo(hasPrevious: mock == .undo), checker, services ?? MockUpdates.services())
            MockUpdates.preset(mock, on: m)
            m.logTimeout = 0
            m.identity.store = MockIdentityStore()
            return m
        }
        let v = version ?? "dev"
        // The version that counts is the installed system's, from install.json, once an image has one.
        let installed = InstallInfo.load(from: paths.installJSON)?.system
        let base = installed ?? v
        let checker = SemVer(base) == nil ? nil : UpdateChecker(
            appVersion: base, bundle: BundleInfo.load(from: AppVersion.bundleJSON, fallbackInstaller: base), transport: network,
            cacheFile: UpdateChecker.defaultCacheFile?.deletingLastPathComponent().appendingPathComponent("companion-update-check.json"),
            flavor: .system, feedURL: SystemUpdate.feedURL(defaults: defaults), serials: .defaults(defaults))
        let appChecker = SemVer(v) == nil ? nil : UpdateChecker(
            appVersion: v, bundle: BundleInfo(installer: v), transport: network,
            cacheFile: UpdateChecker.defaultCacheFile?.deletingLastPathComponent().appendingPathComponent("companion-app-update-check.json"),
            flavor: .app, feedURL: SystemUpdate.feedURL(defaults: defaults), serials: .defaults(defaults))
        // "0.0.0": any drivers release counts, what is already staged is remembered in the preferences
        let driversChecker = UpdateChecker(
            appVersion: "0.0.0", bundle: BundleInfo(installer: "0.0.0"), transport: network,
            cacheFile: UpdateChecker.defaultCacheFile?.deletingLastPathComponent().appendingPathComponent("companion-drivers-update-check.json"),
            flavor: .drivers, feedURL: SystemUpdate.feedURL(defaults: defaults), serials: .defaults(defaults))
        return model(v, RealSystemInfo(installFile: paths.installJSON), checker, services ?? .real(paths: paths), app: appChecker,
                     drivers: driversChecker)
    }
}

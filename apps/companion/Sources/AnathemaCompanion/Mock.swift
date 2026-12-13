import Foundation
import AnathemaKit

enum MockUpdateVariant: String {
    case current = "none", available, fail
}

enum MockUpdates {
    static let appVersion = "1.0.0"

    static let availableJSON = """
    [{"tag_name":"system-v1.1.0","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/system-v1.1.0",
      "body":"Better support for Intel graphics. A fix for the login window on slow disks.",
      "assets":[{"name":"Anathema-system-1.1.0.zip","browser_download_url":"https://github.com/summythq/anathema/releases/download/system-v1.1.0/Anathema-system-1.1.0.zip"}]}]
    """

    static let currentJSON = """
    [{"tag_name":"system-v1.0.0","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/system-v1.0.0","assets":[]}]
    """

    static func transport(_ variant: MockUpdateVariant) -> UpdateTransport {
        UpdateTransport { _ in
            switch variant {
            case .available: return (Data(availableJSON.utf8), 200)
            case .current: return (Data(currentJSON.utf8), 200)
            case .fail: throw URLError(.notConnectedToInternet)
            }
        }
    }
}

@MainActor
enum CompanionBuild {
    /// The one place the model is put together. In mock mode `network` is never used.
    static func make(mock: MockUpdateVariant?, defaults: UserDefaults = .standard,
                     network: UpdateTransport = .network, version: String? = AppVersion.current,
                     open: ((URL) -> Void)? = nil) -> CompanionModel {
        // The hardware list is read from the copy inside the app: the app itself never downloads it.
        let offline = CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil)
        let prefs = Preferences(defaults: defaults)
        func model(_ v: String, _ p: SystemInfoProvider, _ c: UpdateChecker?) -> CompanionModel {
            if let open { return CompanionModel(appVersion: v, provider: p, compatProvider: offline, checker: c, prefs: prefs, open: open) }
            return CompanionModel(appVersion: v, provider: p, compatProvider: offline, checker: c, prefs: prefs)
        }
        if let mock {
            let checker = UpdateChecker(appVersion: MockUpdates.appVersion, bundle: BundleInfo(installer: MockUpdates.appVersion),
                                        transport: MockUpdates.transport(mock), cacheFile: nil, flavor: .system)
            return model(MockUpdates.appVersion, MockSystemInfo(), checker)
        }
        let v = version ?? "dev"
        let checker = SemVer(v) == nil ? nil : UpdateChecker(
            appVersion: v, bundle: BundleInfo.load(from: AppVersion.bundleJSON, fallbackInstaller: v), transport: network,
            cacheFile: UpdateChecker.defaultCacheFile?.deletingLastPathComponent().appendingPathComponent("companion-update-check.json"),
            flavor: .system)
        return model(v, RealSystemInfo(), checker)
    }
}

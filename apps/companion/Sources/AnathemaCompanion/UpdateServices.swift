import AppKit
import ServiceManagement
import AnathemaKit

enum HelperAvailability: Equatable, Sendable {
    case ready
    /// The user has to switch the helper on in System Settings, Login Items.
    case needsApproval
    case unavailable(String)
}

/// The root helper's registration, behind a protocol so tests and mock mode fake it.
protocol UpdateHelper: Sendable {
    /// Registers the helper if that has not happened yet and says whether it can be used now.
    func prepare() -> HelperAvailability
    func openApprovalSettings()
}

/// ServiceManagement: the helper is a launch daemon inside the app, registered only when an update is installed.
struct SMAppServiceHelper: UpdateHelper {
    static let plistName = "net.summyt.anathema.updater.plist"
    /// An image may preinstall the daemon. Then there is nothing to register.
    var preinstalled: URL = HelperPaths.system.preinstalledDaemon

    func prepare() -> HelperAvailability {
        if FileManager.default.fileExists(atPath: preinstalled.path) { return .ready }
        let service = SMAppService.daemon(plistName: Self.plistName)
        if service.status == .notRegistered || service.status == .notFound {
            do { try service.register() } catch {
                // register() also throws when the user still has to approve it, so the status decides.
                if service.status != .requiresApproval { return .unavailable(error.localizedDescription) }
            }
        }
        switch service.status {
        case .enabled: return .ready
        case .requiresApproval: return .needsApproval
        case .notRegistered: return .unavailable("the installer service is not registered")
        case .notFound: return .unavailable("the installer service is missing from this app")
        @unknown default: return .unavailable("unknown service state")
        }
    }

    func openApprovalSettings() { SMAppService.openSystemSettingsLoginItems() }
}

protocol Restarter: Sendable {
    /// True when macOS accepted the request.
    func restart() -> Bool
}

/// The restart Apple event ('rrst') sent to loginwindow: native, no scripting.
struct LoginWindowRestarter: Restarter {
    func restart() -> Bool {
        let target = NSAppleEventDescriptor(bundleIdentifier: "com.apple.loginwindow")
        let event = NSAppleEventDescriptor(eventClass: AEEventClass(kCoreEventClass), eventID: AEEventID(kAERestart), targetDescriptor: target,
                                           returnID: AEReturnID(kAutoGenerateReturnID), transactionID: AETransactionID(kAnyTransactionID))
        guard let desc = event.aeDesc else { return false }
        return AESendMessage(desc, nil, AESendMode(kAENoReply), kAEDefaultTimeout) == noErr
    }
}

/// Everything installing needs from outside the model.
struct UpdateServices: Sendable {
    var helper: any UpdateHelper
    var restarter: any Restarter
    var stager: UpdateStager
    var channel: HelperChannel
    /// `~/Library/Caches/Anathema/updates`. Each version gets a fresh folder inside it.
    var cacheRoot: URL

    static func real(paths: HelperPaths = .system) -> UpdateServices {
        UpdateServices(helper: SMAppServiceHelper(preinstalled: paths.preinstalledDaemon), restarter: LoginWindowRestarter(),
                       stager: UpdateStager(), channel: HelperChannel(paths: paths),
                       cacheRoot: (FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
                                   ?? FileManager.default.temporaryDirectory).appendingPathComponent("Anathema/updates", isDirectory: true))
    }
}

/// Plain words for the Updates screen.
enum UpdateText {
    static func step(_ step: String?) -> String {
        switch step {
        case "verify": return "Checking the files"
        case "copy": return "Copying the files"
        case "write": return "Writing the startup files"
        case "swap": return "Switching to the new version"
        case "check": return "Making sure everything is in place"
        default: return "Working"
        }
    }

    /// "2026-12-15" as a long date. Anything else is shown as written.
    static func released(_ s: String, locale: Locale = .current) -> String {
        let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX"); f.dateFormat = "yyyy-MM-dd"; f.timeZone = TimeZone(identifier: "UTC")
        guard let d = f.date(from: s) else { return s }
        return d.formatted(Date.FormatStyle(date: .long, time: .omitted, locale: locale, timeZone: TimeZone(identifier: "UTC")!))
    }

    static func day(_ d: Date, locale: Locale = .current) -> String {
        d.formatted(Date.FormatStyle(date: .long, time: .omitted, locale: locale))
    }

    static func time(_ d: Date, locale: Locale = .current) -> String {
        d.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: locale))
    }
}

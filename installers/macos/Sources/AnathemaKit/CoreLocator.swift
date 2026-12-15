import Foundation

public struct CoreLocation: Sendable {
    public var url: URL
    public var assets: URL?
    /// False for a core picked with ANATHEMA_CORE in a debug build.
    public var mayElevate: Bool

    public init(url: URL, assets: URL?, mayElevate: Bool) {
        self.url = url; self.assets = assets; self.mayElevate = mayElevate
    }
}

public enum CoreLocator {
    #if DEBUG
    public static let isDebugBuild = true
    #else
    public static let isDebugBuild = false
    #endif

    /// Release builds run only the core inside the app. Debug builds also honour ANATHEMA_CORE and then never elevate.
    public static func locate(environment: [String: String] = ProcessInfo.processInfo.environment,
                              resources: URL? = Bundle.main.resourceURL,
                              debug: Bool = isDebugBuild) -> CoreLocation? {
        if debug, let path = environment["ANATHEMA_CORE"], !path.isEmpty {
            return CoreLocation(url: URL(fileURLWithPath: path), assets: bundledAssets(resources), mayElevate: false)
        }
        guard let resources else { return nil }
        let core = resources.appendingPathComponent("anathema-core")
        guard FileManager.default.isExecutableFile(atPath: core.path) else { return nil }
        return CoreLocation(url: core, assets: bundledAssets(resources), mayElevate: true)
    }

    private static func bundledAssets(_ resources: URL?) -> URL? {
        guard let dir = resources?.appendingPathComponent("assets") else { return nil }
        var isDir: ObjCBool = false
        return FileManager.default.fileExists(atPath: dir.path, isDirectory: &isDir) && isDir.boolValue ? dir : nil
    }
}

/// Stands in when the app has no core: every command fails with a plain message.
public final class MissingCoreBackend: CoreBackend {
    public let paths = AppPaths.standard
    public let isMock = false
    public let assetsPath: String? = nil
    public init() {}
    public func freeBytes(atOrAbove path: String) -> Int64? { Safety.freeBytes(atOrAbove: path) }
    public func doneEspExists(out: String) -> Bool { Safety.doneEspExists(out: out) }

    public func start(_ command: CoreCommand, password: String?) -> CoreRun {
        let stream = AsyncStream<CoreOutput> { c in
            c.yield(.event(.error(code: "failed", text: "The anathema-core program is missing from this app.", hint: "Download the installer again.")))
            c.yield(.exited(ExitInfo(code: 127)))
            c.finish()
        }
        return CoreRun(outputs: stream, canCancel: false) {}
    }
}

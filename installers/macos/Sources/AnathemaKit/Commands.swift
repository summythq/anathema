import Foundation

/// The commands the app runs, with the exact arguments from apps/shared/CONTRACT.md.
public enum CoreCommand: Equatable, Sendable {
    case check
    case disks
    /// Step 3: prints the license and exits 3.
    case showLicense(cache: String)
    case fetch(cache: String)
    case build(cache: String, out: String, user: String, assets: String?)
    case writeStick(disk: String, out: String, allowFixed: Bool)
    case report(out: String, zip: String)

    public var arguments: [String] {
        switch self {
        case .check: return ["check"]
        case .disks: return ["disks"]
        case .showLicense(let c): return ["fetch", "--cache", c]
        case .fetch(let c): return ["fetch", "--accept-license", "--cache", c]
        case .build(let c, let o, let u, let assets):
            var a = ["build", "--cache", c, "--out", o, "--user", u, "--password-stdin"]
            if let assets { a += ["--assets", assets] }
            return a
        case .writeStick(let d, let o, let fixed):
            var a = ["write-stick", "--disk", d, "--confirm", d, "--out", o]
            if fixed { a.append("--allow-fixed") }
            return a
        case .report(let o, let z): return ["report", "--out", o, "--zip", z]
        }
    }

    public var needsPassword: Bool {
        if case .build = self { return true }
        return false
    }

    /// Exit code 3 on the license step is expected.
    public func isExpected(exit code: Int32) -> Bool {
        if code == 0 { return true }
        if case .showLicense = self, code == 3 { return true }
        return false
    }
}

public struct AppPaths: Sendable {
    public var cache: String
    public var out: String

    public init(cache: String, out: String) { self.cache = cache; self.out = out }

    public static var standard: AppPaths {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        return AppPaths(cache: home + "/Library/Caches/Anathema",
                        out: home + "/Library/Application Support/Anathema/out")
    }

    public func ensureExists() {
        for p in [cache, out] {
            try? FileManager.default.createDirectory(atPath: p, withIntermediateDirectories: true)
        }
    }
}

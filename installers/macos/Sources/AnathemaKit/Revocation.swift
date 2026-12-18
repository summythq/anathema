import Foundation

/// Withdrawn updates: the release tagged `revoked` carries revoked.json and its signature. An update is only offered or
/// applied after it was checked against that list. The root helper has the same rules (crates/anathema-update/src/revoked.rs)
/// and checks again for itself.
public enum RevocationChannel: String, Sendable, CaseIterable { case system, app, drivers }

public enum RevocationError: Error, Equatable, Sendable {
    /// There is no good list: the text is for Details.
    case unavailable(String)
    case withdrawn

    public var plain: String {
        switch self {
        case .unavailable: return "Anathema could not check whether this update was withdrawn. Try again later."
        case .withdrawn: return "This update was withdrawn."
        }
    }

    public var technical: String {
        switch self {
        case .unavailable(let why): return "list of withdrawn updates: \(why)"
        case .withdrawn: return "revoked.json lists this version"
        }
    }
}

public struct RevocationList: Equatable, Sendable {
    public static let tag = "revoked"
    public static let listName = "revoked.json"
    public static let signatureName = "revoked.json.sig"
    static let maxBytes = 1024 * 1024

    public var serial: Int
    public var revoked: [RevocationChannel: Set<SemVer>]

    public func withdraws(_ version: SemVer, on channel: RevocationChannel) -> Bool { revoked[channel]?.contains(version) ?? false }

    /// X.Y.Z without leading zeros, as the helper reads it.
    private static func version(_ s: String) -> SemVer? {
        let parts = s.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.allSatisfy({ $0.count <= 9 && ($0.count == 1 || $0.first != "0") }) else { return nil }
        return SemVer(s)
    }

    /// Only for bytes whose signature has already been checked.
    public static func parse(_ data: Data) throws -> RevocationList {
        func bad(_ s: String) -> RevocationError { .unavailable(s) }
        guard data.count <= maxBytes else { throw bad("too large") }
        guard let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { throw bad("not a JSON object") }
        guard ManifestRules.integer(o["format"]) == 1, o["kind"] as? String == tag else { throw bad("not a list of withdrawn updates") }
        guard let serial = ManifestRules.integer(o["serial"]), serial > 0 else { throw bad("no serial") }
        guard let lists = o["revoked"] as? [String: Any] else { throw bad("no lists") }
        var revoked: [RevocationChannel: Set<SemVer>] = [:]
        for channel in RevocationChannel.allCases {
            guard let names = lists[channel.rawValue] as? [String] else { throw bad("no list for \(channel.rawValue)") }
            let versions = names.compactMap(version)
            guard versions.count == names.count else { throw bad("bad version for \(channel.rawValue)") }
            revoked[channel] = Set(versions)
        }
        return RevocationList(serial: serial, revoked: revoked)
    }
}

/// The highest serial accepted so far, so an older list cannot be shown again.
public struct SerialStore: Sendable {
    public var load: @Sendable () -> Int
    public var save: @Sendable (Int) -> Void
    public init(load: @escaping @Sendable () -> Int, save: @escaping @Sendable (Int) -> Void) { self.load = load; self.save = save }

    public static func defaults(_ d: UserDefaults) -> SerialStore {
        let key = "revokedSerial"
        nonisolated(unsafe) let d = d
        return SerialStore(load: { d.object(forKey: key).map { $0 as? Int ?? .max } ?? 0 }, save: { d.set($0, forKey: key) })
    }
}

/// A verified list together with the bytes the helper needs to verify it again.
public struct SignedRevocations: Equatable, Sendable {
    public var list: RevocationList
    public var raw: Data
    public var signature: Data

    /// Next to the manifest in a staged folder.
    public func write(into dir: URL) throws {
        try raw.write(to: dir.appendingPathComponent(RevocationList.listName))
        try signature.write(to: dir.appendingPathComponent(RevocationList.signatureName))
    }
}

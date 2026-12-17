import CryptoKit
import XCTest
import AnathemaKit

/// The `revoked` release next to a test feed, signed with the same key as the release it goes with.
final class TestRevocations: @unchecked Sendable {
    private let key: Curve25519.Signing.PrivateKey
    private let lock = NSLock()
    private var files: [String: Data] = [:]
    static let base = "https://github.com/summythq/anathema/releases/download/revoked/"

    init(key: Curve25519.Signing.PrivateKey) {
        self.key = key
        publish(serial: 1)
    }

    func publish(serial: Int, system: [String] = [], app: [String] = [], drivers: [String] = []) {
        func a(_ v: [String]) -> String { v.map { "\"\($0)\"" }.joined(separator: ",") }
        let list = Data(#"{"format":1,"kind":"revoked","serial":\#(serial),"revoked":{"system":[\#(a(system))],"app":[\#(a(app))],"drivers":[\#(a(drivers))]}}"#.utf8)
        let sig = Data(try! key.signature(for: list).base64EncodedString().utf8)
        lock.lock(); files = ["revoked.json": list, "revoked.json.sig": sig]; lock.unlock()
    }

    func take() { lock.lock(); files = [:]; lock.unlock() }

    subscript(name: String) -> Data? { lock.lock(); defer { lock.unlock() }; return files[name] }

    /// Adds the release to the feed `json` and answers for its two files.
    func transport(_ json: String, onFeed: @escaping @Sendable (URLRequest) -> Void = { _ in }) -> UpdateTransport {
        let assets = ["revoked.json", "revoked.json.sig"].map { #"{"name":"\#($0)","browser_download_url":"\#(Self.base + $0)"}"# }.joined(separator: ",")
        let release = #"{"tag_name":"revoked","html_url":"https://github.com/summythq/anathema/releases/tag/revoked","assets":[\#(assets)]}"#
        return UpdateTransport { [self] r in
            let name = r.url!.lastPathComponent
            if name == "revoked.json" || name == "revoked.json.sig" {
                guard let d = self[name] else { return (Data(), 404) }
                return (d, 200)
            }
            if r.url == UpdateLogic.revokedURL { return (Data(release.utf8), 200) }
            onFeed(r)
            return (Data(json.utf8), 200)
        }
    }
}

/// A serial store that lives as long as the test.
func memorySerials() -> SerialStore {
    let seen = Box(0)
    return SerialStore(load: { seen.value }, save: { n in seen.mutate { $0 = n } })
}

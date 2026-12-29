import CryptoKit
import Foundation

/// Signed system updates: the manifest rules, the signature check, staging into a private folder and the
/// request/status files shared with the root helper. The helper re-verifies everything itself; nothing here is trusted by it.
public enum SystemUpdate {
    /// UserDefaults key (the app's own domain) that replaces the GitHub feed URL, for testing against a local feed.
    public static let feedOverrideKey = "UpdateFeedURL"
    /// The project's Ed25519 public key, raw 32 bytes in base64.
    public static let projectKeyBase64 = "bo++Osqea+ROdaIokT0764V8K63te7v+SF35kVCUTZw="
    public static var projectKey: Data { Data(base64Encoded: projectKeyBase64) ?? Data() }
    public static let manifestName = "manifest.json"
    public static let signatureName = "manifest.json.sig"
    /// The manifest `kind` of an app release and its one file.
    public static let appKind = "app"
    public static let appTar = "Anathema.app.tar"
    public static let appTarget = "app:Anathema.app"
    /// The manifest `kind` of a drivers release.
    public static let driversKind = "drivers"
    static let driversTarget = "esp:anathema/drivers/"
    /// System programs a system update replaces (crates/anathema-update/src/programs.rs).
    static let programsTar = "programs.tar"
    static let programsTarget = "programs:programs.tar"
    /// An update of the whole system: the list of its files, and what this Mac makes them with (crates/anathema-update/src/prepare.rs).
    static let partsList = "parts.json"
    static let partsTarget = "system:parts.json"
    public static let kitTar = "kit.tar"
    static let kitTarget = "system:kit.tar"
    static let systemComponent = "system"
    public static let maxFileSize = 256 * 1024 * 1024
    static let maxManifestBytes = 1024 * 1024

    /// The feed to ask: the override when it is a web address, else GitHub.
    public static func feedURL(defaults: UserDefaults) -> URL {
        if let s = defaults.string(forKey: feedOverrideKey)?.trimmingCharacters(in: .whitespaces), let u = URL(string: s),
           let scheme = u.scheme?.lowercased(), scheme == "http" || scheme == "https", u.host != nil { return u }
        return UpdateLogic.releasesURL
    }
}

// MARK: manifest

public struct UpdateFile: Equatable, Sendable {
    public var name: String
    public var target: String
    public var sha256: String
    public var size: Int
    public var component: String
    /// Drivers only: the hardware this driver is for.
    public var match: DriverMatch? = nil
    /// Drivers only, for people: "approved" or "test", a name, a version, a short text and the macOS builds it is for.
    public var level: String? = nil
    public var title: String? = nil
    public var version: String? = nil
    public var about: String? = nil
    public var macos: [String]? = nil
}

/// Any rule within a kind matches, every kind present must match. Ids are 4 lower case hex digits.
public struct DriverMatch: Equatable, Sendable {
    public struct PCI: Hashable, Sendable {
        public var vendor: String, device: String
        /// "vvvv:dddd"
        public var subsystem: String?
        public init(vendor: String, device: String, subsystem: String? = nil) { self.vendor = vendor; self.device = device; self.subsystem = subsystem }
    }
    public struct USB: Hashable, Sendable {
        public var vendor: String, product: String
        public init(vendor: String, product: String) { self.vendor = vendor; self.product = product }
    }
    public struct CPU: Equatable, Sendable {
        public var vendor: String?
        /// All of them are needed.
        public var features: [String]
        public init(vendor: String? = nil, features: [String] = []) { self.vendor = vendor; self.features = features }
    }
    public var pci: [PCI], acpi: [String], usb: [USB]
    public var cpu: CPU?
    public init(pci: [PCI] = [], acpi: [String] = [], usb: [USB] = [], cpu: CPU? = nil) {
        self.pci = pci; self.acpi = acpi; self.usb = usb; self.cpu = cpu
    }
}

/// The macOS build a system update is made for.
public struct MacOSBuild: Equatable, Sendable {
    public var version: String, build: String
    public init(version: String, build: String) { self.version = version; self.build = build }
}

/// What making the files of a whole update takes, said before it starts.
public struct PrepareNeeds: Equatable, Sendable {
    /// Bytes that come from Apple.
    public var download: Int
    /// Bytes that have to be free on the system drive.
    public var room: Int
    /// About how long, when it has been measured.
    public var minutes: Int?
    public init(download: Int, room: Int, minutes: Int? = nil) { self.download = download; self.room = room; self.minutes = minutes }
}

public struct UpdateManifest: Equatable, Sendable {
    /// nil for a system update.
    public var kind: String? = nil
    public var version: String
    public var released: String
    public var notes: String
    public var minFrom: String?
    public var files: [UpdateFile]
    public var macos: MacOSBuild? = nil
    public var prepare: PrepareNeeds? = nil
    /// The new system files are made on this Mac first.
    public var whole: Bool { files.contains { $0.target == SystemUpdate.kitTarget } }
    /// What the release itself holds. The kext collection of a whole update isn't in it: this Mac links it, the manifest has its hash.
    public var served: [UpdateFile] { files.filter { !whole || $0.target.lowercased() != "esp:anathema/xkc.bin" } }
    /// Everything that is downloaded, from us and from Apple.
    public var totalSize: Int { served.reduce(0) { $0 + $1.size } + (prepare?.download ?? 0) }
}

public enum ManifestError: Error, Equatable, Sendable, CustomStringConvertible {
    case invalid(String)
    public var description: String { if case .invalid(let s) = self { return "manifest: \(s)" }; return "manifest" }
}

public enum ManifestRules {
    public static let components: Set<String> = ["loader", "kernel", "kexts", "boot-args", "other"]

    static func matches(_ s: String, max: Int) -> Bool {
        !s.isEmpty && s.utf8.count <= max && s.utf8.allSatisfy {
            ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5a) || ($0 >= 0x61 && $0 <= 0x7a) || $0 == 0x2e || $0 == 0x5f || $0 == 0x2d
        } && !s.allSatisfy { $0 == "." }
    }

    static func integer(_ v: Any?) -> Int? {
        guard let n = v as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), n.doubleValue == n.doubleValue.rounded(),
              abs(n.doubleValue) < 9e15 else { return nil }
        return n.intValue
    }

    public static func validTarget(_ t: String) -> Bool {
        if t == "esp:EFI/BOOT/BOOTX64.EFI" { return true }
        guard t.hasPrefix("esp:anathema/") else { return false }
        let n = String(t.dropFirst("esp:anathema/".count))
        // FAT ignores case
        let lower = n.lowercased()
        return matches(n, max: 40) && !["update-pending", "update-rolled-back", "drivers", "wanted", "wanted-build.txt"].contains(lower)
            && ![".prev", ".new", ".prev-absent"].contains(where: lower.hasSuffix)
    }

    static func isHex4(_ s: String) -> Bool {
        s.utf8.count == 4 && s.utf8.allSatisfy { ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }
    }

    /// An object with these keys and no others. A null counts as absent.
    static func object(_ v: Any, _ allowed: Set<String>) -> [String: Any]? {
        guard let o = v as? [String: Any], o.keys.allSatisfy(allowed.contains) else { return nil }
        return o.filter { !($0.value is NSNull) }
    }

    /// The rules of one kind: a list with at least one, all of them good. nil when not.
    static func list<T>(_ v: Any, _ each: (Any) -> T?) -> [T]? {
        guard let a = v as? [Any], !a.isEmpty else { return nil }
        let out = a.compactMap(each)
        return out.count == a.count ? out : nil
    }

    static func pciRule(_ v: Any) -> DriverMatch.PCI? {
        guard let o = object(v, ["vendor", "device", "subsystem"]),
              let vendor = o["vendor"] as? String, isHex4(vendor), let device = o["device"] as? String, isHex4(device) else { return nil }
        guard let raw = o["subsystem"] else { return .init(vendor: vendor, device: device) }
        guard let s = raw as? String else { return nil }
        let parts = s.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 2, parts.allSatisfy({ isHex4(String($0)) }) else { return nil }
        return .init(vendor: vendor, device: device, subsystem: s)
    }

    static func usbRule(_ v: Any) -> DriverMatch.USB? {
        guard let o = object(v, ["vendor", "product"]),
              let vendor = o["vendor"] as? String, isHex4(vendor), let product = o["product"] as? String, isHex4(product) else { return nil }
        return .init(vendor: vendor, product: product)
    }

    static func cpuRule(_ v: Any) -> DriverMatch.CPU? {
        guard let o = object(v, ["vendor", "features"]), !o.isEmpty else { return nil }
        var cpu = DriverMatch.CPU()
        if let raw = o["vendor"] {
            guard let s = raw as? String, matches(s, max: 32) else { return nil }
            cpu.vendor = s
        }
        if let raw = o["features"] {
            guard let f = list(raw, { ($0 as? String).flatMap { matches($0, max: 32) && !$0.utf8.contains { $0 >= 0x41 && $0 <= 0x5a } ? $0 : nil } }) else { return nil }
            cpu.features = f
        }
        return cpu
    }

    public static func driverMatch(_ v: Any) -> DriverMatch? {
        guard let o = object(v, ["pci", "acpi", "usb", "cpu"]), !o.isEmpty else { return nil }
        var m = DriverMatch()
        if let raw = o["pci"] { guard let r = list(raw, pciRule) else { return nil }; m.pci = r }
        if let raw = o["usb"] { guard let r = list(raw, usbRule) else { return nil }; m.usb = r }
        if let raw = o["acpi"] {
            guard let r = list(raw, { ($0 as? String).flatMap { matches($0, max: 32) ? $0 : nil } }) else { return nil }
            m.acpi = r
        }
        if let raw = o["cpu"] { guard let r = cpuRule(raw) else { return nil }; m.cpu = r }
        return m
    }

    /// "27.3" and "26C62" (beta builds end in a letter).
    static func macOSBuild(_ v: Any) -> MacOSBuild? {
        guard let o = object(v, ["version", "build"]), let version = o["version"] as? String, let build = o["build"] as? String,
              version.wholeMatch(of: #/[0-9]{1,4}(\.[0-9]{1,4}){0,2}/#) != nil,
              build.wholeMatch(of: #/[0-9]{1,3}[A-Z][0-9]{1,5}[a-z]?/#) != nil else { return nil }
        return MacOSBuild(version: version, build: build)
    }

    static func prepareNeeds(_ v: Any) -> PrepareNeeds? {
        // more fields may come later, and the helper doesn't read any of them
        guard let o = v as? [String: Any], let download = integer(o["download"]), download >= 0, let room = integer(o["room"]), room >= 0,
              download < 1 << 40, room < 1 << 40 else { return nil }
        return PrepareNeeds(download: download, room: room, minutes: integer(o["minutes"]).flatMap { (1...1440).contains($0) ? $0 : nil })
    }

    public static func parse(_ data: Data) throws -> UpdateManifest {
        func bad(_ s: String) -> ManifestError { .invalid(s) }
        guard let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { throw bad("not a JSON object") }
        guard integer(o["format"]) == 1 else { throw bad("format must be 1") }
        guard let version = o["version"] as? String, SemVer(version) != nil else { throw bad("version must be X.Y.Z") }
        var minFrom: String?
        if let raw = o["min_from"], !(raw is NSNull) {
            guard let s = raw as? String, SemVer(s) != nil else { throw bad("min_from must be X.Y.Z") }
            minFrom = s
        }
        var kind: String?
        if let raw = o["kind"], !(raw is NSNull) {
            guard let s = raw as? String, s == SystemUpdate.appKind || s == SystemUpdate.driversKind else { throw bad("unknown kind") }
            kind = s
        }
        let app = kind == SystemUpdate.appKind, drivers = kind == SystemUpdate.driversKind
        var macos: MacOSBuild?
        if let raw = o["macos"], !(raw is NSNull) {
            guard kind == nil else { throw bad("only a system update names a macOS build") }
            guard let b = macOSBuild(raw) else { throw bad("bad macos") }
            macos = b
        }
        var prepare: PrepareNeeds?
        if let raw = o["prepare"], !(raw is NSNull) {
            guard kind == nil, let p = prepareNeeds(raw) else { throw bad("bad prepare") }
            prepare = p
        }
        guard let list = o["files"] as? [[String: Any]] else { throw bad("files must be a list") }
        guard (1...32).contains(list.count) else { throw bad("files must have 1 to 32 entries, has \(list.count)") }
        guard !app || list.count == 1 else { throw bad("an app update has exactly one file") }
        var files: [UpdateFile] = []
        var names = Set<String>(), targets = Set<String>()
        let collection = list.contains { ($0["target"] as? String)?.lowercased() == "esp:anathema/xkc.bin" }
        let listsSystem = list.contains { $0["target"] as? String == SystemUpdate.partsTarget }
        let bringsPrograms = list.contains { $0["target"] as? String == SystemUpdate.programsTarget }
        for (i, f) in list.enumerated() {
            guard let name = f["name"] as? String, matches(name, max: 64),
                  ![RevocationList.listName, RevocationList.signatureName].contains(name.lowercased()) else { throw bad("file \(i + 1): bad name") }
            var match: DriverMatch?
            if let raw = f["match"], !(raw is NSNull) {
                guard drivers, let m = driverMatch(raw) else { throw bad("file \(name): bad match") }
                match = m
            }
            if drivers {
                let stem = name.dropLast(".kext.tar".count)
                guard name.hasSuffix(".kext.tar"), !stem.isEmpty, !stem.hasPrefix("."), match != nil else { throw bad("file \(name): not a driver") }
            }
            func said(_ key: String, _ most: Int) throws -> String? {
                guard let raw = f[key], !(raw is NSNull) else { return nil }
                guard drivers, let s = raw as? String, !s.isEmpty, s.unicodeScalars.count <= most,
                      !s.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else { throw bad("file \(name): bad \(key)") }
                return s
            }
            let level = try said("level", 8), title = try said("title", 64), own = try said("version", 32), about = try said("about", 300)
            guard level == nil || level == "approved" || level == "test" else { throw bad("file \(name): bad level") }
            var builds: [String]?
            if let raw = f["macos"], !(raw is NSNull) {
                guard drivers, let b = Self.list(raw, { ($0 as? String).flatMap { $0.wholeMatch(of: #/[0-9]{1,3}[A-Z][0-9]{1,5}[a-z]?/#) != nil ? $0 : nil } }) else { throw bad("file \(name): bad macos") }
                builds = b
            }
            // the list of system programs, which has to name them, is in the kext collection
            let programs = kind == nil && collection && name == SystemUpdate.programsTar && f["target"] as? String == SystemUpdate.programsTarget
            // system files, their list and the kext collection only change together
            let system = kind == nil && collection && listsSystem && !bringsPrograms
                && (name == SystemUpdate.partsList && f["target"] as? String == SystemUpdate.partsTarget
                    || name == SystemUpdate.kitTar && f["target"] as? String == SystemUpdate.kitTarget)
            guard let target = f["target"] as? String,
                  app ? name == SystemUpdate.appTar && target == SystemUpdate.appTarget
                      : drivers ? target == SystemUpdate.driversTarget + name : programs || system || validTarget(target) else { throw bad("file \(name): bad target") }
            guard let size = integer(f["size"]), size >= 0, size <= SystemUpdate.maxFileSize else { throw bad("file \(name): bad size") }
            guard let sha = f["sha256"] as? String, sha.utf8.count == 64,
                  sha.utf8.allSatisfy({ ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }) else { throw bad("file \(name): bad sha256") }
            guard let comp = f["component"] as? String, app ? comp == SystemUpdate.appKind : drivers ? comp == "kexts" : programs ? comp == "programs" : system ? comp == SystemUpdate.systemComponent : components.contains(comp) else { throw bad("file \(name): bad component") }
            guard names.insert(name.lowercased()).inserted else { throw bad("file \(name): listed twice") }
            guard targets.insert(target.lowercased()).inserted else { throw bad("file \(name): target used twice") }
            files.append(UpdateFile(name: name, target: target, sha256: sha, size: size, component: comp, match: match,
                                    level: level, title: title, version: own, about: about, macos: builds))
        }
        return UpdateManifest(kind: kind, version: version, released: o["released"] as? String ?? "", notes: o["notes"] as? String ?? "",
                              minFrom: minFrom, files: files, macos: macos, prepare: prepare)
    }
}

// MARK: signature

public enum UpdateSignature {
    public enum Failure: Error, Equatable, Sendable { case badEncoding, badLength, badKey, mismatch }

    /// `signatureText` is base64 of the raw 64 byte Ed25519 signature over exactly `manifest`. `key` is the raw 32 byte public key.
    public static func verify(manifest: Data, signatureText: String, key: Data) throws {
        guard let sig = Data(base64Encoded: signatureText.trimmingCharacters(in: .whitespacesAndNewlines)) else { throw Failure.badEncoding }
        guard sig.count == 64 else { throw Failure.badLength }
        guard let pub = try? Curve25519.Signing.PublicKey(rawRepresentation: key) else { throw Failure.badKey }
        guard pub.isValidSignature(sig, for: manifest) else { throw Failure.mismatch }
    }
}

// MARK: staging

/// Streams a URL: the status code and the body in pieces. Faked in tests.
public struct DownloadTransport: Sendable {
    public var open: @Sendable (URL) async throws -> (status: Int, body: AsyncThrowingStream<Data, Error>)
    public init(open: @escaping @Sendable (URL) async throws -> (status: Int, body: AsyncThrowingStream<Data, Error>)) { self.open = open }

    public static let network = DownloadTransport { url in
        var request = URLRequest(url: url)
        request.timeoutInterval = 60
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.setValue(PlainRequests.userAgent, forHTTPHeaderField: "User-Agent")
        request.setValue("application/octet-stream", forHTTPHeaderField: "Accept")
        let (bytes, response) = try await PlainRequests.session.bytes(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        let body = AsyncThrowingStream<Data, Error> { cont in
            let task = Task {
                do {
                    var buf = Data(); buf.reserveCapacity(1 << 16)
                    for try await b in bytes {
                        buf.append(b)
                        if buf.count >= 1 << 16 { cont.yield(buf); buf.removeAll(keepingCapacity: true) }
                    }
                    if !buf.isEmpty { cont.yield(buf) }
                    cont.finish()
                } catch { cont.finish(throwing: error) }
            }
            cont.onTermination = { _ in task.cancel() }
        }
        return (status, body)
    }
}

public enum StageError: Error, Equatable, Sendable {
    case missingAsset(String)
    case http(String, Int)
    case network(String)
    case tooLarge(String)
    case manifest(String)
    case signature(String)
    case versionMismatch(expected: String, got: String)
    case tooOld(needs: String, have: String)
    case sizeMismatch(String, expected: Int, got: Int)
    case hashMismatch(String)
    case disk(String)
    /// The drive is too full; `needs` is what has to be free, when that is known.
    case full(needs: Int?)

    /// A failed write, told apart from a full drive.
    static func write(_ error: Error) -> StageError {
        var e: NSError? = error as NSError
        while let x = e {
            if (x.domain == NSPOSIXErrorDomain && (x.code == Int(ENOSPC) || x.code == Int(EDQUOT)))
                || (x.domain == NSCocoaErrorDomain && x.code == NSFileWriteOutOfSpaceError) { return .full(needs: nil) }
            e = x.userInfo[NSUnderlyingErrorKey] as? NSError
        }
        return .disk(error.localizedDescription)
    }

    /// One plain sentence for the person using the Mac.
    public var plain: String {
        switch self {
        case .signature, .manifest, .versionMismatch: return "This update could not be verified, so it was not installed."
        case .hashMismatch, .sizeMismatch: return "A downloaded file did not match what was announced, so nothing was installed."
        case .missingAsset, .http: return "Part of the update is missing from the download server."
        case .network, .tooLarge: return "The update could not be downloaded."
        case .tooOld(let needs, _): return "This update needs Anathema \(needs) or newer first."
        case .disk: return "The update could not be saved on this Mac."
        case .full: return "There is not enough free space on this Mac for the update."
        }
    }

    /// The technical text for the Details disclosure.
    public var technical: String {
        switch self {
        case .missingAsset(let n): return "release has no asset named \(n)"
        case .http(let n, let c): return "\(n): server answered \(c)"
        case .network(let s): return "network: \(s)"
        case .tooLarge(let n): return "\(n): larger than allowed"
        case .manifest(let s): return s
        case .signature(let s): return "signature: \(s)"
        case .versionMismatch(let e, let g): return "manifest version \(g), release says \(e)"
        case .tooOld(let n, let h): return "min_from \(n), installed \(h)"
        case .sizeMismatch(let n, let e, let g): return "\(n): expected \(e) bytes, got \(g)"
        case .hashMismatch(let n): return "\(n): sha256 differs from the manifest"
        case .disk(let s): return "disk: \(s)"
        case .full(let n): return n.map { "needs \($0) bytes of free space" } ?? "no space left on the drive"
        }
    }
}

public enum StageProgress: Equatable, Sendable {
    case verifyingManifest
    case downloading(done: Int, total: Int)
    case verifyingFiles
}

public struct StagedUpdate: Equatable, Sendable {
    public var dir: URL
    public var manifest: UpdateManifest
}

public struct UpdateStager: Sendable {
    public var transport: DownloadTransport
    /// The raw 32 byte public key. The app passes the embedded one; tests pass their own.
    public var key: Data
    /// Free bytes on the drive a folder is on.
    public var freeSpace: @Sendable (URL) -> Int?

    public init(transport: DownloadTransport = .network, key: Data = SystemUpdate.projectKey,
                freeSpace: @escaping @Sendable (URL) -> Int? = UpdateStager.freeSpace) {
        self.transport = transport; self.key = key; self.freeSpace = freeSpace
    }

    @Sendable public static func freeSpace(at dir: URL) -> Int? {
        var s = statfs()
        guard statfs(dir.path, &s) == 0 else { return nil }
        return Int(clamping: UInt64(s.f_bavail) * UInt64(s.f_bsize))
    }

    /// An app update is on the drive three times for a moment: the download, the helper's own copy of it and the unpacked app.
    static func room(kind: String?, total: Int) -> Int { total * (kind == SystemUpdate.appKind ? 3 : 1) + 50_000_000 }

    func collect(_ url: URL, name: String, limit: Int) async throws -> Data {
        let (status, body): (Int, AsyncThrowingStream<Data, Error>)
        do { (status, body) = try await transport.open(url) } catch { throw StageError.network(error.localizedDescription) }
        guard status == 200 else { throw StageError.http(name, status) }
        var out = Data()
        do {
            for try await piece in body {
                out.append(piece)
                if out.count > limit { throw StageError.tooLarge(name) }
            }
        } catch let e as StageError { throw e } catch { throw StageError.network(error.localizedDescription) }
        return out
    }

    /// Downloads manifest.json and its signature, checks the signature first and only then reads the manifest.
    public func loadManifest(assets: [ReleaseAsset], expectedVersion: String, installed: String?, kind: String? = nil) async throws -> (manifest: UpdateManifest, raw: Data, signature: Data) {
        func link(_ n: String) throws -> URL {
            guard let a = assets.first(where: { $0.name == n }), let u = URL(string: a.url) else { throw StageError.missingAsset(n) }
            return u
        }
        let raw = try await collect(try link(SystemUpdate.manifestName), name: SystemUpdate.manifestName, limit: SystemUpdate.maxManifestBytes)
        let sig = try await collect(try link(SystemUpdate.signatureName), name: SystemUpdate.signatureName, limit: 4096)
        do { try UpdateSignature.verify(manifest: raw, signatureText: String(decoding: sig, as: UTF8.self), key: key) }
        catch { throw StageError.signature("\(error)") }
        let manifest: UpdateManifest
        do { manifest = try ManifestRules.parse(raw) } catch { throw StageError.manifest("\(error)") }
        // A system release is never installed as an app, or the other way round.
        guard manifest.kind == kind else { throw StageError.manifest("manifest: the wrong kind of update") }
        // Only the version announced by the release is installed: an older signed manifest cannot be replayed under a new tag.
        guard manifest.version == expectedVersion else { throw StageError.versionMismatch(expected: expectedVersion, got: manifest.version) }
        if let need = manifest.minFrom, let n = SemVer(need), let have = installed.flatMap(SemVer.init), have < n {
            throw StageError.tooOld(needs: need, have: have.string)
        }
        return (manifest, raw, sig)
    }

    /// Fresh folder `dir`: manifest, signature, then every file with its size and sha256 checked while it arrives and again at the end.
    /// `only` limits the files to those names (matched drivers, or none at all). `keep`: a file that is already there and right,
    /// from an earlier try, isn't downloaded again.
    public func stage(assets: [ReleaseAsset], expectedVersion: String, installed: String?, kind: String? = nil, into dir: URL, only: Set<String>? = nil, keep: Bool = false,
                      progress: @Sendable (StageProgress) async -> Void) async throws -> StagedUpdate {
        await progress(.verifyingManifest)
        let (manifest, raw, sig) = try await loadManifest(assets: assets, expectedVersion: expectedVersion, installed: installed, kind: kind)
        let fm = FileManager.default
        let wanted = manifest.served.filter { only?.contains($0.name) ?? true }
        do {
            if keep {
                let names = Set(manifest.served.map(\.name))
                for n in (try? fm.contentsOfDirectory(atPath: dir.path)) ?? [] where !names.contains(n) { try? fm.removeItem(at: dir.appendingPathComponent(n)) }
            } else {
                try? fm.removeItem(at: dir)
            }
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try raw.write(to: dir.appendingPathComponent(SystemUpdate.manifestName))
            try sig.write(to: dir.appendingPathComponent(SystemUpdate.signatureName))
        } catch { throw StageError.write(error) }

        var there = Set<String>()
        for f in wanted where keep {
            let p = dir.appendingPathComponent(f.name)
            if (try? fm.attributesOfItem(atPath: p.path)[.size] as? Int) == f.size, (try? FileHash.sha256Hex(of: p)) == f.sha256 { there.insert(f.name) }
        }
        let missing = wanted.filter { !there.contains($0.name) }
        let total = missing.reduce(0) { $0 + $1.size }
        let room = Self.room(kind: kind, total: total)
        if let free = freeSpace(dir), free < room { throw StageError.full(needs: room) }
        var done = 0, reported = -1
        if !missing.isEmpty { await progress(.downloading(done: 0, total: total)) }
        for f in missing {
            guard let a = assets.first(where: { $0.name == f.name }), let url = URL(string: a.url) else { throw StageError.missingAsset(f.name) }
            let (status, body): (Int, AsyncThrowingStream<Data, Error>)
            do { (status, body) = try await transport.open(url) } catch { throw StageError.network(error.localizedDescription) }
            guard status == 200 else { throw StageError.http(f.name, status) }
            let out = dir.appendingPathComponent(f.name)
            guard fm.createFile(atPath: out.path, contents: nil), let handle = try? FileHandle(forWritingTo: out) else {
                throw StageError.disk("cannot create \(f.name)")
            }
            defer { try? handle.close() }
            var hasher = SHA256()
            var got = 0
            do {
                for try await piece in body {
                    got += piece.count
                    if got > f.size { throw StageError.sizeMismatch(f.name, expected: f.size, got: got) }
                    hasher.update(data: piece)
                    do { try handle.write(contentsOf: piece) } catch { throw StageError.write(error) }
                    done += piece.count
                    if done - reported >= 256 * 1024 || done == total { reported = done; await progress(.downloading(done: done, total: total)) }
                }
            } catch let e as StageError { throw e } catch { throw StageError.network(error.localizedDescription) }
            guard got == f.size else { throw StageError.sizeMismatch(f.name, expected: f.size, got: got) }
            guard hasher.finalize().map({ String(format: "%02x", $0) }).joined() == f.sha256 else { throw StageError.hashMismatch(f.name) }
        }
        if !missing.isEmpty { await progress(.downloading(done: total, total: total)) }

        // A last look at what is on disk, so a bad write cannot slip through.
        await progress(.verifyingFiles)
        for f in wanted {
            let p = dir.appendingPathComponent(f.name)
            let size = (try? fm.attributesOfItem(atPath: p.path)[.size] as? Int) ?? -1
            guard size == f.size else { throw StageError.sizeMismatch(f.name, expected: f.size, got: size) }
            guard let h = try? FileHash.sha256Hex(of: p), h == f.sha256 else { throw StageError.hashMismatch(f.name) }
        }
        return StagedUpdate(dir: dir, manifest: manifest)
    }
}

// MARK: the root helper's files

public enum HelperAction: String, Codable, Sendable { case apply, rollback, confirm, applyApp = "apply-app", stageDrivers = "stage-drivers",
    unstageDrivers = "unstage-drivers", wantBuild = "want-build", cancelBuild = "cancel-build",
    exportLogs = "export-logs", retryGraphics = "retry-graphics",
    prepare, stopPrepare = "stop-prepare", startChoose = "start-choose", startOnce = "start-once" }

public enum HelperState: String, Sendable {
    case idle, working, done, failed, rolledBack = "rolled-back", confirmed, relaunch, unknown
}

public struct HelperRequest: Codable, Equatable, Sendable {
    public var action: HelperAction
    public var staged: String?
    /// For `startChoose`: macos, other or ask.
    public var choice: String?
    public init(action: HelperAction, staged: String? = nil, choice: String? = nil) {
        self.action = action; self.staged = staged; self.choice = choice
    }
}

public enum RFC3339 {
    public static func parse(_ s: String) -> Date? {
        let a = ISO8601DateFormatter(); a.formatOptions = [.withInternetDateTime]
        if let d = a.date(from: s) { return d }
        let b = ISO8601DateFormatter(); b.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return b.date(from: s)
    }
    public static func string(_ d: Date) -> String {
        let f = ISO8601DateFormatter(); f.formatOptions = [.withInternetDateTime]
        return f.string(from: d)
    }
}

/// /Library/Anathema/Updates/status.json
public struct HelperStatus: Decodable, Equatable, Sendable {
    public var state: HelperState
    public var action: HelperAction?
    public var version: String?
    public var message: String
    public var step: String?
    public var progress: Double
    public var at: Date?

    public init(state: HelperState, action: HelperAction? = nil, version: String? = nil, message: String = "", step: String? = nil,
                progress: Double = 0, at: Date? = nil) {
        self.state = state; self.action = action; self.version = version; self.message = message; self.step = step
        self.progress = progress; self.at = at
    }

    enum CodingKeys: String, CodingKey { case state, action, version, message, step, progress, at }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        state = HelperState(rawValue: (try? c.decode(String.self, forKey: .state)) ?? "") ?? .unknown
        action = (try? c.decodeIfPresent(String.self, forKey: .action)).flatMap { $0 }.flatMap(HelperAction.init(rawValue:))
        version = (try? c.decodeIfPresent(String.self, forKey: .version)).flatMap { $0 }
        message = ((try? c.decodeIfPresent(String.self, forKey: .message)) ?? nil) ?? ""
        step = (try? c.decodeIfPresent(String.self, forKey: .step)).flatMap { $0 }
        let p = ((try? c.decodeIfPresent(Double.self, forKey: .progress)) ?? nil) ?? 0
        progress = min(1, max(0, p.isFinite ? p : 0))
        at = (try? c.decodeIfPresent(String.self, forKey: .at)).flatMap { $0 }.flatMap(RFC3339.parse)
    }

    public static func parse(_ data: Data) -> HelperStatus? { try? JSONDecoder().decode(HelperStatus.self, from: data) }

    /// A status written before the request (or without a time) belongs to an earlier job. The helper's clock has whole
    /// seconds, so the request time is rounded down before comparing.
    public func isStale(since requested: Date) -> Bool {
        guard let at else { return true }
        return at < Date(timeIntervalSince1970: requested.timeIntervalSince1970.rounded(.down))
    }

    public var finished: Bool { state == .done || state == .failed || state == .rolledBack || state == .confirmed || state == .relaunch }
}

public struct HelperPaths: Sendable {
    public var requests: URL
    public var status: URL
    public var installJSON: URL
    /// An image may preinstall the daemon here, and then SMAppService is not needed.
    public var preinstalledDaemon: URL

    public init(requests: URL, status: URL, installJSON: URL, preinstalledDaemon: URL) {
        self.requests = requests; self.status = status; self.installJSON = installJSON; self.preinstalledDaemon = preinstalledDaemon
    }

    /// The root helper, outside /Applications so an admin account cannot swap it. The image installs it, app updates replace it.
    public var installedHelper: URL { URL(fileURLWithPath: "/Library/Anathema/anathema-update-helper") }
    /// Written by the helper while it waits for a new app to start.
    public var appPending: URL { status.deletingLastPathComponent().appendingPathComponent("app-pending.json") }
    /// Where the new app says that it did.
    public var launchedMarker: URL { requests.appendingPathComponent(".launched") }

    public static let system = HelperPaths(
        requests: URL(fileURLWithPath: "/Library/Anathema/Updates/requests", isDirectory: true),
        status: URL(fileURLWithPath: "/Library/Anathema/Updates/status.json"),
        installJSON: URL(fileURLWithPath: "/Library/Anathema/install.json"),
        preinstalledDaemon: URL(fileURLWithPath: "/System/Library/LaunchDaemons/net.summyt.anathema.updater.plist"))
}

public enum HelperError: Error, Equatable, Sendable {
    case cannotWriteRequest(String)
    case timedOut
}

public struct HelperChannel: Sendable {
    public static let timeout: TimeInterval = 600
    public static let interval: TimeInterval = 0.5

    public var paths: HelperPaths
    public var now: @Sendable () -> Date
    public var sleep: @Sendable (TimeInterval) async -> Void
    /// Where the status comes from. The default reads status.json; mock mode computes one.
    public var readStatus: @Sendable (_ action: HelperAction, _ requestedAt: Date) -> HelperStatus?

    public init(paths: HelperPaths = .system, now: @escaping @Sendable () -> Date = { Date() },
                sleep: @escaping @Sendable (TimeInterval) async -> Void = { try? await Task.sleep(nanoseconds: UInt64($0 * 1e9)) },
                readStatus: (@Sendable (HelperAction, Date) -> HelperStatus?)? = nil) {
        self.paths = paths; self.now = now; self.sleep = sleep
        let statusFile = paths.status
        self.readStatus = readStatus ?? { _, _ in (try? Data(contentsOf: statusFile)).flatMap(HelperStatus.parse) }
    }

    /// Written under a dot name first and renamed, so the helper never sees half a file.
    @discardableResult
    public func write(_ request: HelperRequest) throws -> (file: URL, at: Date) {
        let enc = JSONEncoder(); enc.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let at = now()
        let name = "\(Int64(at.timeIntervalSince1970 * 1000))-\(UUID().uuidString.lowercased()).json"
        let dir = paths.requests
        let tmp = dir.appendingPathComponent(".\(UUID().uuidString.lowercased()).tmp")
        let final = dir.appendingPathComponent(name)
        do {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try enc.encode(request).write(to: tmp)
            try FileManager.default.moveItem(at: tmp, to: final)
        } catch {
            try? FileManager.default.removeItem(at: tmp)
            throw HelperError.cannotWriteRequest(error.localizedDescription)
        }
        return (final, at)
    }

    /// Polls until the job for `action` ends. Statuses from before the request or from another action are ignored.
    /// `timeout` counts from the last sign of life: a job may take an hour, but a helper at work says something every half minute.
    public func wait(for action: HelperAction, since requested: Date, timeout: TimeInterval = HelperChannel.timeout,
                     onStatus: @Sendable (HelperStatus) async -> Void) async throws -> HelperStatus {
        var alive = now(), last: HelperStatus?
        while true {
            if let s = readStatus(action, requested), !s.isStale(since: requested), s.action == nil || s.action == action {
                if s != last { last = s; alive = now() }
                if s.state != .idle { await onStatus(s) }
                if s.finished { return s }
            }
            if now().timeIntervalSince(alive) >= timeout { throw HelperError.timedOut }
            await sleep(Self.interval)
            if Task.isCancelled { throw CancellationError() }
        }
    }
}

// MARK: install.json

/// /Library/Anathema/install.json: what is installed. Read only for the app.
public struct InstallInfo: Decodable, Equatable, Sendable {
    public struct Previous: Decodable, Equatable, Sendable {
        public var system: String
        public var components: [String: String]
        /// Going back puts the login keychain from before the update back too. Only an update of the whole system does that.
        public var keychain: Bool?
        public init(system: String, components: [String: String] = [:], keychain: Bool? = nil) {
            self.system = system; self.components = components; self.keychain = keychain
        }
    }

    public var system: String
    public var build: String?
    public var built: String?
    public var components: [String: String]
    public var previous: Previous?
    public var updated: Date?
    /// An update kept the old kernel because drivers were added to it, and names those drivers.
    public var kernelHeld = false
    public var heldDriver: String?

    public var heldNote: String? {
        guard kernelHeld else { return nil }
        let names = heldDriver.map { " (\($0))" } ?? ""
        return "Your previous kernel is still in use because of added drivers\(names). Open Anathema Installer to finish updating them."
    }

    public init(system: String, build: String? = nil, built: String? = nil, components: [String: String] = [:],
                previous: Previous? = nil, updated: Date? = nil) {
        self.system = system; self.build = build; self.built = built; self.components = components
        self.previous = previous; self.updated = updated
    }

    enum CodingKeys: String, CodingKey { case format, system, build, built, components, previous, updated
        case kernelHeld = "kernel_held", heldDriver = "held_driver"
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        guard try c.decode(Int.self, forKey: .format) == 1 else {
            throw DecodingError.dataCorruptedError(forKey: .format, in: c, debugDescription: "format")
        }
        system = try c.decode(String.self, forKey: .system)
        build = (try? c.decodeIfPresent(String.self, forKey: .build)).flatMap { $0 }
        built = (try? c.decodeIfPresent(String.self, forKey: .built)).flatMap { $0 }
        components = ((try? c.decodeIfPresent([String: String].self, forKey: .components)) ?? nil) ?? [:]
        previous = (try? c.decodeIfPresent(Previous.self, forKey: .previous)).flatMap { $0 }
        updated = (try? c.decodeIfPresent(String.self, forKey: .updated)).flatMap { $0 }.flatMap(RFC3339.parse)
        kernelHeld = ((try? c.decodeIfPresent(Bool.self, forKey: .kernelHeld)) ?? nil) ?? false
        heldDriver = (try? c.decodeIfPresent(String.self, forKey: .heldDriver)).flatMap { $0 }
    }

    public static func parse(_ data: Data) -> InstallInfo? { try? JSONDecoder().decode(InstallInfo.self, from: data) }
    public static func load(from file: URL) -> InstallInfo? { (try? Data(contentsOf: file)).flatMap(parse) }

    /// Versions an installer wrote down wrongly, and what can truthfully be said for them. The 0.1.0 and 0.1.1
    /// installers both wrote "0.1.0". `build` can't tell them apart: it is the commit of the runtime objects
    /// (61c68a2f), which both releases share.
    static let shownVersions = ["0.1.0": "0.1.0 or 0.1.1"]

    /// For people to read. Comparing versions uses `system` as it is.
    public static func shown(_ version: String) -> String { shownVersions[version] ?? version }

    /// "0.2.0 (abc1234)"
    public var systemText: String {
        let v = Self.shown(system)
        return build.map { $0.isEmpty ? v : "\(v) (\($0))" } ?? v
    }
}

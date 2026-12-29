import CryptoKit
import Foundation

/// major.minor.patch, nothing else: no pre-release parts.
public struct SemVer: Comparable, Equatable, Hashable, Sendable {
    public var major: Int, minor: Int, patch: Int

    public init(_ major: Int, _ minor: Int, _ patch: Int) { self.major = major; self.minor = minor; self.patch = patch }

    /// "1.2.3" only.
    public init?(_ s: String) {
        let parts = s.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return nil }
        let nums = parts.compactMap { p -> Int? in p.allSatisfy(\.isASCII) && p.allSatisfy(\.isNumber) ? Int(p) : nil }
        guard nums.count == 3 else { return nil }
        self.init(nums[0], nums[1], nums[2])
    }

    /// "installer-v1.2.3" only (or another prefix, such as "app-v").
    public init?(tag: String, prefix: String = "installer-v") {
        guard tag.hasPrefix(prefix) else { return nil }
        self.init(String(tag.dropFirst(prefix.count)))
    }

    public var string: String { "\(major).\(minor).\(patch)" }

    public static func < (a: SemVer, b: SemVer) -> Bool {
        (a.major, a.minor, a.patch) < (b.major, b.minor, b.patch)
    }
}

public struct ReleaseAsset: Codable, Equatable, Sendable {
    public var name: String
    public var url: String
    /// In bytes, when the server says.
    public var size: Int64?
    enum CodingKeys: String, CodingKey { case name, size; case url = "browser_download_url" }
    public init(name: String, url: String, size: Int64? = nil) { self.name = name; self.url = url; self.size = size }
}

/// The parts of a GitHub release that matter here.
public struct Release: Codable, Equatable, Sendable {
    public var tag: String
    public var draft: Bool
    public var prerelease: Bool
    public var page: String
    public var assets: [ReleaseAsset]
    /// The release notes the author wrote on GitHub.
    public var body: String
    enum CodingKeys: String, CodingKey { case tag = "tag_name"; case draft, prerelease; case page = "html_url"; case assets, body }

    public init(tag: String, draft: Bool = false, prerelease: Bool = false, page: String, assets: [ReleaseAsset] = [], body: String = "") {
        self.tag = tag; self.draft = draft; self.prerelease = prerelease; self.page = page; self.assets = assets; self.body = body
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        tag = try c.decode(String.self, forKey: .tag)
        draft = (try? c.decode(Bool.self, forKey: .draft)) ?? false
        prerelease = (try? c.decode(Bool.self, forKey: .prerelease)) ?? false
        page = (try? c.decode(String.self, forKey: .page)) ?? ""
        assets = (try? c.decode([ReleaseAsset].self, forKey: .assets)) ?? []
        body = ((try? c.decodeIfPresent(String.self, forKey: .body)) ?? nil) ?? ""
    }
}

public struct InstallerManifest: Codable, Equatable, Sendable {
    public var installer: String
    public var core: String
    public var assets: String
    public var notes: String?
    public init(installer: String, core: String, assets: String, notes: String? = nil) {
        self.installer = installer; self.core = core; self.assets = assets; self.notes = notes
    }
}

/// What this app was built with: written into Resources/bundle.json by make-app.sh.
public struct BundleInfo: Codable, Equatable, Sendable {
    public static let unknown = "unknown"
    public var installer: String
    public var core: String
    public var assets: String
    public init(installer: String, core: String = BundleInfo.unknown, assets: String = BundleInfo.unknown) {
        self.installer = installer; self.core = core; self.assets = assets
    }

    public static func load(from file: URL?, fallbackInstaller: String) -> BundleInfo {
        if let file, let data = try? Data(contentsOf: file), let b = try? JSONDecoder().decode(BundleInfo.self, from: data) { return b }
        return BundleInfo(installer: fallbackInstaller)
    }
}

public enum AppVersion {
    /// CFBundleShortVersionString, or nil when not running from an app bundle (swift run, tests).
    public static var current: String? {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
    }

    public static var bundleJSON: URL? { Bundle.main.url(forResource: "bundle", withExtension: "json") }
}

/// An update the user can be offered.
public struct AvailableUpdate: Codable, Equatable, Sendable {
    public var version: String
    public var page: URL
    public var assetName: String
    public var assetURL: URL?
    public var sumsURL: URL?
    public var notes: String?
    /// Every file of the release, for signed system updates (manifest.json and the files it names).
    public var assets: [ReleaseAsset]?
    public var sigURL: URL?
    public init(version: String, page: URL, assetName: String, assetURL: URL?, sumsURL: URL?, sigURL: URL? = nil, notes: String? = nil,
                assets: [ReleaseAsset]? = nil) {
        self.version = version; self.page = page; self.assetName = assetName
        self.assetURL = assetURL; self.sumsURL = sumsURL; self.sigURL = sigURL; self.notes = notes; self.assets = assets
    }
}

/// SHA256SUMS comes from the same release as the download, so only the project's signature on it says who made it.
public enum InstallerSignature {
    /// The project's Ed25519 public key: the one system updates are signed with.
    public static var projectKey: Data { SystemUpdate.projectKey }

    /// `signatureText` is base64 of the raw 64 byte signature over exactly `sums`.
    public static func isValid(sums: Data, signatureText: String, key: Data) -> Bool {
        guard let sig = Data(base64Encoded: signatureText.trimmingCharacters(in: .whitespacesAndNewlines)), sig.count == 64,
              let pub = try? Curve25519.Signing.PublicKey(rawRepresentation: key) else { return false }
        return pub.isValidSignature(sig, for: sums)
    }
}

/// Which releases a checker looks at and which files it expects: the installer and the companion differ only here.
public struct UpdateFlavor: Equatable, Sendable {
    public var tagPrefix: String
    public var assetStem: String
    /// nil: there is no manifest, the tag alone decides.
    public var manifestName: String?
    /// Set: nothing is offered without the signed list of withdrawn updates.
    public var channel: RevocationChannel?

    public init(tagPrefix: String, assetStem: String, manifestName: String?, channel: RevocationChannel? = nil) {
        self.tagPrefix = tagPrefix; self.assetStem = assetStem; self.manifestName = manifestName; self.channel = channel
    }

    public static let installer = UpdateFlavor(tagPrefix: "installer-v", assetStem: "Anathema-macos", manifestName: "installer-manifest.json")
    /// Not "system-v": the app of 0.1.2 offers the newest of those without looking at what it needs, and can install none.
    public static let system = UpdateFlavor(tagPrefix: "system-update-v", assetStem: "Anathema-system", manifestName: nil, channel: .system)

    public static let app = UpdateFlavor(tagPrefix: "app-v", assetStem: "Anathema-app", manifestName: nil, channel: .app)

    public static let drivers = UpdateFlavor(tagPrefix: "drivers-v", assetStem: "Anathema-drivers", manifestName: nil, channel: .drivers)

    public func assetName(version: String) -> String { "\(assetStem)-\(version).zip" }
}

/// The pure rules: which release, which assets, whether to offer it.
public enum UpdateLogic {
    public static let releasesURL = URL(string: "https://api.github.com/repos/summythq/anathema/releases?per_page=100")!
    /// Asked for by its tag: the list of releases only reaches back so far, and this one has to be found however old it is.
    public static let revokedURL = URL(string: "https://api.github.com/repos/summythq/anathema/releases/tags/revoked")!
    public static let platform = "macos"
    public static let manifestName = "installer-manifest.json"
    public static let sumsName = "SHA256SUMS"
    public static let sigName = "SHA256SUMS.sig"

    /// The newest release that is not a draft or a prerelease and has an `installer-vX.Y.Z` tag. Other tags are ignored.
    public static func newest(_ releases: [Release], prefix: String = "installer-v") -> (release: Release, version: SemVer)? {
        newestFirst(releases, prefix: prefix).first
    }

    static func newestFirst(_ releases: [Release], prefix: String) -> [(release: Release, version: SemVer)] {
        releases.compactMap { r -> (release: Release, version: SemVer)? in
            guard !r.draft, !r.prerelease, let v = SemVer(tag: r.tag, prefix: prefix) else { return nil }
            return (release: r, version: v)
        }.sorted { $1.version < $0.version }
    }

    /// Offer only a newer version: installing refuses anything else, so a new core or assets need a version bump.
    public static func shouldOffer(app: SemVer, tag: SemVer, manifest: InstallerManifest?) -> Bool {
        let announced = manifest.flatMap { SemVer($0.installer) } ?? tag
        return announced > app && tag > app
    }

    public static func assetName(version: String) -> String { "Anathema-\(platform)-\(version).zip" }

    /// Only https links to GitHub are followed.
    public static func isTrusted(_ s: String) -> URL? {
        guard let u = URL(string: s), u.scheme == "https", let host = u.host?.lowercased(),
              host == "github.com" || host.hasSuffix(".github.com") || host.hasSuffix(".githubusercontent.com") else { return nil }
        return u
    }

    /// `<hex>  <name>` lines (a `*` before the name is the binary marker). Bad lines are skipped.
    public static func parseSums(_ text: String) -> [String: String] {
        var out: [String: String] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            let parts = line.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: true)
            guard parts.count == 2 else { continue }
            let hex = parts[0].lowercased()
            guard hex.count == 64, hex.allSatisfy(\.isHexDigit) else { continue }
            var name = parts[1].trimmingCharacters(in: .whitespaces)
            if name.hasPrefix("*") { name.removeFirst() }
            if !name.isEmpty { out[name] = hex }
        }
        return out
    }

    /// Line 1 of SHA256SUMS: `version: X.Y.Z` and LF. Only worth something once the file's signature has been verified.
    public static func sumsVersion(_ sums: Data) -> SemVer? {
        guard let end = sums.firstIndex(of: 0x0A), let line = String(data: sums[sums.startIndex..<end], encoding: .utf8),
              line.hasPrefix("version: ") else { return nil }
        return SemVer(String(line.dropFirst("version: ".count)))
    }

    public enum SumError: Error, Equatable { case missingLine, mismatch }

    /// Refuses on a missing line or any difference.
    public static func verify(hash: String, asset: String, sums: [String: String]) throws {
        guard let expected = sums[asset] else { throw SumError.missingLine }
        guard expected == hash.lowercased() else { throw SumError.mismatch }
    }
}

/// The session every update request goes through. A server learns the address a request comes from and nothing else:
/// no cookies, no stored logins, nothing kept on disk, and not the languages of this Mac, which URLSession sends by itself.
public enum PlainRequests {
    public static let userAgent = "Anathema"

    static func configuration() -> URLSessionConfiguration {
        let c = URLSessionConfiguration.ephemeral
        c.httpCookieStorage = nil
        c.httpShouldSetCookies = false
        c.httpCookieAcceptPolicy = .never
        c.urlCredentialStorage = nil
        c.urlCache = nil
        c.httpAdditionalHeaders = ["Accept-Language": "en", "User-Agent": userAgent]
        return c
    }

    static let session = URLSession(configuration: configuration())
}

public struct UpdateTransport: Sendable {
    public var get: @Sendable (URLRequest) async throws -> (Data, Int)
    public init(get: @escaping @Sendable (URLRequest) async throws -> (Data, Int)) { self.get = get }

    public static let network = UpdateTransport { request in
        let (data, response) = try await PlainRequests.session.data(for: request)
        return (data, (response as? HTTPURLResponse)?.statusCode ?? 0)
    }
}

/// Looks for a newer installer. Every problem is silent: the answer is then simply "nothing to offer".
public struct UpdateChecker: Sendable {
    public static let ttl: TimeInterval = 6 * 3600
    public static let timeout: TimeInterval = 5

    public var appVersion: String
    public var bundle: BundleInfo
    public var transport: UpdateTransport
    public var now: @Sendable () -> Date
    public var cacheFile: URL?
    public var flavor: UpdateFlavor
    /// GitHub, unless a test feed was set (`SystemUpdate.feedOverrideKey`). A test feed may be plain http and point anywhere:
    /// trust then comes from the signature on the manifest, not from the transport.
    public var feedURL: URL
    /// The raw 32 byte public key the list of withdrawn updates is signed with.
    public var key: Data
    /// The highest serial of that list seen so far.
    public var serials: SerialStore

    public init(appVersion: String, bundle: BundleInfo, transport: UpdateTransport = .network,
                now: @escaping @Sendable () -> Date = { Date() }, cacheFile: URL? = UpdateChecker.defaultCacheFile,
                flavor: UpdateFlavor = .installer, feedURL: URL = UpdateLogic.releasesURL,
                key: Data = SystemUpdate.projectKey, serials: SerialStore = .defaults(.standard)) {
        self.appVersion = appVersion; self.bundle = bundle; self.transport = transport; self.now = now; self.cacheFile = cacheFile
        self.flavor = flavor; self.feedURL = feedURL; self.key = key; self.serials = serials
    }


    var isOverridden: Bool { feedURL != UpdateLogic.releasesURL }

    func trusted(_ s: String) -> URL? {
        if !isOverridden { return UpdateLogic.isTrusted(s) }
        guard let u = URL(string: s), let scheme = u.scheme?.lowercased(), scheme == "http" || scheme == "https", u.host != nil else { return nil }
        return u
    }

    public static var defaultCacheFile: URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Anathema/update-check.json")
    }

    /// `prefix`: an answer about other releases says nothing about these. An older app may have left one.
    struct Cached: Codable { var checkedAt: Date; var appVersion: String; var update: AvailableUpdate?; var prefix: String? }

    func request(_ url: URL, accept: String) -> URLRequest {
        var r = URLRequest(url: url)
        r.timeoutInterval = Self.timeout
        r.cachePolicy = .reloadIgnoringLocalCacheData
        // the installer says which one it is (apps/shared/CONTRACT.md), the installed app says nothing about itself
        r.setValue(flavor == .installer ? "Anathema-Installer/\(appVersion)" : PlainRequests.userAgent, forHTTPHeaderField: "User-Agent")
        r.setValue(accept, forHTTPHeaderField: "Accept")
        return r
    }

    func fetch(_ url: URL, accept: String) async -> Data? {
        guard let (data, status) = try? await transport.get(request(url, accept: accept)), status == 200 else { return nil }
        return data
    }

    func cached() -> Cached? {
        guard let cacheFile, let data = try? Data(contentsOf: cacheFile) else { return nil }
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .secondsSince1970
        guard let c = try? dec.decode(Cached.self, from: data), c.appVersion == appVersion, c.prefix == flavor.tagPrefix,
              now().timeIntervalSince(c.checkedAt) >= 0, now().timeIntervalSince(c.checkedAt) < Self.ttl else { return nil }
        return c
    }

    func store(_ update: AvailableUpdate?) {
        guard let cacheFile else { return }
        let enc = JSONEncoder(); enc.dateEncodingStrategy = .secondsSince1970
        guard let data = try? enc.encode(Cached(checkedAt: now(), appVersion: appVersion, update: update, prefix: flavor.tagPrefix)) else { return }
        try? FileManager.default.createDirectory(at: cacheFile.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: cacheFile)
    }

    private func releases() async -> [Release]? {
        guard let data = await fetch(feedURL, accept: "application/vnd.github+json") else { return nil }
        return try? JSONDecoder().decode([Release].self, from: data)
    }

    /// The list from the `revoked` release: signed, well formed and not older than one seen before.
    private func revocations(in releases: [Release]) async throws -> SignedRevocations {
        func bad(_ s: String) -> RevocationError { .unavailable(s) }
        // a test feed is one file, so the release is looked up in it
        var tagged = releases.first { $0.tag == RevocationList.tag }
        if !isOverridden {
            tagged = await fetch(UpdateLogic.revokedURL, accept: "application/vnd.github+json")
                .flatMap { try? JSONDecoder().decode(Release.self, from: $0) }
        }
        guard let release = tagged, !release.draft, release.tag == RevocationList.tag else { throw bad("no release tagged revoked") }
        func file(_ name: String) async throws -> Data {
            guard let asset = release.assets.first(where: { $0.name == name }), let url = trusted(asset.url),
                  let data = await fetch(url, accept: "application/octet-stream") else { throw bad("could not download \(name)") }
            return data
        }
        let raw = try await file(RevocationList.listName)
        let signature = try await file(RevocationList.signatureName)
        do { try UpdateSignature.verify(manifest: raw, signatureText: String(decoding: signature, as: UTF8.self), key: key) }
        catch { throw bad("signature: \(error)") }
        let list = try RevocationList.parse(raw)
        let seen = serials.load()
        guard list.serial >= seen else { throw bad("serial \(list.serial) is older than \(seen)") }
        if list.serial > seen { serials.save(list.serial) }
        return SignedRevocations(list: list, raw: raw, signature: signature)
    }

    /// The oldest system a system update can be installed on, from its signed manifest. nil: it doesn't say, or can't be read
    /// now. Installing checks it again.
    private func minFrom(_ release: Release, version: SemVer) async -> SemVer? {
        func file(_ name: String) async -> Data? {
            guard let asset = release.assets.first(where: { $0.name == name }), let url = trusted(asset.url) else { return nil }
            return await fetch(url, accept: "application/octet-stream")
        }
        guard let raw = await file(SystemUpdate.manifestName), let signature = await file(SystemUpdate.signatureName),
              (try? UpdateSignature.verify(manifest: raw, signatureText: String(decoding: signature, as: UTF8.self), key: key)) != nil,
              let manifest = try? ManifestRules.parse(raw), manifest.version == version.string else { return nil }
        return manifest.minFrom.flatMap { SemVer($0) }
    }

    /// The newest release that can go on top of `app`. One that needs an update in between isn't offered before that
    /// one is in. When none fits, the newest: installing it says what is missing.
    private func newestFitting(_ releases: [Release], app: SemVer) async -> (release: Release, version: SemVer)? {
        let all = UpdateLogic.newestFirst(releases, prefix: flavor.tagPrefix)
        if flavor.channel == .system {
            for r in all where app < r.version {
                guard let need = await minFrom(r.release, version: r.version), app < need else { return r }
            }
        }
        return all.first
    }

    /// Asked right before an update is applied: fetches the list afresh and throws unless it is good and does not name `version`.
    public func clearance(for version: String) async throws -> SignedRevocations {
        guard let channel = flavor.channel, let v = SemVer(version) else { throw RevocationError.unavailable("nothing to check \(version) against") }
        guard let releases = await releases() else { throw RevocationError.unavailable("could not reach the releases") }
        let signed = try await revocations(in: releases)
        guard !signed.list.withdraws(v, on: channel) else { throw RevocationError.withdrawn }
        return signed
    }

    public enum Outcome: Equatable, Sendable {
        case available(AvailableUpdate)
        case upToDate
        /// No network, a rate limit, a bad answer: anything that stops the check.
        case failed
    }

    public func check() async -> AvailableUpdate? {
        if case .available(let u) = await outcome() { return u }
        return nil
    }

    /// Like `check`, but says whether there was simply nothing new or the check could not be done.
    /// `useCache: false` is for a button the user pressed.
    public func outcome(useCache: Bool = true) async -> Outcome {
        // A test feed is never cached. A remembered offer is not repeated when it could have been withdrawn since.
        if useCache, !isOverridden, let c = cached(), flavor.channel == nil || c.update == nil {
            return c.update.map(Outcome.available) ?? .upToDate
        }
        guard let app = SemVer(appVersion), var releases = await releases() else { return .failed }
        // the list is only needed when there is something it could withdraw
        if let channel = flavor.channel, let newest = UpdateLogic.newest(releases, prefix: flavor.tagPrefix), newest.version > app {
            guard let list = try? await revocations(in: releases).list else { return .failed }
            releases.removeAll { r in SemVer(tag: r.tag, prefix: flavor.tagPrefix).map { list.withdraws($0, on: channel) } ?? false }
        }
        guard let (release, tag) = await newestFitting(releases, app: app) else { store(nil); return .upToDate }

        var manifest: InstallerManifest?
        if let manifestName = flavor.manifestName, let asset = release.assets.first(where: { $0.name == manifestName }), let url = trusted(asset.url),
           let m = await fetch(url, accept: "application/octet-stream") {
            manifest = try? JSONDecoder().decode(InstallerManifest.self, from: m)
        }
        guard UpdateLogic.shouldOffer(app: app, tag: tag, manifest: manifest), let page = trusted(release.page) else {
            store(nil); return .upToDate
        }
        let name = flavor.assetName(version: tag.string)
        func link(_ n: String) -> URL? { release.assets.first { $0.name == n }.flatMap { trusted($0.url) } }
        let update = AvailableUpdate(version: tag.string, page: page, assetName: name, assetURL: link(name),
                                     sumsURL: link(UpdateLogic.sumsName), sigURL: link(UpdateLogic.sigName),
                                     notes: manifest?.notes ?? (release.body.isEmpty ? nil : release.body),
                                     assets: release.assets.filter { trusted($0.url) != nil })
        store(update)
        return .available(update)
    }
}

/// Used only to show the banner and its fallback without a network: `--mock-update`.
public enum MockUpdate {
    public static let appVersion = "0.1.0"

    public static let releases = """
    [{"tag_name":"installer-v9.9.9","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/installer-v9.9.9",
      "assets":[{"name":"Anathema-macos-9.9.9.zip","browser_download_url":"https://github.com/summythq/anathema/releases/download/installer-v9.9.9/Anathema-macos-9.9.9.zip"},
                {"name":"SHA256SUMS","browser_download_url":"https://github.com/summythq/anathema/releases/download/installer-v9.9.9/SHA256SUMS"},
                {"name":"installer-manifest.json","browser_download_url":"https://github.com/summythq/anathema/releases/download/installer-v9.9.9/installer-manifest.json"}]},
     {"tag_name":"installer-v10.0.0-rc1","draft":false,"prerelease":true,"html_url":"https://github.com/summythq/anathema/releases/tag/x","assets":[]}]
    """

    public static let manifest = #"{"installer":"9.9.9","core":"mock","assets":"mock","notes":"A canned release for testing."}"#

    public static let transport = UpdateTransport { request in
        let path = request.url?.path ?? ""
        if path.hasSuffix("/releases") { return (Data(releases.utf8), 200) }
        if path.hasSuffix("installer-manifest.json") { return (Data(manifest.utf8), 200) }
        return (Data(), 404)
    }

    public static func checker() -> UpdateChecker {
        UpdateChecker(appVersion: appVersion, bundle: BundleInfo(installer: appVersion), transport: transport, cacheFile: nil)
    }
}

/// When the banner may show and when an Update click is accepted.
public enum UpdateGate {
    public static func showBanner(available: Bool, later: Bool, busy: Bool) -> Bool { available && !later && !busy }
    public static func canStart(busy: Bool, working: Bool) -> Bool { !busy && !working }
}

public enum UpdateState: Equatable, Sendable {
    case idle, working
    /// The update could not be done here, so the release page was opened in the browser.
    case openedPage
    /// The release has no good signature or signed version: nothing was installed, and the page is offered.
    case unsigned
}

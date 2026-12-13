import Foundation

public enum Verdict: String, Sendable {
    case works, partly, notYet, unknown

    public init(_ s: CheckStatus) {
        switch s {
        case .supported: self = .works
        case .partial: self = .partly
        case .unsupported: self = .notYet
        case .unknown: self = .unknown
        }
    }
}

/// TODO: the real check comes from anathema-hwdb and will replace `EventStatusVerdicts`. Keep this protocol small.
public protocol HardwareVerdicts {
    func verdict(for part: CheckResult) -> Verdict
}

/// For now the verdict is the status the core's own `check` event carries.
public struct EventStatusVerdicts: HardwareVerdicts {
    public init() {}
    public func verdict(for part: CheckResult) -> Verdict { Verdict(part.status) }
}

public struct CompatData: Decodable, Equatable, Sendable {
    public var source: String?
    public var notWorking: [String]

    enum CodingKeys: String, CodingKey { case source; case notWorking = "not_working" }

    public init(source: String?, notWorking: [String]) { self.source = source; self.notWorking = notWorking }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        source = try c.decodeIfPresent(String.self, forKey: .source)
        notWorking = try c.decodeIfPresent([String].self, forKey: .notWorking) ?? []
    }
}

/// Online copy first (short timeout, the last good one is cached), then the cache, then the copy in the app.
public struct CompatProvider: Sendable {
    public static let remoteURL = URL(string: "https://raw.githubusercontent.com/summythq/anathema/main/crates/anathema-core/data/compat.json")!

    public var fetch: @Sendable (URL) async throws -> Data
    public var cacheFile: URL?
    public var bundledFile: URL?

    public init(fetch: @escaping @Sendable (URL) async throws -> Data = CompatProvider.networkFetch,
                cacheFile: URL? = CompatProvider.defaultCacheFile,
                bundledFile: URL? = CompatProvider.defaultBundledFile) {
        self.fetch = fetch; self.cacheFile = cacheFile; self.bundledFile = bundledFile
    }

    public static let networkFetch: @Sendable (URL) async throws -> Data = { url in
        var request = URLRequest(url: url)
        request.timeoutInterval = 4
        request.cachePolicy = .reloadIgnoringLocalCacheData
        let (data, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
        return data
    }

    public static var defaultCacheFile: URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Anathema/compat.json")
    }

    public static var defaultBundledFile: URL? {
        if let u = Bundle.main.url(forResource: "compat", withExtension: "json") { return u }
        // Bundle.module stops the program when its resource bundle is missing, so look first.
        let name = "Anathema_AnathemaKit.bundle"
        let found = [Bundle.main.resourceURL, Bundle.main.bundleURL].contains {
            $0.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent(name).path) } ?? false
        }
        return found ? Bundle.module.url(forResource: "compat", withExtension: "json") : nil
    }

    public func load() async -> CompatData? {
        if let data = try? await fetch(Self.remoteURL), let parsed = try? JSONDecoder().decode(CompatData.self, from: data) {
            if let cacheFile {
                try? FileManager.default.createDirectory(at: cacheFile.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? data.write(to: cacheFile)
            }
            return parsed
        }
        for file in [cacheFile, bundledFile] {
            if let file, let data = try? Data(contentsOf: file), let parsed = try? JSONDecoder().decode(CompatData.self, from: data) {
                return parsed
            }
        }
        return nil
    }
}

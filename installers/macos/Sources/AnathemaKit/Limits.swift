import Foundation

/// One line of "What does not work yet", with an optional longer note.
public struct LimitItem: Equatable, Sendable {
    public var text: String
    public var detail: String?
    public init(text: String, detail: String? = nil) { self.text = text; self.detail = detail }
}

/// The one place the limits URL lives. It is the hwdb PR branch for now:
/// after the merge it becomes https://raw.githubusercontent.com/summythq/anathema-hwdb/main/data/limits.json
public enum LimitsSource {
    public static let url = URL(string: "https://raw.githubusercontent.com/summythq/anathema-hwdb/agent/hwdb-rust/data/limits.json")!
}

/// The schema of limits.json is not published yet, so this reads what it can. Accepted shapes:
/// an array of strings, an array of objects, or an object holding such an array under `limits`, `items` or `limitations`.
/// An object's text is the first of `text`, `title`, `summary`; its note is the first of `detail`, `note`.
public enum LimitsParser {
    static let textKeys = ["text", "title", "summary"]
    static let detailKeys = ["detail", "note"]
    static let wrapperKeys = ["limits", "items", "limitations"]

    public static func parse(_ data: Data) -> [LimitItem]? {
        guard let root = try? JSONSerialization.jsonObject(with: data) else { return nil }
        var list: [Any]?
        if let a = root as? [Any] {
            list = a
        } else if let o = root as? [String: Any] {
            list = wrapperKeys.lazy.compactMap { o[$0] as? [Any] }.first
        }
        guard let list else { return nil }
        let items: [LimitItem] = list.compactMap { entry in
            if let s = entry as? String { return clean(s).map { LimitItem(text: $0) } }
            guard let o = entry as? [String: Any],
                  let text = textKeys.lazy.compactMap({ (o[$0] as? String).flatMap(clean) }).first else { return nil }
            return LimitItem(text: text, detail: detailKeys.lazy.compactMap { (o[$0] as? String).flatMap(clean) }.first)
        }
        return items.isEmpty ? nil : items
    }

    private static func clean(_ s: String) -> String? {
        let t = s.replacingOccurrences(of: "`", with: "").trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? nil : t
    }
}

/// Online copy first (short timeout, the last good one is cached), then the cache, then the copy in the app.
public struct LimitsProvider: Sendable {
    public var fetch: @Sendable (URL) async throws -> Data
    public var cacheFile: URL?
    public var bundledFile: URL?

    public init(fetch: @escaping @Sendable (URL) async throws -> Data = CompatProvider.networkFetch,
                cacheFile: URL? = LimitsProvider.defaultCacheFile,
                bundledFile: URL? = LimitsProvider.defaultBundledFile) {
        self.fetch = fetch; self.cacheFile = cacheFile; self.bundledFile = bundledFile
    }

    public static var defaultCacheFile: URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Anathema/limits.json")
    }

    public static var defaultBundledFile: URL? {
        if let u = Bundle.main.url(forResource: "limits", withExtension: "json") { return u }
        // Bundle.module stops the program when its resource bundle is missing, so look first.
        let name = "Anathema_AnathemaKit.bundle"
        let found = [Bundle.main.resourceURL, Bundle.main.bundleURL].contains {
            $0.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent(name).path) } ?? false
        }
        return found ? Bundle.module.url(forResource: "limits", withExtension: "json") : nil
    }

    public func load() async -> [LimitItem] {
        if let data = try? await fetch(LimitsSource.url), let parsed = LimitsParser.parse(data) {
            if let cacheFile {
                try? FileManager.default.createDirectory(at: cacheFile.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? data.write(to: cacheFile)
            }
            return parsed
        }
        for file in [cacheFile, bundledFile] {
            if let file, let data = try? Data(contentsOf: file), let parsed = LimitsParser.parse(data) { return parsed }
        }
        return []
    }
}

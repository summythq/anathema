import Foundation

public struct Disk: Equatable, Hashable, Sendable {
    public struct Partition: Equatable, Hashable, Sendable {
        public var id: String
        public var size: Int
        public init(id: String, size: Int) { self.id = id; self.size = size }
    }
    public var id: String
    public var model: String
    public var size: Int
    public var bus: String
    public var removable: Bool
    public var system: Bool
    public var partitions: [Partition]
    public var volumes: [String]

    public init(id: String, model: String, size: Int, bus: String, removable: Bool, system: Bool,
                partitions: [Partition] = [], volumes: [String] = []) {
        self.id = id; self.model = model; self.size = size; self.bus = bus
        self.removable = removable; self.system = system
        self.partitions = partitions; self.volumes = volumes
    }
}

public enum CheckStatus: String, Sendable {
    case supported, partial, unsupported, unknown
}

public struct CheckResult: Equatable, Hashable, Sendable {
    public var item: String
    public var name: String
    public var status: CheckStatus
    public var detail: String
    /// The full PCI class code when the reader knows it (6 hex digits). Otherwise a coarse prefix is used per kind of part.
    public var classCode: String?

    public init(item: String, name: String, status: CheckStatus, detail: String, classCode: String? = nil) {
        self.item = item; self.name = name; self.status = status; self.detail = detail; self.classCode = classCode
    }

    /// The order the parts are shown in.
    public static let partOrder = ["cpu", "ram", "firmware", "secure-boot", "storage", "network", "gpu", "audio", "usb"]
}

public enum CoreEvent: Equatable, Sendable {
    case step(id: String, title: String)
    case progress(done: Int, total: Int, unit: String)
    case log(level: String, text: String)
    case warn(text: String)
    case error(code: String, text: String, hint: String)
    case done
    case check(CheckResult)
    case limitation(text: String)
    case disk(Disk)
    case license(sha256: String, text: String)
    case fetched(path: String, build: String)
    case built(out: String, user: String)
    case report(path: String, files: [String])
    case next(steps: [String])
}

/// One line of core stdout. Anything that is not a known event with its required fields returns nil.
public enum EventParser {
    public static func parse(line: String) -> CoreEvent? {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("{"), let data = trimmed.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let name = object["event"] as? String else { return nil }

        func str(_ key: String) -> String? { object[key] as? String }
        func int(_ key: String) -> Int? {
            guard let n = object[key] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
            return n.intValue
        }
        func bool(_ key: String) -> Bool? {
            guard let n = object[key] as? NSNumber, CFGetTypeID(n) == CFBooleanGetTypeID() else { return nil }
            return n.boolValue
        }

        switch name {
        case "step":
            guard let id = str("id"), let title = str("title") else { return nil }
            return .step(id: id, title: title)
        case "progress":
            guard let done = int("done"), let total = int("total"), let unit = str("unit") else { return nil }
            return .progress(done: done, total: total, unit: unit)
        case "log":
            guard let text = str("text") else { return nil }
            return .log(level: str("level") ?? "info", text: text)
        case "warn":
            guard let text = str("text") else { return nil }
            return .warn(text: text)
        case "error":
            guard let code = str("code"), let text = str("text") else { return nil }
            return .error(code: code, text: text, hint: str("hint") ?? "")
        case "done":
            return .done
        case "check":
            guard let item = str("item"), let n = str("name") else { return nil }
            let status = CheckStatus(rawValue: str("status") ?? "") ?? .unknown
            return .check(CheckResult(item: item, name: n, status: status, detail: str("detail") ?? ""))
        case "limitation":
            guard let text = str("text") else { return nil }
            return .limitation(text: text)
        case "disk":
            guard let id = str("id"), let size = int("size") else { return nil }
            var parts: [Disk.Partition] = []
            for case let p as [String: Any] in (object["partitions"] as? [Any] ?? []) {
                if let pid = p["id"] as? String, let psize = (p["size"] as? NSNumber)?.intValue {
                    parts.append(.init(id: pid, size: psize))
                }
            }
            let volumes = (object["volumes"] as? [Any] ?? []).compactMap { $0 as? String }
            return .disk(Disk(id: id, model: str("model") ?? "", size: size, bus: str("bus") ?? "",
                              removable: bool("removable") ?? false, system: bool("system") ?? false,
                              partitions: parts, volumes: volumes))
        case "license":
            guard let text = str("text") else { return nil }
            return .license(sha256: str("sha256") ?? "", text: text)
        case "fetched":
            guard let path = str("path") else { return nil }
            return .fetched(path: path, build: str("build") ?? "")
        case "built":
            guard let out = str("out") else { return nil }
            return .built(out: out, user: str("user") ?? "")
        case "report":
            guard let path = str("path") else { return nil }
            return .report(path: path, files: (object["files"] as? [Any] ?? []).compactMap { $0 as? String })
        case "next":
            guard let steps = object["steps"] as? [Any] else { return nil }
            return .next(steps: steps.compactMap { $0 as? String })
        default:
            return nil
        }
    }
}

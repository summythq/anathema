import Foundation

/// A drive as `anathema-flash disks --json` describes it. Only drives with `ok == true` are ever shown.
public struct Drive: Equatable, Hashable, Sendable {
    public var id: String
    public var model: String
    public var size: Int
    public var bus: String
    public var removable: Bool
    public var system: Bool
    public var ok: Bool
    public var why: String
    public var reason: String
    public var volumes: [String]
    public var partitionCount: Int
    public var serial: String
    /// Which drive it is, for the helper: passed back unread.
    public var identity: String
    /// What the person types to confirm: the name and the end of the serial number.
    public var confirm: String

    public init(id: String, model: String, size: Int, bus: String = "usb", removable: Bool = true, system: Bool = false,
                ok: Bool = true, why: String = "", reason: String = "", volumes: [String] = [], partitionCount: Int = 0,
                serial: String = "", identity: String = "", confirm: String = "") {
        self.id = id; self.model = model; self.size = size; self.bus = bus; self.removable = removable
        self.system = system; self.ok = ok; self.why = why; self.reason = reason
        self.volumes = volumes; self.partitionCount = partitionCount
        self.serial = serial; self.identity = identity; self.confirm = confirm
    }
}

/// One line of `anathema-flash --json` output (apps/shared/FLASHER.md, "Events").
public enum FlashEvent: Equatable, Sendable {
    case step(id: String, title: String)
    case progress(done: Int, total: Int, unit: String)
    case log(text: String)
    case warn(text: String)
    case disk(Drive)
    case fetched(path: String, sha256: String, version: String)
    case next(steps: [String])
    /// `macos-info`: whether a copy of macOS can be put on the drive, its download and the smallest drive for it.
    case macos(available: Bool, build: String, download: Int, drive: Int)
    case macosFetched(path: String, bytes: Int)
    case error(code: String, text: String, hint: String, details: String = "", wrote: Bool = false)
    case done
}

public enum EventParser {
    /// Anything that is not JSON, not a known event or lacks its required fields returns nil (and is ignored).
    public static func parse(line: String) -> FlashEvent? {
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
            guard let done = int("done"), let total = int("total") else { return nil }
            return .progress(done: done, total: total, unit: str("unit") ?? "bytes")
        case "log":
            guard let text = str("text") else { return nil }
            return .log(text: text)
        case "warn":
            guard let text = str("text") else { return nil }
            return .warn(text: text)
        case "disk":
            guard let id = str("id"), let size = int("size") else { return nil }
            return .disk(Drive(id: id, model: str("model") ?? "", size: size, bus: str("bus") ?? "",
                               removable: bool("removable") ?? false, system: bool("system") ?? false,
                               // A drive that does not say it is fine is not fine.
                               ok: bool("ok") ?? false, why: str("why") ?? "", reason: str("reason") ?? "",
                               volumes: (object["volumes"] as? [Any] ?? []).compactMap { $0 as? String },
                               partitionCount: (object["partitions"] as? [Any])?.count ?? 0,
                               serial: str("serial") ?? "", identity: str("identity") ?? "", confirm: str("confirm") ?? ""))
        case "fetched":
            guard let path = str("path"), let sha = str("sha256") else { return nil }
            return .fetched(path: path, sha256: sha, version: str("version") ?? "")
        case "macos":
            guard let available = bool("available") else { return nil }
            return .macos(available: available, build: str("build") ?? "", download: int("download") ?? 0, drive: int("drive") ?? 0)
        case "macos-fetched":
            guard let path = str("path") else { return nil }
            return .macosFetched(path: path, bytes: int("bytes") ?? 0)
        case "next":
            guard let steps = object["steps"] as? [Any] else { return nil }
            return .next(steps: steps.compactMap { $0 as? String })
        case "error":
            guard let code = str("code"), let text = str("text") else { return nil }
            return .error(code: code, text: text, hint: str("hint") ?? "", details: str("details") ?? "", wrote: bool("wrote") ?? false)
        case "done":
            return .done
        default:
            return nil
        }
    }
}

import Foundation

/// The identity of a Mac the person owns, while it is being entered. Checked for its form only: nothing here says which
/// numbers Apple gives out, and nothing makes one up.
struct MacIdentity: Equatable, Sendable {
    enum Field: String, CaseIterable, Sendable {
        case model, serial, boardSerial = "board_serial", uuid, rom

        var title: String {
            switch self {
            case .model: return "Model"
            case .serial: return "Serial number"
            case .boardSerial: return "Board serial number"
            case .uuid: return "Hardware UUID"
            case .rom: return "ROM"
            }
        }

        /// In the middle of a sentence.
        var name: String {
            switch self {
            case .model: return "model"
            case .serial: return "serial number"
            case .boardSerial: return "board serial number"
            case .uuid: return "hardware UUID"
            case .rom: return "ROM"
            }
        }
    }

    var model = "", serial = "", boardSerial = "", uuid = "", rom = ""

    subscript(f: Field) -> String {
        get {
            switch f {
            case .model: return model
            case .serial: return serial
            case .boardSerial: return boardSerial
            case .uuid: return uuid
            case .rom: return rom
            }
        }
        set {
            switch f {
            case .model: model = newValue
            case .serial: serial = newValue
            case .boardSerial: boardSerial = newValue
            case .uuid: uuid = newValue
            case .rom: rom = newValue
            }
        }
    }

    /// As the update helper and the loader want it.
    static func tidy(_ value: String, _ f: Field) -> String {
        var v = value.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
        guard f != .model else { return v }
        v = v.uppercased()
        guard f == .rom else { return v }
        if v.contains("%") { return unescape(v) ?? v }
        if v.hasPrefix("0X") { v.removeFirst(2) }
        return String(v.filter { !" :-<>".contains($0) })
    }

    /// The nvram command writes bytes that are no letters as %xx and the rest as they are.
    private static func unescape(_ s: String) -> String? {
        var out = "", rest = Substring(s)
        while let c = rest.first {
            if c == "%" {
                let hex = rest.dropFirst().prefix(2)
                guard hex.count == 2, hex.allSatisfy(\.isHexDigit) else { return nil }
                out += hex; rest = rest.dropFirst(3)
            } else {
                guard let a = c.asciiValue else { return nil }
                out += String(format: "%02X", a); rest = rest.dropFirst()
            }
        }
        return out
    }

    var tidied: MacIdentity {
        var t = MacIdentity()
        for f in Field.allCases { t[f] = Self.tidy(self[f], f) }
        return t
    }

    /// Mirrors the loader's check (crates/anathema-xboot/src/identity.rs), which has the last word.
    func hasForm(_ f: Field) -> Bool {
        let v = Self.tidy(self[f], f)
        func matches(_ re: String) -> Bool { v.range(of: "\\A(?:\(re))\\z", options: .regularExpression) != nil }
        func varied(_ s: String) -> Bool {
            let bytes = stride(from: 0, to: s.count - 1, by: 2).map { s.dropFirst($0).prefix(2) }
            return Set(bytes).count > 1
        }
        switch f {
        case .model: return v.count <= 32 && matches("[A-Za-z][A-Za-z0-9]*[0-9],[0-9]+")
        case .serial: return matches("[A-Z0-9]{8,14}")
        case .boardSerial: return matches("[A-Z0-9]{13,17}")
        case .uuid: return matches("[0-9A-F]{8}(?:-[0-9A-F]{4}){3}-[0-9A-F]{12}") && varied(v.filter { $0 != "-" })
        case .rom: return matches("[0-9A-F]{12}") && varied(v)
        }
    }

    var isComplete: Bool { Field.allCases.allSatisfy(hasForm) }
    var isEmpty: Bool { Field.allCases.allSatisfy { self[$0].trimmingCharacters(in: .whitespaces).isEmpty } }

    /// One sentence about what is still wrong, or nil.
    var problem: String? {
        let empty = Field.allCases.filter { self[$0].trimmingCharacters(in: .whitespaces).isEmpty }
        if empty.count == Field.allCases.count { return nil }
        if !empty.isEmpty { return "The \(Self.list(empty)) \(empty.count == 1 ? "is" : "are") missing." }
        let odd = Field.allCases.filter { !hasForm($0) }
        guard !odd.isEmpty else { return nil }
        return "The \(Self.list(odd)) \(odd.count == 1 ? "doesn't" : "don't") look complete. Copy \(odd.count == 1 ? "it" : "them") again."
    }

    private static func list(_ f: [Field]) -> String {
        f.map(\.name).formatted(.list(type: .and).locale(Locale(identifier: "en_US")))
    }
}

// MARK: reading a pasted text

extension MacIdentity {
    static let nothingFound = "There is no Mac identity in that text. Copy all of it and paste again."
    private static let nvram = "4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:"
    private static let tooLong = 256 * 1024

    /// Sorts a pasted text into the fields: lines like "Serial: ...", what System Information and the nvram command show
    /// on a Mac, or a PlatformInfo section as property list text. nil when there is nothing of the kind in it.
    static func parse(_ text: String) -> MacIdentity? {
        guard text.utf8.count <= tooLong else { return nil }
        let found = text.contains("<key>") ? fromPlist(text) : fromLines(text)
        return found.flatMap { $0.isEmpty ? nil : $0.tidied }
    }

    private static let names: [String: Field] = [
        "type": .model, "model": .model, "modelidentifier": .model, "systemproductname": .model,
        "serial": .serial, "serialnumber": .serial, "serialnumbersystem": .serial, "systemserialnumber": .serial,
        "boardserial": .boardSerial, "boardserialnumber": .boardSerial, "mlb": .boardSerial,
        "smuuid": .uuid, "systemuuid": .uuid, "hardwareuuid": .uuid, "uuid": .uuid,
        "applerom": .rom, "rom": .rom,
    ]

    private static func fromLines(_ text: String) -> MacIdentity {
        var id = MacIdentity()
        for line in text.split(whereSeparator: \.isNewline) {
            let line = line.trimmingCharacters(in: .whitespaces)
            var key = "", value = ""
            if line.uppercased().hasPrefix(nvram) {
                let parts = line.dropFirst(nvram.count).split(maxSplits: 1, whereSeparator: \.isWhitespace)
                guard parts.count == 2 else { continue }
                (key, value) = (String(parts[0]), String(parts[1]))
            } else {
                guard let at = line.firstIndex(where: { ":=".contains($0) }) else { continue }
                (key, value) = (String(line[..<at]), String(line[line.index(after: at)...]))
            }
            let plain = key.lowercased().filter { $0.isLetter || $0.isNumber }
            // the first one counts, should there be two
            guard let f = names[plain], id[f].isEmpty else { continue }
            id[f] = value.trimmingCharacters(in: .whitespaces)
        }
        return id
    }

    /// A whole file, one section, or only its keys.
    private static func fromPlist(_ text: String) -> MacIdentity? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let tries = t.contains("<plist") ? [t] : ["<plist version=\"1.0\">\(t)</plist>", "<plist version=\"1.0\"><dict>\(t)</dict></plist>"]
        for x in tries {
            guard let root = try? PropertyListSerialization.propertyList(from: Data(x.utf8), format: nil), let d = section(root, depth: 0) else { continue }
            func string(_ k: String) -> String { d[k] as? String ?? "" }
            let rom = (d["ROM"] as? Data).map { $0.map { String(format: "%02X", $0) }.joined() } ?? string("ROM")
            return MacIdentity(model: string("SystemProductName"), serial: string("SystemSerialNumber"), boardSerial: string("MLB"),
                               uuid: string("SystemUUID"), rom: rom)
        }
        return nil
    }

    private static func section(_ node: Any, depth: Int) -> [String: Any]? {
        guard depth < 8, let d = node as? [String: Any] else { return nil }
        if d["SystemSerialNumber"] != nil || d["MLB"] != nil || d["SystemProductName"] != nil { return d }
        for k in ["PlatformInfo", "Generic"] { if let v = d[k], let s = section(v, depth: depth + 1) { return s } }
        for k in d.keys.sorted() { if let s = section(d[k]!, depth: depth + 1) { return s } }
        return nil
    }
}

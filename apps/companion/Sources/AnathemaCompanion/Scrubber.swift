import Foundation

/// Takes out of a text everything that says who the person is or which PC is theirs: serial numbers, ids, user names,
/// computer names, network names, addresses and home paths. Everything the app shows for sharing goes through it.
///
/// Two layers. The values this PC knows about itself are cut out wherever they appear. Patterns catch the rest,
/// including what the installer wrote about another account or network.
struct Scrubber: Equatable, Sendable {
    /// Short and full user names.
    var users: [String] = []
    var computers: [String] = []
    var serials: [String] = []
    var networks: [String] = []

    /// Names that say nothing about anybody. Cutting them out would wreck the text ("Anathema" most of all).
    static let harmless: Set<String> = ["anathema", "root", "admin", "administrator", "user", "guest", "shared", "apple",
                                        "mac", "macbook", "macos", "imac", "pro", "mini", "the", "pc", "local", "wheel", "staff"]

    func clean(_ input: String) -> String {
        // JSON writes a slash as \/ , which would hide a path from every rule below.
        var s = input.replacingOccurrences(of: "\\/", with: "/")
        s = literals(s, serials.filter { $0.count >= 4 }, "[serial number]")
        s = literals(s, networks.filter { $0.count >= 2 }, "[network name]")
        s = literals(s, computers.filter { $0.count >= 3 && !Self.harmless.contains($0.lowercased()) }, "[computer name]")
        for (re, with) in Self.paths { s = re.replace(s, with) }
        s = Self.email.replace(s, "[email]")
        s = Self.networkLines(s)
        for (re, with) in Self.patterns { s = re.replace(s, with) }
        s = Self.ipv6(s)
        s = names(s)
        return s
    }

    /// A file name. Older crash reports end in the computer's name, so anything after the time goes.
    func cleanName(_ name: String) -> String {
        clean(Self.crashSuffix.replace(name, "$1$2"))
    }

    private func literals(_ s: String, _ values: [String], _ with: String) -> String {
        var out = s
        for v in values.sorted(by: { $0.count > $1.count }) {
            out = out.replacingOccurrences(of: v, with: with, options: .caseInsensitive)
        }
        return out
    }

    /// Whole words only, so a user called Al is not cut out of "failed". Two letter names must match the case too.
    private func names(_ s: String) -> String {
        var words = Set<String>()
        for u in users {
            words.insert(u.trimmingCharacters(in: .whitespaces))
            for w in u.split(whereSeparator: { $0 == " " || $0 == "." }) { words.insert(String(w)) }
        }
        var out = s
        for w in words.sorted(by: { $0.count > $1.count }) where w.count >= 2 && !Self.harmless.contains(w.lowercased()) {
            let flags = w.count >= 3 ? "(?i)" : ""
            out = Rule(flags + "(?<![\\p{L}\\p{N}\\[])" + NSRegularExpression.escapedPattern(for: w) + "(?![\\p{L}\\p{N}])")
                .replace(out, "[name]")
        }
        return out
    }

    struct Rule: @unchecked Sendable {
        let re: NSRegularExpression
        init(_ pattern: String) { re = try! NSRegularExpression(pattern: pattern, options: [.anchorsMatchLines]) }
        func replace(_ s: String, _ template: String) -> String {
            re.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: template)
        }
    }

    /// What ends a path. Spaces do not: folder names have them, and losing the rest of a line is the safer mistake.
    private static let pathEnd = #"[^"'\n\r<>|,;:()\[\]{}]"#

    private static let paths: [(Rule, String)] = [
        (Rule(#"(?i)(?:/System/Volumes/Data)?/(?:Users|home)/(?!Shared\b)"# + pathEnd + "+"), "[home path]"),
        (Rule(#"(?i)[A-Z]:\\+Users\\+"# + pathEnd + "+"), "[home path]"),
        (Rule(#"(?<![\w.])~[\w.-]*/"# + pathEnd + "*"), "[home path]"),
        (Rule(#"/Volumes/(?!\[)"# + pathEnd + "+"), "/Volumes/[drive]"),
        (Rule(#"(?:/private)?/var/folders/"# + pathEnd + "+"), "[temporary folder]"),
    ]

    private static let email = Rule(#"[\p{L}\p{N}._%+-]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+"#)

    private static let talksAboutNetworks = Rule(#"(?i)wi-?fi\b|wlan\d|wlp\d|ssid|airport\b|hotspot|\bjoin(?:ing|ed)?\b|is no longer in range"#)
    private static let doubleQuoted = Rule(#""(?!\[)[^"\n]*""#)
    private static let singleQuoted = Rule(#"(?<![\p{L}])'(?!\[)[^'\n]*'(?![\p{L}])"#)

    /// On a line about Wi-Fi, whatever is in quotes is a network's name. JSON lines are left to the key rule, or a
    /// crash report of a network program would lose all its symbols.
    private static func networkLines(_ s: String) -> String {
        s.split(separator: "\n", omittingEmptySubsequences: false).map { sub -> String in
            var line = String(sub)
            let start = line.drop { $0 == " " || $0 == "\t" }.first
            guard start != "\"", start != "{" else { return line }
            let all = NSRange(line.startIndex..., in: line)
            guard talksAboutNetworks.re.firstMatch(in: line, range: all) != nil else { return line }
            line = doubleQuoted.replace(line, "\"[network name]\"")
            return singleQuoted.replace(line, "'[network name]'")
        }.joined(separator: "\n")
    }

    private static let patterns: [(Rule, String)] = [
        // network names by their key
        (Rule(#"(?i)("(?:b?ssid(?:_str)?|IO80211SSID)"\s*[:=]\s*)"[^"\n]*""#), "$1\"[network name]\""),
        (Rule(#"(?i)\b(b?ssid)(\s*[=:]\s*|\s+)(?![\["])[^\n,]+"#), "$1$2[network name]"),
        // serial numbers: after = or : anything, after a space only something with a digit in it
        (Rule(#"(?i)((?:serial[ _-]?(?:number|num|no\b\.?)?(?:[ _-]?string)?|\bS/N)["']?\s*[:=]\s*["']?)(?!\[)[\p{L}\p{N}._-]{4,}"#), "$1[serial number]"),
        (Rule(#"(?i)(\bserial(?:[ _-]?number)?\s+)(?=[\p{L}._-]*\p{N})[\p{L}\p{N}._-]{6,}"#), "$1[serial number]"),
        (Rule(#"(?i)\b(wwn-0x|wwn\.|eui\.|naa\.)[0-9a-f]{8,}"#), "$1[serial number]"),
        // ids that follow one PC or one person around
        (Rule(#"(?i)((?:crashReporterKey|anonymous uuid|incident identifier|incident_id|incident)["']?\s*[:=]\s*["']?)[0-9a-f-]{16,}"#), "$1[id]"),
        (Rule(#"(?i)(?<![0-9a-f])[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?![0-9a-f])"#), "[id]"),
        // what an optional Mac identity holds: board serial, system serial, hardware UUID and ROM
        (Rule(#"(?i)((?<![\p{L}\p{N}])(?:MLB|ROM|BoardSerialNumber|board[ _-]?serial(?:[ _-]?number)?|mlb[ _-]serial(?:[ _-]number)?|SystemSerialNumber|SystemUUID|(?:IOPlatform|hardware )UUID)["']?\s*[=:]\s*["'<]{0,2})(?!\[)(?=[^\s"'<>,;]*\p{N})[\p{L}\p{N}%+/=:-]{6,}"#), "$1[serial number]"),
        (Rule(#"(?i)((?<![\p{L}\p{N}])(?:MLB|board serial)\s+)(?=[A-Z]*\p{N})[A-Z0-9]{10,}"#), "$1[serial number]"),
        (Rule(#"(?i)((?<![\p{L}\p{N}])ROM["']?\s*[=:]?\s*<)[0-9a-f ]{12,}(>)"#), "$1[serial number]$2"),
        (Rule(#"(?i)((?<![\p{L}\p{N}])ROM["']?\s*[=:]\s*["'<]?)(?:[0-9a-f]{2}[:-]?){5}[0-9a-f]{2}(?![0-9a-f])"#), "$1[serial number]"),
        // as the nvram command prints it, bytes as %xx
        (Rule(#"(?i)((?<![\p{L}\p{N}])ROM\s+)(?=\S*%)\S{6,}"#), "$1[serial number]"),
        // hardware addresses
        (Rule(#"(?i)(?<![0-9a-f:-])[0-9a-f]{2}([:-])(?:[0-9a-f]{2}\1){4}[0-9a-f]{2}(?![0-9a-f]|\1[0-9a-f])"#), "[hardware address]"),
        (Rule(#"(?i)\b(en|wl|ww)x[0-9a-f]{12}\b"#), "$1x[hardware address]"),
        (Rule(#"(?i)((?:IOMACAddress|MAC ?Address|hwaddr|bssid)["']?\s*[:=]?\s*<?)[0-9a-f]{12}\b"#), "$1[hardware address]"),
        // IPv4
        (Rule(#"(?<![\d.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?!\.?\d)"#), "[network address]"),
        // names announced by a label, and local host names
        (Rule(#"(?i)\b((?:user ?name|full ?name|account name|computer ?name|host ?name|logname|USER)["']?\s*[:=]\s*["']?)(?![\["'])[^"'\n,;]+"#), "$1[name]"),
        (Rule(#"(?i)(?<![\p{L}\p{N}.\]-])[\p{L}\p{N}][\p{L}\p{N}'’-]*\.(?:local|lan|home)(?![\p{L}\p{N}.-])"#), "[computer name]"),
    ]

    private static let ipv6Candidate = Rule(#"(?<![\p{L}\p{N}_:.])[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){2,7}(?:%[a-z0-9]+)?(?![\p{L}\p{N}_:])"#)

    /// Eight groups, or a "::" with a digit somewhere. A time (12:34:56) and a C++ name (Ab::de) are neither.
    private static func ipv6(_ s: String) -> String {
        let ns = s as NSString
        var out = s as NSString
        for m in ipv6Candidate.re.matches(in: s, range: NSRange(location: 0, length: ns.length)).reversed() {
            let t = ns.substring(with: m.range)
            let groups = t.split(separator: "%")[0].split(separator: ":", omittingEmptySubsequences: false)
            let full = groups.count == 8 && groups.allSatisfy { !$0.isEmpty }
            let short = t.contains("::") && t.contains(where: \.isNumber)
            if full || short { out = out.replacingCharacters(in: m.range, with: "[network address]") as NSString }
        }
        return out as String
    }

    private static let crashSuffix = Rule(#"^(.*\d{4}-\d{2}-\d{2}-\d{6})(?:[_ .][^/]*)?(\.[A-Za-z]+)$"#)
}

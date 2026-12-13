import Foundation

public enum AppInfo {
    public static var version: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "dev"
    }
}

/// The "Add my hardware" link: a prefilled GitHub issue. Nothing is sent by the app itself.
public enum IssueURL {
    public static let base = "https://github.com/summythq/anathema/issues/new"

    /// PCI ids such as 8086:8c31 found in the part names.
    public static func pciIDs(in results: [CheckResult]) -> [String] {
        var seen: [String] = []
        let regex = try! NSRegularExpression(pattern: "\\[([0-9a-fA-F]{4}:[0-9a-fA-F]{4})\\]")
        for r in results {
            let ns = r.name as NSString
            for m in regex.matches(in: r.name, range: NSRange(location: 0, length: ns.length)) {
                let id = ns.substring(with: m.range(at: 1)).lowercased()
                if !seen.contains(id) { seen.append(id) }
            }
        }
        return seen
    }

    public static func body(results: [CheckResult], version: String) -> String {
        var lines = ["Hardware report from the Anathema installer.", "", "Parts:"]
        for r in results {
            var line = "- \(r.item): \(r.name) (\(Texts.verdictLabel(r.status)))"
            if !r.detail.isEmpty { line += ", \(r.detail)" }
            lines.append(line)
        }
        let ids = pciIDs(in: results)
        lines += ["", "PCI ids: " + (ids.isEmpty ? "none" : ids.joined(separator: ", ")), "",
                  "Anathema installer \(version) (macOS)"]
        return lines.joined(separator: "\n")
    }

    public static func make(results: [CheckResult], version: String) -> URL {
        let cpu = results.first { $0.item == "cpu" }?.name
        let title = "Add my hardware" + (cpu.map { ": \($0)" } ?? "")
        let q = "title=\(encode(title))&body=\(encode(body(results: results, version: version)))"
        return URL(string: base + "?" + q)!
    }

    /// Percent encoding that keeps only unreserved characters.
    public static func encode(_ s: String) -> String {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._~")
        let ascii = CharacterSet(charactersIn: Unicode.Scalar(0)...Unicode.Scalar(127))
        allowed = allowed.intersection(ascii)
        return s.addingPercentEncoding(withAllowedCharacters: allowed) ?? ""
    }
}

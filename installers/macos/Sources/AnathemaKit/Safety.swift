import Foundation

/// The safety rules from apps/shared/CONTRACT.md as pure functions.
public enum Safety {
    /// A "32 GB" stick, decimal.
    public static let minStickBytes = 30_500_000_000
    /// Free space needed on the volume holding the out folder.
    public static let requiredFreeBytes: Int64 = 40_000_000_000

    // MARK: disks

    public static func isEligible(_ d: Disk, showFixed: Bool) -> Bool {
        if d.system { return false }
        if d.size < minStickBytes { return false }
        if !d.removable && !showFixed { return false }
        return true
    }

    public static func eligibleDisks(_ disks: [Disk], showFixed: Bool) -> [Disk] {
        disks.filter { isEligible($0, showFixed: showFixed) }
    }

    /// What the user has to type: the model, or the id when the model is empty.
    public static func confirmationName(for d: Disk) -> String {
        let model = d.model.trimmingCharacters(in: .whitespacesAndNewlines)
        return model.isEmpty ? d.id : model
    }

    /// Exact and case sensitive. Only whitespace around the typed text is forgiven.
    public static func confirmationMatches(typed: String, disk: Disk) -> Bool {
        typed.trimmingCharacters(in: .whitespacesAndNewlines) == confirmationName(for: disk)
    }

    public enum Recheck: Equatable, Sendable {
        case ok
        case gone
        case changed
        case nowSystem
    }

    /// Run right before writing, against a fresh `disks` listing.
    public static func recheck(selected: Disk, current: [Disk]) -> Recheck {
        guard let now = current.first(where: { $0.id == selected.id }) else { return .gone }
        if now.system { return .nowSystem }
        if now.model != selected.model || now.size != selected.size { return .changed }
        return .ok
    }

    public static func recheckMessage(_ r: Recheck) -> String? {
        switch r {
        case .ok: return nil
        case .gone: return "The stick is no longer connected. Nothing was written."
        case .changed: return "The disk changed (another model or size). Nothing was written. Choose the stick again."
        case .nowSystem: return "That disk now holds the running system. Nothing was written."
        }
    }

    // MARK: check step

    /// The cpu or firmware row saying "not yet" blocks Next.
    public static func checkBlocksNext(_ rows: [CheckRow]) -> Bool {
        rows.contains { ($0.item == "cpu" || $0.item == "firmware") && $0.verdict == .notYet }
    }

    public static func storageUnsupported(_ results: [CheckResult]) -> Bool {
        results.contains { $0.item == "storage" && $0.status == .unsupported }
    }

    // MARK: account

    public static func isValidUsername(_ s: String) -> Bool {
        guard let first = s.unicodeScalars.first, isAsciiLetter(first) else { return false }
        return s.unicodeScalars.allSatisfy { isAsciiLetter($0) || ($0.value >= 48 && $0.value <= 57) || $0 == "_" }
    }

    private static func isAsciiLetter(_ u: Unicode.Scalar) -> Bool {
        (u.value >= 65 && u.value <= 90) || (u.value >= 97 && u.value <= 122)
    }

    public static func usernameProblem(_ s: String) -> String? {
        if s.isEmpty { return "Choose a user name." }
        if isValidUsername(s) { return nil }
        return "Use letters, digits and _ only, starting with a letter."
    }

    public static func passwordProblem(_ password: String, again: String) -> String? {
        if password.count < 4 { return "The password needs at least 4 characters." }
        if password != again { return "The two passwords are different." }
        return nil
    }

    // MARK: disk space

    /// `doneEspExists` is true when a stick was already built (`O/.done/esp`), which skips the check.
    public static func enoughSpace(freeBytes: Int64?, doneEspExists: Bool) -> Bool {
        if doneEspExists { return true }
        guard let freeBytes else { return false }
        return freeBytes >= requiredFreeBytes
    }

    public static func freeBytes(atOrAbove path: String) -> Int64? {
        var url = URL(fileURLWithPath: path)
        while !FileManager.default.fileExists(atPath: url.path) && url.path != "/" {
            url = url.deletingLastPathComponent()
        }
        let values = try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
        return values?.volumeAvailableCapacityForImportantUsage
    }

    public static func doneEspExists(out: String) -> Bool {
        FileManager.default.fileExists(atPath: out + "/.done/esp")
    }

    // MARK: sizes

    /// Decimal: 1 GB = 10^9 bytes.
    public static func formatSize(_ bytes: Int) -> String {
        let b = Double(bytes)
        if b >= 1e12 { return trimmed(b / 1e12) + " TB" }
        if b >= 1e9 { return trimmed(b / 1e9) + " GB" }
        if b >= 1e6 { return trimmed(b / 1e6) + " MB" }
        if b >= 1e3 { return trimmed(b / 1e3) + " KB" }
        return "\(bytes) B"
    }

    private static func trimmed(_ v: Double) -> String {
        let s = String(format: "%.1f", v)
        return s.hasSuffix(".0") ? String(s.dropLast(2)) : s
    }
}

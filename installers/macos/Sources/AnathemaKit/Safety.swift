import Foundation

/// The safety rules from apps/shared/CONTRACT.md as pure functions.
public enum Safety {
    /// A "32 GB" USB drive, decimal.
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

    /// Why a listed drive cannot be chosen (DESIGN.md 7.3), or nil when it can.
    public static func unavailableReason(_ d: Disk, showFixed: Bool) -> String? {
        if !d.removable && !showFixed { return "This isn\u{2019}t a removable USB drive." }
        if d.size < minStickBytes { return "Use a drive of 32 GB or larger." }
        return nil
    }

    /// Every drive worth listing: the drive this PC runs from is never shown. Sorted by drive number.
    public static func listedDisks(_ disks: [Disk], showFixed: Bool) -> [Disk] {
        disks.filter { !$0.system }.sorted { (driveNumber($0.id) ?? Int.max, $0.id) < (driveNumber($1.id) ?? Int.max, $1.id) }
    }

    /// 4 for "disk4" and for "disk4s2"; nil when the id has no number.
    public static func driveNumber(_ id: String) -> Int? {
        let digits = id.drop { !$0.isNumber }.prefix { $0.isNumber }
        return Int(digits)
    }

    /// "Disk 4", with ", Internal" for a drive that is not removable.
    public static func locationText(_ d: Disk) -> String {
        let base = driveNumber(d.id).map { "Disk \($0)" } ?? d.id
        return d.removable ? base : base + ", Internal"
    }

    /// Volume names for a drive card, "No volumes" when there are none.
    public static func volumeNames(_ d: Disk) -> [String] {
        d.volumes.map { ($0 as NSString).lastPathComponent }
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
        if now.removable != selected.removable { return .gone }
        if now.model != selected.model || now.size != selected.size { return .changed }
        // The core reports no serial, so the partitions and volume names are what tells two drives of one model apart.
        if layout(now) != layout(selected) || volumeNames(now).sorted() != volumeNames(selected).sorted() { return .changed }
        return .ok
    }

    private static func layout(_ d: Disk) -> [String] { d.partitions.map { "\($0.id) \($0.size)" }.sorted() }

    /// The error code of the failure table that explains a failed recheck.
    public static func recheckCode(_ r: Recheck) -> String? {
        switch r {
        case .ok: return nil
        case .gone, .changed: return "drive-gone"
        case .nowSystem: return "system-disk"
        }
    }

    public static func recheckMessage(_ r: Recheck) -> String? {
        switch r {
        case .ok: return nil
        case .gone: return "The USB drive is no longer connected. Nothing was written."
        case .changed: return "The drive changed (another model, size or contents). Nothing was written. Choose the drive again."
        case .nowSystem: return "That drive now holds the running system. Nothing was written."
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
        guard s.count <= 31, let first = s.unicodeScalars.first, isAsciiLetter(first) else { return false }
        return s.unicodeScalars.allSatisfy { isAsciiLetter($0) || ($0.value >= 48 && $0.value <= 57) || $0 == "_" }
    }

    private static func isAsciiLetter(_ u: Unicode.Scalar) -> Bool {
        (u.value >= 65 && u.value <= 90) || (u.value >= 97 && u.value <= 122)
    }

    public static func usernameProblem(_ s: String) -> String? {
        isValidUsername(s) ? nil : Texts.userProblem
    }

    public static func passwordProblem(_ password: String, again: String) -> String? {
        if password.count < 4 { return Texts.passwordShort }
        if password != again { return Texts.passwordMismatch }
        return nil
    }

    // MARK: disk space

    /// `doneEspExists` is true when an installer was already built (`O/.done/esp`), which skips the check.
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

    // MARK: compiler

    /// True when a developer folder is selected (command line tools or Xcode). Asking this never opens Apple's
    /// install prompt, which running /usr/bin/clang without them would.
    public static func compilerInstalled(xcodeSelect: String = "/usr/bin/xcode-select") -> Bool {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: xcodeSelect)
        p.arguments = ["-p"]
        let out = Pipe()
        p.standardOutput = out
        p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return false }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        let dir = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        return p.terminationStatus == 0 && FileManager.default.fileExists(atPath: dir)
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

import Foundation

/// The pure rules around choosing and confirming a drive. The real checks are `anathema-flash`'s; these only decide
/// what the window shows.
public enum Safety {
    /// What the drive is called: the model, or the id when the model is empty.
    public static func name(for d: Drive) -> String {
        let model = d.model.trimmingCharacters(in: .whitespacesAndNewlines)
        return model.isEmpty ? d.id : model
    }

    /// The text the helper asks for, exact and case sensitive. Only whitespace around the typed text is forgiven.
    public static func nameMatches(typed: String, drive: Drive) -> Bool {
        let asked = drive.confirm.trimmingCharacters(in: .whitespacesAndNewlines)
        return !asked.isEmpty && typed.trimmingCharacters(in: .whitespacesAndNewlines) == asked
    }

    /// Only drives the helper says may be written, in a steady order.
    public static func listed(_ drives: [Drive]) -> [Drive] {
        drives.filter { $0.ok && !$0.system }.sorted { ($0.model, $0.id) < ($1.model, $1.id) }
    }

    /// Drives that look like another one that is plugged in, or that no PC could start from: shown with the reason, never to
    /// be picked.
    public static func alike(_ drives: [Drive]) -> [Drive] {
        drives.filter { !$0.ok && !$0.system && ["not-alone", "sector-size"].contains($0.reason) }.sorted { ($0.model, $0.id) < ($1.model, $1.id) }
    }

    public static func serialText(_ d: Drive) -> String { d.serial.isEmpty ? "no serial number" : "serial \(d.serial)" }

    public enum Recheck: Equatable, Sendable { case same, changed }

    /// Before writing: the drive picked earlier must still be listed and writable. When the text to type is another one, a
    /// drive was plugged in that looks like it.
    public static func recheck(selected: Drive, current: [Drive]) -> Recheck {
        guard let now = current.first(where: { $0.id == selected.id }), now.ok, !now.system,
              now.model == selected.model, now.size == selected.size,
              now.identity == selected.identity, now.confirm == selected.confirm else { return .changed }
        return .same
    }

    /// Volume names for a drive card.
    public static func volumeNames(_ d: Drive) -> [String] {
        d.volumes.map { ($0 as NSString).lastPathComponent }
    }

    /// "31.9 GB", decimal, at most one decimal.
    public static func formatSize(_ bytes: Int) -> String {
        let gb = Double(bytes) / 1_000_000_000
        if gb >= 1 { return trimmed(gb) + " GB" }
        return trimmed(Double(bytes) / 1_000_000) + " MB"
    }

    /// A download as "about X" wants it: whole gigabytes, or the plain size below one.
    public static func roundSize(_ bytes: Int) -> String {
        bytes < 1_000_000_000 ? formatSize(bytes) : "\(Int((Double(bytes) / 1_000_000_000).rounded())) GB"
    }

    /// The size on the box of the smallest drive that holds `bytes`. Drives hold a little less than they say
    /// (a "16 GB" one about 15.5).
    public static func soldSize(_ bytes: Int) -> String {
        let sizes = [4, 8, 16, 32, 64, 128, 256, 512]
        guard let gb = sizes.first(where: { bytes <= $0 * 968_750_000 }) else { return formatSize(bytes) }
        return "\(gb) GB"
    }

    private static func trimmed(_ v: Double) -> String {
        let s = String(format: "%.1f", v)
        return s.hasSuffix(".0") ? String(s.dropLast(2)) : s
    }
}

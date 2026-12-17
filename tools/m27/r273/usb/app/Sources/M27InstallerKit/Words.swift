import Foundation

/// The decisions about what was typed and what the script printed, and the sentences that name a disk.
public enum Confirmation {
    /// The exact identifier: no trimming, no other case.
    public static func matches(typed: String, target: Target?) -> Bool {
        guard let target else { return false }
        return typed.utf8.elementsEqual(target.id.utf8)
    }

    public static func label(_ d: Target?) -> String {
        guard let d else { return "Type the disk identifier of the disk you chose (for example disk2) to confirm:" }
        if d.isPartition {
            return "Two partitions are erased: \(d.id) (\(d.sizeText)) and the startup partition before it (\(d.esp ?? "")). "
                + "Other systems that start from it will stop booting. Type \(d.id) to confirm:"
        }
        return "Type \(d.id) to confirm that \(d.model) (\(d.sizeText)) will be erased:"
    }

    public static func question(_ d: Target) -> String { "Erase \(d.model) (\(d.sizeText))?" }

    public static func consequence(_ d: Target) -> String {
        if d.isPartition {
            return "This erases: \(d.erases), and the startup partition before it (\(d.esp ?? "")). Everything on them is "
                + "permanently lost. Other systems that start from that startup partition will stop booting. This cannot be undone."
        }
        return "This erases: \(d.erases). Everything on them is permanently lost. This cannot be undone."
    }
}

public enum Failure {
    /// install-to-disk.sh logs "erasing now" before its first destructive command. `run` is this run's part of the log;
    /// if there is none (it can't be read), assume the worst.
    public static func mayHaveErased(run: Data) -> Bool {
        run.isEmpty || run.range(of: Data("m27inst: erasing now".utf8)) != nil
    }

    public static func what(erased: Bool) -> String {
        erased ? "The chosen disk may already be erased and will not start. Choose Rescan, select it and try again."
               : "Nothing was erased. Choose Show Details for the reason, or Rescan and choose another disk."
    }
}

/// Shows whole lines only, and hides the harmless "dyld[N]: open() failed due to 2" noise every child process prints
/// on this system (the full log file on disk keeps it).
public struct LogFilter {
    private var partial = ""

    public init() {}

    /// The new whole lines to show, "" when there are none.
    public mutating func take(_ chunk: String) -> String {
        // by unicode scalar, so that "\r\n" still splits at its line feed
        partial.unicodeScalars.append(contentsOf: chunk.unicodeScalars)
        let scalars = partial.unicodeScalars
        guard let nl = scalars.lastIndex(of: "\n") else { return "" }
        let whole = String(scalars[...nl])
        partial = String(scalars[scalars.index(after: nl)...])
        var out = ""
        for line in whole.unicodeScalars.split(separator: "\n") {
            let s = String(line)
            if s.wholeMatch(of: /dyld\[[0-9]+\]: open\(\) failed due to 2/) != nil { continue }
            out += s + "\n"
        }
        return out
    }
}

public enum ProgressChange: Equatable {
    /// The size of the copy is known: the bar turns determinate at zero.
    case sized
    /// The status line and the percentage of the copy.
    case copying(percent: Double, status: String)
    case finishing
}

/// install-to-disk.sh prints "copy size: N MiB" once, then "... copying, M MiB used on target" every 30 s: the bar turns
/// determinate for the copy (capped at 99%, the ESP step and sync come after).
public struct CopyProgress {
    private var copyMiB = 0.0
    private var finishing = false

    public init() {}

    public mutating func read(_ s: String) -> [ProgressChange] {
        var out: [ProgressChange] = []
        if let m = s.firstMatch(of: /copy size: ([0-9]+) MiB/) {
            copyMiB = Double(m.1) ?? 0
            if copyMiB > 0 { out.append(.sized) }
        }
        if s.contains("root copy done") { finishing = true; return out + [.finishing] }
        if copyMiB <= 0 || finishing { return out }
        for u in s.matches(of: /copying, ([0-9]+) MiB used/) {
            let used = Double(u.1) ?? 0
            let pct = 100.0 * used / copyMiB
            if pct >= 99.0 { finishing = true; return out + [.finishing] }  // the size is approximate: don't sit at 99%
            out.append(.copying(percent: pct, status: String(
                format: "Copying the system: %.0f%% (%.1f of about %.1f GB). Do not power off or remove the stick.",
                pct, used / 1024.0, copyMiB / 1024.0)))
        }
        return out
    }
}

import AppKit
import Observation
import M27InstallerKit

enum StatusKind { case info, warning, progress, success, failure }

enum Question: Identifiable, Equatable {
    case tickEveryBox
    case erase(Target)
    case failed(String)

    var id: String {
        switch self {
        case .tickEveryBox: return "tick"
        case .erase(let d): return "erase-\(d.id)"
        case .failed: return "failed"
        }
    }
}

let warnings = [
    "This is BETA software. It can fail, lose data, or leave the computer unable to boot.",
    "Installing ERASES the disk or partition I choose. With a partition it also erases the startup partition before it. Everything on them (files, other systems, and on a whole disk all its partitions) is permanently lost. I have a backup.",
    "anathema is not made, supported or endorsed by Apple. Running macOS on non-Apple hardware is against Apple's software license terms; I take responsibility for that.",
    "iCloud, iMessage, FaceTime, the App Store and Continuity probably will not work. Some hardware (Wi-Fi, Bluetooth, sleep, audio, graphics acceleration) may not work.",
    "Never use Apple's Software Update on this system: it would break it. Updates come only from anathema.",
    "Real PCs are much less tested than virtual machines. I use this entirely at my own risk.",
]

@MainActor @Observable
final class Model {
    let dry: Bool
    @ObservationIgnored let diskutil: Diskutil

    /// Every box must be ticked before the installer shows any disk. Quit leaves everything untouched.
    var accepted = false
    var ticks = Array(repeating: false, count: warnings.count)
    var targets: [Target] = []
    private(set) var selectedID: String?
    var typed = ""
    var confirmEnabled = false
    /// Counts up when the confirmation field should take the keyboard.
    var focusField = 0
    var status = ""
    var statusKind = StatusKind.info
    var question: Question?
    private(set) var installing = false
    var succeeded = false
    var barVisible = false
    /// nil is indeterminate.
    var fraction: Double?
    var log = ""
    var logVisible = false
    var detailsOffered = false

    @ObservationIgnored var announce: (String) -> Void = { _ in }
    @ObservationIgnored private var filter = LogFilter()
    @ObservationIgnored private var progress = CopyProgress()
    @ObservationIgnored private var follow: Timer?
    @ObservationIgnored private var followPath: String?
    @ObservationIgnored private var followOff: UInt64 = 0
    /// Where this run's part of the log begins.
    @ObservationIgnored private var runStart: UInt64 = 0
    /// keeps App Nap and idle sleep away while installing
    @ObservationIgnored private var activity: NSObjectProtocol?

    init(dry: Bool, diskutil: @escaping Diskutil) {
        self.dry = dry
        self.diskutil = diskutil
    }

    var selected: Target? { targets.first { $0.id == selectedID } }
    var canErase: Bool { !installing && !succeeded && Confirmation.matches(typed: typed, target: selected) }

    // MARK: warnings

    func proceed() {
        guard ticks.allSatisfy({ $0 }) else { question = .tickEveryBox; return }
        accepted = true
        rescan()
    }

    // MARK: choosing

    /// status text stays in the ink colour, the notice carries the state; VoiceOver hears every change
    func setStatus(_ s: String, _ kind: StatusKind) {
        let changed = status != s
        status = s
        statusKind = kind
        if changed { announce(s) }
    }

    private func scan() -> (targets: [Target], note: String?) { Disks.candidates(dry: dry, diskutil: diskutil) }

    func rescan() {
        if installing { return }
        let found = scan()
        targets = found.targets
        selectedID = nil
        typed = ""
        confirmEnabled = false
        if targets.isEmpty {
            setStatus(found.note ?? "No suitable disk found. The installer needs an internal or external disk of at least 64 GB "
                + "(the USB stick you booted from is never offered). Connect one and press Rescan. "
                + "If your disk is installed but not listed, set SATA mode to AHCI in your firmware settings "
                + "(RAID / Intel RST mode hides SATA disks from macOS).", .warning)
        } else {
            setStatus("\(targets.count) target\(targets.count == 1 ? "" : "s") found (disks and partitions). Select one.", .info)
        }
    }

    func select(_ id: String) {
        if installing || succeeded || id == selectedID { return }
        selectedID = id
        typed = ""
        confirmEnabled = true
        focusField += 1
    }

    func askToErase() {
        guard canErase, let d = selected else { return }
        question = .erase(d)
    }

    func erase(_ d: Target) {
        question = nil
        // disks can be swapped or renumbered while the question is on screen: look again before erasing
        let now = scan().targets
        guard Disks.unchanged(targets, now) else {
            rescan()
            setStatus("The disks changed. Nothing was erased. Choose the disk again.", .warning)
            return
        }
        start(d)
    }

    // MARK: installing

    private func start(_ d: Target) {
        installing = true
        confirmEnabled = false
        progress = CopyProgress()
        barVisible = true
        fraction = nil
        log = ""
        logVisible = true
        detailsOffered = false
        setStatus("Installing onto \(d.id) ... do not power off or remove the stick.", .progress)
        FileManager.default.createFile(atPath: System.startedPath, contents: Data())  // tells the agent not to relaunch
        // The display follows the log file rather than a pipe, so the script can never block on its output, and the
        // activity keeps App Nap, idle system sleep and idle display sleep away for the whole install (the copy takes
        // long enough for the default 10 min display sleep to blank the progress).
        activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .idleDisplaySleepDisabled, .latencyCritical], reason: "Installing macOS 27")
        let path = dry ? System.dryLogPath : System.logPath
        followPath = path
        followOff = ((try? FileManager.default.attributesOfItem(atPath: path))?[.size] as? NSNumber)?.uint64Value ?? 0
        runStart = followOff
        let t = Process()
        t.executableURL = URL(fileURLWithPath: "/bin/sh")
        t.arguments = [System.script, d.id] + (dry ? ["--dry-run"] : [])
        var env = ProcessInfo.processInfo.environment
        env["M27_LOG"] = path
        t.environment = env
        t.standardInput = FileHandle.nullDevice
        t.standardOutput = FileHandle.nullDevice
        t.standardError = FileHandle.nullDevice
        let timer = Timer(timeInterval: 1.0, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.readLog() }
        }
        timer.tolerance = 0.2
        RunLoop.main.add(timer, forMode: .common)
        follow = timer
        t.terminationHandler = { [weak self] p in
            let rc = p.terminationStatus
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                MainActor.assumeIsolated {
                    self?.stopFollowing()
                    self?.finished(rc)
                }
            }
        }
        do { try t.run() } catch {
            log += "cannot start \(System.script): \(error.localizedDescription)\n"
            stopFollowing()
            finished(127)
        }
    }

    private func appendOutput(_ chunk: String) {
        let s = filter.take(chunk)
        if s.isEmpty { return }
        log += s
        apply(progress.read(s))
    }

    func apply(_ changes: [ProgressChange]) {
        for c in changes {
            switch c {
            case .sized: fraction = 0
            case .copying(let percent, let text):
                fraction = percent / 100
                setStatus(text, .progress)
            case .finishing:
                fraction = nil
                setStatus("Finishing\u{2026} Do not power off or remove the stick.", .progress)
            }
        }
    }

    private func readLog() {
        guard let followPath, let h = FileHandle(forReadingAtPath: followPath) else { return }
        defer { try? h.close() }
        guard let end = try? h.seekToEnd() else { return }
        if end < followOff { followOff = 0; runStart = 0 }  // the log was replaced
        if end > followOff {
            try? h.seek(toOffset: followOff)
            guard let data = try? h.read(upToCount: Int(end - followOff)) else { return }
            followOff += UInt64(data.count)
            if let s = String(data: data, encoding: .utf8) ?? String(data: data, encoding: .isoLatin1), !s.isEmpty {
                appendOutput(s)
            }
        }
    }

    private func stopFollowing() {
        readLog()
        follow?.invalidate()
        follow = nil
        if let activity { ProcessInfo.processInfo.endActivity(activity) }
        activity = nil
    }

    /// This run's part of the log.
    private func thisRun() -> Data {
        guard let followPath, let h = FileHandle(forReadingAtPath: followPath) else { return Data() }
        defer { try? h.close() }
        try? h.seek(toOffset: runStart)
        return (try? h.readToEnd()) ?? Data()
    }

    func finished(_ rc: Int32) {
        installing = false
        barVisible = false
        if rc == 0 {
            succeeded = true
            setStatus(dry ? "Dry run finished: nothing was changed."
                : "Done. Restart now, and remove the stick when the screen goes dark. If the PC starts the stick again, pick the disk you installed onto in your firmware boot menu.",
                      .success)
        } else {
            log += "exit \(rc), full log: \(followPath ?? System.logPath)\n"
            let what = Failure.what(erased: Failure.mayHaveErased(run: thisRun()))
            setStatus("The installation didn't finish. " + what, .failure)
            logVisible = false
            detailsOffered = true
            question = .failed(what)
        }
    }

    func toggleDetails() { logVisible.toggle() }

    /// A running install for a picture: nothing is started.
    func pretendInstalling() { installing = true }

    func restart() {
        if dry { setStatus("Dry run: would run /sbin/shutdown -r now.", .info); return }
        let t = Process()
        t.executableURL = URL(fileURLWithPath: "/sbin/shutdown")
        t.arguments = ["-r", "now"]
        try? t.run()
    }
}

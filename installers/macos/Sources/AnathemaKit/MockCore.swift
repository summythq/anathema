import Foundation

public enum MockScenario: String, CaseIterable, Sendable {
    case ok, noDisks = "no-disks", badHardware = "bad-hardware", fetchNetwork = "fetch-network",
         space, buildError = "build-error", writeError = "write-error", admin
}

/// Canned data from apps/shared/mock/anathema-core.
public enum MockData {
    public static let limitations = [
        "No GPU acceleration",
        "No Wi-Fi or Bluetooth",
        "No driver for most Ethernet controllers",
        "No sound on real hardware",
        "Spotlight has no search window and `say` is silent",
        "Apple Account services do not work",
    ]

    public static func checks(bad: Bool) -> [CheckResult] {
        var items: [CheckResult] = [
            .init(item: "cpu", name: "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", status: .supported, detail: "Haswell to Cascade Lake boot to the desktop in QEMU"),
            .init(item: "ram", name: "15.9 GB", status: .supported, detail: ""),
            .init(item: "firmware", name: "UEFI", status: .supported, detail: ""),
            .init(item: "secure-boot", name: "Secure Boot off", status: .supported, detail: ""),
            .init(item: "usb", name: "Intel xHCI [8086:8c31]", status: .partial, detail: "xHCI works; at most 15 ports"),
            .init(item: "network", name: "Intel I217-LM [8086:153a]", status: .unsupported, detail: "no driver for this Ethernet controller yet"),
            .init(item: "gpu", name: "Intel HD Graphics 4600 [8086:0412]", status: .partial, detail: "framebuffer only, the desktop is drawn in software"),
            .init(item: "storage", name: "Intel SATA RAID [8086:2822]", status: .supported, detail: "Intel RAID mode, driven as AHCI"),
            .init(item: "audio", name: "Intel HD Audio [8086:8c20]", status: .unsupported, detail: "no HD Audio codec driver yet: no sound"),
        ]
        if bad {
            items[0] = .init(item: "cpu", name: "Intel(R) Pentium(R) 4", status: .unsupported, detail: "too old for macOS 27")
            items[2] = .init(item: "firmware", name: "legacy BIOS", status: .unsupported, detail: "boot in UEFI mode and turn CSM off")
        }
        return items
    }

    public static let disks: [Disk] = [
        Disk(id: "disk0", model: "Samsung SSD 870 EVO", size: 500_107_862_016, bus: "sata", removable: false, system: true,
             partitions: [.init(id: "disk0s1", size: 209_715_200), .init(id: "disk0s2", size: 499_896_000_000)], volumes: ["/"]),
        Disk(id: "disk1", model: "WDC WD10EZEX", size: 1_000_204_886_016, bus: "sata", removable: false, system: false,
             partitions: [.init(id: "disk1s1", size: 1_000_000_000_000)], volumes: ["/Volumes/Data"]),
        Disk(id: "disk4", model: "SanDisk Ultra", size: 61_530_439_680, bus: "usb", removable: true, system: false,
             partitions: [.init(id: "disk4s1", size: 61_529_000_000)], volumes: ["/Volumes/PHOTOS"]),
        Disk(id: "disk5", model: "Kingston DataTraveler", size: 31_004_295_168, bus: "usb", removable: true, system: false),
        Disk(id: "disk6", model: "Generic Flash Disk", size: 8_004_304_896, bus: "usb", removable: true, system: false,
             partitions: [.init(id: "disk6s1", size: 8_000_000_000)], volumes: ["/Volumes/OLD"]),
    ]

    /// The mock machine: an Intel Haswell (family 6, model 60), like the mock check's i5-4570.
    public static let hostCPU = FixedHostCPU(HostCPUInfo(vendor: "GenuineIntel", family: 6, model: 60))

    public static let licenseText = MockLicense.text
}

/// Replays canned events in process: no subprocess, no disk access, never elevates.
public final class MockCore: CoreBackend {
    public let paths = AppPaths(cache: "/mock/cache", out: "/mock/out")
    public let isMock = true
    public let assetsPath: String? = nil
    public let scenario: MockScenario
    /// 0 = instant, 1 = the same pace as the Python mock.
    public let speed: Double

    public init(scenario: MockScenario = .ok, speed: Double = 0.25) {
        self.scenario = scenario; self.speed = speed
    }

    public static func fromEnvironment(_ env: [String: String] = ProcessInfo.processInfo.environment, speed: Double? = nil) -> MockCore {
        let scenario = env["ANATHEMA_MOCK_SCENARIO"].flatMap(MockScenario.init(rawValue:)) ?? .ok
        let s = speed ?? env["ANATHEMA_MOCK_SPEED"].flatMap(Double.init) ?? 0.25
        return MockCore(scenario: scenario, speed: s)
    }

    public func freeBytes(atOrAbove path: String) -> Int64? { 120_000_000_000 }
    public func doneEspExists(out: String) -> Bool { false }
    /// The same size the mock write reports.
    public func installerBytes(out: String) -> Int? { 30_279_000_000 }

    public func start(_ command: CoreCommand, password: String?) -> CoreRun {
        let scenario = self.scenario, speed = self.speed
        var task: Task<Void, Never>?
        let stream = AsyncStream<CoreOutput> { continuation in
            task = Task {
                let script = MockScript(scenario: scenario, speed: speed, emit: { continuation.yield(.event($0)) })
                let code = await script.run(command, password: password)
                continuation.yield(.exited(ExitInfo(code: code, cancelled: Task.isCancelled)))
                continuation.finish()
            }
        }
        let handle = task
        return CoreRun(outputs: stream, canCancel: true) { handle?.cancel() }
    }
}

struct MockScript {
    let scenario: MockScenario
    let speed: Double
    let emit: (CoreEvent) -> Void

    func pause(_ seconds: Double) async {
        guard speed > 0 else { return }
        try? await Task.sleep(nanoseconds: UInt64(seconds * speed * 1e9))
    }

    func step(_ id: String, _ title: String) async {
        emit(.step(id: id, title: title))
        await pause(0.3)
    }

    /// Returns false when it stopped early.
    @discardableResult
    func progress(total: Int, unit: String, seconds: Double = 2, ticks: Int = 20, stopAt: Double? = nil) async -> Bool {
        for i in 1...ticks {
            await pause(seconds / Double(ticks))
            if Task.isCancelled { return false }
            if let stopAt, Double(i) / Double(ticks) > stopAt { return false }
            emit(.progress(done: total * i / ticks, total: total, unit: unit))
        }
        return true
    }

    func fail(_ code: String, _ text: String, _ hint: String = "") -> Int32 {
        emit(.error(code: code, text: text, hint: hint))
        return code == "license" ? 3 : 1
    }

    func run(_ command: CoreCommand, password: String?) async -> Int32 {
        let code: Int32
        switch command {
        case .check: await check(); code = 0
        case .disks:
            if scenario != .noDisks { MockData.disks.forEach { emit(.disk($0)) } }
            code = 0
        case .showLicense: code = await fetch(accept: false)
        case .fetch: code = await fetch(accept: true)
        case .build(_, let out, let user, _): code = await build(out: out, user: user, password: password ?? "")
        case .writeStick(let disk, _, let fixed): code = await write(disk: disk, allowFixed: fixed)
        case .report(_, let zip):
            emit(.warn(text: "no anathema/report.txt found: mount the stick's EFI partition or pass --esp"))
            emit(.report(path: zip, files: ["check.jsonl"]))
            code = 0
        }
        if code == 0 && !Task.isCancelled { emit(.done) }
        return Task.isCancelled ? 143 : code
    }

    func check() async {
        for item in MockData.checks(bad: scenario == .badHardware) {
            await pause(0.08)
            emit(.check(item))
        }
        MockData.limitations.forEach { emit(.limitation(text: $0)) }
    }

    func fetch(accept: Bool) async -> Int32 {
        await step("catalog", "Finding macOS 27.3 in Apple's catalog")
        if scenario == .fetchNetwork {
            return fail("failed", "error sending request for url (https://swscan.apple.com/...)", "check the internet connection and try again")
        }
        let size = 18_750_000_000
        emit(.log(level: "info", text: "Apple product 142-68308: \(size) bytes"))
        await step("license", "Apple's software license")
        emit(.license(sha256: String(repeating: "0", count: 64), text: MockData.licenseText))
        if !accept {
            return fail("license", "Apple's license has not been accepted", "show it to the user, then run again with --accept-license")
        }
        await step("download", "Downloading macOS 27.3 from Apple")
        guard await progress(total: size, unit: "bytes", seconds: 4) else { return 143 }
        await step("checksum", "Checking the download")
        emit(.fetched(path: "/mock/cache/InstallAssistant.pkg", build: "26C5056a"))
        return 0
    }

    func build(out: String, user: String, password: String) async -> Int32 {
        if password.count < 4 { return fail("args", "the password must be at least 4 characters") }
        if scenario == .space {
            emit(.warn(text: "only 21 GB free in \(out): a full build needs about 90 GB"))
        }
        let steps: [(String, String, Int, String)] = [
            ("extract", "Extracting macOS from Apple's installer", 17_500_000_000, "bytes"),
            ("aot", "Recompiling Apple's arm64 programs for this PC", 214, "binaries"),
            ("root", "Assembling and patching the system", 412_000, "files"),
            ("apfs", "Writing the macOS volume", 0, ""),
            ("kernel", "Preparing the kernel", 1_100_000_000, "bytes"),
            ("esp", "Laying out the boot partition", 0, ""),
        ]
        for (id, title, total, unit) in steps {
            await step(id, title)
            if id == "root" && (scenario == .buildError || scenario == .space) {
                await progress(total: total, unit: unit, stopAt: 0.4)
                if scenario == .space { return fail("failed", "step root: No space left on device (os error 28)", "free some space and run it again") }
                return fail("failed", "step root: the dyld cache has an unexpected layout")
            }
            if total > 0 {
                guard await progress(total: total, unit: unit) else { return 143 }
            } else {
                await pause(1)
            }
            if id == "aot" { emit(.warn(text: "m27aot: usr/libexec/examplehelperd: unsupported instruction")) }
        }
        emit(.built(out: out, user: user))
        return 0
    }

    func write(disk: String, allowFixed: Bool) async -> Int32 {
        if scenario == .admin {
            return fail("admin", "cannot open /dev/r\(disk): Permission denied", "writing a disk needs administrator rights")
        }
        if disk == "disk0" { return fail("system-disk", "disk0 holds the running system", "pick another disk") }
        if disk == "disk1" && !allowFixed { return fail("fixed-disk", "disk1 is not removable", "turn on the advanced option to write fixed disks") }
        let size = 30_279_000_000
        await step("write", "Writing the stick")
        if scenario == .writeError {
            await progress(total: size, unit: "bytes", stopAt: 0.6)
            return fail("failed", "writing at byte 18253611008: Input/output error")
        }
        guard await progress(total: size, unit: "bytes", seconds: 4) else { return 143 }
        await step("verify", "Reading the stick back")
        guard await progress(total: size, unit: "bytes", seconds: 3) else { return 143 }
        emit(.log(level: "info", text: "stick written and verified: 61530439680 bytes"))
        emit(.next(steps: Texts.nextSteps(storageUnsupported: false)))
        return 0
    }
}

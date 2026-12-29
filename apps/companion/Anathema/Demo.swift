#if DEBUG
import AnathemaEngine
import SwiftUI

/// The made up PC: a model on a source that knows nothing real. The tests, the previews and the Demo menu use it.
/// Nothing here is in a Release build.
typealias Demo = PCModel

extension PCModel {
    convenience init() {
        self.init(source: DemoSource())
    }

    /// The made up PC, for previews.
    static var preview: PCModel { PCModel() }

    /// The start with the driver on trial went wrong twice.
    func driverStartedBadly() {
        for i in facts.addedDrivers.indices where facts.addedDrivers[i].state == .waiting || facts.addedDrivers[i].state == .trying { facts.addedDrivers[i].state = .leftOut }
    }

    /// What the PC calls itself, when a preset knows it.
    var customName: String? {
        get { facts.customName }
        set { facts.customName = newValue }
    }
}

final class DemoSource: PCSource {
    let abilities: Abilities = [.checkForUpdates, .update, .chooseStart, .restartInto, .makeInstaller, .goBack, .powerMode,
                                .fix, .tryDriver, .send, .addDrivers, .earlyUpdates, .driversPage, .tryListed]
    private var installTask: Task<Void, Never>?
    let lastChecked: Date? = .now
    func loaded(_ model: PCModel) {}
    func openDrivers(_ model: PCModel, again: Bool) async {}
    func stopLooking() {}
    private var flashing: Task<Void, Never>?

    var first: (facts: PCFacts, situation: PCModel.Situation) {
        var f = PCFacts()
        f.kind = .tower
        f.drive = 500_000_000_000
        f.memory = Memory(used: 6_657_199_308, total: 17_179_869_184)
        f.temperature = 48
        f.fan = 900
        f.temperatures = [41, 40, 40, 39, 39, 40, 42, 47, 52, 49, 46, 45, 51, 58, 63, 57, 49, 46, 45, 55, 61, 52, 47, 48]
        f.noTemperature = "This PC doesn't tell macOS how warm it is."
        f.otherSystems = ["Windows"]
        f.startWith = "Windows"
        f.hardware = [
            .processor("Intel Core i5-4570"),
            .graphics("Intel HD Graphics 4600", .partly, problem: "You can use one screen. Animations are slow, and games won't run well.").with(id: "pci:8086:0412"),
            .wifi("Broadcom BCM43228", .notYet, problem: "We're working on this card. Use a network cable, or connect your phone with USB.").with(id: "pci:14e4:4359"),
            .cable("Intel I217-LM", .works, canTurnOff: true),
            .sound("Realtek ALC3220", .works, canTurnOff: true),
            .usb(.works),
        ]
        f.unfinished = [NewDriver("Faster Graphics", "Smoother animations on Intel graphics. The screen may stay black once.", improves: "Graphics", onlyFor: "Intel")]
        f.components = [
            .macOS("27.3", newest: "27.4", bytes: 3_100_000_000, changes: ["Fixes from Apple, tested on PCs first"]),
            .loader("0.1.2", newest: "0.1.3", bytes: 2_400_000, changes: ["Starts on more PCs", "Permission questions show up every time"]),
            .startMenu("0.1.2", newest: "0.1.3", bytes: 1_100_000, changes: ["Finds Windows on a second drive"]),
            .drivers("0.1.2", newest: "0.1.3", bytes: 18_000_000, changes: ["Ethernet no longer stops during big downloads", "Laptop touchpads work"]),
            .app("0.1.2", newest: "0.1.3", bytes: 12_000_000, changes: ["Updates everything in one place", "Makes USB installers"]),
        ]
        f.macOS = "27.3"
        f.usbDrives = [
            USBDrive("SanDisk Ultra", bytes: 32_000_000_000, holds: "Photos and 3 more folders"),
            USBDrive("PNY USB 2.0 FD", bytes: 8_000_000_000, holds: "Nothing"),
        ]
        f.installerVersions = ["0.1.3", "0.1.2"]
        f.saves = [
            Save(.beforeUpdate(to: "0.1.2"), version: "0.1.1", .now.addingTimeInterval(-14 * 3600), bytes: 1_900_000_000),
            Save(.byYou, version: "0.1.1", .now.addingTimeInterval(-3 * 86400), bytes: 2_300_000_000),
        ]
        f.builtInDrivers = [
            BuiltInDriver(name: "Screen", about: "Draws on any graphics card", version: "0.1.2", running: true),
            BuiltInDriver(name: "Intel Ethernet", about: "Intel 1 Gbit chips", version: "0.1.2", running: true),
            BuiltInDriver(name: "Realtek Ethernet", about: "Realtek 1 and 2.5 Gbit chips", version: "0.1.2", running: false),
            BuiltInDriver(name: "Sound", about: "Realtek and other sound chips", version: "0.1.2", running: true),
            BuiltInDriver(name: "Touchpads", about: "Touchpads in laptops", version: "0.1.2", running: false),
        ]
        f.driverOffers = Self.offers
        return (f, .fine)
    }

    /// One of each kind of answer.
    static let driverFiles: [DriverFile] = [
        DriverFile(name: "Broadcom Wi-Fi", identifier: "org.example.bcmwifi", version: "0.4", fileName: "BroadcomWiFi.zip", maker: "Example Maker", bytes: 1_800_000, verdict: .fits("Broadcom BCM43228")),
        DriverFile(name: "Intel Graphics", identifier: "org.example.hd4600", version: "0.2", fileName: "IntelGraphics.zip", maker: nil, bytes: 9_400_000, verdict: .fits("Intel HD Graphics 4600")),
        DriverFile(name: "ThinkPad Fingerprint Reader", identifier: "org.example.finger", version: "1.0", fileName: "Fingerprint.zip", maker: "RidgeKey", bytes: 300_000, verdict: .noPart),
    ] + (DriverRefusal.sentences.keys.sorted().map { DriverRefusal(code: $0) } + [DriverRefusal(code: "new", said: "Built for macOS 28.")]).map {
        DriverFile(name: "\($0.code).kext", identifier: "org.example.\($0.code)", version: "1.0", fileName: "\($0.code).zip", maker: nil, bytes: 100_000, verdict: .refused($0))
    }

    static let offers = [
        DriverOffer(driver: ListedDriver(file: "BroadcomWiFi.kext.tar", name: "Broadcom Wi-Fi", version: "0.4", about: "Connects to WPA2 networks. Sleep isn't finished.", bytes: 1_800_000),
                    parts: ["pci:14e4:4359", "pci:14e4:43a0"]),
        DriverOffer(driver: ListedDriver(file: "IntelGraphics.kext.tar", name: "Intel Graphics", version: "0.2", about: "Smooth animations and a second screen.", level: .test, bytes: 9_400_000),
                    parts: ["pci:8086:0412", "pci:8086:0416"]),
    ]

    func inspect(_ offer: DriverOffer) async -> DriverFile {
        try? await Task.sleep(for: .milliseconds(700))
        let part = first.facts.hardware.first { $0.hardwareID.map(offer.parts.contains) == true }
        var file = DriverFile(name: offer.driver.name, identifier: "org.example.\(offer.driver.file)", version: offer.driver.version, fileName: offer.driver.file,
                              maker: nil, bytes: Int64(offer.driver.bytes), verdict: part.map { .fits($0.model) } ?? .unknown)
        file.listed = offer.driver
        file.fromAnathema = true
        return file
    }

    func inspect(_ url: URL) async -> DriverFile {
        try? await Task.sleep(for: .milliseconds(700))
        return Self.driverFiles.first { $0.fileName == url.lastPathComponent }
            ?? DriverFile(name: url.lastPathComponent, identifier: "", version: "", fileName: url.lastPathComponent, maker: nil, bytes: 0, verdict: .refused(DriverRefusal(code: "not-a-driver")))
    }

    func name(of facts: PCFacts) -> String {
        if let customName = facts.customName { return customName }
        return switch facts.kind {
        case .tower: "Dell OptiPlex 9020"
        case .laptop: "ThinkPad T480s"
        case .mini: "Intel NUC"
        case .allInOne: "HP All-in-One"
        case .unknown: "Your PC"
        }
    }

    func version(of facts: PCFacts) -> String { facts.components.first { $0.name == "Boot Loader" }?.installed ?? "" }

    func read() async -> PCFacts { first.facts }
    func usbDrives() async -> [USBDrive] { first.facts.usbDrives }
    let usbListFailed = false

    func now(_ part: Part, in situation: PCModel.Situation) -> Part {
        situation == .problem && part.name == "Sound" ? part.now(.broken, "Stopped working after your last restart.") : part
    }

    func questions(for facts: PCFacts) -> [Question] {
        [
            Question(title: "There's no sound", answer: "Anathema can restart the sound. It takes a few seconds, and nothing gets closed.", symbol: "speaker.slash.fill", color: .pink, action: .fix),
            Question(title: "The time is wrong", answer: "We can set your time zone to where you are.", symbol: "clock.fill", color: .orange, action: .fix),
            Question(title: "My mouse or keyboard stopped", answer: "Unplug it and plug it into another port. Ports on the back work best.", symbol: "keyboard.fill", color: .gray),
        ] + facts.otherSystems.map {
            Question(title: "\($0) doesn't come up any more", answer: "Your files are fine. Choose what starts first in Startup Disk.", symbol: "power", color: .green, action: .open(.startup))
        }
    }

    func clean(_ report: String) -> String { report }
    func fullReport(summary: String, details: String) -> String { summary }
    func send(_ report: String) -> Bool { false }

    func perform(_ action: PCAction, on model: PCModel) {
        switch action {
        case .update(let chosen): update(chosen, model)
        case .finishUpdate:
            let changed = model.updates.filter { model.updating.contains($0.name) }
            let main = changed.first { $0.name == "Boot Loader" } ?? changed.first
            let before = Save(.beforeUpdate(to: main.map { $0.name == "Boot Loader" ? $0.newest : "\($0.name) \($0.newest)" } ?? model.version),
                              version: model.version, .now, bytes: 1_600_000_000, versions: versions(model))
            install(model)
            model.saves.insert(before, at: 0)
            model.restarted()
        case .goBack(let save):
            installTask?.cancel()
            for i in model.components.indices {
                if let old = save.versions[model.components[i].name] { model.components[i].installed = old }
                else if save.versions.isEmpty, model.components[i].name != "macOS" { model.components[i].installed = save.version }
            }
            model.updating = []
            model.updateStep = .waiting
            model.restarted()
        case .chooseStart(let system): model.startWith = system
        case .restartInto: break
        case .saveNow: model.saves.insert(Save(.byYou, version: model.version, .now, bytes: 400_000_000, versions: versions(model)), at: 0)
        case .openInstaller: break
        case .makeInstaller(let drive, let version): write(drive, version, model)
        case .stopInstaller: flashing?.cancel()
        case .newInstaller: model.flashStep = .choosing
        case .tryDriver(let file):
            model.facts.addedDrivers.removeAll { $0.id == file.identifier }
            model.facts.addedDrivers.insert(AddedDriver(file: file, state: .waiting, added: .now), at: 0)
        case .keepDriver(let driver): set(driver, .kept, model)
        case .removeDriver(let driver):
            // one that never ran needs no restart to be gone
            if driver.state == .waiting || driver.state == .leftOut { model.facts.addedDrivers.removeAll { $0.id == driver.id } } else { set(driver, .leaving, model) }
        case .readDriverNotice, .undoUpdate, .stopMaking, .placeUpdate, .sawUpdates, .automaticChanged, .retryGraphics, .setUpCards, .stopCards, .restartForCards: break
        case .restartForDrivers:
            model.facts.addedDrivers.removeAll { $0.state == .leaving || $0.state == .trying }
            for i in model.facts.addedDrivers.indices where model.facts.addedDrivers[i].state == .waiting { model.facts.addedDrivers[i].state = .trying }
        case .checkAgain:
            guard model.situation != .loading else { return }
            let before = model.situation
            model.situation = .loading
            Task {
                try? await Task.sleep(for: .seconds(1.2))
                model.situation = before
                if before != .offline { model.lastCheck = .now }
            }
        }
    }

    private func set(_ driver: AddedDriver, _ state: AddedDriver.State, _ model: PCModel) {
        if let i = model.facts.addedDrivers.firstIndex(where: { $0.id == driver.id }) { model.facts.addedDrivers[i].state = state }
    }

    private func versions(_ model: PCModel) -> [String: String] { Dictionary(uniqueKeysWithValues: model.components.map { ($0.name, $0.installed) }) }

    /// Goes on when the person looks at another page.
    private func update(_ chosen: [Component], _ model: PCModel) {
        guard model.updateStep == .waiting, !chosen.isEmpty else { return }
        model.updating = Set(chosen.map(\.name))
        model.updateStep = .installing(0)              // at once, so that a second click finds it running
        installTask = Task {
            for part in stride(from: 0.0, through: 1, by: 0.04) {
                if Task.isCancelled { return }
                model.updateStep = .installing(part)
                try? await Task.sleep(for: .milliseconds(120))
            }
            if Task.isCancelled { return }
            if chosen.contains(where: \.restarts) { model.updateStep = .ready } else { install(model) }
        }
    }

    private func install(_ model: PCModel) {
        for i in model.components.indices where model.updating.contains(model.components[i].name) {
            model.components[i].installed = model.components[i].newest
        }
        model.facts.macOS = model.components.first { $0.name == "macOS" }?.installed
        model.updating = []
        model.updateStep = .waiting
    }

    private func write(_ drive: USBDrive, _ version: String, _ model: PCModel) {
        guard model.flashStep == .choosing, model.usbDrives.contains(drive) else { return }
        model.flashStep = .working(0)
        model.installerTarget = drive; model.installerVersion = version
        flashing = Task {
            for part in stride(from: 0.0, through: 1, by: 0.02) {
                model.flashStep = .working(part)
                try? await Task.sleep(for: .milliseconds(110))
                if Task.isCancelled { model.flashStep = .choosing; return }
            }
            model.flashStep = .done
        }
    }
}
#endif

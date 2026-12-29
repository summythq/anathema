import AnathemaEngine
import AppKit
import UserNotifications
import IOKit.ps

/// This PC, as the engine reads it. The app writes nothing on the PC itself: updates go through the root helper and
/// drivers through the driver service.
final class RealSource: PCSource {
    /// Adding drivers is offered only on a PC that has the driver service.
    var abilities: Abilities {
        var all: Abilities = [.checkForUpdates, .send]
        if installing.ready() { all.insert(.update) }
        if startSystem != nil, !installing.needsAdministrator() { all.formUnion([.chooseStart, .restartInto]) }
        if driversOffered { all.formUnion(drivers.isThere ? [.driversPage, .addDrivers, .tryListed] : .driversPage) }
        return all
    }

    /// The Drivers page and everything that adds, tries or removes one.
    var driversOffered = true

    let installing: Installing

    /// Which system starts, where the helper says it can be changed.
    var starting = PCStart()
    private var startSystem: StartSystem?

    let drivers: DriverService
    /// The signed release of drivers, asked for with "Check Now", and when the page is opened at most once an hour.
    var getDrivers: @Sendable () async -> DriverRelease?
    var downloadDriver: @Sendable (ListedDriver, DriverRelease, URL) async throws -> [DriverService.File]
    var hardware: @Sendable () -> PCHardware = { PCHardware.read() }
    var release: DriverRelease?
    var offers: [DriverOffer]?
    var listAsked: Date?
    var listFailed = false
    /// The driver service's own request that is under way.
    var call: DriverCall?
    var askedAboutDrivers = false
    /// The tests put their own in place of these.
    var cardProgram: () -> CardProgram = { CardProgram() }
    var online: () -> Bool = { CardProgram.online }
    var mayAdd: () -> Bool = { RealSource.isAdministrator }

    let defaults: UserDefaults
    private let ask: @Sendable (_ app: String, _ system: String?) async -> UpdateAnswer
    private var system: String?
    /// The tests put their own in place of the browser and the clipboard.
    var open: (URL) -> Void = { NSWorkspace.shared.open($0) }
    var pasteboard = NSPasteboard.general
    private var looked = false
    /// Asks the helper how far a whole update is.
    var resuming = false
    /// The record is given once, so it is kept while the app is open.
    private lazy var graphics = GraphicsRecord.toShow(of: graphicsRecords, defaults: defaults)
    var graphicsRecords = GraphicsRecord.files
    /// What the last look found, so that reading the PC again doesn't forget it.
    private var answer: UpdateAnswer?
    private var again: Task<Void, Never>?
    /// The first of the checks nobody asked for is on its way.
    private var firstDue = false
    /// After a start by the login the first check waits until the PC has calmed down.
    var byLogin: () -> Bool = { MainWindow.shared.startedByLogin }
    var pause: (Duration) async -> Void = { try? await Task.sleep(for: $0) }
    static let afterLogin = Duration.seconds(2 * 60), afterAFailure = [Duration.seconds(10 * 60), .seconds(3600)], daily = Duration.seconds(24 * 3600)

    /// The tests give their own `ask` and settings.
    init(defaults: UserDefaults = .standard, drivers: DriverService = DriverService(), installing: Installing? = nil,
         ask: (@Sendable (String, String?) async -> UpdateAnswer)? = nil) {
        self.drivers = drivers
        self.defaults = defaults
        self.installing = installing ?? .real(defaults: defaults)
        // the companion this one replaces kept the same choice under another name
        if defaults.object(forKey: "checkForUpdates") == nil, let old = defaults.object(forKey: "checkForUpdatesAutomatically") as? Bool {
            defaults.set(old, forKey: "checkForUpdates")
        }
        let releases = PCDrivers(defaults: defaults)
        getDrivers = { await releases.newest() }
        downloadDriver = { try await releases.download($0, of: $1, into: $2) }
        let updates = PCUpdates(defaults: defaults)
        self.ask = ask ?? { await updates.check(app: $0, system: $1) }
    }

    private var notes: UpdateNotes { UpdateNotes(defaults) }
    var lastChecked: Date? { notes.lastChecked }
    /// "Automatic Updates". On until somebody turns it off.
    var automatic: Bool { notes.automatic }

    /// Looks once when the app opens (after a login, a little later), then once a day while it stays open. Turned off,
    /// nothing is asked by itself.
    func loaded(_ model: PCModel) {
        readDrivers(model)
        lookForCardFiles(model)
        openDriversIfAsked(model)
        system = model.facts.system
        showWhatHappened(model)
        // only now is the app known to work, which is what the helper waits to hear after an update
        if let app = model.components.first(where: { $0.name == "Anathema App" }) { installing.confirm(app.installed) }
        model.facts.graphics = graphics
        if let answer { show(answer, on: model) }
        if !automatic { lookDaily() }
        if again == nil {
            firstDue = automatic
            keepLooking(model, first: automatic && byLogin() ? Self.afterLogin : .zero)
        } else if automatic, !looked, !firstDue {
            // switched on since the app started
            again?.cancel()
            firstDue = true
            keepLooking(model, first: .zero)
        }
    }

    /// The checks nobody asked for. One that fails is tried again after ten minutes, then after an hour, then daily.
    private func keepLooking(_ model: PCModel, first: Duration) {
        again = Task { [weak self, weak model, pause] in
            var wait = first
            var failures = 0
            while true {
                if wait > .zero { await pause(wait) }
                guard !Task.isCancelled, let self, let model else { return }
                if self.automatic {
                    failures = await self.look(model, byItself: true) ? 0 : failures + 1
                }
                wait = (1...Self.afterAFailure.count).contains(failures) ? Self.afterAFailure[failures - 1] : Self.daily
            }
        }
    }

    /// False when the look failed. A failed one that nobody asked for says nothing.
    @discardableResult func look(_ model: PCModel, byItself: Bool) async -> Bool {
        guard !model.facts.checking else { return true }
        looked = true
        model.facts.checking = true
        var answer = await ask(Self.appVersion, system)
        let failed = answer.failed
        // the daily look counts this one
        notes.looked(at: .now, failed: failed)
        if failed && byItself {
            guard answer.app != nil || answer.system != nil else {
                model.facts.checking = false
                lookDaily()
                return false
            }
            answer.failed = false       // what was found all the same is offered
        }
        self.answer = answer
        show(answer, on: model)
        if !failed { model.lastCheck = .now }
        if byItself { tell(model) }
        if driversOffered, drivers.isThere { await askForDrivers(model) }
        lookDaily()
        await resumeWhole(model)
        return !failed
    }

    private func show(_ answer: UpdateAnswer, on model: PCModel) {
        Self.apply(answer, to: &model.facts)
        model.facts.roomToFree = answer.system.flatMap(installing.roomToFree)
    }

    /// Only a look that may say something is worth starting while the app is closed.
    private func lookDaily() { installing.lookDaily(notes.automatic && notes.tells) }

    /// What was found goes onto the rows it belongs to. Everything else shows only what is installed.
    static func apply(_ answer: UpdateAnswer, to facts: inout PCFacts) {
        facts.checking = false
        facts.checkFailed = answer.failed
        facts.checkedNow = true
        facts.systemChecked = answer.systemChecked
        facts.components.removeAll { $0.name == "Anathema" }
        for i in facts.components.indices {
            let name = facts.components[i].name
            let found: (Newer, String)? = switch name {
            case "Anathema App": answer.app.map { ($0, $0.version) }
            case "Boot Loader": answer.system.flatMap { $0.loader ? ($0, $0.version) : nil }
            case "Drivers": answer.system.flatMap { $0.drivers ? ($0, $0.version) : nil }
            case "macOS": answer.system.flatMap { system in system.macOS.map { (system, $0) } }
            default: nil
            }
            facts.components[i].newest = found?.1 ?? facts.components[i].installed
            facts.components[i].bytes = found?.0.bytes ?? 0
            facts.components[i].changes = found?.0.notes ?? []
        }
        // a system update that shows on none of these rows still needs one, or nobody could install it
        if let system = answer.system, let installed = facts.system,
           !facts.components.contains(where: { $0.name != "Anathema App" && $0.installed != $0.newest }) {
            facts.components.append(Component("Anathema", "The system files", "shippingbox.fill", .indigo, installed: installed,
                                              newest: system.version, bytes: system.bytes, restarts: true, changes: system.notes))
        }
        facts.downloadBytes = (answer.app?.bytes ?? 0) + (answer.system?.bytes ?? 0)
        facts.downloadPage = (answer.app ?? answer.system)?.page
        facts.whole = answer.system?.whole
        facts.wholeVersion = answer.system.flatMap { $0.whole == nil ? nil : $0.version }
    }

    /// "Tell me when one is ready": once for each version, and only about a look nobody asked for. What macOS doesn't show counts as not
    /// told, and the daily look says it with a message of its own.
    private func tell(_ model: PCModel) {
        guard notes.tells, !model.updates.isEmpty, let names = answer?.names.filter({ !notes.told($0) }), !names.isEmpty else { return }
        let title = model.updates.count == 1 ? "1 update is ready" : "\(model.updates.count) updates are ready"
        Task {
            let center = UNUserNotificationCenter.current()
            guard (try? await center.requestAuthorization(options: [.alert])) == true else { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = "Open Anathema to see what's new."
            if (try? await center.add(UNNotificationRequest(identifier: "update", content: content, trigger: nil))) != nil { notes.tell(names) }
        }
    }

    var first: (facts: PCFacts, situation: PCModel.Situation) { (PCFacts(), .loading) }

    static var appVersion: String { Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "" }

    func read() async -> PCFacts {
        let version = Self.appVersion
        let reading = await Task.detached(priority: .userInitiated) { PCEngine.read(appVersion: version) }.value
        var facts = Self.facts(from: reading, appVersion: version, battery: Self.hasBattery)
        facts.usbDrives = await usbDrives()
        startSystem = starting.read()
        Self.apply(startSystem, to: &facts)
        return facts
    }

    func readStart(_ model: PCModel) async {
        let found = starting.read()
        guard found != startSystem else { return }
        startSystem = found
        Self.apply(found, to: &model.facts)
    }

    /// Without it the page keeps the other systems that were seen, and says how to start them.
    static func apply(_ start: StartSystem?, to facts: inout PCFacts) {
        guard let start else {
            (facts.startWith, facts.startNote, facts.startOnce) = (nil, nil, nil)
            return
        }
        let name = start.name
        func shown(_ c: StartSystem.Choice) -> String { c == .macos ? "macOS" : c == .ask ? PCModel.ask : name }
        facts.otherSystems = [name]
        facts.startWith = (start.want ?? start.starts).map(shown)
        facts.startOnce = start.once ? name : nil
        facts.startNote = if let want = start.want {
            want == .ask ? "This PC asks which system to start from the next restart on." : "This PC starts with \(shown(want)) from the next restart on."
        } else if start.refused {
            "Your PC didn't keep that choice. Change the order in the PC's setup screen (often called BIOS), or pick a system in its boot menu while it starts."
        } else {
            nil
        }
    }

    func chooseStart(_ system: String, on model: PCModel) {
        let choice: StartSystem.Choice = system == PCModel.ask ? .ask : system == "macOS" ? .macos : .other
        let starting = starting
        Task {
            model.facts.startProblem = await starting.choose(choice)
            await readStart(model)
        }
    }

    func restartOnce(on model: PCModel) {
        let starting = starting
        Task {
            if let problem = await starting.once() {
                model.facts.startProblem = problem
                return
            }
            await readStart(model)
            if !installing.restart() { model.facts.startProblem = "This PC didn't accept the restart. Choose Restart from the Apple menu." }
        }
    }

    nonisolated static func facts(from r: PCReading, appVersion: String, battery: Bool = false) -> PCFacts {
        MainActor.assumeIsolated {
            var f = PCFacts()
            f.checkedNow = false
            f.systemChecked = false
            f.kind = PCKind(chassis: r.chassis, battery: battery)
            f.name = r.name ?? PCFacts.unnamed
            f.drive = r.drive
            f.memory = Memory(used: r.memoryUsed ?? 0, total: r.memoryTotal)
            f.noTemperature = "Anathema can't read this PC's temperature yet."
            f.otherSystems = r.otherSystems
            f.hardware = (r.processor.map { [Part.processor($0)] } ?? []) + r.parts.map(part)
            f.anathema = r.anathema
            f.macOS = r.macOS
            f.system = r.system
            f.components = [r.macOS.map { Component.macOS($0) }, r.loader.map { Component.loader($0) },
                            r.drivers.map { Component.drivers($0) }, appVersion.isEmpty ? nil : Component.app(appVersion)].compactMap { $0 }
            f.details = r.details
            return f
        }
    }

    /// A battery inside, not a UPS on a cable.
    private static var hasBattery: Bool {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let list = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] else { return false }
        return list.contains { (IOPSGetPowerSourceDescription(info, $0)?.takeUnretainedValue() as? [String: Any])?[kIOPSTypeKey] as? String == kIOPSInternalBatteryType }
    }

    static func part(_ read: ReadPart) -> Part {
        // a chip with no name of its own starts its line with a small letter
        let model = read.model.prefix(1).uppercased() + read.model.dropFirst()
        let works: Works = switch read.state {
        case .works: .works
        case .partly: .partly
        case .notYet: .notYet
        }
        func say(_ text: String) -> String? { works == .works ? nil : text }
        var part: Part = switch read.kind {
        case .graphics:
            .graphics(model, works, problem: say(works == .partly
                ? "You can use one screen. Animations are slow, and games won't run well."
                : "This graphics card doesn't work yet."))
        case .wifi: .wifi(model, works, problem: say("This Wi-Fi card doesn't work yet. Use a network cable."))
        case .cable: .cable(model, works, problem: say("This network chip doesn't work yet."))
        case .sound: .sound(model, works, problem: say("Sound doesn't work on this PC yet."))
        case .usb: .usb(works, problem: say("The USB ports on this PC don't work yet."))
        }
        part.hardwareID = read.hardware
        return part
    }

    func usbDrives() async -> [USBDrive] {
        await Task.detached { PCEngine.usbDrives() }.value.map {
            USBDrive($0.name, bytes: $0.bytes, holds: $0.volumes.isEmpty ? "not known" : $0.volumes.formatted(.list(type: .and)), id: $0.id, keepCase: true)
        }
    }

    func name(of facts: PCFacts) -> String { facts.name }
    func version(of facts: PCFacts) -> String { facts.anathema ?? "" }
    func now(_ part: Part, in situation: PCModel.Situation) -> Part { part }

    /// Only answers that are true without any button the app doesn't have.
    func questions(for facts: PCFacts) -> [Question] {
        var all = [
            Question(title: "There's no sound", answer: "Sound doesn't work on every PC yet. Check which output is picked in Sound settings.",
                     symbol: "speaker.slash.fill", color: .pink),
            Question(title: "The time is wrong",
                     answer: "Open Terminal, type sudo systemsetup -settimezone America/New_York with your own time zone, and then your password.",
                     symbol: "clock.fill", color: .orange),
            Question(title: "My mouse or keyboard stopped", answer: "Unplug it and plug it into another port. Ports on the back work best.",
                     symbol: "keyboard.fill", color: .gray),
        ]
        all += facts.otherSystems.map {
            Question(title: "\($0) doesn't come up any more",
                     answer: "Your files are fine. Open the boot menu while the PC starts, usually with F12, F11, F9, F8 or Esc, and choose \($0).",
                     symbol: "power", color: .green)
        }
        return all
    }

    func clean(_ report: String) -> String { PCReport.clean(report) }
    func fullReport(summary: String, details: String) -> String { PCReport.full(summary: summary, details: details) }

    /// Opens the new issue page with the report filled in. The person submits it there, or doesn't.
    func send(_ report: String) -> Bool {
        guard let issue = PCReport.issue(report) else { return false }
        if !issue.whole {
            pasteboard.clearContents()
            pasteboard.setString(report, forType: .string)
        }
        open(issue.url)
        return !issue.whole
    }

    func perform(_ action: PCAction, on model: PCModel) {
        switch action {
        case .checkAgain: Task { await look(model, byItself: false) }
        case .update(let chosen): install(chosen, on: model)
        case .undoUpdate: undoUpdate(on: model)
        case .finishUpdate: restart(on: model)
        case .stopMaking: stopMaking(on: model)
        case .placeUpdate: placeUpdate(on: model)
        case .retryGraphics: retryGraphics(on: model)
        case .chooseStart(let system): chooseStart(system, on: model)
        case .restartInto: restartOnce(on: model)
        case .sawUpdates: notes.tell(answer?.names ?? [])
        case .automaticChanged: lookDaily()
        case .setUpCards, .stopCards, .restartForCards: performCards(action, on: model)
        // what changes drivers goes to the driver service, which asks for the password
        default: performDrivers(action, on: model)
        }
    }
}

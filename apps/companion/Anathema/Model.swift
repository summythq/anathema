import AnathemaEngine
import SwiftUI

// The interface knows this file only. Where the facts come from is a `PCSource`: the real PC (RealSource.swift), or,
// in debug builds, a made up one (Demo.swift).

/// What a source can really do. A button for anything else is left out.
struct Abilities: OptionSet {
    let rawValue: Int
    static let checkForUpdates = Abilities(rawValue: 1 << 0)
    static let update = Abilities(rawValue: 1 << 1)
    static let chooseStart = Abilities(rawValue: 1 << 2)
    static let restartInto = Abilities(rawValue: 1 << 3)
    static let makeInstaller = Abilities(rawValue: 1 << 4)
    static let goBack = Abilities(rawValue: 1 << 5)
    static let powerMode = Abilities(rawValue: 1 << 6)
    /// The Fix It buttons.
    static let fix = Abilities(rawValue: 1 << 8)
    static let tryDriver = Abilities(rawValue: 1 << 9)
    /// Sending a problem report.
    static let send = Abilities(rawValue: 1 << 10)
    /// The driver manager.
    static let addDrivers = Abilities(rawValue: 1 << 11)
    static let earlyUpdates = Abilities(rawValue: 1 << 12)
    /// The driver page, to read. Adding from a file is `addDrivers`.
    static let driversPage = Abilities(rawValue: 1 << 13)
    /// Trying a driver from the list. Takes the signed list.
    static let tryListed = Abilities(rawValue: 1 << 14)
}

/// Everything known about the PC. A value that can't be read is nil or empty.
struct PCFacts {
    var kind = PCKind.unknown
    var name = PCFacts.unnamed
    /// What a PC is called that has no name of its own.
    static let unnamed = "Your PC"
    /// What the made up PC calls itself, when a preset says so.
    var customName: String?
    var drive: Int64?
    var memory = Memory(used: 0, total: 0)
    /// Nil on a PC that doesn't tell macOS.
    var temperature: Int?
    var fan: Int?
    /// One number for each of the last 24 hours, the newest last.
    var temperatures: [Int] = []
    /// What Performance says when there is no temperature.
    var noTemperature = ""
    var otherSystems: [String] = []
    /// Nil when it isn't known which system starts.
    var startWith: String?
    /// A sentence about the start that holds from the next restart on, or that didn't work.
    var startNote: String?
    /// The next restart goes to this system, once.
    var startOnce: String?
    /// Why a choice or "Restart into" didn't happen.
    var startProblem: String?
    var hardware: [Part] = []
    var unfinished: [NewDriver] = []
    var components: [Component] = []
    /// The version people mean when they say "I have Anathema 0.1.2". Nil on a Mac without Anathema.
    var anathema: String?
    var macOS: String?
    var usbDrives: [USBDrive] = []
    var installerVersions: [String] = []
    var saves: [Save] = []
    var addedDrivers: [AddedDriver] = []
    var builtInDrivers: [BuiltInDriver] = []
    /// For this PC, from the signed release. Nil until it was downloaded and its signature checked.
    var driverOffers: [DriverOffer]?
    var driverListFailed = false
    /// Why this installation can't add drivers, in words. Nil when it can.
    var driversNotReady: String?
    var driverRestartNeeded = false
    var driverNotice: DriverNotice?
    var administrator = true
    /// What the driver service has to say for the maker of a driver.
    var driverServiceReport: String?
    /// Why the last keep or remove didn't happen.
    var driverProblem: String?
    /// Set by a source that looks for real: whether a look is running or failed, what it would download, and where.
    var checking = false
    var checkFailed = false
    /// Looked since the app opened, and whether that look covered the installed system. A made up PC always did.
    var checkedNow = true
    var systemChecked = true
    var downloadBytes: Int64?
    var downloadPage: URL?
    /// Why the last update or "Go Back" didn't happen.
    var updateProblem: InstallProblem?
    /// The system version the last update replaced, when it can be put back.
    var earlier: String?
    /// Going back puts the passwords from before the update back too.
    var earlierHasOwnPasswords = false
    /// An update of the whole system is offered: its version, and what it takes on this PC.
    var wholeVersion: String?
    var whole: WholeNeeds?
    /// How much has to be freed before it can start. Nil when there is enough.
    var roomToFree: Int64?
    /// Only administrators can install, and this person isn't one.
    var needsAdministrator = false
    /// What a graphics driver wrote down when the card didn't work out.
    var graphics: GraphicsRecord?
    /// This PC has nothing that could add a driver.
    var noDriverService = false
    /// The engine's hardware report, for the copy on Help.
    var details = ""
    /// The installed system's version as install.json has it, for comparing with releases.
    var system: String?
}

/// What a person can ask for.
enum PCAction {
    case update([Component]), finishUpdate, goBack(Save), saveNow, openInstaller, makeInstaller(USBDrive, version: String), stopInstaller, newInstaller, checkAgain, undoUpdate
    /// Stop making the files of a whole update, and put them in place once they are made.
    case stopMaking, placeUpdate
    /// The offers were on the screen, and the automatic look was switched on or off.
    case sawUpdates, automaticChanged
    case retryGraphics
    /// Get what the cards need from their makers.
    case setUpCards, stopCards, restartForCards
    /// A system's name, or `PCModel.ask`; and one restart into another system.
    case chooseStart(String), restartInto(String)
    case tryDriver(DriverFile), keepDriver(AddedDriver), removeDriver(AddedDriver), restartForDrivers, readDriverNotice(Int)
}

@MainActor
protocol PCSource: AnyObject {
    var abilities: Abilities { get }
    /// What is known at once, before the PC was read.
    var first: (facts: PCFacts, situation: PCModel.Situation) { get }
    /// Nil before the first look for updates.
    var lastChecked: Date? { get }
    /// Called each time the facts were read.
    func loaded(_ model: PCModel)
    func read() async -> PCFacts
    func usbDrives() async -> [USBDrive]
    /// The last look for USB drives didn't work.
    var usbListFailed: Bool { get }
    /// Looks at a driver file and changes nothing.
    func inspect(_ url: URL) async -> DriverFile
    /// The same for one of the signed release, which is downloaded first.
    func inspect(_ offer: DriverOffer) async -> DriverFile
    /// The driver page is shown: read what is added and get the list. `again` after "Try Again".
    func openDrivers(_ model: PCModel, again: Bool) async
    /// Gives up looking at a file.
    func stopLooking()
    func name(of facts: PCFacts) -> String
    /// The version people mean when they say "I have Anathema 0.1.2".
    func version(of facts: PCFacts) -> String
    /// The problem and trouble a part shows, when the source has something to add to what it read.
    func now(_ part: Part, in situation: PCModel.Situation) -> Part
    func questions(for facts: PCFacts) -> [Question]
    /// Text that is about to leave the PC, without names, serial numbers and the like.
    func clean(_ report: String) -> String
    func fullReport(summary: String, details: String) -> String
    /// Takes a report the person has read to where it can be handed in. True when it was too long for that and was
    /// copied instead, to be pasted.
    func send(_ report: String) -> Bool
    func perform(_ action: PCAction, on model: PCModel)
}

@Observable
final class PCModel {
    let source: any PCSource
    var facts: PCFacts
    var situation: Situation

    init(source: any PCSource) {
        self.source = source
        (facts, situation) = source.first
        lastCheck = source.lastChecked
    }

    func load() async {
        facts = await source.read()
        if situation == .loading { situation = .fine }
        source.loaded(self)
    }

    func can(_ ability: Abilities) -> Bool { source.abilities.contains(ability) }

    // MARK: What the source said

    var kind: PCKind { get { facts.kind } set { facts.kind = newValue } }
    var name: String { source.name(of: facts) }
    /// The line under the name in the sidebar. A PC with no name of its own shows its processor there.
    var underName: String {
        name == PCFacts.unnamed ? part("Processor")?.model ?? "" : PCFacts.unnamed
    }
    /// For the sidebar: "MacBook Pro" of "MacBook Pro (14-inch, Nov 2023)".
    var shortName: String { name.firstRange(of: " (").map { String(name[..<$0.lowerBound]) } ?? name }
    var drive: Int64? { get { facts.drive } set { facts.drive = newValue } }
    var memory: Memory { get { facts.memory } set { facts.memory = newValue } }
    var temperature: Int? { get { facts.temperature } set { facts.temperature = newValue } }
    var fan: Int? { get { facts.fan } set { facts.fan = newValue } }
    var temperatures: [Int] { facts.temperatures }
    var hardware: [Part] { get { facts.hardware } set { facts.hardware = newValue } }
    var components: [Component] { get { facts.components } set { facts.components = newValue } }
    var saves: [Save] { get { facts.saves } set { facts.saves = newValue } }
    var installerVersions: [String] { facts.installerVersions }
    var otherSystems: [String] {
        get { facts.otherSystems }
        set {
            facts.otherSystems = newValue
            if newValue.isEmpty { startWith = "macOS" } else if !startChoices.contains(startWith) { startWith = startChoices[0] }
            if let asked = restartInto, !newValue.contains(asked) { restartInto = nil }
            forgetGonePages()
        }
    }
    var usbDrives: [USBDrive] {
        get { facts.usbDrives }
        set {
            facts.usbDrives = newValue
            // a drive that is pulled out is not written any further
            if let target = installerTarget, !newValue.contains(where: { $0.id == target.id }) { stopInstaller() }
        }
    }
    var questions: [Question] { source.questions(for: facts) }

    // MARK: What the app is doing

    enum Situation: String, CaseIterable, Identifiable {
        case fine = "All Is Well"
        case problem = "Something Broke"
        case loading = "It's Loading"
        case offline = "You're Offline"
        var id: Self { self }
    }
    var startWith: String {
        get { facts.startWith ?? "" }
        set { facts.startWith = newValue }
    }
    /// Nil when this PC's cards have all they need.
    var cardSetup: CardSetup? { didSet { forgetGonePages() } }
    /// Why a driver file that was opened can't be added.
    var notAdded: NotAdded?
    /// The driver file somebody is looking at.
    var lookingAt: LookingAt?
    /// Set to a system's name to ask about restarting into it.
    var restartInto: String?
    /// Drivers that are switched off, by the part's name, and those that were off at the last start.
    var driversOff: Set<String> = []
    private(set) var driversOffAtStart: Set<String> = []

    // MARK: What follows from it

    /// Every part as it is right now: a broken or switched off one is not "works".
    /// Two of a kind (two graphics cards) are told apart as "Graphics" and "Graphics 2": a part's name is its page.
    var parts: [Part] {
        var seen: [String: Int] = [:]
        return facts.hardware.map { one in
            seen[one.name, default: 0] += 1
            var part = one
            if let count = seen[one.name], count > 1 { part.name = "\(one.name) \(count)" }
            if driversOffAtStart.contains(part.name) { return part.now(.off, "You turned this off.") }
            return source.now(part, in: situation)
        }
    }
    var working: [Part] { parts.filter { $0.works == .works } }
    var limited: [Part] { parts.filter { $0.works != .works } }
    var broken: Part? { parts.first { $0.works == .broken } }

    var summary: String {
        var all: [String] = []
        if let processor = parts.first(where: { $0.name == "Processor" }) { all.append(processor.model) }
        if memory.total > 0 { all.append("\(memory.totalText) memory") }
        if let drive { all.append("\(drive.formatted(.byteCount(style: .file))) drive") }
        return all.joined(separator: ", ")
    }
    var versions: String {
        [version.isEmpty ? nil : "Anathema \(version)", facts.macOS.map { "macOS \($0)" }].compactMap { $0 }.joined(separator: " on ")
    }

    /// The one sentence about the PC, for Overview and the menu bar.
    var headline: String {
        switch situation {
        case .loading: "Checking your PC…"
        case .offline: "You're offline"
        default:
            if let broken { "\(broken.name) isn't working" }
            else if limited.isEmpty { "Everything's working" }
            else { "Your PC is ready to use" }
        }
    }

    func part(_ name: String) -> Part? { parts.first { $0.name == name } }

    /// What the sidebar puts under the PC because it needs a person.
    var notices: [Notice] {
        var all: [Notice] = []
        if let broken { all.append(Notice(title: "\(broken.name) Isn't Working", page: .part(broken.name))) }
        if let cardSetup { all.append(Notice(title: cardSetup.step == .added ? "Restart to Finish" : "Finish Setting Up", page: .cards)) }
        if let driver = driverOnTrial, driver.state == .trying { all.append(Notice(title: "Keep the New Driver?", page: .drivers)) }
        else if driversWaitForRestart { all.append(Notice(title: "Restart for a Driver", page: .drivers)) }
        if updateStep == .ready { all.append(Notice(title: "Restart to Update", page: .updates)) }
        else if updateStep == .made { all.append(Notice(title: "Finish the Update", page: .updates)) }
        else if !updates.isEmpty { all.append(Notice(title: updates.count == 1 ? "Update Available" : "Updates Available", page: .updates, count: updates.count)) }
        return all
    }

    /// Empty when there's nothing newer, or no way to know.
    var updates: [Component] {
        situation == .offline || situation == .loading ? [] : components.filter { $0.installed != $0.newest }
    }
    var version: String { source.version(of: facts) }
    var macOS: String { facts.macOS ?? "" }

    /// These only work together, so updating one updates the others too.
    private let together: Set = ["macOS", "Boot Loader", "Drivers", "Anathema"]
    /// What gets installed when a person picks this one.
    func goesWith(_ component: Component) -> [Component] {
        together.contains(component.name) ? updates.filter { together.contains($0.name) } : [component]
    }

    static let ask = "Ask Me Every Time"
    var startChoices: [String] { otherSystems + ["macOS", PCModel.ask] }

    var driversNeedRestart: Bool { driversOff != driversOffAtStart }
    /// Only what would help this PC.
    func driversToTry(for part: Part) -> [NewDriver] {
        part.works == .works ? [] : facts.unfinished.filter { part.name.hasPrefix($0.improves) && part.model.contains($0.onlyFor) }
    }

    var savesSize: String { saves.reduce(0) { $0 + $1.bytes }.formatted(.byteCount(style: .file)) }

    private var brief: String {
        (["\(name), \(summary)", versions, ""] + parts.map { "\($0.name), \($0.model): \($0.works.word)" }).joined(separator: "\n")
    }

    var report: String { source.clean(brief) }

    /// Everything somebody needs to help with this PC. It holds no names, serial numbers, network names or passwords.
    var fullReport: String {
        var lines = ["Anathema report, \(Date.now.formatted(date: .abbreviated, time: .shortened))", "", "PC", "  \(name) (\(kind.rawValue))"]
        if memory.total > 0 { lines.append("  Memory: \(memory.usedText) of \(memory.totalText) used") }
        if let drive { lines.append("  Drive: \(drive.formatted(.byteCount(style: .file)))") }
        if let temperature { lines.append("  Processor temperature: \(temperature)°C") }
        let starts = facts.startWith.map { ", starts with \($0)" } ?? ""
        lines += ["  Other systems: \(otherSystems.isEmpty ? "none found" : otherSystems.joined(separator: ", "))\(starts)", "", "Parts"]
        lines += parts.map { "  \($0.name): \($0.model), \($0.works.word)\($0.problem.map { " (\($0))" } ?? "")" }
        lines += ["", "Versions"] + components.map { "  \($0.name): \($0.installed)\($0.installed == $0.newest ? "" : ", \($0.newest) is ready")" }
        if !facts.addedDrivers.isEmpty { lines += ["", "Added drivers"] + facts.addedDrivers.map { "  \($0.file.name) \($0.file.version) (\($0.file.identifier)): \($0.about)" } }
        if !driversOff.isEmpty { lines += ["", "Turned off: \(driversOff.sorted().joined(separator: ", "))"] }
        return source.fullReport(summary: lines.joined(separator: "\n"), details: facts.details)
    }

    /// What the top of Software Update shows.
    enum UpdatesTop: Equatable { case offline, loading, restart, installing, making, paused, made, available, upToDate, partly, failed, never }
    var updatesTop: UpdatesTop {
        // what is already downloaded needs no internet and no new look
        switch updateStep {
        case .ready: return .restart
        case .installing: return .installing
        case .making: return .making
        case .paused: return .paused
        case .made: return .made
        case .waiting: break
        }
        if situation == .offline { return .offline }
        if situation == .loading || facts.checking { return .loading }
        if !updates.isEmpty { return .available }
        if facts.checkFailed { return .failed }
        if lastCheck == nil || !facts.checkedNow { return .never }
        // "up to date" only when everything was looked at
        return facts.systemChecked ? .upToDate : .partly
    }

    /// What a question's Fix It button does.
    func fix(_ question: Question) {
        if question.title == "There's no sound", situation == .problem { situation = .fine }
    }

    // MARK: What search finds

    /// Every page there is to go to.
    var allPages: [Page] {
        [.yourPC] + sidebar.flatMap(\.self) + (cardSetup == nil ? [] : [.cards]) + [.updates, .startup, .menuBar] + questions.map { .question($0.title) }
    }

    /// What search lists for these words: a page by its name, or a thing on it.
    func found(_ words: String) -> [Found] {
        allPages.flatMap { page in
            ([page.title] + things(on: page)).filter { $0.localizedCaseInsensitiveContains(words) }.map { Found(thing: $0, page: page) }
        }
    }

    /// The things on a page of this PC: only what this PC's page really has, and only what this source can do.
    func things(on page: Page) -> [String] {
        page.things.filter { thing in
            switch thing {
            case "Temperature": temperature != nil
            case "Which system starts": can(.chooseStart) && !otherSystems.isEmpty
            case "Restart into another system": can(.restartInto) && !otherSystems.isEmpty
            case "Slow animations and games": part(page.title)?.works != .works
            case "Update macOS": can(.update) && has("macOS")
            case "Update the boot loader": can(.update) && has("Boot Loader")
            case "Update the start menu": can(.update) && has("Start Menu")
            case "Update drivers": can(.update) && has("Drivers")
            case "Update this app": can(.update) && has("Anathema App")
            case "Automatic updates": can(.checkForUpdates)
            case "Early updates": can(.earlyUpdates)
            case "Go back to how it was": can(.goBack) || facts.earlier != nil
            case "Save how your Mac is now": can(.goBack)
            case "Install Anathema on another PC", "Make a USB drive": can(.makeInstaller)
            case "Report a problem": can(.send)
            case "Add a driver": canAddDrivers
            case "Remove a driver": canChangeDrivers
            case "What comes with Anathema": !facts.builtInDrivers.isEmpty
            default: true
            }
        }
    }

    private func has(_ component: String) -> Bool { components.contains { $0.name == component } }

    /// A question about a system that has gone has no page any more.
    private func forgetGonePages() {
        let there = Set(questions.map(\.title))
        func gone(_ one: Page) -> Bool {
            switch one {
            case .question(let title): !there.contains(title)
            case .cards: cardSetup == nil
            default: false
            }
        }
        before.removeAll(where: gone); after.removeAll(where: gone)
        if gone(page) { page = page == .cards ? .yourPC : .help }
        while before.last == page { before.removeLast() }
        while after.last == page { after.removeLast() }
    }

    // MARK: Where the window is

    private(set) var page = Page.yourPC
    private(set) var before: [Page] = []
    private(set) var after: [Page] = []

    func go(_ to: Page) {
        guard to != page else { return }
        before.append(page); after = []
        page = to
    }
    func stepBack() { if let last = before.popLast() { after.append(page); page = last } }
    func stepForward() { if let next = after.popLast() { before.append(page); page = next } }

    // MARK: What a person can do

    enum UpdateStep: Equatable {
        case waiting, installing(Double), ready
        /// An update of the whole system: this PC makes the new files, with what it is at. That takes long and can be stopped.
        case making(String, Double), paused
        /// The new files are made. They change places when the person says so.
        case made
    }
    /// The names of what is being updated right now.
    var updating: Set<String> = []
    var updateStep = UpdateStep.waiting
    /// The person asked to stop, and the helper gets to a good moment for it.
    var stopping = false
    /// This PC restarts by itself now: twice after an update of the whole system, once after going back.
    enum Restarting { case twice, once }
    var restarting: Restarting?
    /// The helper is putting the earlier app back, so nothing can be installed for a moment.
    var updatesHeld = false
    enum GraphicsRetry { case offered, working, ready, failed }
    var graphicsRetry = GraphicsRetry.offered

    /// Whether these can be installed right now.
    func canStart(_ chosen: [Component]) -> Bool {
        guard updateStep == .waiting || updateStep == .paused, !updatesHeld, !facts.needsAdministrator else { return false }
        // the app goes first, and it fits
        return facts.roomToFree == nil || chosen.contains { $0.name == "Anathema App" }
    }
    var canGoBack: Bool { (updateStep == .waiting || updateStep == .paused) && !updatesHeld && !facts.needsAdministrator }
    /// The app is updated first and opens again, and only then offers the whole system.
    var inTwoSteps: Bool { facts.whole != nil && updates.contains { $0.name == "Anathema App" } }
    var lastCheck: Date?
    /// How much an update would download.
    var downloadSize: Int64 { facts.downloadBytes ?? updates.reduce(0) { $0 + $1.bytes } }

    enum FlashStep: Equatable { case choosing, working(Double), done }
    var flashStep = FlashStep.choosing
    /// What is being written, or was written last. The page forgets its choices when a person looks elsewhere.
    var installerTarget: USBDrive?
    var installerVersion = ""
    /// Why there is no installer to offer, or why making the drive stopped.
    var installerProblem: String?
    var usbListFailed = false

    func choose(start: String) { source.perform(.chooseStart(start), on: self) }
    func restart(into system: String) { source.perform(.restartInto(system), on: self) }
    func startUpdate(_ chosen: [Component]) { source.perform(.update(chosen), on: self) }
    func finishUpdate() { source.perform(.finishUpdate, on: self) }
    func undoUpdate() { source.perform(.undoUpdate, on: self) }
    func stopMaking() { source.perform(.stopMaking, on: self) }
    func continueUpdate() { source.perform(.update(updates.filter { $0.name != "Anathema App" }), on: self) }
    func placeUpdate() { source.perform(.placeUpdate, on: self) }
    func sawUpdates() { source.perform(.sawUpdates, on: self) }
    func automaticChanged() { source.perform(.automaticChanged, on: self) }
    func retryGraphics() { source.perform(.retryGraphics, on: self) }
    func goBack(to save: Save) { source.perform(.goBack(save), on: self) }
    func saveNow() { source.perform(.saveNow, on: self) }
    func openInstaller() { source.perform(.openInstaller, on: self) }
    func makeInstaller(onto drive: USBDrive, version: String) { source.perform(.makeInstaller(drive, version: version), on: self) }
    func stopInstaller() { source.perform(.stopInstaller, on: self) }
    func newInstaller() { source.perform(.newInstaller, on: self) }
    func checkAgain() { source.perform(.checkAgain, on: self) }
    func restarted() { driversOffAtStart = driversOff }
    func clean(_ report: String) -> String { source.clean(report) }
    func send(_ report: String) -> Bool { source.send(report) }
    /// The list of USB drives, kept up to date while the USB Installer page is open.
    func watchUSBDrives() async {
        while !Task.isCancelled {
            let found = await source.usbDrives()
            if found != usbDrives { usbDrives = found }
            usbListFailed = source.usbListFailed
            try? await Task.sleep(for: .seconds(2))
        }
    }
}

// MARK: Kinds of things

/// What the PC looks like, for its picture.
enum PCKind: String, CaseIterable, Identifiable {
    case tower = "Tower", laptop = "Laptop", mini = "Mini PC", allInOne = "All in One", unknown = "Unknown"
    var id: Self { self }

    /// From the chassis type every PC reports in its SMBIOS tables (type 3). Anything else gets the plain screen.
    /// Without one that says something, a battery means a laptop.
    init(chassis: Int?, battery: Bool = false) {
        switch chassis {
        case 3, 4, 5, 6, 7, 15, 16, 17, 23, 24: self = .tower
        case 8, 9, 10, 11, 14, 30, 31, 32: self = .laptop
        case 34, 35, 36: self = .mini
        case 13: self = .allInOne
        default: self = battery ? .laptop : .unknown
        }
    }

    var picture: ImageResource {
        switch self {
        case .tower: .pcTower
        case .laptop: .pcLaptop
        case .mini: .pcMini
        case .allInOne: .pcAllInOne
        case .unknown: .pcUnknown
        }
    }
    /// In the sidebar a tower or a mini PC would be a few dots, so its screen stands for it.
    var smallPicture: ImageResource { self == .tower || self == .mini ? .pcUnknown : picture }
}

struct Notice: Identifiable {
    var id: String { title }
    let title: String
    let page: Page
    var count = 1
}

/// One thing Anathema keeps up to date.
struct Component: Identifiable {
    var id: String { name }
    let name, about, symbol: String
    let color: Color
    var installed: String
    var newest: String
    var bytes: Int64
    let restarts: Bool
    var changes: [String]

    init(_ name: String, _ about: String, _ symbol: String, _ color: Color, installed: String, newest: String, bytes: Int64, restarts: Bool, changes: [String]) {
        self.name = name; self.about = about; self.symbol = symbol; self.color = color; self.installed = installed
        self.newest = newest; self.bytes = bytes; self.restarts = restarts; self.changes = changes
    }

    static func macOS(_ installed: String, newest: String? = nil, bytes: Int64 = 0, changes: [String] = []) -> Component {
        Component("macOS", "The system itself, from Anathema", "macwindow", .indigo, installed: installed, newest: newest ?? installed, bytes: bytes, restarts: true, changes: changes)
    }
    static func loader(_ installed: String, newest: String? = nil, bytes: Int64 = 0, changes: [String] = []) -> Component {
        Component("Boot Loader", "Starts macOS on this PC", "bolt.fill", .orange, installed: installed, newest: newest ?? installed, bytes: bytes, restarts: true, changes: changes)
    }
    static func startMenu(_ installed: String, newest: String? = nil, bytes: Int64 = 0, changes: [String] = []) -> Component {
        Component("Start Menu", "Lets you pick a system when the PC starts", "list.bullet.rectangle.fill", .gray, installed: installed, newest: newest ?? installed, bytes: bytes, restarts: true, changes: changes)
    }
    static func drivers(_ installed: String, newest: String? = nil, bytes: Int64 = 0, changes: [String] = []) -> Component {
        Component("Drivers", "Graphics, sound and network", "cpu.fill", .blue, installed: installed, newest: newest ?? installed, bytes: bytes, restarts: true, changes: changes)
    }
    static func app(_ installed: String, newest: String? = nil, bytes: Int64 = 0, changes: [String] = []) -> Component {
        Component("Anathema App", "This app", "app.fill", .pink, installed: installed, newest: newest ?? installed, bytes: bytes, restarts: false, changes: changes)
    }
}

struct USBDrive: Identifiable, Hashable {
    /// Two sticks of the same make have the same name. A real drive keeps its own, so that a second look finds it again.
    let id: String
    let name: String
    let bytes: Int64
    /// What's on it now, so nobody erases the wrong one.
    let holds: String
    /// Why this drive can't be used, when it can't.
    var problem: String?
    /// Names of volumes are shown as they are written.
    private let keepCase: Bool
    init(_ name: String, bytes: Int64, holds: String, id: String = UUID().uuidString, keepCase: Bool = false) {
        self.id = id; self.name = name; self.bytes = bytes; self.holds = holds; self.keepCase = keepCase
    }
    var holdsInSentence: String { keepCase ? holds : holds.lowercased() }
    var size: String { bytes.formatted(.byteCount(style: .file)) }
    static let neededForMacOS: Int64 = 24_000_000_000
    static let needed: Int64 = 1_900_000_000            // a "2 GB" drive
    func fits(withMacOS: Bool) -> Bool { problem == nil && bytes >= (withMacOS ? Self.neededForMacOS : Self.needed) }
}

/// A setting macOS already has: say what's there, and go to the exact place.
struct Elsewhere {
    let what, place: String
    let url: URL
    init(_ what: String, _ place: String, _ pane: String) {
        self.what = what; self.place = place
        url = URL(string: "x-apple.systempreferences:\(pane)")!
    }
}

struct Part: Identifiable {
    var id: String { name }
    var name: String
    /// "sound", but "USB" and "Wi-Fi" keep their capitals.
    var inSentence: String { name.dropFirst().contains(where: \.isUppercase) || name == "Ethernet" ? name : name.lowercased() }
    let model, symbol: String
    let color: Color
    var works: Works
    /// What it's for, in one sentence.
    let purpose: String
    /// What a person notices, when it doesn't fully work.
    var problem: String?
    let elsewhere: Elsewhere?
    let canTurnOff: Bool
    /// "pci:8086:0412", to find drivers for it.
    var hardwareID: String?

    init(_ name: String, _ model: String, _ symbol: String, _ color: Color, _ works: Works, about: String,
         elsewhere: Elsewhere? = nil, problem: String? = nil, canTurnOff: Bool = false) {
        self.name = name; self.model = model; self.symbol = symbol; self.color = color; self.works = works
        purpose = about; self.elsewhere = elsewhere; self.problem = problem; self.canTurnOff = canTurnOff
    }

    func with(id: String) -> Part { var part = self; part.hardwareID = id; return part }

    func now(_ works: Works, _ problem: String) -> Part {
        var part = self
        part.works = works; part.problem = problem
        return part
    }

    static func processor(_ model: String) -> Part {
        Part("Processor", model, "cpu", .gray, .works, about: "Runs everything on your PC.")
    }
    static func graphics(_ model: String, _ works: Works, problem: String? = nil) -> Part {
        Part("Graphics", model, "display", .blue, works, about: "Draws everything on your screen.",
             elsewhere: Elsewhere("Resolution, Night Shift and more", "Displays", "com.apple.Displays-Settings.extension"), problem: problem)
    }
    static func wifi(_ model: String, _ works: Works, problem: String? = nil) -> Part {
        Part("Wi-Fi", model, "wifi", .blue, works, about: "Connects your PC to wireless networks.",
             elsewhere: Elsewhere("Networks and passwords", "Wi-Fi", "com.apple.wifi-settings-extension"), problem: problem)
    }
    static func cable(_ model: String, _ works: Works, problem: String? = nil, canTurnOff: Bool = false) -> Part {
        Part("Ethernet", model, "cable.connector", .blue, works, about: "Connects your PC to the internet with a cable.",
             elsewhere: Elsewhere("Connection details", "Network", "com.apple.Network-Settings.extension"), problem: problem, canTurnOff: canTurnOff)
    }
    static func sound(_ model: String, _ works: Works, problem: String? = nil, canTurnOff: Bool = false) -> Part {
        Part("Sound", model, "speaker.wave.2.fill", .pink, works, about: "Plays sound through your speakers and headphones.",
             elsewhere: Elsewhere("Volume, speakers and microphone", "Sound", "com.apple.Sound-Settings.extension"), problem: problem, canTurnOff: canTurnOff)
    }
    static func usb(_ works: Works, problem: String? = nil) -> Part {
        Part("USB", "Keyboards, mice and drives", "externaldrive.fill", .gray, works, about: "Runs everything you plug in.",
             elsewhere: Elsewhere("Shortcuts and key repeat", "Keyboard", "com.apple.Keyboard-Settings.extension"), problem: problem)
    }
}

struct NewDriver: Identifiable {
    var id: String { name }
    /// `onlyFor` is the maker whose parts it helps, as the model's name has it.
    let name, about, improves, onlyFor: String
    init(_ name: String, _ about: String, improves: String, onlyFor: String) {
        self.name = name; self.about = about; self.improves = improves; self.onlyFor = onlyFor
    }
}

struct Memory {
    let used, total: Int64
    var usedText: String { used.formatted(.byteCount(style: .memory)) }
    var totalText: String { total.formatted(.byteCount(style: .memory)) }
}

/// How the Mac was at one moment, to go back to.
struct Save: Identifiable {
    enum Reason { case beforeUpdate(to: String), byYou }
    let id = UUID()
    let reason: Reason
    let version: String
    let date: Date
    let bytes: Int64
    /// Each part's own version at that moment. Empty in saves from before this was kept.
    let versions: [String: String]
    init(_ reason: Reason, version: String, _ date: Date, bytes: Int64, versions: [String: String] = [:]) {
        self.versions = versions
        self.reason = reason; self.version = version; self.date = date; self.bytes = bytes
    }

    var name: String {
        switch reason {
        case .beforeUpdate(let version): "Before the update to \(version)"
        case .byYou: "Saved by you"
        }
    }
    var when: String { date.spoken }
}

extension Date {
    /// "Today at 9:41 AM", in the person's own language and clock.
    var spoken: String {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        formatter.doesRelativeDateFormatting = true
        return formatter.string(from: self)
    }
}

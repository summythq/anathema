import AnathemaEngine
import AnathemaKit
import AppKit
import Foundation
import Testing

/// What a Release build shows: only what was read, and no button without something behind it.
@Suite struct RealSourceTests {
    /// A PC as the engine might read it, with the smallest set of facts.
    private func model(_ change: (inout PCReading) -> Void = { _ in }) -> PCModel {
        var reading = PCReading()
        reading.processor = "Intel Core i5-4570"
        reading.memoryTotal = 8 << 30
        change(&reading)
        let model = PCModel(source: RealSource())
        model.facts = RealSource.facts(from: reading, appVersion: "0.1")
        model.situation = .fine
        return model
    }

    @Test func nothingThatWritesOrPretendsIsOffered() {
        let real = model { $0.otherSystems = ["Windows"] }
        for ability: Abilities in [.update, .earlyUpdates, .addDrivers, .tryListed, .chooseStart, .restartInto, .makeInstaller, .goBack, .powerMode,
                                   .fix, .tryDriver] {
            #expect(!real.can(ability), "\(ability.rawValue)")
        }
        #expect(real.questions.allSatisfy { if case .fix = $0.action { false } else if case .open = $0.action { false } else { true } })
    }

    @Test func searchNeverListsWhatIsNotThere() {
        let pc = model { $0.otherSystems = ["Windows"] }
        let listed = Set(["a", "e", "i", "o", "u"].flatMap { pc.found($0).map(\.thing) })
        for gone in ["Temperature", "Restart into another system", "Which system starts", "Update drivers", "Early updates",
                     "Go back to how it was", "Make a USB drive"] {
            #expect(!listed.contains(gone), "\(gone)")
        }
        #expect(listed.contains("Copy details about this PC") && listed.contains("Performance log"))
    }

    @Test func whatCannotBeReadIsLeftOut() {
        let bare = model()
        #expect(bare.temperature == nil && bare.fan == nil && bare.drive == nil)
        #expect(bare.version.isEmpty && bare.components.map(\.name) == ["Anathema App"])
        #expect(bare.name == "Your PC" && bare.kind == .unknown)
        #expect(!bare.fullReport.contains("temperature") && !bare.fullReport.contains("Drive:") && !bare.fullReport.contains("starts with"))
        #expect(bare.parts.map(\.name) == ["Processor"] && bare.updates.isEmpty)
    }

    @Test func anUnnamedPCShowsItsProcessorUnderTheName() {
        #expect(model().name == "Your PC" && model().underName == "Intel Core i5-4570")
        #expect(model { $0.name = "Dell OptiPlex 9020" }.underName == "Your PC")
        #expect(model { $0.processor = nil }.underName.isEmpty)
    }

    /// Counts what would be asked of GitHub.
    private actor Asked {
        var times = 0
        func ask(_ answer: UpdateAnswer) -> UpdateAnswer { times += 1; return answer }
    }

    private func watched(automatic: Bool?, answer: UpdateAnswer = UpdateAnswer(systemChecked: true)) -> (PCModel, RealSource, Asked) {
        let defaults = UserDefaults(suiteName: "real-\(UUID().uuidString)")!
        if let automatic { defaults.set(automatic, forKey: "checkForUpdates") }
        defaults.set(false, forKey: "tellAboutUpdates")
        let asked = Asked()
        let source = RealSource(defaults: defaults) { _, _ in await asked.ask(answer) }
        let model = PCModel(source: source)
        var reading = PCReading()
        reading.loader = "0.2.0"
        reading.drivers = "0.2.0"
        model.facts = RealSource.facts(from: reading, appVersion: "0.1")
        model.situation = .fine
        return (model, source, asked)
    }

    @Test func turnedOffNothingIsAskedUntilSomebodyPresses() async {
        let (model, source, asked) = watched(automatic: false)
        source.loaded(model)
        try? await Task.sleep(for: .milliseconds(200))
        #expect(await asked.times == 0)
        #expect(model.updatesTop == .never)
        model.checkAgain()
        await until("looked") { model.lastCheck != nil }
        #expect(await asked.times == 1)
        #expect(model.updatesTop == .upToDate)
    }

    @Test func onItLooksOnceWhenTheAppOpens() async {
        let (model, source, asked) = watched(automatic: nil)
        source.loaded(model)
        source.loaded(model)
        await until("looked") { model.lastCheck != nil }
        #expect(await asked.times == 1)
    }

    @Test func whatIsFoundGoesOntoTheRowsItBelongsTo() async {
        let page = URL(string: "https://github.com/summythq/anathema/releases/tag/system-update-v0.3.0")!
        let found = Newer(version: "0.3.0", page: page, notes: ["Better graphics"], bytes: 2_000_000, drivers: true)
        let (model, _, _) = watched(automatic: false, answer: UpdateAnswer(system: found))
        model.checkAgain()
        await until("looked") { model.lastCheck != nil }
        #expect(model.updates.map(\.name) == ["Drivers"])
        #expect(model.components.first { $0.name == "Drivers" }?.newest == "0.3.0")
        #expect(model.components.first { $0.name == "Boot Loader" }?.newest == "0.2.0", "no signed release for it")
        #expect(model.downloadSize == 2_000_000 && model.updatesTop == .available && !model.can(.update))
        #expect(model.facts.downloadPage == page)
    }

    @Test func aLookThatFailedSaysSoAndIsNotCounted() async {
        let (model, _, _) = watched(automatic: false, answer: UpdateAnswer(failed: true))
        model.checkAgain()
        await until("failed") { model.facts.checkFailed }
        #expect(model.updatesTop == .failed && model.lastCheck == nil && model.headline != "You're offline")
    }

    /// Answers in turn, the last one from then on. `waits` holds what was waited for; after `rounds` of them the app
    /// waits for good.
    private final class Clock {
        var waits: [Duration] = [], asked = 0
    }

    private func clocked(_ answers: [UpdateAnswer], rounds: Int, byLogin: Bool = false) -> (PCModel, RealSource, Clock) {
        let (model, _, _) = watched(automatic: nil)
        let defaults = UserDefaults(suiteName: "clock-\(UUID().uuidString)")!
        defaults.set(false, forKey: "tellAboutUpdates")
        let clock = Clock()
        let next = Answers(answers)
        let source = RealSource(defaults: defaults) { _, _ in await next.ask() }
        source.byLogin = { byLogin }
        source.pause = { wait in
            clock.waits.append(wait)
            clock.asked = await next.asked
            if clock.waits.count > rounds { try? await Task.sleep(for: .seconds(3600)) }
        }
        let other = PCModel(source: source)
        other.facts = model.facts
        other.situation = .fine
        return (other, source, clock)
    }

    private actor Answers {
        private var answers: [UpdateAnswer]
        private(set) var asked = 0
        init(_ answers: [UpdateAnswer]) { self.answers = answers }
        func ask() -> UpdateAnswer { asked += 1; return answers.count > 1 ? answers.removeFirst() : answers[0] }
    }

    @Test func aFailedLookNobodyAskedForSaysNothingAndIsTriedAgain() async {
        let (model, source, clock) = clocked([UpdateAnswer(failed: true)], rounds: 3)
        source.loaded(model)
        await until("four waits") { clock.waits.count == 4 }
        #expect(clock.waits == [.seconds(600), .seconds(3600), .seconds(86400), .seconds(86400)])
        #expect(!model.facts.checkFailed && !model.facts.checking && model.updatesTop == .never && model.lastCheck == nil)
    }

    @Test func aLaterLookComesRightWithoutAClick() async {
        let (model, source, clock) = clocked([UpdateAnswer(failed: true), UpdateAnswer(systemChecked: true)], rounds: 1)
        source.loaded(model)
        await until("came right") { clock.waits.count == 2 }
        #expect(clock.waits == [.seconds(600), .seconds(86400)])
        #expect(model.updatesTop == .upToDate && model.lastCheck != nil)
    }

    @Test func afterALoginTheFirstLookWaits() async {
        let (model, source, clock) = clocked([UpdateAnswer(systemChecked: true)], rounds: 0, byLogin: true)
        source.loaded(model)
        source.loaded(model)
        await until("waiting") { clock.waits.count == 1 }
        #expect(clock.waits == [.seconds(120)] && clock.asked == 0 && model.lastCheck == nil)
    }

    @Test func sendOpensAPageAndCopiesOnlyWhatDoesNotFit() {
        let source = RealSource(defaults: UserDefaults(suiteName: "send-\(UUID().uuidString)")!)
        var opened: [URL] = []
        source.open = { opened.append($0) }
        source.pasteboard = .withUniqueName()
        #expect(!source.send("it stops") && opened.count == 1)
        #expect(source.pasteboard.string(forType: .string) == nil)
        let long = String(repeating: "a long log line\n", count: 2000)
        #expect(source.send(long) && opened.count == 2)
        #expect(source.pasteboard.string(forType: .string) == long)
        #expect(!opened[1].absoluteString.contains("long"))
    }

    @Test func partsSayWhatIsWrongOnlyWhenSomethingIs() {
        let pc = model {
            $0.parts = [ReadPart(.graphics, "graphics card", .partly), ReadPart(.cable, "Intel I217-LM", .works)]
        }
        #expect(pc.part("Graphics")?.model == "Graphics card" && pc.part("Graphics")?.problem != nil)
        #expect(pc.part("Ethernet")?.problem == nil && pc.part("Ethernet")?.canTurnOff == false)
        #expect(pc.driversToTry(for: pc.part("Graphics")!).isEmpty)
    }
}

/// Which system starts, as the helper publishes it.
@Suite struct StartTests {
    private func facts(_ start: StartSystem?) -> PCFacts {
        var facts = PCFacts()
        facts.otherSystems = ["Windows"]
        RealSource.apply(start, to: &facts)
        return facts
    }

    @Test func withoutTheHelpersWordNothingIsChosen() {
        let none = facts(nil)
        #expect(none.startWith == nil && none.startNote == nil && none.otherSystems == ["Windows"])
    }

    @Test func whatThePCDoesIsShownAndAWishIsSaidToComeLater() {
        let name = "Windows on 500 GB Samsung drive"
        #expect(facts(StartSystem(other: name, starts: .other)).startWith == "Windows")
        #expect(facts(StartSystem(other: name)).startWith == nil)
        let wished = facts(StartSystem(other: name, starts: .other, want: .macos))
        #expect(wished.startWith == "macOS" && wished.startNote == "This PC starts with macOS from the next restart on.")
        let refused = facts(StartSystem(other: name, starts: .other, refused: true))
        #expect(refused.startWith == "Windows" && refused.startNote?.hasPrefix("Your PC didn't keep that choice.") == true)
        #expect(facts(StartSystem(other: name, starts: .macos, once: true)).startOnce == "Windows")
    }

    /// Search and the menu bar follow the abilities.
    @Test func theChoiceAppearsWithTheHelpersWord() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("start-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let paths = HelperPaths(requests: root.appendingPathComponent("requests"), status: root.appendingPathComponent("status.json"),
                                installJSON: root.appendingPathComponent("install.json"), preinstalledDaemon: root.appendingPathComponent("daemon"))
        let source = RealSource(installing: Installing(ready: { false }, install: { _, _, _ in .paused }, undo: { _ in .paused },
                                                       lastResult: { nil }, earlier: { nil }))
        source.starting = PCStart(channel: HelperChannel(paths: paths))
        let model = PCModel(source: source)
        model.facts.otherSystems = ["Windows"]
        #expect(!model.can(.restartInto) && model.found("Restart into").isEmpty)
        try Data(#"{"available":true,"other":"Windows on a drive","starts":"other"}"#.utf8).write(to: root.appendingPathComponent("start.json"))
        await source.readStart(model)
        #expect(model.can(.chooseStart) && model.can(.restartInto) && model.startWith == "Windows")
        #expect(!model.found("Restart into").isEmpty && !model.found("Which system starts").isEmpty)
    }
}

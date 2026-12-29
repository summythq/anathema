import AnathemaEngine
import AppKit
import Foundation
import Testing

/// Updates of the whole system, quitting during an update, and what the app remembers for the daily look. The helper is made up.
@Suite(.serialized) struct WholeUpdateTests {
    private final class Log {
        var installs = 0, placed = 0, stops = 0, restarts = 0, opened = 0, quit = 0, confirmedNew = 0, quitNow = 0, retries = 0, resumed = 0
        var daily: [Bool] = []
        var waited: [Double] = []
        /// What the made up helper ends with.
        var end = InstallEnd.ready, placeEnd = InstallEnd.restart
        var resume: InstallEnd?
        var steps: [InstallStep] = [.downloading(0.5), .checking, .making("Making the system files.", 0.4)]
        /// Holds an install after its steps until the test lets it go on.
        var hold = false
    }

    private let page = URL(string: "https://github.com/summythq/anathema/releases")!
    private var app: Newer { Newer(version: "0.2.0", page: page, notes: [], bytes: 5) }
    private var whole: Newer {
        Newer(version: "0.2.0", page: page, notes: [], bytes: 5, loader: true, drivers: true, macOS: "27.3", whole: WholeNeeds(minutes: 40, room: 1000, fromApple: 3))
    }

    private func pc(_ answer: UpdateAnswer, _ log: Log = Log(), defaults: UserDefaults? = nil, records: [URL] = [],
                    change: (inout Installing) -> Void = { _ in }) -> (PCModel, RealSource, Log) {
        let settings = defaults ?? UserDefaults(suiteName: "whole-\(UUID().uuidString)")!
        if defaults == nil {
            settings.set(false, forKey: "tellAboutUpdates")
            settings.set(false, forKey: "checkForUpdates")
        }
        Installing.work = .nothing
        var installing = Installing(
            ready: { true },
            install: { _, _, progress in
                for step in await MainActor.run(body: { log.installs += 1; return log.steps }) { await progress(step) }
                while await MainActor.run(body: { log.hold }) { try? await Task.sleep(for: .milliseconds(5)) }
                return await MainActor.run { log.end }
            },
            undo: { _ in .restart }, lastResult: { nil }, earlier: { "0.1.3" })
        installing.place = { _, _, _ in await MainActor.run { log.placed += 1; return log.placeEnd } }
        installing.resume = { _, _ in await MainActor.run { log.resumed += 1; return log.resume } }
        installing.stopMaking = { log.stops += 1; return true }
        installing.retryGraphics = { await MainActor.run { log.retries += 1; return log.retries > 1 } }
        installing.openNewApp = { log.opened += 1; return true }
        installing.confirmNewApp = { log.confirmedNew += 1 }
        installing.quit = { log.quit += 1 }
        installing.quitNow = { log.quitNow += 1 }
        installing.restart = { log.restarts += 1; return true }
        installing.confirm = { _ in }
        installing.lookDaily = { log.daily.append($0) }
        installing.wait = { log.waited.append($0) }
        change(&installing)
        let source = RealSource(defaults: settings, installing: installing) { _, _ in answer }
        source.graphicsRecords = records
        let model = PCModel(source: source)
        var reading = PCReading()
        (reading.system, reading.anathema, reading.drivers, reading.macOS) = ("0.1.3", "0.1.3", "0.1.3", "27.3")
        model.facts = RealSource.facts(from: reading, appVersion: "0.1.3")
        model.situation = .fine
        source.loaded(model)
        return (model, source, log)
    }

    private func look(_ model: PCModel) async {
        model.lastCheck = nil
        model.checkAgain()
        await until("looked") { model.lastCheck != nil }
    }

    private var system: UpdateAnswer { UpdateAnswer(system: whole, systemChecked: true) }

    @Test func aWholeUpdateIsMadeThenPlacedAndRestartsByItself() async {
        let (model, _, log) = pc(system)
        await look(model)
        #expect(model.facts.whole?.minutes == 40 && !model.inTwoSteps)
        log.hold = true
        model.startUpdate(model.updates)
        await until("making") { model.updatesTop == .making }
        #expect(model.updateStep == .making("Making the system files.", 0.4) && Installing.work == .nothing)
        #expect(Installing.quitAsked() == .terminateNow)      // the helper goes on alone
        log.hold = false
        await until("made") { model.updatesTop == .made }
        #expect(log.placed == 0 && log.restarts == 0)
        model.placeUpdate()
        await until("restarting") { log.restarts == 1 }
        #expect(log.placed == 1 && model.restarting == .twice && model.updatesTop == .restart)
    }

    @Test func itCanBeStoppedAndContinued() async {
        let log = Log()
        (log.end, log.hold) = (.paused, true)
        let (model, _, _) = pc(system, log)
        await look(model)
        model.startUpdate(model.updates)
        await until("making") { model.updatesTop == .making }
        model.stopMaking()
        model.stopMaking()
        #expect(model.stopping && log.stops == 1)
        log.hold = false
        await until("paused") { model.updatesTop == .paused }
        #expect(!model.stopping && model.updating.isEmpty)
        log.end = .ready
        model.continueUpdate()
        await until("made") { model.updatesTop == .made }
        #expect(log.installs == 2)
    }

    @Test func whatWasBegunIsFoundAgainWhenTheAppOpens() async {
        let log = Log()
        log.resume = .ready
        let (model, _, _) = pc(system, log)
        await look(model)
        await until("made") { model.updatesTop == .made }
        #expect(model.updating == Set(model.updates.map(\.name)))
        let (other, _, _) = pc(system)
        await look(other)
        await until("asked") { other.updatesTop == .available }
    }

    @Test func aRefusedPlacingIsSaidAndNothingRestarts() async {
        let log = Log()
        log.placeEnd = .failed(InstallProblem("Withdrawn.", details: ""))
        let (model, _, _) = pc(system, log)
        await look(model)
        model.startUpdate(model.updates)
        await until("made") { model.updatesTop == .made }
        model.placeUpdate()
        await until("said") { model.facts.updateProblem?.message == "Withdrawn." }
        #expect(log.restarts == 0 && model.restarting == nil && model.updateStep == .waiting)
    }

    @Test func aFullDriveHoldsTheSystemButNotTheApp() async {
        let (model, _, log) = pc(UpdateAnswer(app: app, system: whole, systemChecked: true)) { $0.roomToFree = { _ in 7 } }
        await look(model)
        #expect(model.inTwoSteps && model.facts.roomToFree == 7)
        #expect(model.canStart(model.updates) && !model.canStart(model.updates.filter { $0.name != "Anathema App" }))
        model.continueUpdate()
        #expect(log.installs == 0 && model.updateStep == .waiting)
    }

    @Test func onlyAnAdministratorCanInstall() async {
        let (model, _, log) = pc(system) { $0.needsAdministrator = { true } }
        await look(model)
        model.startUpdate(model.updates)
        model.undoUpdate()
        #expect(model.facts.needsAdministrator && !model.canGoBack && log.installs == 0 && model.updateStep == .waiting)
    }

    @Test func goingBackRestartsAtOnce() async {
        let (model, _, log) = pc(UpdateAnswer()) { $0.earlierHasOwnPasswords = { true } }
        #expect(UpdatesPage.goingBack(to: "0.1.3", model.facts).contains("Passwords"))
        model.undoUpdate()
        await until("restarted") { log.restarts == 1 }
        #expect(model.restarting == .once && model.updateStep == .ready)
    }

    /// The person logs out while the app is replaced: the log out waits, the new app says that it starts, and no app opens again.
    @Test func aLogOutWaitsForTheAppUpdate() async {
        let log = Log()
        (log.end, log.hold, log.steps) = (.relaunch, true, [.downloading(1), .checking, .installing(0.2)])
        let (model, _, _) = pc(UpdateAnswer(app: app), log)
        await look(model)
        model.startUpdate(model.updates)
        await until("installing") { Installing.work == .app }
        #expect(Installing.quitAsked() == .terminateLater)
        log.hold = false
        await until("answered") { log.quitNow == 1 }
        #expect(log.confirmedNew == 1 && log.opened == 0 && log.quit == 0 && Installing.work == .nothing)
    }

    @Test func aQuitIsRefusedWhileSystemFilesChange() async {
        let log = Log()
        (log.end, log.hold, log.steps) = (.restart, true, [.installing(0.2)])
        let (model, _, _) = pc(system, log)
        await look(model)
        model.startUpdate(model.updates)
        await until("installing") { Installing.work == .system }
        #expect(Installing.quitAsked() == .terminateCancel)
        log.hold = false
        await until("ready") { model.updateStep == .ready }
        #expect(Installing.quitAsked() == .terminateNow && log.quitNow == 0)
    }

    /// The helper puts the old app back then, and would refuse anything else.
    @Test func nothingCanStartWhileTheOldAppComesBack() async {
        let log = Log()
        log.end = .relaunch
        var go = false
        let (model, _, _) = pc(UpdateAnswer(app: app), log) {
            $0.openNewApp = { false }
            $0.wait = { log.waited.append($0); while !go { try? await Task.sleep(for: .milliseconds(5)) } }
        }
        await look(model)
        model.startUpdate(model.updates)
        await until("said") { model.facts.updateProblem != nil && !log.waited.isEmpty }
        #expect(model.updatesHeld && !model.canStart(model.updates) && log.waited == [120])
        go = true
        await until("free") { !model.updatesHeld }
        #expect(model.canStart(model.updates))
    }

    @Test func theDailyLookFollowsTheSwitches() async {
        let settings = UserDefaults(suiteName: "daily-\(UUID().uuidString)")!
        settings.set(false, forKey: "checkForUpdates")
        let (model, _, log) = pc(UpdateAnswer(systemChecked: true), defaults: settings)
        #expect(log.daily == [false])
        settings.set(true, forKey: "checkForUpdates")
        model.automaticChanged()
        settings.set(false, forKey: "tellAboutUpdates")
        model.automaticChanged()
        #expect(log.daily == [false, true, false])
        await look(model)
        #expect(!UpdateNotes(settings).isDue(at: .now) && UpdateNotes(settings).isDue(at: .now + 25 * 3600))
    }

    @Test func whatWasOnThePageIsNotToldAgain() async {
        let settings = UserDefaults(suiteName: "told-\(UUID().uuidString)")!
        settings.set(false, forKey: "checkForUpdates")
        let (model, _, _) = pc(UpdateAnswer(app: app, system: whole, systemChecked: true), defaults: settings)
        await look(model)
        #expect(!UpdateNotes(settings).told("app-0.2.0"))
        model.sawUpdates()
        #expect(UpdateNotes(settings).told("app-0.2.0") && UpdateNotes(settings).told("system-0.2.0"))
    }

    @Test func aCardThatStaysOffCanBeTriedAgain() async throws {
        let file = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).accel")
        try Data("nvclean-accel 1\nstate off\n".utf8).write(to: file)
        let (model, source, _) = pc(UpdateAnswer(), records: [file])
        #expect(model.facts.graphics?.state == .off)
        model.retryGraphics()
        await until("failed") { model.graphicsRetry == .failed }
        model.retryGraphics()
        await until("ready") { model.graphicsRetry == .ready }
        // reading the PC again keeps the note
        model.facts.graphics = nil
        source.loaded(model)
        #expect(model.facts.graphics != nil)
    }
}

/// The message of the daily look.
@Suite struct MessageTests {
    private let screen = CGRect(x: 0, y: 0, width: 1920, height: 1080)

    @Test func aFilmOrAGameIsNotDisturbed() {
        var state = ScreenState(desktop: true, presenting: false, windows: [.init(frame: screen, layer: 0)], screens: [screen])
        #expect(state.covered)
        state.windows[0].frame = CGRect(x: 0, y: 25, width: 1920, height: 1055)
        #expect(!state.covered)
        state.windows[0] = .init(frame: screen, layer: 0, system: true)
        #expect(!state.covered)
        state.presenting = true
        #expect(state.covered)
    }

    /// The app that opens at login is there, and has looked, before the daily check does anything.
    @Test @MainActor func theDailyCheckComesAfterTheAppAtLogin() {
        #expect(Duration.seconds(CheckJob.settle) > RealSource.afterLogin)
    }

    /// The daily check is no second Anathema in the Dock.
    @Test @MainActor func theDailyCheckStaysOutOfTheDock() {
        let info = NSMutableDictionary(dictionary: ["CFBundleIdentifier": "net.summyt.anathema"])
        CheckProgram.stayOutOfTheDock(info as CFDictionary)
        #expect(info["LSUIElement"] as? Bool == true)
        #expect((CFBundleGetInfoDictionary(CFBundleGetMainBundle()) as NSDictionary)["LSUIElement"] == nil)
    }

    @Test func itWaitsForTheDesktopButNotForEver() async {
        var slept = 0.0
        let never = ScreenState(desktop: false, presenting: false, windows: [], screens: [screen])
        #expect(await ScreenState.quiet(read: { never }, sleep: { slept += $0 }) == false)
        #expect(slept == 600)
        slept = 0
        #expect(await ScreenState.quiet(read: { slept < 10 ? never : ScreenState(desktop: true, presenting: false, windows: [], screens: [screen]) },
                                        sleep: { slept += $0 }))
        #expect(slept == 30)
    }

    @Test func itNamesOneVersion() {
        #expect(NoticeText(versions: ["0.2.0"]).title == "Anathema 0.2.0 is ready.")
        #expect(NoticeText(versions: ["0.2.0", "0.2.1"]).title == "New versions of Anathema are ready.")
        #expect(NoticeText(cards: ["graphics card"]).title == "Finish setting up your graphics card")
    }

    @Test func itNeverTakesTheKeyboard() {
        let panel = NoticePanel(NoticeView(text: NoticeText(versions: ["0.2.0"]), open: {}, later: {}))
        #expect(!panel.canBecomeKey && !panel.canBecomeMain && panel.frame.width == 340)
        #expect(NoticePanel.origin(size: CGSize(width: 340, height: 100), visible: CGRect(x: 0, y: 0, width: 1000, height: 700)) == CGPoint(x: 648, y: 588))
    }
}

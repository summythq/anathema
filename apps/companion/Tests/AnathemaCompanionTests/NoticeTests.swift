import AppKit
import XCTest
@testable import AnathemaCompanion

@MainActor
final class NoticeTests: XCTestCase {
    let screen = CGRect(x: 0, y: 0, width: 1280, height: 800), second = CGRect(x: 1280, y: 0, width: 1920, height: 1080)

    private func state(_ w: [ScreenState.Window] = [], presenting: Bool = false, desktop: Bool = true) -> ScreenState {
        ScreenState(desktop: desktop, presenting: presenting, windows: w, screens: [screen, second])
    }

    func testAProgramThatHasAWholeScreenIsLeftAlone() {
        XCTAssertFalse(state().covered)
        XCTAssertTrue(state(presenting: true).covered)
        XCTAssertTrue(state([.init(frame: screen, layer: 0)]).covered)
        XCTAssertTrue(state([.init(frame: second, layer: 1000)]).covered, "a presentation on the second screen")
        XCTAssertFalse(state([.init(frame: CGRect(x: 0, y: 30, width: 1280, height: 770), layer: 0)]).covered, "a zoomed window is no presentation")
        XCTAssertFalse(state([.init(frame: screen, layer: 20, system: true)]).covered, "the Dock")
        XCTAssertFalse(state([.init(frame: screen, layer: -2_147_483_603)]).covered, "the desktop")
        XCTAssertFalse(state([.init(frame: screen, layer: 0, alpha: 0)]).covered)
    }

    func testItWaitsForTheDesktopAndGivesUpWithoutOne() async {
        var slept: [Double] = []
        let ready = await ScreenState.quiet(read: { self.state(desktop: slept.count >= 3) }, sleep: { slept.append($0) })
        XCTAssertTrue(ready)
        XCTAssertEqual(slept, [5, 5, 5, 20])
        slept = []
        let never = await ScreenState.quiet(read: { self.state(desktop: false) }, sleep: { slept.append($0) })
        XCTAssertFalse(never)
        XCTAssertEqual(slept.reduce(0, +), 600)
        let film = await ScreenState.quiet(read: { self.state(presenting: true) }, sleep: { _ in })
        XCTAssertFalse(film)
    }

    func testTheWindowTakesNoKeyboardAndStaysOutOfFullScreen() {
        let p = NoticePanel(NoticeView(text: NoticeText(versions: ["0.1.4"]), open: {}, later: {}))
        XCTAssertFalse(p.canBecomeKey); XCTAssertFalse(p.canBecomeMain)
        XCTAssertTrue(p.styleMask.contains(.nonactivatingPanel))
        XCTAssertTrue(p.collectionBehavior.contains(.fullScreenNone))
        XCTAssertGreaterThan(p.frame.height, 100)
        XCTAssertEqual(p.accessibilityLabel(), "Anathema 0.1.4 is ready. Nothing is installed until you say so.")
        XCTAssertEqual(NoticePanel.origin(size: CGSize(width: 364, height: 160), visible: CGRect(x: 0, y: 70, width: 1280, height: 700)), CGPoint(x: 904, y: 598))
    }
}

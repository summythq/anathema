import AppKit
import SwiftUI
import XCTest
import AnathemaKit
@testable import AnathemaUI
@testable import Anathema

final class ContrastTests: XCTestCase {
    func luminance(_ hex: UInt32) -> Double {
        func channel(_ shift: UInt32) -> Double {
            let c = Double((hex >> shift) & 0xff) / 255
            return c <= 0.03928 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    func ratio(_ a: UInt32, _ b: UInt32) -> Double {
        let (x, y) = (luminance(a), luminance(b))
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    func testEveryTextColourOnItsBackgroundReachesFourPointFive() {
        XCTAssertFalse(Theme.textPairs.isEmpty)
        for pair in Theme.textPairs {
            let r = ratio(pair.text, pair.background)
            XCTAssertGreaterThanOrEqual(r, 4.5, "\(pair.name) is only \(r):1")
        }
    }

    func testTheCheckerItselfKnowsBlackOnWhite() {
        XCTAssertEqual(ratio(0x000000, 0xFFFFFF), 21, accuracy: 0.01)
    }
}

@MainActor
final class SidebarTests: XCTestCase {
    func testStepListHoldsOnlyTheCurrentScreenSoItHasNoActionToRun() {
        let labels = Mirror(reflecting: StepList(current: .check)).children.compactMap(\.label)
        XCTAssertEqual(labels, ["current"], "a closure or model here would let a step be clicked")
    }

    func testTheOnlyWayForwardIsThroughTheRules() {
        let m = Snapshots.model()
        XCTAssertEqual(m.screen, .welcome)
        m.screen = .license
        XCTAssertFalse(m.canAdvance, "the license must be loaded first")
        m.advance()
        XCTAssertEqual(m.screen, .license)
        for s in [Screen.write, .done] { XCTAssertFalse(Flow.canGoBack(from: s, running: false), "Escape must not leave \(s)") }
    }
}

final class ErrorPanelTests: XCTestCase {
    func testDefaultTextHasNoDeveloperJargon() {
        let banned = ["hwdb", "compat", "json", "exit code", "kext", "qemu", "anathema-core"]
        var lines = [Texts.welcome, Texts.cancelledResumes, Texts.writeCannotCancel, Texts.adminNeeded,
                     Texts.eraseWarning(name: "SanDisk")]
        lines += Texts.nextSteps(storageUnsupported: false).filter { !$0.contains("AHCI") }
        for l in lines { for w in banned { XCTAssertFalse(l.lowercased().contains(w), "\(w) in: \(l)") } }
    }
}

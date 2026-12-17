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
        let labels = Mirror(reflecting: StepList(current: .check, version: "1.0.0")).children.compactMap(\.label)
        XCTAssertEqual(labels, ["current", "version"], "a closure or model here would let a step be clicked")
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
    func testDefaultTextHasNoDeveloperJargonAndNoStickOrDisk() {
        let banned = ["hwdb", "compat", "json", "exit code", "kext", "qemu", "anathema-core", "stick", "disk"]
        var lines = [Texts.welcomeBody, Texts.buildCancelled, Texts.writeNotice, Texts.adminNeeded, Texts.eraseNotice,
                     Texts.eraseTick, Texts.waitingAdminBody, Texts.keepWritingBody, Texts.noDrives, Texts.drivesHidden]
        lines += Texts.beforeItems + Texts.limitationsFallback
        lines += Texts.nextSteps(storageUnsupported: false).filter { !$0.contains("AHCI") }
        for (_, f) in FailureMessages.table { lines += [f.message, f.todo] }
        for l in lines { for w in banned { XCTAssertFalse(l.lowercased().contains(w), "\(w) in: \(l)") } }
    }
}

final class ArtTests: XCTestCase {
    private func shared(_ name: String) -> Data? {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try? Data(contentsOf: root.appendingPathComponent("apps/shared/art/\(name).json"))
    }

    func testBundledGridsAreTheSharedJSON() throws {
        for (name, grid) in [("mark", Art.mark), ("welcome", Art.welcome)] {
            let data = try XCTUnwrap(shared(name), "apps/shared/art/\(name).json")
            let expected = try XCTUnwrap(PixelGrid.parse(data))
            XCTAssertEqual(grid.width, expected.width, name)
            XCTAssertEqual(grid.height, expected.height, name)
            XCTAssertEqual(grid.rows, expected.rows, name)
            XCTAssertEqual(grid.palette, expected.palette, name)
        }
        XCTAssertEqual(Art.mark.width, 13)
        XCTAssertEqual(Art.welcome.width, 64)
        XCTAssertEqual(Art.welcome.height, 56)
    }

    func testCellsAreWholeDevicePixels() {
        XCTAssertEqual(PixelArt.cellPixels(pointsPerCell: 2, scale: 1), 2)
        XCTAssertEqual(PixelArt.cellPixels(pointsPerCell: 2, scale: 1.25), 3, "125 percent is 3, not 2.5")
        XCTAssertEqual(PixelArt.cellPixels(pointsPerCell: 2, scale: 2), 4)
        XCTAssertEqual(PixelArt.cellPixels(pointsPerCell: 2, scale: 3), 6)
        XCTAssertEqual(PixelArt.cellPixels(pointsPerCell: 1, scale: 0.25), 1)
    }

    func testBitmapMatchesTheGridCellForCell() throws {
        let cg = try XCTUnwrap(Art.mark.bitmap(cell: 4))
        XCTAssertEqual(cg.width, 52)
        XCTAssertEqual(cg.height, 52)
        // Cell (11, 0) is red `R` in mark.json: row 0 is "...........RR".
        let data = try XCTUnwrap(cg.dataProvider?.data as Data?)
        let i = (0 * 52 + 11 * 4) * 4
        XCTAssertEqual([data[i], data[i + 1], data[i + 2], data[i + 3]], [0xD7, 0x19, 0x1F, 0xFF])
        XCTAssertEqual(data[3], 0, "cell (0, 0) is transparent")
    }
}

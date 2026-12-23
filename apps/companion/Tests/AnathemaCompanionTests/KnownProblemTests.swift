import XCTest
import AppKit
import AnathemaKit
@testable import AnathemaCompanion

@MainActor
final class KnownProblemTests: XCTestCase {
    func testTheListLoadsAndIsWrittenForPeople() {
        let all = KnownProblem.load()
        XCTAssertGreaterThan(all.count, 8)
        XCTAssertEqual(Set(all.map(\.id)).count, all.count)
        for p in all {
            XCTAssertFalse(p.text.isEmpty, p.id)
            for line in p.text + [p.title, p.action?.label ?? ""] {
                for mark in ["\u{2014}", "\u{2013}", ";"] { XCTAssertFalse(line.contains(mark), "\(p.id): \(line)") }
            }
            switch p.action?.kind {
            case .page: XCTAssertNotNil(Pane.all.first { $0.id == p.action?.target }, "\(p.id) points to a page that is there")
            case .settings: XCTAssertTrue(p.action!.target.hasPrefix("x-apple.systempreferences:"), p.id)
            case .link: XCTAssertTrue(p.action!.target.hasPrefix("https://"), p.id)
            default: break
            }
        }
    }

    func testTheTimeZoneButtonCopiesOnlyACommandForARealZone() {
        XCTAssertNil(Terminal.timeZoneCommand("Europe/Berlin; rm -rf /"))
        let model = CompanionBuild.make(mock: .current, defaults: UserDefaults(suiteName: "t-\(UUID())")!)
        var opened = 0
        model.openTerminal = { opened += 1; return true }
        let board = NSPasteboard.withUniqueName()
        model.timeZone = "Europe/Berlin"
        model.openTimeZoneTerminal(pasteboard: board)
        XCTAssertEqual(board.string(forType: .string), "sudo systemsetup -settimezone Europe/Berlin")
        XCTAssertEqual(opened, 1)
        model.timeZone = "nowhere"
        model.openTimeZoneTerminal(pasteboard: board)
        XCTAssertEqual(opened, 1)
    }
}

import XCTest
@testable import AnathemaKit

final class EventParserTests: XCTestCase {
    func testStepAndProgress() {
        XCTAssertEqual(EventParser.parse(line: #"{"event":"step","id":"download","title":"Downloading"}"#),
                       .step(id: "download", title: "Downloading"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"progress","done":5,"total":10,"unit":"bytes"}"#),
                       .progress(done: 5, total: 10, unit: "bytes"))
    }

    func testErrorLogWarnDone() {
        XCTAssertEqual(EventParser.parse(line: #"{"event":"error","code":"space","text":"t","hint":"h"}"#),
                       .error(code: "space", text: "t", hint: "h"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"log","level":"info","text":"x"}"#), .log(level: "info", text: "x"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"warn","text":"w"}"#), .warn(text: "w"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"done"}"#), .done)
    }

    func testCheckAndLimitation() {
        let e = EventParser.parse(line: #"{"event":"check","item":"cpu","name":"X","status":"partial","detail":"d"}"#)
        XCTAssertEqual(e, .check(CheckResult(item: "cpu", name: "X", status: .partial, detail: "d")))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"limitation","text":"No GPU"}"#), .limitation(text: "No GPU"))
    }

    func testDisk() {
        let line = #"{"event":"disk","id":"disk4","model":"SanDisk","size":61530439680,"bus":"usb","removable":true,"system":false,"partitions":[{"id":"disk4s1","size":5}],"volumes":["/Volumes/A"]}"#
        guard case .disk(let d) = EventParser.parse(line: line) else { return XCTFail() }
        XCTAssertEqual(d.id, "disk4")
        XCTAssertEqual(d.size, 61_530_439_680)
        XCTAssertTrue(d.removable)
        XCTAssertFalse(d.system)
        XCTAssertEqual(d.partitions, [.init(id: "disk4s1", size: 5)])
        XCTAssertEqual(d.volumes, ["/Volumes/A"])
    }

    func testLicenseFetchedBuiltReportNext() {
        XCTAssertEqual(EventParser.parse(line: #"{"event":"license","sha256":"ab","text":"T"}"#), .license(sha256: "ab", text: "T"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"fetched","path":"/p","build":"b"}"#), .fetched(path: "/p", build: "b"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"built","out":"/o","user":"u"}"#), .built(out: "/o", user: "u"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"report","path":"/z","files":["a","b"]}"#), .report(path: "/z", files: ["a", "b"]))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"next","steps":["one","two"]}"#), .next(steps: ["one", "two"]))
    }

    func testIgnoresUnknownEventsFieldsAndJunk() {
        XCTAssertNil(EventParser.parse(line: #"{"event":"telemetry","x":1}"#))
        XCTAssertNil(EventParser.parse(line: "plain text from a tool"))
        XCTAssertNil(EventParser.parse(line: ""))
        XCTAssertNil(EventParser.parse(line: "{not json"))
        XCTAssertNil(EventParser.parse(line: #"{"noevent":1}"#))
        XCTAssertNil(EventParser.parse(line: #"{"event":"step","id":"x"}"#))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"done","extra":[1,2],"more":{"a":1}}"#), .done)
    }

    func testUnknownStatusBecomesUnknown() {
        let e = EventParser.parse(line: #"{"event":"check","item":"gpu","name":"n","status":"great","detail":""}"#)
        XCTAssertEqual(e, .check(CheckResult(item: "gpu", name: "n", status: .unknown, detail: "")))
    }
}

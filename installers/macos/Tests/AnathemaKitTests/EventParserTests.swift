import XCTest
@testable import AnathemaKit

final class EventParserTests: XCTestCase {
    func testStepAndProgress() {
        XCTAssertEqual(EventParser.parse(line: #"{"event":"step","id":"download","title":"x"}"#), .step(id: "download", title: "x"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"progress","done":5,"total":10,"unit":"bytes"}"#),
                       .progress(done: 5, total: 10, unit: "bytes"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"progress","done":5,"total":0,"unit":"bytes"}"#),
                       .progress(done: 5, total: 0, unit: "bytes"))
    }

    func testDiskKeepsOkAndWhy() {
        let line = #"{"event":"disk","id":"disk4","model":"Cruzer","size":16000000000,"bus":"usb","removable":true,"system":false,"ok":true,"serial":"SN0C41","identity":"aa","confirm":"Cruzer 0C41","volumes":["/Volumes/A"],"partitions":[{"id":"disk4s1","size":5}]}"#
        guard case .disk(let d)? = EventParser.parse(line: line) else { return XCTFail("not a disk") }
        XCTAssertEqual(d.id, "disk4")
        XCTAssertTrue(d.ok)
        XCTAssertEqual(d.volumes, ["/Volumes/A"])
        XCTAssertEqual(d.partitionCount, 1)
        XCTAssertEqual([d.serial, d.identity, d.confirm], ["SN0C41", "aa", "Cruzer 0C41"])
        let bad = #"{"event":"disk","id":"disk0","model":"Apple SSD","size":500000000000,"ok":false,"reason":"internal-disk","why":"Inside this computer."}"#
        guard case .disk(let b)? = EventParser.parse(line: bad) else { return XCTFail("not a disk") }
        XCTAssertFalse(b.ok)
        XCTAssertEqual(b.why, "Inside this computer.")
    }

    func testDiskWithoutOkIsNotOk() {
        guard case .disk(let d)? = EventParser.parse(line: #"{"event":"disk","id":"disk9","size":1}"#) else { return XCTFail("not a disk") }
        XCTAssertFalse(d.ok)
    }

    func testFetchedNextErrorDone() {
        XCTAssertEqual(EventParser.parse(line: #"{"event":"fetched","path":"/p","sha256":"ab","version":"0.0.1"}"#),
                       .fetched(path: "/p", sha256: "ab", version: "0.0.1"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"next","steps":["a","b"]}"#), .next(steps: ["a", "b"]))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"error","code":"disk-gone","text":"t","hint":"h"}"#),
                       .error(code: "disk-gone", text: "t", hint: "h"))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"done"}"#), .done)
    }

    func testUnknownThingsAreIgnored() {
        XCTAssertNil(EventParser.parse(line: "not json"))
        XCTAssertNil(EventParser.parse(line: ""))
        XCTAssertNil(EventParser.parse(line: #"{"event":"brand-new","x":1}"#))
        XCTAssertNil(EventParser.parse(line: #"{"event":"step","id":"x"}"#))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"done","extra":[1,2]}"#), .done)
    }

    func testLineSplitterJoinsPartialLines() {
        var s = LineSplitter()
        XCTAssertEqual(s.feed(Data("ab".utf8)), [])
        XCTAssertEqual(s.feed(Data("c\nde".utf8)), ["abc"])
        XCTAssertEqual(s.feed(Data("f\n\n".utf8)), ["def", ""])
        XCTAssertNil(s.rest())
    }
}

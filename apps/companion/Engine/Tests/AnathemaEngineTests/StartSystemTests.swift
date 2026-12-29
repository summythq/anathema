import AnathemaKit
import Foundation
import Testing
@testable import AnathemaEngine

@Suite struct StartSystemTests {
    private func folder() throws -> HelperPaths {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("start-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root.appendingPathComponent("requests"), withIntermediateDirectories: true)
        return HelperPaths(requests: root.appendingPathComponent("requests"), status: root.appendingPathComponent("status.json"),
                           installJSON: root.appendingPathComponent("install.json"), preinstalledDaemon: root.appendingPathComponent("daemon"))
    }
    private func publish(_ text: String, _ paths: HelperPaths) throws {
        try Data(text.utf8).write(to: paths.status.deletingLastPathComponent().appendingPathComponent("start.json"))
    }

    @Test func nothingIsOfferedUnlessTheHelperSaysSo() throws {
        let paths = try folder()
        let start = PCStart(channel: HelperChannel(paths: paths))
        #expect(start.read() == nil)
        try publish(#"{"available":false}"#, paths)
        #expect(start.read() == nil)
        try publish(#"{"available":true,"other":"Windows on a drive","starts":"other","want":null,"once":false,"refused":false}"#, paths)
        #expect(start.read() == StartSystem(other: "Windows on a drive", starts: .other))
        #expect(start.read()?.name == "Windows")
    }

    @Test func theHelpersAnswerToThisRequestIsWaitedFor() async throws {
        let paths = try folder()
        let requests = paths.requests
        let asked = HelperChannel(paths: paths, sleep: { _ in
            guard let file = try? FileManager.default.contentsOfDirectory(atPath: requests.path).first(where: { $0.hasSuffix(".json") }),
                  let body = try? String(contentsOf: requests.appendingPathComponent(file), encoding: .utf8) else { return }
            let ok = body == #"{"action":"start-choose","choice":"macos"}"#
            try? Data(#"{"answer":{"id":"\#(file)","ok":\#(ok),"message":"no"}}"#.utf8)
                .write(to: paths.status.deletingLastPathComponent().appendingPathComponent("start.json"))
            try? FileManager.default.removeItem(at: requests.appendingPathComponent(file))
        })
        #expect(await PCStart(channel: asked).choose(.macos) == nil)
        #expect(await PCStart(channel: asked).once() == "no")
    }

    @Test func aRequestNobodyTakesIsTakenBack() async throws {
        let paths = try folder()
        let silent = HelperChannel(paths: paths, sleep: { _ in })
        #expect(await PCStart(channel: silent).once() == PCStart.noAnswer)
        #expect(try FileManager.default.contentsOfDirectory(atPath: paths.requests.path).isEmpty)
    }
}

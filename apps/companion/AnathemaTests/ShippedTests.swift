import AnathemaEngine
import Foundation
import Testing

/// No button without something behind it, and nothing search can find that the PC's page doesn't have.
@Suite struct ShippedTests {
    private func pc(_ change: (inout PCReading) -> Void = { _ in }) -> PCModel {
        let model = PCModel(source: RealSource(defaults: UserDefaults(suiteName: "shipped-\(UUID().uuidString)")!))
        var reading = PCReading()
        reading.otherSystems = ["Windows"]
        reading.system = "0.1.3"
        change(&reading)
        model.facts = RealSource.facts(from: reading, appVersion: "0.1.3")
        return model
    }

    @Test func searchListsOnlyUpdatesForWhatIsThere() {
        let model = pc()
        let listed = model.things(on: .updates)
        #expect(!listed.contains("Update the start menu") && !listed.contains("Update drivers") && !listed.contains("Go back to how it was"))
        model.facts.earlier = "0.1.2"
        #expect(model.things(on: .updates).contains("Go back to how it was"))
    }

    @Test func openAtLoginWorksWithoutASignatureAppleAccepts() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "agents-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let login = LoginItem(agent: folder.appending(path: "net.summyt.anathema.open.plist"),
                              register: { throw CocoaError(.fileWriteUnknown) }, unregister: { throw CocoaError(.fileWriteUnknown) },
                              registered: { false })
        #expect(!login.on)
        try login.set(true)
        #expect(login.on)
        let plist = try #require(NSDictionary(contentsOf: login.agent))
        #expect(plist["RunAtLoad"] as? Bool == true)
        #expect(plist["ProgramArguments"] as? [String] == ["/usr/bin/open", "-g", "/Applications/Anathema.app", "--args", "--at-login"])
        try login.set(false)
        #expect(!login.on && !FileManager.default.fileExists(atPath: login.agent.path))
    }
}

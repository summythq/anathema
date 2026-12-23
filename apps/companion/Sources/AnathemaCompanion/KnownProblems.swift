import AppKit
import Foundation

/// One entry of Resources/known-problems.json: the same facts as the release notes' known issues.
struct KnownProblem: Decodable, Equatable, Identifiable, Sendable {
    struct Action: Decodable, Equatable, Sendable {
        enum Kind: String, Decodable, Sendable { case timezone, settings, page, link }
        var kind: Kind
        var label: String
        var target: String
    }

    var id: String
    var title: String
    var text: [String]
    var action: Action?

    static var file: URL? {
        #if SWIFT_PACKAGE
        return Bundle.module.url(forResource: "known-problems", withExtension: "json")
        #else
        return Bundle.main.url(forResource: "known-problems", withExtension: "json")
        #endif
    }

    static func load(_ url: URL? = file) -> [KnownProblem] {
        guard let url, let data = try? Data(contentsOf: url) else { return [] }
        return (try? JSONDecoder().decode([KnownProblem].self, from: data)) ?? []
    }
}

enum Terminal {
    /// The command for a zone, or nil for a name that is not a time zone (it goes into a shell).
    static func timeZoneCommand(_ zone: String) -> String? {
        TimeZone.knownTimeZoneIdentifiers.contains(zone) ? "sudo systemsetup -settimezone \(zone)" : nil
    }

    /// AppKit: opens the Terminal app. Nothing is typed or run for the person.
    @MainActor static func open() -> Bool {
        guard let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.Terminal") else { return false }
        NSWorkspace.shared.openApplication(at: app, configuration: .init())
        return true
    }
}

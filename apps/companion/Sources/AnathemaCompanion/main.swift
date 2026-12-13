import AppKit
import AnathemaUI

let arguments = CommandLine.arguments
/// --mock and --mock-update=none|available|fail. Mock mode never touches the network.
var mockVariant: MockUpdateVariant?
if arguments.contains("--mock") { mockVariant = .available }
for a in arguments where a.hasPrefix("--mock-update=") {
    mockVariant = MockUpdateVariant(rawValue: String(a.dropFirst("--mock-update=".count))) ?? .available
}
var snapshotDir: String?
if let i = arguments.firstIndex(of: "--snapshots"), i + 1 < arguments.count { snapshotDir = arguments[i + 1] }

AppFonts.register()

if snapshotDir != nil && mockVariant == nil {
    FileHandle.standardError.write(Data("--snapshots only works together with --mock\n".utf8))
    exit(2)
}

MainActor.assumeIsolated {
    if let dir = snapshotDir {
        _ = NSApplication.shared
        Snapshots.renderAll(to: dir)
        exit(0)
    }
    AppContext.model = CompanionBuild.make(mock: mockVariant)
}

if snapshotDir == nil { CompanionApp.main() }

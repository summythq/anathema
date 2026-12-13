import AppKit
import AnathemaKit

let arguments = CommandLine.arguments
let useMock = arguments.contains("--mock")
var snapshotDir: String?
if let i = arguments.firstIndex(of: "--snapshots"), i + 1 < arguments.count { snapshotDir = arguments[i + 1] }

AppFonts.register()

if snapshotDir != nil && !useMock {
    FileHandle.standardError.write(Data("--snapshots only works together with --mock\n".utf8))
    exit(2)
}

MainActor.assumeIsolated {
    if let dir = snapshotDir {
        _ = NSApplication.shared
        Snapshots.renderAll(to: dir)
        exit(0)
    }

    let backend: CoreBackend
    var compat = CompatProvider()
    var limits = LimitsProvider()
    var host: HostCPU = SysctlHostCPU()
    if useMock {
        backend = MockCore.fromEnvironment()
        // The mock touches nothing: no network either.
        host = MockData.hostCPU
        compat = CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil)
        limits = LimitsProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil)
    } else if let location = CoreLocator.locate() {
        backend = CoreRunner(location: location)
    } else {
        backend = MissingCoreBackend()
    }
    AppContext.model = InstallerModel(backend: backend, compatProvider: compat, limitsProvider: limits, host: host)
}

AnathemaApp.main()

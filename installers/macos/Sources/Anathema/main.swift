import AppKit
import AnathemaKit
import AnathemaUI

let arguments = CommandLine.arguments
let useMock = arguments.contains("--mock")
let mockUpdate: MockUpdateMode? = arguments.contains("--mock-update=fail") ? .fail : (arguments.contains("--mock-update") ? .succeed : nil)
var snapshotDir: String?
if let i = arguments.firstIndex(of: "--snapshots"), i + 1 < arguments.count { snapshotDir = arguments[i + 1] }

AppFonts.register()
// Light only, so text fields, scrollbars, sheets and alerts stay light in Dark Mode (DESIGN.md 9.5).
NSApplication.shared.appearance = NSAppearance(named: .aqua)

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
    let version = AppVersion.current
    let checker: UpdateChecker?
    if mockUpdate != nil {
        checker = MockUpdate.checker()
    } else if useMock {
        checker = nil
    } else if let version, SemVer(version) != nil {
        checker = UpdateChecker(appVersion: version, bundle: BundleInfo.load(from: AppVersion.bundleJSON, fallbackInstaller: version))
    } else {
        checker = nil
    }
    AppContext.model = InstallerModel(backend: backend, compatProvider: compat, limitsProvider: limits, host: host,
                                      updateChecker: checker, mockUpdate: mockUpdate,
                                      appVersionLabel: mockUpdate != nil ? MockUpdate.appVersion : (version ?? "dev"))
}

AnathemaApp.main()

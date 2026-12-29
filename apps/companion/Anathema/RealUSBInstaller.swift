import AnathemaEngine
import AnathemaKit

// The USB Installer page on this PC. The engine does the work, through the helper in the app.

extension RealSource {
    func usbDrives() async -> [USBDrive] {
        guard let usb else { return [] }
        let found = await usb.drives()
        usbListFailed = found == nil
        usbSeen = found ?? []
        return usbSeen.map(Self.shown)
    }

    static func shown(_ drive: Drive) -> USBDrive {
        let volumes = Safety.volumeNames(drive)
        // the identity is another one each time a drive is plugged in, so a swapped drive is not the one that was picked
        var shown = USBDrive(Safety.name(for: drive), bytes: Int64(drive.size),
                             holds: !volumes.isEmpty ? volumes.formatted(.list(type: .and)) : drive.partitionCount == 0 ? "nothing we can read" : "files we can't name",
                             id: "\(drive.id) \(drive.identity)", keepCase: true)
        if !drive.ok { shown.problem = drive.why }
        return shown
    }

    func performInstaller(_ action: PCAction, on model: PCModel) {
        guard let usb else { return }
        switch action {
        case .openInstaller:
            model.facts.administrator = Self.isAdministrator
            Task { await offerInstaller(from: usb, on: model) }
        case .makeInstaller(let drive, let version): makeInstaller(onto: drive, version: version, with: usb, on: model)
        case .stopInstaller: usb.stop()
        case .newInstaller: (model.flashStep, model.installerProblem) = (.choosing, nil)
        default: break
        }
    }

    private func offerInstaller(from usb: PCUSBInstaller, on model: PCModel) async {
        guard model.flashStep == .choosing else { return }
        // what stopped the last drive stays on the page
        if model.installerVersions.isEmpty { model.installerProblem = nil }
        switch await usb.offer() {
        case .success(let offer):
            usbOffer = offer
            model.facts.installerVersions = [offer.version]
        case .failure(let trouble):
            usbOffer = nil
            model.facts.installerVersions = []
            model.installerProblem = trouble.text
        }
    }

    private func makeInstaller(onto drive: USBDrive, version: String, with usb: PCUSBInstaller, on model: PCModel) {
        guard model.flashStep == .choosing, let offer = usbOffer, offer.version == version,
              let seen = usbSeen.first(where: { Self.shown($0).id == drive.id }) else { return }
        (model.installerTarget, model.installerVersion, model.installerProblem) = (drive, version, nil)
        model.flashStep = .working(0)
        Task {
            let outcome = await usb.make(offer, on: seen) { model.flashStep = .working($0) }
            if case .failed(let why) = outcome { model.installerProblem = why }
            model.flashStep = outcome == .done ? .done : .choosing
        }
    }
}

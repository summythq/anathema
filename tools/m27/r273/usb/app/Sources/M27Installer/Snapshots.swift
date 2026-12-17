import AppKit
import SwiftUI
import AnathemaUI
import M27InstallerKit

/// `M27Installer --snapshots DIR`: every screen as 2x PNGs for review, at 982x704 and 760x560. The disks are made up
/// and nothing is run.
@MainActor
enum Snapshots {
    static let targets = [
        Target(id: "disk0", model: "Samsung SSD 990 PRO", size: 1_000_204_886_016, sizeText: "1 TB", kind: "internal",
               contents: "disk0s1 Startup \"ESP\"; disk0s2 Microsoft Basic Data \"Windows\"", erases: "ESP, Windows"),
        Target(id: "disk0s4", model: "Samsung SSD 990 PRO \u{2014} partition anathema", size: 250_000_000_000, sizeText: "250 GB",
               kind: "internal partition",
               contents: "Erases disk0s4 Mac \"anathema\" and the startup partition before it (disk0s3, 536.9 MB)",
               erases: "anathema", esp: "disk0s3, 536.9 MB", isPartition: true),
    ]
    static let script = "m27inst: target disk0 mode=disk dry-run=0\nm27inst: erasing now\nm27inst: + /usr/sbin/diskutil eraseDisk\n"
        + "m27inst: copy size: 24576 MiB (approximate, for the progress bar)\nm27inst: ... copying, 9216 MiB used on target\n"

    static func model(_ setup: (Model) -> Void = { _ in }) -> Model {
        let m = Model(dry: false, diskutil: { _ in nil })
        m.accepted = true
        m.targets = targets
        m.status = "\(targets.count) targets found (disks and partitions). Select one."
        setup(m)
        return m
    }

    static func renderAll(to dir: String) -> Bool {
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        func running(_ m: Model) {
            m.select("disk0")
            m.log = script
            m.logVisible = true
            m.barVisible = true
            m.confirmEnabled = false
        }
        let cases: [(String, Model)] = [
            ("01-warnings", model { $0.accepted = false }),
            ("01-warnings-tick-dialog", model { $0.accepted = false; $0.question = .tickEveryBox }),
            ("02-choose", model()),
            ("02-choose-disk", model { $0.select("disk0"); $0.typed = "disk0" }),
            ("02-choose-partition", model { $0.select("disk0s4") }),
            ("02-choose-empty", model { $0.targets = []; $0.status = "No suitable disk found. The installer needs an internal or external disk of at least 64 GB (the USB stick you booted from is never offered). Connect one and press Rescan."; $0.statusKind = .warning }),
            ("02-choose-changed", model { $0.status = "The disks changed. Nothing was erased. Choose the disk again."; $0.statusKind = .warning }),
            ("03-confirm-disk", model { $0.select("disk0"); $0.typed = "disk0"; $0.question = .erase(targets[0]) }),
            ("03-confirm-partition", model { $0.select("disk0s4"); $0.typed = "disk0s4"; $0.question = .erase(targets[1]) }),
            ("04-installing", model { running($0); $0.setStatus("Installing onto disk0 ... do not power off or remove the stick.", .progress); $0.pretendInstalling() }),
            ("04-copying", model { running($0); $0.pretendInstalling(); var c = CopyProgress(); $0.apply(c.read(script)) }),
            ("05-failed", model { $0.select("disk0"); $0.log = script + "exit 1, full log: /var/log/m27-install.log\n"; $0.detailsOffered = true; $0.status = "The installation didn't finish. " + Failure.what(erased: true); $0.statusKind = .failure }),
            ("05-failed-dialog", model { $0.select("disk0"); $0.detailsOffered = true; $0.status = "The installation didn't finish. " + Failure.what(erased: false); $0.statusKind = .failure; $0.question = .failed(Failure.what(erased: false)) }),
            ("06-done", model { $0.log = script + "m27inst: DONE\n"; $0.logVisible = true; $0.succeeded = true; $0.status = "Done. Restart now, and remove the stick when the screen goes dark. If the PC starts the stick again, pick the disk you installed onto in your firmware boot menu."; $0.statusKind = .success }),
        ]
        var ok = true
        for (suffix, size) in [("", CGSize(width: 982, height: 704)), ("-760x560", CGSize(width: 760, height: 560))] {
            for (name, m) in cases {
                ok = write(m, size: size, to: dir + "/" + name + suffix + ".png") && ok
            }
        }
        return ok
    }

    static func write(_ model: Model, size: CGSize, to path: String) -> Bool {
        // A sheet cannot be drawn by ImageRenderer, so the dialog is laid over the dimmed window by hand.
        let content = RootView(model: model).frame(width: size.width, height: size.height)
            .overlay { if let q = model.question { QuestionView(model: model, question: q) } }
            .environment(\.isSnapshot, true)
            .environment(\.displayScale, 2)
        let renderer = ImageRenderer(content: content)
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(size)
        guard let cg = renderer.cgImage,
              let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]),
              (try? png.write(to: URL(fileURLWithPath: path))) != nil else {
            FileHandle.standardError.write(Data("could not render \(path)\n".utf8))
            return false
        }
        print("wrote \(path)")
        return true
    }
}

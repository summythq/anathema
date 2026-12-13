import SwiftUI
import AnathemaKit
import AnathemaUI

/// Steps, the bar, a few log lines and warnings. Shared by the build and the write screens.
struct ActivityView: View {
    var activity: Activity
    var failed = false
    var barLabel: String
    var estimate: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title = activity.currentTitle {
                Text(title).sysText(15, bold: true)
            }
            if let fraction = activity.fraction {
                HardProgressBar(fraction: fraction, failed: failed, label: barLabel)
                if let text = [activity.progressText, estimate].compactMap({ $0 }).joined(separator: ", ") as String?, !text.isEmpty {
                    Text(text).sysText(13, color: Theme.ink3)
                }
            } else if activity.currentTitle != nil {
                HardProgressBar(fraction: 0, failed: failed, label: barLabel)
            }
            VStack(alignment: .leading, spacing: 3) {
                ForEach(activity.steps) { s in
                    HStack(spacing: 8) {
                        if s.done {
                            Rectangle().fill(Theme.ink).frame(width: 8, height: 8)
                        } else {
                            Rectangle().strokeBorder(Theme.ink, lineWidth: 2).frame(width: 8, height: 8)
                        }
                        Text(s.title).font(AppFonts.sys(13)).foregroundColor(s.done ? Theme.ink3 : Theme.ink)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityValue(s.done ? "done" : "in progress")
                }
            }
            if let warning = activity.warnings.last {
                HazardBox { Text(warning).voice(17, color: Theme.ink) }
            }
            if !activity.logs.isEmpty {
                DetailsDisclosure(lines: Array(activity.logs.suffix(8)))
            }
        }
    }
}

struct BuildView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.buildState {
            case .idle, .running:
                Text("Downloading macOS from Apple and building the stick. This takes a while and needs about 40 GB.").voice(19)
                Text("You can leave this running. Your Mac stays awake while it works.").voice(17, color: Theme.ink2)
            case .finished:
                Text("The stick is built. Next you choose where to write it.").voice(19)
            case .cancelled:
                HazardBox { Text(Texts.cancelledResumes).voice(19) }
                SysButton(title: "Resume", isDefault: true) { Task { await model.startBuild() } }
            case .failed(let failure):
                ErrorPanel(failure: failure, detailsOpen: model.openDetailsItem == "error") {
                    switch failure.action {
                    case .tryAgain: Task { await model.startBuild() }
                    case .goBack, .chooseAnotherStick: model.back()
                    }
                }
            default:
                EmptyView()
            }
            ActivityView(activity: model.buildActivity, failed: isFailed, barLabel: "Download and build progress",
                         estimate: model.buildState == .running ? model.buildEstimate : nil)
            Spacer(minLength: 0)
        }
    }

    private var isFailed: Bool {
        if case .failed = model.buildState { return true }
        return false
    }
}

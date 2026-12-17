import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

/// The step title as a state line, the bar, the progress line, the checklist and Details (DESIGN.md 5.7).
struct ActivityView: View {
    var activity: Activity
    var failed = false
    var finished = false
    /// Cancelled: what was reached stays, the time estimate goes.
    var stopped = false
    var barLabel: String
    var estimate: String?
    /// Replaces the first state line, for example `Installer ready  /  30.3 GB`.
    var stateLine: String?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var lastAnnounced = -1

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(stateLine ?? activity.currentTitle ?? Texts.gettingReady).voice(.state)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 8) {
                HardProgressBar(fraction: finished ? 1 : activity.fraction, failed: failed, label: barLabel)
                    .frame(maxWidth: 640)
                if let line = progressLine {
                    Text(line).sys(.label, color: Theme.muted)
                }
            }
            if !activity.steps.isEmpty { checklist }
            if hasDetails {
                DetailsDisclosure(lines: detailLines, count: activity.warnings.count + activity.logs.count)
            }
        }
        .onChange(of: percentBucket) { _, now in announce(now) }
        .onChange(of: activity.steps.count) { announceStep() }
    }

    private var checklist: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(activity.steps) { s in
                HStack(spacing: 8) {
                    if s.done {
                        Rectangle().fill(Theme.ink).frame(width: 8, height: 8)
                    } else {
                        Rectangle().strokeBorder(Theme.ink, lineWidth: 2).frame(width: 8, height: 8)
                    }
                    Text(s.title).sys(.label, color: s.done ? Theme.muted : Theme.ink)
                }
                .accessibilityElement(children: .combine)
                .accessibilityValue(s.done ? "done" : failed || stopped ? "stopped" : "in progress")
            }
        }
    }

    /// `{done} of {total}  /  {percent}%  /  about {n} minutes left`, dropping what is unknown.
    private var progressLine: String? {
        if finished { return nil }
        guard let f = activity.fraction else {
            return activity.currentTitle != nil && reduceMotion ? Texts.working : nil
        }
        var parts: [String] = []
        if let t = activity.progressText { parts.append(t) }
        parts.append("\(Int((f * 100).rounded()))%")
        if failed || stopped { return parts.joined(separator: Texts.separator) }
        parts.append(estimate ?? Texts.estimating)
        return parts.joined(separator: Texts.separator)
    }

    private var hasDetails: Bool { !activity.logs.isEmpty || !activity.warnings.isEmpty }

    /// Raw core `log` and `warn` text is never body text. It is only ever in here.
    private var detailLines: [String] { activity.warnings + Array(activity.logs.suffix(40)) }

    private var percentBucket: Int { Int(((activity.fraction ?? 0) * 100) / 10) }

    /// The bar announces its value at most every 10 percent, plus on every step change.
    private func announce(_ bucket: Int) {
        guard bucket != lastAnnounced, activity.fraction != nil else { return }
        lastAnnounced = bucket
        post("\(bucket * 10) percent")
    }

    private func announceStep() {
        lastAnnounced = -1
        if let t = activity.currentTitle { post(t) }
    }

    private func post(_ text: String) {
        guard let window = NSApp.mainWindow else { return }
        NSAccessibility.post(element: window, notification: .announcementRequested,
                             userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.low.rawValue])
    }
}

struct BuildView: View {
    var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.buildState {
            case .failed(let failure):
                ErrorPanel(failure: failure, detailsOpen: model.openDetailsItem == "error") {
                    switch failure.action {
                    case .tryAgain: Task { await model.startBuild() }
                    case .goBack, .chooseAnotherStick, .confirmAgain: model.back()
                    }
                }
                ActivityView(activity: model.buildActivity, failed: true, barLabel: "Download and build progress")
            case .cancelled:
                Notice(Texts.buildCancelled, kind: .note)
                ActivityView(activity: model.buildActivity, stopped: true, barLabel: "Download and build progress")
            case .finished:
                ActivityView(activity: model.buildActivity, finished: true, barLabel: "Download and build progress",
                             stateLine: Texts.installerReady(size: model.installerBytes.map(Safety.formatSize)))
                Text(Texts.buildNext).voice(.body, color: Theme.ink2).frame(maxWidth: 640, alignment: .leading)
            default:
                ActivityView(activity: model.buildActivity, barLabel: "Download and build progress", estimate: model.buildEstimate)
                Text(Texts.buildKeepAwake).voice(.body, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
                Text(Texts.buildBigDownload).voice(.small, color: Theme.muted)
            }
        }
    }
}

import AppKit
import Foundation
import AnathemaKit

enum Links {
    static let discord = URL(string: "https://discord.gg/ZSQxYC8RT7")!
    static let github = URL(string: "https://github.com/summythq/anathema")!
    static let releaseNotes = URL(string: "https://github.com/summythq/anathema/releases")!
    static let faq = URL(string: "https://github.com/summythq/anathema/blob/main/FAQ.md")!
    static let site = URL(string: "https://anathema.summyt.net")!

    static let all: [(title: String, detail: String, url: URL)] = [
        ("Discord", "Chat with other people running Anathema.", discord),
        ("Website", "News, guides and downloads.", site),
        ("GitHub", "The project and where to report problems.", github),
        ("Release notes", "What changed in each version.", releaseNotes),
        ("FAQ", "Answers to common questions.", faq),
    ]
}

/// The text of the dashboard, for issues and for hardware.txt.
enum Summary {
    static func hardware(info: SystemInfo, appVersion: String, rows: [CheckRow]) -> String {
        // the installed system, not the app: they are different things with their own versions
        let system = info.install.map { InstallInfo.shown($0.system) } ?? "version not known"
        let build = info.install?.build.flatMap { $0.isEmpty ? nil : $0 } ?? "not known"
        var lines = ["Anathema \(system), \(info.header)",
                     "App \(appVersion), build \(build)",
                     "Loader \(info.loader), drivers \(info.drivers), core files \(info.core)", ""]
        for r in rows {
            let note = r.detail.isEmpty ? "" : " (\(r.detail))"
            lines.append("\(Texts.partTitle(r.item)): \(r.displayName), \(r.verdict.spokenLabel)\(note)")
            for t in r.technical { lines.append("    \(t)") }
        }
        return lines.joined(separator: "\n") + "\n"
    }
}

enum IssueURLs {
    static let repo = "https://github.com/summythq/anathema"

    /// A prefilled new issue in summythq/anathema. The user reads and edits it in the browser.
    static func problem(appVersion: String, info: SystemInfo, rows: [CheckRow]) -> URL {
        let body = """
        **What happened?**


        **What did you expect?**


        **About this Mac** (you can delete anything you do not want to share)

        ```
        \(Summary.hardware(info: info, appVersion: appVersion, rows: rows))```
        """
        let s = "\(repo)/issues/new?title=\(Hwdb.urlEncode("Problem: "))&body=\(Hwdb.urlEncode(body))"
        return URL(string: s)!
    }

    /// The hardware report page of summythq/anathema-hwdb, parts filled in from the dashboard.
    static func hardware(info: SystemInfo, parts: [PartVerdict]) -> URL {
        URL(string: Hwdb.issueURL(repo: Hwdb.repoURL, machine: info.machine, parts: parts))!
    }
}

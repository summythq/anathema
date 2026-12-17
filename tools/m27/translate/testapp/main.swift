// A small AppKit app, built arm64 only, to prove the translation path end to end. It avoids
// SwiftUI on purpose. Progress goes to stderr as "rrtest:" lines.
import AppKit
import Greet

func say(_ s: String) {
    FileHandle.standardError.write(Data("rrtest: \(s)\n".utf8))
}

final class Delegate: NSObject, NSApplicationDelegate {
    var window: NSWindow!
    let counter = NSTextField(labelWithString: "")
    var ticks = 0

    func applicationDidFinishLaunching(_: Notification) {
        let greeter = Greeter()
        let g = greeter.greeting(for: "Anathema")
        say("launched, library says \(g.lines.count) lines, sorted \(greeter.sorted(["b10", "b9", "a"]))")

        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 440, height: 200),
                          styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        window.title = "RRTest"
        let labels = g.lines.map { NSTextField(labelWithString: $0) }
        labels.first?.font = .boldSystemFont(ofSize: 22)
        let button = NSButton(title: "Quit", target: NSApp, action: #selector(NSApplication.terminate(_:)))
        let stack = NSStackView(views: labels + [counter, button])
        stack.orientation = .vertical
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false
        window.contentView!.addSubview(stack)
        stack.centerXAnchor.constraint(equalTo: window.contentView!.centerXAnchor).isActive = true
        stack.centerYAnchor.constraint(equalTo: window.contentView!.centerYAnchor).isActive = true
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate()

        Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
            MainActor.assumeIsolated {
                self.ticks += 1
                self.counter.stringValue = "Running for \(self.ticks) s"
                if self.ticks % 10 == 0 { say("alive \(self.ticks)") }
            }
        }
        DispatchQueue.global().async {
            let sum = (1...100_000).reduce(0, +)
            DispatchQueue.main.async { say("background work \(sum == 5_000_050_000 ? "ok" : "wrong \(sum)")") }
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool { true }
}

let app = NSApplication.shared
let delegate = Delegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()

// Stand-in for an app's main executable while anathema-translated gets the app ready.
// Asks the daemon over its socket, shows progress if the answer isn't ready yet, then execs
// the translation with the original arguments. See docs/design/arm64-app-translation.md.

import AppKit
import Darwin

let socketPath = ProcessInfo.processInfo.environment["ANATHEMA_TRANSLATED_SOCKET"] ?? "/var/run/anathema-translated.sock"
let appName = Bundle.main.object(forInfoDictionaryKey: "CFBundleName") as? String ?? ProcessInfo.processInfo.processName
let ownPath = URL(fileURLWithPath: Bundle.main.executablePath ?? CommandLine.arguments[0]).resolvingSymlinksInPath().path

enum Status {
    case ready(String)
    case working(Int, Int)
    case failed
    case unknown
}

func ask() -> Status {
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    if fd < 0 { return .unknown }
    defer { close(fd) }
    var addr = sockaddr_un()
    addr.sun_family = sa_family_t(AF_UNIX)
    let bytes = Array(socketPath.utf8)
    if bytes.count >= MemoryLayout.size(ofValue: addr.sun_path) { return .unknown }
    withUnsafeMutableBytes(of: &addr.sun_path) { $0.copyBytes(from: bytes) }
    var limit = timeval(tv_sec: 2, tv_usec: 0)
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &limit, socklen_t(MemoryLayout<timeval>.size))
    let connected = withUnsafePointer(to: &addr) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
    }
    if connected != 0 { return .unknown }
    let request = Array("status \(ownPath)\n".utf8)
    if write(fd, request, request.count) != request.count { return .unknown }
    var reply = [UInt8]()
    var chunk = [UInt8](repeating: 0, count: 1024)
    while !reply.contains(10) {
        let n = read(fd, &chunk, chunk.count)
        if n <= 0 { break }
        reply += chunk[0..<n]
    }
    let line = String(decoding: reply, as: UTF8.self).trimmingCharacters(in: .newlines)
    if line.hasPrefix("ready ") { return .ready(String(line.dropFirst(6))) }
    if line == "failed" { return .failed }
    let parts = line.split(separator: " ")
    if parts.count == 3, parts[0] == "working", let done = Int(parts[1]), let total = Int(parts[2]) {
        return .working(done, total)
    }
    return .unknown
}

/// Replaces this process with the real program. Only returns if that isn't possible.
func launch(_ path: String) {
    if path == ownPath { return }
    var argv = CommandLine.arguments.map { strdup($0) }
    argv.append(nil)
    execv(path, argv)
    argv.forEach { free($0) }
}

final class Waiter: NSObject, NSApplicationDelegate {
    let bar = NSProgressIndicator()
    var window: NSWindow!
    var silent = 0

    func applicationDidFinishLaunching(_: Notification) {
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 380, height: 96),
                          styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = appName
        let label = NSTextField(labelWithString: "Getting \(appName) ready for this Mac")
        label.frame = NSRect(x: 20, y: 52, width: 340, height: 20)
        label.lineBreakMode = .byTruncatingMiddle
        bar.frame = NSRect(x: 20, y: 24, width: 340, height: 20)
        bar.isIndeterminate = true
        bar.startAnimation(nil)
        window.contentView?.addSubview(label)
        window.contentView?.addSubview(bar)
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate()
        Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { _ in
            MainActor.assumeIsolated { self.tick() }
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool { true }

    func tick() {
        switch ask() {
        case .ready(let path):
            launch(path)
            stop("\(appName) couldn’t be opened.")
        case .working(let done, let total):
            silent = 0
            bar.isIndeterminate = false
            bar.maxValue = Double(total)
            bar.doubleValue = Double(done)
        case .failed:
            stop("\(appName) couldn’t be made ready for this Mac.")
        case .unknown:
            silent += 1
            if silent == 20 { stop("\(appName) couldn’t be made ready for this Mac.") }
        }
    }

    func stop(_ message: String) {
        let alert = NSAlert()
        alert.messageText = message
        alert.runModal()
        NSApp.terminate(nil)
    }
}

if case .ready(let path) = ask() { launch(path) }
let app = NSApplication.shared
let waiter = Waiter()
app.delegate = waiter
app.setActivationPolicy(.regular)
app.run()

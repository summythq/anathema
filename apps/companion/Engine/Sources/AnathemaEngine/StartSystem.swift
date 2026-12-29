import AnathemaKit
import Foundation

// Which system starts. macOS can't change the firmware's settings, so the app asks the root helper, which writes the
// wish where Anathema's start menu reads it. The helper publishes what the PC does in start.json.

public struct StartSystem: Sendable, Equatable {
    public enum Choice: String, Sendable { case macos, other, ask }
    /// The other system as the installer named it.
    public var other: String
    /// What the PC does by itself now. Nil until the start menu has seen it.
    public var starts: Choice?
    /// Asked for, from the next restart on.
    public var want: Choice?
    /// The next restart goes to the other system.
    public var once: Bool
    /// The PC didn't keep what was asked for last.
    public var refused: Bool

    public init(other: String, starts: Choice? = nil, want: Choice? = nil, once: Bool = false, refused: Bool = false) {
        self.other = other; self.starts = starts; self.want = want; self.once = once; self.refused = refused
    }

    /// "Windows" of "Windows on 500 GB Samsung drive".
    public var name: String { other.range(of: " on ").map { String(other[..<$0.lowerBound]) } ?? other }
}

public struct PCStart: Sendable {
    var channel: HelperChannel

    public init(channel: HelperChannel = HelperChannel()) { self.channel = channel }

    static let noAnswer = "Anathema couldn't change this. Restart this PC and try again."

    private struct Published: Decodable {
        struct Answer: Decodable { let id: String; let ok: Bool; let message: String }
        var available: Bool?
        var other, starts, want: String?
        var once, refused: Bool?
        var answer: Answer?
    }

    private var published: Published? {
        let file = channel.paths.status.deletingLastPathComponent().appendingPathComponent("start.json")
        return (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Published.self, from: $0) }
    }

    /// Nil where the choice can't be changed from here.
    public func read() -> StartSystem? {
        guard let said = published, said.available == true, let other = said.other, !other.isEmpty else { return nil }
        return StartSystem(other: other, starts: said.starts.flatMap(StartSystem.Choice.init), want: said.want.flatMap(StartSystem.Choice.init),
                           once: said.once == true, refused: said.refused == true)
    }

    /// Starts this from the next restart on. Nil when the helper took it, else why not.
    public func choose(_ choice: StartSystem.Choice) async -> String? {
        await ask(HelperRequest(action: .startChoose, choice: choice.rawValue))
    }

    /// The other system, for the next restart only.
    public func once() async -> String? { await ask(HelperRequest(action: .startOnce)) }

    private func ask(_ request: HelperRequest) async -> String? {
        guard let file = try? channel.write(request).file else { return "Only an administrator can change this." }
        // launchd may let ten seconds pass between two starts of the helper
        for _ in 0..<Int(60 / HelperChannel.interval) {
            if let answer = published?.answer, answer.id == file.lastPathComponent { return answer.ok ? nil : answer.message }
            await channel.sleep(HelperChannel.interval)
        }
        // not taken up: it must not come true at some later time
        try? FileManager.default.removeItem(at: file)
        return Self.noAnswer
    }
}

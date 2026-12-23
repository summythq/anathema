import AppKit
import IOKit
import AnathemaKit

/// What the update helper last did (Updates/identity.json). It never holds a value.
struct IdentityResult: Decodable, Equatable, Sendable {
    var request: String
    var ok: Bool
    var on: Bool?
    /// The start of the PC during which it was changed.
    var session: String
}

/// What the loader did with the file when this PC started.
enum StartedWith: String, Sendable { case off, on, damaged }

/// Where the page gets its facts from and sends the identity to. Faked by tests and mock mode.
protocol IdentityStore: Sendable {
    func result() -> IdentityResult?
    func startedWith() -> StartedWith
    func session() -> String
    /// `nil` removes the identity. Returns the name the answer will carry.
    func send(_ identity: MacIdentity?) throws -> String
}

struct RealIdentityStore: IdentityStore {
    var paths: HelperPaths = .system

    func result() -> IdentityResult? {
        let file = paths.status.deletingLastPathComponent().appendingPathComponent("identity.json")
        return (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(IdentityResult.self, from: $0) }
    }

    func startedWith() -> StartedWith {
        let node = IORegistryEntryFromPath(kIOMainPortDefault, "IODeviceTree:/chosen")
        guard node != 0 else { return .off }
        defer { IOObjectRelease(node) }
        let data = IORegistryEntryCreateCFProperty(node, "anathema-identity" as CFString, nil, 0)?.takeRetainedValue() as? Data
        return data.flatMap { StartedWith(rawValue: String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)) } ?? .off
    }

    func session() -> String {
        var buf = [CChar](repeating: 0, count: 64)
        var size = buf.count
        guard sysctlbyname("kern.bootsessionuuid", &buf, &size, nil, 0) == 0 else { return "" }
        return String(decoding: buf.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    func send(_ identity: MacIdentity?) throws -> String {
        var request = HelperRequest(action: identity == nil ? .clearIdentity : .setIdentity)
        if let id = identity?.tidied {
            request.identity = Dictionary(uniqueKeysWithValues: MacIdentity.Field.allCases.map { ($0.rawValue, id[$0]) })
        }
        return try HelperChannel(paths: paths).write(request).file.lastPathComponent
    }
}

@Observable @MainActor
final class IdentityModel {
    enum State: Equatable {
        case off
        case entering
        /// Saved or removed, and the next start of the PC makes it so.
        case restartToUse, restartToRemove
        case active
        case damaged
    }

    var store: any IdentityStore
    var wait: @Sendable (TimeInterval) async -> Void = { try? await Task.sleep(for: .seconds($0)) }
    var timeout: TimeInterval = 30

    private(set) var state: State = .off
    var draft = MacIdentity()
    var understood = false
    /// Under the fields: what the pasted text was missing.
    private(set) var pasteProblem: String?
    private(set) var working = false
    /// Saving or removing did not work.
    private(set) var failure: String?
    var restartFailed = false

    init(store: any IdentityStore = RealIdentityStore()) { self.store = store }

    var canUse: Bool { draft.isComplete && understood && !working }

    static func state(result: IdentityResult?, started: StartedWith, session: String) -> State {
        if let r = result, let on = r.on, !session.isEmpty, r.session == session {
            if on { return .restartToUse }
            return started == .on ? .restartToRemove : .off
        }
        switch started {
        case .on: return .active
        case .damaged: return .damaged
        // saved before this start, and the PC did not use it
        case .off: return result?.on == true ? .damaged : .off
        }
    }

    func refresh() {
        guard state != .entering, !working else { return }
        state = Self.state(result: store.result(), started: store.startedWith(), session: store.session())
    }

    func enter() { failure = nil; state = .entering }

    func cancel() { forget(); state = .off; refresh() }

    /// The values stay in the app no longer than needed.
    private func forget() { draft = MacIdentity(); understood = false; pasteProblem = nil; failure = nil }

    func paste(_ text: String?) {
        guard let text, let found = MacIdentity.parse(text) else { pasteProblem = MacIdentity.nothingFound; return }
        draft = found
        pasteProblem = nil
    }

    /// One sentence under the fields.
    var problem: String? { pasteProblem ?? draft.problem }

    func edited() { pasteProblem = nil }

    func use(helper: (any UpdateHelper)?) async {
        guard canUse else { return }
        await send(draft, helper: helper)
    }

    func remove(helper: (any UpdateHelper)?) async { await send(nil, helper: helper) }

    private func send(_ identity: MacIdentity?, helper: (any UpdateHelper)?) async {
        guard !working else { return }
        working = true; failure = nil; restartFailed = false
        defer { working = false }
        switch helper?.prepare() {
        case .ready: break
        case .needsApproval:
            failure = "Allow Anathema in System Settings, under Login Items. Then try again."
            helper?.openApprovalSettings()
            return
        default:
            failure = "This copy of Anathema can't change how the PC starts. Install the latest update and try again."
            return
        }
        guard let name = try? store.send(identity) else {
            failure = "That didn't work, and nothing was changed. You need an administrator account to do this."
            return
        }
        var waited: TimeInterval = 0
        while waited < timeout {
            if let r = store.result(), r.request == name {
                guard r.ok else {
                    failure = identity == nil ? "The identity couldn't be removed. Try again." : "The identity couldn't be saved, and nothing was changed. Try again."
                    return
                }
                forget()
                state = Self.state(result: r, started: store.startedWith(), session: store.session())
                return
            }
            await wait(0.5)
            waited += 0.5
        }
        failure = "This takes longer than it should. Close Anathema, open it again and look at this page."
    }
}

/// For mock mode: remembers in memory, and says a new start is needed as the real one does.
final class MockIdentityStore: IdentityStore, @unchecked Sendable {
    private let lock = NSLock()
    private var last: IdentityResult?
    private let started: StartedWith

    init(started: StartedWith = .off, last: IdentityResult? = nil) { self.started = started; self.last = last }

    func result() -> IdentityResult? { lock.withLock { last } }
    func startedWith() -> StartedWith { started }
    func session() -> String { "mock" }
    func send(_ identity: MacIdentity?) throws -> String {
        lock.withLock { last = IdentityResult(request: "mock", ok: true, on: identity != nil, session: "mock") }
        return "mock"
    }
}

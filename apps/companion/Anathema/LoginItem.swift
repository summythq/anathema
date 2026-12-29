import AppKit
import ServiceManagement

/// Open at login. macOS' own way wants a signature that the translated app on a PC doesn't have, so when that is
/// refused a launch agent of this account does it.
struct LoginItem {
    var agent = URL.libraryDirectory.appending(path: "LaunchAgents/net.summyt.anathema.open.plist")
    var register: () throws -> Void = { try SMAppService.mainApp.register() }
    var unregister: () throws -> Void = { try SMAppService.mainApp.unregister() }
    var registered: () -> Bool = { SMAppService.mainApp.status == .enabled }

    var on: Bool { registered() || FileManager.default.fileExists(atPath: agent.path) }

    /// Only the installed copy changes what starts at login: not one run from somewhere else.
    static var installed: Bool { Bundle.main.bundlePath == "/Applications/Anathema.app" }

    /// Whether the login started the app: macOS says so with the event that opens it, the launch agent with a word.
    static func startedByLogin(_ arguments: [String], _ event: NSAppleEventDescriptor?) -> Bool {
        arguments.contains("--at-login")
            || event?.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue == OSType(keyAELaunchedAsLogInItem)
    }

    func set(_ on: Bool) throws {
        if on {
            do { try register() } catch { try writeAgent() }
        } else {
            if FileManager.default.fileExists(atPath: agent.path) { try FileManager.default.removeItem(at: agent) }
            if registered() { try unregister() }
        }
    }

    /// An agent from before has no word for the app to know the login by.
    func refreshAgent() {
        guard let old = NSDictionary(contentsOf: agent),
              (old["ProgramArguments"] as? [String])?.contains("--at-login") != true else { return }
        try? writeAgent()
    }

    private func writeAgent() throws {
        let plist: [String: Any] = ["Label": "net.summyt.anathema.open", "RunAtLoad": true,
                                    "ProgramArguments": ["/usr/bin/open", "-g", "/Applications/Anathema.app", "--args", "--at-login"]]
        try FileManager.default.createDirectory(at: agent.deletingLastPathComponent(), withIntermediateDirectories: true)
        try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0).write(to: agent, options: .atomic)
    }
}

/// Open at login goes with the menu bar icon, so that the icon is there after a restart. What the app turned on itself
/// it may turn off again; what a person chose stays as they chose it.
struct LoginChoice {
    var item = LoginItem()
    var defaults = UserDefaults.standard

    /// At every start, and when the icon's switch moves.
    func follow(icon: Bool) {
        if icon {
            // once: somebody who switches it off keeps it off
            guard !defaults.bool(forKey: "loginSetUp") else { return }
            if !item.on {
                do { try item.set(true) } catch { return }          // tried again at the next start
                defaults.set(true, forKey: "loginIsOurs")
            }
            defaults.set(true, forKey: "loginSetUp")
        } else if defaults.bool(forKey: "loginIsOurs") {
            // already off: the person did that, in System Settings, and it stays off when the icon comes back
            if item.on {
                do { try item.set(false) } catch { return }
                defaults.set(false, forKey: "loginSetUp")
            }
            defaults.set(false, forKey: "loginIsOurs")
        }
    }

    /// A person used the switch for it.
    func choose(_ on: Bool) throws {
        try item.set(on)
        defaults.set(false, forKey: "loginIsOurs")
        defaults.set(true, forKey: "loginSetUp")
    }
}

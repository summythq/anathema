import Foundation
import Testing

/// Open at login, with the menu bar icon's switch.
@Suite struct LoginTests {
    /// A PC's login items: `on` is what macOS would start.
    private final class Items { var on = false }

    private func choice(_ items: Items) -> LoginChoice {
        let nowhere = FileManager.default.temporaryDirectory.appending(path: "no-agent-\(UUID().uuidString).plist")
        return LoginChoice(item: LoginItem(agent: nowhere, register: { items.on = true }, unregister: { items.on = false },
                                           registered: { items.on }),
                           defaults: UserDefaults(suiteName: "login-\(UUID().uuidString)")!)
    }

    @Test func theFirstStartTurnsItOnOnce() {
        let items = Items(), choice = choice(items)
        choice.follow(icon: true)
        #expect(items.on)
        items.on = false        // switched off in System Settings
        choice.follow(icon: true)
        choice.follow(icon: false)
        choice.follow(icon: true)
        #expect(!items.on, "it stays off")
    }

    @Test func switchedOffInTheAppItStaysOff() throws {
        let items = Items(), choice = choice(items)
        choice.follow(icon: true)
        try choice.choose(false)
        choice.follow(icon: true)
        choice.follow(icon: false)
        choice.follow(icon: true)
        #expect(!items.on)
    }

    @Test func whatWeTurnedOnGoesAndComesWithTheIcon() {
        let items = Items(), choice = choice(items)
        choice.follow(icon: true)
        choice.follow(icon: false)
        #expect(!items.on)
        choice.follow(icon: true)
        #expect(items.on)
    }

    @Test func whatAPersonTurnedOnStays() throws {
        let items = Items(), choice = choice(items)
        try choice.choose(true)
        choice.follow(icon: false)
        #expect(items.on)
        let before = Items()
        before.on = true        // on before the app ever set it up
        let other = self.choice(before)
        other.follow(icon: true)
        other.follow(icon: false)
        #expect(before.on)
    }

    @Test func withTheIconOffNothingIsTurnedOnUntilItIsOn() {
        let items = Items(), choice = choice(items)
        choice.follow(icon: false)
        #expect(!items.on)
        choice.follow(icon: true)
        #expect(items.on)
    }

    @Test func aStartByTheLoginIsKnown() {
        #expect(LoginItem.startedByLogin(["Anathema", "--at-login"], nil))
        #expect(!LoginItem.startedByLogin(["Anathema"], nil))
        let event = NSAppleEventDescriptor(eventClass: AEEventClass(kCoreEventClass), eventID: AEEventID(kAEOpenApplication),
                                           targetDescriptor: nil, returnID: AEReturnID(kAutoGenerateReturnID), transactionID: AETransactionID(kAnyTransactionID))
        #expect(!LoginItem.startedByLogin([], event))
        event.setParam(NSAppleEventDescriptor(enumCode: OSType(keyAELaunchedAsLogInItem)), forKeyword: AEKeyword(keyAEPropData))
        #expect(LoginItem.startedByLogin([], event))
    }
}

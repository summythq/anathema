// A library inside the bundle, so the test covers calls between two translated images.
import Foundation

public struct Greeting {
    public let lines: [String]
}

public final class Greeter: NSObject {
    public func greeting(for name: String) -> Greeting {
        let os = ProcessInfo.processInfo.operatingSystemVersionString
        return Greeting(lines: ["Hello from \(name)", "Built for Apple silicon only", os])
    }

    @objc public func sorted(_ words: [String]) -> [String] {
        words.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }
}

import DiskArbitration
import Foundation

/// Calls back when a disk appears or disappears, so the drive list updates by itself.
/// AppKit-level API: SwiftUI has nothing for this. DiskArbitration delivers on the main queue.
final class DiskWatcher: @unchecked Sendable {
    private var session: DASession?
    private let onChange: @Sendable () -> Void

    init(onChange: @escaping @Sendable () -> Void) {
        self.onChange = onChange
        guard let session = DASessionCreate(kCFAllocatorDefault) else { return }
        self.session = session
        let context = Unmanaged.passUnretained(self).toOpaque()
        let callback: DADiskAppearedCallback = { _, context in
            guard let context else { return }
            let me = Unmanaged<DiskWatcher>.fromOpaque(context).takeUnretainedValue()
            me.onChange()
        }
        DARegisterDiskAppearedCallback(session, nil, callback, context)
        DARegisterDiskDisappearedCallback(session, nil, callback, context)
        DASessionSetDispatchQueue(session, .main)
    }

    deinit {
        if let session { DASessionSetDispatchQueue(session, nil) }
    }
}

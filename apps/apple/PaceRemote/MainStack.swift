import Foundation

/// A simulator's main thread has the Mac's 8 MB of stack, and an iPhone's
/// or iPad's has 1 MB. A debug build sizes SwiftUI's nested view types at
/// run time, on the stack, so a deep body can fit in one and not the
/// other: the Session Bar crashed on an iPhone Air with "Thread stack size
/// exceeded" while every simulator walk passed (2026-12-08). In a debug
/// build on a simulator the main thread gets less room than a device has,
/// so such a body crashes there first, in the same place.
enum MainStack {
    /// What the main thread may use here: half a device's 1 MB, so a body
    /// fails here long before it nears a device's limit. The app's deepest
    /// screens use under 300 KB (measured with the Session Bar unfolded);
    /// a bar whose body crashes a device uses 1.5 MB.
    static let simulatorLimit = 512 * 1024

    /// Puts an unreadable page at the limit, below which the main thread
    /// faults as it would at a device's guard page. Called first thing.
    static func likeADevice() {
        #if DEBUG && targetEnvironment(simulator)
            let page = Int(getpagesize())
            let top = Int(bitPattern: pthread_get_stackaddr_np(pthread_self()))
            let bottom = top - pthread_get_stacksize_np(pthread_self())
            let fence = (top - simulatorLimit - page) & ~(page - 1)
            guard fence > bottom, let at = UnsafeMutableRawPointer(bitPattern: fence) else { return }
            if mprotect(at, page, PROT_NONE) != 0 {
                NSLog("%@", "debug: couldn't limit the main thread's stack (errno \(errno))")
            }
        #endif
    }
}

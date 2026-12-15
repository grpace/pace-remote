import Foundation
import UIKit

#if canImport(Tailnet)
    import Tailnet
#endif

// The two ways this app reaches a computer beside the Tailscale app
// (`pace_network::reach`): the Tailscale built into Pace Remote, and the local
// network. Both are the Rust core's to use; the app only starts the first
// and looks for computers on the second, with what iOS gives for each.

/// The Tailscale built into the app: Go code it carries (`go/tailnet`,
/// through gomobile), started here and used by the Rust core from then
/// on. Nothing reaches a network until its person signs it in (Settings,
/// Tailscale).
final class BuiltInTailnet: TailnetNode {
    private static let lock = NSLock()
    private static var startedDirs: Set<String> = []
    private static var observing = false

    func start(dir: String) throws {
        #if canImport(Tailnet)
            var error: NSError?
            TailnetStart(dir, &error)
            if let error { throw ClientError.Failed(message: error.localizedDescription) }
            BuiltInTailnet.remember(dir)
        #else
            throw ClientError.Failed(
                message: "This copy of Pace Remote was built without the built-in Tailscale.")
        #endif
    }

    private static func remember(_ dir: String) {
        lock.lock()
        startedDirs.insert(dir)
        let shouldObserve = !observing
        observing = true
        lock.unlock()
        guard shouldObserve else { return }
        // iOS may reclaim loopback listening sockets when the app backgrounds
        // (for instance while the user signs in to Tailscale in Safari). Re-run
        // TailnetStart on foreground resume so its health check recreates any
        // dead listener immediately.
        NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification,
            object: nil,
            queue: nil
        ) { _ in
            BuiltInTailnet.healOnResume()
        }
    }

    private static func healOnResume() {
        #if canImport(Tailnet)
            lock.lock()
            let dirs = Array(startedDirs)
            lock.unlock()
            guard !dirs.isEmpty else { return }
            DispatchQueue.global(qos: .utility).async {
                for dir in dirs {
                    var error: NSError?
                    TailnetStart(dir, &error)
                }
            }
        #endif
    }

    /// Gives the core this app's node, and this device's own name for it
    /// on the tailnet. Before the device is opened.
    static func install() {
        setTailnetNode(node: BuiltInTailnet(), deviceName: UIDevice.current.name)
    }
}

/// Looks for the fleet's computers on the local network with Bonjour,
/// which asks iOS for no more than the Local Network permission. What it
/// finds is only where to try: the computer there must still prove the
/// key the fleet lists (`pace_network::lan`).
final class LanBrowser: NSObject, NetServiceBrowserDelegate, NetServiceDelegate {
    static let shared = LanBrowser()
    private let browser = NetServiceBrowser()
    /// Services being resolved: `NetService` does not keep itself alive.
    private var resolving: [NetService] = []
    private var started = false

    /// Starts looking, once. On the main thread, whose run loop the
    /// browser reports on.
    func start() {
        guard !started else { return }
        started = true
        browser.delegate = self
        browser.searchForServices(ofType: lanServiceType() + ".", inDomain: "local.")
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        // Held to a few dozen: anyone on the network can announce.
        guard resolving.count < 64 else { return }
        service.delegate = self
        resolving.append(service)
        service.resolve(withTimeout: 5)
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        lanLost(name: service.name)
        resolving.removeAll { $0 == service }
    }

    func netServiceDidResolveAddress(_ sender: NetService) {
        for data in sender.addresses ?? [] {
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            let named = data.withUnsafeBytes { raw -> Int32 in
                guard let address = raw.bindMemory(to: sockaddr.self).baseAddress else { return -1 }
                return getnameinfo(
                    address, socklen_t(data.count), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST)
            }
            if named == 0, sender.port > 0, sender.port <= 65535 {
                lanFound(name: sender.name, host: String(cString: host), port: UInt16(sender.port))
            }
        }
        resolving.removeAll { $0 == sender }
    }

    func netService(_ sender: NetService, didNotResolve errorDict: [String: NSNumber]) {
        resolving.removeAll { $0 == sender }
    }
}

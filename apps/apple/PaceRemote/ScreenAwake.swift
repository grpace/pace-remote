import UIKit

/// Keeps the screen on while a session is connecting, connected or
/// reconnecting. A controller, a scrolling log or a video does not count as
/// a touch, so iOS would otherwise dim the screen and lock the phone, which
/// suspends the app and unplugs its controllers on the host. The screen is
/// given back the moment no session wants it, and whenever the app is not
/// in front (a call, Notification Center, another app).
@MainActor
enum ScreenAwake {
    /// The sessions that want the screen on.
    private static var holders: Set<UUID> = []
    private static var active = true
    private static var observers: [NSObjectProtocol] = []

    static func hold(_ on: Bool, for id: UUID) {
        if observers.isEmpty { watchTheApp() }
        if on { holders.insert(id) } else { holders.remove(id) }
        apply()
    }

    private static func watchTheApp() {
        active = UIApplication.shared.applicationState == .active
        let center = NotificationCenter.default
        observers = [
            center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated {
                    active = true
                    apply()
                }
            },
            center.addObserver(forName: UIApplication.willResignActiveNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated {
                    active = false
                    apply()
                }
            },
        ]
    }

    private static func apply() {
        let want = active && !holders.isEmpty
        guard UIApplication.shared.isIdleTimerDisabled != want else { return }
        UIApplication.shared.isIdleTimerDisabled = want
        NSLog("screen: %@", want ? "kept on for the session" : "may sleep again")
    }
}

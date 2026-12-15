import GameController
import UIKit

/// Lock the Mouse: on an iPad with a mouse or trackpad, the system's
/// pointer goes away and the mouse's movement reaches the computer as
/// relative motion, which is what a game or a 3D program reads. The wheel
/// comes from the same device while it is locked, and its buttons through
/// `MouseButtons`, since UIKit delivers none of them then.
///
/// iOS grants the lock only to an app filling the screen on an iPad. Where
/// it does not, nothing changes and the session says so.
@MainActor
final class RelativeMouse {
    /// What the mouse drives while locked.
    var session: () -> Session? = { nil }
    /// The system took the lock away, or would not give it.
    var onRefused: (() -> Void)?

    private(set) var wanted = false
    private weak var window: UIWindow?
    private var observers: [NSObjectProtocol] = []

    /// A mouse or trackpad is there to lock, and this is an iPad.
    static var available: Bool {
        UIDevice.current.userInterfaceIdiom == .pad && !GCMouse.mice().isEmpty
    }

    func set(_ on: Bool, in window: UIWindow?) {
        guard on != wanted else { return }
        wanted = on
        self.window = window
        PointerLockRequest.wanted = on
        PointerLockRequest.install()
        requestUpdate()
        if on {
            let center = NotificationCenter.default
            observers = [
                center.addObserver(forName: .GCMouseDidConnect, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.attach() }
                },
                center.addObserver(forName: UIPointerLockState.didChangeNotification, object: nil, queue: .main) {
                    [weak self] _ in MainActor.assumeIsolated { self?.lockChanged() }
                },
            ]
            attach()
            // The system answers after the next layout pass.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.lockChanged() }
        } else {
            observers.forEach(NotificationCenter.default.removeObserver)
            observers = []
            detach()
        }
    }

    private var locked: Bool { window?.windowScene?.pointerLockState?.isLocked ?? false }

    private func lockChanged() {
        guard wanted, !locked else { return }
        set(false, in: window)
        onRefused?()
    }

    private func requestUpdate() {
        var controller = window?.rootViewController
        while let shown = controller {
            shown.setNeedsUpdateOfPrefersPointerLocked()
            controller = shown.presentedViewController
        }
    }

    private func attach() {
        MouseButtons.shared.lockedSession = { [weak self] in
            guard let self, self.locked else { return nil }
            return self.session()
        }
        for mouse in GCMouse.mice() {
            guard let input = mouse.mouseInput else { continue }
            // These run on the main queue, GameController's default.
            input.mouseMovedHandler = { [weak self] _, dx, dy in
                MainActor.assumeIsolated {
                    guard let self, self.locked else { return }
                    // GameController counts up as positive; the wire, down.
                    self.session()?.pointerMotion(dx: Double(dx), dy: Double(-dy))
                }
            }
            input.scroll.valueChangedHandler = { [weak self] _, x, y in
                MainActor.assumeIsolated {
                    guard let self, self.locked else { return }
                    self.session()?.wheel(dx: Int32(x.rounded()), dy: Int32(y.rounded()))
                }
            }
        }
    }

    private func detach() {
        MouseButtons.shared.lockedSession = nil
        for mouse in GCMouse.mice() {
            guard let input = mouse.mouseInput else { continue }
            input.mouseMovedHandler = nil
            input.scroll.valueChangedHandler = nil
        }
    }
}

/// SwiftUI's hosting controllers say nothing about the pointer lock and
/// cannot be subclassed from here, so the one property is answered for
/// every view controller, from what the session asked.
private enum PointerLockRequest {
    nonisolated(unsafe) static var wanted = false
    private nonisolated(unsafe) static var installed = false

    @MainActor static func install() {
        guard !installed else { return }
        installed = true
        let cls: AnyClass = UIViewController.self
        guard
            let original = class_getInstanceMethod(cls, #selector(getter: UIViewController.prefersPointerLocked)),
            let replaced = class_getInstanceMethod(cls, #selector(UIViewController.pace_prefersPointerLocked))
        else { return }
        method_exchangeImplementations(original, replaced)
    }

    fileprivate static var answer: Bool { wanted }
}

extension UIViewController {
    @objc fileprivate func pace_prefersPointerLocked() -> Bool {
        PointerLockRequest.answer
    }
}

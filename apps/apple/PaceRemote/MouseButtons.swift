import GameController
import UIKit

/// Every button of a mouse or trackpad on an iPad, as presses and releases,
/// so a held button holds on the computer. UIKit names the buttons in a
/// pointer touch's event (`PointerWatcher`), and the GameController framework
/// reports all of them, side buttons included, and goes on doing so while the
/// pointer is locked, when UIKit delivers none. Both report here, and a button
/// already in its state is not sent twice (`StreamView.setMouseButton`).
@MainActor
final class MouseButtons {
    static let shared = MouseButtons()

    /// The picture the pointer is over: nothing else takes a press, so a
    /// click on the Session Bar stays there.
    private weak var target: StreamView?
    /// While the pointer is locked, the session its buttons go to.
    var lockedSession: (() -> Session?)?
    private var letGo: DispatchWorkItem?
    private var started = false

    /// A button of UIKit's event mask, and what it is on the computer.
    static let masks: [(UIEvent.ButtonMask, MouseButton)] = [
        (.primary, .left), (.secondary, .right), (.button(3), .middle), (.button(4), .back), (.button(5), .forward),
    ]

    func start() {
        guard !started else { return }
        started = true
        NotificationCenter.default.addObserver(forName: .GCMouseDidConnect, object: nil, queue: .main) {
            [weak self] note in
            MainActor.assumeIsolated {
                if let mouse = note.object as? GCMouse { self?.attach(mouse) }
            }
        }
        GCMouse.mice().forEach(attach)
    }

    func pointing(at view: StreamView) {
        letGo?.cancel()
        target = view
    }

    /// The pointer left the picture, or pressed: a press ends its hover, so
    /// the picture stays the target for a moment for the press to arrive.
    func left(_ view: StreamView) {
        guard target === view else { return }
        letGo?.cancel()
        let clear = DispatchWorkItem { [weak self, weak view] in
            guard let self, self.target === view, view?.holdsMouseButton != true else { return }
            self.target = nil
        }
        letGo = clear
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: clear)
    }

    private func attach(_ mouse: GCMouse) {
        guard let input = mouse.mouseInput else { return }
        let report: (MouseButton) -> GCControllerButtonValueChangedHandler = { [weak self] button in
            { _, _, pressed in
                MainActor.assumeIsolated { self?.changed(button, down: pressed) }
            }
        }
        input.leftButton.pressedChangedHandler = report(.left)
        input.rightButton?.pressedChangedHandler = report(.right)
        input.middleButton?.pressedChangedHandler = report(.middle)
        // The side buttons, in the order mice number them.
        let side: [MouseButton] = [.back, .forward]
        for (button, name) in zip(input.auxiliaryButtons ?? [], side) {
            button.pressedChangedHandler = report(name)
        }
    }

    private func changed(_ button: MouseButton, down: Bool) {
        if let session = lockedSession?() {
            session.button(button: button, down: down)
        } else {
            target?.setMouseButton(button, down: down)
        }
    }
}

/// Watches a mouse's or trackpad's pointer touches on a view and reports
/// each with its event, recognizing nothing.
final class PointerWatcher: UIGestureRecognizer {
    var onChange: ((UITouch, UIEvent, _ ended: Bool) -> Void)?

    init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
        allowedTouchTypes = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        if let touch = touches.first { onChange?(touch, event, false) }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if let touch = touches.first { onChange?(touch, event, false) }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        if let touch = touches.first { onChange?(touch, event, numberOfTouches <= touches.count) }
        if numberOfTouches <= touches.count { state = .failed }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        if let touch = touches.first { onChange?(touch, event, true) }
        state = .failed
    }

    override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
}

import CoreHaptics
import GameController
import UIKit

/// What a controller asks of the app rather than of the game: the Session
/// Bar, opened by Back and Start held together for a second, and keys for
/// it while it is open.
enum PadAsk {
    /// Open the Session Bar, or fold it if it is open.
    case bar
    /// The D-pad moved along the open bar (-1 left, 1 right).
    case move(Int)
    /// A chose what has the focus.
    case choose
    /// B folded the bar.
    case close
}

/// Game controllers connected to this device, passed to the host for the
/// session: each one in a slot (the lowest free, 0 to 3; the core sends no
/// more than the host takes), its whole state on every change in the
/// standard layout, and rumble back through its motors. When the host
/// presents a controller's motion or touchpad it asks for them, and only
/// then are its sensors read; a color a game sets is shown on its light.
///
/// Every button reaches the game, Guide (Home) and Share included: the
/// system's own use of them (the Game Center overlay, a screenshot) is
/// turned off for the session, as the desktop viewer leaves them to the
/// game. The Session Bar opens from a controller when Back and Start are
/// held together for a second (the game sees them pressed until then);
/// while it is open the D-pad moves along it, A chooses, B folds it, and
/// the game sees every controller at rest.
///
/// Controllers are read on a queue of their own, not the main thread, so a
/// busy screen never holds a stick's movement back. In the background
/// they stay plugged in on the host, at rest: a glance at Notification
/// Center does not unplug player one. The host lets go of anything held
/// once the app falls silent, and the controllers leave with the session.
@MainActor
final class Controllers: ObservableObject {
    /// The controllers in use, by slot, with their names.
    @Published private(set) var names: [UInt8: String] = [:]
    /// Told what a controller asks of the app, on the main thread.
    var onAsk: ((PadAsk) -> Void)?
    /// A real controller arrived: the one drawn on the screen makes way.
    var onArrived: (() -> Void)?
    /// A real controller arrived that does not reach the computer, with
    /// why in words. Said once for each reason while the session lasts.
    var onRefused: ((String) -> Void)?
    private var refusalsSaid: Set<String> = []

    private weak var session: Session?
    private var readers: [ObjectIdentifier: PadReader] = [:]
    private var observers: [NSObjectProtocol] = []
    private var rumble: Rumble?
    /// The queue controllers are read on.
    nonisolated static let queue = DispatchQueue(label: "controllers", qos: .userInteractive)
    #if DEBUG
        /// The slot of the scripted test controller while it plays.
        private var testSlot: UInt8?
    #endif

    var count: Int { names.count }

    /// Whether the Session Bar is open: controllers then work it, and the
    /// game sees them at rest.
    var barOpen = false {
        didSet {
            guard barOpen != oldValue else { return }
            let open = barOpen
            for reader in readers.values { Self.queue.async { reader.setBarOpen(open) } }
        }
    }

    func start(_ session: Session) {
        #if DEBUG
            // Testing aid: `-PaceNoControllers YES` passes none of the
            // device's, so a test session does not hold a virtual
            // controller on the host for its whole length (the simulator
            // always has one); the test sequence still plays.
            if UserDefaults.standard.bool(forKey: "PaceNoControllers") {
                self.session = session
                return
            }
        #endif
        self.session = session
        let rumble = Rumble(controllers: self)
        self.rumble = rumble
        session.setControllerListener(listener: rumble)
        guard observers.isEmpty else {
            GCController.controllers().forEach(arrived)
            return
        }
        let center = NotificationCenter.default
        observers = [
            center.addObserver(forName: .GCControllerDidConnect, object: nil, queue: .main) { [weak self] note in
                guard let pad = note.object as? GCController else { return }
                MainActor.assumeIsolated { self?.arrived(pad) }
            },
            center.addObserver(forName: .GCControllerDidDisconnect, object: nil, queue: .main) { [weak self] note in
                guard let pad = note.object as? GCController else { return }
                MainActor.assumeIsolated { self?.left(pad) }
            },
            center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.setActive(false) }
            },
            center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.setActive(true) }
            },
        ]
        GCController.controllers().forEach(arrived)
    }

    func stop() {
        for (_, reader) in readers {
            reader.release()
            session?.controllerLeft(slot: reader.slot)
        }
        readers.removeAll()
        names.removeAll()
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        session?.setControllerListener(listener: nil)
        session = nil
    }

    private func arrived(_ pad: GCController) {
        guard readers[ObjectIdentifier(pad)] == nil, pad.extendedGamepad != nil, let session else { return }
        onArrived?()
        let used = Set(readers.values.map(\.slot))
        #if DEBUG
            let taken = used.union(testSlot.map { [$0] } ?? [])
        #else
            let taken = used
        #endif
        guard let slot = (0..<UInt8(4)).first(where: { !taken.contains($0) }) else { return }
        let reader = PadReader(pad: pad, slot: slot, session: session, barOpen: barOpen) { [weak self] ask in
            DispatchQueue.main.async { self?.onAsk?(ask) }
        }
        readers[ObjectIdentifier(pad)] = reader
        names[slot] = pad.vendorName ?? "Controller"
        session.controllerArrived(slot: slot, kind: Self.kind(of: pad), caps: Self.caps(of: pad))
        if let why = session.controllerRefused(slot: slot, name: names[slot] ?? "Controller"),
           refusalsSaid.insert(why).inserted
        {
            onRefused?(why)
        }
        reader.attach()
        NSLog("controllers: %@ in slot %d", pad.vendorName ?? "a controller", slot)
    }

    private func left(_ pad: GCController) {
        guard let reader = readers.removeValue(forKey: ObjectIdentifier(pad)) else { return }
        reader.release()
        names[reader.slot] = nil
        session?.controllerLeft(slot: reader.slot)
    }

    /// The app went to the background, or came back: in the background
    /// every controller is put at rest on the host and stays plugged in.
    private func setActive(_ active: Bool) {
        for reader in readers.values { Self.queue.async { reader.setActive(active) } }
        if active { GCController.controllers().forEach(arrived) }
    }

    /// The controller in `slot`, for rumble.
    fileprivate func pad(in slot: UInt8) -> GCController? {
        readers.values.first { $0.slot == slot }?.pad
    }

    /// What the host may ask of this controller.
    private static func caps(of pad: GCController) -> ControllerCaps {
        let motion = pad.motion.map { $0.hasRotationRate && $0.hasGravityAndUserAcceleration } ?? false
        let touchpad = pad.extendedGamepad is GCDualSenseGamepad || pad.extendedGamepad is GCDualShockGamepad
        return ControllerCaps(rumble: pad.haptics != nil, motion: motion, touchpad: touchpad, light: pad.light != nil)
    }

    /// The host said what it presents of the controller in `slot`.
    fileprivate func sense(slot: UInt8, motion: Bool, touchpad: Bool) {
        guard let reader = readers.values.first(where: { $0.slot == slot }) else { return }
        Self.queue.async { reader.sense(motion: motion, touchpad: touchpad) }
    }

    private static func kind(of pad: GCController) -> ControllerKind {
        switch pad.extendedGamepad {
        case is GCXboxGamepad: return .xbox
        case is GCDualSenseGamepad, is GCDualShockGamepad: return .playStation
        default:
            let category = pad.productCategory.lowercased()
            if category.contains("switch") || category.contains("joy-con") || category.contains("nintendo") {
                return .nintendo
            }
            return .generic
        }
    }

    /// The whole state in the wire's order (SDL's): face buttons by
    /// position, sticks positive right and down, full resolution.
    nonisolated static func state(of g: GCExtendedGamepad) -> ControllerState {
        var buttons: UInt32 = 0
        func set(_ bit: Int, _ button: GCControllerButtonInput?) {
            if button?.isPressed == true { buttons |= 1 << bit }
        }
        set(0, g.buttonA)
        set(1, g.buttonB)
        set(2, g.buttonX)
        set(3, g.buttonY)
        set(4, g.buttonOptions)
        set(5, g.buttonHome)
        set(6, g.buttonMenu)
        set(7, g.leftThumbstickButton)
        set(8, g.rightThumbstickButton)
        set(9, g.leftShoulder)
        set(10, g.rightShoulder)
        set(11, g.dpad.up)
        set(12, g.dpad.down)
        set(13, g.dpad.left)
        set(14, g.dpad.right)
        if let xbox = g as? GCXboxGamepad {
            set(15, xbox.buttonShare)
            set(16, xbox.paddleButton1)
            set(17, xbox.paddleButton3)
            set(18, xbox.paddleButton2)
            set(19, xbox.paddleButton4)
        }
        if let sense = g as? GCDualSenseGamepad { set(20, sense.touchpadButton) }
        if let shock = g as? GCDualShockGamepad { set(20, shock.touchpadButton) }
        return ControllerState(
            buttons: buttons,
            leftX: axis(g.leftThumbstick.xAxis.value), leftY: axis(-g.leftThumbstick.yAxis.value),
            rightX: axis(g.rightThumbstick.xAxis.value), rightY: axis(-g.rightThumbstick.yAxis.value),
            leftTrigger: trigger(g.leftTrigger.value), rightTrigger: trigger(g.rightTrigger.value))
    }

    nonisolated private static func axis(_ v: Float) -> Int16 {
        let scaled = v < 0 ? v * 32768 : v * 32767
        return Int16(max(-32768, min(32767, scaled.rounded())))
    }

    nonisolated private static func trigger(_ v: Float) -> UInt16 {
        UInt16(max(0, min(65535, (v * 65535).rounded())))
    }

    #if DEBUG
        /// Testing aid for the simulator, which sees no controllers: a
        /// controller arrives in a free slot, presses A, circles the left
        /// stick once and leaves, in about two seconds, through the same
        /// calls a real one makes. It never presses Guide.
        func playTestSequence() {
            guard testSlot == nil, let session else { return }
            let used = Set(readers.values.map(\.slot))
            guard let slot = (0..<UInt8(4)).first(where: { !used.contains($0) }) else { return }
            testSlot = slot
            names[slot] = "Test Sequence"
            session.controllerArrived(
                slot: slot, kind: .playStation,
                caps: ControllerCaps(rumble: false, motion: true, touchpad: true, light: false))
            var steps: [(Double, ControllerState)] = [
                (0.2, ControllerState(buttons: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0)),
                (0.4, ControllerState(buttons: 1, leftX: 0, leftY: 0, rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0)),
                (0.6, ControllerState(buttons: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0)),
            ]
            for i in 0...24 {
                let a = Double(i) / 24 * 2 * .pi
                steps.append((
                    0.7 + Double(i) * 0.04,
                    ControllerState(
                        buttons: 0, leftX: Int16(cos(a) * 32767), leftY: Int16(sin(a) * 32767),
                        rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0)
                ))
            }
            steps.append((1.8, ControllerState(buttons: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0)))
            for (at, state) in steps {
                DispatchQueue.main.asyncAfter(deadline: .now() + at) { [weak self] in
                    self?.session?.controllerState(slot: slot, state: state)
                }
            }
            // Motion and a finger across the touchpad, for a host that
            // presents them: it asks within the first 200 ms.
            for i in 0...40 {
                let t = Double(i) / 40
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.7 + t) { [weak self] in
                    let turn = Float(sin(t * 2 * .pi))
                    self?.session?.controllerMotion(
                        slot: slot,
                        motion: ControllerMotion(
                            gyroX: turn, gyroY: 0.5, gyroZ: 0, accelX: 0, accelY: 9.80665, accelZ: 0))
                    self?.session?.controllerTouch(
                        slot: slot,
                        first: i < 40 ? ControllerFinger(id: 1, x: Float(t), y: 0.5) : nil,
                        second: nil)
                }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.2) { [weak self] in
                self?.session?.controllerLeft(slot: slot)
                self?.names[slot] = nil
                self?.testSlot = nil
                NSLog("controllers: the test sequence in slot %d is done", slot)
            }
            NSLog("controllers: playing the test sequence in slot %d", slot)
        }
    #endif
}

/// One controller, read on `Controllers.queue`: its state to the session
/// as it changes, Back and Start held toward the Session Bar, and while the
/// bar is open, the D-pad, A and B for it with the game seeing rest.
/// Everything but `init`, `attach` and `release` runs on that queue.
private final class PadReader: @unchecked Sendable {
    let pad: GCController
    let slot: UInt8
    private weak var session: Session?
    private let ask: (PadAsk) -> Void
    private var barOpen: Bool
    private var active = true
    /// Buttons down at the last change, for presses.
    private var last: UInt32 = 0
    /// Buttons kept from the game until let go: those that opened or
    /// worked the bar.
    private var heldBack: UInt32 = 0
    /// Counts each Back and Start hold, so a hold let go early opens
    /// nothing.
    private var hold = 0
    /// Whether the host asked for the motion sensors and the touchpad.
    private var motionOn = false
    private var touchOn = false
    /// Each touchpad finger: down at the last look, a number that changes
    /// with each new touch, and what the host was last told.
    private var fingerDown = [false, false]
    private var contact: [UInt8] = [0, 0]
    private var saidFingers: [ControllerFinger?] = [nil, nil]
    /// How long Back and Start are held to open the bar: the desktop
    /// viewer's second.
    static let holdTime: TimeInterval = 1
    static let back: UInt32 = 1 << 4
    static let start: UInt32 = 1 << 6

    init(pad: GCController, slot: UInt8, session: Session, barOpen: Bool, ask: @escaping (PadAsk) -> Void) {
        self.pad = pad
        self.slot = slot
        self.session = session
        self.barOpen = barOpen
        self.ask = ask
    }

    /// Starts reading: on the controllers' queue, with the system's own
    /// gestures on Home and Share turned off so they reach the game.
    func attach() {
        pad.handlerQueue = Controllers.queue
        Self.systemGestures(of: pad, enabled: false)
        pad.extendedGamepad?.valueChangedHandler = { [weak self] gamepad, _ in
            self?.changed(gamepad)
        }
        Controllers.queue.async { [weak self] in
            guard let self, let g = self.pad.extendedGamepad else { return }
            self.changed(g)
        }
    }

    /// Stops reading, and gives Home and Share back to the system.
    func release() {
        pad.extendedGamepad?.valueChangedHandler = nil
        Controllers.queue.async { [self] in sense(motion: false, touchpad: false) }
        Self.systemGestures(of: pad, enabled: true)
    }

    /// Starts or stops reading the motion sensors and the touchpad, as
    /// the host asks. The sensors use power, so they stay off otherwise.
    func sense(motion: Bool, touchpad: Bool) {
        if motion != motionOn, let sensors = pad.motion {
            motionOn = motion
            if sensors.sensorsRequireManualActivation { sensors.sensorsActive = motion }
            sensors.valueChangedHandler = motion ? { [weak self] m in self?.moved(m) } : nil
        }
        touchOn = touchpad
        if !touchpad { sendFingers([nil, nil]) }
    }

    /// One motion reading, turned from Apple's axes to the wire's: +x
    /// right, +y up, +z toward the player, with gravity reading as +y on a
    /// controller lying level.
    private func moved(_ m: GCMotion) {
        guard active, !barOpen else { return }
        let rate = m.rotationRate
        let a = m.acceleration
        let g: Double = 9.80665
        session?.controllerMotion(
            slot: slot,
            motion: ControllerMotion(
                gyroX: Float(rate.x), gyroY: Float(rate.z), gyroZ: Float(-rate.y),
                accelX: Float(-a.x * g), accelY: Float(-a.z * g), accelZ: Float(a.y * g)))
    }

    /// The touchpad's two fingers. The system reports a finger as a
    /// position from -1 to 1 and no finger as exactly the center.
    private func readFingers(_ g: GCExtendedGamepad) {
        guard touchOn else { return }
        let surfaces: [GCControllerDirectionPad]
        if let sense = g as? GCDualSenseGamepad {
            surfaces = [sense.touchpadPrimary, sense.touchpadSecondary]
        } else if let shock = g as? GCDualShockGamepad {
            surfaces = [shock.touchpadPrimary, shock.touchpadSecondary]
        } else {
            return
        }
        var fingers: [ControllerFinger?] = [nil, nil]
        for (i, surface) in surfaces.enumerated() {
            let (x, y) = (surface.xAxis.value, surface.yAxis.value)
            let down = x != 0 || y != 0
            if down && !fingerDown[i] { contact[i] = (contact[i] &+ 1) & 0x7F }
            fingerDown[i] = down
            if down {
                fingers[i] = ControllerFinger(
                    id: contact[i] &* 2 &+ UInt8(i), x: (1 + x) / 2, y: 1 - (1 + y) / 2)
            }
        }
        sendFingers(fingers)
    }

    private func sendFingers(_ fingers: [ControllerFinger?]) {
        guard fingers != saidFingers else { return }
        saidFingers = fingers
        session?.controllerTouch(slot: slot, first: fingers[0], second: fingers[1])
    }

    /// The system's gestures on a controller's buttons (Home opens the
    /// Game Center overlay, Share takes a screenshot): off for a session,
    /// so the game has the buttons, as SDL does on Apple platforms.
    private static func systemGestures(of pad: GCController, enabled: Bool) {
        for button in pad.physicalInputProfile.buttons.values where button.isBoundToSystemGesture {
            button.preferredSystemGestureState = enabled ? .enabled : .disabled
        }
    }

    func setBarOpen(_ open: Bool) {
        barOpen = open
        if let g = pad.extendedGamepad { changed(g) }
    }

    func setActive(_ on: Bool) {
        active = on
        if on, let g = pad.extendedGamepad {
            changed(g)
        } else {
            send(ControllerState(buttons: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0))
            sendFingers([nil, nil])
        }
    }

    private func send(_ state: ControllerState) {
        session?.controllerState(slot: slot, state: state)
    }

    private func changed(_ g: GCExtendedGamepad) {
        guard active else { return }
        var state = Controllers.state(of: g)
        let physical = state.buttons
        let pressed = physical & ~last
        last = physical
        heldBack &= physical

        // Back and Start held together for a second open the bar.
        let combo = Self.back | Self.start
        if physical & combo == combo {
            if pressed & combo != 0 {
                hold += 1
                let mine = hold
                Controllers.queue.asyncAfter(deadline: .now() + Self.holdTime) { [weak self] in
                    guard let self, self.hold == mine, self.last & combo == combo else { return }
                    self.heldBack |= combo
                    self.ask(.bar)
                }
            }
        } else {
            hold += 1
        }

        if barOpen {
            if pressed & (1 << 13) != 0 { ask(.move(-1)) }
            if pressed & (1 << 14) != 0 { ask(.move(1)) }
            if pressed & (1 << 0) != 0 { ask(.choose) }
            if pressed & (1 << 1) != 0 { ask(.close) }
            // Whatever works the bar stays away from the game until it is
            // let go; meanwhile the game sees the controller at rest.
            heldBack |= physical
            state = ControllerState(buttons: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0, leftTrigger: 0, rightTrigger: 0)
            sendFingers([nil, nil])
        } else {
            state.buttons = physical & ~heldBack
            readFingers(g)
        }
        send(state)
    }
}

/// Rumble from the host's games, played on the controller's own motors:
/// the heavy motor on the left handle, the light one on the right, where
/// the controller has handles.
private final class Rumble: ControllerListener, @unchecked Sendable {
    private weak var controllers: Controllers?
    /// Engines and players by slot and handle, made on first use.
    private var engines: [String: CHHapticEngine] = [:]
    private var players: [String: CHHapticAdvancedPatternPlayer] = [:]
    private let queue = DispatchQueue(label: "rumble")

    init(controllers: Controllers) {
        self.controllers = controllers
    }

    func rumble(slot: UInt8, low: UInt16, high: UInt16, durationMs: UInt16) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let pad = self.controllers?.pad(in: slot), let haptics = pad.haptics else { return }
            self.queue.async {
                let handles = haptics.supportedLocalities.contains(.leftHandle)
                    ? [(GCHapticsLocality.leftHandle, low), (.rightHandle, high)]
                    : [(GCHapticsLocality.default, max(low, high))]
                for (locality, strength) in handles {
                    self.play(haptics, locality, slot: slot, strength: strength, ms: durationMs)
                }
            }
        }
    }

    func features(slot: UInt8, motion: Bool, touchpad: Bool) {
        DispatchQueue.main.async { [weak self] in
            self?.controllers?.sense(slot: slot, motion: motion, touchpad: touchpad)
        }
    }

    func light(slot: UInt8, red: UInt8, green: UInt8, blue: UInt8) {
        DispatchQueue.main.async { [weak self] in
            self?.controllers?.pad(in: slot)?.light?.color = GCColor(
                red: Float(red) / 255, green: Float(green) / 255, blue: Float(blue) / 255)
        }
    }

    private func play(_ haptics: GCDeviceHaptics, _ locality: GCHapticsLocality, slot: UInt8, strength: UInt16, ms: UInt16) {
        let key = "\(slot)-\(locality.rawValue)"
        if strength == 0 || ms == 0 {
            try? players[key]?.stop(atTime: CHHapticTimeImmediate)
            return
        }
        do {
            let engine: CHHapticEngine
            if let e = engines[key] {
                engine = e
            } else {
                guard let e = haptics.createEngine(withLocality: locality) else { return }
                try e.start()
                engines[key] = e
                engine = e
            }
            let event = CHHapticEvent(
                eventType: .hapticContinuous,
                parameters: [CHHapticEventParameter(parameterID: .hapticIntensity, value: Float(strength) / 65535)],
                relativeTime: 0, duration: Double(ms) / 1000)
            let player = try engine.makeAdvancedPlayer(with: CHHapticPattern(events: [event], parameters: []))
            try? players[key]?.stop(atTime: CHHapticTimeImmediate)
            players[key] = player
            try player.start(atTime: CHHapticTimeImmediate)
        } catch {
            NSLog("rumble: %@", error.localizedDescription)
        }
    }
}

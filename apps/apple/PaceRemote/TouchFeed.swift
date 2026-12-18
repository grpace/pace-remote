import QuartzCore
import UIKit

/// What a person chose for how touches feel, in Settings.
final class TouchChoices: ObservableObject {
    static let shared = TouchChoices()
    /// Posted after any of them changes: an open session follows at once.
    static let changed = Notification.Name("TouchChoices.changed")

    enum Speed: String, CaseIterable, Identifiable {
        case slow, normal, fast, fastest
        var id: String { rawValue }
        var name: String {
            switch self {
            case .slow: return "Slow"
            case .normal: return "Normal"
            case .fast: return "Fast"
            case .fastest: return "Fastest"
            }
        }
        var factor: Double {
            switch self {
            case .slow: return 0.7
            case .normal: return 1
            case .fast: return 1.4
            case .fastest: return 1.9
            }
        }
    }

    @Published var speed: Speed {
        didSet { save(speed.rawValue, "touch.pointerSpeed") }
    }
    @Published var naturalScrolling: Bool {
        didSet { save(naturalScrolling, "touch.naturalScrolling") }
    }
    @Published var tapAndDrag: Bool {
        didSet { save(tapAndDrag, "touch.tapAndDrag") }
    }
    @Published var threeFingerDrag: Bool {
        didSet { save(threeFingerDrag, "touch.threeFingerDrag") }
    }
    /// The Pointer setting: the computer's own, or one drawn here (the
    /// core's `PointerChoice`).
    @Published var pointer: PointerChoice {
        didSet { save(pointerChoiceKey(choice: pointer), "touch.pointer") }
    }

    private init() {
        let d = UserDefaults.standard
        speed = d.string(forKey: "touch.pointerSpeed").flatMap(Speed.init) ?? .normal
        naturalScrolling = d.object(forKey: "touch.naturalScrolling") as? Bool ?? true
        tapAndDrag = d.object(forKey: "touch.tapAndDrag") as? Bool ?? true
        threeFingerDrag = d.object(forKey: "touch.threeFingerDrag") as? Bool ?? true
        pointer = pointerChoiceNamed(key: d.string(forKey: "touch.pointer") ?? "")
    }

    private func save(_ value: Any, _ key: String) {
        UserDefaults.standard.set(value, forKey: key)
        NotificationCenter.default.post(name: Self.changed, object: nil)
    }
}

extension PointerChoice: Identifiable {
    public var id: String { pointerChoiceKey(choice: self) }
}

/// Watches every finger on a view and hands it over, recognizing nothing,
/// so no touch is delayed or taken from anything else on the view.
final class TouchForwarder: UIGestureRecognizer {
    var onTouches: ((Set<UITouch>, UIEvent?, TouchPhase) -> Void)?

    init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
        allowedTouchTypes = [
            NSNumber(value: UITouch.TouchType.direct.rawValue),
            NSNumber(value: UITouch.TouchType.pencil.rawValue),
        ]
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        if TouchTrace.on { trace(touches, event, "down") }
        onTouches?(touches, event, .down)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if TouchTrace.on { trace(touches, event, "moved") }
        onTouches?(touches, event, .moved)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        if TouchTrace.on { trace(touches, event, "up") }
        onTouches?(touches, event, .up)
        // Every finger is off: ready for the next touch.
        if numberOfTouches <= touches.count { state = .failed }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        onTouches?(touches, event, .canceled)
        state = .failed
    }

    /// Each finger as it arrives, with the samples iOS gathered into this
    /// one event since the last (`TouchTrace`).
    private func trace(_ touches: Set<UITouch>, _ event: UIEvent, _ phase: String) {
        for touch in touches {
            let at = touch.location(in: view)
            let gathered = event.coalescedTouches(for: touch) ?? []
            TouchTrace.log(
                "touch",
                "id=\(UInt(bitPattern: ObjectIdentifier(touch).hashValue) % 100_000) phase=\(phase) "
                    + String(format: "ts=%.6f x=%.3f y=%.3f", touch.timestamp, at.x, at.y)
                    + " coalesced=\(gathered.count)"
                    + String(format: " first_ts=%.6f", gathered.first?.timestamp ?? touch.timestamp))
        }
    }

    override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
}

/// One surface's touches, through the recognizer every device shares
/// (`pace-client`'s `touch.rs`), and what it says to do.
final class TouchFeed {
    let gestures: TouchGestures
    private let perform: (TouchAction) -> Void
    private var wake: DispatchWorkItem?

    init(settings: GestureSettings, perform: @escaping (TouchAction) -> Void) {
        gestures = TouchGestures(settings: settings)
        self.perform = perform
    }

    func feed(_ touches: Set<UITouch>, _ event: UIEvent?, _ phase: TouchPhase, in view: UIView) {
        guard let first = touches.first else { return }
        let id = { (touch: UITouch) in UInt64(UInt(bitPattern: ObjectIdentifier(touch).hashValue)) }
        // Each sample iOS gathered since the last event (two at a time on
        // a 120 Hz screen, which senses at 240), in turn, each at the time
        // it was sensed: the pointer's speed, and the path it is drawn
        // along, are read from all of them.
        if phase == .moved, let event {
            let samples = touches.map { touch in (touch, event.coalescedTouches(for: touch) ?? [touch]) }
            let count = samples.map { $0.1.count }.max() ?? 1
            for i in 0..<count {
                var time = 0.0
                let raw = samples.map { touch, gathered -> RawTouch in
                    let sample = gathered[min(i, gathered.count - 1)]
                    time = max(time, sample.timestamp)
                    let at = sample.location(in: view)
                    return RawTouch(id: id(touch), x: Double(at.x), y: Double(at.y), phase: phase)
                }
                apply(gestures.touches(touches: raw, timeMs: time * 1000))
            }
            return
        }
        let raw = touches.map { touch -> RawTouch in
            let at = touch.location(in: view)
            return RawTouch(id: id(touch), x: Double(at.x), y: Double(at.y), phase: phase)
        }
        // A touch's timestamp is on the clock `CACurrentMediaTime` reads.
        apply(gestures.touches(touches: raw, timeMs: first.timestamp * 1000))
    }

    func apply(_ output: TouchOutput) {
        for action in output.actions { perform(action) }
        wake?.cancel()
        wake = nil
        guard let ms = output.wakeAfterMs else { return }
        let next = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.apply(self.gestures.tick(timeMs: CACurrentMediaTime() * 1000))
        }
        wake = next
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int(ms)), execute: next)
    }

    func releaseAll() {
        apply(gestures.releaseAll())
    }
}

/// What the gestures draw over the picture: the ring that fills before a
/// held right click, a brief mark where a click landed, and the Dragging
/// chip while drag lock holds the button.
final class TouchMarks {
    let layer = CALayer()
    let chip = UILabel()
    private let ring = CAShapeLayer()
    private static let ringRadius: CGFloat = 34
    private static let markRadius: CGFloat = 20

    init() {
        layer.zPosition = 10
        ring.path =
            UIBezierPath(
                arcCenter: .zero, radius: Self.ringRadius, startAngle: -.pi / 2, endAngle: 1.5 * .pi,
                clockwise: true
            ).cgPath
        ring.fillColor = nil
        ring.strokeColor = UIColor.white.cgColor
        ring.lineWidth = 3
        ring.lineCap = .round
        ring.shadowColor = UIColor.black.cgColor
        ring.shadowOpacity = 0.6
        ring.shadowRadius = 2
        ring.shadowOffset = .zero
        ring.isHidden = true
        layer.addSublayer(ring)

        chip.text = "Dragging"
        chip.font = UIFont(name: Face.medium.rawValue, size: 13) ?? .systemFont(ofSize: 13, weight: .medium)
        chip.textColor = KitUI.text
        chip.backgroundColor = KitUI.surface
        chip.textAlignment = .center
        chip.layer.cornerRadius = Kit.radiusControl
        chip.layer.cornerCurve = .continuous
        chip.layer.masksToBounds = true
        chip.isHidden = true
        chip.isUserInteractionEnabled = false
        chip.accessibilityLabel = "Dragging"
    }

    func showRing(at point: CGPoint, progress: CGFloat) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        ring.position = point
        ring.strokeEnd = min(max(progress, 0), 1)
        ring.isHidden = false
        CATransaction.commit()
    }

    func hideRing() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        ring.isHidden = true
        CATransaction.commit()
    }

    /// A circle where a click landed, there at once and fading on the
    /// kit's curve (brand/README.md, "Motion": nothing grows).
    func mark(at point: CGPoint) {
        let dot = CAShapeLayer()
        let r = Self.markRadius
        dot.path = UIBezierPath(ovalIn: CGRect(x: -r, y: -r, width: r * 2, height: r * 2)).cgPath
        dot.fillColor = UIColor.white.withAlphaComponent(0.35).cgColor
        dot.strokeColor = UIColor.white.withAlphaComponent(0.8).cgColor
        dot.lineWidth = 1.5
        dot.position = point
        dot.opacity = 0
        layer.addSublayer(dot)

        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.9
        fade.toValue = 0
        fade.duration = MotionKind.enter.seconds
        fade.timingFunction = Motion.timing
        CATransaction.begin()
        CATransaction.setCompletionBlock { dot.removeFromSuperlayer() }
        dot.add(fade, forKey: "mark")
        CATransaction.commit()
    }

    /// Where the chip sits: the top middle of `area`.
    func placeChip(in area: CGRect) {
        let size = CGSize(width: chip.intrinsicContentSize.width + 28, height: 28)
        chip.frame = CGRect(x: area.midX - size.width / 2, y: area.minY + 8, width: size.width, height: size.height)
    }
}

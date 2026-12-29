import GameController
import SwiftUI
import UIKit

/// Whether a hardware keyboard is attached, which puts the deck's keys
/// away and leaves its trackpad. The simulator always reports its Mac's
/// keyboard, so there `-PaceDeckKeyboard YES` (debug builds) stands in.
@MainActor
final class DeckHardwareKeyboard: ObservableObject {
    @Published private(set) var attached = false
    private var watchers: [NSObjectProtocol] = []

    init() {
        refresh()
        for name in [NSNotification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect] {
            watchers.append(
                NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.refresh() }
                })
        }
    }

    deinit {
        for watcher in watchers { NotificationCenter.default.removeObserver(watcher) }
    }

    private func refresh() {
        attached = Self.isAttached
    }

    /// Whether one is attached now.
    static var isAttached: Bool {
        #if DEBUG
            if UserDefaults.standard.bool(forKey: "PaceDeckKeyboard") { return true }
        #endif
        return KeyboardFollowsFields.hardwareKeyboard
    }
}

/// The room under the crease of a phone stood up like a laptop, as a
/// MacBook's deck: a keyboard and a trackpad centered below it. Where
/// every key goes, and what it sends, is the core's (`laptopDeck`,
/// `Typing.deckPress`); this draws them and reads the fingers. The key in
/// Touch ID's place opens the session's controls, so the picture above
/// has nothing on it.
struct Deck: View {
    @ObservedObject var model: SessionModel
    @StateObject private var hardware = DeckHardwareKeyboard()

    var body: some View {
        DeckSurface(model: model, attached: hardware.attached)
            .onAppear {
                // The deck is the keyboard now.
                model.onDeck = true
                model.keyboardUp = false
            }
            .onDisappear { model.onDeck = false }
    }
}

private struct DeckSurface: UIViewRepresentable {
    @ObservedObject var model: SessionModel
    let attached: Bool

    func makeUIView(context: Context) -> DeckView {
        let model = model
        let view = DeckView(
            field: { [weak model] in model?.streamView?.keyboard },
            sessionKey: { [weak model] in model?.barUnfolded.toggle() })
        model.stream().addTrackpad(to: view.pad)
        return view
    }

    func updateUIView(_ view: DeckView, context: Context) {
        var live = false
        if case .connected = model.phase { live = model.quiet == nil }
        view.show(hostOS: model.hostOS, attached: attached, live: live)
    }
}

/// The deck under a terminal on a phone stood up like a laptop: the same
/// keys, typing into the shell, with no session key (a terminal has no
/// Session Bar); the trackpad scrolls the scrollback, as a laptop's does
/// in a terminal. A hardware keyboard leaves the trackpad.
struct TerminalDeck: View {
    @ObservedObject var tab: TerminalTab
    let hostOS: String
    @StateObject private var hardware = DeckHardwareKeyboard()

    var body: some View {
        // The terminal itself keeps the phone's keyboard away while the
        // keys are here (`TerminalPane`).
        TerminalDeckSurface(tab: tab, hostOS: hostOS, attached: hardware.attached)
    }
}

private struct TerminalDeckSurface: UIViewRepresentable {
    @ObservedObject var tab: TerminalTab
    let hostOS: String
    let attached: Bool

    func makeUIView(context: Context) -> DeckView {
        let tab = tab
        let view = DeckView(field: { [weak tab] in tab?.view?.keyboard }, sessionKey: nil)
        view.pad.accessibilityHint = "Drag to scroll back through what the terminal showed."
        view.onPadAttach = { [weak tab] pad in tab?.view?.scrolls(from: pad) }
        return view
    }

    func updateUIView(_ view: DeckView, context: Context) {
        view.onPadAttach?(view.pad)
        view.show(hostOS: hostOS, attached: attached, live: tab.status.phase == .live)
    }
}

/// The deck drawn on its own, at a foldable's deck size, for the component
/// gallery: its keys press nothing and its trackpad moves nothing.
struct DeckPreview: UIViewRepresentable {
    let hostOS: String
    /// Under a computer's screen (the session key), or under a terminal.
    let sessionKey: Bool

    func makeUIView(context: Context) -> UIView {
        DeckView(field: { nil }, sessionKey: sessionKey ? {} : nil)
    }

    func updateUIView(_ view: UIView, context: Context) {
        (view as? DeckView)?.show(hostOS: hostOS, attached: false, live: true)
    }
}

/// The trackpad: a plain surface whose touches the session's stream view
/// reads as it reads trackpad mode's (`StreamView.addTrackpad`).
final class DeckPad: UIView {
    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        layer.cornerRadius = Kit.radiusPanel
        layer.cornerCurve = .continuous
        layer.borderWidth = Kit.border1
        isAccessibilityElement = true
        accessibilityLabel = "Trackpad"
        accessibilityHint =
            "One finger moves the pointer. Tap to click, tap with two fingers to right click, drag two fingers to scroll, touch and hold then move to drag."
        restyle(pressed: false)
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (self: DeckPad, _) in
            self.restyle(pressed: false)
        }
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    private func restyle(pressed: Bool) {
        backgroundColor = pressed ? KitUI.surfaceHover : KitUI.surface
        layer.borderColor = KitUI.borderStrong.resolvedColor(with: traitCollection).cgColor
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        restyle(pressed: true)
        super.touchesBegan(touches, with: event)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        restyle(pressed: false)
        super.touchesEnded(touches, with: event)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        restyle(pressed: false)
        super.touchesCancelled(touches, with: event)
    }
}

/// A key for VoiceOver, which presses it without a touch.
private final class KeyElement: UIAccessibilityElement {
    var press: (() -> Void)?

    override func accessibilityActivate() -> Bool {
        press?()
        return true
    }
}

/// The keyboard and the trackpad. One view reads every finger on the keys,
/// so fast typing rolls from key to key and a modifier can be held while
/// another key is pressed, as on a real keyboard.
private final class DeckView: UIView {
    /// The keyboard field the keys type into: the session's or the
    /// terminal's.
    private let field: () -> KeyboardField?
    /// What the key in Touch ID's place does; no such key when nil.
    private let sessionKey: (() -> Void)?
    let pad = DeckPad()
    /// Makes the trackpad scroll a terminal, once its view is there.
    var onPadAttach: ((UIView) -> Void)?
    private var keys: [DeckKey] = []
    private var frames: [CGRect] = []
    private var hostOS = ""
    private var attached = false
    private var live = false
    private var latched: Set<UInt16> = []
    private var laidOut: (size: CGSize, inset: CGFloat, hostOS: String, attached: Bool)?

    /// A finger on a key.
    private struct Hold {
        let index: Int
        /// The keys latched when it came down, for a key that repeats.
        let latched: Set<UInt16>
        var repeated = false
        /// A modifier held while another key was pressed: lifting it lets
        /// go, rather than leaving it latched.
        var chorded = false
    }

    private var holds: [ObjectIdentifier: Hold] = [:]
    private var repeating: ObjectIdentifier?
    private var repeatTimer: Timer?

    private var keyboardField: KeyboardField? { field() }

    init(field: @escaping () -> KeyboardField?, sessionKey: (() -> Void)?) {
        self.field = field
        self.sessionKey = sessionKey
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        isOpaque = true
        contentMode = .redraw
        addSubview(pad)
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (self: DeckView, _) in
            self.setNeedsDisplay()
        }
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    func show(hostOS: String, attached: Bool, live: Bool) {
        let lampChanged = live != self.live
        self.hostOS = hostOS
        self.attached = attached
        self.live = live
        relayout()
        if lampChanged, let i = keys.firstIndex(where: { $0.action == .session }) { redraw(i) }
        syncLatched()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        relayout()
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        setNeedsLayout()
    }

    /// Asks the core for the deck when anything it depends on changed.
    private func relayout() {
        guard bounds.width > 0, bounds.height > 0 else { return }
        let inset = window?.safeAreaInsets.bottom ?? 0
        if let was = laidOut, was.size == bounds.size, was.inset == inset, was.hostOS == hostOS,
            was.attached == attached
        {
            return
        }
        laidOut = (bounds.size, inset, hostOS, attached)
        endHolds()
        let deck = laptopDeck(
            hostOs: hostOS, width: Double(bounds.width), height: Double(bounds.height),
            bottomInset: Double(inset), keyboardAttached: attached, sessionKey: sessionKey != nil)
        keys = deck.keys
        frames = deck.keys.map { CGRect(x: $0.x, y: $0.y, width: $0.width, height: $0.height) }
        let t = deck.trackpad
        pad.frame = CGRect(x: t.x, y: t.y, width: t.width, height: t.height)
        accessibilityElements = keys.indices.map(element) + [pad]
        setNeedsDisplay()
    }

    private func element(_ i: Int) -> KeyElement {
        let element = KeyElement(accessibilityContainer: self)
        element.accessibilityLabel = keys[i].spoken
        element.accessibilityTraits = .keyboardKey
        element.accessibilityFrameInContainerSpace = frames[i]
        element.press = { [weak self] in
            guard let self, i < self.keys.count else { return }
            if self.actsOnTouch(i) { self.send(i) } else { self.fire(i, holding: nil) }
        }
        return element
    }

    // MARK: Fingers

    private func keyIndex(at point: CGPoint) -> Int? {
        // The gaps between keys belong to the nearest one.
        frames.firstIndex { $0.insetBy(dx: -2, dy: -2).contains(point) }
    }

    private func isModifier(_ i: Int) -> Bool {
        switch keys[i].action {
        case .modifier, .function: return true
        default: return false
        }
    }

    /// Modifiers and Caps Lock act as the finger lands, so a modifier is
    /// down before the key it is held for.
    private func actsOnTouch(_ i: Int) -> Bool {
        if case .capsLock = keys[i].action { return true }
        return isModifier(i)
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches {
            guard let i = keyIndex(at: touch.location(in: self)) else { continue }
            let id = ObjectIdentifier(touch)
            // A keystroke does not buzz; a key that latches does.
            if isModifier(i) { Haptic.selection() }
            holds[id] = Hold(index: i, latched: keyboardField?.latched ?? [])
            if actsOnTouch(i) { send(i) }
            if keys[i].repeats { startRepeat(id) }
            redraw(i)
        }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches {
            let id = ObjectIdentifier(touch)
            guard let hold = holds.removeValue(forKey: id) else { continue }
            if repeating == id { stopRepeat() }
            let i = hold.index
            if isModifier(i) {
                if hold.chorded, let usage = keys[i].lights, keyboardField?.latched.contains(usage) == true { send(i) }
            } else if !actsOnTouch(i), !hold.repeated,
                frames[i].insetBy(dx: -24, dy: -24).contains(touch.location(in: self))
            {
                fire(i, holding: keys[i].repeats ? hold.latched : nil)
            }
            redraw(i)
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches {
            let id = ObjectIdentifier(touch)
            guard let hold = holds.removeValue(forKey: id) else { continue }
            if repeating == id { stopRepeat() }
            redraw(hold.index)
        }
    }

    private func endHolds() {
        stopRepeat()
        holds.removeAll()
    }

    private func startRepeat(_ id: ObjectIdentifier) {
        stopRepeat()
        repeating = id
        repeatTimer = Timer.scheduledTimer(withTimeInterval: KeyCapButton.repeatDelay, repeats: false) {
            [weak self] _ in
            guard let self, var hold = self.holds[id] else { return }
            hold.repeated = true
            self.holds[id] = hold
            self.fire(hold.index, holding: hold.latched)
            self.repeatTimer = Timer.scheduledTimer(withTimeInterval: KeyCapButton.repeatInterval, repeats: true) {
                [weak self] _ in
                guard let self, let hold = self.holds[id] else { return }
                self.fire(hold.index, holding: hold.latched)
            }
        }
    }

    private func stopRepeat() {
        repeatTimer?.invalidate()
        repeatTimer = nil
        repeating = nil
    }

    // MARK: Keys

    /// Tells the core about a key, without touching any held modifier.
    private func send(_ i: Int) {
        keyboardField?.deckPress(keys[i].action)
        syncLatched()
    }

    /// A key that does something: the session's controls, or a press that
    /// uses up the latched keys. A modifier still held down is latched
    /// again, so Cmd held through C and then V is two combinations.
    private func fire(_ i: Int, holding: Set<UInt16>?) {
        if case .session = keys[i].action {
            sessionKey?()
            return
        }
        guard let field = keyboardField else { return }
        field.deckPress(keys[i].action, holding: holding)
        for (id, hold) in holds where isModifier(hold.index) {
            holds[id]?.chorded = true
            if let usage = keys[hold.index].lights, !field.latched.contains(usage) {
                field.deckPress(keys[hold.index].action)
            }
        }
        syncLatched()
    }

    private func syncLatched() {
        let now = keyboardField?.latched ?? []
        guard now != latched else { return }
        let changed = now.symmetricDifference(latched)
        latched = now
        for (i, key) in keys.enumerated() {
            guard let usage = key.lights, changed.contains(usage) else { continue }
            redraw(i)
            let element = accessibilityElements?[i] as? KeyElement
            element?.accessibilityValue = now.contains(usage) ? "Latched" : nil
        }
    }

    // MARK: Drawing

    private func redraw(_ i: Int) {
        setNeedsDisplay(frames[i].insetBy(dx: -1, dy: -1))
    }

    override func draw(_ rect: CGRect) {
        KitUI.background.setFill()
        UIRectFill(rect)
        for i in keys.indices where frames[i].intersects(rect) { draw(key: i) }
    }

    /// A key cap (brand/README.md, "Key Cap"): the surface inside one
    /// outline, 1 point at the top and sides and 2 at the bottom, 4
    /// corner; latched, the accent-soft fill; under a finger, the row
    /// hover.
    private func draw(key i: Int) {
        let key = keys[i]
        let r = frames[i]
        let lit = key.lights.map(latched.contains) ?? false
        let down = holds.values.contains { $0.index == i }
        KitUI.borderStrong.setFill()
        UIBezierPath(roundedRect: r, cornerRadius: Kit.radiusKey).fill()
        let face = CGRect(x: r.minX + 1, y: r.minY + 1, width: r.width - 2, height: r.height - 3)
        (down ? KitUI.rowHover : lit ? KitUI.accentSoft : KitUI.surface).setFill()
        UIBezierPath(roundedRect: face, cornerRadius: Kit.radiusKey - 1).fill()

        if case .session = key.action {
            let d = Kit.lamp
            (live ? KitUI.live : KitUI.warning).setFill()
            UIBezierPath(ovalIn: CGRect(x: face.midX - d / 2, y: face.midY - d / 2, width: d, height: d)).fill()
            return
        }
        let color = lit ? KitUI.accentText : KitUI.text
        if let shift = key.shiftTitle {
            // Two legends never touch: each at most a third of the face,
            // the shifted one centered at 30% of it, the plain one at 70%
            // (brand/README.md, the laptop deck's exception to 44).
            let h = face.height
            let small = Self.small.withSize(min(Self.small.pointSize, h * 0.32))
            let character = Self.character.withSize(min(Self.character.pointSize, h * 0.38))
            legend(shift, small, KitUI.muted, CGRect(x: face.minX, y: face.minY + h * 0.3 - h / 4, width: face.width, height: h / 2))
            legend(key.title, character, color, CGRect(x: face.minX, y: face.minY + h * 0.7 - h / 4, width: face.width, height: h / 2))
        } else {
            legend(key.title, key.word ? Self.small : Self.character, color, face)
        }
    }

    // A cap has a fixed size, so its legends do not grow with Text Size.
    private static let character =
        UIFont(name: TypeStyle.keyCap.spec.face.rawValue, size: TypeStyle.keyCap.spec.size)
        ?? .systemFont(ofSize: TypeStyle.keyCap.spec.size, weight: .medium)
    private static let small =
        UIFont(name: TypeStyle.keyName.spec.face.rawValue, size: TypeStyle.keyName.spec.size)
        ?? .systemFont(ofSize: TypeStyle.keyName.spec.size, weight: .medium)

    private func legend(_ text: String, _ font: UIFont, _ color: UIColor, _ box: CGRect) {
        guard !text.isEmpty else { return }
        let string = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: color])
        let size = string.size()
        string.draw(at: CGPoint(x: box.midX - size.width / 2, y: box.midY - size.height / 2))
    }
}

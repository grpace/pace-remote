import AVFoundation
import UIKit

/// How touches drive the remote pointer.
enum TouchMode: String {
    /// You touch where you want the pointer.
    case direct
    /// The screen is a trackpad: one finger steers the pointer.
    case trackpad

    /// What this device used last, or what suits it: trackpad on a phone,
    /// where fingers are large next to a desktop's controls; direct on an
    /// iPad.
    static var remembered: TouchMode {
        if let raw = UserDefaults.standard.string(forKey: "touchMode"), let mode = TouchMode(rawValue: raw) {
            return mode
        }
        return UIDevice.current.userInterfaceIdiom == .phone ? .trackpad : .direct
    }

    func remember() {
        UserDefaults.standard.set(rawValue, forKey: "touchMode")
    }
}

/// The remote desktop and the touches on it.
///
/// One transform serves drawing and input: `pictureRect`, where the stream
/// sits in this view. The video layer's frame is that rectangle, and every
/// touch is turned into a fraction of the stream through the same
/// rectangle, so a tap lands where it appears at any zoom.
final class StreamView: UIView, UIPointerInteractionDelegate, UIGestureRecognizerDelegate {
    let displayLayer = AVSampleBufferDisplayLayer()
    /// The picture at another size than the stream's, over the display
    /// layer's.
    let sharp = SharpPicture()
    private let cursorLayer = CALayer()
    /// Sends input; nil once the session has ended.
    var session: () -> Session? = { nil }
    /// The keyboard, so hardware key presses reach the host from here too.
    let keyboard = KeyboardField()
    /// Told how tall the typing preview stands while it shows (0 when it
    /// does not), so what floats over the picture keeps above it.
    var onTypingBar: ((CGFloat) -> Void)?
    /// The typing preview, which holds `keyboard`, on the on-screen
    /// keyboard while it is up.
    private lazy var typingBar = TypingBar(field: keyboard)

    var mode = TouchMode.direct {
        didSet {
            guard mode != oldValue else { return }
            if feed != nil { configureGestures() }
            showCursorIfNeeded()
            centerPointer()
        }
    }

    /// The decoded picture's size in pixels. Zero until the first frame.
    private(set) var pictureSize = CGSize.zero
    /// The full-size picture the view was last set up for. A picture the
    /// host made smaller for a slow network, and its return to this size,
    /// keep the zoom and the place the person moved to: the picture is
    /// drawn scaled up where the full-size one was.
    private var fullPictureSize = CGSize.zero

    /// A decoded picture of a new size: `reduced` when the host made it
    /// smaller than its full size for the network.
    func setPicture(size: CGSize, reduced: Bool) {
        guard size != pictureSize else { return }
        let first = pictureSize == .zero
        pictureSize = size
        TouchTrace.log("picture", "w=\(Int(size.width)) h=\(Int(size.height)) reduced=\(reduced ? 1 : 0)")
        if first || !(reduced || size == fullPictureSize) {
            resetZoom()
        } else {
            setNeedsLayout()
        }
        if !reduced { fullPictureSize = size }
        if first {
            layoutIfNeeded()
            showCursorIfNeeded()
            centerPointer()
            // The session's first picture fades in from the ground; every
            // later one is there at once (brand/README.md, "Motion").
            CATransaction.begin()
            CATransaction.setAnimationDuration(
                Appearance.reducedNow ? Motion.reducedMs / 1000 : MotionKind.enter.seconds)
            CATransaction.setAnimationTimingFunction(Motion.timing)
            displayLayer.opacity = 1
            CATransaction.commit()
        }
    }

    /// In an all-monitors picture, where each monitor sits (fractions of
    /// the picture) and the one the view starts on; nil for one monitor.
    var monitorPlaces: (places: [CGRect], start: Int)? {
        didSet {
            guard oldValue?.places != monitorPlaces?.places || oldValue?.start != monitorPlaces?.start else { return }
            resetZoom()
        }
    }

    /// Whether two fingers held on the picture switch between one monitor
    /// and all of them (the host can show both, and the choice is ours).
    var picksMonitors = false {
        didSet { if feed != nil, picksMonitors != oldValue { configureGestures() } }
    }
    /// Two fingers were held still on the picture, at this fraction of it.
    var onMonitorHold: ((CGPoint) -> Void)?
    /// A tap or click reached the computer, at this fraction of the
    /// picture.
    var onClicked: ((CGPoint) -> Void)?

    /// Where the host says text is being typed (the caret or the field),
    /// as fractions of the stream, when a focus hint said so. Without one,
    /// the pointer stands for it: the tap or click that chose the field
    /// landed there.
    var focus: CGRect? {
        didSet {
            guard focus != oldValue else { return }
            // Another field, or the caret moving on: kept in view again,
            // even after the person moved the view.
            if focus != nil { typingPanned = false }
            keepTypingInView()
        }
    }

    /// Room kept at the bottom for the folded Session Bar while it sits at
    /// its home there: the pill's height and 8 above and below it. The
    /// picture ends above it, so the pill never covers the last line (a
    /// terminal's prompt); with the keyboard up it is kept above the key
    /// row, where the pill then sits. 0 once the pill is dragged away.
    var pillReserve: CGFloat = 0 {
        didSet {
            guard pillReserve != oldValue else { return }
            setNeedsLayout()
        }
    }

    /// While the touch controller is up over the picture: the room a
    /// picture of this size is fitted in, between its controls, in this
    /// view's points; nil for the whole view.
    var padRoom: ((CGSize) -> CGRect?)? {
        didSet { setNeedsLayout() }
    }

    /// The touch controller's controls moved: the picture's room may have.
    /// `toggled`: it came or went, a new grip, so the picture is fitted to
    /// its room again whatever was zoomed before.
    func padChanged(toggled: Bool = false) {
        if toggled { padToggled = true }
        setNeedsLayout()
    }

    private var padToggled = false

    /// The picture sits on the crease, as a laptop's screen sits on its
    /// hinge, with what is left of the lid above it.
    var restsOnHinge = false {
        didSet {
            guard restsOnHinge != oldValue else { return }
            setNeedsLayout()
        }
    }

    /// 1 shows the whole picture; more magnifies it.
    private var zoom: CGFloat = 1
    /// The most a pinch magnifies: 8, or twice the start view of a wide
    /// all-monitors picture, which starts magnified more than one monitor.
    private var zoomLimit: CGFloat = 8
    /// Where the zoomed picture's top-left corner sits in this view.
    private var zoomOrigin = CGPoint.zero
    /// The person zoomed or moved the view since it was last set up: a
    /// change of the room it has (a rotation, the safe area, the pill's
    /// place) then keeps what they were looking at instead of starting
    /// over.
    private var viewMoved = false
    /// The person moved the view while the keyboard was up: what is typed
    /// into is no longer kept in view, and the view stays theirs when the
    /// keyboard goes down.
    private var typingPanned = false
    /// The view when the keyboard came up, which comes back when it goes
    /// down unless the person moved it meanwhile.
    private var beforeTyping: (zoom: CGFloat, origin: CGPoint)?
    /// While the keyboard is up, how far a picture fitted whole is raised:
    /// it keeps its size, and only rises as far as what is typed into
    /// needs to clear the keyboard.
    private var typingLift: CGFloat = 0
    /// The room the picture had at the last layout, the fitted picture's
    /// width then, and the stream point at its middle.
    private var lastLayout: (area: CGRect, baseWidth: CGFloat, center: CGPoint)?
    private var cursorHotspot = CGPoint.zero
    private var cursorPixelSize = CGSize.zero
    private var hasHostCursor = false
    /// Where this device last put the pointer, as a fraction of the
    /// stream.
    private var pointer = CGPoint(x: 0.5, y: 0.5)
    /// Where the pointer is drawn this display frame, as the shared core
    /// says (`pointerDrawn`): where this device steered it, along its path,
    /// or where the computer says it is once someone else moved it. Nil
    /// while neither is known, when it is drawn at `pointer`.
    private var drawnPointer: CGPoint?
    /// When this device last steered the pointer: the view follows a
    /// pointer it steers, not one someone else moves.
    private var steeredAt: CFTimeInterval = 0
    /// The pointer moved, to this fraction of the stream: for a picture
    /// drawn somewhere else (a display plugged into the device).
    var onPointer: ((CGPoint) -> Void)?
    /// A finger came down on the picture: among screens side by side,
    /// this one has the keys now.
    var onTouched: (() -> Void)?
    /// A swipe in from the left (-1) or the right (1) edge of the screen.
    var onEdgeSwipe: ((Int) -> Void)?
    /// Whether edge swipes are taken: while more than one thing is open
    /// on a phone. Off, a drag from the edge is the picture's own.
    var edgeSwipes = false {
        didSet { if feed != nil, edgeSwipes != oldValue { configureGestures() } }
    }

    /// The picture is drawn on a display plugged into the device, not
    /// here: this view is its trackpad (one finger steers, whatever the
    /// touch mode), draws nothing, and leaves the size asked of the host
    /// to that display.
    var projecting = false {
        didSet {
            guard projecting != oldValue else { return }
            displayLayer.isHidden = projecting
            showOrHidePointer()
            if feed != nil { configureGestures() }
            if !projecting {
                showCursorIfNeeded()
                setNeedsLayout()
            }
        }
    }
    private var pinchStart: (zoom: CGFloat, anchor: CGPoint)?
    private var scrollRemainder = CGPoint.zero

    // Fingers go through the recognizer every device shares (`TouchFeed`,
    // `pace-client`'s `touch.rs`), which says what to send and draw. The
    // recognizers below are only for a mouse or trackpad attached to an
    // iPad.
    private var feed: TouchFeed!
    /// The trackpad under the crease of a phone stood up like a laptop.
    private var deckFeed: TouchFeed?
    private let marks = TouchMarks()
    private var hover: UIHoverGestureRecognizer!
    /// The mouse's buttons down on the computer, and those of them UIKit's
    /// pointer touches named.
    private var mouseHeld = Set<MouseButton>()
    private var maskHeld = Set<MouseButton>()
    /// The window's size in pixels changed (a rotation, another screen):
    /// width and height as the picture is shown now.
    var onDisplaySize: ((UInt32, UInt32) -> Void)?
    private var reportedDisplay: (UInt32, UInt32)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = KitUI.pictureGround
        displayLayer.videoGravity = .resize
        displayLayer.backgroundColor = UIColor.black.cgColor
        // Clear until the session's first picture, which fades in
        // (`setPicture`).
        displayLayer.opacity = 0
        layer.addSublayer(displayLayer)
        displayLayer.addSublayer(sharp.layer)
        cursorLayer.isHidden = true
        cursorLayer.magnificationFilter = .nearest
        layer.addSublayer(cursorLayer)
        if TouchTrace.on {
            TouchTrace.log("view", "")
            // Each display frame: where the pointer's layer is set, and
            // where what is drawn of it is (they differ by a move made this
            // frame and not yet committed, or while it animates).
            var heard: (UInt16, UInt64)?
            TouchTrace.probe = { [weak self] in
                guard let self else { return "" }
                // The computer's word on its pointer, each datagram once
                // (it sends one at most every 16 ms; a frame is 8 or 16).
                if let h = self.session()?.pointerHeard(), heard.map({ $0 != (h.seq, h.toldUs) }) ?? true {
                    heard = (h.seq, h.toldUs)
                    TouchTrace.log(
                        "heard",
                        "seq=\(h.seq) shown=\(h.shown ? 1 : 0) x=\(TouchTrace.frac(h.x)) y=\(TouchTrace.frac(h.y)) "
                            + "told_us=\(h.toldUs) own_us=\(h.ownUs)")
                }
                let model = self.cursorLayer.frame.origin
                let shown = self.cursorLayer.presentation()?.frame.origin ?? model
                return "cx=\(TouchTrace.f(model.x)) cy=\(TouchTrace.f(model.y)) "
                    + "sx=\(TouchTrace.f(shown.x)) sy=\(TouchTrace.f(shown.y)) hidden=\(self.cursorLayer.isHidden ? 1 : 0)"
            }
        }
        layer.addSublayer(marks.layer)
        addSubview(marks.chip)
        // Over everything else, resting on the keyboard and its key row.
        typingBar.translatesAutoresizingMaskIntoConstraints = false
        addSubview(typingBar)
        NSLayoutConstraint.activate([
            typingBar.leadingAnchor.constraint(equalTo: leadingAnchor),
            typingBar.trailingAnchor.constraint(equalTo: trailingAnchor),
            typingBar.bottomAnchor.constraint(equalTo: keyboardLayoutGuide.topAnchor),
        ])
        typingBar.onChange = { [weak self] in
            guard let self else { return }
            self.setNeedsLayout()
            self.layoutIfNeeded()
            self.keepTypingInView()
            self.onTypingBar?(self.typingBar.shown ? self.typingBar.bounds.height : 0)
        }
        installGestures()
        // An iPad's own pointer hides over the desktop: the remote one is
        // drawn instead.
        addInteraction(UIPointerInteraction(delegate: self))
        // The picture moves above the on-screen keyboard while it is up,
        // and what is being typed into stays in view.
        for name in [UIResponder.keyboardDidChangeFrameNotification, UIResponder.keyboardDidHideNotification] {
            NotificationCenter.default.addObserver(
                forName: name, object: nil, queue: .main
            ) { [weak self] _ in
                self?.setNeedsLayout()
                self?.layoutIfNeeded()
                self?.keepTypingInView()
            }
        }
        // A system shortcut (Cmd+Tab, Cmd+H, Cmd+Space) takes the keyboard
        // before its keys go up: let go of everything on the host now, not
        // after its silence timer.
        NotificationCenter.default.addObserver(
            forName: UIApplication.willResignActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.keyboard.releaseHeldKeys()
                self.feed.releaseAll()
                self.deckFeed?.releaseAll()
                self.releaseMouseButtons()
            }
        }
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    // MARK: The Transform

    /// What can be seen: the view, less the on-screen keyboard and the
    /// typing preview on it when up, and less the folded Session Bar's
    /// room at the bottom of what is left.
    /// Zoomed in, the pill's room stays out of it wherever the pill sits,
    /// so the picture's last line can be moved above the pill; fitted
    /// whole, only where the room is kept for it, or while the keyboard
    /// is up, when the pill rests on it and a field raised above the
    /// keyboard must clear it too.
    private var visibleArea: CGRect {
        var area = bounds
        let keyboardTop = typingBar.shown ? typingBar.frame.minY : keyboardLayoutGuide.layoutFrame.minY
        var bottom = area.maxY
        var typing = false
        if keyboard.isFirstResponder, keyboardTop > area.minY, keyboardTop < area.maxY {
            bottom = keyboardTop
            typing = true
        }
        // While typing, only where that leaves a line or two of the picture
        // to see: on a phone held sideways the keyboard leaves little more
        // than the pill.
        let roomy = !typing || bottom - pillReserve - area.minY >= 40
        let pill = (zoom > 1 || keepsPillRoom || typing) && roomy ? pillReserve : 0
        area.size.height = max(0, bottom - pill - area.minY)
        return area
    }

    /// Whether the picture's room ends above the folded Session Bar: where
    /// that costs the picture nothing (held upright, a wide picture is
    /// narrower than its room and the room under it is empty anyway).
    /// Where it would make the picture smaller (held sideways), the picture
    /// takes the whole height, and the pill floats over its foot and rests
    /// out of sight as it does in full screen.
    private var keepsPillRoom: Bool {
        guard pillReserve > 0, pictureSize.width > 0, pictureSize.height > 0 else { return true }
        let whole = bounds.inset(by: safeAreaInsets)
        var kept = whole
        kept.size.height = max(0, min(whole.maxY, bounds.maxY - pillReserve) - whole.minY)
        func scale(_ r: CGRect) -> CGFloat { min(r.width / pictureSize.width, r.height / pictureSize.height) }
        return scale(kept) >= scale(whole) - 0.0001
    }

    /// The room the picture is fitted in: the safe area, ending above the
    /// folded Session Bar's room where that costs nothing; with the touch
    /// controller up, the room between its controls where it has one.
    private var contentArea: CGRect {
        if pictureSize.width > 0, let room = padRoom?(pictureSize) { return room }
        if let glass = wholeGlass { return glass }
        if restsOnHinge { return lidRoom }
        var area = bounds.inset(by: safeAreaInsets)
        if keepsPillRoom {
            let bottom = min(area.maxY, bounds.maxY - pillReserve)
            area.size.height = max(0, bottom - area.minY)
        }
        return area
    }

    /// A laptop's lid: the picture sits in a bezel, 8 from the display's
    /// sides and top (the system's bar where that is taller), and rests on
    /// the hinge, as a laptop's screen does (brand/README.md, "Shape and
    /// Space"). Its top corners turn with the display's (`layoutSubviews`).
    private var lidRoom: CGRect {
        let bezel = Kit.s8
        let top = max(safeAreaInsets.top, bezel)
        return CGRect(
            x: bezel, y: top, width: max(0, bounds.width - 2 * bezel), height: max(0, bounds.height - top))
    }

    /// The picture's corners on a laptop's lid: concentric with the
    /// display's where they lie inside its curve, square on the hinge.
    private func roundLid() {
        guard restsOnHinge, zoom <= 1, let window else {
            displayLayer.cornerRadius = 0
            displayLayer.masksToBounds = false
            return
        }
        let corners = Kit.edgeCorners(of: convert(pictureRect, to: window), radius: 0)
        let radius = max(corners.topLeading, corners.topTrailing)
        displayLayer.cornerRadius = radius
        displayLayer.cornerCurve = .continuous
        displayLayer.maskedCorners = [.layerMinXMinYCorner, .layerMaxXMinYCorner]
        displayLayer.masksToBounds = radius > 0
    }

    /// The whole view, when it covers the display (full screen) and the
    /// picture has the display's own shape, as an added screen made for
    /// this device does: drawn under the system's bars and cut by its
    /// corners, as a monitor's picture fills its glass, instead of fitted
    /// a little smaller inside the safe area with bars around it.
    private var wholeGlass: CGRect? {
        guard pictureSize.width > 0, pictureSize.height > 0, bounds.width > 0, bounds.height > 0,
            let screen = window?.windowScene?.screen,
            abs(bounds.width - screen.bounds.width) < 1, abs(bounds.height - screen.bounds.height) < 1
        else { return nil }
        let shape = (pictureSize.width / pictureSize.height) / (bounds.width / bounds.height)
        return abs(shape - 1) < 0.01 ? bounds : nil
    }

    /// The whole picture fitted in `area`, centered (on a laptop's lid,
    /// at its bottom edge).
    private func fit(in area: CGRect) -> CGRect {
        guard pictureSize.width > 0, pictureSize.height > 0, area.width > 0, area.height > 0 else { return .zero }
        let scale = min(area.width / pictureSize.width, area.height / pictureSize.height)
        let size = CGSize(width: pictureSize.width * scale, height: pictureSize.height * scale)
        return CGRect(
            x: area.midX - size.width / 2,
            y: restsOnHinge ? area.maxY - size.height : area.midY - size.height / 2,
            width: size.width, height: size.height)
    }

    /// The whole picture fitted inside the content area: what zoom
    /// multiplies, so a zoomed picture keeps its size when the keyboard
    /// comes and goes.
    private var baseFit: CGRect { fit(in: contentArea) }

    /// The whole picture fitted inside the content area. The keyboard does
    /// not shrink it, which on a phone held sideways left a sliver: it
    /// keeps its size and is raised as far as typing needs (`typingLift`).
    private var fitRect: CGRect { baseFit.offsetBy(dx: 0, dy: -typingLift) }

    /// The most a picture fitted whole is raised: until its foot meets the
    /// top of the keyboard.
    private var typingLiftLimit: CGFloat { max(0, baseFit.maxY - visibleArea.maxY) }

    /// Moves the picture by `pan`: a zoomed one anywhere that keeps it
    /// covering what can be seen, one fitted whole only up and down, and
    /// only while the keyboard covers part of it.
    private func movePicture(by pan: CGPoint) {
        if zoom > 1 {
            zoomOrigin.x += pan.x
            zoomOrigin.y += pan.y
            clampZoomOrigin()
        } else {
            typingLift = min(max(typingLift - pan.y, 0), typingLiftLimit)
        }
        setNeedsLayout()
        layoutIfNeeded()
    }

    private func viewArea(_ r: CGRect) -> ViewArea {
        ViewArea(x: Double(r.minX), y: Double(r.minY), width: Double(r.width), height: Double(r.height))
    }

    /// Where the stream is drawn, in this view's points.
    var pictureRect: CGRect {
        guard zoom > 1 else { return fitRect }
        let base = baseFit
        return CGRect(
            origin: zoomOrigin,
            size: CGSize(width: base.width * zoom, height: base.height * zoom))
    }

    /// A point in this view as a fraction of the stream, clamped to it.
    func fraction(at point: CGPoint) -> CGPoint {
        let r = pictureRect
        guard r.width > 0, r.height > 0 else { return CGPoint(x: 0.5, y: 0.5) }
        return CGPoint(
            x: min(max((point.x - r.minX) / r.width, 0), 1),
            y: min(max((point.y - r.minY) / r.height, 0), 1))
    }

    private func point(at fraction: CGPoint) -> CGPoint {
        let r = pictureRect
        return CGPoint(x: r.minX + fraction.x * r.width, y: r.minY + fraction.y * r.height)
    }

    /// The view a new picture starts with. In portrait a wide desktop
    /// fitted to the width is a thin strip, so it starts zoomed to fill the
    /// height instead, from its top-left corner, and is panned from there.
    ///
    /// Every monitor as one picture is wider still (three side by side
    /// fitted to a portrait phone are a sliver a tenth of its height), so
    /// it starts on one monitor: the one last shown alone, else the
    /// primary. In portrait that monitor's height fills the screen, from
    /// its top-left corner, and the rest is a pan away; in landscape the
    /// whole monitor fits, centered.
    private func resetZoom() {
        zoom = 1
        zoomLimit = 8
        viewMoved = false
        let area = contentArea
        let base = baseFit
        let portrait = area.height > area.width
        if let monitors = monitorPlaces, monitors.places.indices.contains(monitors.start), base.height > 0 {
            let place = monitors.places[monitors.start]
            let monitor = CGSize(width: base.width * place.width, height: base.height * place.height)
            var fill = area.height / monitor.height
            if !portrait { fill = min(fill, area.width / monitor.width) }
            if fill > 1.05 {
                zoom = fill
                zoomLimit = max(8, fill * 2)
                let size = CGSize(width: base.width * zoom, height: base.height * zoom)
                let corner = CGPoint(x: place.minX * size.width, y: place.minY * size.height)
                let shown = CGSize(width: place.width * size.width, height: place.height * size.height)
                zoomOrigin =
                    portrait
                    ? CGPoint(x: area.minX - corner.x, y: area.minY - corner.y)
                    : CGPoint(
                        x: area.midX - corner.x - shown.width / 2, y: area.midY - corner.y - shown.height / 2)
            }
        } else if portrait, base.height > 0, area.height / base.height > 1.05 {
            zoom = min(area.height / base.height, 8)
            zoomOrigin = CGPoint(x: area.minX, y: area.minY)
        }
        setNeedsLayout()
        // Part of it is out of sight: the person is told how to see it.
        if zoom > 1.05 { onOpenedZoomed?() }
    }

    /// Keeps a zoomed picture covering the view: it can be moved until an
    /// edge of the picture meets the same edge of the visible area.
    private func clampZoomOrigin() {
        let size = pictureRect.size
        let base = baseFit
        // On an axis where the picture is still smaller than the view, it
        // stays centered where the fitted picture is.
        func clamp(_ origin: CGFloat, _ size: CGFloat, _ low: CGFloat, _ length: CGFloat, _ centered: CGFloat) -> CGFloat {
            if size <= length { return centered }
            return min(max(origin, low + length - size), low)
        }
        let area = visibleArea
        zoomOrigin.x = clamp(zoomOrigin.x, size.width, area.minX, area.width, base.midX - size.width / 2)
        zoomOrigin.y = clamp(zoomOrigin.y, size.height, area.minY, area.height, base.midY - size.height / 2)
    }

    /// While the on-screen keyboard is up, what is being typed into stays
    /// where it is on the screen if it can be seen, or the picture moves
    /// the least that brings it above the keyboard and the typing bar
    /// (`keepFieldInView`, the same on every device): the field the host
    /// says has the focus, else the pointer, where the tap or click that
    /// chose it landed. Once the person moves the view themselves it is
    /// theirs until the keyboard goes down or the focus moves. When the
    /// keyboard goes down, the view from before it came up comes back,
    /// unless they moved it meanwhile.
    func keepTypingInView() {
        guard keyboard.isFirstResponder else {
            if let before = beforeTyping {
                beforeTyping = nil
                if !typingPanned {
                    zoom = before.zoom
                    zoomOrigin = before.origin
                }
                typingLift = 0
                setNeedsLayout()
                layoutIfNeeded()
            }
            typingPanned = false
            return
        }
        if beforeTyping == nil { beforeTyping = (zoom, zoomOrigin) }
        guard !typingPanned, pictureSize.width > 0 else { return }
        let r = pictureRect
        let target: CGRect
        if let focus {
            target = CGRect(
                x: r.minX + focus.minX * r.width, y: r.minY + focus.minY * r.height,
                width: focus.width * r.width, height: focus.height * r.height)
        } else {
            target = CGRect(origin: point(at: drawnPointer ?? pointer), size: .zero)
        }
        let pan = keepFieldInView(visible: viewArea(visibleArea), target: viewArea(target), unitsPerPoint: 1)
        guard pan.x != 0 || pan.y != 0 else { return }
        movePicture(by: CGPoint(x: pan.x, y: pan.y))
    }

    /// The person moved the view (a pinch, or steering the pointer out of
    /// view): a change of room keeps what they look at, and while typing
    /// what is typed into is no longer brought back into view.
    private func personMovedView() {
        viewMoved = true
        if keyboard.isFirstResponder { typingPanned = true }
        onPersonMoved?()
    }

    /// A new picture opened zoomed in, part of it out of sight.
    var onOpenedZoomed: (() -> Void)?
    /// The person dragged or pinched the picture.
    var onPersonMoved: (() -> Void)?
    /// The display refreshes: when the next refresh is on the glass, and
    /// the time between refreshes (`VideoDecoder.refresh`).
    var onRefresh: ((CFTimeInterval, CFTimeInterval) -> Void)?

    /// Holds a ProMotion screen at the rate the computer sends while the
    /// picture is in a window (`RefreshRate`).
    private let refresh = RefreshRate()
    /// The rate it is held at: what the session asks until the computer
    /// says what it sends (`SessionStats.panelFps`).
    private var panelFps = Int(PictureChoice.shared.maxFps)

    /// The rate the screen is asked for changed: the preset changed, or
    /// the computer sends at another rate.
    func setPanelFps(_ fps: Int) {
        var fps = fps
        #if DEBUG
            // `-PacePanelFps 30` holds the screen at that rate whatever
            // the computer sends, to see a slow stream on a fast screen
            // where the simulator's screen is 60 Hz.
            let forced = UserDefaults.standard.integer(forKey: "PacePanelFps")
            if forced > 0 { fps = forced }
        #endif
        guard fps > 0, fps != panelFps else { return }
        panelFps = fps
        if window != nil { refresh.hold(fps: fps) }
    }

    /// How often the screen refreshes now, while the picture is in a window.
    var screenRunsAt: Double? { window == nil ? nil : refresh.runsAt }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil {
            refresh.onFrame = { [weak self] now, target in
                self?.onRefresh?(target, target - now)
                self?.drawPointer(at: target)
            }
            refresh.hold(fps: panelFps)
            #if DEBUG
                startSteerTest()
            #endif
        } else {
            refresh.release()
        }
    }

    #if DEBUG
        private var steerTest: DispatchSourceTimer?

        /// `-PaceSteerTest YES` steers the pointer in circles as a finger
        /// would, samples every 8.3 ms as an iPhone's touches come, three
        /// seconds of steering then one still, for a rig whose simulator
        /// takes no synthetic touches. `-PaceTouchTrace YES` beside it
        /// records each frame's drawn pointer.
        private func startSteerTest() {
            guard steerTest == nil, UserDefaults.standard.bool(forKey: "PaceSteerTest") else { return }
            let timer = DispatchSource.makeTimerSource(queue: .main)
            let start = CACurrentMediaTime() + 3
            var last: CFTimeInterval = 0
            timer.schedule(deadline: .now() + 3, repeating: .microseconds(8333), leeway: .microseconds(500))
            timer.setEventHandler { [weak self] in
                MainActor.assumeIsolated {
                    guard let self, self.mode == .trackpad, self.pictureSize.width > 0 else { return }
                    let now = CACurrentMediaTime()
                    let t = now - start
                    defer { last = now }
                    guard last > 0, t.truncatingRemainder(dividingBy: 4) < 3 else { return }
                    // Around a circle 120 points across, once a second.
                    let dt = now - last
                    let a = 2 * Double.pi * t
                    let speed = 2 * Double.pi * 60
                    self.perform(.pointerBy(
                        dx: -sin(a) * speed * dt, dy: cos(a) * speed * dt, sinceMs: last * 1000, atMs: now * 1000))
                }
            }
            timer.resume()
            steerTest = timer
        }
    #endif

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let area = contentArea
        // The room changed (a rotation, the safe area, the pill's place):
        // a view the person never moved starts over for the new room; one
        // they zoomed or moved keeps its size on screen and what was in
        // the middle of it. Only a new picture or a new monitor layout
        // always starts over.
        if padToggled, pictureSize.width > 0, lastLayout?.area != area {
            padToggled = false
            viewMoved = false
        }
        if let last = lastLayout, last.area != area, pictureSize.width > 0 {
            if !viewMoved {
                resetZoom()
            } else if zoom > 1 {
                keepView(last, in: area)
            }
        }
        if zoom > 1 { clampZoomOrigin() }
        typingLift = min(typingLift, typingLiftLimit)
        displayLayer.frame = pictureRect
        roundLid()
        sharp.place(
            picture: pictureRect, visible: bounds, pixelsPerPoint: window?.windowScene?.screen.nativeScale ?? 0,
            size: pictureSize)
        marks.layer.frame = bounds
        placeCursor()
        CATransaction.commit()
        feed.gestures.setSurface(width: Double(bounds.width), height: Double(bounds.height))
        lastLayout = (area, baseFit.width, fraction(at: CGPoint(x: area.midX, y: area.midY)))
        reportDisplaySize()
    }

    /// After a change of room: the zoomed picture keeps its size on screen
    /// (as many stream pixels to a point) and the point that was in the
    /// middle of the room stays in the middle.
    private func keepView(_ last: (area: CGRect, baseWidth: CGFloat, center: CGPoint), in area: CGRect) {
        let base = baseFit
        guard base.width > 0, last.baseWidth > 0 else { return }
        zoom = min(max(zoom * last.baseWidth / base.width, 1), zoomLimit)
        guard zoom > 1 else { return }
        let size = CGSize(width: base.width * zoom, height: base.height * zoom)
        zoomOrigin = CGPoint(x: area.midX - last.center.x * size.width, y: area.midY - last.center.y * size.height)
    }

    /// Tells a new session the size again.
    func resendDisplaySize() {
        reportedDisplay = nil
        reportDisplaySize()
    }

    /// What the host is asked for: this view's pixels, long side across,
    /// in either orientation. In landscape that is the whole picture at one
    /// stream pixel per screen pixel. In portrait the picture starts zoomed
    /// so its height fills the screen, about twice the size it would be
    /// fitted; asking for that at one to one would be a picture twice as
    /// wide as the phone is tall, two thirds of it off screen, which a Mac
    /// host would answer with its whole Retina screen. One screen's worth
    /// of pixels instead: the zoomed portrait view is magnified, a little
    /// softer, and a turn of the phone changes nothing on the host.
    /// Whether the picture is a screen the computer made for this device.
    // Until the computer says otherwise it is the shape the hello gave,
    // so a session opening on an added screen never asks for another.
    var madeForThisDevice = true {
        didSet {
            if madeForThisDevice != oldValue { reportDisplaySize() }
        }
    }

    /// The whole screen in pixels, the way it is held: the size a screen
    /// made for this device gets (`reportDisplaySize`).
    var madeScreenPixels: CGSize? {
        guard let screen = window?.windowScene?.screen else { return nil }
        if restsOnHinge {
            let lid = lidRoom, scale = screen.nativeScale
            return CGSize(width: (lid.width * scale).rounded(), height: (lid.height * scale).rounded())
        }
        let n = screen.nativeBounds.size
        let (long, short) = (max(n.width, n.height), min(n.width, n.height))
        let upright = window?.windowScene?.effectiveGeometry.interfaceOrientation.isPortrait ?? false
        return upright ? CGSize(width: short, height: long) : CGSize(width: long, height: short)
    }

    private func reportDisplaySize() {
        guard !projecting, let screen = window?.windowScene?.screen, bounds.width > 0 else { return }
        let scale = screen.nativeScale
        let w = UInt32((bounds.width * scale).rounded())
        let h = UInt32((bounds.height * scale).rounded())
        // A made screen is the whole device's shape, the way it is held,
        // whatever size this window is: a window resized or a bar opened
        // must not make the computer remake it. Anything else is asked for
        // long side across, whichever way it is held.
        let size: (UInt32, UInt32)
        if madeForThisDevice, restsOnHinge {
            // A laptop's lid: a screen made for this device is the lid's
            // own shape, so it fills the bezel one pixel to a pixel.
            let lid = lidRoom
            size = (UInt32((lid.width * scale).rounded()), UInt32((lid.height * scale).rounded()))
        } else if madeForThisDevice {
            let n = screen.nativeBounds.size
            let (long, short) = (UInt32(max(n.width, n.height)), UInt32(min(n.width, n.height)))
            let upright = window?.windowScene?.effectiveGeometry.interfaceOrientation.isPortrait ?? false
            size = upright ? (short, long) : (long, short)
        } else {
            size = (max(w, h), min(w, h))
        }
        guard reportedDisplay.map({ $0 != size }) ?? true else { return }
        reportedDisplay = size
        onDisplaySize?(size.0, size.1)
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        // Kept or started over in `layoutSubviews`, which follows.
        setNeedsLayout()
    }

    // MARK: The Pointer

    /// The computer draws the pointer into the picture
    /// (`Session.pointerDrawnHere`).
    private var pointerInPicture = false

    /// The pointer drawn here shows unless the picture is on another
    /// display or carries the computer's own.
    private func showOrHidePointer() {
        cursorLayer.opacity = projecting || pointerInPicture ? 0 : 1
        ExternalDisplay.shared.setPointerInPicture(pointerInPicture)
    }

    func setCursor(_ cursor: CursorImage) {
        let w = Int(cursor.width), h = Int(cursor.height)
        guard let provider = CGDataProvider(data: cursor.rgba as CFData),
            let image = CGImage(
                width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { return }
        cursorLayer.contents = image
        cursorPixelSize = CGSize(width: w, height: h)
        cursorHotspot = CGPoint(x: Int(cursor.hotX), y: Int(cursor.hotY))
        hasHostCursor = true
        cursorLayer.isHidden = false
        placeCursor()
    }

    /// In trackpad mode the pointer is always drawn: the host's shape once
    /// it sent one, an arrow until then.
    private func showCursorIfNeeded() {
        guard mode == .trackpad else { return }
        if !hasHostCursor {
            cursorLayer.contents = Self.arrow
            cursorPixelSize = CGSize(width: 16, height: 24)
            cursorHotspot = .zero
        }
        cursorLayer.isHidden = false
        placeCursor()
    }

    /// A plain arrow, white with a dark edge, for before the host's shape.
    private static let arrow: CGImage? = {
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 16, height: 24))
        return renderer.image { context in
            let path = UIBezierPath()
            path.move(to: CGPoint(x: 1, y: 1))
            path.addLine(to: CGPoint(x: 1, y: 19))
            path.addLine(to: CGPoint(x: 6, y: 14.5))
            path.addLine(to: CGPoint(x: 9.5, y: 22))
            path.addLine(to: CGPoint(x: 12, y: 21))
            path.addLine(to: CGPoint(x: 8.5, y: 13.5))
            path.addLine(to: CGPoint(x: 14.5, y: 13.5))
            path.close()
            UIColor.white.setFill()
            path.fill()
            UIColor.black.setStroke()
            path.lineWidth = 1.2
            path.stroke()
            _ = context
        }.cgImage
    }()

    /// The remote pointer's shape at the pointer, at a pointer's usual
    /// size whatever the zoom (the core's `pointerPointsPerPixel`).
    private func placeCursor() {
        guard !cursorLayer.isHidden, pictureSize.width > 0 else { return }
        let scale = CGFloat(pointerPointsPerPixel(fitted: Double(baseFit.width / pictureSize.width)))
        // On the last pixel at most, so its tip shows at the right and
        // bottom edges.
        let place = drawnPointer ?? pointer
        let drawn = pointerDrawnAt(
            at: StreamPoint(x: Double(place.x), y: Double(place.y)),
            width: UInt32(pictureSize.width), height: UInt32(pictureSize.height))
        let at = point(at: CGPoint(x: drawn.x, y: drawn.y))
        TouchTrace.log(
            "place",
            "src=\(drawnPointer == nil ? "local" : "drawn") fx=\(TouchTrace.frac(place.x)) "
                + "fy=\(TouchTrace.frac(place.y)) x=\(TouchTrace.f(at.x)) y=\(TouchTrace.f(at.y))")
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        cursorLayer.frame = CGRect(
            x: at.x - cursorHotspot.x * scale, y: at.y - cursorHotspot.y * scale,
            width: cursorPixelSize.width * scale, height: cursorPixelSize.height * scale)
        CATransaction.commit()
    }

    /// Trackpad mode starts with the pointer in the middle of what is in
    /// view, where it can be seen and steered from.
    private func centerPointer() {
        guard mode == .trackpad, pictureSize.width > 0 else { return }
        let area = visibleArea
        movePointer(to: fraction(at: CGPoint(x: area.midX, y: area.midY)))
    }

    private func movePointer(to fraction: CGPoint) {
        pointer = fraction
        session()?.pointer(x: Double(fraction.x), y: Double(fraction.y))
        drawPointer(at: CACurrentMediaTime())
    }

    /// Each display frame, at the time it will be on the glass: the pointer
    /// where the shared core draws it, and a zoomed picture following a
    /// pointer this device steers, so picture and pointer move together.
    func drawPointer(at target: CFTimeInterval) {
        guard let session = session() else { return }
        // The computer draws its own pointer into the picture for
        // Computer's Pointer, once it says so: none is drawn here then.
        let inPicture = !session.pointerDrawnHere()
        if inPicture != pointerInPicture {
            pointerInPicture = inPicture
            showOrHidePointer()
        }
        let drawn = session.pointerDrawn(timeMs: target * 1000).map { CGPoint(x: $0.x, y: $0.y) }
        guard drawn != drawnPointer else { return }
        let before = drawnPointer
        drawnPointer = drawn
        let now = drawn ?? pointer
        onPointer?(now)
        if let before, let drawn, mode == .trackpad, CACurrentMediaTime() - steeredAt < 0.25 {
            let r = shownSize
            follow(moved: CGPoint(x: (drawn.x - before.x) * r.width, y: (drawn.y - before.y) * r.height))
        }
        placeCursor()
    }

    // MARK: Gestures

    private func installGestures() {
        // Every finger goes to the shared recognizer.
        isMultipleTouchEnabled = true
        feed = TouchFeed(settings: gestureSettings()) { [weak self] action in self?.perform(action) }
        let fingers = TouchForwarder()
        fingers.onTouches = { [weak self] touches, event, phase in
            guard let self else { return }
            self.feed.feed(touches, event, phase, in: self)
        }
        addGestureRecognizer(fingers)
        NotificationCenter.default.addObserver(
            forName: TouchChoices.changed, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.configureGestures() }
        }

        // An iPad's mouse or trackpad, in either touch mode: the pointer
        // follows it, its buttons press and release where the pointer is
        // (`MouseButtons`), a wheel's notches scroll, and a trackpad's
        // two-finger swipe scrolls finely and coasts when it lets go.
        hover = UIHoverGestureRecognizer(target: self, action: #selector(hovered))
        let watcher = PointerWatcher()
        watcher.onChange = { [weak self] touch, event, ended in
            self?.pointerChanged(touch, event, ended: ended)
        }
        let wheel = UIPanGestureRecognizer(target: self, action: #selector(wheeled))
        wheel.allowedScrollTypesMask = .discrete
        wheel.maximumNumberOfTouches = 0
        let swipe = UIPanGestureRecognizer(target: self, action: #selector(trackpadScrolled))
        swipe.allowedScrollTypesMask = .continuous
        swipe.maximumNumberOfTouches = 0
        for g in [hover, watcher, wheel, swipe] as [UIGestureRecognizer] {
            addGestureRecognizer(g)
        }
        for g in [fingers, hover, watcher, wheel, swipe] as [UIGestureRecognizer] { g.delegate = self }
        MouseButtons.shared.start()
    }

    /// A finger or the pointer in the typing preview is the preview's: a
    /// text field's caret and selection, never the picture's.
    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        !(touch.view?.isDescendant(of: typingBar) ?? false)
    }

    /// What the shared recognizer is told of this view and the person's
    /// choices.
    private func gestureSettings(trackpad: Bool = false) -> GestureSettings {
        let choices = TouchChoices.shared
        let pad = trackpad || mode == .trackpad || projecting
        return GestureSettings(
            mode: pad ? .trackpad : .direct,
            unitsPerPoint: 1,
            pointerSpeed: choices.speed.factor,
            naturalScrolling: choices.naturalScrolling,
            tapAndDrag: choices.tapAndDrag,
            threeFingerDrag: choices.threeFingerDrag,
            zoomable: !trackpad && !projecting,
            picksMonitors: !trackpad && picksMonitors,
            edgeSwipes: !trackpad && edgeSwipes)
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        onTouched?()
        super.touchesBegan(touches, with: event)
    }

    /// iOS's three-finger undo, redo, cut, copy and paste would take the
    /// three-finger tap and drag from the picture.
    override var editingInteractionConfiguration: UIEditingInteractionConfiguration { .none }

    // MARK: A Trackpad of Its Own

    /// Makes `surface` a trackpad for this session, as trackpad mode
    /// makes the picture one, through the same recognizer. For the room
    /// under the crease of a phone stood up like a laptop, where the
    /// picture above keeps its own touches.
    func addTrackpad(to surface: UIView) {
        let pad = TouchFeed(settings: gestureSettings(trackpad: true)) { [weak self] action in
            self?.perform(action)
        }
        let fingers = TouchForwarder()
        fingers.onTouches = { [weak surface, weak pad] touches, event, phase in
            guard let surface, let pad else { return }
            pad.gestures.setSurface(width: Double(surface.bounds.width), height: Double(surface.bounds.height))
            pad.feed(touches, event, phase, in: surface)
        }
        surface.isMultipleTouchEnabled = true
        surface.addGestureRecognizer(fingers)
        deckFeed = pad
    }

    private func configureGestures() {
        session()?.setPointerChoice(choice: TouchChoices.shared.pointer)
        let now = CACurrentMediaTime() * 1000
        feed.apply(feed.gestures.setSettings(settings: gestureSettings(), timeMs: now))
        if let deckFeed {
            deckFeed.apply(deckFeed.gestures.setSettings(settings: gestureSettings(trackpad: true), timeMs: now))
        }
        // A mouse or trackpad always moves the pointer where it points,
        // in trackpad mode too: it is an indirect pointer already.
    }

    /// Does what the recognizer said.
    private func perform(_ action: TouchAction) {
        func here(_ p: TouchPoint) -> CGPoint { CGPoint(x: p.x, y: p.y) }
        switch action {
        case .pointerTo(let at):
            movePointer(to: fraction(at: here(at)))
        case .pointerBy(let dx, let dy, let since, let at):
            track(by: CGPoint(x: dx, y: dy), since: since, at: at)
        case .press(let button):
            clicked()
            session()?.button(button: button, down: true)
        case .release(let button):
            session()?.button(button: button, down: false)
        case .click(let button, let at):
            if let at {
                pointer = fraction(at: here(at))
                clicked()
                session()?.click(button: button, x: Double(pointer.x), y: Double(pointer.y))
            } else {
                // Where the computer's pointer is, which someone there may
                // have moved since this device last did.
                clicked()
                session()?.button(button: button, down: true)
                session()?.button(button: button, down: false)
            }
        case .scroll(let dx, let dy):
            session()?.wheel(dx: dx, dy: dy)
        case .zoomBegin(let at):
            personMovedView()
            if zoom <= 1 { zoomOrigin = fitRect.origin }
            pinchStart = (zoom, fraction(at: here(at)))
        case .zoom(let scale, let at):
            if let start = pinchStart {
                applyZoom(start.zoom * CGFloat(scale), anchor: start.anchor, at: here(at))
            }
        case .zoomEnd:
            pinchStart = nil
        case .chooseMonitor(let at):
            onMonitorHold?(fraction(at: here(at)))
        case .edgeSwipe(let direction):
            onEdgeSwipe?(Int(direction))
        case .haptic:
            // A gesture's tick: a click, a drag picked up, a monitor chosen.
            Haptic.selection()
        case .mark(let at):
            guard !projecting else { break }
            marks.mark(at: at.map(here) ?? point(at: drawnPointer ?? pointer))
        case .ring(let at, let progress):
            marks.showRing(at: here(at), progress: CGFloat(progress))
        case .ringEnd:
            marks.hideRing()
        case .dragChip(let shown):
            marks.chip.isHidden = !shown
            if shown { marks.placeChip(in: bounds.inset(by: safeAreaInsets)) }
        }
    }

    // MARK: Trackpad Mode

    /// The picture's size as drawn now, in points: what a finger's movement
    /// is measured against, the same across as down.
    private var shownSize: CGSize {
        // On another display the picture is not drawn here: the pointer
        // crosses it in about one width of this view.
        if projecting, pictureSize.width > 0 {
            return CGSize(width: bounds.width, height: bounds.width * pictureSize.height / pictureSize.width)
        }
        return pictureRect.size
    }

    /// Moves the pointer by a finger's movement (the core's acceleration
    /// already applied) made from `since` to `at` on the touches' clock.
    /// It is drawn, and kept in view, at the next display frame.
    private func track(by delta: CGPoint, since: Double, at: Double) {
        guard let session = session() else { return }
        let shown = shownSize
        // What `trackpadMove` starts from: the computer's word, if it is
        // newer than this device's last move.
        let told = TouchTrace.on ? session.remotePointer() : nil
        let before = pointer
        // Where the step would take it before the picture's edges hold it.
        let start = told.map { CGPoint(x: $0.x, y: $0.y) } ?? before
        let p = session.trackpadMove(
            dx: Double(delta.x), dy: Double(delta.y),
            shownWidth: Double(shown.width), shownHeight: Double(shown.height),
            sinceMs: since, atMs: at)
        pointer = CGPoint(x: p.x, y: p.y)
        steeredAt = CACurrentMediaTime()
        refresh.steered()
        TouchTrace.log(
            "move",
            "dx=\(TouchTrace.f(delta.x)) dy=\(TouchTrace.f(delta.y)) "
                + "bx=\(TouchTrace.frac(before.x)) by=\(TouchTrace.frac(before.y)) "
                + (told.map { "tx=\(TouchTrace.frac($0.x)) ty=\(TouchTrace.frac($0.y)) " } ?? "")
                + "px=\(TouchTrace.frac(p.x)) py=\(TouchTrace.frac(p.y)) "
                + "wx=\(TouchTrace.frac(start.x + delta.x / max(shown.width, 1))) "
                + "wy=\(TouchTrace.frac(start.y + delta.y / max(shown.height, 1))) "
                + "sw=\(TouchTrace.f(shown.width)) sh=\(TouchTrace.f(shown.height)) "
                + String(format: "since=%.6f at=%.6f", since / 1000, at / 1000))
    }

    /// Zoomed in, the picture follows a pointer steered toward the edge, so
    /// it stays comfortably in view: the core decides how far
    /// (`followPointer`, the same on every device), and the picture moves
    /// in the same frame as the pointer.
    private func follow(moved delta: CGPoint) {
        guard !projecting else { return }
        let at = point(at: drawnPointer ?? pointer)
        let pan = followPointer(
            visible: viewArea(visibleArea), picture: viewArea(pictureRect),
            at: TouchPoint(x: Double(at.x), y: Double(at.y)),
            moved: TouchPoint(x: Double(delta.x), y: Double(delta.y)))
        guard pan.x != 0 || pan.y != 0 else { return }
        TouchTrace.log("pan", "x=\(TouchTrace.f(pan.x)) y=\(TouchTrace.f(pan.y))")
        movePicture(by: CGPoint(x: pan.x, y: pan.y))
        personMovedView()
    }

    /// A click or press reached the picture: the computer's focus may be
    /// elsewhere now, so the typing preview's text no longer stands for
    /// what its field holds.
    private func clicked() {
        keyboard.resetPreview()
        onClicked?(pointer)
    }

    // MARK: Both Modes

    /// Zooms so the stream point `anchor` (a fraction) sits under `at`.
    private func applyZoom(_ newZoom: CGFloat, anchor: CGPoint, at: CGPoint) {
        zoom = min(max(newZoom, 1), zoomLimit)
        if zoom > 1 {
            // Zoomed, the picture goes where the pinch puts it.
            typingLift = 0
            let base = baseFit
            let size = CGSize(width: base.width * zoom, height: base.height * zoom)
            zoomOrigin = CGPoint(x: at.x - anchor.x * size.width, y: at.y - anchor.y * size.height)
            clampZoomOrigin()
        }
        setNeedsLayout()
        layoutIfNeeded()
    }

    /// About one wheel notch for every 30 points the fingers travel. The
    /// content follows the fingers, as everywhere else on the phone.
    private func scroll(by delta: CGPoint) {
        let perPoint: CGFloat = 4
        scrollRemainder.x += -delta.x * perPoint
        scrollRemainder.y += delta.y * perPoint
        let dx = Int32(scrollRemainder.x.rounded(.towardZero))
        let dy = Int32(scrollRemainder.y.rounded(.towardZero))
        guard dx != 0 || dy != 0 else { return }
        scrollRemainder.x -= CGFloat(dx)
        scrollRemainder.y -= CGFloat(dy)
        session()?.wheel(dx: dx, dy: dy)
    }

    // MARK: An iPad's Mouse or Trackpad

    @objc private func hovered(_ g: UIHoverGestureRecognizer) {
        switch g.state {
        case .began, .changed:
            MouseButtons.shared.pointing(at: self)
            movePointer(to: fraction(at: g.location(in: self)))
        default:
            MouseButtons.shared.left(self)
        }
    }

    /// A button of the mouse went down or up, whoever reported it.
    func setMouseButton(_ button: MouseButton, down: Bool) {
        if down {
            guard mouseHeld.insert(button).inserted else { return }
            clicked()
        } else if mouseHeld.remove(button) == nil {
            return
        }
        session()?.button(button: button, down: down)
    }

    /// Whether the mouse holds a button down on the computer.
    var holdsMouseButton: Bool { !mouseHeld.isEmpty }

    /// A pointer touch: the pointer goes where it is, then its buttons as
    /// UIKit names them. What UIKit does not name (a side button, on some
    /// mice) is left to `MouseButtons`.
    private func pointerChanged(_ touch: UITouch, _ event: UIEvent, ended: Bool) {
        MouseButtons.shared.pointing(at: self)
        movePointer(to: fraction(at: touch.location(in: self)))
        var now = Set<MouseButton>()
        if !ended {
            for (bit, button) in MouseButtons.masks where event.buttonMask.contains(bit) {
                now.insert(button)
            }
        }
        for button in now.subtracting(maskHeld) { setMouseButton(button, down: true) }
        for button in maskHeld.subtracting(now) { setMouseButton(button, down: false) }
        maskHeld = now
    }

    /// Lets go of every button held on the computer.
    private func releaseMouseButtons() {
        for button in mouseHeld { session()?.button(button: button, down: false) }
        mouseHeld = []
        maskHeld = []
    }

    /// A mouse wheel's notches.
    @objc private func wheeled(_ g: UIPanGestureRecognizer) {
        switch g.state {
        case .began:
            scrollRemainder = .zero
            g.setTranslation(.zero, in: self)
        case .changed:
            scroll(by: g.translation(in: self))
            g.setTranslation(.zero, in: self)
        default:
            break
        }
    }

    /// A trackpad's two-finger swipe: fine scrolling while the fingers
    /// move, and on letting go it coasts, as a flick on the glass does.
    @objc private func trackpadScrolled(_ g: UIPanGestureRecognizer) {
        let now = CACurrentMediaTime() * 1000
        switch g.state {
        case .began:
            scrollRemainder = .zero
            g.setTranslation(.zero, in: self)
            feed.apply(feed.gestures.coast(vx: 0, vy: 0, timeMs: now))
        case .changed:
            scroll(by: g.translation(in: self))
            g.setTranslation(.zero, in: self)
        case .ended:
            let speed = g.velocity(in: self)
            feed.apply(feed.gestures.coast(vx: Double(speed.x) / 1000, vy: Double(speed.y) / 1000, timeMs: now))
        default:
            break
        }
    }

    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? {
        .hidden()
    }

    // MARK: Hardware Keyboard

    override var canBecomeFirstResponder: Bool { true }

    /// The view is first responder so a hardware keyboard's presses reach
    /// the host, and it never wants the on-screen keyboard. But presenting
    /// a menu (the Session Bar's, the computer switcher) turns UIKit's
    /// focus system on, and from then on UIKit treats this view as needing
    /// a keyboard and shows the system's behind the menu. An empty input
    /// view stands in for it, so nothing appears. Typing on screen goes
    /// through `keyboard`, which has its own.
    override var inputView: UIView? { noKeyboard }
    private let noKeyboard = UIView(frame: .zero)

    /// Keys the system would otherwise take for itself while a hardware
    /// keyboard drives the session (Tab and the arrows move UIKit's focus,
    /// Escape dismisses): caught first and sent to the host. Shortcuts the
    /// system keeps whatever an app asks (Cmd+Tab, Cmd+H, Cmd+Space, the
    /// Globe key's) cannot be, and are let go of when the app resigns.
    override var keyCommands: [UIKeyCommand]? { Self.caughtKeys }

    private static let caughtKeys: [UIKeyCommand] = {
        let keys: [(String, UIKeyModifierFlags, UInt16)] = [
            ("\t", [], HID.tab), ("\t", .shift, HID.tab),
            (UIKeyCommand.inputEscape, [], HID.escape),
            (UIKeyCommand.inputUpArrow, [], HID.up), (UIKeyCommand.inputDownArrow, [], HID.down),
            (UIKeyCommand.inputLeftArrow, [], HID.left), (UIKeyCommand.inputRightArrow, [], HID.right),
        ]
        return keys.map { input, flags, usage in
            let command = UIKeyCommand(
                action: #selector(caughtKey(_:)), input: input, modifierFlags: flags,
                propertyList: Int(usage))
            command.wantsPriorityOverSystemBehavior = true
            return command
        }
    }()

    @objc private func caughtKey(_ command: UIKeyCommand) {
        guard let usage = command.propertyList as? Int else { return }
        keyboard.commandKey(UInt16(usage))
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !keyboard.sendPresses(presses, down: true) {
            super.pressesBegan(presses, with: event)
        }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !keyboard.sendPresses(presses, down: false) {
            super.pressesEnded(presses, with: event)
        }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !keyboard.sendPresses(presses, down: false) {
            super.pressesCancelled(presses, with: event)
        }
    }
}

/// Asks the screen for a refresh rate while a computer's picture shows,
/// and calls `onFrame` at each display frame.
///
/// A ProMotion screen refreshes as slowly as what it shows allows, and a
/// picture enqueued on the display layer to show at once asks for no rate
/// of its own: the computer's 120 frames a second could be shown at 60,
/// each waiting for the next refresh. A display link that asks for the
/// session's rate (`CAFrameRateRange`, with
/// `CADisableMinimumFrameDurationOnPhone` in the app's Info.plist, which
/// lets an iPhone go above 60) keeps the screen there, so a frame is on
/// the glass at the next refresh. Its callback draws the pointer where the
/// shared core says for the frame's time (`StreamView.drawPointer`), and
/// tells the decoder of each refresh, for pictures paced to it
/// (`VideoDecoder.refresh`).
///
/// While a finger steers the pointer the screen runs at its fastest,
/// whatever the computer sends: the pointer is drawn here, at each
/// refresh, so a 60 frame stream on a 120 Hz screen would otherwise move
/// it in steps twice as long. Half a second after the last step, once the
/// drawn pointer has caught up with the finger, it goes back to the
/// stream's rate.
final class RefreshRate {
    private var link: CADisplayLink?
    /// Called at each display frame with its tick's time and the time it
    /// will be on the glass.
    var onFrame: ((CFTimeInterval, CFTimeInterval) -> Void)?
    /// The stream's rate, as `hold` was last asked.
    private var fps = 60
    /// How often the screen refreshes, as the last frame's times say.
    private(set) var runsAt: Double?
    /// Until when the screen runs at its fastest for a steering finger, 0
    /// while none steers.
    private var steeringUntil: CFTimeInterval = 0
    private static let steerHold: CFTimeInterval = 0.5
    #if DEBUG
        /// `-PaceNoSteerBoost YES` keeps the stream's rate while steering,
        /// to compare.
        private static let noBoost = UserDefaults.standard.bool(forKey: "PaceNoSteerBoost")
    #endif

    /// The link holds its target strongly, so the target is this small
    /// object of its own rather than a view.
    private final class Tick: NSObject {
        weak var owner: RefreshRate?
        @objc func tick(_ link: CADisplayLink) {
            // The link runs on the main run loop.
            MainActor.assumeIsolated {
                if TouchTrace.on { TouchTrace.frame(link) }
                guard let owner else { return }
                if owner.steeringUntil > 0, link.timestamp > owner.steeringUntil {
                    owner.steeringUntil = 0
                    owner.ask()
                }
                let period = link.targetTimestamp - link.timestamp
                owner.runsAt = period > 0 ? 1 / period : nil
                owner.onFrame?(link.timestamp, link.targetTimestamp)
            }
        }
    }

    /// Asks for `fps`, up to what the screen shows: from now on, or at
    /// once on a link already running.
    func hold(fps: Int) {
        self.fps = fps
        if link == nil {
            let tick = Tick()
            tick.owner = self
            let link = CADisplayLink(target: tick, selector: #selector(Tick.tick(_:)))
            link.add(to: .main, forMode: .common)
            self.link = link
        }
        ask()
        NSLog("%@", "picture: the screen is asked for \(Int(rate(fps))) Hz")
    }

    /// A finger steered the pointer: the screen at its fastest until it
    /// has been still for `steerHold`.
    func steered() {
        guard link != nil else { return }
        #if DEBUG
            if Self.noBoost { return }
        #endif
        let was = steeringUntil > 0
        steeringUntil = CACurrentMediaTime() + Self.steerHold
        if !was { ask() }
    }

    private func rate(_ fps: Int) -> Float {
        Float(min(max(fps, 30), UIScreen.main.maximumFramesPerSecond))
    }

    private func ask() {
        let top = Float(UIScreen.main.maximumFramesPerSecond)
        let range =
            // At the screen's fastest it takes no less: given 60 to choose
            // from, a screen that has been still goes there, and every other
            // picture is lost until it comes back up.
            steeringUntil > 0 || rate(fps) == top
            ? CAFrameRateRange(minimum: top, maximum: top, preferred: top)
            : CAFrameRateRange(minimum: min(rate(fps), 60), maximum: rate(fps), preferred: rate(fps))
        link?.preferredFrameRateRange = range
    }

    func release() {
        link?.invalidate()
        link = nil
        runsAt = nil
        steeringUntil = 0
    }

    deinit { link?.invalidate() }
}

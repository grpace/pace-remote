import SwiftUI
import UIKit

/// A controller drawn over the picture, for playing without one
/// (`pace-client`'s `touch_pad.rs` says where each control goes and what
/// it sends). A sibling over the stream view that takes a touch only on a
/// control: `point(inside:)` lets every other finger through to the
/// picture, and a finger on the pad never reaches the picture's gestures.
final class TouchPadView: UIView {
    let pad: TouchGamepad
    private var controls: [PadControl] = []
    private var live: PadLive?
    /// How a foldable is held: each way has a layout of its own.
    var fold: PadFold = .none {
        didSet { if fold != oldValue { setNeedsLayout() } }
    }
    /// The layout while it is edited, as the core last gave it; nil while
    /// the pad plays.
    private(set) var edit: PadEdit?
    /// Told what an edit became after fingers changed it.
    var edited: ((PadEdit) -> Void)?

    /// Shows the layout being edited, or with nil the pad as it plays.
    func show(_ edit: PadEdit?) {
        guard edit != self.edit else { return }
        let was = self.edit != nil
        self.edit = edit
        if let edit {
            controls = edit.controls
            live = nil
        } else if was {
            // Done: the layout as it was left, and the pill and the
            // picture find their room among the controls again.
            setNeedsLayout()
            told = nil
        }
        setNeedsDisplay()
    }

    init(pad: TouchGamepad) {
        self.pad = pad
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        isOpaque = false
        backgroundColor = .clear
        contentMode = .redraw
        accessibilityLabel = "Touch Controller"
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a storyboard") }

    /// Told the pad's frame in its window after each layout that moved it
    /// or its controls, so the Session Bar keeps its pill clear of them.
    var laidOut: ((CGRect) -> Void)?
    private var told: CGRect?

    override func layoutSubviews() {
        super.layoutSubviews()
        let inset = safeAreaInsets
        let before = controls
        controls = pad.setSurface(
            width: bounds.width, height: bounds.height,
            insetLeft: inset.left, insetTop: inset.top, insetRight: inset.right, insetBottom: inset.bottom,
            fold: fold)
        if edit != nil, controls != before {
            // The device turned mid-edit: the edit goes on in the layout
            // for the way it is held now.
            let now = pad.editTouches(touches: [])
            edit = now
            let edited = edited
            DispatchQueue.main.async { edited?(now) }
        }
        let frame = convert(bounds, to: nil)
        if controls != before || frame != told {
            told = frame
            let laidOut = laidOut
            // After this layout pass: SwiftUI is not changed during one.
            DispatchQueue.main.async { laidOut?(frame) }
        }
        setNeedsDisplay()
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        setNeedsLayout()
    }

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        pad.hit(x: point.x, y: point.y)
    }

    private func feed(_ touches: Set<UITouch>, _ phase: TouchPhase) {
        let raw = touches.map { touch -> RawTouch in
            let at = touch.location(in: self)
            let id = UInt64(UInt(bitPattern: ObjectIdentifier(touch).hashValue))
            return RawTouch(id: id, x: at.x, y: at.y, phase: phase)
        }
        if edit != nil {
            // Editing: fingers move and size the controls, and nothing is
            // pressed on the computer.
            let now = pad.editTouches(touches: raw)
            if now.picked { Haptic.selection() }
            if now != edit {
                edit = now
                controls = now.controls
                setNeedsDisplay()
                edited?(now)
            }
            return
        }
        let now = pad.touches(touches: raw)
        // A thumb covers the control it presses, so this tick is how it
        // knows it landed.
        if now.tapped { Haptic.selection() }
        if now != live {
            live = now
            setNeedsDisplay()
        }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { feed(touches, .down) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { feed(touches, .moved) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { feed(touches, .up) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { feed(touches, .canceled) }

    override func draw(_ rect: CGRect) {
        guard let c = UIGraphicsGetCurrentContext() else { return }
        let pressed = Set(live?.pressed ?? Data())
        for control in controls {
            let box = CGRect(x: control.x, y: control.y, width: control.width, height: control.height)
            let held = pressed.contains(control.id)
            // The control picked while editing is lit, as a held one is,
            // with a whole line: the accent is too dark for this ground.
            let picked = edit?.selected == control.id
            let fill = UIColor.white.withAlphaComponent(held || picked ? 0.42 : 0.14)
            let line = UIColor.white.withAlphaComponent(picked ? 1 : held ? 0.85 : 0.4)
            c.setFillColor(fill.cgColor)
            c.setStrokeColor(line.cgColor)
            c.setLineWidth(1.5)
            switch control.kind {
            case .button:
                c.fillEllipse(in: box)
                c.strokeEllipse(in: box.insetBy(dx: 0.75, dy: 0.75))
                label(control.label, in: box)
            case .pill:
                let path = UIBezierPath(roundedRect: box, cornerRadius: box.height / 2)
                path.fill()
                path.lineWidth = 1.5
                path.stroke()
                label(control.label, in: box)
            case .dPad:
                drawDPad(c, in: box, held: live?.dpad ?? 0, picked: picked)
            case .stick:
                drawStick(c, in: box, knob: knob(of: control))
            }
        }
    }

    /// The knob's offset, -1 to 1.
    private func knob(of control: PadControl) -> CGPoint {
        guard let live else { return .zero }
        return control.rightStick ? CGPoint(x: live.rightX, y: live.rightY) : CGPoint(x: live.leftX, y: live.leftY)
    }

    private func drawStick(_ c: CGContext, in box: CGRect, knob: CGPoint) {
        c.fillEllipse(in: box)
        c.strokeEllipse(in: box.insetBy(dx: 0.75, dy: 0.75))
        let size = box.width * 0.42
        let travel = (box.width - size) / 2
        let center = CGPoint(x: box.midX + knob.x * travel, y: box.midY + knob.y * travel)
        let top = CGRect(x: center.x - size / 2, y: center.y - size / 2, width: size, height: size)
        c.setFillColor(UIColor.white.withAlphaComponent(0.55).cgColor)
        c.fillEllipse(in: top)
    }

    private func drawDPad(_ c: CGContext, in box: CGRect, held: UInt32, picked: Bool) {
        let arm = box.width / 3
        let arms: [(CGRect, UInt32)] = [
            (CGRect(x: box.minX + arm, y: box.minY, width: arm, height: arm), 1 << 11),
            (CGRect(x: box.minX + arm, y: box.maxY - arm, width: arm, height: arm), 1 << 12),
            (CGRect(x: box.minX, y: box.minY + arm, width: arm, height: arm), 1 << 13),
            (CGRect(x: box.maxX - arm, y: box.minY + arm, width: arm, height: arm), 1 << 14),
        ]
        for (rect, bit) in arms {
            let on = held & bit != 0
            c.setFillColor(UIColor.white.withAlphaComponent(on ? 0.5 : picked ? 0.42 : 0.14).cgColor)
            c.setStrokeColor(UIColor.white.withAlphaComponent(picked ? 1 : on ? 0.85 : 0.4).cgColor)
            let path = UIBezierPath(roundedRect: rect.insetBy(dx: 1, dy: 1), cornerRadius: 5)
            path.fill()
            path.lineWidth = 1.5
            path.stroke()
        }
    }

    private func label(_ text: String, in box: CGRect) {
        let size = min(15, box.height * 0.36)
        if text == "\u{2302}" {
            house(in: box, size: size)
            return
        }
        let font = UIFont.systemFont(ofSize: size, weight: .semibold)
        let words = NSAttributedString(string: text, attributes: [
            .font: font, .foregroundColor: UIColor.white.withAlphaComponent(0.92),
        ])
        let measured = words.size()
        words.draw(at: CGPoint(x: box.midX - measured.width / 2, y: box.midY - measured.height / 2))
    }

    /// Guide's house, drawn in the controls' line as every Pace Remote
    /// app draws it (`crates/pace-viewer/src/touch_pad_view.rs`): the
    /// brand's fonts have no character for it.
    private func house(in box: CGRect, size: CGFloat) {
        let k = size * 1.1
        let points: [(CGFloat, CGFloat)] = [(-0.38, 0.42), (-0.38, -0.05), (0, -0.42), (0.38, -0.05), (0.38, 0.42)]
        let path = UIBezierPath()
        for (i, (x, y)) in points.enumerated() {
            let at = CGPoint(x: box.midX + x * k, y: box.midY + y * k)
            if i == 0 { path.move(to: at) } else { path.addLine(to: at) }
        }
        path.close()
        path.lineWidth = 1.5
        path.lineJoinStyle = .miter
        UIColor.white.withAlphaComponent(0.92).setStroke()
        path.stroke()
    }
}

/// The touch controller in SwiftUI, over the stream view.
struct TouchPadRepresentable: UIViewRepresentable {
    let pad: TouchGamepad
    let fold: PadFold
    /// The layout being edited, or nil while the pad plays.
    let edit: PadEdit?
    /// What fingers made of the edit.
    let edited: (PadEdit) -> Void
    /// The pad's frame in its window, after each layout.
    let laidOut: (CGRect) -> Void

    func makeUIView(context: Context) -> TouchPadView {
        let view = TouchPadView(pad: pad)
        view.fold = fold
        view.laidOut = laidOut
        view.edited = edited
        view.show(edit)
        return view
    }

    func updateUIView(_ view: TouchPadView, context: Context) {
        view.fold = fold
        view.laidOut = laidOut
        view.edited = edited
        view.show(edit)
    }
}

/// The touch controller and, while its layout is edited, what that adds:
/// the picture dimmed under it, since no touch reaches the computer, and
/// the bar with Reset Layout, the sizes and Done. It fills the room it is
/// given, which is the pad's own.
struct TouchPadLayer: View {
    @ObservedObject var model: SessionModel
    let pad: TouchGamepad
    let fold: PadFold
    /// The bar's size, once measured; about what it is until then.
    @State private var barSize = CGSize(width: 320, height: 96)

    var body: some View {
        GeometryReader { room in
            let edit = model.padEdit
            ZStack(alignment: .topLeading) {
                if edit != nil {
                    Kit.backdrop
                        .allowsHitTesting(false)
                        .transition(.opacity)
                }
                TouchPadRepresentable(pad: pad, fold: fold, edit: edit, edited: model.padEdited) {
                    model.touchPadFrame = $0
                }
                // The bar keeps out of the way of a control being moved,
                // and comes back where the controls leave it room.
                if let edit, !edit.moving {
                    let at = barPlace(edit, in: room)
                    PadEditBar(model: model, edit: edit)
                        .fixedSize()
                        .onGeometryChange(for: CGSize.self) { $0.size } action: { barSize = $0 }
                        .offset(x: at.x, y: at.y)
                        .transition(Motion.arrive(from: at.y < room.size.height / 2 ? .top : .bottom))
                }
            }
            .animation(Motion.animation(.enter), value: edit.map { !$0.moving })
        }
    }

    /// The bar's top left corner: where the core finds room clear of
    /// every control, else at the edge away from the control picked.
    private func barPlace(_ edit: PadEdit, in room: GeometryProxy) -> CGPoint {
        if let spot = pad.pillSpot(width: barSize.width, height: barSize.height) {
            return CGPoint(x: spot.x, y: spot.y)
        }
        let safe = room.safeAreaInsets
        let x = safe.leading + (room.size.width - safe.leading - safe.trailing - barSize.width) / 2
        let picked = edit.controls.first { $0.id == edit.selected }
        let pickedLow = picked.map { $0.y + $0.height / 2 >= room.size.height / 2 } ?? true
        let y = pickedLow ? safe.top + Kit.s8 : room.size.height - safe.bottom - Kit.s8 - barSize.height
        return CGPoint(x: max(x, 0), y: y)
    }
}

/// What a person does to the touch controller's layout beside dragging:
/// put it back as it comes, size the control picked, and be done.
private struct PadEditBar: View {
    @ObservedObject var model: SessionModel
    let edit: PadEdit

    var body: some View {
        VStack(spacing: Kit.s4) {
            Text(edit.selected == nil ? "Drag a control to move it" : "Drag to move it. Pinch to size it.")
                .kit(.small)
                .foregroundStyle(Kit.muted)
                .padding(.top, Kit.s4)
            HStack(spacing: Kit.s4) {
                Button("Reset Layout") { model.resetPadLayout() }
                    .kitButton(.quiet)
                    .disabled(!edit.changed)
                Button {
                    model.sizePadControl(larger: false)
                } label: {
                    Image(systemName: "minus")
                }
                .buttonStyle(IconButtonStyle())
                .disabled(!edit.canShrink)
                .accessibilityLabel("Smaller")
                Button {
                    model.sizePadControl(larger: true)
                } label: {
                    Image(systemName: "plus")
                }
                .buttonStyle(IconButtonStyle())
                .disabled(!edit.canGrow)
                .accessibilityLabel("Larger")
                Button("Done") { model.donePadLayout() }
                    .kitButton(.primary)
            }
        }
        .padding(Kit.s4)
        .background { EdgeFill(fill: Kit.bar, border: Kit.borderStrong) }
        .floatingShadow()
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Edit Layout")
    }
}

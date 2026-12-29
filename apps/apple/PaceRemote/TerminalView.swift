import UIKit

/// The terminal's grid on screen (brand/README.md, "Terminal and File
/// List", "The grid"): each cell one advance of Martian Mono Narrow wide
/// and one Terminal line tall, bold in Medium, lines and blocks drawn as
/// shapes so they join, the cursor a steady block. What each cell holds
/// and its colors come from the Rust core (`TerminalSession.screen`),
/// which the desktop's drawer shares; this only draws it.
final class TerminalCanvas: UIView {
    var screen: TerminalGrid? { didSet { setNeedsDisplay() } }
    /// The keyboard is this terminal's: a solid cursor, else a hollow one.
    var hasKeyboard = false { didSet { if hasKeyboard != oldValue { setNeedsDisplay() } } }
    private(set) var cell = CGSize(width: 7, height: 16)
    private var regular = UIFont.monospacedSystemFont(ofSize: 12, weight: .regular)
    private var bold = UIFont.monospacedSystemFont(ofSize: 12, weight: .medium)

    /// The font size, in points: the kit's Terminal style is 12 on a 16
    /// line; a pinch changes it, and the app remembers it.
    var fontSize: CGFloat = 12 {
        didSet { measure() }
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        isOpaque = true
        contentMode = .redraw
        measure()
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    private func measure() {
        regular = UIFont(name: Face.mono.rawValue, size: fontSize)
            ?? .monospacedSystemFont(ofSize: fontSize, weight: .regular)
        bold = UIFont(name: Face.monoMedium.rawValue, size: fontSize)
            ?? .monospacedSystemFont(ofSize: fontSize, weight: .medium)
        let scale = window?.screen.scale ?? UIScreen.main.scale
        let width = ("M" as NSString).size(withAttributes: [.font: regular]).width
        // The kit's line: 16 for 12, in proportion, on whole pixels.
        let height = (fontSize * 16 / 12 * scale).rounded() / scale
        cell = CGSize(width: width, height: height)
        setNeedsDisplay()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        measure()
    }

    /// The grid a terminal screen will have in the app's window now, before
    /// it is laid out: the window's width, and its height less the tabs
    /// and about a keyboard.
    @MainActor
    static func guessGrid() -> (cols: UInt16, rows: UInt16, cellW: UInt16, cellH: UInt16) {
        let probe = TerminalCanvas()
        let saved = UserDefaults.standard.double(forKey: TerminalHostView.sizeKey)
        probe.fontSize = saved >= 8 ? saved : 12
        let window = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        let area = window.map { $0.bounds.inset(by: $0.safeAreaInsets) } ?? UIScreen.main.bounds
        let scale = window?.screen.scale ?? UIScreen.main.scale
        let width = area.width - 2 * Kit.terminalBody(width: area.width)
        let height = max(area.height - 52 - 380, probe.cell.height * 6)
        return (
            UInt16(max(2, Int(width / probe.cell.width))), UInt16(max(1, Int(height / probe.cell.height))),
            UInt16(probe.cell.width * scale), UInt16(probe.cell.height * scale)
        )
    }

    /// The cell under a point, clamped to the grid.
    func cellAt(_ point: CGPoint) -> (col: UInt16, row: UInt16) {
        let cols = Int(screen?.cols ?? 1), rows = Int(screen?.rows ?? 1)
        let col = max(0, min(cols - 1, Int(point.x / cell.width)))
        let row = max(0, min(rows - 1, Int(point.y / cell.height)))
        return (UInt16(col), UInt16(row))
    }

    override func draw(_ rect: CGRect) {
        guard let ctx = UIGraphicsGetCurrentContext() else { return }
        let ground = screen.map { color($0.background) } ?? KitUI.terminalGround
        ground.setFill()
        ctx.fill(bounds)
        guard let screen else { return }
        let w = cell.width, h = cell.height
        let first = max(0, Int(rect.minY / h)), last = min(Int(screen.rows) - 1, Int(rect.maxY / h))
        guard first <= last, last < screen.lines.count else { return }
        for row in first...last {
            let line = screen.lines[row]
            let y = CGFloat(row) * h
            for span in line.backgrounds {
                color(span.color).setFill()
                ctx.fill(snapped(CGRect(x: CGFloat(span.col) * w, y: y, width: CGFloat(span.cells) * w, height: h)))
            }
            for run in line.runs {
                draw(run, y: y, ctx: ctx)
            }
        }
        drawCursor(screen, ctx: ctx)
    }

    private func snapped(_ r: CGRect) -> CGRect {
        let s = window?.screen.scale ?? 2
        let x0 = (r.minX * s).rounded() / s, x1 = (r.maxX * s).rounded() / s
        let y0 = (r.minY * s).rounded() / s, y1 = (r.maxY * s).rounded() / s
        return CGRect(x: x0, y: y0, width: max(x1 - x0, 1 / s), height: max(y1 - y0, 1 / s))
    }

    private func draw(_ run: TextRun, y: CGFloat, ctx: CGContext) {
        let w = cell.width, h = cell.height
        let box = CGRect(x: CGFloat(run.col) * w, y: y, width: CGFloat(run.cells) * w, height: h)
        let fg = color(run.color)
        if run.shape, let ch = run.text.unicodeScalars.first, shape(ch.value, arms: [UInt8](run.arms), in: box, color: fg, ctx: ctx) {
            return
        }
        let font = run.bold ? bold : regular
        if !run.text.trimmingCharacters(in: .whitespaces).isEmpty {
            let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: fg]
            let size = (run.text as NSString).size(withAttributes: attrs)
            // One character in its cells (a wide one in two): centered
            // there, so a symbol from a fallback font stays in its place.
            let x = run.text.count == 1 && run.cells >= 1 && !run.text.allSatisfy(\.isASCII)
                ? box.minX + (box.width - size.width) / 2 : box.minX
            (run.text as NSString).draw(at: CGPoint(x: x, y: y + (h - font.lineHeight) / 2), withAttributes: attrs)
        }
        let line = 1 / (window?.screen.scale ?? 2)
        if run.underline {
            fg.setFill()
            ctx.fill(snapped(CGRect(x: box.minX, y: y + h - 2, width: box.width, height: max(line, 1))))
        }
        if run.strike {
            fg.setFill()
            ctx.fill(snapped(CGRect(x: box.minX, y: y + h / 2, width: box.width, height: max(line, 1))))
        }
    }

    private func drawCursor(_ screen: TerminalGrid, ctx: CGContext) {
        guard screen.cursorRow >= 0, Int(screen.cursorRow) < screen.lines.count, screen.cursorCol >= 0,
            screen.cursor != .hidden
        else { return }
        let w = cell.width, h = cell.height
        let r = CGRect(x: CGFloat(screen.cursorCol) * w, y: CGFloat(screen.cursorRow) * h, width: w, height: h)
        let c = color(screen.cursorColor)
        c.setFill()
        c.setStroke()
        if !hasKeyboard {
            ctx.setLineWidth(1)
            ctx.stroke(snapped(r).insetBy(dx: 0.5, dy: 0.5))
            return
        }
        switch screen.cursor {
        case .bar: ctx.fill(snapped(CGRect(x: r.minX, y: r.minY, width: 2, height: h)))
        case .underline: ctx.fill(snapped(CGRect(x: r.minX, y: r.maxY - 2, width: w, height: 2)))
        default:
            ctx.fill(snapped(r))
            // The character under the block, in the ground's color.
            let row = screen.lines[Int(screen.cursorRow)]
            let col = UInt16(screen.cursorCol)
            if let run = row.runs.first(where: { $0.col <= col && col < $0.col + max($0.cells, UInt16($0.text.count)) }), !run.shape {
                let chars = Array(run.text)
                let i = Int(col - run.col)
                if i < chars.count {
                    let font = run.bold ? bold : regular
                    String(chars[i]).draw(
                        at: CGPoint(x: r.minX, y: r.minY + (h - font.lineHeight) / 2),
                        withAttributes: [.font: font, .foregroundColor: color(screen.background)])
                }
            }
        }
    }

    private func color(_ rgb: UInt32) -> UIColor {
        UIColor(
            red: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255, alpha: 1)
    }

    // MARK: Shapes

    /// Draws a character a terminal draws better than a font: blocks,
    /// quadrants, Powerline's separators, rounded corners and every line
    /// drawing from its arms, filling its cell so neighbors meet. False
    /// for one it leaves to the font (Braille).
    private func shape(_ code: UInt32, arms: [UInt8], in r: CGRect, color: UIColor, ctx: CGContext) -> Bool {
        let s = window?.screen.scale ?? 2
        let one = max(1, s.rounded()) / s
        func fill(_ x0: CGFloat, _ y0: CGFloat, _ x1: CGFloat, _ y1: CGFloat) {
            ctx.fill(snapped(CGRect(x: x0, y: y0, width: x1 - x0, height: y1 - y0)))
        }
        func at(_ fx: CGFloat, _ fy: CGFloat) -> CGPoint { CGPoint(x: r.minX + fx * r.width, y: r.minY + fy * r.height) }
        func polygon(_ points: [CGPoint], solid: Bool) {
            let path = UIBezierPath()
            path.move(to: points[0])
            points.dropFirst().forEach { path.addLine(to: $0) }
            if solid {
                path.close()
                path.fill()
            } else {
                path.lineWidth = one
                path.stroke()
            }
        }
        color.setFill()
        color.setStroke()
        switch code {
        case 0x2580...0x2595:
            var (x0, y0, x1, y1, a): (CGFloat, CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 1, 1, 1)
            switch code {
            case 0x2580: (x0, y0, x1, y1) = (0, 0, 1, 0.5)
            case 0x2581...0x2588: y0 = 1 - CGFloat(code - 0x2580) / 8
            case 0x2589...0x258F: x1 = CGFloat(0x2590 - code) / 8
            case 0x2590: x0 = 0.5
            case 0x2591: a = 0.25
            case 0x2592: a = 0.5
            case 0x2593: a = 0.75
            case 0x2594: y1 = 0.125
            default: x0 = 0.875
            }
            color.withAlphaComponent(a).setFill()
            fill(at(x0, 0).x, at(0, y0).y, at(x1, 0).x, at(0, y1).y)
            return true
        case 0x2596...0x259F:
            let q: [Bool]
            switch code {
            case 0x2596: q = [false, false, true, false]
            case 0x2597: q = [false, false, false, true]
            case 0x2598: q = [true, false, false, false]
            case 0x2599: q = [true, false, true, true]
            case 0x259A: q = [true, false, false, true]
            case 0x259B: q = [true, true, true, false]
            case 0x259C: q = [true, true, false, true]
            case 0x259D: q = [false, true, false, false]
            case 0x259E: q = [false, true, true, false]
            default: q = [false, true, true, true]
            }
            for (i, on) in q.enumerated() where on {
                let (xa, xb) = i % 2 == 0 ? (r.minX, r.midX) : (r.midX, r.maxX)
                let (ya, yb) = i < 2 ? (r.minY, r.midY) : (r.midY, r.maxY)
                fill(xa, ya, xb, yb)
            }
            return true
        case 0xE0B0: polygon([at(0, 0), at(1, 0.5), at(0, 1)], solid: true); return true
        case 0xE0B2: polygon([at(1, 0), at(1, 1), at(0, 0.5)], solid: true); return true
        case 0xE0B1: polygon([at(0, 0), at(1, 0.5), at(0, 1)], solid: false); return true
        case 0xE0B3: polygon([at(1, 0), at(0, 0.5), at(1, 1)], solid: false); return true
        case 0xE0B8: polygon([at(0, 0), at(1, 1), at(0, 1)], solid: true); return true
        case 0xE0BA: polygon([at(1, 0), at(1, 1), at(0, 1)], solid: true); return true
        case 0xE0BC: polygon([at(0, 0), at(1, 0), at(0, 1)], solid: true); return true
        case 0xE0BE: polygon([at(0, 0), at(1, 0), at(1, 1)], solid: true); return true
        case 0x2571: polygon([at(1, 0), at(0, 1)], solid: false); return true
        case 0x2572: polygon([at(0, 0), at(1, 1)], solid: false); return true
        case 0x2573:
            polygon([at(1, 0), at(0, 1)], solid: false)
            polygon([at(0, 0), at(1, 1)], solid: false)
            return true
        case 0x256D...0x2570:
            // A quarter circle between two light arms.
            let (sx, sy): (CGFloat, CGFloat) =
                code == 0x256D ? (1, 1) : code == 0x256E ? (-1, 1) : code == 0x256F ? (-1, -1) : (1, -1)
            let rad = min(r.width, r.height) / 2
            let path = UIBezierPath()
            path.move(to: CGPoint(x: r.midX, y: sy > 0 ? r.maxY : r.minY))
            path.addLine(to: CGPoint(x: r.midX, y: r.midY + sy * rad))
            path.addQuadCurve(
                to: CGPoint(x: r.midX + sx * rad, y: r.midY), controlPoint: CGPoint(x: r.midX, y: r.midY))
            path.addLine(to: CGPoint(x: sx > 0 ? r.maxX : r.minX, y: r.midY))
            path.lineWidth = one
            path.stroke()
            return true
        default:
            guard arms.count == 5 else { return false }
            boxLines(Array(arms[0..<4]), dashes: arms[4], in: r, one: one, fill: fill)
            return true
        }
    }

    /// A line-drawing character from its arms (left, right, up, down; 1
    /// light, 2 heavy, 3 double), as the desktop's drawer draws it.
    private func boxLines(
        _ arms: [UInt8], dashes: UInt8, in r: CGRect, one: CGFloat,
        fill: (CGFloat, CGFloat, CGFloat, CGFloat) -> Void
    ) {
        let (left, right, up, down) = (arms[0], arms[1], arms[2], arms[3])
        let cx = r.midX, cy = r.midY
        func width(_ a: UInt8) -> CGFloat { a == 2 ? one * 2 : one }
        if dashes > 1 {
            let n = CGFloat(dashes)
            if left > 0 {
                let w = width(left), step = r.width / n
                for i in 0..<Int(dashes) {
                    let x0 = r.minX + step * CGFloat(i)
                    fill(x0, cy - w / 2, x0 + step * 0.6, cy + w / 2)
                }
            } else {
                let w = width(up), step = r.height / n
                for i in 0..<Int(dashes) {
                    let y0 = r.minY + step * CGFloat(i)
                    fill(cx - w / 2, y0, cx + w / 2, y0 + step * 0.6)
                }
            }
            return
        }
        let g = max(one * 1.5, one * 2), t = one / 2
        let half = arms.map { $0 == 3 ? 0 : width($0) }.max()! / 2
        let acrossV = up == 3 || down == 3, acrossH = left == 3 || right == 3
        if left == 1 || left == 2 {
            let end = acrossV && right == 0 ? cx - g + t : cx + half
            fill(r.minX, cy - width(left) / 2, end, cy + width(left) / 2)
        }
        if right == 1 || right == 2 {
            let start = acrossV && left == 0 ? cx + g - t : cx - half
            fill(start, cy - width(right) / 2, r.maxX, cy + width(right) / 2)
        }
        if up == 1 || up == 2 {
            let end = acrossH && down == 0 ? cy - g + t : cy + half
            fill(cx - width(up) / 2, r.minY, cx + width(up) / 2, end)
        }
        if down == 1 || down == 2 {
            let start = acrossH && up == 0 ? cy + g - t : cy - half
            fill(cx - width(down) / 2, start, cx + width(down) / 2, r.maxY)
        }
        func side(_ there: UInt8) -> CGFloat { there == 3 ? -g : there == 0 ? g : 0 }
        if left == 3 {
            fill(r.minX, cy - g - t, cx + side(up) + t, cy - g + t)
            fill(r.minX, cy + g - t, cx + side(down) + t, cy + g + t)
        }
        if right == 3 {
            fill(cx - side(up) - t, cy - g - t, r.maxX, cy - g + t)
            fill(cx - side(down) - t, cy + g - t, r.maxX, cy + g + t)
        }
        if up == 3 {
            fill(cx - g - t, r.minY, cx - g + t, cy + side(left) + t)
            fill(cx + g - t, r.minY, cx + g + t, cy + side(right) + t)
        }
        if down == 3 {
            fill(cx - g - t, cy - side(left) - t, cx - g + t, r.maxY)
            fill(cx + g - t, cy - side(right) - t, cx + g + t, r.maxY)
        }
    }
}

/// A terminal on screen: the grid, the keyboard (the Terminal Keyboard
/// and the key row, as in a session), and touch.
///
/// - A tap raises the keyboard; in a program that reads the mouse (htop,
///   vim with `mouse=a`) it is also a click there.
/// - One finger dragged up or down scrolls back through the scrollback, or
///   in a full-screen program sends it the wheel.
/// - Touch and hold selects a word; moving the finger extends it; lifting
///   offers Copy, Select All and Paste.
/// - Pinch changes the text's size, which the app remembers; the grid
///   reflows to the new width.
final class TerminalHostView: UIView, UIGestureRecognizerDelegate, UIEditMenuInteractionDelegate {
    let canvas = TerminalCanvas()
    let keyboard = KeyboardField()
    var session: TerminalSession? {
        didSet {
            keyboard.sink = { [weak self] in self?.session }
            told = nil
            setNeedsLayout()
        }
    }
    /// The grid's size the session was last told.
    private var told: (UInt16, UInt16)?
    private var scrollCarry: CGFloat = 0
    private var momentum: CADisplayLink?
    private var velocity: CGFloat = 0
    private var pinchStart: CGFloat = 12
    private lazy var menu = UIEditMenuInteraction(delegate: self)
    private var selecting = false

    static let sizeKey = "terminal.fontSize"

    override init(frame: CGRect) {
        super.init(frame: frame)
        clipsToBounds = true
        addSubview(canvas)
        keyboard.terminal = true
        keyboard.showsPreview = false
        keyboard.frame = CGRect(x: 0, y: 0, width: 1, height: 1)
        keyboard.alpha = 0.01
        addSubview(keyboard)
        keyboard.onPaste = { [weak self] text, _ in
            if let text { self?.session?.paste(text: text) }
        }
        let saved = UserDefaults.standard.double(forKey: Self.sizeKey)
        canvas.fontSize = saved >= 8 ? saved : 12
        addInteraction(menu)

        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned(_:)))
        pan.maximumNumberOfTouches = 1
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(held(_:)))
        hold.minimumPressDuration = 0.35
        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(pinched(_:)))
        for g in [tap, pan, hold, pinch] as [UIGestureRecognizer] {
            g.delegate = self
            addGestureRecognizer(g)
        }
        isAccessibilityElement = true
        accessibilityTraits = [.allowsDirectInteraction]
        accessibilityLabel = "Terminal"
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override func layoutSubviews() {
        super.layoutSubviews()
        let body = Kit.terminalBody(width: bounds.width)
        let inset = bounds.insetBy(dx: body, dy: body)
        let cell = canvas.cell
        let cols = max(2, Int(inset.width / cell.width))
        let rows = max(1, Int(inset.height / cell.height))
        canvas.frame = CGRect(
            x: inset.minX, y: inset.minY,
            width: CGFloat(cols) * cell.width, height: CGFloat(rows) * cell.height)
        let size = (UInt16(cols), UInt16(rows))
        if let session, told == nil || told! != size {
            told = size
            let scale = window?.screen.scale ?? 2
            session.resize(
                cols: size.0, rows: size.1, cellW: UInt16(cell.width * scale), cellH: UInt16(cell.height * scale))
        }
    }

    /// The grid this view lays out now, for a session about to start.
    func grid() -> (cols: UInt16, rows: UInt16, cellW: UInt16, cellH: UInt16) {
        let body = Kit.terminalBody(width: bounds.width)
        let inset = bounds.insetBy(dx: body, dy: body)
        let cell = canvas.cell
        let scale = window?.screen.scale ?? 2
        return (
            UInt16(max(2, Int(inset.width / cell.width))), UInt16(max(1, Int(inset.height / cell.height))),
            UInt16(cell.width * scale), UInt16(cell.height * scale)
        )
    }

    func redraw() {
        guard let session else { return }
        let screen = session.screen()
        canvas.screen = screen
        backgroundColor = canvas.backgroundColor(for: screen)
        selecting = screen.selecting
        if UIAccessibility.isVoiceOverRunning {
            // What the screen says, line by line, for VoiceOver.
            accessibilityValue = screen.lines.map { line in
                var text = ""
                for run in line.runs {
                    let pad = Int(run.col) - text.count
                    if pad > 0 { text += String(repeating: " ", count: pad) }
                    text += run.text
                }
                return text.trimmingCharacters(in: .whitespaces)
            }.filter { !$0.isEmpty }.joined(separator: "\n")
        }
    }

    func focus() {
        canvas.hasKeyboard = true
        // Under a laptop's deck the deck's keys type here: the phone's own
        // keyboard would cover them.
        if onDeck {
            if keyboard.isFirstResponder { _ = keyboard.resignFirstResponder() }
            return
        }
        if !keyboard.isFirstResponder { keyboard.becomeFirstResponder() }
    }

    /// A phone stood up like a laptop types here with the deck's keys
    /// (`TerminalDeck`), so the phone's own keyboard stays away.
    var onDeck = false {
        didSet {
            guard onDeck != oldValue else { return }
            if onDeck {
                if keyboard.isFirstResponder { _ = keyboard.resignFirstResponder() }
                canvas.hasKeyboard = true
            } else if window != nil {
                focus()
            }
        }
    }

    /// The surface whose drags scroll this terminal too: the deck's
    /// trackpad.
    private weak var scrollSurface: UIView?
    private var surfacePan: UIPanGestureRecognizer?

    /// Makes drags on `surface` scroll the scrollback, as drags on the
    /// text do, with one finger or two.
    func scrolls(from surface: UIView) {
        guard scrollSurface !== surface else { return }
        if let surfacePan { surfacePan.view?.removeGestureRecognizer(surfacePan) }
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned(_:)))
        pan.maximumNumberOfTouches = 2
        surface.addGestureRecognizer(pan)
        scrollSurface = surface
        surfacePan = pan
    }

    @objc private func tapped(_ g: UITapGestureRecognizer) {
        stopMomentum()
        if selecting {
            session?.clearSelection()
            return
        }
        let (col, row) = canvas.cellAt(g.location(in: canvas))
        session?.click(col: col, row: row)
        focus()
    }

    @objc private func panned(_ g: UIPanGestureRecognizer) {
        let h = canvas.cell.height
        switch g.state {
        case .began:
            stopMomentum()
            scrollCarry = 0
        case .changed:
            scrollCarry += g.translation(in: g.view).y
            g.setTranslation(.zero, in: g.view)
            let lines = Int(scrollCarry / h)
            if lines != 0 {
                scrollCarry -= CGFloat(lines) * h
                session?.scroll(lines: Int32(lines))
            }
        case .ended:
            velocity = g.velocity(in: g.view).y
            if abs(velocity) > 300 { startMomentum() }
        default: break
        }
    }

    private func startMomentum() {
        momentum = CADisplayLink(target: self, selector: #selector(glide(_:)))
        momentum?.add(to: .main, forMode: .common)
    }

    private func stopMomentum() {
        momentum?.invalidate()
        momentum = nil
    }

    @objc private func glide(_ link: CADisplayLink) {
        let dt = link.targetTimestamp - link.timestamp
        scrollCarry += velocity * dt
        velocity *= pow(0.12, dt)
        let h = canvas.cell.height
        let lines = Int(scrollCarry / h)
        if lines != 0 {
            scrollCarry -= CGFloat(lines) * h
            session?.scroll(lines: Int32(lines))
        }
        if abs(velocity) < 40 { stopMomentum() }
    }

    @objc private func held(_ g: UILongPressGestureRecognizer) {
        let (col, row) = canvas.cellAt(g.location(in: canvas))
        switch g.state {
        case .began:
            Haptic.selection()
            session?.selectAt(col: col, row: row, by: .word)
        case .changed:
            session?.selectTo(col: col, row: row)
        case .ended:
            let at = g.location(in: self)
            menu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: at))
        default: break
        }
    }

    /// Settings changed the text size.
    func setFontSize(_ size: CGFloat) {
        guard size != canvas.fontSize else { return }
        canvas.fontSize = size
        setNeedsLayout()
    }

    @objc private func pinched(_ g: UIPinchGestureRecognizer) {
        switch g.state {
        case .began: pinchStart = canvas.fontSize
        case .changed:
            let size = min(24, max(8, (pinchStart * g.scale * 2).rounded() / 2))
            if size != canvas.fontSize {
                canvas.fontSize = size
                TerminalPrefs.shared.fontSize = size
                setNeedsLayout()
            }
        default: break
        }
    }

    func editMenuInteraction(
        _ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration,
        suggestedActions: [UIMenuElement]
    ) -> UIMenu? {
        var items: [UIMenuElement] = []
        let w = terminalWords(host: "")
        if let text = session?.selectedText() {
            items.append(UIAction(title: w.copy, image: UIImage(systemName: "doc.on.doc")) { [weak self] _ in
                UIPasteboard.general.string = text
                self?.session?.clearSelection()
            })
        }
        items.append(UIAction(title: w.selectAll, image: UIImage(systemName: "selection.pin.in.out")) { [weak self] _ in
            self?.session?.selectAll()
            if let self {
                DispatchQueue.main.async {
                    self.menu.presentEditMenu(
                        with: UIEditMenuConfiguration(identifier: nil, sourcePoint: CGPoint(x: self.bounds.midX, y: Kit.s40)))
                }
            }
        })
        if UIPasteboard.general.hasStrings {
            items.append(UIAction(title: w.paste, image: UIImage(systemName: "doc.on.clipboard")) { [weak self] _ in
                guard let text = UIPasteboard.general.string else { return }
                self?.session?.clearSelection()
                self?.session?.paste(text: text)
            })
        }
        return UIMenu(children: items)
    }

    // A hardware keyboard's Cmd+C and Cmd+V, as in any app.
    override var keyCommands: [UIKeyCommand]? {
        let w = terminalWords(host: "")
        return [
            UIKeyCommand(title: w.copy, action: #selector(copySelection), input: "c", modifierFlags: .command),
            UIKeyCommand(title: w.paste, action: #selector(pasteClipboard), input: "v", modifierFlags: .command),
        ]
    }

    @objc private func copySelection() {
        if let text = session?.selectedText() { UIPasteboard.general.string = text }
    }

    @objc private func pasteClipboard() {
        if let text = UIPasteboard.general.string { session?.paste(text: text) }
    }
}

extension TerminalCanvas {
    func backgroundColor(for screen: TerminalGrid) -> UIColor {
        UIColor(
            red: CGFloat((screen.background >> 16) & 0xFF) / 255,
            green: CGFloat((screen.background >> 8) & 0xFF) / 255,
            blue: CGFloat(screen.background & 0xFF) / 255, alpha: 1)
    }
}

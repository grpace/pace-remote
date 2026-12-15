import SwiftUI
import UIKit

/// How the device is held, for the layouts that follow it: where a fold
/// crosses this window, and whether the device is half open.
///
/// An iPhone that folds reports its crease as the window's division
/// region (the iOS 27.1 SDK; compiled only with it, and asked only on iOS
/// 27.1 and later): active while the device is half open, inactive when it
/// is flat, and absent on its cover screen. As Apple asks, the region
/// decides the layout; the hinge (`UIHingeInteraction`) only says when to
/// read it again. Anywhere else there is no fold, and every layout is the
/// flat one. `pace_client::laptop_split` decides what a fold means for a
/// session, `clear_of_crease` where a floating control goes.
@MainActor
final class Posture: ObservableObject {
    /// The fold across this window; nil on a device without one.
    @Published private(set) var fold: Fold?
    /// The window's bounds, which `fold` is in.
    @Published private(set) var bounds: CGRect = .zero
    private var tracker: AnyObject?
    private weak var window: UIWindow?

    /// The part of a band down one side of the window that the safe area
    /// keeps whole for what covers only its top: the iPhone Duo's cover
    /// screen reserves a column at its outer edge for its camera, clock and
    /// signal, which reach 82 points down its 678. Below them the band is
    /// clear (the system's occlusion regions and the status bar say what
    /// covers it), and a floating panel may go there. In window
    /// coordinates. Nil before iOS 27.1, which does not say; where nothing
    /// in the band says why it is kept; where what covers it reaches past
    /// its top quarter (an island halfway down a phone's side); and with
    /// no band, or one at each side.
    var clearBand: CGRect? {
        #if canImport(UIKit, _version: 9127.0.85)
            guard #available(iOS 27.1, *), let window else { return nil }
            let (bounds, insets) = (window.bounds, window.safeAreaInsets)
            let side: CGRect
            if insets.right > 0, insets.left == 0 {
                side = CGRect(x: bounds.maxX - insets.right, y: bounds.minY, width: insets.right, height: bounds.height)
            } else if insets.left > 0, insets.right == 0 {
                side = CGRect(x: bounds.minX, y: bounds.minY, width: insets.left, height: bounds.height)
            } else {
                return nil
            }
            var covered = window.reservedRegions(kind: .occlusion).map(\.frame)
            if let bar = window.windowScene?.statusBarManager?.statusBarFrame, !bar.isEmpty { covered.append(bar) }
            guard let bottom = covered.filter({ $0.intersects(side) }).map(\.maxY).max(),
                bottom <= bounds.minY + bounds.height / 4
            else { return nil }
            return CGRect(x: side.minX, y: bottom, width: side.width, height: bounds.maxY - bottom)
        #else
            return nil
        #endif
    }

    /// Follows `window`'s hinge and crease from now on.
    fileprivate func attach(to window: UIWindow) {
        guard self.window !== window else { return }
        self.window = window
        tracker = nil
        #if canImport(UIKit, _version: 9127.0.85)
            if #available(iOS 27.1, *) {
                tracker = FoldTracker(window: window) { [weak self] fold, bounds in
                    guard let self else { return }
                    if self.bounds != bounds { self.bounds = bounds }
                    guard self.fold != fold else { return }
                    self.fold = fold
                    if let fold {
                        NSLog(
                            "posture: %@, crease at x %.0f y %.0f, %.0f by %.0f",
                            fold.halfOpen ? "half open" : "flat", fold.x, fold.y, fold.width, fold.height)
                    }
                }
            }
        #endif
        #if DEBUG
            standIn(window)
        #endif
    }

    #if DEBUG
        /// `-PaceFoldPose YES` stands in for a phone stood up like a
        /// laptop, for a simulator or a device with no hinge: half open,
        /// its crease across the middle of the window, `-PaceFoldCrease`
        /// points tall (none by default).
        private func standIn(_ window: UIWindow) {
            guard UserDefaults.standard.bool(forKey: "PaceFoldPose") else { return }
            let crease = UserDefaults.standard.double(forKey: "PaceFoldCrease")
            let bounds = window.bounds
            self.bounds = bounds
            fold = Fold(
                halfOpen: true, x: 0, y: Double(bounds.midY) - crease / 2, width: Double(bounds.width),
                height: crease)
        }
    #endif
}

extension Posture {
    /// The window is too short for a step's actions to stay pinned at its
    /// foot (brand/README.md, "Dialog and Sheet"): a phone held sideways,
    /// or the half above a laptop pose's crease. With the keyboard up,
    /// pinned buttons riding on it would leave the field being typed in
    /// no room at all.
    func short(_ height: UserInterfaceSizeClass?) -> Bool {
        height == .compact || fold.map { $0.halfOpen && $0.width >= $0.height } == true
    }
}

/// Finds the window a view tree is in, for `Posture`.
struct PostureProbe: UIViewRepresentable {
    let posture: Posture

    func makeUIView(context: Context) -> Probe {
        let view = Probe()
        view.posture = posture
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ view: Probe, context: Context) {}

    final class Probe: UIView {
        weak var posture: Posture?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if let window { posture?.attach(to: window) }
        }
    }
}

#if canImport(UIKit, _version: 9127.0.85)
    /// The crease from the window's division region, active or not, read
    /// again whenever the window lays out (a turn, a resize) and whenever
    /// the hinge moves.
    @available(iOS 27.1, *)
    @MainActor
    private final class FoldTracker {
        private weak var window: UIWindow?
        private var interaction: UIHingeInteraction?
        private let probe = LayoutProbe()
        private let changed: (Fold?, CGRect) -> Void

        init(window: UIWindow, changed: @escaping (Fold?, CGRect) -> Void) {
            self.window = window
            self.changed = changed
            let interaction = UIHingeInteraction { [weak self] _, _ in
                // The region may turn active or inactive without a layout.
                self?.read()
            }
            window.addInteraction(interaction)
            self.interaction = interaction
            probe.frame = window.bounds
            probe.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            probe.isUserInteractionEnabled = false
            probe.backgroundColor = .clear
            probe.onLayout = { [weak self] in self?.read() }
            window.insertSubview(probe, at: 0)
            read()
        }

        deinit {
            let (probe, interaction, window) = (probe, interaction, window)
            Task { @MainActor in
                probe.removeFromSuperview()
                if let interaction { window?.removeInteraction(interaction) }
            }
        }

        /// The frame includes the margins Apple keeps clear of controls
        /// around the crease itself, which is what a layout avoids.
        private func read() {
            guard let window else { return }
            let regions = window.reservedRegions(kind: .division, options: .includeInactive)
            guard let region = regions.first(where: { $0.isActive }) ?? regions.first else {
                changed(nil, window.bounds)
                return
            }
            let frame = region.frame
            changed(
                Fold(
                    halfOpen: region.isActive, x: Double(frame.minX), y: Double(frame.minY),
                    width: Double(frame.width), height: Double(frame.height)),
                window.bounds)
        }
    }

    private final class LayoutProbe: UIView {
        var onLayout: (() -> Void)?

        override func layoutSubviews() {
            super.layoutSubviews()
            onLayout?()
        }
    }
#endif

/// Keeps a floating control laid out at the foot of the window, centered
/// (the page dock), wholly on one side of a half-open crease
/// (`clear_of_crease`), by moving it; it stays where it was laid out on a
/// device that is flat or has no fold. Only its size is measured, which
/// the move does not change, so the move never feeds back into itself.
struct ClearOfCrease: ViewModifier {
    @ObservedObject var posture: Posture
    @State private var size: CGSize = .zero

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
            .offset(shift)
    }

    private var shift: CGSize {
        let bounds = posture.bounds
        guard let fold = posture.fold, fold.halfOpen, size.width > 0, bounds.width > 0 else { return .zero }
        let laid = CGRect(
            x: bounds.midX - size.width / 2, y: bounds.maxY - size.height, width: size.width, height: size.height)
        let clear = clearOfCrease(fold: fold, rect: PlaceRect(laid), bounds: PlaceRect(bounds))
        return CGSize(width: clear.x - Double(laid.minX), height: clear.y - Double(laid.minY))
    }
}

extension PlaceRect {
    init(_ rect: CGRect) {
        self.init(x: Double(rect.minX), y: Double(rect.minY), width: Double(rect.width), height: Double(rect.height))
    }

    var cgRect: CGRect { CGRect(x: x, y: y, width: width, height: height) }
}

extension View {
    /// Keeps this floating control, centered at the window's foot, off a
    /// half-open crease.
    func keptOffCrease(_ posture: Posture) -> some View { modifier(ClearOfCrease(posture: posture)) }
}

extension CGRect {
    init(center: CGPoint, size: CGSize) {
        self.init(x: center.x - size.width / 2, y: center.y - size.height / 2, width: size.width, height: size.height)
    }

    var center: CGPoint { CGPoint(x: midX, y: midY) }
}

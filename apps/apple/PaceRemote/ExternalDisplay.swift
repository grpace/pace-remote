import AVFoundation
import SwiftUI
import UIKit

/// A display plugged into the device (an iPad on a monitor or a
/// television): the computer's screen in front is shown there, whole, and
/// the device's own screen is its trackpad and keyboard.
///
/// iOS gives such a display a scene of its own with no touches
/// (`ExternalDisplayScene`); without one it would mirror the device. An
/// iPad that extends its desktop to the display (Stage Manager) gives it
/// ordinary windows instead, and a window of the app dragged there is a
/// window like any other.
///
/// Which session is shown there is the workspace's choice
/// (`Workspace.refresh`): the screen in front of the window last touched,
/// while `wanted` is on.
@MainActor
final class ExternalDisplay: ObservableObject {
    static let shared = ExternalDisplay()

    /// A display is plugged in.
    @Published private(set) var connected = false
    /// Whether the screen in front is shown on it; remembered on this
    /// device. Off, it shows the app's mark and the picture stays here.
    @Published var wanted = UserDefaults.standard.object(forKey: "externalDisplay.wanted") as? Bool ?? true {
        didSet { UserDefaults.standard.set(wanted, forKey: "externalDisplay.wanted") }
    }
    /// The display's size in its own pixels, long side across: what the
    /// computer is asked for while its screen is there.
    private(set) var pixels = CGSize.zero
    private var view: ExternalPictureView?
    private weak var holder: SessionModel?

    fileprivate func attached(_ view: ExternalPictureView, screen: UIScreen) {
        self.view = view
        let native = screen.nativeBounds.size
        pixels = CGSize(width: max(native.width, native.height), height: min(native.width, native.height))
        NSLog("external display: connected, %.0f x %.0f pixels", pixels.width, pixels.height)
        connected = true
    }

    fileprivate func detached() {
        NSLog("external display: gone")
        view = nil
        connected = false
    }

    #if DEBUG
        private var standInWindow: UIWindow?

        /// `-PaceExternalDisplay YES` stands in for a display plugged
        /// into the device, where a simulator has none to plug in: a
        /// small window in a corner of the device's own screen is that
        /// display (1920 by 1080 pixels, as far as the computer is
        /// told), and everything else runs as it would with one.
        func standInIfAsked() {
            guard UserDefaults.standard.bool(forKey: "PaceExternalDisplay"), standInWindow == nil,
                let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first
            else { return }
            let window = UIWindow(windowScene: scene)
            let bounds = scene.screen.bounds
            let width = min(480, bounds.width - 32)
            window.frame = CGRect(x: bounds.maxX - width - 16, y: 80, width: width, height: width * 9 / 16)
            window.windowLevel = .alert
            window.isUserInteractionEnabled = false
            window.layer.borderWidth = 1
            window.layer.borderColor = KitUI.borderStrong.cgColor
            let controller = UIViewController()
            let view = ExternalPictureView()
            controller.view = view
            window.rootViewController = controller
            window.isHidden = false
            standInWindow = window
            self.view = view
            pixels = CGSize(width: 1920, height: 1080)
            NSLog("external display: a stand-in, %.0f x %.0f pixels", pixels.width, pixels.height)
            connected = true
        }
    #endif

    /// Gives the display to `model`'s picture: the layers to decode onto,
    /// or nil when no display is plugged in.
    func claim(for model: SessionModel) -> (AVSampleBufferDisplayLayer, SharpPicture)? {
        guard let view else { return nil }
        if let holder, holder !== model { holder.project(false) }
        holder = model
        view.showing = true
        return (view.displayLayer, view.sharp)
    }

    /// `model` no longer shows there: the display goes back to the mark.
    func release(_ model: SessionModel) {
        guard holder === model else { return }
        holder = nil
        view?.showing = false
    }

    func setPicture(size: CGSize) { view?.setPicture(size: size) }
    func setPreferBilinear(_ on: Bool) {
        guard let view, view.sharp.preferBilinear != on else { return }
        view.sharp.preferBilinear = on
        view.setNeedsLayout()
    }
    func setCursor(_ cursor: CursorImage) { view?.setCursor(cursor) }
    /// The picture carries the computer's own pointer: none is drawn over it.
    func setPointerInPicture(_ on: Bool) { view?.pointerInPicture = on }
    func movePointer(to fraction: CGPoint) { view?.movePointer(to: fraction) }
}

/// The scene iOS makes for a display plugged into the device.
final class ExternalDisplayScene: NSObject, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        let controller = UIViewController()
        let view = ExternalPictureView()
        controller.view = view
        window.rootViewController = controller
        window.isHidden = false
        self.window = window
        ExternalDisplay.shared.attached(view, screen: scene.screen)
        Appearance.shared.apply()
    }

    func sceneDidDisconnect(_ scene: UIScene) {
        ExternalDisplay.shared.detached()
        window = nil
    }
}

/// What the display shows: the computer's picture, whole and centered,
/// with the remote pointer drawn on it as trackpad mode draws it; or,
/// while nothing is shown there, the app's mark and one line.
final class ExternalPictureView: UIView {
    let displayLayer = AVSampleBufferDisplayLayer()
    /// The picture fitted to the display, through the sharp filter.
    let sharp = SharpPicture()
    private let cursorLayer = CALayer()
    private let idle = UIStackView()
    private var pictureSize = CGSize.zero
    private var pointer = CGPoint(x: 0.5, y: 0.5)
    private var cursorHotspot = CGPoint.zero
    private var cursorPixelSize = CGSize.zero

    /// The picture carries the computer's own pointer: this draws none.
    var pointerInPicture = false {
        didSet { cursorLayer.opacity = pointerInPicture ? 0 : 1 }
    }

    /// A session's picture is here.
    var showing = false {
        didSet {
            displayLayer.isHidden = !showing
            cursorLayer.isHidden = !showing || cursorLayer.contents == nil
            idle.isHidden = showing
            backgroundColor = showing ? .black : KitUI.background
            if !showing {
                displayLayer.sampleBufferRenderer.flush(removingDisplayedImage: true)
                sharp.clear()
                cursorLayer.contents = nil
                pictureSize = .zero
            }
        }
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = KitUI.background
        displayLayer.videoGravity = .resize
        displayLayer.backgroundColor = UIColor.black.cgColor
        displayLayer.isHidden = true
        layer.addSublayer(displayLayer)
        displayLayer.addSublayer(sharp.layer)
        cursorLayer.isHidden = true
        cursorLayer.magnificationFilter = .nearest
        layer.addSublayer(cursorLayer)

        let logo = UIImageView(image: UIImage(named: "Logo"))
        logo.contentMode = .scaleAspectFit
        logo.heightAnchor.constraint(equalToConstant: 48).isActive = true
        let line = UILabel()
        line.text = openWords().externalIdle
        line.font = TypeStyle.body.uiFont()
        line.textColor = KitUI.muted
        line.textAlignment = .center
        line.numberOfLines = 0
        idle.axis = .vertical
        idle.alignment = .center
        idle.spacing = Kit.s24
        idle.addArrangedSubview(logo)
        idle.addArrangedSubview(line)
        idle.translatesAutoresizingMaskIntoConstraints = false
        addSubview(idle)
        NSLayoutConstraint.activate([
            idle.centerXAnchor.constraint(equalTo: centerXAnchor),
            idle.centerYAnchor.constraint(equalTo: centerYAnchor),
            idle.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.8),
        ])
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    func setPicture(size: CGSize) {
        pictureSize = size
        setNeedsLayout()
    }

    /// The whole picture, as large as fits, centered.
    private var pictureRect: CGRect {
        guard pictureSize.width > 0, pictureSize.height > 0, bounds.width > 0 else { return bounds }
        let scale = min(bounds.width / pictureSize.width, bounds.height / pictureSize.height)
        let size = CGSize(width: pictureSize.width * scale, height: pictureSize.height * scale)
        return CGRect(x: bounds.midX - size.width / 2, y: bounds.midY - size.height / 2, width: size.width, height: size.height)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        displayLayer.frame = pictureRect
        sharp.place(
            picture: pictureRect, visible: bounds, pixelsPerPoint: window?.windowScene?.screen.nativeScale ?? 0,
            size: pictureSize)
        CATransaction.commit()
        placeCursor()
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
        cursorLayer.isHidden = !showing
        placeCursor()
    }

    func movePointer(to fraction: CGPoint) {
        pointer = fraction
        placeCursor()
    }

    private func placeCursor() {
        guard !cursorLayer.isHidden, pictureSize.width > 0 else { return }
        let rect = pictureRect
        let scale = rect.width / pictureSize.width
        let at = CGPoint(x: rect.minX + pointer.x * rect.width, y: rect.minY + pointer.y * rect.height)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        cursorLayer.frame = CGRect(
            x: at.x - cursorHotspot.x * scale, y: at.y - cursorHotspot.y * scale,
            width: cursorPixelSize.width * scale, height: cursorPixelSize.height * scale)
        CATransaction.commit()
    }
}

import ImageIO
import SwiftUI
import UIKit
import VideoToolbox

// Last Pictures on an iPhone and iPad (brand/README.md, "Last Picture").
// When one may be kept, for how long and where is the core's
// (`pace_client::pictures`); this takes the decoder's own picture when the
// core asks for one, and draws the kept ones.

/// Takes a session's picture off its decoder, away from the frame path: the
/// computer's picture alone, never the screen with this app's controls on it.
enum PictureTaker {
    private static let queue = DispatchQueue(label: "pace.last-pictures", qos: .utility)
    /// The pictures on their way to the core.
    private static let group = DispatchGroup()
    /// The widest one handed over: the core averages it down to what it
    /// keeps, so words in it stay smooth.
    private static let mostWide = 1920.0

    /// Hands `image` to `session`'s core. Returns at once.
    static func take(_ image: CVImageBuffer, for session: Session) {
        queue.async(group: group) {
            if let taken = small(image) { session.keepPicture(picture: taken) }
        }
    }

    /// Waits until each picture taken is with the core, then until the core
    /// has written it. Off the main thread.
    static func finish(_ device: Device) {
        _ = group.wait(timeout: .now() + 1)
        device.finishLastPictures()
    }

    private static var transfer: VTPixelTransferSession?

    /// The picture as rows of pixels, whatever the decoder's format. Only on
    /// `queue`, which owns `transfer`.
    private static func small(_ image: CVImageBuffer) -> TakenPicture? {
        let size = (Double(CVPixelBufferGetWidth(image)), Double(CVPixelBufferGetHeight(image)))
        guard size.0 > 0, size.1 > 0 else { return nil }
        let scale = min(1, mostWide / size.0)
        let (width, height) = (max(1, Int(size.0 * scale)), max(1, Int(size.1 * scale)))
        if transfer == nil {
            VTPixelTransferSessionCreate(allocator: nil, pixelTransferSessionOut: &transfer)
        }
        var made: CVPixelBuffer?
        let attributes = [kCVPixelBufferIOSurfacePropertiesKey: [:]] as CFDictionary
        CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_32BGRA, attributes, &made)
        guard let transfer, let made, VTPixelTransferSessionTransferImage(transfer, from: image, to: made) == noErr
        else {
            NSLog("%@", "pictures: the picture could not be read")
            return nil
        }
        CVPixelBufferLockBaseAddress(made, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(made, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(made) else { return nil }
        let stride = CVPixelBufferGetBytesPerRow(made)
        return .pixels(
            width: UInt32(width), height: UInt32(height), stride: UInt32(stride), order: .bgra,
            pixels: Data(bytes: base, count: stride * height))
    }
}

/// Hears from the core, on a thread of its own, that a picture changed.
final class PicturesChanged: LastPicturesListener {
    private let changed: @Sendable () -> Void

    init(_ changed: @escaping @Sendable () -> Void) { self.changed = changed }

    func lastPicturesChanged() { changed() }
}

/// The kept pictures, decoded away from the main thread and held by when
/// each was taken, so a newer one at the same path is read again.
enum PictureImages {
    private static let made: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.countLimit = 48
        return cache
    }()

    private static func key(_ picture: LastPicture, _ small: Bool) -> NSString {
        "\(picture.path)@\(picture.taken)\(small ? "s" : "")" as NSString
    }

    /// The picture, when it was read before.
    static func ready(_ picture: LastPicture, small: Bool) -> UIImage? { made.object(forKey: key(picture, small)) }

    static func load(_ picture: LastPicture, small: Bool) async -> UIImage? {
        if let done = ready(picture, small: small) { return done }
        return await Task.detached(priority: .userInitiated) {
            // A row's picture is 58 points wide; a card's is shown as kept.
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: small ? 320 : 1200,
            ]
            guard let data = FileManager.default.contents(atPath: picture.path),
                let source = CGImageSourceCreateWithData(data as CFData, nil),
                let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
            else { return nil }
            let ready = UIImage(cgImage: image)
            made.setObject(ready, forKey: key(picture, small))
            return ready
        }.value
    }
}

/// What a computer's screen last showed (brand/README.md, "Last Picture"):
/// cut to the room it is given from its bottom, with the picture's edge. With
/// none, the device's drawing by its kind.
struct LastPictureView: View {
    let picture: LastPicture?
    let kind: DeviceKind
    let radius: CGFloat
    /// The drawing's size, where there is no picture.
    var glyph = Kit.iconTouch
    /// What is behind the drawing: a card's quiet fill, or the ground's.
    var ground = Kit.quiet
    /// A row's: read smaller.
    var small = false
    @State private var shown: (taken: UInt64, image: UIImage)?

    var body: some View {
        ZStack {
            ground
            if let image {
                Color.clear
                    .overlay(alignment: .top) { Image(uiImage: image).resizable().scaledToFill() }
                    .id(picture?.taken)
                    .transition(.opacity)
            } else if picture == nil {
                KitIcon(kind.icon, size: glyph).foregroundStyle(Kit.muted)
            }
        }
        .animation(Motion.animation(.state), value: shown?.taken)
        .clipShape(Kit.continuous(radius))
        .overlay(Kit.continuous(radius).strokeBorder(Kit.pictureEdge, lineWidth: Kit.border1))
        .accessibilityHidden(true)
        .task(id: picture) {
            guard let picture, PictureImages.ready(picture, small: small) == nil else { return }
            if let image = await PictureImages.load(picture, small: small) { shown = (picture.taken, image) }
        }
        .onChange(of: picture, initial: true) { _, now in
            if let now, let ready = PictureImages.ready(now, small: small) { shown = (now.taken, ready) }
        }
    }

    /// The picture now, or the last one while a newer one is read.
    private var image: UIImage? {
        guard let picture else { return nil }
        return PictureImages.ready(picture, small: small) ?? shown?.image
    }
}

extension DeviceKind {
    var icon: KitIcon.Name {
        switch self {
        case .desktop: return .desktop
        case .laptop: return .laptop
        case .server: return .server
        case .phone: return .phone
        case .tablet: return .tablet
        }
    }
}

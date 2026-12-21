import CoreVideo
import Metal
import QuartzCore
import UIKit

/// The picture at another size than the stream's, drawn through the sharp
/// filter every viewer uses (docs/architecture.md, "The Picture at Another
/// Size") instead of the compositor's bilinear scaling.
///
/// The display layer (`AVSampleBufferDisplayLayer`) shows the picture one
/// to one. When the picture is fitted to a screen of another size, zoomed,
/// or on a display plugged into the device, this Metal layer, a sublayer
/// of the display layer over the part of it in view, draws each picture
/// from the same IOSurface (`CVMetalTextureCache`, no copy) with the shader
/// the Mac viewer uses (`crates/pace-viewer/shaders/picture.metal`) and
/// covers it. Once it covers, the display layer is not given the pictures
/// as well (`show` says so), so each picture is put on screen once; when it
/// stops covering, the newest picture goes back to the display layer
/// (`onUncover`) before this layer hides, so no older picture shows.
///
/// Drawing is on a queue of its own: the decode thread only hands the
/// newest picture over and goes on, and a picture that comes while one is
/// waiting replaces it, as the display layer drops a burst. A drawable is
/// presented as soon as it is drawn, so it reaches the screen at the same
/// refresh the display layer's picture would. Until this layer has drawn
/// (the shader compiles the first time, a fraction of a second), and when
/// anything fails, the display layer's own picture is what shows.
///
/// `-PaceScaler linear` turns it off, for before and after pictures.
final class SharpPicture: @unchecked Sendable {
    /// Whether the sharp filter was chosen: `-PaceScaler linear` leaves
    /// every size to the compositor's bilinear scaling, as before.
    static let chosen = UserDefaults.standard.string(forKey: "PaceScaler") != "linear"
    /// True when `-PaceScaler sharp` explicitly forced the sharp filter.
    static let forced = UserDefaults.standard.string(forKey: "PaceScaler") == "sharp"
    /// Set by the active picture preset (true for Games): skips the Metal
    /// sharp pass unless `forced` so `AVSampleBufferDisplayLayer` presents
    /// directly via hardware overlay.
    var preferBilinear = false

    /// Goes inside the display layer, above its picture.
    let layer = CAMetalLayer()

    /// Where to draw, worked out on the main thread.
    private struct Geometry: Equatable {
        /// The drawable's size in pixels: the part of the picture in view.
        var drawable: CGSize
        /// The picture's top-left corner in the drawable's pixels.
        var origin: SIMD2<Float>
        /// Drawable pixels per stream pixel, each way.
        var scale: SIMD2<Float>
    }

    private let lock = NSLock()
    /// The newest picture, and when it was handed over (media time).
    private var latest: CVPixelBuffer?
    private var latestAt: CFTimeInterval = 0
    /// When the newest picture is to be on the glass (host time), 0 for
    /// at once: paced to the refresh (`VideoDecoder.smooth`).
    private var latestDue: CFTimeInterval = 0
    /// nil while the display layer shows the picture by itself.
    private var geometry: Geometry?
    /// A draw is on the queue: a picture coming meanwhile waits for it.
    private var scheduled = false
    /// The layer is hidden until a picture is drawn into it.
    private var revealing = false
    /// Counts each start and stop, so a reveal from an earlier start is
    /// dropped.
    private var turn = 0
    /// This layer has drawn and shows over the display layer, which needs
    /// no pictures meanwhile.
    private var covering = false

    /// Called on the main thread when this layer stops covering the
    /// display layer, before it hides: the newest picture goes there.
    var onUncover: (() -> Void)?

    init() {
        layer.pixelFormat = .bgra8Unorm
        // Two drawables, not three: at most one picture waits for the
        // screen behind the one shown, rather than two queued a refresh
        // apart.
        layer.maximumDrawableCount = 2
        layer.framebufferOnly = true
        layer.isOpaque = true
        layer.isHidden = true
        layer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        layer.device = Self.device
    }

    /// Lays the layer over the picture. `picture` is the display layer's
    /// frame, `visible` the part of its superlayer in view, both in that
    /// superlayer's points; `pixelsPerPoint` the screen's; `size` the
    /// stream picture's pixels. One to one, or with linear chosen, the
    /// layer hides and the display layer shows the picture alone. Called
    /// on the main thread, inside the caller's transaction.
    func place(picture: CGRect, visible: CGRect, pixelsPerPoint s: CGFloat, size: CGSize) {
        var next: Geometry?
        if Self.chosen, Self.forced || !preferBilinear, Self.device != nil, size.width > 0, size.height > 0, s > 0, picture.width > 0,
            picture.height > 0
        {
            let shown = CGSize(width: picture.width * s, height: picture.height * s)
            let resampled = shown.width.rounded() != size.width || shown.height.rounded() != size.height
            let seen = picture.intersection(visible)
            if resampled, !seen.isNull {
                // The part in view, in whole screen pixels.
                let x0 = (seen.minX * s).rounded(.down), y0 = (seen.minY * s).rounded(.down)
                let x1 = (seen.maxX * s).rounded(.up), y1 = (seen.maxY * s).rounded(.up)
                if x1 - x0 >= 1, y1 - y0 >= 1, x1 - x0 <= 16384, y1 - y0 <= 16384 {
                    layer.frame = CGRect(
                        x: x0 / s - picture.minX, y: y0 / s - picture.minY,
                        width: (x1 - x0) / s, height: (y1 - y0) / s)
                    layer.contentsScale = s
                    next = Geometry(
                        drawable: CGSize(width: x1 - x0, height: y1 - y0),
                        origin: SIMD2(Float(picture.minX * s - x0), Float(picture.minY * s - y0)),
                        scale: SIMD2(Float(shown.width / size.width), Float(shown.height / size.height)))
                }
            }
        }
        lock.lock()
        let changed = next != geometry
        let uncovering = covering && next == nil
        if changed && (geometry == nil || next == nil) {
            turn += 1
            revealing = next != nil
            covering = false
        }
        geometry = next
        let draw = changed && next != nil && latest != nil && !scheduled
        if draw { scheduled = true }
        let hideTurn = turn
        lock.unlock()
        if uncovering {
            // The display layer gets the newest picture, and this layer
            // hides at the next turn of the main loop, once the display
            // layer has it rather than the one it had when covered.
            onUncover?()
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.lock.lock()
                let current = self.turn == hideTurn && self.geometry == nil
                self.lock.unlock()
                if current {
                    CATransaction.begin()
                    CATransaction.setDisableActions(true)
                    self.layer.isHidden = true
                    CATransaction.commit()
                }
            }
        } else if next == nil {
            layer.isHidden = true
        }
        // Nothing new may come for a while (a still screen): what is
        // there is drawn again at the new size.
        if draw { Self.queue.async { self.draw() } }
    }

    /// A new picture. Called on the decoder's thread; never waits. Returns
    /// whether this layer covers the display layer, which then need not be
    /// given the picture.
    func show(_ image: CVPixelBuffer, at due: CFTimeInterval = 0) -> Bool {
        lock.lock()
        latest = image
        latestDue = due
        latestAt = CACurrentMediaTime()
        let draw = geometry != nil && !scheduled
        if draw { scheduled = true }
        let covers = covering
        lock.unlock()
        if draw { Self.queue.async { self.draw() } }
        return covers
    }

    /// No picture here any more. Main thread.
    func clear() {
        lock.lock()
        latest = nil
        geometry = nil
        turn += 1
        covering = false
        lock.unlock()
        layer.isHidden = true
    }

    private func draw() {
        lock.lock()
        guard latest != nil, let size = geometry?.drawable, Self.renderer != nil else {
            scheduled = false
            lock.unlock()
            return
        }
        lock.unlock()
        if layer.drawableSize != size { layer.drawableSize = size }
        // The wait for a drawable, up to a refresh, comes before the picture
        // is chosen: the newest one there is once it ends is what is drawn.
        let next = layer.nextDrawable()
        lock.lock()
        scheduled = false
        guard let image = latest, let geometry else {
            lock.unlock()
            return
        }
        guard geometry.drawable == size else {
            // Laid out anew meanwhile: drawn at that size.
            scheduled = true
            lock.unlock()
            Self.queue.async { self.draw() }
            return
        }
        guard let drawable = next else {
            lock.unlock()
            return
        }
        let (decodedAt, turn, due) = (latestAt, self.turn, latestDue)
        let reveal = revealing
        revealing = false
        lock.unlock()
        guard let renderer = Self.renderer, let planes = renderer.planes(image),
            let commands = renderer.queue.makeCommandBuffer()
        else {
            // Not drawn: the display layer's own picture stays.
            return
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        guard let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else { return }
        var uniforms = planes.uniforms
        uniforms.origin = geometry.origin
        uniforms.scale = geometry.scale
        encoder.setRenderPipelineState(renderer.pipeline)
        encoder.setFragmentTexture(CVMetalTextureGetTexture(planes.luma), index: 0)
        encoder.setFragmentTexture(CVMetalTextureGetTexture(planes.chroma), index: 1)
        encoder.setFragmentSamplerState(renderer.sampler, index: 0)
        encoder.setFragmentBytes(&uniforms, length: MemoryLayout<Uniforms>.stride, index: 0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
        encoder.endEncoding()
        #if !targetEnvironment(simulator)
            // A simulator's drawables say nothing of when they were shown.
            drawable.addPresentedHandler { shown in
                Self.meter.presented(shown.presentedTime > 0 ? shown.presentedTime - decodedAt : nil)
            }
        #else
            _ = decodedAt
        #endif
        if due > CACurrentMediaTime() {
            commands.present(drawable, atTime: due)
        } else {
            commands.present(drawable)
        }
        commands.addCompletedHandler { [weak self] done in
            // The surface's textures are held until the GPU is done with
            // them.
            withExtendedLifetime(planes) {}
            Self.meter.drawn(gpu: done.gpuEndTime - done.gpuStartTime)
            guard reveal, done.status == .completed else { return }
            DispatchQueue.main.async {
                guard let self else { return }
                self.lock.lock()
                let current = self.turn == turn && self.geometry != nil
                // From now on the display layer is not given the
                // pictures.
                if current { self.covering = true }
                self.lock.unlock()
                if current {
                    CATransaction.begin()
                    CATransaction.setDisableActions(true)
                    self.layer.isHidden = false
                    CATransaction.commit()
                }
            }
        }
        commands.commit()
    }

    private static let device = MTLCreateSystemDefaultDevice()
    /// Every picture's drawing, in turn.
    private static let queue = DispatchQueue(label: "picture.sharp", qos: .userInteractive)
    /// Made the first time a picture is drawn this way, on that queue.
    private static let renderer: Renderer? = device.flatMap { Renderer(device: $0) }
    private static let meter = SharpMeter()
}

/// What picture.metal's `Uniforms` holds, in the same layout.
private struct Uniforms {
    var r = SIMD4<Float>()
    var g = SIMD4<Float>()
    var b = SIMD4<Float>()
    var extent = SIMD2<Float>(1, 1)
    var size = SIMD2<Float>()
    var origin = SIMD2<Float>()
    var scale = SIMD2<Float>(1, 1)
    var full: UInt32 = 0
    var pad: (UInt32, UInt32, UInt32) = (0, 0, 0)
}

/// A picture's two planes as textures, and how to turn them into colors.
private struct Planes {
    let luma: CVMetalTexture
    let chroma: CVMetalTexture
    let uniforms: Uniforms
}

/// The device's pipeline for the sharp filter, made once.
private final class Renderer {
    let queue: MTLCommandQueue
    let pipeline: MTLRenderPipelineState
    let sampler: MTLSamplerState
    private let cache: CVMetalTextureCache

    init?(device: MTLDevice) {
        do {
            guard let url = Bundle.main.url(forResource: "picture", withExtension: "msl") else {
                NSLog("%@", "picture: the sharp filter's shader is not in the app")
                return nil
            }
            let library = try device.makeLibrary(source: String(contentsOf: url, encoding: .utf8), options: nil)
            let describe = MTLRenderPipelineDescriptor()
            describe.vertexFunction = library.makeFunction(name: "pace_vertex")
            describe.fragmentFunction = library.makeFunction(name: "pace_sharp")
            describe.colorAttachments[0].pixelFormat = .bgra8Unorm
            pipeline = try device.makeRenderPipelineState(descriptor: describe)
        } catch {
            NSLog("%@", "picture: the sharp filter would not compile: \(error.localizedDescription)")
            return nil
        }
        let sampling = MTLSamplerDescriptor()
        sampling.minFilter = .linear
        sampling.magFilter = .linear
        sampling.sAddressMode = .clampToEdge
        sampling.tAddressMode = .clampToEdge
        var cache: CVMetalTextureCache?
        guard let queue = device.makeCommandQueue(), let sampler = device.makeSamplerState(descriptor: sampling),
            CVMetalTextureCacheCreate(nil, nil, device, nil, &cache) == kCVReturnSuccess, let cache
        else {
            NSLog("%@", "picture: the sharp filter could not be set up")
            return nil
        }
        self.queue = queue
        self.sampler = sampler
        self.cache = cache
        NSLog("%@", "picture: drawing at other sizes with the sharp filter")
    }

    /// `image`'s planes and colors, or nil for a format this does not
    /// draw (the display layer's picture then stays).
    func planes(_ image: CVPixelBuffer) -> Planes? {
        let bits: Int
        let full: Bool
        switch CVPixelBufferGetPixelFormatType(image) {
        case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_422YpCbCr8BiPlanarVideoRange,
            kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange:
            (bits, full) = (8, false)
        case kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVPixelFormatType_422YpCbCr8BiPlanarFullRange,
            kCVPixelFormatType_444YpCbCr8BiPlanarFullRange:
            (bits, full) = (8, true)
        case kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange, kCVPixelFormatType_422YpCbCr10BiPlanarVideoRange,
            kCVPixelFormatType_444YpCbCr10BiPlanarVideoRange:
            (bits, full) = (10, false)
        case kCVPixelFormatType_420YpCbCr10BiPlanarFullRange, kCVPixelFormatType_422YpCbCr10BiPlanarFullRange,
            kCVPixelFormatType_444YpCbCr10BiPlanarFullRange:
            (bits, full) = (10, true)
        default:
            return nil
        }
        guard CVPixelBufferGetPlaneCount(image) == 2,
            let luma = texture(image, plane: 0, format: bits == 8 ? .r8Unorm : .r16Unorm),
            let chroma = texture(image, plane: 1, format: bits == 8 ? .rg8Unorm : .rg16Unorm)
        else { return nil }
        let width = CVPixelBufferGetWidth(image), height = CVPixelBufferGetHeight(image)
        var u = Uniforms()
        u.size = SIMD2(Float(width), Float(height))
        u.full = CVPixelBufferGetWidthOfPlane(image, 1) == CVPixelBufferGetWidthOfPlane(image, 0) ? 1 : 0
        // One code value as the texture reads it: 8 bits as they are, 10
        // in the top of 16.
        let unit: Float = bits == 8 ? 1 / 255 : 64 / 65535
        let top: Float = bits == 8 ? 255 : 1023
        let mid: Float = bits == 8 ? 128 : 512
        let (ys, yOffset, cs): (Float, Float, Float) =
            full
            ? (1 / (top * unit), 0, 1 / (top * unit))
            : (1 / (219 * (top + 1) / 256 * unit), 16 * (top + 1) / 256 * unit, 1 / (224 * (top + 1) / 256 * unit))
        let cOffset = mid * unit
        let (kr, kb) = Self.coefficients(image)
        let kg = 1 - kr - kb
        func row(_ y: Float, _ cb: Float, _ cr: Float) -> SIMD4<Float> {
            SIMD4(y, cb, cr, -(y * yOffset) - (cb + cr) * cOffset)
        }
        u.r = row(ys, 0, 2 * (1 - kr) * cs)
        u.g = row(ys, -2 * kb * (1 - kb) / kg * cs, -2 * kr * (1 - kr) / kg * cs)
        u.b = row(ys, 2 * (1 - kb) * cs, 0)
        return Planes(luma: luma, chroma: chroma, uniforms: u)
    }

    private func texture(_ image: CVPixelBuffer, plane: Int, format: MTLPixelFormat) -> CVMetalTexture? {
        var texture: CVMetalTexture?
        let status = CVMetalTextureCacheCreateTextureFromImage(
            nil, cache, image, nil, format, CVPixelBufferGetWidthOfPlane(image, plane),
            CVPixelBufferGetHeightOfPlane(image, plane), plane, &texture)
        return status == kCVReturnSuccess ? texture : nil
    }

    /// The matrix's red and blue weights, from what the decoder attached;
    /// BT.709 when it says nothing.
    private static func coefficients(_ image: CVPixelBuffer) -> (Float, Float) {
        guard let matrix = CVBufferCopyAttachment(image, kCVImageBufferYCbCrMatrixKey, nil) else {
            return (0.2126, 0.0722)
        }
        func names(_ name: CFString) -> Bool { CFEqual(matrix, name) }
        if names(kCVImageBufferYCbCrMatrix_ITU_R_601_4) || names(kCVImageBufferYCbCrMatrix_SMPTE_240M_1995) {
            return (0.299, 0.114)
        }
        if names(kCVImageBufferYCbCrMatrix_ITU_R_2020) { return (0.2627, 0.0593) }
        return (0.2126, 0.0722)
    }
}

/// The GPU's time for each sharp draw and how long a picture took from
/// the decoder to the screen this way: said in the log every few seconds,
/// beside the decoder's own numbers (`DecodeMeter`).
private final class SharpMeter: @unchecked Sendable {
    private let lock = NSLock()
    private var gpu: [Double] = []
    private var delays: [Double] = []
    private var missed = 0
    private var since: CFTimeInterval = 0

    func drawn(gpu seconds: CFTimeInterval) {
        lock.lock()
        defer { lock.unlock() }
        if gpu.count < 1024, seconds > 0 { gpu.append(seconds * 1000) }
        let now = CACurrentMediaTime()
        if since == 0 { since = now }
        if now - since >= 5 { report(now) }
    }

    func presented(_ seconds: CFTimeInterval?) {
        lock.lock()
        defer { lock.unlock() }
        if let seconds {
            if delays.count < 1024 { delays.append(seconds * 1000) }
        } else {
            missed += 1
        }
    }

    private func report(_ now: CFTimeInterval) {
        func at(_ values: [Double], _ q: Double) -> Double {
            values.isEmpty ? 0 : values.sorted()[Int(Double(values.count - 1) * q)]
        }
        // A simulator's drawables never say when they were shown.
        let shown =
            delays.isEmpty && missed == 0
            ? "when they reached the screen is not known here"
            : String(
                format: "decoded to on screen p50 %.1f ms p95 %.1f ms; %d never shown", at(delays, 0.5),
                at(delays, 0.95), missed)
        NSLog(
            "%@",
            String(
                format: "picture: %d sharp draws in %.1f s, GPU p50 %.2f ms p95 %.2f ms; %@",
                gpu.count, now - since, at(gpu, 0.5), at(gpu, 0.95), shown))
        gpu.removeAll(keepingCapacity: true)
        delays.removeAll(keepingCapacity: true)
        missed = 0
        since = now
    }
}

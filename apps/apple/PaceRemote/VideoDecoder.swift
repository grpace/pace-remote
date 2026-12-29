import AVFoundation
import UIKit
import CoreMedia
import VideoToolbox

/// Decodes the stream with VideoToolbox and puts each picture on screen.
///
/// Frames arrive already split by the Rust core: parameter sets apart, and
/// NAL units behind 4-byte lengths (for AV1, OBUs and an `av1C` record),
/// which is what a format description and a sample buffer take; the
/// sample buffer holds the frame's own bytes, not a copy. Decoding is in
/// hardware and asynchronous: the core's frame thread hands a frame over
/// and goes on to the next, with at most two in the decoder at once, so a
/// frame never waits behind more than one other and nothing queues. Each
/// decoded picture (an IOSurface-backed pixel buffer, never copied) goes to
/// one surface: an `AVSampleBufferDisplayLayer` marked to show at once,
/// which the system compositor puts up at the next refresh, or, shown at
/// another size than the stream's, the sharp filter's layer over it
/// (`SharpPicture`), and then not to the display layer as well. When a
/// burst comes faster than the screen shows, the pictures waiting are
/// dropped for the newest.
///
/// For a preset that favors motion (`smooth`), a picture that comes early
/// is given the time of its turn on the display's refresh (`PresentPacer`,
/// the shared core's, which the display link tells of each refresh,
/// `refresh(at:period:)`): the display layer shows it then (a sample timed
/// on the host's clock, which the layer's timebase follows), as does the
/// sharp filter (`present(_:atTime:)`), so Wi-Fi's jitter does not put two
/// pictures on one refresh and none on the next. Nothing waits on the main
/// thread. A picture that is not early is shown at once, as without it.
final class VideoDecoder: @unchecked Sendable {
    /// Where pictures go. Set on the main thread before frames arrive.
    private var layer: AVSampleBufferDisplayLayer?
    /// What draws them over that layer at another size.
    private var sharp: SharpPicture?
    /// The last picture decoded, to show again on another layer, or on the
    /// display layer when the sharp filter stops covering it: a screen
    /// where nothing moves sends no new one.
    private var lastImage: CVImageBuffer?
    /// Nothing shows this session's picture (it is open behind another):
    /// after its first picture, frames are not decoded, and the next one
    /// decoded is a keyframe asked for when it shows again.
    var hidden = false {
        didSet {
            guard hidden != oldValue else { return }
            lock.lock()
            waitingForKeyframe = true
            lock.unlock()
            if !hidden { onKeyframeNeeded?() }
        }
    }

    /// The app left the screen, and the system takes the hardware decoder
    /// from it: its decoder is let go now, so the first picture back starts
    /// a new one instead of failing in the old and asking for another
    /// keyframe.
    func away() {
        lock.lock()
        defer { lock.unlock() }
        if let session { retire(session) }
        session = nil
        forgetNext()
        waitingForKeyframe = true
    }

    /// The size of the last picture decoded, zero before the first: for
    /// a view made after pictures began.
    var sizeNow: CGSize {
        out.lock()
        defer { out.unlock() }
        return pictureSize
    }

    /// The last picture decoded, for the computer's card (`PictureTaker`):
    /// held, not copied, so asking costs the frame path nothing.
    var lastPicture: CVImageBuffer? {
        out.lock()
        defer { out.unlock() }
        return lastImage
    }

    /// Where the picture is drawn from now on: the stream view's layer,
    /// or a display plugged into the device, each with what draws it at
    /// another size. The last picture goes there at once.
    func setLayer(_ layer: AVSampleBufferDisplayLayer, sharp: SharpPicture) {
        sharp.onUncover = { [weak self, weak sharp] in
            guard let self, let sharp else { return }
            self.showAgain(under: sharp)
        }
        out.lock()
        defer { out.unlock() }
        self.layer = layer
        self.sharp = sharp
        if let image = lastImage {
            // On the display layer too, whatever covers it: it is what
            // shows until the sharp filter has drawn.
            enqueue(image, on: layer)
            _ = sharp.show(image)
        }
    }

    /// The sharp filter stopped covering the display layer, which was not
    /// given the pictures meanwhile: the last one goes there before the
    /// filter's layer hides. Main thread.
    private func showAgain(under sharp: SharpPicture) {
        out.lock()
        defer { out.unlock() }
        guard sharp === self.sharp, let layer, let image = lastImage else { return }
        enqueue(image, on: layer)
    }

    /// Called on the main thread when the decoded picture's size changes:
    /// the size to lay the stream out by, and whether the host made it
    /// smaller than its full size for a slow network.
    var onPictureSize: ((CGSize, Bool) -> Void)?
    /// Called when the stream cannot be decoded until the next keyframe.
    var onKeyframeNeeded: (() -> Void)?
    /// A frame would not decode, and why (`Session.decodeFailed`).
    var onDecodeFailed: ((String) -> Void)?
    /// Called with each shown frame's capture time, on the decoder's
    /// thread.
    var onShown: ((UInt64) -> Void)?

    /// Guards the decoder: what the frame thread, `prepare` and `reset`
    /// change. Taken before `out`, never inside it, and never by the
    /// decoder's output.
    private let lock = NSLock()
    private var format: CMVideoFormatDescription?
    private var session: VTDecompressionSession?
    /// A decoder opened for a stream the computer said is coming, and the
    /// parameter sets that stream starts with.
    private struct Next {
        let sets: [Data]
        let format: CMVideoFormatDescription
        let session: VTDecompressionSession
    }
    private var next: Next?
    private let opening = DispatchQueue(label: "pace.decoder.ahead", qos: .userInteractive)
    private var waitingForKeyframe = true
    private var lastAsked = Date.distantPast

    /// Guards what the decoder's output touches (the frames in it, the
    /// layers, the last picture), and wakes the frame thread when a frame
    /// leaves the decoder.
    private let out = NSCondition()
    /// A frame in the decoder: what showing its picture needs. Its slot's
    /// number goes to the decoder as the frame's reference, so nothing is
    /// made per frame.
    private struct InFlight {
        var pending = false
        var captureUs: UInt64 = 0
        var reduced = false
        var started: UInt64 = 0
    }
    /// The frames in the decoder, in turn: more slots than may be in it at
    /// once, so a slot comes round again only long after it was freed.
    private var slots = [InFlight](repeating: InFlight(), count: 4)
    private var nextSlot = 0
    private var inFlight = 0
    /// Frames in the decoder at once: the one decoding and one waiting.
    private static let mostInFlight = 2
    /// A frame failed in the decoder after it was handed over: the next
    /// frame waits for a keyframe, and, when the decoder itself broke,
    /// starts a new one.
    private var failedAfter = false
    private var brokeSession = false
    private var pictureSize = CGSize.zero
    /// The decoded pictures' format, made again only when they change.
    private var imageFormat: CMVideoFormatDescription?
    private var meter = DecodeMeter()

    /// When each picture is shown. Its times are `CACurrentMediaTime()`'s
    /// (the host's clock), in nanoseconds, as the display link's are.
    private let pacer = PresentPacer(on: false)
    /// The display link's next refresh and its period, 0
    /// before one: pictures are paced only while it ticks. Under `out`.
    private var lastRefresh: CFTimeInterval = 0
    private var refreshPeriod: CFTimeInterval = 0
    /// `smooth`, as the decoder's thread reads it. Under `out`.
    private var paced = false
    /// The display link's period last logged. Main thread.
    private var pacedPeriod: CFTimeInterval = 0
    /// Follows the host's clock, so a sample timed on it shows at its time.
    private lazy var hostTimebase: CMTimebase? = {
        var timebase: CMTimebase?
        CMTimebaseCreateWithSourceClock(
            allocator: nil, sourceClock: CMClockGetHostTimeClock(), timebaseOut: &timebase)
        guard let timebase else { return nil }
        CMTimebaseSetTime(timebase, time: CMClockGetTime(CMClockGetHostTimeClock()))
        CMTimebaseSetRate(timebase, rate: 1)
        return timebase
    }()

    /// Pictures paced to the display's refresh: the presets that favor
    /// motion (`Session.smoothPresents`). Main thread.
    var smooth = false {
        didSet {
            guard smooth != oldValue else { return }
            pacer.setOn(on: smooth)
            out.lock()
            paced = smooth
            out.unlock()
        }
    }

    private static func nanos(_ t: CFTimeInterval) -> Int64 { Int64(t * 1e9) }

    /// The display link says the next refresh is at `target`, by when a
    /// picture is handed over to be composed for the glass, and one comes
    /// every `period`. Main thread.
    func refresh(at target: CFTimeInterval, period: CFTimeInterval) {
        out.lock()
        lastRefresh = target
        refreshPeriod = period
        let on = paced
        out.unlock()
        guard on, period > 0 else { return }
        pacer.vsync(atNs: Self.nanos(target), periodNs: Self.nanos(period))
        if abs(period - pacedPeriod) > 0.001 {
            pacedPeriod = period
            NSLog("%@", String(format: "decode: pictures paced to a refresh every %.1f ms", period * 1000))
        }
    }

    /// What this device decodes in hardware, best first. AV1 is on the
    /// A17 Pro, M3 and later.
    static func supportedCodecs() -> [VideoCodec] {
        var codecs: [VideoCodec] = []
        if VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1) { codecs.append(.av1) }
        if VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC) { codecs.append(.hevc) }
        codecs.append(.h264)
        return codecs
    }

    /// What a session offers: everything this device decodes. The
    /// person's choice in Settings is asked for apart (`askedCodec`), so a
    /// computer that cannot send it still sends a picture, and says why.
    static func offeredCodecs() -> [VideoCodec] {
        supportedCodecs()
    }

    /// The codec Settings asks for, when this device decodes it.
    static func askedCodec() -> VideoCodec? {
        guard let wanted = VideoCodecChoice.shared.choice.codec, supportedCodecs().contains(wanted) else {
            return nil
        }
        return wanted
    }

    /// What this device also decodes in 4:4:4, for sharper colored text:
    /// HEVC, where its hardware decodes the probe frame.
    static func offered444() -> [VideoCodec] {
        guard offeredCodecs().contains(.hevc), decodes444 else { return [] }
        return [.hevc]
    }

    /// Whether the hardware decoder takes HEVC 4:4:4. The system lists no
    /// such profile, so one frame is decoded, once per system version.
    static let decodes444: Bool = {
        let key = "video.hevc444." + UIDevice.current.systemVersion
        if let known = UserDefaults.standard.object(forKey: key) as? Bool { return known }
        let result = probe444()
        UserDefaults.standard.set(result, forKey: key)
        NSLog("%@", "decode: HEVC 4:4:4 in hardware: \(result)")
        return result
    }()

    private static func probe444() -> Bool {
        let probe = hevc444Probe()
        let sets = probe.parameterSets
        var format: CMVideoFormatDescription?
        let status: OSStatus = sets[0].withUnsafeBytes { vps in
            sets[1].withUnsafeBytes { sps in
                sets[2].withUnsafeBytes { pps in
                    let pointers = [vps, sps, pps].map { $0.bindMemory(to: UInt8.self).baseAddress! }
                    let sizes = sets.map(\.count)
                    return CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                        allocator: kCFAllocatorDefault, parameterSetCount: 3,
                        parameterSetPointers: pointers, parameterSetSizes: sizes,
                        nalUnitHeaderLength: 4, extensions: nil, formatDescriptionOut: &format)
                }
            }
        }
        guard status == noErr, let format else { return false }
        let spec: [CFString: Any] = [
            kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: true
        ]
        var session: VTDecompressionSession?
        guard
            VTDecompressionSessionCreate(
                allocator: nil, formatDescription: format, decoderSpecification: spec as CFDictionary,
                imageBufferAttributes: nil, outputCallback: nil, decompressionSessionOut: &session) == noErr,
            let session
        else { return false }
        defer { VTDecompressionSessionInvalidate(session) }
        let decoder = VideoDecoder()
        guard let sample = decoder.makeSample(probe.data, format) else { return false }
        var decoded = false
        let result = VTDecompressionSessionDecodeFrame(
            session, sampleBuffer: sample, flags: [], infoFlagsOut: nil
        ) { status, _, image, _, _ in
            decoded = status == noErr && image != nil
        }
        return result == noErr && decoded
    }

    /// Whether the decoder takes an H.264 recovery frame, one that refers
    /// back past frames this device lost, so the stream's `frame_num`
    /// skips them (`ConnectOptions.h264Recovery`). Without it a lost H.264
    /// frame costs a keyframe. Each probe stream, as a device that lost 14
    /// frames gets it, is decoded once per system version, and must end in
    /// the pictures the core names.
    static let takesH264Recovery: Bool = {
        let probes = h264RecoveryProbes()
        let tag = probes.compactMap { $0.pictures.first.map { String($0, radix: 16) } }.joined(separator: ".")
        let key = "video.h264recovery.\(tag)." + UIDevice.current.systemVersion
        if let known = UserDefaults.standard.object(forKey: key) as? Bool { return known }
        let result = !probes.isEmpty && probes.allSatisfy(probeH264Recovery)
        UserDefaults.standard.set(result, forKey: key)
        NSLog("%@", "decode: H.264 recovery frames: \(result)")
        return result
    }()

    private static func probeH264Recovery(_ probe: H264RecoveryProbe) -> Bool {
        let sets = probe.parameterSets
        guard sets.count == 2 else { return false }
        var format: CMVideoFormatDescription?
        let status: OSStatus = sets[0].withUnsafeBytes { sps in
            sets[1].withUnsafeBytes { pps in
                let pointers = [sps, pps].map { $0.bindMemory(to: UInt8.self).baseAddress! }
                return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault, parameterSetCount: 2,
                    parameterSetPointers: pointers, parameterSetSizes: sets.map(\.count),
                    nalUnitHeaderLength: 4, formatDescriptionOut: &format)
            }
        }
        guard status == noErr, let format else { return false }
        // As a session's decoder is made, in the layout the digests read.
        let spec: [CFString: Any] = [
            kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: true
        ]
        let attributes: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ]
        var session: VTDecompressionSession?
        guard
            VTDecompressionSessionCreate(
                allocator: nil, formatDescription: format, decoderSpecification: spec as CFDictionary,
                imageBufferAttributes: attributes as CFDictionary, outputCallback: nil,
                decompressionSessionOut: &session) == noErr,
            let session
        else { return false }
        defer { VTDecompressionSessionInvalidate(session) }
        let decoder = VideoDecoder()
        var last: [UInt64] = []
        for frame in probe.frames {
            guard let sample = decoder.makeSample(frame, format) else { return false }
            var digest: UInt64?
            let result = VTDecompressionSessionDecodeFrame(
                session, sampleBuffer: sample, flags: [], infoFlagsOut: nil
            ) { status, _, image, _, _ in
                if status == noErr, let image { digest = pictureDigest(image) }
            }
            guard result == noErr else { return false }
            if let digest { last.append(digest) }
        }
        return Array(last.suffix(probe.pictures.count)) == probe.pictures
    }

    /// A 4:2:0 picture's samples (two planes) run through FNV-1a, 64-bit:
    /// every luma sample row by row, then every Cb, then every Cr, as the
    /// core's `RECOVERY_PROBE_PICTURES` are.
    private static func pictureDigest(_ image: CVImageBuffer) -> UInt64? {
        guard CVPixelBufferGetPlaneCount(image) == 2 else { return nil }
        CVPixelBufferLockBaseAddress(image, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        var digest: UInt64 = 0xcbf2_9ce4_8422_2325
        func eat(_ byte: UInt8) { digest = (digest ^ UInt64(byte)) &* 0x0100_0000_01b3 }
        let width = CVPixelBufferGetWidthOfPlane(image, 0)
        let height = CVPixelBufferGetHeightOfPlane(image, 0)
        guard let luma = CVPixelBufferGetBaseAddressOfPlane(image, 0)?.assumingMemoryBound(to: UInt8.self)
        else { return nil }
        let lumaStride = CVPixelBufferGetBytesPerRowOfPlane(image, 0)
        for y in 0..<height {
            for x in 0..<width { eat(luma[y * lumaStride + x]) }
        }
        let chromaWidth = CVPixelBufferGetWidthOfPlane(image, 1)
        let chromaHeight = CVPixelBufferGetHeightOfPlane(image, 1)
        guard let chroma = CVPixelBufferGetBaseAddressOfPlane(image, 1)?.assumingMemoryBound(to: UInt8.self)
        else { return nil }
        let chromaStride = CVPixelBufferGetBytesPerRowOfPlane(image, 1)
        for half in 0..<2 {
            for y in 0..<chromaHeight {
                for x in 0..<chromaWidth { eat(chroma[y * chromaStride + 2 * x + half]) }
            }
        }
        return digest
    }

    func reset() {
        lock.lock()
        defer { lock.unlock() }
        if let session { retire(session) }
        session = nil
        format = nil
        forgetNext()
        waitingForKeyframe = true
        out.lock()
        layer?.sampleBufferRenderer.flush()
        out.unlock()
    }

    deinit {
        if let session { retire(session) }
        if let next { retire(next.session) }
    }

    /// Lets go of a decoder once what is in it has come out: its output
    /// reaches this object, so none may come after. Under the lock.
    private func retire(_ session: VTDecompressionSession) {
        VTDecompressionSessionWaitForAsynchronousFrames(session)
        VTDecompressionSessionInvalidate(session)
        // A frame the decoder never gave back holds no slot.
        out.lock()
        if inFlight > 0 {
            for i in slots.indices { slots[i].pending = false }
            inFlight = 0
            out.broadcast()
        }
        out.unlock()
    }

    /// Lets go of a decoder opened for a stream that did not come. Under
    /// the lock.
    private func forgetNext() {
        if let next { retire(next.session) }
        next = nil
    }

    /// The stream changes soon to one that starts as `start` does, a
    /// keyframe of a blank picture: where the decoder in use would not take
    /// it, another is opened now and decodes `start`, off the decode
    /// thread, and takes over at the keyframe that carries the same
    /// parameter sets. `ready` is called once there is nothing left to wait
    /// for.
    func prepare(_ start: VideoFrame, ready: @escaping @Sendable () -> Void) {
        opening.async { [weak self] in
            defer { ready() }
            guard let self, let format = self.makeFormat(start) else { return }
            self.lock.lock()
            self.forgetNext()
            // None in use yet, or one that goes on in place.
            let needed = self.session.map {
                !VTDecompressionSessionCanAcceptFormatDescription($0, formatDescription: format)
            } ?? false
            self.lock.unlock()
            guard needed, let session = self.makeSession(format) else { return }
            if let sample = self.makeSample(start.data, format) {
                // Synchronous, and with no reference: its picture is not
                // shown.
                _ = VTDecompressionSessionDecodeFrame(
                    session, sampleBuffer: sample, flags: [], frameRefcon: nil, infoFlagsOut: nil)
            }
            let next = Next(sets: start.parameterSets, format: format, session: session)
            self.lock.lock()
            self.next = next
            self.lock.unlock()
            // A change that never comes keeps no decoder.
            self.opening.asyncAfter(deadline: .now() + 10) { [weak self] in
                guard let self else { return }
                self.lock.lock()
                if self.next?.session === next.session { self.forgetNext() }
                self.lock.unlock()
            }
        }
    }

    /// Hands one frame to the decoder. Returns whether the decoder took
    /// it: the host may refer back to a frame only once the decoder has
    /// it. Its picture is shown when the decoder gives it back, on the
    /// decoder's thread; one that fails there asks for a keyframe.
    func decode(_ frame: VideoFrame) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        // A frame handed over earlier failed in the decoder.
        out.lock()
        let (failed, broke) = (failedAfter, brokeSession)
        (failedAfter, brokeSession) = (false, false)
        let hasPicture = lastImage != nil
        out.unlock()
        if failed { waitingForKeyframe = true }
        if broke, let session {
            retire(session)
            self.session = nil
        }
        // The stream's parameter sets, even while hidden: they come once,
        // with the keyframe that changes them, and the keyframe asked for
        // when it shows again carries none.
        if !frame.parameterSets.isEmpty, let next, next.sets == frame.parameterSets {
            // Announced, and its decoder is open.
            if let session { retire(session) }
            (session, format) = (next.session, next.format)
            self.next = nil
        } else if !frame.parameterSets.isEmpty {
            guard let newFormat = makeFormat(frame) else {
                NSLog("%@", "decode: the stream's parameter sets were not accepted")
                onKeyframeNeeded?()
                return false
            }
            if let session, VTDecompressionSessionCanAcceptFormatDescription(session, formatDescription: newFormat) {
                // Same decoder, new description.
            } else if let session {
                retire(session)
                self.session = nil
            }
            format = newFormat
        }
        // Hidden, once it has a picture to come back to: a session opened
        // behind another still decodes its first one.
        if hidden, hasPicture { return false }
        if waitingForKeyframe && !frame.keyframe {
            // Pictures are coming but none can start the decoder: the
            // keyframe asked for may have been dropped, so ask again.
            let now = Date()
            if now.timeIntervalSince(lastAsked) >= 1 {
                lastAsked = now
                onKeyframeNeeded?()
            }
            return false
        }
        guard let format else {
            onKeyframeNeeded?()
            return false
        }
        if session == nil {
            session = makeSession(format)
            if session == nil {
                onDecodeFailed?("the decoder wouldn't start for this stream")
                onKeyframeNeeded?()
                return false
            }
        }
        waitingForKeyframe = false
        guard let sample = makeSample(frame.data, format) else { return false }
        // A place in the decoder: with two frames in it, this one waits
        // for the first to come out.
        out.lock()
        if inFlight >= Self.mostInFlight {
            meter.waited()
            let limit = Date(timeIntervalSinceNow: 0.5)
            while inFlight >= Self.mostInFlight {
                if !out.wait(until: limit) {
                    // The decoder kept frames and said nothing of them:
                    // they are not waited for again.
                    NSLog("%@", "decode: the decoder held \(inFlight) frames for half a second; going on")
                    for i in slots.indices { slots[i].pending = false }
                    inFlight = 0
                }
            }
        }
        let slot = nextSlot
        nextSlot = (nextSlot + 1) % slots.count
        slots[slot] = InFlight(
            pending: true, captureUs: frame.captureUs, reduced: frame.reduced,
            started: clock_gettime_nsec_np(CLOCK_UPTIME_RAW))
        inFlight += 1
        out.unlock()
        // Not told the pictures play at their own speed (`_1xRealTimePlayback`):
        // the hint lets the decoder save power by taking longer over each,
        // and over those that come together after a radio's silence
        // (docs/performance.md, "Present Pacing").
        let status = VTDecompressionSessionDecodeFrame(
            session!, sampleBuffer: sample, flags: ._EnableAsynchronousDecompression,
            frameRefcon: UnsafeMutableRawPointer(bitPattern: slot + 1), infoFlagsOut: nil)
        guard status == noErr else {
            // Not taken: its slot is free again, unless its output came
            // already and freed it.
            out.lock()
            if slots[slot].pending {
                slots[slot].pending = false
                inFlight -= 1
                out.signal()
            }
            out.unlock()
            NSLog("%@", "decode: frame \(frame.number) failed (\(status)); asking for a keyframe")
            onDecodeFailed?("VideoToolbox error \(status)")
            if status == kVTInvalidSessionErr, let session {
                retire(session)
                self.session = nil
            }
            waitingForKeyframe = true
            onKeyframeNeeded?()
            return false
        }
        return true
    }

    /// A frame came out of the decoder: `slot` is the reference it went in
    /// with. On the decoder's thread.
    fileprivate func decoded(slot: Int, status: OSStatus, image: CVImageBuffer?) {
        out.lock()
        guard slots.indices.contains(slot), slots[slot].pending else {
            out.unlock()
            return
        }
        slots[slot].pending = false
        inFlight -= 1
        out.signal()
        let frame = slots[slot]
        guard status == noErr, let image else {
            failedAfter = true
            if status == kVTInvalidSessionErr { brokeSession = true }
            out.unlock()
            NSLog("%@", "decode: a frame failed in the decoder (\(status)); asking for a keyframe")
            onDecodeFailed?("VideoToolbox error \(status)")
            onKeyframeNeeded?()
            return
        }
        // Paced only while the display link ticks: a picture on another
        // display, or in a view out of its window, is shown at once. The
        // pacer says by which refresh a picture is handed over; the system
        // composes in the refresh after it and lights the glass at that
        // one's end. The time given is half a refresh before then, so the
        // system shows it there and no sooner: a picture held for its turn
        // would otherwise take the place of the one before it.
        var at: CFTimeInterval = 0
        let now = CACurrentMediaTime()
        if paced, now - lastRefresh < 0.1 {
            let due = Double(pacer.arrived(nowNs: Self.nanos(now), captureUs: frame.captureUs)) / 1e9
            if due > now { at = due + refreshPeriod / 2 }
        }
        show(image, reduced: frame.reduced, started: frame.started, at: at)
        out.unlock()
        onShown?(frame.captureUs)
    }

    /// Puts a decoded picture on its one surface. Under `out`.
    /// `at` is when to show it on the host's clock, 0 for at once.
    private func show(_ image: CVImageBuffer, reduced: Bool, started: UInt64, at: CFTimeInterval = 0) {
        let size = CGSize(
            width: CVPixelBufferGetWidth(image), height: CVPixelBufferGetHeight(image))
        if size != pictureSize {
            pictureSize = size
            let notify = onPictureSize
            DispatchQueue.main.async { notify?(size, reduced) }
        }
        // Kept for a layer that comes later (a session opened behind
        // another has no view yet), and for the display layer when the
        // sharp filter stops covering it.
        lastImage = image
        guard let layer else { return }
        // Drawn through the sharp filter over the display layer, which is
        // then not given it as well: one surface does the work.
        if let sharp, sharp.show(image, at: at) {
            meter.shown(started: started, sharp: true, at: at)
            return
        }
        let renderer = layer.sampleBufferRenderer
        if renderer.status != .failed, !renderer.isReadyForMoreMediaData {
            // A burst came faster than the screen shows them, and the
            // layer's queue is full: what waits there is older than this
            // picture, so it goes, and this one is next. The picture on
            // screen stays.
            renderer.flush(removingDisplayedImage: false, completionHandler: nil)
            meter.flushed()
        }
        enqueue(image, on: layer, at: at)
        meter.shown(started: started, sharp: false, at: at)
    }

    /// `image` on `layer`, at once, or at `at` on the host's clock. Under
    /// `out`.
    private func enqueue(_ image: CVImageBuffer, on layer: AVSampleBufferDisplayLayer, at: CFTimeInterval = 0) {
        if imageFormat.map({ !CMVideoFormatDescriptionMatchesImageBuffer($0, imageBuffer: image) }) ?? true {
            imageFormat = nil
            CMVideoFormatDescriptionCreateForImageBuffer(
                allocator: nil, imageBuffer: image, formatDescriptionOut: &imageFormat)
        }
        guard let imageFormat else { return }
        if at > 0, layer.controlTimebase == nil, let hostTimebase { layer.controlTimebase = hostTimebase }
        var timing = CMSampleTimingInfo(
            duration: .invalid,
            presentationTimeStamp: at > 0
                ? CMTime(seconds: at, preferredTimescale: 1_000_000_000) : CMClockGetTime(CMClockGetHostTimeClock()),
            decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        CMSampleBufferCreateReadyWithImageBuffer(
            allocator: nil, imageBuffer: image, formatDescription: imageFormat,
            sampleTiming: &timing, sampleBufferOut: &sample)
        guard let sample else { return }
        if at == 0, let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
            CFArrayGetCount(attachments) > 0
        {
            let dict = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dict,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        }
        let renderer = layer.sampleBufferRenderer
        // The system takes the layer's own resources while the app is away.
        if renderer.status == .failed || renderer.requiresFlushToResumeDecoding { renderer.flush() }
        renderer.enqueue(sample)
    }

    private func makeFormat(_ frame: VideoFrame) -> CMVideoFormatDescription? {
        let (codec, sets) = (frame.codec, frame.parameterSets)
        if codec == .av1 {
            // One entry: the `av1C` record, which the decoder reads from the
            // format description's sample description atoms.
            guard let record = sets.first, frame.width > 0, frame.height > 0 else { return nil }
            let atoms: [CFString: Any] = ["av1C" as CFString: record as CFData]
            let extensions: [CFString: Any] = [
                kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms: atoms
            ]
            var format: CMVideoFormatDescription?
            let status = CMVideoFormatDescriptionCreate(
                allocator: nil, codecType: kCMVideoCodecType_AV1,
                width: Int32(frame.width), height: Int32(frame.height),
                extensions: extensions as CFDictionary, formatDescriptionOut: &format)
            return status == noErr ? format : nil
        }
        let buffers = sets.map { set -> UnsafeMutablePointer<UInt8> in
            let p = UnsafeMutablePointer<UInt8>.allocate(capacity: max(set.count, 1))
            set.copyBytes(to: p, count: set.count)
            return p
        }
        defer { buffers.forEach { $0.deallocate() } }
        let pointers = buffers.map { UnsafePointer($0) }
        let sizes = sets.map { $0.count }
        var format: CMVideoFormatDescription?
        let status: OSStatus
        switch codec {
        case .h264:
            status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                allocator: nil, parameterSetCount: sets.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &format)
        case .hevc:
            status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                allocator: nil, parameterSetCount: sets.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, extensions: nil,
                formatDescriptionOut: &format)
        case .av1:
            return nil // made above
        }
        return status == noErr ? format : nil
    }

    private func makeSession(_ format: CMVideoFormatDescription) -> VTDecompressionSession? {
        let spec: [CFString: Any] = [
            kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: true
        ]
        // Where 4:4:4 decodes, the decoder gives each stream in its own
        // format (4:4:4 or 4:2:0), which the display layer shows as it is.
        // Metal reads them too, for the picture at another size.
        var attributes: [CFString: Any] = [
            kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary,
            kCVPixelBufferMetalCompatibilityKey: true,
        ]
        if !Self.decodes444 {
            attributes[kCVPixelBufferPixelFormatTypeKey] = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        }
        // Pictures come back through one function, with the frame's slot
        // as its reference: no closure is made per frame.
        var output = VTDecompressionOutputCallbackRecord(
            decompressionOutputCallback: { decoder, slot, status, _, image, _, _ in
                // A frame decoded with no slot (`prepare`'s) is not shown.
                guard let decoder, let slot else { return }
                Unmanaged<VideoDecoder>.fromOpaque(decoder).takeUnretainedValue()
                    .decoded(slot: Int(bitPattern: slot) - 1, status: status, image: image)
            },
            decompressionOutputRefCon: Unmanaged.passUnretained(self).toOpaque())
        var session: VTDecompressionSession?
        let status = VTDecompressionSessionCreate(
            allocator: nil, formatDescription: format,
            decoderSpecification: spec as CFDictionary,
            imageBufferAttributes: attributes as CFDictionary,
            outputCallback: &output, decompressionSessionOut: &session)
        guard status == noErr, let session else {
            NSLog("%@", "decode: could not start the decoder (\(status))")
            return nil
        }
        VTSessionSetProperty(session, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        return session
    }

    /// A sample buffer over the frame's own bytes, not a copy of them: the
    /// block buffer holds them (as an `NSData`, which bridging makes from
    /// the `Data` without copying) until it is freed itself, so a decoder
    /// that keeps the sample past the decode call still reads them.
    fileprivate func makeSample(_ data: Data, _ format: CMVideoFormatDescription) -> CMSampleBuffer? {
        let bytes = data as NSData
        let length = bytes.length
        guard length > 0 else { return nil }
        let held = Unmanaged.passRetained(bytes)
        var source = CMBlockBufferCustomBlockSource(
            version: kCMBlockBufferCustomBlockSourceVersion, AllocateBlock: nil,
            FreeBlock: { refCon, _, _ in
                if let refCon { Unmanaged<NSData>.fromOpaque(refCon).release() }
            },
            refCon: held.toOpaque())
        var block: CMBlockBuffer?
        let status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault, memoryBlock: UnsafeMutableRawPointer(mutating: bytes.bytes),
            blockLength: length, blockAllocator: nil, customBlockSource: &source, offsetToData: 0,
            dataLength: length, flags: 0, blockBufferOut: &block)
        guard status == noErr, let block else {
            // No block buffer took the bytes, so nothing else lets them go.
            held.release()
            return nil
        }
        var sample: CMSampleBuffer?
        var size = length
        CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: format,
            sampleCount: 1, sampleTimingEntryCount: 0, sampleTimingArray: nil,
            sampleSizeEntryCount: 1, sampleSizeArray: &size, sampleBufferOut: &sample)
        return sample
    }
}

/// How long each frame takes from going to the decoder to its picture
/// going to its surface, which surface that was, how often a frame waited
/// for room in the decoder, and how often a burst made the display layer
/// drop what was waiting: said in the log every few seconds, the numbers a
/// decoder change is judged by on a device. Used under the decoder's
/// output lock.
private struct DecodeMeter {
    private var delays = [UInt64](repeating: 0, count: 1024)
    private var sorted = [UInt64](repeating: 0, count: 1024)
    private var count = 0
    /// The time from one picture's time on the screen to the next's: when
    /// it was handed over, or the time it was given when paced (what the
    /// system then holds it to). Even when pictures are paced and come
    /// evenly.
    private var gaps = [UInt64](repeating: 0, count: 1024)
    private var gapCount = 0
    private var lastShown: UInt64 = 0
    private var shown = 0
    private var sharp = 0
    private var waits = 0
    private var flushes = 0
    private var since: UInt64 = 0

    mutating func flushed() {
        flushes += 1
    }

    mutating func waited() {
        waits += 1
    }

    /// A picture went to its surface: the sharp filter's, or the display
    /// layer's. `started` is when its frame went to the decoder.
    mutating func shown(started: UInt64, sharp viaSharp: Bool, at: CFTimeInterval) {
        let now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        // The host's clock, in which `at` is given.
        let host = at > 0 ? UInt64(at * 1e9) : UInt64(CACurrentMediaTime() * 1e9)
        if since == 0 { since = now }
        if count < delays.count, started > 0, now >= started {
            delays[count] = now - started
            count += 1
        }
        if lastShown > 0, host > lastShown, gapCount < gaps.count {
            gaps[gapCount] = host - lastShown
            gapCount += 1
        }
        lastShown = host
        shown += 1
        if viaSharp { sharp += 1 }
        if now - since >= 5_000_000_000 { report(now) }
    }

    private mutating func report(_ now: UInt64) {
        let seconds = Double(now - since) / 1e9
        sorted.withUnsafeMutableBufferPointer { out in
            delays.withUnsafeBufferPointer { from in
                for i in 0..<count { out[i] = from[i] }
            }
            out[0..<count].sort()
        }
        func at(_ q: Double) -> Double {
            count == 0 ? 0 : Double(sorted[Int(Double(count - 1) * q)]) / 1e6
        }
        let between = gaps[0..<gapCount].sorted()
        func gap(_ q: Double) -> Double {
            between.isEmpty ? 0 : Double(between[Int(Double(between.count - 1) * q)]) / 1e6
        }
        NSLog(
            "%@",
            String(
                format: "decode: %d pictures in %.1f s (%d to the display layer, %d only through the sharp filter), "
                    + "decode to shown p50 %.1f ms p95 %.1f ms max %.1f ms; waited for the decoder %d times; "
                    + "bursts dropped %d times; between pictures p50 %.1f ms p99 %.1f ms",
                shown, seconds, shown - sharp, sharp, at(0.5), at(0.95), at(1.0), waits, flushes, gap(0.5),
                gap(0.99)))
        since = now
        count = 0
        gapCount = 0
        shown = 0
        sharp = 0
        waits = 0
        flushes = 0
    }
}

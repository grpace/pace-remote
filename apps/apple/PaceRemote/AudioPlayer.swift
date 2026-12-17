import AVFoundation
import os

/// Plays the host's sound. The Rust core keeps the buffer and decodes Opus
/// (the same buffer the desktop viewer uses); a dedicated `.userInteractive`
/// producer thread pulls samples from Rust into a lock-free C11 SPSC ring
/// buffer (`AudioRing.c`), and CoreAudio's realtime render thread reads only
/// from that ring — zero locks, zero allocations, and zero UniFFI calls on
/// the realtime audio thread.
///
/// The audio session is `.ambient`: the silent switch silences it, and it
/// plays alongside other apps' audio rather than stopping them. It asks for
/// a 5 ms I/O buffer, since iOS's own choice adds its length to the delay,
/// and for 48 kHz, the stream's own rate, so the output need not convert.
///
/// Sound comes back by itself after what stops it: a call, Siri or an
/// alarm (an interruption), headphones or AirPods coming and going (a
/// route change, which also stops the engine when the output's format
/// changes), and the system's media services restarting.
final class AudioPlayer: @unchecked Sendable {
    private var engine = AVAudioEngine()
    private var source: AVAudioSourceNode?
    private weak var session: Session?
    /// Lock-free SPSC ring owned for the player's lifetime and freed in
    /// `deinit` after both the audio engine and producer thread have stopped.
    private let ring: OpaquePointer = pace_audio_ring_new()
    /// What the device holds ahead of new samples (output latency + I/O
    /// buffer, in microseconds) and the I/O buffer size in frames. Read only
    /// on the producer thread, never on CoreAudio's realtime thread.
    private let deviceState = OSAllocatedUnfairLock(initialState: (aheadUs: UInt64(0), ioFrames: UInt32(240)))
    /// Coordinates shutdown of the producer thread.
    private let producerStop = OSAllocatedUnfairLock(initialState: false)
    private var producerDone: DispatchSemaphore?
    private var observers: [NSObjectProtocol] = []
    private var stopped = false

    deinit {
        engine.stop()
        stopProducer()
        pace_audio_ring_free(ring)
    }

    /// The I/O buffer asked of iOS: 5 ms, which the simulator granted as
    /// 2.7 ms against its own 10 ms (phone-apps.md, Measured in the Simulator).
    private static var preferredIOBuffer: TimeInterval {
        #if DEBUG
            // `-PaceAudioIOBuffer 0.01` asks for another, to compare.
            let io = UserDefaults.standard.double(forKey: "PaceAudioIOBuffer")
            if io > 0 { return io }
        #endif
        return 0.005
    }

    /// Starts playing what `session` hands out. Returns why it could not.
    func start(_ session: Session) -> String? {
        self.session = session
        let audio = AVAudioSession.sharedInstance()
        do {
            try audio.setCategory(.ambient, mode: .default)
            try? audio.setPreferredSampleRate(48_000)
            try? audio.setPreferredIOBufferDuration(Self.preferredIOBuffer)
            try audio.setActive(true)
        } catch {
            return "the audio session wouldn't start: \(error.localizedDescription)"
        }
        measureAhead()
        pace_audio_ring_clear(ring)
        startProducer(session)
        if let problem = build() {
            stopProducer()
            return problem
        }
        observe()
        return nil
    }

    /// Stops the engine first, which returns once its render thread has
    /// stopped calling the source, then detaches the source and joins the
    /// producer thread before letting go of the session.
    func stop() {
        stopped = true
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        engine.stop()
        if let source {
            engine.detach(source)
            self.source = nil
        }
        stopProducer()
        pace_audio_ring_clear(ring)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    /// Pulls decoded PCM from Rust off the realtime thread and keeps a small
    /// 5 ms cushion in `ring` so CoreAudio's render callback never blocks.
    private func startProducer(_ session: Session) {
        stopProducer()
        producerStop.withLock { $0 = false }
        let done = DispatchSemaphore(value: 0)
        producerDone = done
        let ring = self.ring
        let deviceState = self.deviceState
        let producerStop = self.producerStop
        let thread = Thread {
            let chunk: UInt32 = 128
            while !producerStop.withLock({ $0 }) {
                let (aheadUs, ioFrames) = deviceState.withLock { $0 }
                let lowWater = max(ioFrames, 240)
                var avail = pace_audio_ring_available(ring)
                while avail < lowWater && !producerStop.withLock({ $0 }) {
                    let ringUs = UInt64(avail) * 1_000_000 / 48_000
                    let samples = session.audioRender(frames: chunk, aheadUs: aheadUs + ringUs)
                    let pushed = samples.withUnsafeBufferPointer { ptr -> UInt32 in
                        guard let base = ptr.baseAddress, ptr.count >= Int(chunk) * 2 else { return 0 }
                        return pace_audio_ring_push_interleaved(ring, base, chunk)
                    }
                    if pushed == 0 { break }
                    avail = pace_audio_ring_available(ring)
                }
                usleep(1_500)
            }
            done.signal()
        }
        thread.name = "pace.audio.producer"
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    private func stopProducer() {
        producerStop.withLock { $0 = true }
        if let done = producerDone {
            done.wait()
            producerDone = nil
        }
    }

    /// What the output holds ahead of new samples: its latency and one I/O
    /// buffer. AirPods hold far more than the speaker.
    private func measureAhead() {
        let audio = AVAudioSession.sharedInstance()
        let aheadUs = UInt64(max(0, audio.outputLatency + audio.ioBufferDuration) * 1_000_000)
        let ioFrames = UInt32(max(128, min(1024, (audio.ioBufferDuration * 48_000).rounded())))
        deviceState.withLock { $0 = (aheadUs, ioFrames) }
        NSLog(
            "sound: I/O buffer %.1f ms, output latency %.1f ms, %.0f Hz, to %@", audio.ioBufferDuration * 1000,
            audio.outputLatency * 1000, audio.sampleRate,
            audio.currentRoute.outputs.first?.portType.rawValue ?? "nothing")
    }

    /// The engine: reads lock-free from `ring` straight into CoreAudio's
    /// planar float buffers.
    private func build() -> String? {
        guard session != nil else { return "the session ended" }
        guard let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2) else {
            return "no 48 kHz stereo format"
        }
        let ring = self.ring
        let source = AVAudioSourceNode(format: format) { _, _, frameCount, bufferList in
            let buffers = UnsafeMutableAudioBufferListPointer(bufferList)
            if buffers.count >= 2,
                let left = buffers[0].mData?.assumingMemoryBound(to: Float.self),
                let right = buffers[1].mData?.assumingMemoryBound(to: Float.self)
            {
                _ = pace_audio_ring_pop_planar(ring, left, right, frameCount)
            }
            return noErr
        }
        self.source = source
        engine.attach(source)
        engine.connect(source, to: engine.mainMixerNode, format: format)
        do {
            try engine.start()
        } catch {
            return "the audio engine wouldn't start: \(error.localizedDescription)"
        }
        return nil
    }

    private func observe() {
        let center = NotificationCenter.default
        let audio = AVAudioSession.sharedInstance()
        observers = [
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: audio, queue: .main) {
                [weak self] note in
                guard let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                    let kind = AVAudioSession.InterruptionType(rawValue: raw)
                else { return }
                switch kind {
                case .began: NSLog("sound: interrupted")
                case .ended: self?.resume("an interruption")
                @unknown default: break
                }
            },
            center.addObserver(forName: AVAudioSession.routeChangeNotification, object: audio, queue: .main) {
                [weak self] note in
                let raw = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt ?? 0
                let reason = AVAudioSession.RouteChangeReason(rawValue: raw) ?? .unknown
                guard reason != .categoryChange else { return }
                self?.resume("the output changing (\(reason.rawValue))")
            },
            // The output's format changed (other headphones): the engine
            // stopped itself.
            center.addObserver(forName: .AVAudioEngineConfigurationChange, object: nil, queue: .main) {
                [weak self] note in
                guard let self, note.object as? AVAudioEngine === self.engine else { return }
                self.resume("the output's format changing")
            },
            // The media services restarted: every engine is gone.
            center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: audio, queue: .main) {
                [weak self] _ in
                self?.rebuild()
            },
        ]
    }

    /// Plays again after `why`: the session made active again, the delay
    /// estimate taken afresh, and the engine started if it stopped.
    private func resume(_ why: String) {
        guard !stopped else { return }
        do {
            try AVAudioSession.sharedInstance().setActive(true)
            measureAhead()
            if !engine.isRunning { try engine.start() }
            NSLog("sound: playing again after %@", why)
        } catch {
            // A call still going refuses; its end tries again.
            NSLog("sound: could not play again after %@: %@", why, error.localizedDescription)
        }
    }

    /// A new engine and audio session, after the media services restarted.
    private func rebuild() {
        guard !stopped else { return }
        engine = AVAudioEngine()
        let audio = AVAudioSession.sharedInstance()
        try? audio.setCategory(.ambient, mode: .default)
        try? audio.setPreferredSampleRate(48_000)
        try? audio.setPreferredIOBufferDuration(Self.preferredIOBuffer)
        try? audio.setActive(true)
        measureAhead()
        let problem = build()
        NSLog("sound: rebuilt after the media services restarted%@", problem.map { ": \($0)" } ?? "")
    }
}

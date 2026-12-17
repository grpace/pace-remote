import AVFoundation
import os

/// Plays the host's sound. The Rust core keeps the buffer and decodes Opus
/// (the same buffer the desktop viewer uses); this asks it for samples on
/// the audio engine's render thread and plays them as they are, at 48 kHz.
/// The core itself plays a fraction of a percent faster or slower to follow
/// the host's clock, the same way on every platform.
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
    /// What the device holds ahead of the samples handed over now, in
    /// microseconds; read on the render thread, changed with the route.
    private let ahead = OSAllocatedUnfairLock(initialState: UInt64(0))
    private var observers: [NSObjectProtocol] = []
    private var stopped = false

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
        if let problem = build() { return problem }
        observe()
        return nil
    }

    /// Stops the engine first, which returns once its render thread has
    /// stopped calling the source, then detaches the source, which lets go
    /// of the session it renders from. The source holds that session
    /// strongly, so the Rust buffer and decoder it reads cannot be freed
    /// while a render call could still run (the desktop viewer's own sound
    /// freed them before its callback stopped: 2f82ad1).
    func stop() {
        stopped = true
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        engine.stop()
        if let source {
            engine.detach(source)
            self.source = nil
        }
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    /// What the output holds ahead of new samples: its latency and one I/O
    /// buffer. AirPods hold far more than the speaker.
    private func measureAhead() {
        let audio = AVAudioSession.sharedInstance()
        ahead.withLock { $0 = UInt64(max(0, audio.outputLatency + audio.ioBufferDuration) * 1_000_000) }
        NSLog(
            "sound: I/O buffer %.1f ms, output latency %.1f ms, %.0f Hz, to %@", audio.ioBufferDuration * 1000,
            audio.outputLatency * 1000, audio.sampleRate,
            audio.currentRoute.outputs.first?.portType.rawValue ?? "nothing")
    }

    /// The engine: the core's samples, to the mixer.
    private func build() -> String? {
        guard let session else { return "the session ended" }
        guard let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2) else {
            return "no 48 kHz stereo format"
        }
        let source = AVAudioSourceNode(format: format) { [weak self] _, _, frameCount, bufferList in
            let aheadUs = self?.ahead.withLock { $0 } ?? 0
            let samples = session.audioRender(frames: frameCount, aheadUs: aheadUs)
            let buffers = UnsafeMutableAudioBufferListPointer(bufferList)
            let frames = Int(frameCount)
            if buffers.count >= 2,
                let left = buffers[0].mData?.assumingMemoryBound(to: Float.self),
                let right = buffers[1].mData?.assumingMemoryBound(to: Float.self),
                samples.count >= frames * 2
            {
                samples.withUnsafeBufferPointer { samples in
                    for i in 0..<frames {
                        left[i] = samples[2 * i]
                        right[i] = samples[2 * i + 1]
                    }
                }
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

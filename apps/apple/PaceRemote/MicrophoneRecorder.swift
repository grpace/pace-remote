import AVFoundation

/// This device's microphone, while the computer takes it: 48 kHz mono
/// handed to the core, which encodes and sends it.
///
/// Recording needs the `.playAndRecord` audio session, which the host's
/// sound does not otherwise use: it is taken only while the microphone is
/// on, and goes back to `.ambient` after.
final class MicrophoneRecorder {
    private let engine = AVAudioEngine()
    private var converter: AVAudioConverter?

    /// Asks for the permission if it has not been answered.
    static func askPermission(_ answer: @escaping @MainActor (Bool) -> Void) {
        AVAudioApplication.requestRecordPermission { allowed in
            Task { @MainActor in answer(allowed) }
        }
    }

    /// Starts recording for `session`. Returns why it could not.
    func start(_ session: Session) -> String? {
        let audio = AVAudioSession.sharedInstance()
        do {
            try audio.setCategory(
                .playAndRecord, mode: .default,
                options: [.mixWithOthers, .defaultToSpeaker, .allowBluetoothHFP])
            try audio.setActive(true)
        } catch {
            return "the audio session wouldn't record: \(error.localizedDescription)"
        }
        let input = engine.inputNode
        let from = input.outputFormat(forBus: 0)
        guard from.sampleRate > 0,
            let to = AVAudioFormat(
                commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false),
            let converter = AVAudioConverter(from: from, to: to)
        else { return "this device has no microphone to record" }
        self.converter = converter
        input.installTap(onBus: 0, bufferSize: 1024, format: from) { [weak session] buffer, _ in
            guard let session else { return }
            let room = AVAudioFrameCount(Double(buffer.frameLength) * 48_000 / from.sampleRate) + 16
            guard let out = AVAudioPCMBuffer(pcmFormat: to, frameCapacity: room) else { return }
            var given = false
            var failure: NSError?
            converter.convert(to: out, error: &failure) { _, status in
                if given {
                    status.pointee = .noDataNow
                    return nil
                }
                given = true
                status.pointee = .haveData
                return buffer
            }
            guard failure == nil, let samples = out.floatChannelData?[0], out.frameLength > 0 else { return }
            session.microphoneFeed(pcm: Data(bytes: samples, count: Int(out.frameLength) * 4))
        }
        do {
            try engine.start()
        } catch {
            input.removeTap(onBus: 0)
            return "the microphone wouldn't start: \(error.localizedDescription)"
        }
        return nil
    }

    func stop() {
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        converter = nil
        try? AVAudioSession.sharedInstance().setCategory(.ambient, mode: .default)
    }
}

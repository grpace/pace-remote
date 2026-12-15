import QuartzCore
import UIKit

/// A trace of trackpad steering, for telling where a jittery pointer
/// comes from: each finger sample as it arrives, what the shared
/// recognizer made of it, where the pointer was drawn and from which
/// source, the computer's word on the pointer (each datagram, and each
/// time a step restarted from it), where the picture's edges held the
/// pointer, the monitors shown, and each display frame.
///
/// Off unless asked for, in debug builds only: `-PaceTouchTrace YES` as a
/// launch argument, or `PACE_TOUCH_TRACE=1` in the environment. It writes
/// `Documents/touch-trace.txt` in the app's container, started afresh at
/// each launch, one line per event: the time on `CACurrentMediaTime`'s
/// clock, a kind, then `key=value` fields. `scripts/touch-trace.py` reads
/// it. Lines are kept in memory and written from a queue of their own
/// twice a second, so the main thread never waits on the file.
enum TouchTrace {
    #if DEBUG
        static let on: Bool =
            UserDefaults.standard.bool(forKey: "PaceTouchTrace")
            || ProcessInfo.processInfo.environment["PACE_TOUCH_TRACE"] == "1"
    #else
        static let on = false
    #endif

    /// Adds a line, built only while tracing.
    @inline(__always)
    static func log(_ kind: StaticString, _ fields: @autoclosure () -> String) {
        guard on else { return }
        writer.add(String(format: "%.6f ", CACurrentMediaTime()) + "\(kind) " + fields())
    }

    /// What a display frame shows of the pointer: set by the stream view.
    @MainActor static var probe: (() -> String)?

    /// A display frame began: when it began and when it will be on the
    /// glass, with what the pointer's layer holds then.
    @MainActor static func frame(_ link: CADisplayLink) {
        guard on else { return }
        log("frame", String(format: "ts=%.6f target=%.6f ", link.timestamp, link.targetTimestamp) + (probe?() ?? ""))
    }

    static func f(_ v: Double) -> String { String(format: "%.4f", v) }
    static func f(_ v: CGFloat) -> String { String(format: "%.4f", Double(v)) }
    static func frac(_ v: Double) -> String { String(format: "%.6f", v) }
    static func frac(_ v: CGFloat) -> String { String(format: "%.6f", Double(v)) }

    private static let writer = Writer()

    private final class Writer: @unchecked Sendable {
        private let lock = NSLock()
        private var lines: [String] = []
        private let queue = DispatchQueue(label: "touch-trace")
        private var timer: DispatchSourceTimer?
        private var handle: FileHandle?

        init() {
            let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            let url = docs.appendingPathComponent("touch-trace.txt")
            FileManager.default.createFile(atPath: url.path, contents: nil)
            handle = try? FileHandle(forWritingTo: url)
            NSLog("touch trace: writing %@", url.path)
            lines.reserveCapacity(4096)
            lines.append(
                String(format: "%.6f ", CACurrentMediaTime())
                    + "start screen_fps=\(UIScreen.main.maximumFramesPerSecond) scale=\(UIScreen.main.nativeScale) "
                    // Unix time minus this clock, for the core's Unix
                    // microsecond times (`heard`).
                    + String(format: "unix_minus_media=%.6f", Date().timeIntervalSince1970 - CACurrentMediaTime()))
            let timer = DispatchSource.makeTimerSource(queue: queue)
            timer.schedule(deadline: .now() + 0.5, repeating: 0.5)
            timer.setEventHandler { [weak self] in self?.flush() }
            timer.resume()
            self.timer = timer
        }

        func add(_ line: String) {
            lock.lock()
            lines.append(line)
            lock.unlock()
        }

        private func flush() {
            lock.lock()
            let taken = lines
            lines.removeAll(keepingCapacity: true)
            lock.unlock()
            guard !taken.isEmpty, let handle else { return }
            handle.write(Data((taken.joined(separator: "\n") + "\n").utf8))
        }
    }
}

import BackgroundTasks
import UIKit

/// Keeps a file transfer going when the app leaves the screen or the phone
/// locks. SFTP is the app's own connection, so a system `URLSession`
/// transfer cannot carry it.
///
/// On iOS 26 and later a transfer that runs more than a few seconds becomes
/// a continued processing task: the system shows its progress and lets it
/// run, for as long as it keeps moving. Before iOS 26 the app has the short
/// time iOS gives any app that asks as it leaves (about half a minute);
/// what is left carries on from its partial file when the app comes back.
@MainActor
final class BackgroundTransfers {
    static let shared = BackgroundTransfers()

    /// Under the app's own bundle identifier, as Info.plist permits it.
    private static let family = (Bundle.main.bundleIdentifier ?? "com.paceremote.app") + ".transfers"
    /// A transfer shorter than this never shows in the system's list.
    private static let quietFor: TimeInterval = 3

    /// What moves, by the Files tab it belongs to.
    private var moving: [ObjectIdentifier: [TransferInfo]] = [:]
    private var since: Date?
    /// The running `BGContinuedProcessingTask`, on iOS 26 and later.
    private var continued: AnyObject?
    private var asked = false
    /// The short time iOS gives an app that is leaving.
    private var grace: UIBackgroundTaskIdentifier = .invalid

    private init() {
        let center = NotificationCenter.default
        center.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { BackgroundTransfers.shared.left() }
        }
        center.addObserver(
            forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { BackgroundTransfers.shared.endGrace() }
        }
    }

    /// Has the system hand the task called `identifier` here once it runs.
    /// Each task is registered by its whole name: iOS takes a handler for the
    /// family's pattern and then ends the app for asking, as it finds none
    /// for the name (https://developer.apple.com/forums/thread/799126).
    /// These tasks alone may be registered after the app has launched.
    @available(iOS 26.0, *)
    private func register(_ identifier: String) -> Bool {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: nil) { task in
            guard let task = task as? BGContinuedProcessingTask else {
                task.setTaskCompleted(success: false)
                return
            }
            let holder = UncheckedTask(task)
            DispatchQueue.main.async {
                MainActor.assumeIsolated { BackgroundTransfers.shared.began(holder.task) }
            }
        }
    }

    /// A Files tab's transfers as they are now; none when it closes.
    func report(_ owner: AnyObject, _ transfers: [TransferInfo]) {
        let now = transfers.filter {
            switch $0.phase {
            case .waiting, .preparing, .moving, .reconnecting: true
            default: false
            }
        }
        moving[ObjectIdentifier(owner)] = now.isEmpty ? nil : now
        guard !moving.isEmpty else {
            since = nil
            asked = false
            finish(success: true)
            endGrace()
            return
        }
        let started = since ?? Date()
        since = started
        if Date().timeIntervalSince(started) >= Self.quietFor { ask() }
        show()
    }

    private var all: [TransferInfo] { moving.values.flatMap { $0 } }

    /// The title and the line under it, as every phone says them.
    private var title: String { transfersNotice(moving: all).first ?? "" }
    private var subtitle: String { transfersNotice(moving: all).last ?? "" }

    /// Asks for a continued processing task, which must be done while the
    /// app is in front.
    private func ask() {
        guard #available(iOS 26.0, *), !asked, continued == nil,
            UIApplication.shared.applicationState == .active
        else { return }
        asked = true
        let identifier = "\(Self.family).\(UUID().uuidString)"
        // Asking for a task with no handler ends the app.
        guard register(identifier) else {
            NSLog("transfers: no continued processing task: iOS took no handler for it")
            return
        }
        let request = BGContinuedProcessingTaskRequest(identifier: identifier, title: title, subtitle: subtitle)
        request.strategy = .fail
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            NSLog("transfers: no continued processing task: %@", error.localizedDescription)
        }
    }

    @available(iOS 26.0, *)
    private func began(_ task: BGContinuedProcessingTask) {
        guard !moving.isEmpty else {
            task.setTaskCompleted(success: true)
            return
        }
        continued = task
        task.progress.totalUnitCount = 1000
        task.expirationHandler = {
            DispatchQueue.main.async {
                MainActor.assumeIsolated { BackgroundTransfers.shared.finish(success: false) }
            }
        }
        show()
    }

    private func show() {
        guard #available(iOS 26.0, *), let task = continued as? BGContinuedProcessingTask else { return }
        let (done, total) = all.reduce((UInt64(0), UInt64(0))) { ($0.0 + $1.bytes, $0.1 + $1.total) }
        // The system takes a task whose progress stands still as stalled.
        task.progress.completedUnitCount = total > 0 ? Int64(done * 1000 / total) : 0
        task.updateTitle(title, subtitle: subtitle)
    }

    private func finish(success: Bool) {
        guard #available(iOS 26.0, *), let task = continued as? BGContinuedProcessingTask else { return }
        continued = nil
        task.setTaskCompleted(success: success)
    }

    /// The app left the screen with something moving, and no task of the
    /// system's carries it: the time iOS gives any app.
    private func left() {
        guard !moving.isEmpty, continued == nil, grace == .invalid else { return }
        grace = UIApplication.shared.beginBackgroundTask(withName: "File Transfer") {
            MainActor.assumeIsolated { BackgroundTransfers.shared.endGrace() }
        }
    }

    private func endGrace() {
        guard grace != .invalid else { return }
        UIApplication.shared.endBackgroundTask(grace)
        grace = .invalid
    }
}

/// Carries the system's task from its queue to the main actor, the only
/// place it is touched from then on.
@available(iOS 26.0, *)
private struct UncheckedTask: @unchecked Sendable {
    let task: BGContinuedProcessingTask
    init(_ task: BGContinuedProcessingTask) { self.task = task }
}

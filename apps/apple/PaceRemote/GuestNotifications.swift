import UIKit
import UserNotifications

/// A guest asking to come in, for an owner whose app is out of sight: the
/// knock as a notification of the system's, with Let In and Turn Away, and
/// the short time iOS lets an app that leaves the screen keep running, so
/// an invite that asks first is listened for while the owner sends its
/// link. iOS gives that time once, for about half a minute: after it the
/// app is suspended and hears nothing until it is opened again, which the
/// invite's own words say (`pace_client`, Invite a Guest). The computer's
/// connected sign asks all along, and the next check of the computers once
/// the app is back says a knock still waiting.
@MainActor
final class GuestNotifications: NSObject, UNUserNotificationCenterDelegate {
    static let shared = GuestNotifications()

    /// The model that answers: a notification's Let In presses its flow.
    weak var model: AppModel?
    /// The short time iOS gives an app that is leaving.
    private var grace: UIBackgroundTaskIdentifier = .invalid
    private nonisolated static let category = "guest-knock"
    private nonisolated static let letIn = "let-in"
    private nonisolated static let turnAway = "turn-away"

    /// Called once as the app launches.
    func register() {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        let letIn = UNNotificationAction(
            identifier: Self.letIn, title: "Let In", options: [.authenticationRequired, .foreground])
        let away = UNNotificationAction(identifier: Self.turnAway, title: "Turn Away", options: [.foreground])
        center.setNotificationCategories([
            UNNotificationCategory(identifier: Self.category, actions: [letIn, away], intentIdentifiers: [])
        ])
    }

    /// Says a knock as a notification, when the app is not in front.
    func post(_ notice: KitNotice) {
        guard UIApplication.shared.applicationState != .active, !notice.key.isEmpty else { return }
        let content = UNMutableNotificationContent()
        content.title = notice.title
        content.body = notice.detail
        content.sound = .default
        var info: [String: String] = ["key": notice.key]
        for answer in notice.answers {
            info[answer.unlocks ? Self.letIn : Self.turnAway] = answer.id
        }
        content.userInfo = info
        if !notice.answers.isEmpty { content.categoryIdentifier = Self.category }
        UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: notice.key, content: content, trigger: nil))
    }

    /// Takes back what `post` said under this key.
    func withdraw(_ key: String) {
        guard key.hasPrefix("guest-asking:") else { return }
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [key])
    }

    /// The app left the screen (`listening`: an invite that asks first
    /// waits) or came back: while one waits, the time iOS gives is taken.
    func left(listening: Bool) {
        guard listening, grace == .invalid else { return }
        grace = UIApplication.shared.beginBackgroundTask(withName: "Waiting for a guest") { [weak self] in
            MainActor.assumeIsolated { self?.endGrace() }
        }
    }

    func endGrace() {
        guard grace != .invalid else { return }
        UIApplication.shared.endBackgroundTask(grace)
        grace = .invalid
    }

    // MARK: UNUserNotificationCenterDelegate

    /// In front, the app's own notice says it.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        []
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        let info = response.notification.request.content.userInfo
        guard let key = info["key"] as? String else { return }
        let press: String
        switch response.actionIdentifier {
        case Self.letIn: press = info[Self.letIn] as? String ?? ""
        case Self.turnAway: press = info[Self.turnAway] as? String ?? ""
        default: press = ""
        }
        await MainActor.run { model?.answerNotice(key: key, press: press) }
    }
}

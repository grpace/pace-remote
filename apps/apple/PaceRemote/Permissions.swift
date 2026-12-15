import AVFoundation
import Network
import UIKit
import UserNotifications

/// The permissions this app uses, measured for the Permissions page
/// (`pace_client::permissions`, which words and draws them): each is the
/// system's answer for this app, asked just now, never a setting read.
enum AppPermissions {
    private static let localNetworkAsked = "pace.localNetworkAsked"

    /// Each permission the core asks this app to measure.
    static func measure(_ grants: [Grant]) async -> [Measured] {
        var out: [Measured] = []
        for grant in grants {
            out.append(Measured(grant: grant, holder: .app, found: await found(grant), program: "", detail: ""))
        }
        return out
    }

    private static func found(_ grant: Grant) async -> Found {
        switch grant {
        case .camera:
            switch AVCaptureDevice.authorizationStatus(for: .video) {
            case .authorized: return .allowed
            case .notDetermined: return .notAsked
            default: return .missing
            }
        case .microphone:
            switch AVAudioApplication.shared.recordPermission {
            case .granted: return .allowed
            case .undetermined: return .notAsked
            default: return .missing
            }
        case .localNetwork:
            // iOS says nothing of it except by trying: a browse is
            // refused by policy when it is off. Never tried before the
            // person asks, since the first try raises the prompt.
            guard UserDefaults.standard.bool(forKey: localNetworkAsked) else { return .notAsked }
            return await browse()
        case .notifications:
            switch await UNUserNotificationCenter.current().notificationSettings().authorizationStatus {
            case .authorized, .provisional, .ephemeral: return .allowed
            case .notDetermined: return .notAsked
            default: return .missing
            }
        default:
            return .unknown
        }
    }

    /// Asks the system for `grant` with its own prompt.
    static func ask(_ grant: Grant) async {
        switch grant {
        case .camera:
            _ = await AVCaptureDevice.requestAccess(for: .video)
        case .microphone:
            _ = await AVAudioApplication.requestRecordPermission()
        case .localNetwork:
            UserDefaults.standard.set(true, forKey: localNetworkAsked)
            _ = await browse(wait: 20)
        case .notifications:
            _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
        default:
            break
        }
    }

    /// Browses for Pace Remote's own service on the local network: found
    /// working, or refused by iOS's policy.
    private static func browse(wait: Double = 3) async -> Found {
        await withCheckedContinuation { (done: CheckedContinuation<Found, Never>) in
            let browser = NWBrowser(for: .bonjour(type: "_paceremote._udp", domain: nil), using: .udp)
            let queue = DispatchQueue(label: "pace.permissions.local-network")
            var answered = false
            let answer: (Found) -> Void = { found in
                queue.async {
                    guard !answered else { return }
                    answered = true
                    browser.cancel()
                    done.resume(returning: found)
                }
            }
            browser.stateUpdateHandler = { state in
                switch state {
                case .ready: answer(.allowed)
                case let .waiting(error), let .failed(error):
                    if case let .dns(code) = error, code == -65570 {
                        // kDNSServiceErr_PolicyDenied: Local Network is off.
                        answer(.missing)
                    }
                default: break
                }
            }
            browser.start(queue: queue)
            queue.asyncAfter(deadline: .now() + wait) { answer(.unknown) }
        }
    }
}

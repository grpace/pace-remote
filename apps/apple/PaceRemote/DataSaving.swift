import Network
import SwiftUI

/// Whether this device's connection costs money by the byte, and what the
/// person wants then. iOS says it of the current path: `isExpensive`
/// (cellular, a personal hotspot) or `isConstrained` (Low Data Mode). With
/// Save Data, a session on such a path tells the host its link is metered
/// (`Session::set_metered`): the host sends none of the bursts that test
/// the network while the screen is idle, and starts at 2 Mb/s.
@MainActor
final class DataSaving: ObservableObject {
    enum Choice: String, CaseIterable, Identifiable {
        case saveData, fullQuality
        var id: String { rawValue }
        var name: String {
            switch self {
            case .saveData: return "Save Data"
            case .fullQuality: return "Full Quality"
            }
        }
    }

    static let shared = DataSaving()

    /// What to do on cellular and in Low Data Mode; Save Data unless the
    /// person chose otherwise.
    @Published var choice: Choice {
        didSet { UserDefaults.standard.set(choice.rawValue, forKey: "network.metered") }
    }
    /// The current path is expensive or constrained.
    @Published private(set) var pathMetered = false

    /// What sessions tell their hosts now.
    var metered: Bool { pathMetered && choice == .saveData }

    private let monitor = NWPathMonitor()

    private init() {
        choice = Choice(rawValue: UserDefaults.standard.string(forKey: "network.metered") ?? "") ?? .saveData
        #if DEBUG
            // The simulator's path is the Mac's, never metered:
            // `-PaceMeteredPath YES` stands in for a phone on cellular.
            if UserDefaults.standard.bool(forKey: "PaceMeteredPath") {
                pathMetered = true
                return
            }
        #endif
        monitor.pathUpdateHandler = { path in
            // A new path that works (Wi-Fi to cellular, a VPN coming up):
            // a session waiting to reconnect tries at once instead of
            // waiting out its timer. A connected one keeps its connection.
            if path.status == .satisfied { networkChanged() }
            let metered = path.isExpensive || path.isConstrained
            Task { @MainActor in
                let saving = DataSaving.shared
                if saving.pathMetered != metered {
                    NSLog("network: the path is %@metered", metered ? "" : "not ")
                    saving.pathMetered = metered
                }
            }
        }
        monitor.start(queue: DispatchQueue(label: "network-path"))
    }
}

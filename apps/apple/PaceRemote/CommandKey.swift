import SwiftUI

/// What ⌘ on a hardware keyboard (a PC keyboard's Windows key) presses on a
/// Linux or Windows computer: the Super (Windows) key itself (the default),
/// for the desktop's own shortcuts and its start menu, or Ctrl, so ⌘C, ⌘V
/// and ⌘Z do there what an iPad keyboard's fingers expect. A Mac computer
/// always gets ⌘.
@MainActor
final class CommandKey: ObservableObject {
    enum Choice: String, CaseIterable, Identifiable {
        case control, swapped, superKey
        var id: String { rawValue }
        var name: String {
            switch self {
            case .control: return "Ctrl"
            case .swapped: return "Swap With Ctrl"
            case .superKey: return "Super"
            }
        }
    }

    static let shared = CommandKey()

    @Published var choice: Choice {
        didSet { UserDefaults.standard.set(choice.rawValue, forKey: "keyboard.command") }
    }

    /// Command presses Ctrl on a Linux or Windows computer.
    var asControl: Bool { choice != .superKey }
    /// And Control presses Super, the two keys swapped for an Apple keyboard.
    var swapped: Bool { choice == .swapped }

    private init() {
        choice = Choice(rawValue: UserDefaults.standard.string(forKey: "keyboard.command") ?? "") ?? .superKey
    }
}

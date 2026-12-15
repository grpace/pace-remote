import SwiftUI

/// Whether this phone shares its clipboard with the computers it opens:
/// on unless the person turned it off in Settings. Off, what a computer
/// copies does not land on the pasteboard, Paste sends nothing and says
/// why, and the host is told so it offers nothing (`Session::set_clipboard_shared`).
@MainActor
final class ClipboardSharing: ObservableObject {
    static let shared = ClipboardSharing()
    private static let key = "clipboard.shared"

    @Published var on: Bool {
        didSet { UserDefaults.standard.set(on, forKey: Self.key) }
    }

    private init() {
        on = UserDefaults.standard.object(forKey: Self.key) as? Bool ?? true
    }
}

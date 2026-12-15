import UIKit

/// The kit's one vocabulary of haptics (brand/README.md, "Haptics"): four
/// words, each meaning one thing. Nothing buzzes for a plain button that
/// already shows its press, or for a keystroke.
@MainActor
enum Haptic {
    private static let choice = UISelectionFeedbackGenerator()
    private static let outcome = UINotificationFeedbackGenerator()

    /// A choice moved: a tab, a Select, a latched key, a gesture's tick.
    static func selection() {
        choice.selectionChanged()
    }

    /// Something waited on arrived: a device joined, a computer woke, a
    /// session came back.
    static func success() {
        outcome.notificationOccurred(.success)
    }

    /// It needs attention but goes on: a session reconnecting.
    static func warning() {
        outcome.notificationOccurred(.warning)
    }

    /// It failed or was refused.
    static func error() {
        outcome.notificationOccurred(.error)
    }
}

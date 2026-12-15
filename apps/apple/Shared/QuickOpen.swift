import AppIntents
import Foundation

/// What the app shares with its widget: the computers and groups the
/// Rust core lists (`Device.quickTargets`), in a file in the app group.
/// Names only: the widget has no key, no address and no way to connect.
/// It opens the app with a link, and the app does the rest.
struct QuickEntry: Codable, Hashable, Identifiable {
    enum Kind: String, Codable { case computer, group }

    let kind: Kind
    let name: String
    /// "Open studio", "Connect All Lab".
    let title: String
    /// "Linux", "3 Computers".
    let subtitle: String
    let link: String

    var id: String { link }
    var url: URL? { URL(string: link) }
}

enum QuickStore {
    /// The app group, as the build named it (`PaceAppGroup` in each
    /// target's Info.plist, from scripts/build-apple.sh).
    static let appGroup = Bundle.main.object(forInfoDictionaryKey: "PaceAppGroup") as? String
        ?? "group.com.paceremote.app"

    private static var file: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)?
            .appendingPathComponent("quick-open.json")
    }

    static func load() -> [QuickEntry] {
        guard let file, let data = try? Data(contentsOf: file) else { return [] }
        return (try? JSONDecoder().decode([QuickEntry].self, from: data)) ?? []
    }

    /// Writes the list when it changed, and says whether it did. Readable
    /// after the first unlock, so a lock-screen widget can draw it.
    @discardableResult
    static func save(_ entries: [QuickEntry]) -> Bool {
        guard let file, entries != load(), let data = try? JSONEncoder().encode(entries) else { return false }
        return (try? data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])) != nil
    }
}

/// A computer or a group, as a widget's settings offer it.
struct QuickTargetEntity: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Computer or Group")
    static let defaultQuery = QuickTargetQuery()

    let entry: QuickEntry
    var id: String { entry.link }

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(entry.name)", subtitle: "\(entry.subtitle)")
    }
}

struct QuickTargetQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [QuickTargetEntity] {
        QuickStore.load().filter { identifiers.contains($0.link) }.map(QuickTargetEntity.init)
    }

    func suggestedEntities() async throws -> [QuickTargetEntity] {
        QuickStore.load().map(QuickTargetEntity.init)
    }

    func entities(matching string: String) async throws -> [QuickTargetEntity] {
        QuickStore.load().filter { $0.name.localizedCaseInsensitiveContains(string) }
            .map(QuickTargetEntity.init)
    }
}

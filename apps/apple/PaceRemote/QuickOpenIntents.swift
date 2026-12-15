import AppIntents
import WidgetKit

/// Links from the widget and from Shortcuts, on their way to the Fleet
/// page, which opens them (`HostsView`). A link can arrive before the page
/// exists, when it is what started the app.
@MainActor
final class QuickOpenInbox: ObservableObject {
    static let shared = QuickOpenInbox()
    @Published var waiting: QuickLink?

    func take(_ url: URL) {
        guard let link = quickLink(url: url.absoluteString) else { return }
        waiting = link
    }
}

extension QuickLink: Identifiable {
    public var id: String { "\(kind):\(name)" }
}

extension AppModel {
    /// Gives the widget and Shortcuts the fleet as it stands, and has them
    /// read it again when it changed.
    func publishQuickTargets() {
        guard let device else { return }
        let entries = device.quickTargets().map { target in
            QuickEntry(
                kind: target.kind == .group ? .group : .computer, name: target.name,
                title: target.title, subtitle: target.subtitle, link: target.link)
        }
        guard QuickStore.save(entries) else { return }
        WidgetCenter.shared.reloadAllTimelines()
        PaceShortcuts.updateAppShortcutParameters()
    }
}

/// A computer of the fleet, as Shortcuts and Siri name it.
struct ComputerEntity: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Computer")
    static let defaultQuery = ComputerQuery()

    let entry: QuickEntry
    var id: String { entry.link }
    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(entry.name)", subtitle: "\(entry.subtitle)")
    }
}

struct ComputerQuery: EntityStringQuery {
    private var all: [ComputerEntity] {
        QuickStore.load().filter { $0.kind == .computer }.map(ComputerEntity.init)
    }

    func entities(for identifiers: [String]) async throws -> [ComputerEntity] {
        all.filter { identifiers.contains($0.id) }
    }

    func suggestedEntities() async throws -> [ComputerEntity] { all }

    func entities(matching string: String) async throws -> [ComputerEntity] {
        all.filter { $0.entry.name.localizedCaseInsensitiveContains(string) }
    }
}

/// A group of the fleet, as Shortcuts and Siri name it.
struct GroupEntity: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Group")
    static let defaultQuery = GroupQuery()

    let entry: QuickEntry
    var id: String { entry.link }
    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(entry.name)", subtitle: "\(entry.subtitle)")
    }
}

struct GroupQuery: EntityStringQuery {
    private var all: [GroupEntity] {
        QuickStore.load().filter { $0.kind == .group }.map(GroupEntity.init)
    }

    func entities(for identifiers: [String]) async throws -> [GroupEntity] {
        all.filter { identifiers.contains($0.id) }
    }

    func suggestedEntities() async throws -> [GroupEntity] { all }

    func entities(matching string: String) async throws -> [GroupEntity] {
        all.filter { $0.entry.name.localizedCaseInsensitiveContains(string) }
    }
}

struct OpenComputerIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Computer"
    static let description = IntentDescription("Opens a computer's screen in Pace Remote.")
    static let openAppWhenRun = true

    @Parameter(title: "Computer") var computer: ComputerEntity

    static var parameterSummary: some ParameterSummary { Summary("Open \(\.$computer)") }

    @MainActor
    func perform() async throws -> some IntentResult {
        if let url = computer.entry.url { QuickOpenInbox.shared.take(url) }
        return .result()
    }
}

struct ConnectAllIntent: AppIntent {
    static let title: LocalizedStringResource = "Connect All"
    static let description = IntentDescription("Opens every computer of a group in Pace Remote.")
    static let openAppWhenRun = true

    @Parameter(title: "Group") var group: GroupEntity

    static var parameterSummary: some ParameterSummary { Summary("Connect All \(\.$group)") }

    @MainActor
    func perform() async throws -> some IntentResult {
        if let url = group.entry.url { QuickOpenInbox.shared.take(url) }
        return .result()
    }
}

/// What Shortcuts and Siri offer without any setting up: "Open studio in
/// Pace Remote", "Connect All Lab in Pace Remote".
struct PaceShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: OpenComputerIntent(),
            phrases: [
                "Open \(\.$computer) in \(.applicationName)",
                "Open \(\.$computer) with \(.applicationName)",
            ],
            shortTitle: "Open Computer",
            systemImageName: "desktopcomputer")
        AppShortcut(
            intent: ConnectAllIntent(),
            phrases: [
                "Connect All \(\.$group) in \(.applicationName)",
                "Connect All \(\.$group) with \(.applicationName)",
            ],
            shortTitle: "Connect All",
            systemImageName: "square.grid.2x2")
    }
}

import AppIntents
import SwiftUI
import WidgetKit

/// The home-screen and lock-screen widget: a few of the fleet's computers
/// and groups, each opening straight into its session. It reads the list
/// the app left in the app group and holds nothing else.
@main
struct PaceRemoteWidgets: WidgetBundle {
    var body: some Widget {
        QuickOpenWidget()
    }
}

struct QuickOpenWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "QuickOpen", intent: ChooseTarget.self, provider: Provider()) { entry in
            QuickOpenView(entry: entry)
                .containerBackground(for: .widget) { Color("WidgetBackground") }
        }
        .configurationDisplayName("Quick Open")
        .description("Open a computer, or Open All for a group.")
        .supportedFamilies([
            .systemSmall, .systemMedium, .systemLarge,
            .accessoryCircular, .accessoryRectangular, .accessoryInline,
        ])
    }
}

/// The widget's one setting: what it opens, or leads with.
struct ChooseTarget: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Choose a Computer or Group"
    static let description = IntentDescription("What this widget opens first.")

    @Parameter(title: "Computer or Group") var target: QuickTargetEntity?
}

struct Entry: TimelineEntry {
    let date: Date
    /// The chosen one first, then the rest of the fleet.
    let targets: [QuickEntry]
}

struct Provider: AppIntentTimelineProvider {
    private static let example = [
        QuickEntry(kind: .computer, name: "studio", title: "Open studio", subtitle: "Linux", link: "paceremote://open/studio"),
        QuickEntry(kind: .computer, name: "build-box", title: "Open build-box", subtitle: "Windows", link: "paceremote://open/build-box"),
        QuickEntry(kind: .group, name: "Lab", title: "Open All Lab", subtitle: "3 Computers", link: "paceremote://connect-all/Lab"),
    ]

    private func entry(_ configuration: ChooseTarget) -> Entry {
        var targets = QuickStore.load()
        if let chosen = configuration.target?.entry,
            let at = targets.firstIndex(where: { $0.link == chosen.link }) {
            targets.insert(targets.remove(at: at), at: 0)
        }
        return Entry(date: .now, targets: targets)
    }

    func placeholder(in context: Context) -> Entry {
        Entry(date: .now, targets: Self.example)
    }

    func snapshot(for configuration: ChooseTarget, in context: Context) async -> Entry {
        let now = entry(configuration)
        return context.isPreview && now.targets.isEmpty ? placeholder(in: context) : now
    }

    /// The app reloads the widget when the fleet changes; nothing here
    /// changes with time.
    func timeline(for configuration: ChooseTarget, in context: Context) async -> Timeline<Entry> {
        Timeline(entries: [entry(configuration)], policy: .never)
    }
}

private enum Look {
    static let text = Color("WidgetText")
    static let muted = Color("WidgetMuted")
    static let surface = Color("WidgetSurface")
    static let border = Color("WidgetBorder")
    /// A control's corner (tokens.json "radius").
    static let corner: CGFloat = 10

    static func font(_ face: String, _ size: CGFloat, relativeTo style: Font.TextStyle) -> Font {
        .custom(face, size: size, relativeTo: style)
    }

    static let name = font("HostGrotesk-SemiBold", 14, relativeTo: .callout)
    static let line = font("HostGrotesk-Regular", 12, relativeTo: .caption)
    static let heading = font("HostGrotesk-SemiBold", 17, relativeTo: .headline)

    static func symbol(_ entry: QuickEntry) -> String {
        entry.kind == .group ? "square.grid.2x2" : "desktopcomputer"
    }
}

/// A computer as the app draws it, in outline (the kit's desktop icon), or a
/// group: SF Symbols has only a filled screen.
private struct TargetIcon: View {
    let target: QuickEntry
    let size: CGFloat

    var body: some View {
        if target.kind == .group {
            Image(systemName: Look.symbol(target)).font(.system(size: size * 0.85)).frame(width: size, height: size)
        } else {
            Screen().stroke(style: StrokeStyle(lineWidth: 1.5 * size / 20, lineCap: .round, lineJoin: .round))
                .frame(width: size, height: size)
        }
    }

    private struct Screen: Shape {
        func path(in rect: CGRect) -> Path {
            let u = rect.width / 20
            func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + x * u, y: rect.minY + y * u) }
            var path = Path(
                roundedRect: CGRect(origin: p(2.5, 3.5), size: CGSize(width: 15 * u, height: 10 * u)), cornerRadius: 2.5 * u)
            path.addLines([p(7, 17), p(13, 17)])
            path.addLines([p(10, 13.5), p(10, 17)])
            return path
        }
    }
}

struct QuickOpenView: View {
    let entry: Entry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        switch family {
        case .accessoryCircular: circular
        case .accessoryRectangular: rectangular
        case .accessoryInline: inline
        case .systemSmall: small
        case .systemLarge: list(rows: 7)
        default: list(rows: 3)
        }
    }

    private var first: QuickEntry? { entry.targets.first }

    private var nothing: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Pace Remote").font(Look.heading).foregroundStyle(Look.text)
            Text("Open the app to add your computers.").font(Look.line).foregroundStyle(Look.muted)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private var circular: some View {
        ZStack {
            AccessoryWidgetBackground()
            if let first {
                VStack(spacing: 1) {
                    Image(systemName: Look.symbol(first)).font(.system(size: 13, weight: .medium))
                    Text(first.name).font(.system(size: 9, weight: .medium))
                        .lineLimit(1).minimumScaleFactor(0.7).padding(.horizontal, 4)
                        .privacySensitive()
                }
            } else {
                Image(systemName: "desktopcomputer")
            }
        }
        .accessibilityLabel(first?.title ?? "Pace Remote")
        .widgetURL(first?.url)
    }

    private var rectangular: some View {
        VStack(alignment: .leading, spacing: 1) {
            if let first {
                Label(first.name, systemImage: Look.symbol(first))
                    .font(.headline).lineLimit(1).privacySensitive()
                Text(first.kind == .group ? "Open All, \(first.subtitle)" : first.subtitle)
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            } else {
                Text("Pace Remote").font(.headline)
                Text("Open the app to add your computers.").font(.caption).lineLimit(2)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .widgetURL(first?.url)
    }

    private var inline: some View {
        Label(first?.title ?? "Pace Remote", systemImage: first.map(Look.symbol) ?? "desktopcomputer")
            .privacySensitive()
            .widgetURL(first?.url)
    }

    @ViewBuilder private var small: some View {
        if let first {
            VStack(alignment: .leading, spacing: 4) {
                TargetIcon(target: first, size: 28).foregroundStyle(Look.text)
                Spacer(minLength: 0)
                Text(first.name).font(Look.heading).foregroundStyle(Look.text).lineLimit(1)
                    .minimumScaleFactor(0.7).privacySensitive()
                Text(first.kind == .group ? "Open All" : first.subtitle)
                    .font(Look.line).foregroundStyle(Look.muted).lineLimit(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            .accessibilityLabel(first.title)
            .widgetURL(first.url)
        } else {
            nothing
        }
    }

    @ViewBuilder private func list(rows: Int) -> some View {
        if entry.targets.isEmpty {
            nothing
        } else {
            VStack(spacing: 4) {
                ForEach(entry.targets.prefix(rows)) { target in
                    if let url = target.url {
                        Link(destination: url) { row(target) }
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }

    private func row(_ target: QuickEntry) -> some View {
        HStack(spacing: 8) {
            TargetIcon(target: target, size: 20).foregroundStyle(Look.text)
            Text(target.name).font(Look.name).foregroundStyle(Look.text).lineLimit(1)
                .privacySensitive()
            Spacer(minLength: 4)
            Text(target.kind == .group ? "Open All" : target.subtitle)
                .font(Look.line).foregroundStyle(Look.muted).lineLimit(1)
        }
        .padding(.horizontal, 12)
        .frame(height: 36)
        .background(Look.surface, in: RoundedRectangle(cornerRadius: Look.corner, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Look.corner, style: .continuous).strokeBorder(Look.border, lineWidth: 1))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(target.title)
    }
}

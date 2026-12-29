import SwiftUI

/// A choice of the terminal's text size, for its select.
struct TerminalSizeChoice: Identifiable, Hashable {
    let size: CGFloat
    var id: CGFloat { size }
    var name: String { "\(Int(size)) pt" }
}

/// A choice of how many lines a terminal keeps, for its select.
struct ScrollbackChoice: Identifiable, Hashable {
    let lines: UInt32
    var id: UInt32 { lines }
    var name: String { lines.formatted() + " Lines" }
}

struct SettingsView: View {
    @EnvironmentObject private var model: AppModel
    @ObservedObject private var appearance = Appearance.shared
    @ObservedObject private var dataSaving = DataSaving.shared
    @ObservedObject private var clipboard = ClipboardSharing.shared
    @ObservedObject private var command = CommandKey.shared
    @ObservedObject private var picture = PictureChoice.shared
    @ObservedObject private var videoCodec = VideoCodecChoice.shared
    @ObservedObject private var follows = KeyboardFollowsFields.shared
    @ObservedObject private var touch = TouchChoices.shared
    @ObservedObject private var terminal = TerminalPrefs.shared
    @ObservedObject private var adminUnlock = AdminUnlockChoice.shared
    @Environment(\.dockInset) private var dockInset
    @Environment(\.dynamicTypeSize) private var type
    @State private var showingFleetId: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s24) {
                    PageHeader("Settings")
                    appearanceGroup
                    sessionsGroup
                    touchGroup
                    terminalGroup
                    if case let .member(fleetId, _, _) = model.fleet {
                        SettingsGroup(title: "Fleet") {
                            VStack(alignment: .leading, spacing: Kit.s12) {
                                VStack(alignment: .leading, spacing: Kit.s2) {
                                    Text("Fleet ID").kit(.label).foregroundStyle(Kit.text)
                                    Text("The same on every device in your fleet. Tap to enlarge.")
                                        .kit(.small).foregroundStyle(Kit.muted)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                HStack(spacing: Kit.s8) {
                                    Button {
                                        Haptic.selection()
                                        showingFleetId = fleetId
                                    } label: {
                                        HStack(spacing: Kit.s8) {
                                            Text(groupedFleetId(id: fleetId))
                                                .kit(.codeMedium)
                                                .foregroundStyle(Kit.text)
                                                .lineLimit(1)
                                                .minimumScaleFactor(0.8)
                                            Spacer(minLength: 0)
                                            Image(systemName: "viewfinder")
                                                .font(.system(size: 12, weight: .medium))
                                                .foregroundStyle(Kit.muted)
                                        }
                                        .frame(maxWidth: .infinity, minHeight: Kit.control, alignment: .leading)
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(PressStyle())
                                    .accessibilityLabel("Fleet ID \(groupedFleetId(id: fleetId))")
                                    .accessibilityHint("Shows the full Fleet ID large.")
                                    Rectangle()
                                        .fill(Kit.border)
                                        .frame(width: Kit.border1, height: 20)
                                    CopyButton(text: fleetId)
                                }
                                .padding(.leading, Kit.s12)
                                .padding(.trailing, Kit.s4)
                                .background(Kit.sunken, in: Kit.continuous(Kit.radiusControl))
                                .overlay(
                                    Kit.continuous(Kit.radiusControl).strokeBorder(Kit.border, lineWidth: Kit.border1)
                                )
                            }
                        }
                    }
                    SettingsGroup(title: "Reaching Your Computers") {
                        let tailnetIp = model.device?.tailnetIpString()
                        // At the accessibility sizes its button goes under
                        // the words, which keep the row's width.
                        let layout = type.isAccessibilitySize
                            ? AnyLayout(VStackLayout(alignment: .leading, spacing: Kit.s12))
                            : AnyLayout(HStackLayout(alignment: .center, spacing: Kit.s16))
                        layout {
                            VStack(alignment: .leading, spacing: Kit.s4) {
                                ViewThatFits(in: .horizontal) {
                                    HStack(spacing: Kit.s8) {
                                        Text("Tailscale").kit(.label).foregroundStyle(Kit.text)
                                        Status(
                                            kind: tailnetIp != nil ? .live : .idle,
                                            word: tailnetIp != nil ? "Connected" : "Not Connected"
                                        )
                                    }
                                    VStack(alignment: .leading, spacing: Kit.s4) {
                                        Text("Tailscale").kit(.label).foregroundStyle(Kit.text)
                                        Status(
                                            kind: tailnetIp != nil ? .live : .idle,
                                            word: tailnetIp != nil ? "Connected" : "Not Connected"
                                        )
                                    }
                                }
                                sentence(
                                    tailnetIp.map { _ in "Reaches your computers from anywhere." }
                                        ?? "Recommended. Without it, only your local network."
                                )
                                .kit(.small).foregroundStyle(Kit.muted)
                                .fixedSize(horizontal: false, vertical: true)
                            }
                            if !type.isAccessibilitySize { Spacer(minLength: 0) }
                            Button {
                                model.start(.tailscale)
                            } label: {
                                GroupWidthLabel(title: tailnetIp != nil ? "Manage…" : "Set Up…", group: allChoices)
                            }
                            .rowButton()
                        }
                        .frame(minHeight: Kit.control)
                    }
                    if let summary = model.permissions {
                        SettingsGroup(title: summary.group) {
                            let layout = type.isAccessibilitySize
                                ? AnyLayout(VStackLayout(alignment: .leading, spacing: Kit.s12))
                                : AnyLayout(HStackLayout(alignment: .center, spacing: Kit.s16))
                            layout {
                                VStack(alignment: .leading, spacing: Kit.s4) {
                                    ViewThatFits(in: .horizontal) {
                                        HStack(spacing: Kit.s8) {
                                            Text(summary.title).kit(.label).foregroundStyle(Kit.text)
                                            Status(kind: summary.lamp, word: summary.word)
                                        }
                                        VStack(alignment: .leading, spacing: Kit.s4) {
                                            Text(summary.title).kit(.label).foregroundStyle(Kit.text)
                                            Status(kind: summary.lamp, word: summary.word)
                                        }
                                    }
                                    sentence(summary.text)
                                        .kit(.small).foregroundStyle(Kit.muted)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                if !type.isAccessibilitySize { Spacer(minLength: 0) }
                                Button {
                                    model.start(.systemPermissions(firstRun: false))
                                } label: {
                                    GroupWidthLabel(title: summary.button, group: allChoices)
                                }
                                .rowButton()
                            }
                            .frame(minHeight: Kit.control)
                        }
                    }
                    // Only an admin device unlocks anything: a viewing device
                    // has nothing here to set.
                    if model.managed?.manages == true {
                    // The words every platform's Settings has.
                    let unlock = adminUnlockWords(minutesLeft: model.adminUnlockMinutes.map { UInt32($0) }, phone: true)
                    SettingsGroup(title: "Security") {
                        SettingsRow(
                            label: unlock.setting,
                            detail: unlock.settingHelp
                        ) {
                            Select(
                                options: AdminUnlockWindow.allCases,
                                selection: $adminUnlock.window,
                                name: \.name,
                                group: allChoices
                            )
                        }
                        if model.adminUnlocked {
                            SettingsRow(
                                label: unlock.now,
                                detail: unlock.nowDetail
                            ) {
                                Button {
                                    Haptic.selection()
                                    model.lockAdmin()
                                } label: {
                                    GroupWidthLabel(title: unlock.lockNow, group: allChoices)
                                }
                                .rowButton()
                            }
                        }
                    }
                    }
                    SettingsGroup(title: "About") {
                        Wordmark(height: 20)
                        SettingsRow(label: "Version") {
                            Text(Bundle.main.shortVersion).kit(.code).foregroundStyle(Kit.muted)
                        }
                        SettingsRow(
                            label: "Acknowledgements",
                            detail: "The open source software Pace Remote is built on."
                        ) {
                            NavigationLink {
                                AcknowledgementsView()
                            } label: {
                                GroupWidthLabel(title: "View", group: allChoices)
                            }
                            .rowButton()
                        }
                    }
                }
                .kitPage()
            }
            .contentMargins(.bottom, dockInset, for: .scrollContent)
            .contentMargins(.bottom, dockInset, for: .scrollIndicators)
            .background(Kit.background.ignoresSafeArea())
            .statusBarScrim()
            .navigationTitle("Settings")
            .toolbar(.hidden, for: .navigationBar)
            .sheet(
                item: Binding(
                    get: { showingFleetId.map(FleetIdSheetItem.init) },
                    set: { if $0 == nil { showingFleetId = nil } }
                )
            ) { item in
                LargeCodeSheet(code: fleetIdLarge(id: item.id))
                    .kitSheet()
            }
        }
    }

    /// Every choice of every select on the page, so they share one width
    /// and line up down it.
    private var allChoices: [String] {
        Appearance.Theme.allCases.map(\.name) + Appearance.TextSize.allCases.map(\.name)
            + sessionChoices + TouchChoices.Speed.allCases.map(\.name)
            + pointerSetting().choices.map(\.name)
            + AdminUnlockWindow.allCases.map(\.name)
            + TerminalPrefs.sizes.map { TerminalSizeChoice(size: $0).name }
            + TerminalPrefs.lines.map { ScrollbackChoice(lines: $0).name }
    }

    private var appearanceGroup: some View {
        SettingsGroup(title: "Appearance") {
            SettingsRow(label: "Theme") {
                Select(
                    options: Appearance.Theme.allCases, selection: $appearance.theme, name: \.name,
                    group: allChoices)
            }
            SettingsRow(label: "Text Size", detail: "System follows the size set in the Settings app.") {
                Select(
                    options: Appearance.TextSize.allCases, selection: $appearance.textSize, name: \.name,
                    group: allChoices)
            }
        }
    }

    /// The terminal's text size, scrollback and bell.
    private var terminalGroup: some View {
        let sizes = (TerminalPrefs.sizes.contains(terminal.fontSize)
            ? TerminalPrefs.sizes
            : (TerminalPrefs.sizes + [terminal.fontSize]).sorted()).map(TerminalSizeChoice.init)
        let lines = TerminalPrefs.lines.map(ScrollbackChoice.init)
        let group = allChoices + sizes.map(\.name)
        return SettingsGroup(title: "Terminal") {
            SettingsRow(label: "Text Size", detail: "A pinch on a terminal changes it too.") {
                Select(
                    options: sizes,
                    selection: Binding(
                        get: { TerminalSizeChoice(size: terminal.fontSize) },
                        set: { terminal.fontSize = $0.size }),
                    name: \.name, group: group)
            }
            SettingsRow(label: "Scrollback", detail: "Lines a terminal keeps to scroll back through.") {
                Select(
                    options: lines,
                    selection: Binding(
                        get: { ScrollbackChoice(lines: terminal.scrollback) },
                        set: { terminal.scrollback = $0.lines }),
                    name: \.name, group: group)
            }
            SettingsRow(
                label: "Flash on the Bell",
                detail: "A program's bell flashes its terminal."
            ) {
                Toggle("Flash on the Bell", isOn: $terminal.bell)
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
        }
    }

    /// What a session shares with the computer it opens.
    private var sessionsGroup: some View {
        SettingsGroup(title: "Sessions") {
            let clipboardWords = switchWords(kind: .clipboardDefault)
            SettingsRow(label: clipboardWords.label, detail: clipboardWords.hint) {
                Toggle(clipboardWords.label, isOn: $clipboard.on)
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
            SettingsRow(
                label: "Keyboard Follows Text Fields",
                detail: "Comes up when you tap a text field on the computer."
            ) {
                Toggle("Keyboard Follows Text Fields", isOn: $follows.on)
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
            let pictures = switchWords(kind: .lastPictures)
            SettingsRow(label: pictures.label, detail: pictures.hint) {
                Toggle(pictures.label, isOn: Binding(get: { model.keepsPictures }, set: { model.setKeepsPictures($0) }))
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
            SettingsRow(
                label: "Picture",
                detail: pictureDetail
            ) {
                Select(options: picture.presets.map(\.preset), selection: $picture.choice, name: presetName, group: allChoices)
            }
            SettingsRow(
                label: "Video Codec",
                detail: "Automatic picks the best both devices can do."
            ) {
                Select(options: videoCodec.choices, selection: $videoCodec.choice, name: \.name, group: allChoices)
            }
            SettingsRow(
                label: "Command Key",
                detail: "What ⌘ presses on a Linux or Windows computer."
            ) {
                Select(options: CommandKey.Choice.allCases, selection: $command.choice, name: \.name, group: allChoices)
            }
            SettingsRow(
                label: "Cellular Data",
                detail: "Save Data starts the picture low on cellular."
            ) {
                Select(options: DataSaving.Choice.allCases, selection: $dataSaving.choice, name: \.name, group: allChoices)
            }
        }
    }

    /// How touches feel on a computer's picture.
    private var touchGroup: some View {
        SettingsGroup(title: "Touch and Trackpad") {
            let pointer = pointerSetting()
            SettingsRow(label: pointer.label, detail: pointer.detail) {
                Select(
                    options: pointer.choices.map(\.choice), selection: $touch.pointer,
                    name: { choice in pointer.choices.first { $0.choice == choice }?.name ?? "" },
                    group: allChoices)
            }
            SettingsRow(
                label: "Pointer Speed",
                detail: "How far the pointer moves in trackpad mode."
            ) {
                Select(options: TouchChoices.Speed.allCases, selection: $touch.speed, name: \.name, group: allChoices)
            }
            SettingsRow(
                label: "Natural Scrolling",
                detail: "Content follows your fingers, as on this \(ThisDevice.word)."
            ) {
                Toggle("Natural Scrolling", isOn: $touch.naturalScrolling)
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
            SettingsRow(
                label: "Tap-and-Drag",
                detail: "In trackpad mode, tap, then touch again to drag."
            ) {
                Toggle("Tap-and-Drag", isOn: $touch.tapAndDrag)
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
            SettingsRow(
                label: "Three-Finger Drag",
                detail: "In trackpad mode, three fingers drag."
            ) {
                Toggle("Three-Finger Drag", isOn: $touch.threeFingerDrag)
                    .toggleStyle(KitToggleStyle(hideLabel: true))
            }
        }
    }

    /// Every choice of the Sessions group's selects, so they share one width.
    private var sessionChoices: [String] {
        picture.presets.map(\.name) + VideoCodecChoice.Choice.allCases.map(\.name)
            + CommandKey.Choice.allCases.map(\.name)
            + DataSaving.Choice.allCases.map(\.name)
    }

    /// What the chosen picture asks of a computer, for the next session.
    private var pictureDetail: String {
        pictureDefaultSays(preset: picture.choice, screenFps: UInt32(picture.screenRate))
    }

    /// A preset's name, as every app has it.
    private func presetName(_ preset: PicturePreset) -> String {
        picture.presets.first { $0.preset == preset }?.name ?? ""
    }

}

extension Bundle {
    var shortVersion: String {
        (infoDictionary?["CFBundleShortVersionString"] as? String) ?? "?"
    }
}

private struct FleetIdSheetItem: Identifiable {
    let id: String
}

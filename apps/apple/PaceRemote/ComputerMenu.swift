import SwiftUI

// What a computer's or a device's menu offers, the same wherever it is
// shown: its card, its row in the sidebar and the Fleet table, its picture
// in the rail.

/// A row of a menu that starts one of the fleet's flows: its label, and why
/// not under it when it is disabled.
struct FlowMenuRow: View {
    let entry: FlowEntry?
    let icon: String
    @EnvironmentObject private var model: AppModel

    var body: some View {
        if let entry {
            Button(role: entry.danger ? .destructive : nil) {
                model.start(entry.flow)
            } label: {
                Label(unbroken(entry.label), systemImage: icon)
                if !entry.enabled, !entry.why.isEmpty { Text(entry.why) }
            }
            .disabled(!entry.enabled)
        }
    }
}

/// A computer's menu, by its name in the fleet.
struct ComputerMenu: View {
    let name: String
    /// Its name heads the menu, where nothing beside it says it (the rail).
    var named = false
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var workspace: Workspace
    @Environment(\.supportsMultipleWindows) private var windows
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if let host = model.hosts.first(where: { $0.name == name }) {
            items(host)
        } else if workspace.view.items.contains(where: { $0.computer == name }) {
            // A computer visited as a guest: what is open there.
            Button(role: .destructive) {
                workspace.closeScreen(of: name)
            } label: {
                Label("Disconnect", systemImage: "rectangle.portrait.and.arrow.right")
            }
        }
    }

    @ViewBuilder private func items(_ host: HostEntry) -> some View {
        let shell = model.shell(of: host)
        let flows = model.menus[host.name]
        // What needs the computer, while the last check found it offline. A
        // tap on the card still tries: that check can be minutes old.
        let gone = model.offlineWhy(of: host)
        let noShell = shell.why ?? gone
        let role = roleWords(role: host.role)
        // Why it did not answer, as the check heard it.
        if let why = model.refusal(of: host) { Text(why) }
        // A shell and the files without its screen: for a server, or a
        // computer nobody is signed in to. Over them its address and its
        // role, which the card doesn't show.
        Section(
            [named ? host.label : "", host.addressGuessed ? "\(host.address), guessed" : host.address, role.badge ? role.label : ""]
                .filter { !$0.isEmpty }.joined(separator: " · ")
        ) {
            Button {
                workspace.open(host)
            } label: {
                Label("Open Screen", systemImage: "display")
                if let gone { Text(gone) }
            }
            .disabled(gone != nil)
            // Offered until it is open: a session that is open already has
            // the same choices in its Monitors menu.
            if !workspace.hasScreen(of: host.name) {
                Button {
                    workspace.openSecondScreen(host)
                } label: {
                    let words = secondScreenWords()
                    Label {
                        Text(words.label)
                    } icon: {
                        Image(uiImage: KitIcon.menuImage(.addScreen))
                    }
                    Text(gone ?? words.hint)
                }
                .disabled(gone != nil)
            }
            Button {
                workspace.showTerminal(member: host.name, port: shell.port)
            } label: {
                Label("Open Terminal", systemImage: "terminal")
                if let noShell { Text(noShell) }
            }
            .disabled(noShell != nil)
            Button {
                workspace.openFiles(member: host.name, port: shell.port)
            } label: {
                Label("Browse Files", systemImage: "folder")
                if let noShell { Text(noShell) }
            }
            .disabled(noShell != nil)
            if windows {
                // An iPad: this computer's screen in a window of its own,
                // beside this one or on another display.
                Button {
                    workspace.closeScreen(of: host.name)
                    openWindow(id: "computer", value: host.name)
                } label: {
                    Label(workspace.words.newWindow, systemImage: "macwindow.badge.plus")
                    if let gone { Text(gone) }
                }
                .disabled(gone != nil)
            }
        }
        // What the fleet's flows offer for it, in the core's words: what
        // acts on it now at the top, as the desktop's menu has it.
        if let flows {
            FlowMenuRow(entry: flows.wake, icon: "power")
            Section {
                FlowMenuRow(entry: flows.guest, icon: "person.badge.plus")
                FlowMenuRow(entry: flows.activity, icon: "list.bullet.rectangle")
            }
        }
        // The rarer rows one level down, so the list stays on a phone's
        // screen: its address, who may use it, its groups and what a tap on
        // its card does.
        Menu {
            FlowMenuRow(entry: flows?.admin, icon: "shield")
            Button {
                workspace.settingAddress = host
            } label: {
                Label("Set Address…", systemImage: "network")
                Text("Where this \(ThisDevice.word) reaches \(host.label), for when it can't find it.")
            }
            if let flows, !flows.groupsTitle.isEmpty {
                Section(flows.groupsTitle) {
                    ForEach(flows.groups, id: \.label) { group in
                        Toggle(isOn: Binding(get: { group.checked ?? false }, set: { _ in model.start(group.flow) })) {
                            Text(group.label)
                            if !group.enabled, !group.why.isEmpty { Text(group.why) }
                        }
                        .disabled(!group.enabled)
                    }
                    FlowMenuRow(entry: flows.newGroup, icon: "plus")
                }
            }
            if shell.why == nil {
                Section {
                    Toggle(isOn: terminalFirst(host.name)) {
                        Label("Open the Terminal on Tap", systemImage: "hand.tap")
                        Text("A tap on its card opens its terminal, not its screen.")
                    }
                }
            }
        } label: {
            Label("More", systemImage: "ellipsis.circle")
        }
        if let flows {
            Section {
                FlowMenuRow(entry: flows.rename, icon: "pencil")
                FlowMenuRow(entry: flows.remove, icon: "trash")
            }
        }
    }

    private func terminalFirst(_ name: String) -> Binding<Bool> {
        Binding(
            get: { model.terminalFirst.contains(name) },
            set: { on in if on { model.terminalFirst.insert(name) } else { model.terminalFirst.remove(name) } })
    }
}

/// The menu of a device that only opens the others.
struct DeviceMenu: View {
    let name: String
    @EnvironmentObject private var model: AppModel

    var body: some View {
        if let flows = model.menus[name] {
            FlowMenuRow(entry: flows.admin, icon: "shield")
            FlowMenuRow(entry: flows.rename, icon: "pencil")
            FlowMenuRow(entry: flows.remove, icon: "trash")
        }
    }
}

/// What the pages say over their cards and rows for as long as it is true:
/// a problem, a key that expires, and on Fleet no way back. Home has only
/// what is danger, since the person may not open Fleet for weeks.
struct PageBanners: View {
    let home: Bool
    @EnvironmentObject private var model: AppModel

    private var notices: [FleetNotice] {
        model.fleetNotices.filter { notice in
            if home, notice.tone != .danger { return false }
            guard let key = notice.dismissAs else { return true }
            return !model.dismissedNotices.contains(key)
        }
    }

    private var lostPlace: Bool {
        if case let .member(_, _, name) = model.fleet { return name == nil }
        return false
    }

    var body: some View {
        if model.problem != nil || !notices.isEmpty || model.keyWarning != nil || lostPlace {
            VStack(spacing: Kit.s12) {
                if let problem = model.problem {
                    Banner(kind: .danger, text: problem, action: "Close") { model.problem = nil }
                }
                ForEach(notices, id: \.title) { notice in
                    FlowBanner(
                        tone: notice.tone,
                        title: notice.title,
                        text: notice.text,
                        action: notice.action?.label,
                        dismiss: notice.dismissAs.map { key in { model.dismissNotice(key) } },
                        perform: { if let action = notice.action { model.start(action.flow) } }
                    )
                    .transition(Motion.row)
                }
                if let warning = model.keyWarning {
                    FlowBanner(
                        tone: warning.expired ? .danger : .warning,
                        title: warning.title,
                        text: warning.detail,
                        action: "Set Up…",
                        perform: { model.start(.tailscale) }
                    )
                }
                if lostPlace {
                    Banner(
                        kind: .danger,
                        text: "An admin device removed this device from your fleet. Leave the fleet, then join again.",
                        action: "Leave the Fleet…"
                    ) { model.leaving = true }
                }
            }
            // A banner that comes or goes eases the page to its new place.
            .animation(Motion.animation(.move), value: notices.map(\.title))
            .animation(Motion.animation(.move), value: model.problem)
        }
    }
}

/// The address a fleet computer is reached at from this device, when the
/// roster has none for it.
struct SetAddressView: View {
    let host: HostEntry
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var address = ""

    var body: some View {
        NavigationStack {
            ScrollView {
                Field(
                    label: "Tailnet Name or Address", text: $address, prompt: host.address,
                    hint: "Where this device reaches \(host.label). Your fleet's list still decides whether the computer answering there is really \(host.label).",
                    url: true
                )
                .kitSheetPage()
            }
            .background(Kit.background)
            .kitSheetBar()
            .navigationTitle("Set Address")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                // One header on every sheet: the act, and under it whose.
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 0) {
                        Text("Set Address").kit(.title).foregroundStyle(Kit.text).lineLimit(1)
                        Text(host.label).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                }
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                .kitFlat()
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save", action: save)
                        .disabled(address.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                .kitFlat()
            }
        }
        .presentationDetents([.medium])
    }

    private func save() {
        model.setAddress(of: host, to: address)
        dismiss()
    }
}

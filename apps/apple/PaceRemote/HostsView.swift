import SwiftUI

struct HostsView: View {
    @EnvironmentObject private var model: AppModel
    /// What this window has open: a card opens into it.
    @EnvironmentObject private var workspace: Workspace
    @EnvironmentObject private var quickOpen: QuickOpenInbox
    @Environment(\.supportsMultipleWindows) private var windows
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dockInset) private var dockInset
    @Environment(\.dynamicTypeSize) private var type
    @Environment(\.verticalSizeClass) private var height
    @EnvironmentObject private var posture: Posture
    @ObservedObject private var adminUnlock = AdminUnlockChoice.shared
    @State private var settingAddress: HostEntry?
    /// Leave the Fleet: asked first.
    @State private var leaving = false
    /// The group the list shows, by name; empty for All Computers.
    @AppStorage("fleet.group") private var chosenGroup = ""
    /// Search query shown when the fleet has more than six members.
    @State private var search = ""

    /// The group the list shows, while the roster still has it.
    private var shownGroup: FleetGroup? {
        guard !chosenGroup.isEmpty else { return nil }
        return model.groups.first { $0.name.caseInsensitiveCompare(chosenGroup) == .orderedSame }
    }

    private var totalMembers: Int {
        model.managed?.members.count ?? model.hosts.count
    }

    private var fleetHosts: [HostEntry] {
        let base = shownGroup.map { group in model.hosts.filter { group.computers.contains($0.name) } } ?? model.hosts
        let q = search.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return sorted(base) }
        return sorted(base.filter { $0.name.lowercased().contains(q) })
    }

    /// In the roster's order, which a check never changes: a card stays
    /// where it was, so a tap after a check (or after coming back from a
    /// computer) lands on the card it was aimed at. Each card's lamp says
    /// which are ready.
    private func sorted(_ hosts: [HostEntry]) -> [HostEntry] {
        hosts
    }

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    content
                        .kitPage()
                }
                .revealsFields(proxy)
            }
            .contentMargins(.bottom, dockInset, for: .scrollContent)
            .contentMargins(.bottom, dockInset, for: .scrollIndicators)
            .scrollDismissesKeyboard(.interactively)
            .background(Kit.background.ignoresSafeArea())
            // First run's step actions, under a thumb; held sideways, in
            // the page under the step, so the keyboard leaves room for
            // the field being typed in.
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let setup = model.setup, model.removal == nil, model.startupError == nil,
                    model.visitEnded == nil, !posture.short(height)
                {
                    SetupFooter(walk: setup)
                }
            }
            .refreshable { await model.checkHosts() }
            .statusBarScrim()
            // What a flow did floats over the top of the page and leaves by
            // itself: it never moves the cards under a finger.
            .overlay(alignment: .top) {
                NoticeStack(board: model.notices) { model.start($0.flow) }
            }
            .navigationTitle(title)
            .toolbar(.hidden, for: .navigationBar)
            .confirmationDialog(leaveAsk?.title ?? "", isPresented: $leaving, titleVisibility: .visible) {
                // A fleet of this device alone loses nothing by it.
                Button(leaveAsk?.button ?? "", role: leaveAsk?.danger == false ? nil : .destructive) {
                    model.leaveFleet()
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(leaveAsk?.text ?? "")
            }
            .sheet(item: $settingAddress) { host in SetAddressView(host: host).kitSheet() }
        }
        .onAppear(perform: model.reload)
        // While the page shows, the lamps stay true, and a knock is heard.
        .task {
            await model.checkHosts()
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(checkEveryMs()) * 1_000_000)
                if !workspace.shown, UIApplication.shared.applicationState == .active {
                    await model.checkHosts()
                }
            }
        }
        .task(id: model.hosts.count) { await model.checkTailnetKey() }
        // A widget or shortcut named a computer or group: straight into it.
        .task(id: quickOpen.waiting) { await openQuickLink() }
        // A join or a new roster brought other computers: check them too.
        .onChange(of: model.hosts.map(\.address)) { _, _ in
            Task { await model.checkHosts() }
        }
        // What a flow asked to open: one computer (Add's first check), or
        // a group's (Connect All).
        // A computer this device was let in to as a guest.
        .onChange(of: model.guestOpening) { _, guest in
            guard let guest, model.frontWindow == nil || model.frontWindow == workspace.id else { return }
            model.guestOpening = nil
            // A new visit: the last one's end is no longer the news.
            model.visitEnded = nil
            DispatchQueue.main.asyncAfter(deadline: .now() + (model.sheet == nil ? 0 : 0.6)) {
                workspace.openGuest(computer: guest.computer, link: guest.link, name: guest.name)
            }
        }
        .onChange(of: model.opening) { _, opening in
            // In the window the flow was started from.
            guard let opening, model.frontWindow == nil || model.frontWindow == workspace.id else { return }
            model.opening = nil
            let hosts = opening.computers.compactMap { name in model.hosts.first { $0.name == name } }
            guard let first = hosts.first else { return }
            // A sheet that asked for it is on its way out: open over the
            // page once it has gone.
            DispatchQueue.main.asyncAfter(deadline: .now() + (model.sheet == nil ? 0 : 0.6)) {
                // Connect All opens the whole group at once: side by side
                // on an iPad, behind the first on a phone.
                if opening.group != nil { workspace.openAll(hosts) } else { workspace.open(first) }
            }
        }
    }

    private var title: String {
        if let removal = model.removal { return removal.replaced ? "Replaced in Your Fleet" : "Removed From Your Fleet" }
        if model.setup != nil { return "" }
        return "Fleet"
    }

    /// The fleet's own menu, as the desktop's beside Add: the recovery
    /// code, and leaving.
    private var fleetMenu: some View {
        Menu {
            if let recovery = model.fleetMenu?.recovery {
                Button {
                    model.start(recovery.flow)
                } label: {
                    Label(unbroken(recovery.label), systemImage: "key")
                }
            }
            // An invite to someone else's computer.
            if let guest = model.fleetMenu?.guest {
                Button {
                    model.start(guest.flow)
                } label: {
                    Label(unbroken(guest.label), systemImage: "person.crop.circle.badge.plus")
                }
            }
            Button(role: .destructive) {
                leaving = true
            } label: {
                Label("Leave the Fleet…", systemImage: "rectangle.portrait.and.arrow.right")
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: Kit.icon, weight: .medium))
                .foregroundStyle(Kit.text)
                .frame(width: 40, height: 40)
                .background(Kit.surface, in: Circle())
                .overlay(Circle().strokeBorder(Kit.border, lineWidth: Kit.border1))
                .frame(width: Kit.control, height: Kit.control)
                .contentShape(Circle())
        }
        .accessibilityLabel("More for Your Fleet")
        .disabled(model.device == nil || model.removal != nil)
    }

    /// Whether routine fleet changes are unlocked here, on the header's
    /// line: a neutral open lock while they are (Lock locks), and Locked
    /// once they aren't (a tap asks for Face ID and unlocks them), on an
    /// admin device whose Admin Unlock keeps them open at all.
    @ViewBuilder private var lockChip: some View {
        if let chip = adminLockChip(
            admin: model.manages, staysUnlocked: adminUnlock.window != .askEveryTime,
            unlocked: model.adminUnlocked, minutesLeft: model.adminUnlockMinutes.map { UInt32($0) },
            canUnlockNow: true)
        {
            LockChipView(chip: chip) { chip.locked ? model.unlockAdmin() : model.lockAdmin() }
        }
    }

    /// The page header's quiet attention line when one or more computers
    /// cannot be opened right now (absent when everything is ready or when
    /// the offline banner already states it).
    private var headerSubtitle: String? {
        guard model.inFleet, model.offline == nil, !model.checking else { return nil }
        let unreachable = model.hosts.filter { model.offlineWhy(of: $0) != nil }
        switch unreachable.count {
        case 0: return nil
        case 1: return "\(unreachable[0].label) isn't answering."
        default: return "\(unreachable.count) computers can't be opened now."
        }
    }

    /// Leave the Fleet's question, in the core's words: what leaving costs
    /// from here, and whether that is drawn as danger.
    private var leaveAsk: LeaveAsk? { model.device?.leaveAsk() }

    @ViewBuilder private var content: some View {
        // A banner and what follows it are 16 apart; the groups under
        // them 24.
        VStack(alignment: .leading, spacing: Kit.s16) {
            if model.setup == nil {
                PageHeader(title, subtitle: headerSubtitle) {
                    if model.inFleet {
                        HStack(spacing: Kit.s8) {
                            lockChip
                            fleetMenu
                        }
                    }
                }
            }
            // What is open behind this page, and the way back to it.
            if !workspace.view.items.isEmpty {
                Button {
                    workspace.shown = true
                } label: {
                    HStack(spacing: Kit.s12) {
                        Lamp(kind: .live)
                        Text(workspace.view.summary).kit(.label).foregroundStyle(Kit.text)
                            .lineLimit(2)
                        Spacer(minLength: Kit.s8)
                        Text(workspace.words.show).kit(.label).foregroundStyle(Kit.text)
                        Image(systemName: "arrow.right")
                            .font(.system(size: Kit.icon, weight: .regular))
                            .foregroundStyle(Kit.muted)
                    }
                }
                .buttonStyle(CardButtonStyle())
            }
            if let problem = model.problem {
                Banner(kind: .danger, text: problem, action: "Close") { model.problem = nil }
            }
            // What the Fleet page says for as long as it is true: no way
            // back, a key that is gone.
            ForEach(
                model.fleetNotices.filter { notice in
                    guard let key = notice.dismissAs else { return true }
                    return !model.dismissedNotices.contains(key)
                },
                id: \.title
            ) { notice in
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
            if model.startupError == nil, model.removal == nil, model.setup == nil {
                listBanners
            }
            if let error = model.startupError {
                EmptyState(title: "Pace Remote Can't Start", text: error, lamp: .failed) {}
            } else if let removal = model.removal {
                RemovedFromFleet(removal: removal) {
                    model.rejoin = true
                    model.leaveFleet()
                } leave: {
                    model.leaveFleet()
                } useCode: {
                    model.start(.useRecoveryCode)
                }
            } else if model.setup != nil, model.sheet?.joins == true {
                // Joining as a guest on a device in no fleet: the sheet is
                // the only thing to read, over neither setup nor the last
                // visit's end.
                Logo(height: 32)
                    .padding(.top, Kit.s24)
            } else if let ended = model.visitEnded, model.setup != nil {
                // A guest's visit is over: what happened, and the way back
                // in while the invite lasts, never the setup of a fleet it
                // never asked for.
                VStack(alignment: .leading, spacing: Kit.s24) {
                    Logo(height: 32)
                        .padding(.top, Kit.s24)
                    VStack(alignment: .leading, spacing: Kit.s8) {
                        Text(ended.words.title).kit(.display).foregroundStyle(Kit.text)
                            .accessibilityAddTraits(.isHeader)
                        sentence(ended.words.detail).kit(.body).foregroundStyle(Kit.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(spacing: Kit.s8) {
                        if ended.words.joinAgain {
                            // Cancel comes back here: the visit's end is
                            // what this device last did.
                            Button("Join Again") { model.start(.joinAsGuest(link: ended.link)) }
                            .kitButton(.primary, fill: true)
                        }
                        Button("Set Up This \(ThisDevice.title)") { model.visitEnded = nil }
                            .kitButton(ended.words.joinAgain ? .secondary : .primary, fill: true)
                    }
                }
            } else if let setup = model.setup {
                // First run: the flow every app draws, with generous top
                // breathing room now that the navigation bar is hidden.
                VStack(alignment: .leading, spacing: Kit.s24) {
                    Logo(height: 32)
                        .padding(.top, Kit.s24)
                    FlowPage(walk: setup)
                    if posture.short(height) {
                        SetupFooter(walk: setup, inPage: true)
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: Kit.s24) { list }
            }
        }
        // A banner that comes or goes eases the page to its new place.
        .animation(Motion.animation(.move), value: model.fleetNotices.map(\.title))
        .animation(Motion.animation(.move), value: model.problem)
    }

    /// What is wrong with this device's place in the fleet, over its list.
    @ViewBuilder private var listBanners: some View {
        if let warning = model.keyWarning {
            FlowBanner(
                tone: warning.expired ? .danger : .warning,
                title: warning.title,
                text: warning.detail,
                action: "Set Up…",
                perform: { model.start(.tailscale) }
            )
        }
        if let offline = model.offline {
            FlowBanner(
                tone: .warning, title: offline.title, text: offline.text,
                action: model.reconnecting ? offline.busyAction : offline.action,
                perform: { if !model.reconnecting { model.reconnect() } }
            )
        }
        if case let .member(_, _, name) = model.fleet {
            if name == nil {
                Banner(
                    kind: .danger,
                    text: "An admin device removed this device from your fleet. Leave the fleet, then join again.",
                    action: "Leave the Fleet…"
                ) { leaving = true }
            }
        }
    }

    @ViewBuilder private var list: some View {
        let q = search.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if case .member = model.fleet {
            VStack(alignment: .leading, spacing: Kit.s12) {
                if totalMembers > 6 || !search.isEmpty {
                    Field(label: "", text: $search, prompt: "Find a computer or device…")
                }
                if !model.groups.isEmpty { groupBar }
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Computers", count: model.hosts.isEmpty ? nil : fleetHosts.count)
                    if model.hosts.isEmpty {
                        let words = emptyFleetWords(manages: model.manages)
                        EmptyState(title: words.title, text: words.text, glyph: .desktop) {
                            if let add = model.fleetMenu?.add, add.enabled {
                                Button {
                                    model.start(add.flow)
                                } label: {
                                    Label(add.label, systemImage: "plus")
                                }
                                .kitButton(.secondary)
                            }
                        }
                    } else if fleetHosts.isEmpty, !q.isEmpty {
                        Text("No computer matches that search.").kit(.small).foregroundStyle(Kit.muted)
                    } else {
                        // A computer added fades in at its place as the cards after
                        // it make room; one removed goes, and they close up.
                        VStack(spacing: Kit.s12) {
                            ForEach(fleetHosts) { host in card(host).transition(Motion.row) }
                        }
                    }
                }
            }
            .animation(Motion.animation(.move), value: fleetHosts.map(\.id))
        }
        // A group holds computers only: with one chosen, as on the desktop,
        // the devices are not shown. Shown to every fleet member (non-admin
        // devices see their fleet's devices too, with disabled management actions).
        if let managed = model.managed, shownGroup == nil {
            // As the desktop's Fleet: the devices that open your computers.
            let devices = managed.members.filter { !$0.computer && (q.isEmpty || $0.name.lowercased().contains(q)) }
            if !devices.isEmpty {
                VStack(alignment: .leading, spacing: Kit.s8) {
                    SectionHeading(title: "Devices", count: devices.count)
                    VStack(spacing: Kit.s12) {
                        ForEach(devices, id: \.name) { m in deviceCard(m).transition(Motion.row) }
                    }
                    .animation(Motion.animation(.move), value: devices.map(\.name))
                }
            }
        }
    }

    /// The computers whose card opens a terminal when tapped, by name: a
    /// server with no desktop, say. Their screen is in the card's menu.
    @AppStorage("card.terminalFirst") private var terminalFirstNames = ""

    private func terminalFirst(_ host: HostEntry) -> Bool {
        terminalFirstNames.split(separator: "\n").contains { $0 == host.name }
    }

    private func setTerminalFirst(_ host: HostEntry, _ on: Bool) {
        var names = Set(terminalFirstNames.split(separator: "\n").map(String.init))
        if on { names.insert(host.name) } else { names.remove(host.name) }
        terminalFirstNames = names.sorted().joined(separator: "\n")
    }

    /// A row of a menu that starts one of the fleet's flows: its label,
    /// and why not under it when it is disabled.
    @ViewBuilder private func entry(_ entry: FlowEntry?, icon: String) -> some View {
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

    private func card(_ host: HostEntry) -> some View {
        let (lamp, word) = model.status(of: host)
        let shell = model.shell(of: host)
        let terminal = shell.why == nil && terminalFirst(host)
        let flows = model.menus[host.name]
        // What needs the computer, while the last check found it offline.
        // A tap on the card still tries: that check can be minutes old.
        let gone = model.offlineWhy(of: host)
        let noShell = shell.why ?? gone
        return HostCard(
            host: host, lamp: lamp, word: word, openable: lamp == .live, opensTerminal: terminal,
            line: model.cardLine(of: host), stacked: type.isAccessibilitySize
        ) {
            if terminal { openTerminal(host) } else { open(host) }
        } menu: {
            // Its address, which the card no longer shows.
            Section(host.addressGuessed ? "\(host.address), guessed" : host.address) {}
            // Why it did not answer, as the check heard it.
            if let why = model.refusal(of: host) {
                Section(why) {}
            }
            // A shell and the files without its screen: for a server, or a
            // computer nobody is signed in to.
            Section {
                if terminal {
                    Button {
                        open(host)
                    } label: {
                        Label("Open Screen", systemImage: "display")
                        if let gone { Text(gone) }
                    }
                    .disabled(gone != nil)
                }
                // Offered until it is open: a session that is open already
                // has the same choices in its Monitors menu.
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
                    openTerminal(host)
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
                    // An iPad: this computer's screen in a window of its
                    // own, beside this one or on another display.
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
            if let flows, lamp != .live { entry(flows.wake, icon: "power") }
            if let flows {
                Section {
                    entry(flows.guest, icon: "person.badge.plus")
                    entry(flows.activity, icon: "list.bullet.rectangle")
                }
            }
            // The rarer rows one level down, so the list stays on a phone's
            // screen: its address, who may use it, its groups and what a tap
            // on its card does.
            Menu {
                if let flows {
                    entry(flows.admin, icon: "shield")
                }
                Button {
                    settingAddress = host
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
                        entry(flows.newGroup, icon: "plus")
                    }
                }
                if shell.why == nil {
                    Section {
                        Toggle(isOn: Binding(get: { terminalFirst(host) }, set: { setTerminalFirst(host, $0) })) {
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
                    entry(flows.rename, icon: "pencil")
                    entry(flows.remove, icon: "trash")
                }
            }
        }
    }

    /// A device of the fleet (no screen to share): what it is, and what
    /// the fleet's flows offer for it.
    private func deviceCard(_ m: FleetMember) -> some View {
        let flows = model.menus[m.name]
        // As the desktop's: every row is there, and one this device may not
        // use says why under it.
        let hasMenu = flows != nil
        // At the accessibility sizes the name has the line, and the badge
        // goes under the words: the name is never cut for the badge.
        let stacked = type.isAccessibilitySize
        return HStack(alignment: stacked ? .top : .center, spacing: Kit.s12) {
            DeviceGlyph(kind: deviceGlyph(m))
            VStack(alignment: .leading, spacing: Kit.s2) {
                Text(unbroken(m.label)).kit(.heading).foregroundStyle(Kit.text)
                    // A long name takes a second line before it shrinks,
                    // and never far: a name smaller than its line reads
                    // as less important. A word never breaks in its middle.
                    .lineLimit(stacked ? 3 : 2)
                    .minimumScaleFactor(0.85)
                    .fixedSize(horizontal: false, vertical: stacked)
                RoleLine(role: m.role, line: deviceWord(m), stacked: stacked)
                if stacked, m.thisDevice {
                    Status(kind: .idle, word: "You're Here", wraps: true).padding(.top, Kit.s4)
                }
            }
            .layoutPriority(1)
            Spacer(minLength: Kit.s8)
            if !stacked, m.thisDevice {
                Status(kind: .idle, word: "You're Here")
            }
            if let flows {
                Menu {
                    entry(flows.admin, icon: "shield")
                    entry(flows.rename, icon: "pencil")
                    entry(flows.remove, icon: "trash")
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: Kit.icon, weight: .medium))
                        .foregroundStyle(Kit.muted)
                        .frame(width: Kit.control, height: Kit.control)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("More for \(m.label)")
                // Its 44-point target reaches past the 40 of the glyph.
                .padding(.vertical, -Kit.s2)
            }
        }
        .padding(.leading, Kit.cardPadding)
        .padding(.trailing, hasMenu ? Kit.s4 : Kit.cardPadding)
        .padding(.vertical, Kit.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusCard))
        .overlay(Kit.continuous(Kit.radiusCard).strokeBorder(Kit.border, lineWidth: Kit.border1))
        .accessibilityElement(children: .contain)
    }

    /// What kind of device it is, as the desktop's card says it.
    private func deviceWord(_ m: FleetMember) -> String {
        switch deviceGlyph(m) {
        case .tablet: return "Tablet"
        case .phone: return "Phone"
        case .server: return "Server"
        default: return "Laptop"
        }
    }

    /// What to draw a device as: what it is for, or by its name as the
    /// desktop guesses (this one by what it is).
    private func deviceGlyph(_ m: FleetMember) -> KitIcon.Name {
        if m.thisDevice { return UIDevice.current.userInterfaceIdiom == .pad ? .tablet : .phone }
        switch namedKind(name: "\(m.label) \(m.name)") {
        case .tablet: return .tablet
        case .phone: return .phone
        case .server: return .server
        default: return .laptop
        }
    }

    // MARK: Groups

    /// The group filter (All Computers, or one group) and, with a group
    /// chosen, Connect All and the group's menu: as the desktop's Fleet
    /// page has them beside its search.
    private var groupBar: some View {
        let choices = [GroupChoice(name: "")] + model.groups.map { GroupChoice(name: $0.name) }
        let shown = shownGroup
        let menu = model.device?.groupMenu(group: shown?.name ?? "")
        return VStack(alignment: .leading, spacing: Kit.s8) {
            HStack(spacing: Kit.s8) {
                Select(
                    options: choices,
                    selection: Binding(
                        get: { GroupChoice(name: shown?.name ?? "") },
                        set: { chosenGroup = $0.name }),
                    name: { $0.name.isEmpty ? (menu?.allComputers ?? "") : $0.name })
                .accessibilityLabel("Group")
                Spacer(minLength: 0)
                if let group = shown, let menu {
                    Button(menu.connectAll) { startConnectAll(group) }
                        .kitButton(.secondary)
                        .disabled(fleetHosts.isEmpty)
                    Menu {
                        entry(menu.rename, icon: "pencil")
                        entry(menu.delete, icon: "trash")
                    } label: {
                        Image(systemName: "ellipsis")
                            .font(.system(size: Kit.icon, weight: .medium))
                            .foregroundStyle(Kit.muted)
                            .frame(width: Kit.control, height: Kit.control)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("More for \(group.name)")
                }
            }
            // Why Connect All is greyed, as the desktop's tooltip says it.
            if shown != nil, let menu, fleetHosts.isEmpty {
                Text(menu.connectAllNone).kit(.small).foregroundStyle(Kit.muted)
            }
        }
    }

    /// What a widget or shortcut asked for. A computer opens at once, as
    /// its card would; Connect All needs to know who is awake, so it waits
    /// for one check.
    private func openQuickLink() async {
        // In the window the link came to (`WindowRoot`), among what that
        // window has open: a computer beside the others, a group side by
        // side on an iPad.
        guard model.frontWindow == nil || model.frontWindow == workspace.id else { return }
        guard let link = quickOpen.waiting else { return }
        quickOpen.waiting = nil
        model.reload()
        switch link.kind {
        case .computer:
            guard let host = model.hosts.first(where: { $0.name == link.name }) else {
                model.problem = quickLinkMissing(link: link)
                return
            }
            open(host)
        case .group:
            guard let group = model.groups.first(where: { $0.name == link.name }) else {
                model.problem = quickLinkMissing(link: link)
                return
            }
            await model.checkHosts()
            startConnectAll(group)
        }
    }

    /// Connect All: the flow says which of the group's computers open and
    /// which are not ready, and asks for the ready ones to be opened.
    private func startConnectAll(_ group: FleetGroup) {
        let hosts = sorted(model.hosts.filter { group.computers.contains($0.name) })
        let ready = hosts.filter { model.rank(of: $0) == 0 && !model.waking.contains($0.name) }
        let notReady = hosts.filter { h in !ready.contains { $0.id == h.id } }
            .map { "\($0.label) (\(model.status(of: $0).1.lowercased()))" }
        model.start(.connectAll(group: group.name, ready: ready.map(\.name), notReady: notReady))
    }

    private func openTerminal(_ host: HostEntry) {
        workspace.showTerminal(member: host.name, port: model.shell(of: host).port)
    }

    private func open(_ host: HostEntry) {
        workspace.open(host)
    }
}

extension HostEntry {
    /// What kind of machine to draw: what it says of itself, and until it
    /// has, a server or a laptop by its name, otherwise a desktop (every
    /// entry here shares its screen).
    var kind: KitIcon.Name {
        switch chassis {
        case "server": return .server
        case "laptop": return .laptop
        default: break
        }
        let named = namedKind(name: "\(label) \(name)")
        if named == .server { return .server }
        // A tower that serves is a desktop to its firmware, so a name that
        // says server stays one; a name never makes a laptop of a desktop.
        if chassis == "desktop" { return .desktop }
        if named == .laptop { return .laptop }
        return .desktop
    }

    /// The line under its name, as the desktop's card has it: its system
    /// and kind ("Linux desktop"), or the kind alone until it said.
    var subtitle: String {
        let word: String
        switch kind {
        case .server: word = "Server"
        case .laptop: word = "Laptop"
        default: word = "Desktop"
        }
        let system: String?
        switch os.lowercased() {
        case "": system = nil
        case "linux": system = "Linux"
        case "windows": system = "Windows"
        case "macos": system = "macOS"
        case "freebsd": system = "FreeBSD"
        default: system = os
        }
        return system.map { "\($0) \(word.lowercased())" } ?? word
    }
}

/// The line under a card's name: its role's badge, where it has one, then
/// `line`, which gives way whole where a narrow card would cut it to a stub
/// (the glyph beside it says what the device is).
private struct RoleLine: View {
    let role: FleetRole
    let line: String
    let stacked: Bool

    var body: some View {
        if roleWords(role: role).badge {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Kit.s8) {
                    RoleBadge(role: role)
                    Text(line).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                }
                RoleBadge(role: role)
            }
        } else {
            Text(line).kit(.small).foregroundStyle(Kit.muted)
                .lineLimit(stacked ? 3 : 1)
                .fixedSize(horizontal: false, vertical: stacked)
        }
    }
}

/// A computer: its glyph, name, what it is and one status; its address and
/// other actions in the menu at its right, level with its name.
private struct HostCard<MenuItems: View>: View {
    let host: HostEntry
    let lamp: LampKind
    let word: String
    /// Ready: the card says it opens, with the arrow. A card that is not
    /// still tries when tapped, and the session says what happened.
    let openable: Bool
    /// A tap opens a terminal on it, not its screen.
    var opensTerminal = false
    /// The line under its name (`AppModel.cardLine`).
    var line = ""
    /// At the accessibility sizes: the status under the name, which keeps
    /// the card's width.
    var stacked = false
    let open: () -> Void
    @ViewBuilder let menu: MenuItems

    var body: some View {
        Button(action: open) {
            HStack(alignment: stacked ? .top : .center, spacing: Kit.s12) {
                DeviceGlyph(kind: host.kind)
                VStack(alignment: .leading, spacing: Kit.s2) {
                    Text(unbroken(host.label)).kit(.heading).foregroundStyle(Kit.text)
                        // A long name takes a second line before it shrinks,
                        // and never far. A word never breaks in its middle.
                        .lineLimit(stacked ? 3 : 2)
                        .minimumScaleFactor(0.85)
                        .fixedSize(horizontal: false, vertical: stacked)
                    RoleLine(role: host.role, line: line, stacked: stacked)
                    if stacked {
                        Status(kind: lamp, word: word, wraps: true).padding(.top, Kit.s4)
                    }
                }
                .layoutPriority(1)
                Spacer(minLength: Kit.s8)
                HStack(spacing: Kit.s8) {
                    if !stacked {
                        Status(kind: lamp, word: word, among: AppModel.statusWords)
                    }
                    // A fixed column, so the lamps line up down the list
                    // whether or not a card opens.
                    Image(systemName: opensTerminal ? "terminal" : "arrow.right")
                        .font(.system(size: Kit.icon, weight: .regular))
                        .foregroundStyle(Kit.muted)
                        .frame(width: Kit.icon)
                        .opacity(openable || opensTerminal ? 1 : 0)
                        .accessibilityHidden(true)
                }
            }
            .padding(.trailing, Kit.control - Kit.s8)
        }
        .buttonStyle(CardButtonStyle())
        // Touch and hold: the same menu, as a phone user expects.
        .contextMenu { menu }
        // Centered on the card, as a row's control is, on the same right
        // line as a device card's.
        .overlay(alignment: .trailing) {
            Menu {
                menu
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: Kit.icon, weight: .medium))
                    .foregroundStyle(Kit.muted)
                    .frame(width: Kit.control, height: Kit.control)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("More for \(host.label)")
            .padding(.trailing, Kit.s4)
        }
        .accessibilityHint(opensTerminal ? "Opens a terminal on \(host.label)" : "Opens \(host.label)")
    }
}

/// First run's step actions at the foot of the Fleet page.
private struct SetupFooter: View {
    @ObservedObject var walk: Walk
    /// Drawn in the page, under the step, rather than pinned at its foot.
    var inPage = false

    var body: some View {
        if inPage {
            VStack(spacing: Kit.s8) {
                ForEach(walk.screen.buttons, id: \.id) { button in
                    FlowButtonView(walk: walk, button: button, fill: true)
                }
            }
        } else {
            FlowFooter(walk: walk, buttons: walk.screen.buttons)
        }
    }
}

/// A choice of the group filter: a group's name, or empty for All
/// Computers.
private struct GroupChoice: Hashable, Identifiable {
    let name: String
    var id: String { name }
}

/// The address a fleet computer is reached at from this device, when the
/// roster has none for it.
private struct SetAddressView: View {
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

/// A device the fleet removed or replaced (brand/README.md, and the
/// desktop app's screen of the same name): what happened and when this
/// device learned of it, that its key opens nothing there now, and the
/// ways on. Joining again is a new pairing, by the code this device shows,
/// which an admin device types or scans.
private struct RemovedFromFleet: View {
    let removal: FleetRemoval
    let joinAgain: () -> Void
    let leave: () -> Void
    let useCode: () -> Void
    @State private var confirmLeave = false

    init(
        removal: FleetRemoval, joinAgain: @escaping () -> Void,
        leave: @escaping () -> Void, useCode: @escaping () -> Void
    ) {
        self.removal = removal
        self.joinAgain = joinAgain
        self.leave = leave
        self.useCode = useCode
    }

    private var what: String {
        let fleet = "`\(groupedFleetId(id: removal.fleetId))`"
        let when = removal.learned.map { secs -> String in
            let date = Date(timeIntervalSince1970: TimeInterval(secs))
            // The kit's one clock: "Nov 19, 14:02", 24-hour everywhere.
            return " on \(date.formatted(.dateTime.month(.abbreviated).day())), \(clock(date, seconds: false))"
        } ?? ""
        if removal.takenOverAs != nil {
            let who = removal.name ?? "This \(ThisDevice.word)"
            return "\(who) was left out of fleet \(fleet) when it was taken over with its recovery code. This \(ThisDevice.word) learned of it\(when)."
        }
        switch (removal.name, removal.replaced) {
        case let (name?, true):
            return "Another device took \(name)'s place in fleet \(fleet). This device learned of it\(when)."
        case let (name?, false):
            return "\(name) was removed from fleet \(fleet) by an admin device. This device learned of it\(when)."
        default:
            return "This device was removed from fleet \(fleet) by an admin device, and learned of it\(when)."
        }
    }

    /// Who could have done it, by what this device checked: a take-over
    /// only the recovery code makes, or a removal any root key signs.
    private var wasntYou: String {
        if removal.takenOverAs == nil {
            return "Only a device with the fleet key can remove one. If none of yours did, someone else has that key. With the recovery code, this \(ThisDevice.word) takes the fleet back with a new key, and the old one stops working."
        }
        if removal.newCode {
            return "Only the recovery code takes over a fleet, so whoever did has it, and made a new one. The code you have no longer works. Start a new fleet."
        }
        return "Only the recovery code takes over a fleet, so whoever did has it. Yours still works: this \(ThisDevice.word) takes the fleet back as an admin device, with a new key."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s24) {
            sentence(what).kit(.body).foregroundStyle(Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
            Card {
                VStack(alignment: .leading, spacing: Kit.s8) {
                    Status(kind: .failed, word: "Not in Your Fleet")
                    Text("Its key no longer works in that fleet.")
                        .kit(.body).foregroundStyle(Kit.text)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(removal.takenOverAs != nil
                        ? "Removed using your recovery code. This device can no longer connect to that fleet."
                        : "Removed by an admin device. This device can no longer connect to that fleet.")
                        .kit(.small).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            // A removal the owner did not make: the fleet's root key is in
            // other hands, and the recovery code outranks it.
            VStack(alignment: .leading, spacing: Kit.s12) {
                Text("If It Wasn't You").kit(.heading).foregroundStyle(Kit.text)
                    .accessibilityAddTraits(.isHeader)
                Text(wasntYou)
                    .kit(.body).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                if !removal.newCode {
                    Button("Use Recovery Code…", action: useCode).kitButton(.secondary, fill: true)
                }
            }
            VStack(alignment: .leading, spacing: Kit.s12) {
                Text("Coming Back").kit(.heading).foregroundStyle(Kit.text)
                    .accessibilityAddTraits(.isHeader)
                Text("It needs a new code: this \(ThisDevice.word) shows one, and an admin device adds it again.")
                    .kit(.body).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Button("Join Again", action: joinAgain).kitButton(.primary, fill: true)
                Text("Forgets the old fleet here first, then shows the ways to join.")
                    .kit(.small).foregroundStyle(Kit.muted)
                Button("Leave the Fleet…") { confirmLeave = true }
                    .kitButton(.secondary, fill: true, destructive: true)
                    .confirmationDialog("Leave the Fleet?", isPresented: $confirmLeave, titleVisibility: .visible) {
                        Button("Leave the Fleet", role: .destructive, action: leave)
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text("This device forgets the fleet and its computers.")
                    }
                    .padding(.top, Kit.s8)
                Text("Forgets the fleet on this device, to join another later.")
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

private struct FleetIdSheetItem: Identifiable {
    let id: String
}

import Combine
import SwiftUI
import UIKit

/// What one window has open: several computers' screens, terminals and
/// files in one set, as the desktop app has them.
///
/// The Rust core keeps the set (`pace_client::open`): the order, which
/// one is in front, side by side or one at a time, the side panel, and
/// where keys go. This holds the live things by the ids the set gives
/// them (a session, a terminal's tab, a file list) and does what the
/// set's rules say: keys, the clipboard, sound and controllers follow the
/// screen in front, a screen nothing shows decodes nothing, and the one
/// in front goes to a display plugged into the device.
@MainActor
final class Workspace: ObservableObject {
    let id = UUID()
    let app: AppModel
    let words = openWords()
    private let set = OpenSet()
    /// The set as it stands, for drawing.
    @Published private(set) var view: OpenView
    /// The computer in front and what is open on it.
    @Published private(set) var strip: Strip?
    /// What is open is in front: over the pages on a phone, in the page's
    /// place beside a tablet's sidebar. Off, it stays open behind the pages,
    /// and Home's lead card is the way back.
    @Published var shown = false {
        didSet { if shown != oldValue { sayInView() } }
    }
    /// The page behind them, or in front while nothing is shown.
    @Published var page = Place.home
    /// What each open screen's session is doing; one that ended is not here.
    @Published private(set) var sessions: [UInt64: SessionNow] = [:]
    /// The palette is up (a tablet).
    @Published var finding = false
    /// The switcher's sheet is up.
    @Published var switching = false
    /// Running Terminals is up, for these computers.
    @Published var keptFor: KeptTarget?
    /// Rename was chosen for this terminal.
    @Published var renaming: UInt64?
    /// The name being typed for it.
    @Published var renameText = ""
    /// Set Address was chosen for this computer.
    @Published var settingAddress: HostEntry?
    /// Why the last rename did not take.
    @Published var renameProblem: String?
    /// The terminals with Find open.
    @Published var searching: Set<UInt64> = []
    private var restoredOpen = false
    /// Close and End Shell was chosen for this terminal: asked first.
    @Published var ending: UInt64?
    private(set) var screens: [UInt64: SessionModel] = [:]
    private(set) var terminals: [UInt64: TerminalTab] = [:]
    private(set) var files: [UInt64: FilesModel] = [:]
    /// The window has room for screens side by side and the side panel,
    /// and so shows the strip of tabs over everything open.
    private(set) var room = false
    /// A computer's picture is in front, whose room is dark in both themes.
    var pictureInFront: Bool { shown && !view.grid && view.items.contains { $0.front && $0.kind == .screen } }
    private var watching: Set<AnyCancellable> = []
    /// What says how each session is doing.
    private var following: [UInt64: AnyCancellable] = [:]

    init(app: AppModel) {
        self.app = app
        view = set.view()
        app.register(self)
        // A display plugged in or taken away, or the choice to use it.
        let external = ExternalDisplay.shared
        external.$connected.combineLatest(external.$wanted)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.refresh() }
            .store(in: &watching)
        TerminalStore.shared.named
            .receive(on: DispatchQueue.main)
            .sink { [weak self] in self?.refresh() }
            .store(in: &watching)
    }

    // MARK: The Computers

    /// How each computer stands, for the core's pages.
    var now: [DeviceNow] {
        let front = shown ? view.items.first { $0.front }?.computer : nil
        let open = Set(view.items.map(\.computer))
        return app.hosts.map { host in
            let screen = view.items.first { $0.kind == .screen && $0.computer == host.name }
            return DeviceNow(
                name: host.name, session: screen.flatMap { sessions[$0.id] }, open: open.contains(host.name),
                front: front == host.name, check: app.checks[host.address], checking: app.checking,
                waking: app.waking.contains(host.name), terminalFirst: app.terminalFirst.contains(host.name))
        }
    }

    /// The fleet's computers as the sidebar lists them. A computer this
    /// device visits as a guest is in no fleet of its own, and follows them.
    var computers: SidebarList {
        var list = sidebarList(devices: app.devices, now: now, groups: app.groups.map(\.name), tries: true)
        let visits = visits
        if !visits.isEmpty { list.sections.append(SidebarSection(title: "As a Guest", rows: visits)) }
        return list
    }

    /// The computers this device visits as a guest.
    var visits: [SidebarRow] {
        let known = Set(app.devices.map(\.name))
        var visits: [SidebarRow] = []
        for item in view.items where !known.contains(item.computer) && !visits.contains(where: { $0.name == item.computer }) {
            let live = sessions[item.id] == .live
            visits.append(
                SidebarRow(
                    name: item.computer, label: item.shown, kind: .desktop, picture: nil, lamp: live ? .live : .warning,
                    working: sessions[item.id] == .connecting || sessions[item.id] == .reconnecting,
                    status: live ? "Open Now" : "Not Live", open: true, front: shown && item.front, press: .show,
                    spoken: "\(item.shown), open as a guest"))
        }
        return visits
    }

    /// The fleet's computers with no screen open here, for the switcher.
    var others: [SidebarRow] {
        let open = Set(view.items.filter { $0.kind == .screen }.map(\.computer))
        return computers.sections.flatMap(\.rows).filter { !open.contains($0.name) }
    }

    /// Opens one of `others`: its screen, though a terminal or its files are
    /// open already.
    func openOther(_ row: SidebarRow) {
        perform(row.press == .show ? .openScreen : row.press, on: row.name)
    }

    /// Does what the core says a press on a computer does.
    func perform(_ act: CardAct, on computer: String) {
        let host = app.hosts.first { $0.name == computer }
        switch act {
        case .openScreen: if let host { open(host) }
        case .show: showComputer(computer)
        case let .openTerminal(port): showTerminal(member: computer, port: port)
        case let .browseFiles(port): openFiles(member: computer, port: port)
        case .wake: app.start(.wake(computer: computer))
        case let .explain(title, text): app.explain = AppModel.Explanation(title: title, text: text)
        case .nothing: break
        }
    }

    /// Goes to a computer: what was last in front of its own, alone.
    func showComputer(_ computer: String) {
        if view.grid { set.setGrid(on: false) }
        guard set.showComputer(computer: computer) != nil else { return }
        present()
    }

    /// Every open screen beside the others.
    func showSideBySide() {
        if view.items.first(where: { $0.front })?.kind != .screen,
            let screen = view.items.last(where: { $0.kind == .screen })
        {
            set.show(id: screen.id)
        }
        set.setGrid(on: true)
        present()
    }

    /// A page of the app, with what is open kept behind it.
    func go(_ place: Place) {
        page = place
        shown = false
    }

    /// Tells each session whether its picture is on the screen.
    private func sayInView() {
        for (id, model) in screens { model.inView = shown && (view.grid || view.front == id) }
    }

    /// Takes the picture of each screen in view, as the app goes away.
    func keepPictures() {
        for model in screens.values where model.inView { model.keepPicture(.leaving) }
    }

    // MARK: Opening

    /// Opens a computer's screen, or shows it when it is open; one whose
    /// session ended starts again.
    func open(_ host: HostEntry) {
        let opened = set.open(kind: .screen, computer: host.name)
        started(opened, host)
        present()
    }

    /// Whether this window has that computer's screen open, and live.
    func hasScreen(of computer: String) -> Bool {
        guard let id = set.find(kind: .screen, computer: computer) else { return false }
        return screens[id].map { !$0.ended } ?? false
    }

    /// Opens a computer with this device as a second screen beside its
    /// own, for someone sitting at it.
    func openSecondScreen(_ host: HostEntry) {
        let opened = set.open(kind: .screen, computer: host.name)
        started(opened, host, secondScreen: true)
        present()
    }

    /// Open All: a group's computers, side by side where there is
    /// room, else the first with the others behind it.
    func openAll(_ hosts: [HostEntry]) {
        let opened = set.openAll(computers: hosts.map(\.name))
        for (one, host) in zip(opened, hosts) { started(one, host) }
        present()
    }

    /// Opens a computer this device was let in to as a guest: a screen
    /// like any other, of a computer in no fleet of this device's.
    func openGuest(computer: String, link: String, name: String) {
        // Not to be taken for a computer of the fleet with the same name.
        let shown = "\(computer) (Guest)"
        // Shown as the computer's own name; the Session Bar's Guest chip
        // says whose it is.
        let host = HostEntry(
            name: shown, label: computer, address: "guest:\(computer)", addressGuessed: false, os: "",
            chassis: "", groups: [], role: .standard)
        set.name(computer: shown, shown: computer)
        let opened = set.open(kind: .screen, computer: shown)
        started(opened, host, guest: GuestTicket(computer: computer, link: link, name: name))
        present()
    }

    private func started(
        _ opened: Opened, _ host: HostEntry, guest: GuestTicket? = nil, secondScreen: Bool = false
    ) {
        guard let device = app.device else { return }
        if !opened.opened {
            // Open, it is shown as it is. Over, it opens again as asked
            // now: a second screen, or the computer's own monitors.
            if let model = screens[opened.id], model.ended {
                model.useAsSecondScreen(secondScreen)
                model.retry()
            }
            return
        }
        let id = opened.id
        let model = SessionModel(device: device, host: host, app: app)
        model.guest = guest
        model.useAsSecondScreen(secondScreen)
        model.onTouched = { [weak self] in self?.touched(id) }
        model.onEdgeSwipe = { [weak self] way in self?.step(way) }
        screens[id] = model
        following[id] = model.$phase.combineLatest(model.$noPicture, model.$quiet)
            .map { phase, noPicture, quiet -> SessionNow? in
                switch phase {
                case .connecting: return .connecting
                case .reconnecting: return .reconnecting
                case .connected: return noPicture != nil ? .noPicture : (quiet != nil ? .reconnecting : .live)
                case .ended: return nil
                }
            }
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] now in self?.sessions[id] = now }
        model.start()
    }

    /// A terminal on `member`: the one open there, or a new one.
    func showTerminal(member: String, port: UInt16) {
        restoreTerminals()
        if let id = set.find(kind: .terminal, computer: member) {
            show(id)
            present()
        } else {
            openTerminal(member: member, port: port)
        }
    }

    /// A new terminal on `member`: a new shell, the kept shell `attach`
    /// (shown, when this window has it open), or a new shell in `dir`.
    func openTerminal(member: String, port: UInt16, attach: String? = nil, dir: String? = nil) {
        guard let device = app.device else { return }
        restoreTerminals()
        if let attach, let here = terminals.first(where: { $0.value.member == member && $0.value.kept == attach }) {
            show(here.key)
            present()
            return
        }
        let tab = TerminalStore.shared.open(device: device, member: member, sshPort: port, attach: attach, dir: dir)
        let opened = set.open(kind: .terminal, computer: member)
        terminals[opened.id] = tab
        present()
    }

    /// The terminal tabs open when the app last closed: back in the first
    /// window, behind the pages, as soon as there is a device.
    private func restoreTerminals() {
        guard let device = app.device else { return }
        for tab in TerminalStore.shared.restore(device: device) {
            let opened = set.openBehind(kind: .terminal, computer: tab.member)
            terminals[opened.id] = tab
        }
    }

    /// What was open when the app last closed comes back: its terminals,
    /// and its file lists at the folders they showed. Once, for the first
    /// window that has a device, without covering the page it opens on.
    func restoreOpen() {
        guard !restoredOpen, let device = app.device else { return }
        restoredOpen = true
        restoreTerminals()
        if !Self.filesRestored {
            Self.filesRestored = true
            let saved = UserDefaults.standard.array(forKey: Self.savedFiles) as? [[String: Any]] ?? []
            // Only what this fleet still has.
            let known = Set(device.hostEntries().map(\.name))
            for entry in saved {
                guard let member = entry["member"] as? String, known.contains(member) else { continue }
                let port = UInt16(entry["port"] as? Int ?? 0)
                let opened = set.openBehind(kind: .files, computer: member)
                guard opened.opened else { continue }
                let model = FilesModel(device: device, member: member, port: port)
                model.stack = entry["stack"] as? [String] ?? []
                files[opened.id] = model
                remember(model)
            }
        }
        refresh()
    }

    private static let savedFiles = "files.tabs"
    private static var filesRestored = false

    /// Keeps the file lists open now, to come back at the next launch.
    func saveFiles() {
        guard restoredOpen else { return }
        let list = view.items.compactMap { item -> [String: Any]? in
            guard item.kind == .files, let model = files[item.id] else { return nil }
            return ["member": model.member, "port": Int(model.port), "stack": model.stack]
        }
        UserDefaults.standard.set(list, forKey: Self.savedFiles)
    }

    func openFiles(member: String, port: UInt16) {
        guard let device = app.device else { return }
        let opened = set.open(kind: .files, computer: member)
        if opened.opened {
            let model = FilesModel(device: device, member: member, port: port)
            files[opened.id] = model
            remember(model)
        }
        present()
    }

    /// Keeps a file list's folder for the next launch as it moves.
    private func remember(_ model: FilesModel) {
        model.$stack
            .dropFirst()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.saveFiles() }
            .store(in: &watching)
    }

    /// Running Terminals for every computer this device can reach by SSH.
    func keptEverywhere() {
        let computers = app.hosts
            .filter { app.shell(of: $0).why == nil }
            .map { KeptTarget.Computer(member: $0.name, port: app.shell(of: $0).port) }
        if !computers.isEmpty { keptFor = KeptTarget(computers) }
    }

    /// Running Terminals for one computer.
    func kept(on member: String) {
        let port = app.hosts.first { $0.name == member }.map { app.shell(of: $0).port } ?? 0
        keptFor = KeptTarget([.init(member: member, port: port)])
    }

    /// Rename on a terminal's menu: asks for the name.
    func startRename(_ id: UInt64) {
        guard let tab = terminals[id], tab.kept != nil else { return }
        renameText = tab.givenName ?? ""
        renameProblem = nil
        renaming = id
    }

    /// Calls the terminal's shell by the name typed.
    func finishRename() {
        guard let id = renaming, let tab = terminals[id] else { return }
        let name = renameText
        renaming = nil
        Task {
            renameProblem = await tab.rename(name)
            refresh()
        }
    }

    private func present() {
        refresh()
        if !view.items.isEmpty { shown = true }
        // Something new in front, though what was open was shown already.
        sayInView()
    }

    // MARK: Changing What Shows

    func show(_ id: UInt64) {
        set.show(id: id)
        refresh()
    }

    func showAlone(_ id: UInt64) {
        set.showAlone(id: id)
        refresh()
    }

    /// The open thing after this one (1) or before it (-1).
    func step(_ by: Int) {
        _ = set.step(by: Int32(by))
        refresh()
    }

    /// A finger came down on this screen: among several side by side it
    /// has the keys now.
    private func touched(_ id: UInt64) {
        app.windowTouched(self.id)
        guard view.front != id else { return }
        show(id)
    }

    func toggleGrid() {
        set.setGrid(on: !view.grid)
        refresh()
    }

    func setPanel(_ panel: PanelKind?) {
        set.setPanel(panel: panel)
        refresh()
    }

    /// Full screen for the screen in front, on a window with room: the
    /// strip, the side panel and the system's bars go. Going in says how
    /// to come back, once on this device, and offers a screen this size
    /// once for each computer.
    func setFullScreen(_ on: Bool) {
        set.setFullScreen(on: on)
        refresh()
        guard on, view.fullScreen, let id = view.keysTo, let model = screens[id] else { return }
        let key = "fullScreen.hintSaid"
        let hint = UserDefaults.standard.bool(forKey: key) ? nil : words.fullScreenHint
        UserDefaults.standard.set(true, forKey: key)
        model.wentFullScreen(hint: hint) { [weak self] in self?.view.fullScreen == true }
    }

    /// Whether the window has room for screens side by side and the side
    /// panel: said by the view that lays it out.
    func setRoom(_ room: Bool) {
        guard room != self.room else { return }
        self.room = room
        set.setRoom(room: room)
        refresh()
    }

    /// Closes one: a screen disconnects, a terminal's shell keeps running
    /// unless `endShell`, a file list lets go of its connection.
    func close(_ id: UInt64, endShell: Bool = false) {
        if let model = screens.removeValue(forKey: id) {
            following[id] = nil
            sessions[id] = nil
            let (ended, said) = model.endedHow
            model.leave()
            // A guest's visit is over: the page says why, with Join Again
            // while the invite still works; on a device with a fleet of its
            // own, a notice.
            if let guest = model.guest {
                if app.setup != nil {
                    app.visitEnded = (
                        guestVisitEnded(link: guest.link, computer: guest.computer, ended: ended, said: said),
                        guest.link
                    )
                } else {
                    app.notices.show(guestVisitNotice(link: guest.link, computer: guest.computer, ended: ended, said: said))
                }
            }
        }
        if let tab = terminals.removeValue(forKey: id) {
            let session = tab.session
            TerminalStore.shared.close(tab)
            if endShell { Task.detached { try? session?.endShell() } }
        }
        if let model = files.removeValue(forKey: id) {
            model.close()
        }
        set.close(id: id)
        refresh()
        app.reload()
    }

    /// Closes `computer`'s screen here, when it is open: it is moving to
    /// a window of its own.
    func closeScreen(of computer: String) {
        if let id = set.find(kind: .screen, computer: computer) { close(id) }
    }

    /// A kept shell was ended from Running Terminals: its tab here goes.
    func forget(_ tab: TerminalTab) {
        guard let id = terminals.first(where: { $0.value === tab })?.key else { return }
        terminals.removeValue(forKey: id)
        set.close(id: id)
        refresh()
    }

    /// The id of a screen's item.
    func item(of model: SessionModel) -> UInt64? {
        screens.first { $0.value === model }?.key
    }

    /// The computer whose screen is in front, when a screen is.
    var frontComputer: String? {
        view.items.first { $0.front && $0.kind == .screen }?.computer
    }

    // MARK: The Side Panel

    /// The terminal the side panel shows for `computer`.
    func panelTerminal(_ computer: String) -> TerminalTab? {
        set.find(kind: .terminal, computer: computer).flatMap { terminals[$0] }
    }

    /// The file list the side panel shows for `computer`.
    func panelFiles(_ computer: String) -> FilesModel? {
        set.find(kind: .files, computer: computer).flatMap { files[$0] }
    }

    /// The side panel shows a terminal or the files of the computer in
    /// front: opened behind its screen when none is open there yet, and
    /// then a tab of its own in the strip too.
    private func fillPanel() {
        guard let panel = view.panel, let computer = frontComputer, let device = app.device,
            let host = app.hosts.first(where: { $0.name == computer })
        else { return }
        let port = app.shell(of: host).port
        switch panel {
        case .terminal:
            guard set.find(kind: .terminal, computer: computer) == nil else { return }
            restoreTerminals()
            guard set.find(kind: .terminal, computer: computer) == nil else { break }
            let tab = TerminalStore.shared.open(device: device, member: computer, sshPort: port)
            terminals[set.openBehind(kind: .terminal, computer: computer).id] = tab
        case .files:
            guard set.find(kind: .files, computer: computer) == nil else { return }
            let model = FilesModel(device: device, member: computer, port: port)
            files[set.openBehind(kind: .files, computer: computer).id] = model
            remember(model)
        }
        view = set.view()
        strip = set.strip()
    }

    // MARK: The Rules

    /// Reads the set again and has every open thing follow it.
    func refresh() {
        // Tabs read as the name the person gave each computer.
        for host in app.hosts { set.name(computer: host.name, shown: host.label) }
        // A shell a person named is called that on its tab.
        for item in set.view().items where item.kind == .terminal {
            if let given = terminals[item.id]?.givenName { set.retitle(id: item.id, title: given) }
        }
        view = set.view()
        strip = set.strip()
        fillPanel()
        saveFiles()
        for item in view.items where item.kind == .terminal {
            if let tab = terminals[item.id], tab.title != item.title { tab.title = item.title }
        }
        // Among several windows, the one last touched has the keys.
        let frontWindow = app.frontWindow == nil || app.frontWindow == id
        for (id, model) in screens {
            model.isShown = view.grid || view.front == id
            model.isFront = frontWindow && view.keysTo == id
            // A phone, where one thing shows at a time: a swipe in from
            // an edge goes to the next.
            model.edgeSwipes = !room && view.items.count > 1
        }
        sayInView()
        // The screen in front goes to a display plugged into the device,
        // unless they are side by side.
        let external = ExternalDisplay.shared
        let target =
            frontWindow && external.connected && external.wanted && !view.grid
            ? view.keysTo.flatMap { screens[$0] } : nil
        for model in screens.values where model !== target && model.projected { model.project(false) }
        if let target, !target.projected { target.project(true) }
        if view.items.isEmpty { shown = false }
    }
}

// MARK: The Open Things, Drawn

/// What is open: the strip of the computer in front, then the thing in
/// front, every screen side by side, or a screen with its side panel.
///
/// Beside a tablet's sidebar (`beside`) it takes the page's place, its strip
/// on the window's ground. A phone shows one thing at a time over its pages:
/// a computer's screen there is the whole screen, with the Session Bar folded
/// over it; its switcher and a swipe in from an edge reach the others.
struct WorkspaceView: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel
    /// The sidebar or the rail stands beside it.
    var beside = false
    @EnvironmentObject private var posture: Posture

    private var front: OpenItem? { workspace.view.items.first { $0.front } }
    private let renaming = terminalWords(host: "")

    var body: some View {
        GeometryReader { geo in
            // Room for two pictures, or a picture and a panel, each
            // wide enough to use: a tablet, or a folding iPhone opened
            // out; never a phone held sideways, which is wide but short,
            // or a fold stood up like a laptop, whose screen in front
            // takes the half above the crease (`workspace_room`).
            let room = beside
                || workspaceRoom(width: Double(geo.size.width), height: Double(geo.size.height), fold: posture.fold)
            // A screen in front has the whole display on a phone, and on
            // a tablet in full screen.
            let strip = (room && !workspace.view.fullScreen) || front?.kind != .screen
            VStack(spacing: 0) {
                if strip {
                    StripView(workspace: workspace, app: app, room: room, beside: beside)
                }
                content(room: room, width: geo.size.width)
                    .background {
                        // The sheet runs out under a phone's round corners
                        // and camera, held sideways.
                        if strip { sheet.ignoresSafeArea(edges: [.horizontal, .bottom]) }
                    }
                    .modifier(SheetCorner(on: beside && strip))
            }
            .background((strip ? Kit.ground : Kit.pictureGround).ignoresSafeArea())
            .animation(Motion.animation(.move), value: workspace.view.fullScreen)
            .onChange(of: room, initial: true) { _, room in workspace.setRoom(room) }
            .statusBarHidden(!strip)
            .persistentSystemOverlays(strip ? .automatic : .hidden)
            // A screen in front has every edge: a drag of the Session
            // Bar's pill near the bottom edge moves the pill, and a finger
            // steering the pointer near any edge reaches the picture at
            // once, where iOS would otherwise hold it back to see whether
            // it opens Notification Center or Control Center. Those, and
            // going home, take a second swipe.
            .defersSystemGestures(on: strip ? [] : .all)
        }
        // What the app says (a guest asking to come in, a visit that ended)
        // reaches a person in a session too, not only on the Fleet page.
        .overlay(alignment: .top) {
            if !beside {
                NoticeStack(board: app.notices) { app.start($0.flow) }
                    .overPicture(workspace.pictureInFront && (!workspace.room || workspace.view.fullScreen))
            }
        }
        .sheet(isPresented: $workspace.switching) {
            SwitcherSheet(workspace: workspace, app: app).kitSheet()
        }
        // A flow started from an open screen (Guests, in its bar) shows
        // over it.
        .sheet(item: beside ? .constant(nil) : app.sheet(in: workspace.id)) { walk in FlowSheet(walk: walk).kitSheet().environmentObject(posture) }
        .sheet(item: $workspace.keptFor) { target in
            if let device = app.device {
                KeptShellsView(
                    device: device, target: target,
                    attach: { computer, name in
                        workspace.keptFor = nil
                        workspace.openTerminal(member: computer.member, port: computer.port, attach: name)
                    },
                    ended: { workspace.forget($0) }
                )
                .kitSheet()
            }
        }
        .alert(
            renaming.renameShell,
            isPresented: Binding(get: { workspace.renaming != nil }, set: { if !$0 { workspace.renaming = nil } })
        ) {
            TextField(renaming.name, text: $workspace.renameText)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            Button(renaming.renameButton) { workspace.finishRename() }
            Button("Cancel", role: .cancel) { workspace.renaming = nil }
        } message: {
            Text(renaming.renameHint)
        }
        .alert(
            renaming.renameFailed,
            isPresented: Binding(get: { workspace.renameProblem != nil }, set: { if !$0 { workspace.renameProblem = nil } })
        ) {
            Button("Close", role: .cancel) { workspace.renameProblem = nil }
        } message: {
            Text(workspace.renameProblem ?? "")
        }
        .confirmationDialog(
            endingTitle, isPresented: Binding(get: { workspace.ending != nil }, set: { if !$0 { workspace.ending = nil } }),
            titleVisibility: .visible
        ) {
            Button("End Terminal", role: .destructive) {
                if let id = workspace.ending { workspace.close(id, endShell: true) }
                workspace.ending = nil
            }
            Button("Cancel", role: .cancel) { workspace.ending = nil }
        } message: {
            Text("Whatever runs in it stops. Closing the tab instead leaves it running there.")
        }
    }

    /// The ground of what is in front, under the strip.
    private var sheet: Color {
        switch front?.kind {
        case .terminal: return Kit.terminalGround
        case .screen: return Kit.pictureGround
        default: return Kit.background
        }
    }

    private var endingTitle: String {
        guard let id = workspace.ending, let tab = workspace.terminals[id] else { return "" }
        return "End the Terminal on \(tab.member)?"
    }

    @ViewBuilder private func content(room: Bool, width: CGFloat) -> some View {
        if workspace.view.grid {
            ScreenGrid(workspace: workspace, app: app)
        } else if let item = front {
            switch item.kind {
            case .screen:
                if let model = workspace.screens[item.id] {
                    HStack(spacing: 0) {
                        SessionScreen(model: model, workspace: workspace, app: app, item: item.id)
                            .id(item.id)
                        if let panel = workspace.view.panel {
                            Rectangle().fill(Kit.border).frame(width: Kit.border1)
                            SidePanel(workspace: workspace, computer: item.computer, kind: panel)
                                .frame(width: min(440, max(320, width * 0.36)))
                                .background(Kit.background)
                        }
                    }
                }
            case .terminal:
                if let tab = workspace.terminals[item.id] {
                    TerminalPane(tab: tab, finding: Binding(
                        get: { workspace.searching.contains(front?.id ?? 0) },
                        set: { if !$0, let id = front?.id { workspace.searching.remove(id) } }
                    ), close: { workspace.close(item.id) },
                    hostOS: app.hosts.first { $0.name == tab.member }?.os ?? "").id(tab.id)
                }
            case .files:
                if let model = workspace.files[item.id] {
                    FilesScreen(model: model, terminal: { path in
                        workspace.openTerminal(member: model.member, port: model.port, dir: path)
                    }) { workspace.close(item.id) }
                    .id(item.id)
                }
            }
        } else {
            Color.clear
        }
    }
}

/// What the tabs' scroll cuts (brand/README.md, "Tab Strip"): a fade on
/// each cut edge, and All Tabs while any is out of sight.
fileprivate struct StripCut: Equatable {
    var leading = false
    var trailing = false
    var content: CGFloat = 0
    var over: Bool { leading || trailing }
}

/// Follows the strip's scroll where the system says how it stands (iOS
/// 18 and later); before that the strip scrolls as it did, without the
/// fades and All Tabs.
fileprivate struct WatchCut: ViewModifier {
    @Binding var cut: StripCut

    func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.onScrollGeometryChange(for: StripCut.self) { geo in
                StripCut(
                    leading: geo.contentOffset.x > 0.5,
                    trailing: geo.contentOffset.x + geo.containerSize.width < geo.contentSize.width - 0.5,
                    content: geo.contentSize.width)
            } action: { _, now in
                cut = now
            }
        } else {
            content
        }
    }
}

/// The page's 16 corner where it meets the sidebar.
struct SheetCorner: ViewModifier {
    let on: Bool

    func body(content: Content) -> some View {
        if on {
            // The sheet runs to the window's foot, under the home indicator.
            content.mask {
                UnevenRoundedRectangle(topLeadingRadius: Kit.radiusPage, style: .continuous)
                    .ignoresSafeArea(edges: [.bottom, .trailing])
            }
        } else {
            content
        }
    }
}

/// The strip (brand/README.md, "Strip"): the name of the computer in front,
/// then a tab for each thing open on it, then the plus, on the window's
/// ground. At its right, how its screen shows, the side panel, and the front
/// tab's own menu. On a phone, with no sidebar beside it, its first button
/// brings the pages back, the name opens everything that is open, and tabs
/// that do not all fit in words fold to their icons, all but the one in front.
private struct StripView: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel
    let room: Bool
    /// The sidebar or the rail beside it brings the pages back.
    let beside: Bool
    @ObservedObject private var external = ExternalDisplay.shared
    @Environment(\.supportsMultipleWindows) private var windows
    @Environment(\.openWindow) private var openWindow
    @Namespace private var chosen

    private var front: OpenItem? { workspace.view.items.first { $0.front } }

    @State private var cut = StripCut()
    /// On a phone: the room there is for the tabs, and how wide the one in
    /// front is.
    @State private var tabsRoom: CGFloat = 0
    @State private var frontWide: CGFloat = 0
    /// How wide the tabs were in words, once they stood so: a lamp or a chip
    /// that came to one adds to what its words take.
    @State private var stood: (tabs: [String], wide: CGFloat) = ([], 0)
    @Environment(\.dynamicTypeSize) private var type

    private static let largest = DynamicTypeSize.xxxLarge

    var body: some View {
        HStack(spacing: 0) {
            if !beside {
                Button {
                    workspace.shown = false
                } label: {
                    Image(systemName: "house")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel(workspace.words.showFleet)
            }
            if let strip = workspace.strip {
                if beside {
                    Text(unbroken(strip.shown)).kit(.name).foregroundStyle(Kit.text)
                        .lineLimit(1)
                        .padding(.leading, Tokens.Strip.nameLeft)
                        .padding(.trailing, Tokens.Strip.nameRight)
                        .layoutPriority(1)
                        .accessibilityAddTraits(.isHeader)
                    tabs(strip, fold: nil)
                        // While the tabs fit, the plus sits right after the
                        // last; once they fill the row it stays at its end,
                        // never scrolled away.
                        .frame(maxWidth: cut.over || cut.content == 0 ? .infinity : cut.content)
                    plus
                    if cut.over { allTabs }
                } else {
                    name(strip)
                    let fold = fold(strip)
                    HStack(spacing: 0) {
                        tabs(strip, fold: fold)
                            .frame(maxWidth: fold?.width ?? (cut.content == 0 ? .infinity : cut.content))
                        plus
                        Spacer(minLength: 0)
                    }
                    .frame(maxWidth: .infinity)
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { tabsRoom = $0 - Kit.control }
                    .onChange(of: cut.content) { _, wide in
                        if fold == nil { stood = (Self.named(strip), wide) }
                    }
                }
            }
            if beside { Spacer(minLength: 0) }
            trailing
        }
        .padding(.horizontal, beside ? Kit.s4 : Kit.s8)
        .frame(height: Tokens.Size.titleRow)
        .dynamicTypeSize(...Self.largest)
    }

    /// The computer in front, on a phone: a press opens everything that is
    /// open, and the fleet's other computers.
    private func name(_ strip: Strip) -> some View {
        Button { workspace.switching = true } label: {
            AtMost(width: 132) {
                Text(unbroken(strip.shown)).kit(.name).foregroundStyle(Kit.text).lineLimit(1)
            }
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, Kit.s4)
            .frame(minHeight: Kit.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        .accessibilityLabel(strip.shown)
        .accessibilityHint(workspace.words.open)
        .accessibilityAddTraits(.isHeader)
    }

    /// How a phone's tabs stand while they do not all fit in words: the one in
    /// front whole and as many icons beside it as fit whole, so the row ends
    /// between two tabs.
    private struct Fold: Equatable {
        /// The row's width; nil until the front tab was measured.
        var width: CGFloat?
        /// Where each tab starts.
        var starts: [CGFloat] = []
    }

    private static func named(_ strip: Strip) -> [String] { strip.tabs.map { "\($0.id) \($0.label) \($0.front)" } }

    private func fold(_ strip: Strip) -> Fold? {
        let gap = Tokens.Strip.tabGap
        let traits = UITraitCollection(
            preferredContentSizeCategory: UIContentSizeCategory(min(type, Self.largest)))
        let font = TypeStyle.label.uiFont(traits)
        let words = strip.tabs.reduce(-gap) { wide, tab in
            let label = min(StripTabView.widest, (tab.label as NSString).size(withAttributes: [.font: font]).width)
            return wide + gap + Tokens.Strip.tabInset + StripTabView.icon + Tokens.Strip.iconGap + label.rounded(.up)
                + (tab.front ? StripTabView.close + Kit.s2 : Tokens.Strip.tabInset)
        }
        let needed = max(words, stood.tabs == Self.named(strip) ? stood.wide : 0)
        guard tabsRoom > 0, needed > tabsRoom else { return nil }
        guard frontWide > 0 else { return Fold() }
        let unit = Tokens.Strip.tabFolded + gap
        let others = min(max(0, Int((tabsRoom - frontWide) / unit)), strip.tabs.count - 1)
        let front = strip.tabs.firstIndex { $0.front } ?? 0
        let starts = strip.tabs.indices.map { at in
            CGFloat(at) * unit + (at > front ? frontWide - Tokens.Strip.tabFolded : 0)
        }
        return Fold(width: min(tabsRoom, frontWide + CGFloat(others) * unit), starts: starts)
    }

    /// What puts the tab in front in another place.
    private struct Sight: Equatable {
        let front: UInt64?
        let tabs: Int
        let row: CGFloat?
    }

    /// Comes to rest on a whole tab while they are folded.
    private struct WholeTabs: ScrollTargetBehavior {
        let starts: [CGFloat]

        func updateTarget(_ target: inout ScrollTarget, context: TargetContext) {
            // A scroll to a tab asks with the tab's own frame, which is a
            // whole one already; a finger's with the window it leaves.
            guard target.rect.width >= context.containerSize.width - 1 else { return }
            let most = max(0, context.contentSize.width - context.containerSize.width)
            let x = target.rect.origin.x
            guard let rest = starts.min(by: { abs($0 - x) < abs($1 - x) }) else { return }
            target.rect.origin.x = min(rest, most)
        }
    }

    private func tabs(_ strip: Strip, fold: Fold?) -> some View {
        ScrollViewReader { scroll in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Tokens.Strip.tabGap) {
                    // A tab opened fades in at its place as the others make
                    // room; one closed goes, and they close up.
                    ForEach(strip.tabs, id: \.id) { tab in
                        if let item = workspace.view.items.first(where: { $0.id == tab.id }) {
                            StripTabView(
                                workspace: workspace, item: item, label: tab.label, chosen: chosen,
                                folded: fold != nil && !tab.front, closes: fold == nil)
                                .id(tab.id)
                                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { wide in
                                    if item.front { frontWide = wide }
                                }
                                .contextMenu { chipMenu(item) }
                                .transition(Motion.row)
                        }
                    }
                }
                .animation(Motion.animation(.move), value: strip.tabs)
                .animation(Motion.animation(.move), value: fold != nil)
            }
            .scrollTargetBehavior(WholeTabs(starts: fold?.starts ?? []))
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            // The tab in front comes into sight, once it has its place.
            .onChange(of: Sight(front: workspace.view.front, tabs: strip.tabs.count, row: fold?.width), initial: true) { _, now in
                guard let front = now.front else { return }
                Task { withAnimation(Motion.animation(.move)) { scroll.scrollTo(front) } }
            }
            .modifier(WatchCut(cut: $cut))
            // The edge that cuts a tab fades into the row.
            .overlay(alignment: .leading) { if cut.leading { edgeFade(towards: .trailing, narrow: fold != nil) } }
            .overlay(alignment: .trailing) { if cut.trailing { edgeFade(towards: .leading, narrow: fold != nil) } }
        }
        // Another computer's tabs are there at once.
        .id(strip.computer)
    }

    /// Every open tab of every computer.
    private var allTabs: some View {
        Menu {
            ForEach(workspace.view.items, id: \.id) { item in
                Button {
                    workspace.show(item.id)
                } label: {
                    // Its title, with what it is unless the title says it.
                    let name = item.title.contains(" · ") ? item.title : "\(item.title) · \(item.what)"
                    if item.front {
                        Label(name, systemImage: "checkmark")
                    } else {
                        Text(name)
                    }
                }
            }
        } label: {
            Image(systemName: "chevron.down")
        }
        .buttonStyle(IconButtonStyle())
        .accessibilityLabel("All Tabs")
    }

    @ViewBuilder private var trailing: some View {
        // A guest has no terminal or files there to put in it.
        if workspace.view.canPanel, app.hosts.contains(where: { $0.name == workspace.frontComputer }) {
            Button {
                workspace.setPanel(workspace.view.panel == nil ? .terminal : nil)
            } label: {
                Image(systemName: "sidebar.trailing")
            }
            .buttonStyle(IconButtonStyle(on: workspace.view.panel != nil))
            .accessibilityLabel(workspace.view.panelLabel)
        }
        if workspace.view.canFullScreen {
            Button {
                workspace.setFullScreen(true)
            } label: {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
            }
            .buttonStyle(IconButtonStyle())
            .accessibilityLabel(workspace.view.fullScreenLabel)
        }
        if external.connected, workspace.view.keysTo != nil, !workspace.view.grid {
            Button {
                external.wanted.toggle()
            } label: {
                Image(systemName: "tv")
            }
            .buttonStyle(IconButtonStyle(on: external.wanted))
            .accessibilityLabel(external.wanted ? workspace.words.externalOff : workspace.words.externalOn)
        }
        if let front, front.kind != .screen || windows {
            Menu {
                chipMenu(front)
            } label: {
                Image(systemName: "ellipsis")
            }
            .buttonStyle(IconButtonStyle())
            .accessibilityLabel("More for This Tab: \(front.title), \(front.what)")
        }
    }

    /// A fade from the row's ground over a cut edge; a narrow one stands beside
    /// a folded tab's icon, not over it.
    private func edgeFade(towards: UnitPoint, narrow: Bool) -> some View {
        LinearGradient(
            colors: [Kit.ground, Kit.ground.opacity(0)],
            startPoint: towards == .trailing ? .leading : .trailing,
            endPoint: towards
        )
        .frame(width: narrow ? Kit.s8 : Kit.s24)
        .allowsHitTesting(false)
    }

    /// What a tab's menu offers, by what it is.
    @ViewBuilder private func chipMenu(_ item: OpenItem) -> some View {
        switch item.kind {
        case .screen:
            if windows {
                Button {
                    workspace.close(item.id)
                    openWindow(id: "computer", value: item.computer)
                } label: {
                    Label(workspace.words.newWindow, systemImage: "macwindow.badge.plus")
                }
            }
            if room {
                Button {
                    workspace.show(item.id)
                    workspace.setFullScreen(true)
                } label: {
                    Label(workspace.words.fullScreen, systemImage: "arrow.up.left.and.arrow.down.right")
                }
            }
            if workspace.view.canGrid {
                Button {
                    if workspace.view.grid { workspace.showAlone(item.id) } else { workspace.toggleGrid() }
                } label: {
                    Label(workspace.view.grid ? workspace.words.showAlone : workspace.view.gridLabel, systemImage: "square.split.2x1")
                }
            }
            Button(role: .destructive) {
                workspace.close(item.id)
            } label: {
                Label("Disconnect", systemImage: "rectangle.portrait.and.arrow.right")
            }
        case .terminal:
            Button {
                workspace.searching.insert(item.id)
            } label: {
                Label("Find", systemImage: "magnifyingglass")
            }
            Button {
                workspace.startRename(item.id)
            } label: {
                Label(terminalWords(host: "").rename, systemImage: "pencil")
            }
            .disabled(workspace.terminals[item.id]?.kept == nil)
            Button {
                workspace.kept(on: item.computer)
            } label: {
                Label(runningWords(host: item.shown).row, systemImage: "rectangle.stack")
            }
            Button {
                workspace.keptEverywhere()
            } label: {
                Label(runningWords(host: nil).everywhere, systemImage: "square.stack.3d.up")
            }
            Button {
                workspace.openFiles(member: item.computer, port: workspace.terminals[item.id]?.sshPort ?? 0)
            } label: {
                Label("Files on \(item.shown)", systemImage: "folder")
            }
            Divider()
            Button { workspace.close(item.id) } label: { Label("Close Tab", systemImage: "xmark") }
            Button(role: .destructive) {
                workspace.ending = item.id
            } label: {
                Label("Close and End Terminal", systemImage: "xmark.octagon")
            }
        case .files:
            Button {
                workspace.showTerminal(member: item.computer, port: workspace.files[item.id]?.port ?? 0)
            } label: {
                Label("Terminal on \(item.shown)", systemImage: "terminal")
            }
            Button { workspace.close(item.id) } label: { Label("Close Tab", systemImage: "xmark") }
        }
    }

    /// After the last tab: this computer's screen while none is open, a
    /// terminal, its files, and Running Terminals.
    @ViewBuilder private var plus: some View {
        if let strip = workspace.strip, let host = app.hosts.first(where: { $0.name == strip.computer }) {
            let shell = app.shell(of: host)
            Menu {
                if !strip.tabs.contains(where: { $0.kind == .screen }) {
                    Button {
                        workspace.open(host)
                    } label: {
                        Label("Screen", systemImage: "display")
                    }
                }
                Button {
                    workspace.openTerminal(member: host.name, port: shell.port)
                } label: {
                    Label("Terminal", systemImage: "terminal")
                    if let why = shell.why { Text(why) }
                }
                .disabled(shell.why != nil)
                Button {
                    workspace.openFiles(member: host.name, port: shell.port)
                } label: {
                    Label("Files", systemImage: "folder")
                    if let why = shell.why { Text(why) }
                }
                .disabled(shell.why != nil)
                Section {
                    Button {
                        workspace.kept(on: host.name)
                    } label: {
                        Label(runningWords(host: host.label).row, systemImage: "rectangle.stack")
                    }
                    .disabled(shell.why != nil)
                }
            } label: {
                Image(systemName: "plus")
            }
            .buttonStyle(IconButtonStyle())
            .accessibilityLabel(placeWords().openMore)
        }
    }
}

/// What an open thing is drawn as, in the strip and the switcher.
extension OpenKind {
    var symbol: String {
        switch self {
        case .screen: return "display"
        case .terminal: return "terminal"
        case .files: return "folder"
        }
    }
}

/// A tab of the strip: its icon and what it is, its lamp only while there is
/// something to say (its computer's card has the live one), and its close
/// button on the one in front, whose block slides to the tab picked.
private struct StripTabView: View {
    /// The most a label takes of the row, and the close button.
    static let widest: CGFloat = 200
    static let close: CGFloat = 30
    /// The room its icon stands in, whichever it is.
    static let icon = Kit.iconTouch

    @ObservedObject var workspace: Workspace
    let item: OpenItem
    let label: String
    let chosen: Namespace.ID
    /// Its icon alone, with what there is to say at the icon's corner.
    var folded = false
    /// The one in front has its close button; where the row has no room for
    /// it, the tab's menu closes it.
    var closes = true

    var body: some View {
        let closes = closes && item.front
        HStack(spacing: 0) {
            Button {
                if !item.front { Haptic.selection() }
                workspace.show(item.id)
            } label: {
                HStack(spacing: Tokens.Strip.iconGap) {
                    Group {
                        // The kit's outline, where SF Symbols has only a
                        // filled screen.
                        if item.kind == .screen {
                            KitIcon(.desktop, size: Kit.icon)
                        } else {
                            Image(systemName: item.kind.symbol)
                                .font(.system(size: Kit.icon, weight: .regular))
                        }
                    }
                    .frame(width: Self.icon)
                    .overlay(alignment: .bottomTrailing) {
                        if folded { ItemLamp(workspace: workspace, item: item, quiet: true).offset(x: Kit.s4, y: Kit.s4) }
                    }
                    if !folded {
                        AtMost(width: Self.widest) { Text(label).kit(.label).lineLimit(1) }
                        if item.kind == .screen, let model = workspace.screens[item.id] {
                            AddedChip(model: model)
                        }
                        ItemLamp(workspace: workspace, item: item, quiet: true)
                    }
                }
                .foregroundStyle(item.front ? Kit.text : Kit.muted)
                .padding(.leading, folded ? 0 : Tokens.Strip.tabInset)
                .padding(.trailing, folded ? 0 : (closes ? Kit.s2 : Tokens.Strip.tabInset))
                .frame(width: folded ? Tokens.Strip.tabFolded : nil)
                .frame(minHeight: Kit.control)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressStyle())
            .accessibilityLabel(label)
            .accessibilityAddTraits(item.front ? .isSelected : [])
            if closes {
                Button {
                    workspace.close(item.id)
                } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .medium)).foregroundStyle(Kit.muted)
                        .frame(width: Self.close, height: Kit.control)
                        .contentShape(Rectangle())
                }
                .buttonStyle(PressStyle())
                .accessibilityLabel(item.close)
            }
        }
        .background {
            if item.front {
                Kit.continuous(Kit.radiusControl).fill(Kit.tab)
                    .frame(height: Tokens.Strip.tab)
                    .matchedGeometryEffect(id: "chosen", in: chosen)
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// "Added Screen" beside the computer's name, for as long as the picture
/// is one.
struct AddedChip: View {
    @ObservedObject var model: SessionModel
    @Environment(\.accent) private var accent

    var body: some View {
        if let status = model.monitors?.menu.status, !status.isEmpty {
            Text(status)
                .kit(.status)
                .foregroundStyle(accent.text)
                .lineLimit(1)
                .padding(.horizontal, Kit.s8)
                .padding(.vertical, Kit.s2)
                .background(accent.soft, in: Kit.continuous(Kit.radiusKey))
        }
    }
}

/// How an open thing is doing: green while live, the spinner while it
/// connects or comes back, red once it ended by a failure, graphite when
/// it simply ended.
struct ItemLamp: View {
    @ObservedObject var workspace: Workspace
    let item: OpenItem
    /// Nothing while it is simply live: in the strip.
    var quiet = false

    var body: some View {
        switch item.kind {
        case .screen:
            if let model = workspace.screens[item.id] { ScreenLamp(model: model, quiet: quiet) }
        case .terminal:
            if let tab = workspace.terminals[item.id] { TerminalLamp(tab: tab, quiet: quiet) }
        case .files:
            if let model = workspace.files[item.id] { FilesLamp(model: model, quiet: quiet) }
        }
    }
}

private struct ScreenLamp: View {
    @ObservedObject var model: SessionModel
    var quiet = false

    var body: some View {
        switch model.phase {
        case .connecting, .reconnecting: KitSpinner(size: 12)
        case .connected:
            if model.noPicture != nil || model.quiet != nil {
                Lamp(kind: .warning)
            } else if !quiet {
                Lamp(kind: .live)
            }
        case let .ended(kind, _, _): Lamp(kind: kind == .closed ? .idle : .failed)
        }
    }
}

private struct TerminalLamp: View {
    @ObservedObject var tab: TerminalTab
    var quiet = false

    var body: some View {
        switch tab.status.phase {
        case .connecting, .reconnecting: KitSpinner(size: 12)
        case .live: if !quiet { Lamp(kind: .live) }
        case .ended: Lamp(kind: tab.status.failed ? .failed : .idle)
        }
    }
}

private struct FilesLamp: View {
    @ObservedObject var model: FilesModel
    var quiet = false

    var body: some View {
        if model.homeProblem != nil {
            Lamp(kind: .failed)
        } else if model.home == nil {
            KitSpinner(size: 12)
        } else if !quiet {
            Lamp(kind: .live)
        }
    }
}

/// The switcher: everything open, each with what it is and how it is
/// doing, to show or close; then the fleet's other computers, to open
/// beside them; and the way back to the pages. On a phone this is how the
/// other open things are reached from a computer's screen, with a swipe
/// in from an edge.
struct SwitcherSheet: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel
    @Environment(\.horizontalSizeClass) private var widthClass

    private var others: [SidebarRow] { workspace.others }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s24) {
                    VStack(alignment: .leading, spacing: Kit.s12) {
                        ForEach(workspace.view.items, id: \.id) { item in row(item).transition(Motion.row) }
                        if widthClass == .compact, workspace.view.items.count > 1 {
                            Text(workspace.words.swipeHint).kit(.small).foregroundStyle(Kit.muted)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.top, Kit.s4)
                        }
                    }
                    if !others.isEmpty {
                        VStack(alignment: .leading, spacing: Kit.s4) {
                            Text(workspace.words.openAnother).kit(.heading).foregroundStyle(Kit.text)
                                .accessibilityAddTraits(.isHeader)
                            VStack(spacing: Kit.s12) {
                                ForEach(others, id: \.name) { row in another(row) }
                            }
                        }
                    }
                    Button(workspace.words.showFleet) {
                        workspace.switching = false
                        workspace.shown = false
                    }
                    .kitButton(.secondary, fill: true)
                }
                .kitSheetPage()
            }
            .background(Kit.background)
            .kitSheetBar()
            .navigationTitle(workspace.words.open)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { workspace.switching = false } }
                    .kitFlat()
            }
        }
        .presentationDetents([.medium, .large])
    }

    private func row(_ item: OpenItem) -> some View {
        HStack(spacing: Kit.s12) {
            Button {
                workspace.show(item.id)
                workspace.switching = false
            } label: {
                HStack(spacing: Kit.s12) {
                    Group {
                        // A screen by what it last showed; a terminal and the
                        // files by what they are.
                        if item.kind == .screen {
                            let device = app.devices.first { $0.name == item.computer }
                            LastPictureView(
                                picture: device?.picture, kind: device?.kind ?? .desktop, radius: Kit.radiusThumb, small: true)
                        } else {
                            Image(systemName: item.kind.symbol)
                                .font(.system(size: Kit.iconTouch, weight: .regular))
                                .foregroundStyle(Kit.muted)
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                                .background(Kit.quiet, in: Kit.continuous(Kit.radiusThumb))
                        }
                    }
                    .frame(width: Kit.thumb.width, height: Kit.thumb.height)
                    VStack(alignment: .leading, spacing: Kit.s2) {
                        Text(item.title).kit(.heading).foregroundStyle(Kit.text).lineLimit(1)
                        Text(item.what).kit(.small).foregroundStyle(Kit.muted)
                    }
                    Spacer(minLength: Kit.s8)
                    ItemLamp(workspace: workspace, item: item)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(PressStyle())
            .accessibilityLabel("\(item.title), \(item.what)")
            .accessibilityAddTraits(item.front ? .isSelected : [])
            Button {
                workspace.close(item.id)
                if workspace.view.items.isEmpty { workspace.switching = false }
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(IconButtonStyle())
            .accessibilityLabel(item.close)
        }
        .padding(.leading, Kit.s8)
        .padding(.trailing, Kit.s4)
        .padding(.vertical, Kit.s8)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusCard))
        .overlay(
            Kit.continuous(Kit.radiusCard)
                .strokeBorder(item.front ? Kit.borderStrong : Kit.border, lineWidth: item.front ? 2 : Kit.border1))
    }

    private func another(_ row: SidebarRow) -> some View {
        Button {
            workspace.switching = false
            workspace.openOther(row)
        } label: {
            HStack(spacing: Kit.s12) {
                LastPictureView(picture: row.picture, kind: row.kind, radius: Kit.radiusThumb, small: true)
                    .frame(width: Kit.thumb.width, height: Kit.thumb.height)
                Text(unbroken(row.label)).kit(.heading).foregroundStyle(Kit.text).lineLimit(1)
                Spacer(minLength: Kit.s8)
                Status(kind: row.lamp, word: row.status, working: row.working)
            }
        }
        .buttonStyle(CardButtonStyle(padding: EdgeInsets(top: Kit.s8, leading: Kit.s8, bottom: Kit.s8, trailing: Kit.s16)))
        .accessibilityLabel(row.spoken)
    }
}

/// Every open screen side by side (brand/README.md, "Tabs"): each tile
/// under its lamp and name, the one last touched outlined, which is where
/// keys, the clipboard, sound and controllers go. A touch acts on the
/// picture it lands on.
private struct ScreenGrid: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel

    private static let header = Kit.control

    var body: some View {
        let items = workspace.view.items.filter { $0.kind == .screen }
        GeometryReader { geo in
            let columns = Self.columns(count: items.count, size: geo.size)
            let rows = stride(from: 0, to: items.count, by: columns).map { Array(items[$0..<min($0 + columns, items.count)]) }
            VStack(spacing: Kit.s8) {
                ForEach(rows, id: \.first?.id) { row in
                    HStack(spacing: Kit.s8) {
                        ForEach(row, id: \.id) { item in
                            if let model = workspace.screens[item.id] {
                                ScreenTile(workspace: workspace, app: app, item: item, model: model)
                            }
                        }
                    }
                }
            }
            .padding(Kit.s8)
        }
        .background(Kit.background)
    }

    /// The number of columns that leaves a desktop's picture largest.
    static func columns(count: Int, size: CGSize) -> Int {
        var best = 1
        var bestScale: CGFloat = 0
        for columns in 1...max(count, 1) {
            let rows = Int((Double(count) / Double(columns)).rounded(.up))
            let scale = min(size.width / CGFloat(columns) / 16, (size.height / CGFloat(rows) - header) / 10)
            if scale > bestScale {
                bestScale = scale
                best = columns
            }
        }
        return best
    }
}

private struct ScreenTile: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel
    let item: OpenItem
    @ObservedObject var model: SessionModel
    @Environment(\.accent) private var accent

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Kit.s8) {
                ScreenLamp(model: model)
                Text(model.shownName).kit(.label).foregroundStyle(Kit.text).lineLimit(1)
                if model.live {
                    Figure(text: model.delay ?? "").foregroundStyle(Kit.muted)
                }
                Spacer(minLength: Kit.s8)
                if model.live {
                    Button {
                        workspace.show(item.id)
                        model.keyboardUp.toggle()
                    } label: {
                        Image(systemName: model.keyboardUp ? "keyboard.chevron.compact.down" : "keyboard")
                    }
                    .buttonStyle(IconButtonStyle(on: model.keyboardUp))
                    .accessibilityLabel(model.keyboardUp ? "Hide Keyboard" : "Show Keyboard")
                }
                Button {
                    workspace.showAlone(item.id)
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel(workspace.words.showAlone)
                Button {
                    workspace.close(item.id)
                } label: {
                    Image(systemName: "xmark")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel(item.close)
            }
            .padding(.leading, Kit.s12)
            .frame(height: Kit.control)
            .background(Kit.surface)
            .contentShape(Rectangle())
            .onTapGesture { workspace.show(item.id) }
            SessionScreen(model: model, workspace: workspace, app: app, item: item.id, tile: true)
        }
        .clipShape(Kit.continuous(Kit.radiusCard))
        .overlay(
            Kit.continuous(Kit.radiusCard)
                .strokeBorder(item.front ? accent.accent : Kit.border, lineWidth: item.front ? 2 : Kit.border1))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(model.shownName)\(item.front ? ", has the keys" : "")")
    }
}

/// The side panel: the terminal or the files of the computer whose
/// screen is beside it. Each is the same tab the strip has for it.
private struct SidePanel: View {
    @ObservedObject var workspace: Workspace
    let computer: String
    let kind: PanelKind

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Kit.s4) {
                choice(.terminal, workspace.words.panelTerminal, "terminal")
                choice(.files, workspace.words.panelFiles, "folder")
                Spacer(minLength: Kit.s8)
                Button {
                    workspace.setPanel(nil)
                } label: {
                    Image(systemName: "xmark")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel("Hide the Side Panel")
            }
            .padding(.horizontal, Kit.s8)
            .frame(height: Kit.control + Kit.s8)
            Rectangle().fill(Kit.border).frame(height: Kit.border1)
            switch kind {
            case .terminal:
                if let tab = workspace.panelTerminal(computer) {
                    TerminalPane(tab: tab, focus: false, close: { workspace.setPanel(nil) }).id(tab.id)
                } else {
                    Spacer()
                }
            case .files:
                if let model = workspace.panelFiles(computer) {
                    FilesScreen(model: model, terminal: { path in
                        workspace.openTerminal(member: model.member, port: model.port, dir: path)
                    }) { workspace.setPanel(nil) }
                    .id(ObjectIdentifier(model))
                } else {
                    Spacer()
                }
            }
        }
    }

    private func choice(_ panel: PanelKind, _ name: String, _ symbol: String) -> some View {
        let on = kind == panel
        return Button {
            if !on { Haptic.selection() }
            workspace.setPanel(panel)
        } label: {
            HStack(spacing: Kit.s8) {
                Image(systemName: symbol).font(.system(size: Kit.icon, weight: .regular))
                Text(name).kit(.label)
            }
            .foregroundStyle(on ? Kit.text : Kit.muted)
            .padding(.horizontal, Kit.s12)
            .frame(minHeight: Kit.control)
            .background(on ? Kit.surface : .clear, in: Kit.continuous(Kit.radiusControl))
            .overlay {
                if on { Kit.continuous(Kit.radiusControl).strokeBorder(Kit.border, lineWidth: Kit.border1) }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// Tells the app which of its windows was touched last: among several,
/// that one's screen in front has the keys, the sound and the
/// controllers. A recognizer on the window that sees every touch and
/// never takes one.
struct WindowTouches: UIViewRepresentable {
    let touched: () -> Void

    func makeUIView(context: Context) -> Probe {
        let view = Probe()
        view.touched = touched
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ view: Probe, context: Context) {
        view.touched = touched
    }

    final class Probe: UIView {
        var touched: () -> Void = {}
        private weak var watcher: Watcher?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            watcher.map { $0.view?.removeGestureRecognizer($0) }
            guard let window else { return }
            let watcher = Watcher(target: nil, action: nil)
            watcher.cancelsTouchesInView = false
            watcher.delaysTouchesEnded = false
            watcher.began = { [weak self] in self?.touched() }
            window.addGestureRecognizer(watcher)
            self.watcher = watcher
        }
    }

    final class Watcher: UIGestureRecognizer {
        var began: () -> Void = {}

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
            began()
            state = .failed
        }

        override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
        override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
    }
}

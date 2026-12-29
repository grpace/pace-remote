import Combine
import Network
#if DEBUG
import notify
#endif
import SwiftUI
import UIKit

/// The terminal's choices in Settings: its text size (also a pinch on the
/// terminal), how much it keeps to scroll back through, and whether a
/// program's bell flashes it.
@MainActor
final class TerminalPrefs: ObservableObject {
    static let shared = TerminalPrefs()
    static let sizes: [CGFloat] = [10, 12, 14, 16, 18, 22]
    static let lines: [UInt32] = [1_000, 10_000, 50_000, 100_000]

    @Published var fontSize: CGFloat {
        didSet {
            UserDefaults.standard.set(Double(fontSize), forKey: TerminalHostView.sizeKey)
            for tab in TerminalStore.shared.tabs { tab.view?.setFontSize(fontSize) }
        }
    }
    @Published var scrollback: UInt32 {
        didSet {
            UserDefaults.standard.set(Int(scrollback), forKey: "terminal.scrollback")
            setTerminalScrollback(lines: scrollback)
            for tab in TerminalStore.shared.tabs { tab.session?.applySettings() }
        }
    }
    @Published var bell: Bool {
        didSet { UserDefaults.standard.set(bell, forKey: "terminal.bell") }
    }

    private init() {
        let d = UserDefaults.standard
        let saved = d.double(forKey: TerminalHostView.sizeKey)
        fontSize = saved >= 8 ? saved : 12
        let lines = d.integer(forKey: "terminal.scrollback")
        scrollback = lines >= 100 ? UInt32(lines) : terminalDefaultScrollback()
        bell = d.object(forKey: "terminal.bell") as? Bool ?? true
        setTerminalScrollback(lines: scrollback)
    }
}

/// One terminal tab: a kept shell on a computer, and what the screen says
/// about it. The Rust core keeps the shell and its state; this mirrors
/// its status for SwiftUI and tells the view when to draw.
@MainActor
final class TerminalTab: ObservableObject, Identifiable {
    let id = UUID()
    let member: String
    let sshPort: UInt16
    /// "studio", then "studio 2" for a second on the same computer.
    @Published var title: String
    @Published private(set) var status: TerminalStatus
    /// The cursor is in the screen's upper half: a banner goes at the
    /// bottom.
    @Published private(set) var cursorHigh = false
    /// Another device's size is in use on this shell.
    @Published private(set) var sizeTaken: SizeTaken?
    /// The name a person gave the shell, if one did.
    @Published private(set) var givenName: String?
    /// A program's bell, as a count the view flashes at.
    @Published private(set) var bells = 0
    private(set) var session: TerminalSession?
    /// Draws the grid; set by the view that shows this tab.
    weak var view: TerminalHostView?
    private var pending = false
    private var keptName: String?
    private let onKept: () -> Void
    /// When the bell last buzzed: a program that rings in a burst is felt
    /// once.
    private var bellFelt = Date.distantPast

    init(
        device: Device, member: String, sshPort: UInt16, attach: String?, dir: String? = nil, title: String,
        onKept: @escaping () -> Void
    ) {
        self.member = member
        self.sshPort = sshPort
        self.title = title
        self.keptName = attach
        self.onKept = onKept
        status = TerminalStatus(
            phase: .connecting, title: "", detail: "", since: "", failed: false, gone: false, removed: false, sshOff: false,
            action: "")
        let listener = Changed { [weak self] in self?.changed() }
        let dark = UITraitCollection.current.userInterfaceStyle == .dark
        do {
            // The size the screen will lay out, from the window's width and
            // the text size, so a kept shell's screen comes back at the
            // width it is shown at (the computer cuts lines to the width it
            // is told); the view tells the exact size once laid out.
            let g = TerminalCanvas.guessGrid()
            session = try device.openTerminal(
                member: member, sshPort: sshPort, attach: attach, dir: dir, cols: g.cols, rows: g.rows,
                cellW: g.cellW, cellH: g.cellH, dark: dark, listener: listener)
        } catch let ClientError.Unavailable(title, detail) {
            // Not a computer of this fleet (a tab kept from another): no
            // try reaches it, so the tab offers Close.
            status = TerminalStatus(
                phase: .ended, title: title, detail: detail, since: "",
                failed: true, gone: false, removed: true, sshOff: false, action: "Close")
        } catch {
            status = TerminalStatus(
                phase: .ended, title: terminalWords(host: member).cantOpen, detail: AppModel.describe(error), since: "",
                failed: true, gone: false, removed: true, sshOff: false, action: "Close")
        }
    }

    /// The kept shell this tab holds, once the computer keeps it.
    var kept: String? { keptName }

    /// Called on the core's threads at every change: drawn at most once a
    /// frame, on the main thread.
    nonisolated private func changed() {
        Task { @MainActor in
            guard !self.pending else { return }
            self.pending = true
            DispatchQueue.main.async {
                self.pending = false
                self.refresh()
            }
        }
    }

    func refresh() {
        guard let session else { return }
        let now = session.status()
        if now.phase != status.phase || now.title != status.title || now.detail != status.detail {
            status = now
        }
        let name = session.keptName()
        if name != keptName {
            keptName = name
            onKept()
            // Rename on its menu waits for this.
            TerminalStore.shared.named.send()
        }
        let given = session.givenName()
        if given != givenName {
            givenName = given
            TerminalStore.shared.named.send()
        }
        let taken = session.sizeTaken()
        if taken?.words != sizeTaken?.words { sizeTaken = taken }
        if session.takeBell(), TerminalPrefs.shared.bell {
            bells += 1
            if Date().timeIntervalSince(bellFelt) > 2 {
                bellFelt = Date()
                Haptic.warning()
            }
        }
        view?.redraw()
        if status.phase != .live, let screen = view?.canvas.screen {
            let high = screen.cursorRow >= 0 && Int(screen.cursorRow) < Int(screen.rows) / 2
            if high != cursorHigh { cursorHigh = high }
        }
    }

    func retry() { session?.retry() }

    /// Calls the shell by `name` on its computer. Says what went wrong.
    func rename(_ name: String) async -> String? {
        guard let session else { return terminalWords(host: member).noShellToRename }
        do {
            _ = try await Task.detached { try session.rename(name: name) }.value
            refresh()
            return nil
        } catch {
            return AppModel.describe(error)
        }
    }

    func close() { session?.close() }
}

/// Bridges the core's listener to a closure.
final class Changed: ScreenListener, @unchecked Sendable {
    private let call: () -> Void
    init(_ call: @escaping () -> Void) { self.call = call }
    func changed() { call() }
}

/// Every terminal tab the app has open, across its windows, and
/// remembered across launches: each tab attaches to its kept shell again
/// when the app opens its terminals next. Which tabs a window shows, and
/// which is in front, is its workspace's (`Workspace`).
@MainActor
final class TerminalStore: ObservableObject {
    static let shared = TerminalStore()
    @Published private(set) var tabs: [TerminalTab] = []
    /// A shell was given a name, here or on another device: tabs retitle.
    let named = PassthroughSubject<Void, Never>()
    private var restored = false
    private var awaySince: Date?
    private var lastInterface: NWInterface.InterfaceType?
    /// Whether the phone had a network path at the last update.
    private var hadPath = true
    private let monitor = NWPathMonitor()
    private static let savedKey = "terminal.tabs"

    private init() {
        NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
        ) { _ in MainActor.assumeIsolated { TerminalStore.shared.awaySince = Date() } }
        NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { _ in MainActor.assumeIsolated { TerminalStore.shared.back() } }
        monitor.pathUpdateHandler = { path in
            let kind = [NWInterface.InterfaceType.wifi, .cellular, .wiredEthernet].first { path.usesInterfaceType($0) }
            Task { @MainActor in TerminalStore.shared.pathChanged(kind, satisfied: path.status == .satisfied) }
        }
        monitor.start(queue: DispatchQueue(label: "terminal-path"))
        #if DEBUG
        // The simulator shares the Mac's network, which a test must not
        // take away: `notifyutil -p com.paceremote.debug.path-lost`, then
        // `...path-back`, stand in for a phone leaving and regaining it.
        for (name, satisfied) in [("com.paceremote.debug.path-lost", false), ("com.paceremote.debug.path-back", true)] {
            var token: Int32 = 0
            notify_register_dispatch(name, &token, .main) { _ in
                MainActor.assumeIsolated {
                    TerminalStore.shared.pathChanged(satisfied ? .wifi : nil, satisfied: satisfied)
                }
            }
        }
        #endif
    }

    /// Back from the background: the connections most likely went while
    /// iOS held the app, so each tab attaches again at once rather than
    /// wait for its keep-alives to say so.
    private func back() {
        guard let since = awaySince else { return }
        awaySince = nil
        guard Date().timeIntervalSince(since) > 3 else { return }
        for tab in tabs { tab.session?.resumed(why: terminalWords(host: "").wasAway) }
    }

    /// A path again after none (out of a tunnel, or a dead zone), or
    /// Wi-Fi to cellular and back: a connection made before is most likely
    /// gone, so each tab attaches again at once rather than wait out its
    /// next attempt.
    private func pathChanged(_ kind: NWInterface.InterfaceType?, satisfied: Bool) {
        defer {
            lastInterface = kind
            hadPath = satisfied
        }
        guard satisfied else { return }
        let w = terminalWords(host: "")
        if !hadPath {
            for tab in tabs { tab.session?.resumed(why: w.networkBack) }
        } else if let last = lastInterface, kind != last {
            for tab in tabs { tab.session?.resumed(why: w.networkChanged) }
        }
    }

    /// The tabs open when the app last closed, attached again: once, for
    /// the first window (`Workspace.restoreOpen`).
    func restore(device: Device) -> [TerminalTab] {
        guard !restored else { return [] }
        restored = true
        let saved = UserDefaults.standard.array(forKey: Self.savedKey) as? [[String: String]] ?? []
        // Only what this fleet still has: a tab of a computer it lost (or
        // of another fleet's) would open on nothing.
        let known = Set(device.hostEntries().map(\.name))
        return saved.compactMap { entry in
            guard let member = entry["member"], let kept = entry["kept"], known.contains(member) else { return nil }
            let port = UInt16(entry["port"] ?? "") ?? 0
            return open(device: device, member: member, sshPort: port, attach: kept)
        }
    }

    /// A new tab: a new shell on `member`, or the kept shell `attach`.
    func open(device: Device, member: String, sshPort: UInt16, attach: String? = nil, dir: String? = nil) -> TerminalTab {
        let tab = TerminalTab(
            device: device, member: member, sshPort: sshPort, attach: attach, dir: dir, title: member
        ) { [weak self] in self?.save() }
        tabs.append(tab)
        save()
        return tab
    }

    /// Closes a tab: its shell keeps running on the computer.
    func close(_ tab: TerminalTab) {
        tab.close()
        tabs.removeAll { $0.id == tab.id }
        save()
    }

    /// The tab holding the kept shell `name` on `member`, if one does.
    func tab(member: String, kept name: String) -> TerminalTab? {
        tabs.first { $0.member == member && $0.kept == name }
    }

    private func save() {
        // A shell attached in two windows comes back once.
        var seen = Set<String>()
        let list = tabs.compactMap { tab -> [String: String]? in
            guard let kept = tab.kept, seen.insert("\(tab.member)/\(kept)").inserted else { return nil }
            return ["member": tab.member, "kept": kept, "port": String(tab.sshPort)]
        }
        UserDefaults.standard.set(list, forKey: Self.savedKey)
    }
}

/// The computers whose kept shells to list: one, or every one with SSH.
struct KeptTarget: Identifiable {
    struct Computer: Hashable {
        let member: String
        let port: UInt16
    }
    let computers: [Computer]
    init(_ computers: [Computer]) { self.computers = computers }
    var id: String { computers.map(\.member).joined(separator: "/") }
}

/// One tab's grid (brand/README.md, "Terminal and File List", as the
/// phone has it), over all the room it is given down to the key row, and
/// its banner while it is not live: over what the screen showed, saying
/// why, with the one button that helps.
struct TerminalPane: View {
    @ObservedObject var tab: TerminalTab
    /// Whether it takes the keyboard as it appears: a terminal in front
    /// does; one beside a computer's screen waits for a tap.
    var focus = true
    /// Find is open over this terminal.
    @Binding var finding: Bool
    /// Puts the tab away: what a banner offers when nothing here reaches
    /// its computer.
    let close: () -> Void
    @State private var flash = false
    /// A folding phone stood up like a laptop splits a terminal in front:
    /// its text above the crease, the deck's keys below.
    @EnvironmentObject private var posture: Posture
    /// Where the pane sits in the window, its bottom safe area included.
    @State private var room: CGRect = .zero

    /// The computer's system, which names the deck's keys (Win, Super, Cmd).
    let hostOS: String

    init(
        tab: TerminalTab, focus: Bool = true, finding: Binding<Bool> = .constant(false), close: @escaping () -> Void = {},
        hostOS: String = ""
    ) {
        self.tab = tab
        self.hostOS = hostOS
        self.focus = focus
        _finding = finding
        self.close = close
    }

    /// The laptop pose's split, for a terminal in front (one beside a
    /// screen is never in that pose: there is no room for the panel).
    private var laptop: LaptopSplit? {
        guard focus, posture.fold?.halfOpen == true, room.height > 0, posture.bounds.height > 0 else { return nil }
        // Down to the window's bottom edge, whatever the safe areas: the
        // deck reaches it (`SessionScreen.laptop` says why).
        let top = max(0, room.minY)
        return laptopSplit(
            fold: posture.fold, containerY: Double(top), containerHeight: Double(posture.bounds.maxY - top))
    }

    var body: some View {
        Group {
            if let split = laptop {
                VStack(spacing: 0) {
                    text(onDeck: true).frame(height: split.top).clipped()
                    Kit.background.frame(height: split.crease)
                    TerminalDeck(tab: tab, hostOS: hostOS).frame(height: split.bottom)
                }
                .ignoresSafeArea(edges: .bottom)
            } else {
                text(onDeck: false)
            }
        }
        .background {
            Color.clear
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { room = $0 }
                .ignoresSafeArea(edges: .bottom)
        }
    }

    private func text(onDeck: Bool) -> some View {
        // At the top, or at the bottom while the cursor is in the upper
        // half, so it never covers the line being typed.
        ZStack(alignment: tab.cursorHigh ? .bottom : .top) {
            TerminalRepresentable(tab: tab, focus: focus, onDeck: onDeck)
                .ignoresSafeArea(.container, edges: .bottom)
            Kit.text.opacity(flash ? 0.14 : 0).allowsHitTesting(false)
            VStack(spacing: Kit.s8) {
                if finding {
                    TerminalFindBar(tab: tab) { finding = false }
                        .transition(Motion.arrive)
                }
                if tab.status.phase != .live {
                    TerminalBanner(status: tab.status, retry: { tab.retry() }, close: close)
                        .transition(Motion.arrive)
                } else if let taken = tab.sizeTaken {
                    SizeTakenBanner(taken: taken) { tab.session?.takeSize() }
                        .transition(Motion.arrive)
                }
            }
            .padding(Kit.s8)
        }
        .animation(Motion.animation(.enter), value: tab.status.phase)
        .animation(Motion.animation(.enter), value: tab.sizeTaken?.words)
        .animation(Motion.animation(.enter), value: finding)
        .onChange(of: tab.bells) { _, _ in
            flash = true
            withAnimation(Motion.animation(.move)) { flash = false }
        }
    }
}

/// Find, over a terminal: what is sought, how many there are and which is
/// shown, the match before and after, and Close. The computer's
/// scrollback and screen are searched by the core, as on the desktop.
private struct TerminalFindBar: View {
    @ObservedObject var tab: TerminalTab
    let close: () -> Void
    @State private var query = ""
    @State private var state = FindState(count: 0, more: false, at: 0, words: "")
    @FocusState private var field: Bool
    private let w = terminalWords(host: "")

    var body: some View {
        HStack(spacing: Kit.s8) {
            TextField(w.find, text: $query)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.search)
                .focused($field)
                .onSubmit { step(true) }
                .kit(.body)
            Figure(text: query.isEmpty ? "" : state.words, widest: "000 of 000", alignment: .trailing).foregroundStyle(Kit.muted).lineLimit(1)
            Button { step(false) } label: { Image(systemName: "chevron.up") }
                .buttonStyle(IconButtonStyle())
                .disabled(state.count == 0)
                .accessibilityLabel(w.previousMatch)
            Button { step(true) } label: { Image(systemName: "chevron.down") }
                .buttonStyle(IconButtonStyle())
                .disabled(state.count == 0)
                .accessibilityLabel(w.nextMatch)
            Button {
                tab.session?.findClose()
                close()
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(IconButtonStyle())
            .accessibilityLabel(w.closeFind)
        }
        .padding(.leading, Kit.s12)
        .padding(.trailing, Kit.s4)
        .padding(.vertical, Kit.s4)
        .frame(maxWidth: Kit.dialog)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusPanel))
        .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1))
        .floatingShadow()
        .onAppear { field = true }
        .onChange(of: query) { _, text in
            if let session = tab.session { state = session.find(query: text) }
        }
    }

    private func step(_ forward: Bool) {
        if let session = tab.session { state = session.findStep(forward: forward) }
    }
}

/// Says another device's size is in use on this shell, with the way to
/// take it back.
private struct SizeTakenBanner: View {
    let taken: SizeTaken
    let use: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: Kit.s12) {
            VStack(alignment: .leading, spacing: Kit.s2) {
                Text(taken.title).kit(.label).foregroundStyle(Kit.text)
                Text(taken.words).kit(.small).foregroundStyle(Kit.muted)
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(terminalWords(host: "").useThisSize, action: use).kitButton(.secondary)
        }
        .padding(.horizontal, Kit.s16)
        .padding(.vertical, Kit.s12)
        .frame(maxWidth: Kit.dialog)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusPanel))
        .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1))
        .floatingShadow()
        .accessibilityElement(children: .contain)
    }
}

/// What a terminal that is not live says (brand/README.md, "When a
/// session is not live"): the spinner and "Connecting to studio…"; the
/// spinner, "Reconnecting to studio…", since when and why, and
/// Reconnect Now; or the lamp, what happened, what to do, and Reconnect
/// (Start a New Shell when the shell is gone, Close when nothing here
/// reaches the computer).
private struct TerminalBanner: View {
    let status: TerminalStatus
    let retry: () -> Void
    let close: () -> Void

    var body: some View {
        // On the surface, opaque, so the grid never shows through; its
        // tone is the mark's (brand/README.md, "Notice and Banner").
        KitBanner(lamp: lamp, floating: true) {
            Text(status.title).kit(.label).foregroundStyle(Kit.text)
            if !status.since.isEmpty || !status.detail.isEmpty {
                (since + sentence(status.detail)).kit(.small).foregroundStyle(Kit.muted)
            }
        } button: {
            if !status.action.isEmpty {
                Button(status.action, action: status.removed ? close : retry).kitButton(.secondary)
            }
        }
        .frame(maxWidth: Kit.dialog)
    }

    /// The spinner while it connects or reconnects, red when it failed,
    /// the idle lamp for a shell that ended as it should.
    private var lamp: LampKind? {
        switch status.phase {
        case .connecting, .reconnecting: return nil
        default: return status.failed ? .failed : .idle
        }
    }

    /// "Since 14:02:31. ", the time in Mono as the kit sets numbers.
    private var since: Text {
        status.since.isEmpty
            ? Text(verbatim: "")
            : Text("Since ") + Text(verbatim: status.since).font(TypeStyle.code.font) + Text(". ")
    }
}

/// Hosts the UIKit terminal view and keeps it on its tab.
private struct TerminalRepresentable: UIViewRepresentable {
    @ObservedObject var tab: TerminalTab
    let focus: Bool
    /// Under the laptop deck: its keys type, the phone's keyboard stays
    /// away (a hardware keyboard still takes the focus).
    var onDeck = false
    @Environment(\.colorScheme) private var scheme

    private var deckTypes: Bool { onDeck && !DeckHardwareKeyboard.isAttached }

    func makeUIView(context: Context) -> TerminalHostView {
        let view = TerminalHostView()
        view.onDeck = deckTypes
        view.session = tab.session
        tab.view = view
        tab.session?.setDark(dark: scheme == .dark)
        let focus = focus
        DispatchQueue.main.async {
            view.redraw()
            if focus { view.focus() }
        }
        return view
    }

    func updateUIView(_ view: TerminalHostView, context: Context) {
        if tab.view !== view { tab.view = view }
        if view.onDeck != deckTypes { view.onDeck = deckTypes }
        tab.session?.setDark(dark: scheme == .dark)
        view.redraw()
    }

    static func dismantleUIView(_ view: TerminalHostView, coordinator: ()) {
        _ = view.keyboard.resignFirstResponder()
    }
}

/// Kept shells (brand/README.md, "Running Terminals"), of one computer or every
/// one with SSH: each by its name, with what runs in it, which folder it
/// is in, which device opened it and when, whether a device is attached
/// or when it ends, and Attach (Show for one open here) and End…, which
/// asks first.
struct KeptShellsView: View {
    let device: Device
    let target: KeptTarget
    let attach: (KeptTarget.Computer, String) -> Void
    @Environment(\.dismiss) private var dismiss
    @ObservedObject private var store = TerminalStore.shared
    /// A kept shell was ended from here: its tabs close in every window.
    var ended: (TerminalTab) -> Void = { TerminalStore.shared.close($0) }
    @State private var lists: [String: KeptShells] = [:]
    @State private var errors: [String: String] = [:]
    @State private var ending: (computer: KeptTarget.Computer, shell: KeptShell)?

    private var many: Bool { target.computers.count > 1 }
    /// A computer as people named it; the slug stays its address.
    private func shown(_ member: String) -> String { device.shownName(name: member) }
    private var w: RunningWords { runningWords(host: many ? nil : target.computers.first.map { shown($0.member) }) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s12) {
                    ForEach(target.computers, id: \.self) { computer in
                        section(computer)
                    }
                }
                .kitSheetPage()
            }
            .background(Kit.background)
            .kitSheetBar()
            .navigationTitle(w.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(w.done) { dismiss() } }
                    .kitFlat()
            }
            .confirmationDialog(
                ending?.shell.endTitle ?? "",
                isPresented: Binding(get: { ending != nil }, set: { if !$0 { ending = nil } }), titleVisibility: .visible
            ) {
                Button(w.endTerminal, role: .destructive) {
                    guard let ending else { return }
                    self.ending = nil
                    end(ending.shell, on: ending.computer)
                }
                Button("Cancel", role: .cancel) { ending = nil }
            } message: {
                Text(ending?.shell.endDetail ?? "")
            }
        }
        .presentationDetents([.medium, .large])
        .task { for computer in target.computers { load(computer) } }
    }

    @ViewBuilder private func section(_ computer: KeptTarget.Computer) -> some View {
        let member = computer.member
        let name = shown(member)
        if many {
            Text(name).kit(.heading).foregroundStyle(Kit.text).padding(.top, Kit.s4)
        }
        if let error = errors[member] {
            Banner(kind: .danger, text: error, action: "Try Again") { load(computer) }
        }
        let words = runningWords(host: name)
        if let list = lists[member] {
            if list.shells.isEmpty {
                if many {
                    Text(w.none).kit(.small).foregroundStyle(Kit.muted)
                } else {
                    EmptyState(title: w.emptyTitle, text: w.empty) {}
                }
            }
            ForEach(list.shells, id: \.name) { shell in row(shell, on: computer) }
            if !list.limits.isEmpty, !many {
                Text(list.limits).kit(.small).foregroundStyle(Kit.muted)
            }
        } else if errors[member] == nil {
            LoadingLine(text: words.asking)
        }
    }

    private func row(_ shell: KeptShell, on computer: KeptTarget.Computer) -> some View {
        let here = store.tab(member: computer.member, kept: shell.name) != nil
        return Card {
            VStack(alignment: .leading, spacing: Kit.s8) {
                // Its name first: what it was opened as, on any device.
                HStack(spacing: Kit.s8) {
                    Lamp(kind: shell.attached > 0 ? .live : .idle)
                    Text(shell.title).kit(.label).foregroundStyle(Kit.text)
                }
                Text(shell.doing).kit(.small).foregroundStyle(Kit.text)
                    .fixedSize(horizontal: false, vertical: true)
                if let folder = shell.folder {
                    Text(folder).kit(.code).foregroundStyle(Kit.muted).lineLimit(1).truncationMode(.head)
                }
                Text(shell.detail).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: Kit.s8) {
                    Button(here ? w.show : w.open) { attach(computer, shell.name) }.kitButton(.secondary)
                    Button(w.end) { ending = (computer, shell) }.kitButton(.secondary, destructive: true)
                }
                .padding(.top, Kit.s4)
            }
        }
    }

    private func load(_ computer: KeptTarget.Computer) {
        errors[computer.member] = nil
        let device = device
        Task {
            do {
                lists[computer.member] = try await Task.detached {
                    try device.keptShells(member: computer.member, sshPort: computer.port)
                }.value
            } catch {
                errors[computer.member] = AppModel.describe(error)
            }
        }
    }

    private func end(_ shell: KeptShell, on computer: KeptTarget.Computer) {
        let device = device
        while let tab = store.tab(member: computer.member, kept: shell.name) {
            ended(tab)
            store.close(tab)
        }
        Task {
            do {
                try await Task.detached {
                    try device.endKeptShell(member: computer.member, sshPort: computer.port, name: shell.name)
                }.value
            } catch {
                errors[computer.member] = AppModel.describe(error)
            }
            load(computer)
        }
    }
}

import SwiftUI

@main
struct PaceRemoteApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var model = AppModel()

    init() {
        MainStack.likeADevice()
        Fonts.report()
        // Whether the decoder takes an H.264 recovery frame: decoded once
        // per system version, off the main thread, so the first session
        // does not wait for it.
        DispatchQueue.global(qos: .utility).async { _ = VideoDecoder.takesH264Recovery }
    }

    var body: some Scene {
        WindowGroup {
            WindowRoot(model: model, opening: nil)
        }
        // A window of its own for one computer (an iPad's Split View and
        // Stage Manager): the same app, opened on that computer's screen.
        WindowGroup(id: "computer", for: String.self) { computer in
            WindowRoot(model: model, opening: computer.wrappedValue)
        }
    }
}

/// One window of the app: its places (Home, Fleet, Settings; This Computer
/// is the desktop's alone, since a phone or tablet opens computers and is
/// never opened), and what this window has open (`Workspace`).
///
/// With room (`workspace_room`: a tablet's window, a folding phone opened
/// out) it is the desktop's: the sidebar or its rail, and beside it a page
/// or what is open. A phone, a narrow Split View and a fold stood up like a
/// laptop have the dock, and what is open covers the pages.
struct WindowRoot: View {
    @ObservedObject var model: AppModel
    @StateObject private var workspace: Workspace
    @StateObject private var posture = Posture()
    @ObservedObject private var appearance = Appearance.shared
    @ObservedObject private var quickOpen = QuickOpenInbox.shared
    /// The computer this window was opened for, by name.
    let opening: String?
    /// This window has opened what it was made for. Kept with the scene:
    /// a window iOS brings back after the app quit opens nothing by
    /// itself, so no computer is opened that nobody asked for just now.
    @SceneStorage("window.opened") private var openedBefore = false
    @State private var opened = false
    /// The on-screen keyboard is up: the dock stays under it, as a tab bar
    /// does.
    @State private var keyboardUp = false
    /// The window's room, whatever the keyboard covers of it.
    @State private var size = CGSize.zero

    /// The window is laid out as a tablet's.
    private var tablet: Bool {
        !StartView.shows(model)
            && workspaceRoom(width: Double(size.width), height: Double(size.height), fold: posture.fold)
    }

    init(model: AppModel, opening: String?) {
        self.model = model
        self.opening = opening
        _workspace = StateObject(wrappedValue: Workspace(app: model))
    }

    var body: some View {
        let tablet = tablet
        ZStack(alignment: .bottom) {
            if GalleryView.asked {
                GalleryView()
            } else if StartView.shows(model) {
                StartView()
            } else if tablet {
                TabletWindow(workspace: workspace, model: model, width: size.width) { page(beside: true) }
            } else {
                page(beside: false)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .modifier(DockRoom(on: !keyboardUp))
                if !keyboardUp {
                    // What scrolls under the dock ends there: nothing shows
                    // between it and the screen's foot.
                    DockScrim()
                    // Never across the crease of a phone held open as a book.
                    Dock(page: $workspace.page)
                        .padding(.horizontal, Tokens.Dock.sides)
                        .padding(.bottom, Kit.dockClearance - Tokens.Dock.height)
                        .keptOffCrease(posture)
                        // Its place is from the screen's foot.
                        .ignoresSafeArea(.container, edges: .bottom)
                }
            }
        }
        // What a flow did floats over the page and leaves by itself: it never
        // moves the cards under a finger.
        .overlay(alignment: .top) {
            if !GalleryView.asked {
                NoticeStack(board: model.notices) { model.start($0.flow) }
                    .overPicture(tablet && workspace.pictureInFront)
            }
        }
        .background {
            Color.clear.onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
                .ignoresSafeArea(.keyboard)
        }
        .modifier(FleetWatch(model: model, workspace: workspace, quickOpen: quickOpen))
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            keyboardUp = true
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
            keyboardUp = false
        }
        .tint(Kit.text)
        .environmentObject(model)
        .environmentObject(posture)
        .environmentObject(workspace)
        .environmentObject(appearance)
        .environmentObject(quickOpen)
        // A widget or a shortcut asking for a computer or group: it opens
        // in the window the link came to, among what that window has open.
        .onOpenURL { url in
            model.windowTouched(workspace.id)
            #if DEBUG
                // `paceremote://debug/page/fleet` goes to a page, or opens
                // the palette, for a rig that cannot tap.
                if url.host == "debug", url.pathComponents.dropFirst().first == "page" {
                    switch url.lastPathComponent {
                    case "fleet": workspace.go(.fleet)
                    case "settings": workspace.go(.settings)
                    case "palette": workspace.finding = true
                    default: workspace.go(.home)
                    }
                    return
                }
                // `paceremote://debug/tailscale?press=sign-in` opens Settings,
                // Tailscale and presses that button, for a rig that cannot tap.
                if url.host == "debug", url.path == "/tailscale" {
                    model.start(.tailscale)
                    if let press = URLComponents(url: url, resolvingAgainstBaseURL: false)?
                        .queryItems?.first(where: { $0.name == "press" })?.value
                    {
                        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { model.sheet?.press(press) }
                    }
                    return
                }
            #endif
            // An admin device's join QR scanned from the system Camera app:
            // open the Join a Fleet confirmation sheet pre-filled.
            if let code = pairLinkIn(text: url.absoluteString) {
                model.start(.joinInvite(name: suggestMemberName(deviceName: UIDevice.current.name), code: code))
            } else if let link = guestLinkIn(text: url.absoluteString) {
                #if DEBUG
                    // `-PaceGuestAs Sam` opens the invite at once as Sam,
                    // for a rig that cannot type into the form.
                    if let name = UserDefaults.standard.string(forKey: "PaceGuestAs") {
                        let computer =
                            URLComponents(string: link)?.queryItems?.first { $0.name == "name" }?.value ?? "Computer"
                        model.guestOpening = AppModel.GuestOpening(computer: computer, link: link, name: name)
                        return
                    }
                #endif
                // An invite to be someone's guest: Join as a Guest, with it.
                model.start(.joinAsGuest(link: link))
            } else if quickLink(url: url.absoluteString) != nil {
                quickOpen.take(url)
            } else {
                // A link of ours that didn't come through whole (cut short
                // in a message, a character lost): said, never ignored.
                Haptic.error()
                model.problem = brokenLinkWords(url)
            }
        }
        .modifier(AppearanceRoot(appearance: appearance))
        .background(WindowTouches { model.windowTouched(workspace.id) })
        .background(PostureProbe(posture: posture))
        // What was open when the app last closed comes back behind the pages.
        .task(id: model.device == nil) { workspace.restoreOpen() }
        // Keep the foreground Admin Unlock countdown live on every page.
        .task(id: model.adminUnlocked) {
            while model.adminUnlocked && !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 30_000_000_000)
                model.refreshAdminUnlock()
            }
        }
        .fullScreenCover(
            isPresented: Binding(
                get: { workspace.shown && !tablet },
                // A window that gained room lets the cover go, and what is
                // open shows beside the sidebar.
                set: { if !$0, !self.tablet { workspace.shown = false } }),
            onDismiss: model.reload
        ) {
            WorkspaceView(workspace: workspace, app: model)
                .environmentObject(model)
                .environmentObject(workspace)
                .environmentObject(posture)
                .modifier(AppearanceRoot(appearance: appearance))
        }
        // Flow sheets (Add, Permissions, Tailscale, Recovery…) open from
        // every page, at the window's root. (Over an open screen that covers
        // the pages, WorkspaceView presents them instead.)
        .sheet(item: workspace.shown && !tablet ? .constant(nil) : model.sheet(in: workspace.id)) { walk in
            FlowSheet(walk: walk).kitSheet().environmentObject(posture)
        }
        .sheet(item: $workspace.settingAddress) { host in
            SetAddressView(host: host).kitSheet().environmentObject(model)
        }
        .sheet(isPresented: $workspace.finding) {
            PaletteView(workspace: workspace, model: model).kitSheet()
        }
        .alert(
            model.explain?.title ?? "",
            isPresented: Binding(get: { front && model.explain != nil }, set: { if !$0 { model.explain = nil } })
        ) {
            Button("Close", role: .cancel) {}
        } message: {
            Text(model.explain?.text ?? "")
        }
        .confirmationDialog(
            leaveAsk?.title ?? "", isPresented: Binding(get: { front && model.leaving }, set: { model.leaving = $0 }),
            titleVisibility: .visible
        ) {
            // A fleet of this device alone loses nothing by it.
            Button(leaveAsk?.button ?? "", role: leaveAsk?.danger == false ? nil : .destructive) { model.leaveFleet() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(leaveAsk?.text ?? "")
        }
        .onAppear {
            appearance.apply()
            applyTestingOrientation()
            if model.frontWindow == nil { model.windowTouched(workspace.id) }
            guard !opened else { return }
            opened = true
            NSLog(
                "window: opened%@, %d open", opening.map { " for \($0)" } ?? "",
                UIApplication.shared.connectedScenes.filter { $0.session.role == .windowApplication }.count)
            #if DEBUG
                ExternalDisplay.shared.standInIfAsked()
            #endif
            var names = openedBefore ? [] : opening.map { [$0] } ?? []
            openedBefore = true
            #if DEBUG
                // `-PaceOpen studio,server` opens those computers' screens
                // at launch, as Open All would, for a walk through the
                // layouts without the taps.
                if opening == nil, let asked = UserDefaults.standard.string(forKey: "PaceOpen") {
                    names = asked.split(separator: ",").map(String.init)
                }
            #endif
            let hosts = names.compactMap { name in model.hosts.first { $0.name == name } }
            if hosts.count > 1 { workspace.openAll(hosts) } else if let host = hosts.first { workspace.open(host) }
        }
    }

    /// This window was touched last: what the app asks is asked here.
    private var front: Bool { model.frontWindow == nil || model.frontWindow == workspace.id }

    /// Leave the Fleet's question, in the core's words: what leaving costs
    /// from here, and whether that is drawn as danger.
    private var leaveAsk: LeaveAsk? { model.leaving ? model.device?.leaveAsk() : nil }

    @ViewBuilder private func page(beside: Bool) -> some View {
        switch workspace.page {
        case .home: HomeView(beside: beside)
        case .fleet: FleetView(beside: beside)
        case .settings: SettingsView()
        }
    }
}

/// The page's ground from the dock's middle to the screen's foot.
private struct DockScrim: View {
    var body: some View {
        VStack(spacing: 0) {
            LinearGradient(
                colors: [Kit.background.opacity(0), Kit.background], startPoint: .top, endPoint: .bottom
            )
            .frame(height: Tokens.Dock.height / 2)
            Kit.background.frame(height: Kit.dockClearance - Tokens.Dock.height / 2)
        }
        .ignoresSafeArea(.container, edges: .bottom)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Keeps a page's last row clear of the dock: it ends `dockClearance` above
/// the screen's foot, whatever the safe area there.
private struct DockRoom: ViewModifier {
    let on: Bool
    @State private var foot: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .environment(\.dockInset, on ? max(0, Kit.dockClearance - foot) : 0)
            .background {
                Color.clear.onGeometryChange(for: CGFloat.self) { $0.safeAreaInsets.bottom } action: { foot = $0 }
                    .ignoresSafeArea(.keyboard)
            }
    }
}

/// What a window does for the fleet while its pages show, whichever page is
/// in front: checks the computers, and opens what a flow, a link or a
/// shortcut asked for.
private struct FleetWatch: ViewModifier {
    @ObservedObject var model: AppModel
    @ObservedObject var workspace: Workspace
    @ObservedObject var quickOpen: QuickOpenInbox

    private var front: Bool { model.frontWindow == nil || model.frontWindow == workspace.id }

    func body(content: Content) -> some View {
        content
            .onAppear(perform: model.reload)
            // While a page shows, or a tablet's sidebar, the lamps stay true,
            // and a knock is heard.
            .task {
                await model.checkHosts()
                while !Task.isCancelled {
                    try? await Task.sleep(nanoseconds: UInt64(checkEveryMs()) * 1_000_000)
                    if !workspace.shown || (workspace.room && !workspace.view.fullScreen),
                        UIApplication.shared.applicationState == .active
                    {
                        await model.checkHosts()
                    }
                }
            }
            .task(id: model.hosts.count) { await model.checkTailnetKey() }
            // A widget or shortcut named a computer or group: straight into it.
            .task(id: quickOpen.waiting) { await openQuickLink() }
            // A join or a new roster brought other computers: check them too.
            .onChange(of: model.hosts.map(\.address)) { _, _ in Task { await model.checkHosts() } }
            // A computer this device was let in to as a guest.
            .onChange(of: model.guestOpening) { _, guest in
                guard let guest, front else { return }
                model.guestOpening = nil
                // A new visit: the last one's end is no longer the news.
                model.visitEnded = nil
                afterSheet { workspace.openGuest(computer: guest.computer, link: guest.link, name: guest.name) }
            }
            // What a flow asked to open: one computer (Add's first check), or
            // a group's (Open All); in the window the flow was started from.
            .onChange(of: model.opening) { _, opening in
                guard let opening, front else { return }
                model.opening = nil
                let hosts = opening.computers.compactMap { name in model.hosts.first { $0.name == name } }
                guard let first = hosts.first else { return }
                // Open All opens them at once: side by side on an iPad, behind
                // the first on a phone.
                afterSheet { if opening.group != nil { workspace.openAll(hosts) } else { workspace.open(first) } }
            }
    }

    /// A sheet that asked for it is on its way out: once it has gone.
    private func afterSheet(_ act: @escaping () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + (model.sheet == nil ? 0 : 0.6), execute: act)
    }

    /// What a widget or shortcut asked for. A computer opens at once, as its
    /// card would; Open All needs to know who is awake, so it waits for one
    /// check.
    private func openQuickLink() async {
        // In the window the link came to, among what that window has open: a
        // computer beside the others, a group side by side on an iPad.
        guard front, let link = quickOpen.waiting else { return }
        quickOpen.waiting = nil
        model.reload()
        switch link.kind {
        case .computer:
            guard let host = model.hosts.first(where: { $0.name == link.name }) else {
                model.problem = quickLinkMissing(link: link)
                return
            }
            workspace.open(host)
        case .group:
            guard model.groups.contains(where: { $0.name == link.name }) else {
                model.problem = quickLinkMissing(link: link)
                return
            }
            await model.checkHosts()
            openAll(link.name)
        }
    }

    /// Open All for a group: the flow says which of its computers open and
    /// which are not ready, and asks for the ready ones to be opened.
    private func openAll(_ group: String) {
        let page = homePage(
            devices: model.devices, now: workspace.now, groups: model.groups.map(\.name),
            view: HomeChoice(group: group, tries: true))
        if let all = page.openAll {
            model.start(all.flow)
            return
        }
        // Fewer than two are ready: the one there is, and what is missing.
        let cards = [page.lead].compactMap { $0 } + page.cards
        let ready = cards.filter { $0.lamp == .live }
        model.start(
            .connectAll(
                group: group, ready: ready.map(\.name),
                notReady: cards.filter { $0.lamp != .live }.map { "\($0.label) (\($0.status.lowercased()))" }))
    }
}

/// What to say of a `paceremote:` link that can't be read, by what it
/// was meant to be.
private func brokenLinkWords(_ url: URL) -> String {
    switch url.host?.lowercased() {
    case "guest":
        return "That invite link is incomplete or damaged. Ask whoever sent it for it again, or paste all of it under Join as a Guest."
    case "pair":
        return "That join link is incomplete or damaged. Scan the code on your admin device again, or type the code it shows."
    default:
        return "Pace Remote can't open that link: it's incomplete, or from a newer version."
    }
}

/// Gives a display plugged into an iPad a scene of its own
/// (`ExternalDisplay`); every other scene is SwiftUI's.
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        BackgroundTransfers.shared.register()
        GuestNotifications.shared.register()
        return true
    }

    func application(
        _ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: nil, sessionRole: session.role)
        if session.role == .windowExternalDisplayNonInteractive {
            configuration.delegateClass = ExternalDisplayScene.self
        }
        return configuration
    }
}

/// Testing aid: launched with `-PaceInterfaceOrientation landscape` (or
/// `portrait`), the app turns itself to that orientation, for simulators
/// that cannot be rotated from the command line; with
/// `-PaceOrientationDelay 20` it waits that many seconds first, to turn
/// during a session.
@MainActor
private func applyTestingOrientation() {
    let wanted: UIInterfaceOrientationMask
    switch UserDefaults.standard.string(forKey: "PaceInterfaceOrientation") {
    case "landscape": wanted = .landscapeRight
    case "portrait": wanted = .portrait
    default: return
    }
    let delay = UserDefaults.standard.double(forKey: "PaceOrientationDelay")
    DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: wanted)) { error in
                NSLog("orientation: %@", error.localizedDescription)
            }
        }
    }
}

/// This device, its fleet and its hosts. The Rust core keeps all of it;
/// this only mirrors it for SwiftUI and runs the core's blocking calls off
/// the main thread.
@MainActor
final class AppModel: ObservableObject {
    let device: Device?
    /// Why the device could not be opened, if it could not.
    let startupError: String?
    @Published private(set) var hosts: [HostEntry] = []
    /// The fleet's groups (Home, Lab), in the roster's order, each with
    /// its computers by name.
    @Published private(set) var groups: [FleetGroup] = []
    @Published private(set) var fleet: FleetStatus = .local
    @Published var problem: String?
    /// The built-in Tailscale's key expires soon, or has: said on the
    /// Fleet page.
    @Published private(set) var keyWarning: TailnetKeyWarning?
    /// The fleet removed this device (or replaced it), proved by a roster
    /// its root key signed; nil while it is a member.
    @Published private(set) var removal: FleetRemoval?
    /// Settings' Permissions row: how the permissions this app uses stand.
    @Published private(set) var permissions: PermissionsSummary?
    /// Every device of the fleet as the core knows it, with each computer's
    /// last picture: what Home, the sidebar and the Fleet table are made
    /// from (`Workspace.now` says how each stands).
    @Published private(set) var devices: [FleetDevice] = []
    /// What stands under the Fleet page's table.
    @Published private(set) var panels: FleetPanels?
    /// Each group's menu, by its name.
    @Published private(set) var groupMenus: [String: GroupMenu] = [:]
    /// Settings' Keep Last Pictures.
    @Published private(set) var keepsPictures = true
    /// What each host said to the last check, by address; a host not in
    /// it has not been checked yet.
    @Published private(set) var checks: [String: HostCheck] = [:]
    /// Leave the Fleet was chosen: asked first.
    @Published var leaving = false
    /// Why something pressed can't be done now, for an alert.
    @Published var explain: Explanation?
    /// The computers whose card opens a terminal when pressed, by name: a
    /// server with no desktop, say. Their screen is in the card's menu.
    @Published var terminalFirst = Set(
        (UserDefaults.standard.string(forKey: "card.terminalFirst") ?? "").split(separator: "\n").map(String.init))
    {
        didSet { UserDefaults.standard.set(terminalFirst.sorted().joined(separator: "\n"), forKey: "card.terminalFirst") }
    }
    /// The group Home shows, by name; empty for every computer.
    @Published var homeGroup = UserDefaults.standard.string(forKey: "fleet.group") ?? "" {
        didSet { UserDefaults.standard.set(homeGroup, forKey: "fleet.group") }
    }
    /// Reconnect was pressed, and its check is not back yet.
    @Published private(set) var reconnecting = false
    @Published private(set) var checking = false
    /// A check was asked for while one ran: run once more after it.
    private var checkAgain = false
    /// Computers being woken now, by name.
    @Published private(set) var waking: Set<String> = []
    /// The notices over the Fleet page: what a flow did (brand/README.md,
    /// "Notice and Banner").
    let notices = NoticeBoard()
    /// The fleet as an admin device sees it; nil out of a fleet.
    @Published private(set) var managed: ManagedFleet?
    /// The flow shown as a sheet (Add, Remove, the recovery code…).
    @Published var sheet: Walk?
    /// First run, while this device is in no fleet: the flow the Fleet
    /// page draws.
    @Published private(set) var setup: Walk?
    /// A guest's visit that ended on this device: the core's words for it,
    /// and the invite's link for Join Again.
    @Published var visitEnded: (words: VisitEnded, link: String)?
    /// Flows with nothing to draw, while they run (waking a computer, a
    /// change to a group), and the computer each one wakes.
    private var quiet: [(walk: Walk, waking: String?)] = []
    /// Flows whose sheet closed that still listen: Invite a Guest while an
    /// invite asks first.
    private var listening: [Walk] = []
    /// What the Fleet page's own buttons start, what it says for as long
    /// as it is true, and what each member's menu offers: read with the
    /// fleet, in the core's words.
    @Published private(set) var fleetMenu: FleetMenu?
    @Published private(set) var fleetNotices: [FleetNotice] = []
    @Published private(set) var menus: [String: MemberMenu] = [:]
    /// What a flow asked to open: one computer, or a group's.
    @Published var opening: Opening?
    /// A computer this device was let in to as a guest (Join as a Guest),
    /// to open in the window the flow was started from.
    @Published var guestOpening: GuestOpening?
    /// The window touched last, by its workspace's id: where a flow's
    /// sheet shows and what it asks to open opens, and, among several
    /// windows, the one whose screen in front has the keys.
    @Published private(set) var frontWindow: UUID?
    /// The window the flow in `sheet` was started from.
    private(set) var sheetWindow: UUID?
    private var workspaces: [WeakWorkspace] = []

    private struct WeakWorkspace {
        weak var workspace: Workspace?
    }

    /// A window's workspace, to tell when another window takes the keys.
    func register(_ workspace: Workspace) {
        workspaces.removeAll { $0.workspace == nil }
        workspaces.append(WeakWorkspace(workspace: workspace))
    }

    /// A touch landed in this window.
    func windowTouched(_ id: UUID) {
        guard frontWindow != id else { return }
        frontWindow = id
        for entry in workspaces { entry.workspace?.refresh() }
    }

    /// The flow to draw as a sheet in this window: the one it started.
    func sheet(in window: UUID) -> Binding<Walk?> {
        Binding(
            get: { self.sheetWindow == nil || self.sheetWindow == window ? self.sheet : nil },
            set: { self.sheet = $0 })
    }
    /// Join Again, on a device its fleet removed: first run goes on at
    /// once, with a new code.
    var rejoin = false

    struct Opening: Equatable {
        /// The group, for Open All.
        var group: String?
        var computers: [String]
    }
    /// Starts what a button is for, or says why it can't now: a touch screen
    /// has no tooltip.
    func startOrExplain(_ entry: FlowEntry) {
        if entry.enabled {
            start(entry.flow)
        } else {
            explain = Explanation(title: entry.label, text: entry.why)
        }
    }

    /// A title and a sentence, for an alert.
    struct Explanation: Equatable {
        var title: String
        var text: String
    }
    /// A computer outside this device's fleet, with the invite that lets
    /// this device in and the name it gave.
    struct GuestOpening: Equatable {
        var computer: String
        var link: String
        var name: String
    }
    /// Where the fleet's root key is kept: the Keychain.
    private var keychain: RootKeyKeychain?
    /// Whether the foreground Admin Unlock session is currently open.
    @Published var adminUnlocked = false
    /// Minutes remaining in the active Admin Unlock session, or nil when locked.
    @Published var adminUnlockMinutes: Int?
    /// Fleet notices the person explicitly dismissed (by `dismissAs` key).
    @Published private(set) var dismissedNotices: Set<String> = Set(
        UserDefaults.standard.stringArray(forKey: "fleet.dismissedNotices") ?? []
    )

    func dismissNotice(_ key: String) {
        dismissedNotices.insert(key)
        UserDefaults.standard.set(Array(dismissedNotices), forKey: "fleet.dismissedNotices")
    }

    func refreshAdminUnlock() {
        let mins = keychain?.remainingMinutes
        adminUnlockMinutes = mins
        adminUnlocked = mins != nil
    }

    func lockAdmin() {
        keychain?.forget()
        adminUnlocked = false
        adminUnlockMinutes = nil
    }

    /// Asks for Face ID or the passcode now, so the fleet changes that
    /// follow (within Admin Unlock's time) don't each ask.
    func unlockAdmin() {
        guard let keychain else { return }
        Task {
            let ok = await Task.detached { (try? keychain.unlock()) != nil }.value
            if ok { Haptic.success() }
            refreshAdminUnlock()
        }
    }


    init() {
        // Copies the last run looked at, shared or sent: nothing is using
        // them now.
        FilesModel.sweepCopies()
        #if DEBUG
            // A simulator's network is its Mac's, Tailscale and all: this
            // stands in for a phone where Tailscale is not connected.
            if UserDefaults.standard.bool(forKey: "PaceNoTailnet") { pretendNoTailnet(on: true) }
        #endif
        // The Tailscale built into the app, for the core to start when
        // its person chose it; and the fleet's computers on this network.
        BuiltInTailnet.install()
        LanBrowser.shared.start()
        do {
            let dir = try AppModel.dataDirectory()
            let device = try Device.open(dataDir: dir.path)
            self.device = device
            self.startupError = nil
            let keychain = RootKeyKeychain(name: dir.lastPathComponent)
            keychain.onStateChanged = { [weak self] _ in
                Task { @MainActor [weak self] in self?.refreshAdminUnlock() }
            }
            AdminUnlockChoice.shared.onChanged = { [weak self] window in
                if window == .askEveryTime {
                    self?.lockAdmin()
                } else {
                    self?.refreshAdminUnlock()
                }
            }
            self.keychain = keychain
            device.setRootStore(store: keychain)
            // What the flows call this device: "this phone", "This iPad".
            device.callIt(word: ThisDevice.word, title: ThisDevice.title)
            // The permissions this app uses, measured now and each time it
            // comes back (from Settings, most often).
            NotificationCenter.default.addObserver(
                forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in self?.measurePermissions() }
            }
            // The app may have become active before this was watched: an
            // invite asks for notifications by what was measured.
            measurePermissions()
            #if DEBUG
                // A simulator's Mac may turn callers away at its firewall:
                // `-PaceListenAt 127.0.0.1:50607` has this device wait to
                // join, and offer the fleet's key, there instead of at its
                // tailnet address (docs/phone-apps.md, "Trying the Flows").
                if let at = UserDefaults.standard.string(forKey: "PaceListenAt"), !at.isEmpty {
                    try? device.standInListen(address: at)
                }
                // `-PaceSoundTap tap.raw` keeps a copy of every sample the
                // sound hands the device, in the app's temporary folder,
                // for `scripts/sound-quality.py` (docs/performance.md, "Sound").
                if let tap = UserDefaults.standard.string(forKey: "PaceSoundTap"), !tap.isEmpty {
                    setenv("PACE_SOUND_TAP", FileManager.default.temporaryDirectory.appendingPathComponent(tap).path, 1)
                }
                // `-PaceSmoothPresent YES` or `NO` paces pictures to the
                // refresh, or not, whatever the preset, to compare.
                if UserDefaults.standard.object(forKey: "PaceSmoothPresent") != nil {
                    let on = UserDefaults.standard.bool(forKey: "PaceSmoothPresent")
                    setenv("PACE_SMOOTH_PRESENT", on ? "1" : "0", 1)
                }
            #endif
            // A knock while the app is out of sight is a notification:
            // an invite's sheet stops saying it itself, and the time iOS
            // gives an app that leaves is taken while one waits.
            GuestNotifications.shared.model = self
            NotificationCenter.default.addObserver(
                forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.leftScreen()
                    self?.finishPictures()
                }
            }
            NotificationCenter.default.addObserver(
                forName: UIApplication.willResignActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.leavingScreen() }
            }
            device.watchLastPictures(
                listener: PicturesChanged { [weak self] in
                    Task { @MainActor [weak self] in self?.picturesChanged() }
                })
            NotificationCenter.default.addObserver(
                forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.cameBack() }
            }
            // Leaving the app or locking the phone locks the foreground Admin
            // Unlock session immediately.
            for name in [
                UIApplication.didEnterBackgroundNotification,
                UIApplication.protectedDataWillBecomeUnavailableNotification,
            ] {
                NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) {
                    [weak keychain] _ in keychain?.forget()
                }
            }
            reload()
        } catch {
            self.device = nil
            self.startupError = AppModel.describe(error)
        }
    }

    /// Where the fleet, the host list and the note of where this device's
    /// key is kept live: the app's own Application Support folder,
    /// encrypted while the phone is locked after a restart and left out of
    /// backups. The key itself is in the Secure Enclave
    /// (`pace_network::keystore`): the folder holds only what finds it again
    /// on this device.
    static func dataDirectory() throws -> URL {
        let base = try FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask,
            appropriateFor: nil, create: true)
        var name = "pace-remote"
        #if DEBUG
            // `-PaceDataDir demo` keeps a second, separate state (its own key,
            // fleet and computers), for screenshots with example names.
            if let other = UserDefaults.standard.string(forKey: "PaceDataDir"), !other.isEmpty {
                name += "-\(other)"
            }
        #endif
        var dir = base.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(
            at: dir, withIntermediateDirectories: true,
            attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try dir.setResourceValues(values)
        return dir
    }

    nonisolated static func describe(_ error: Error) -> String {
        if case let ClientError.Failed(message) = error { return message }
        if case let ClientError.Unavailable(title, detail) = error { return "\(title). \(detail)" }
        return error.localizedDescription
    }


    /// Where this device's key is kept, in the core's own words: in the
    /// Secure Enclave, sealed by it, or a file with the reason.
    var keyStorage: String { device?.keyStorage() ?? "" }

    var inFleet: Bool {
        if case .member = fleet { return true }
        return false
    }

    /// Reads the host list and fleet again: after a session (its fleet
    /// exchange may have brought a newer roster), a join or a sync.
    func reload() {
        guard let device else { return }
        hosts = device.hostEntries()
        groups = device.fleetGroups()
        fleet = device.fleetStatus()
        managed = device.managedFleet()
        removal = device.removal()
        fleetMenu = device.fleetMenu()
        fleetNotices = device.fleetNotices()
        permissions = device.permissionsSummary()
        devices = device.fleetDevices()
        panels = inFleet ? device.fleetPanels() : nil
        groupMenus = Dictionary(
            groups.map { ($0.name, device.groupMenu(group: $0.name)) }, uniquingKeysWith: { a, _ in a })
        keepsPictures = device.keepsLastPictures()
        let awake = hosts.filter { if case .ready = checks[$0.address]?.reach { return true } else { return false } }
        menus = device.memberMenus(awake: awake.map(\.name), waking: Array(waking))
        publishQuickTargets()
        // In no fleet: first run, the flow the Fleet page draws.
        if !inFleet, removal == nil, startupError == nil {
            if setup == nil {
                let walk = Walk(device: device, kind: .setup(name: suggestMemberName(deviceName: UIDevice.current.name)), model: self)
                setup = walk
                walk.refresh()
                if rejoin {
                    rejoin = false
                    walk.press("join")
                }
            }
        } else if let walk = setup {
            setup = nil
            walk.close()
        }
    }

    // MARK: Last Pictures

    /// A picture was kept or deleted: the cards read it again.
    private func picturesChanged() {
        guard let device else { return }
        Task {
            let now = await Task.detached { device.lastPictures() }.value
            for i in devices.indices { devices[i].picture = now[devices[i].name] }
        }
    }

    /// Settings' Keep Last Pictures: off deletes them all at once.
    func setKeepsPictures(_ on: Bool) {
        guard let device else { return }
        keepsPictures = on
        Task {
            do {
                try await Task.detached { try device.setKeepsLastPictures(on: on) }.value
            } catch {
                explain = Explanation(title: switchWords(kind: .lastPictures).label, text: AppModel.describe(error))
            }
            keepsPictures = device.keepsLastPictures()
        }
    }

    /// The app is about to leave the screen: each picture in view is taken
    /// while the system still lets the app use its graphics.
    private func leavingScreen() {
        for entry in workspaces { entry.workspace?.keepPictures() }
    }

    /// Out of sight, the pictures on their way are written before iOS
    /// suspends the app.
    private func finishPictures() {
        guard let device else { return }
        var time = UIBackgroundTaskIdentifier.invalid
        let end = {
            guard time != .invalid else { return }
            UIApplication.shared.endBackgroundTask(time)
            time = .invalid
        }
        time = UIApplication.shared.beginBackgroundTask(withName: "Last pictures") { MainActor.assumeIsolated(end) }
        Task {
            await Task.detached { PictureTaker.finish(device) }.value
            end()
        }
    }

    // MARK: Flows

    /// Starts one of the fleet's flows (`FlowView.swift`): as a sheet, or,
    /// for one with nothing to draw, in the background, its effects saying
    /// everything.
    func start(_ kind: FlowKind) {
        guard let device else { return }
        switch kind {
        case let .wake(computer):
            guard waking.insert(computer).inserted else { return }
            run(Walk(device: device, kind: kind, model: self), waking: computer)
        case .setInGroup, .connectAll:
            run(Walk(device: device, kind: kind, model: self), waking: nil)
        default:
            // An invite's sheet again: the walk kept listening for it stops.
            if case let .inviteGuest(computer) = kind {
                for walk in listening where walk.inviteFor == computer { stopListening(walk) }
            }
            let walk = Walk(device: device, kind: kind, model: self)
            sheetWindow = frontWindow
            sheet = walk
            walk.refresh()
        }
    }

    /// A sheet closed on a flow that still listens: it is kept, to say what
    /// it hears in a notice.
    func keepListening(_ walk: Walk) {
        walk.listening = true
        // Out of sight: what it hears is said in a notice now.
        walk.flow.setShown(shown: false)
        listening.append(walk)
    }

    /// It listens no more, or another took its place: let it go.
    func stopListening(_ walk: Walk) {
        listening.removeAll { $0 === walk }
        noticeFrom = noticeFrom.filter { $0.value !== walk }
        walk.close()
        if !anyListening { GuestNotifications.shared.endGrace() }
    }

    /// An invite that asks first waits: its sheet, or one kept closed.
    private var anyListening: Bool {
        (listening + [sheet].compactMap { $0 }).contains { $0.flow.listens() }
    }

    /// The app left the screen: an invite's open sheet no longer shows its
    /// knocks, so they are said as notifications, for as long as iOS lets
    /// the app run.
    func leftScreen() {
        if let walk = sheet, walk.flow.listens() {
            walk.flow.setShown(shown: false)
            walk.refresh()
        }
        GuestNotifications.shared.left(listening: anyListening)
    }

    /// The app is in front again: the sheet shows its own knocks.
    func cameBack() {
        GuestNotifications.shared.endGrace()
        if let walk = sheet, walk.flow.listens() {
            walk.flow.setShown(shown: true)
            walk.refresh()
        }
    }

    /// The walk that said each notice with answers a notification can
    /// press, by its key.
    private var noticeFrom: [String: Walk] = [:]

    /// A notification's Let In or Turn Away (`press`), or a tap on it
    /// (empty): pressed on the walk that said it while it still listens,
    /// else Invite a Guest opens for its computer, to answer there.
    func answerNotice(key: String, press: String) {
        if let walk = noticeFrom.removeValue(forKey: key), walk.flow.listens(), !press.isEmpty {
            walk.flow.press(id: press)
            walk.refresh()
            return
        }
        var computer = String(key.dropFirst("guest-asking:".count))
        if let colon = computer.lastIndex(of: ":") { computer = String(computer[..<colon]) }
        let name = hosts.first { $0.name.caseInsensitiveCompare(computer) == .orderedSame }?.name ?? computer
        start(.inviteGuest(computer: name))
    }

    private func run(_ walk: Walk, waking: String?) {
        quiet.append((walk, waking))
        walk.refresh()
    }

    /// A flow is over: a quiet one is let go.
    func finished(_ walk: Walk) {
        guard let at = quiet.firstIndex(where: { $0.walk === walk }) else { return }
        let (_, name) = quiet.remove(at: at)
        walk.close()
        if let name {
            waking.remove(name)
            reload()
        }
    }

    /// Measures the permissions this app uses and hands them to the core,
    /// which the Permissions page and its Settings row read.
    func measurePermissions() {
        guard let device else { return }
        let grants = device.appPermissions()
        Task { @MainActor [weak self] in
            let measured = await AppPermissions.measure(grants)
            device.setPermissions(measured: measured)
            self?.permissions = device.permissionsSummary()
            self?.fleetNotices = device.fleetNotices()
        }
    }

    /// Does what a flow asked of the app.
    func perform(_ effect: Effect, from walk: Walk? = nil) {
        switch effect {
        case let .notice(notice):
            switch notice.tone {
            case .danger:
                // Errors are not notices: what failed is a banner.
                Haptic.error()
                problem = [notice.title, notice.detail].filter { !$0.isEmpty }.joined(separator: ". ")
            case .live:
                Haptic.success()
                notices.show(notice)
            case .warning:
                Haptic.warning()
                notices.show(notice)
            case .good, .working: notices.show(notice)
            }
        case let .notify(notice):
            Haptic.warning()
            notices.show(notice)
            if let walk, !notice.answers.isEmpty { noticeFrom[notice.key] = walk }
            // Out of sight: the system's own notification says it.
            GuestNotifications.shared.post(notice)
        case let .withdraw(key):
            // The walk that said it stays noted: coming back to the app
            // withdraws a knock just before its notification's answer
            // arrives.
            notices.withdraw(key)
            GuestNotifications.shared.withdraw(key)
        case .reload:
            reload()
            Task { await checkHosts() }
        case let .open(computer):
            opening = Opening(group: nil, computers: [computer])
        case let .openAll(group, computers):
            opening = Opening(group: group, computers: computers)
        case let .start(flow):
            start(flow)
        case let .openGuest(computer, link, name):
            guestOpening = GuestOpening(computer: computer, link: link, name: name)
        case let .openLink(url):
            if let url = URL(string: url) { UIApplication.shared.open(url) }
        case let .openSettings(_, url):
            // This app's own page of Settings: iOS opens no other.
            let place = url.isEmpty ? UIApplication.openSettingsURLString : url
            if let url = URL(string: place) { UIApplication.shared.open(url) }
        case let .listen(kind):
            // A knock a check heard: kept as a sheet closed on a flow that
            // listens is, saying it in a notice.
            guard let device else { return }
            let walk = Walk(device: device, kind: kind, model: self)
            keepListening(walk)
            walk.refresh()
        case let .askPermission(grant):
            Task { @MainActor [weak self] in
                await AppPermissions.ask(grant)
                self?.measurePermissions()
            }
        case let .share(text, _):
            // The share sheet: a password manager, Notes, Files, Print.
            presentShareSheet(text)
        case let .copy(text):
            UIPasteboard.general.string = text
        case .reveal:
            // No file manager to show a program in here.
            break
        case let .groupRenamed(from, to):
            // The list keeps showing a group it showed, under its new name.
            if homeGroup.caseInsensitiveCompare(from) == .orderedSame { homeGroup = to }
        }
    }

    /// This device is an admin device: it holds the root key.
    var manages: Bool { managed?.manages ?? false }



    func setAddress(of host: HostEntry, to address: String) {
        guard let device else { return }
        do {
            _ = try device.setFleetHostAddress(member: host.name, address: address)
            reload()
        } catch {
            problem = AppModel.describe(error)
        }
    }


    /// Asks every host whether it answers, for the lamps: on appear and
    /// on pull to refresh. Fleet hosts are asked for their roster on the
    /// way, so a newer one arrives too.
    /// Asks the built-in Tailscale when its key expires.
    func checkTailnetKey() async {
        guard let device else { return }
        var days: Int32?
        #if DEBUG
        // `-PaceKeyDays 3` stands in a number, to see the words.
        if UserDefaults.standard.object(forKey: "PaceKeyDays") != nil {
            days = Int32(UserDefaults.standard.integer(forKey: "PaceKeyDays"))
        }
        #endif
        let asked = days
        keyWarning = await Task.detached { device.tailnetKeyWarning(days: asked) }.value
    }

    func checkHosts() async {
        guard let device else { return }
        // Asked again while a check runs (an address set, a join): run once
        // more after it, so no host keeps what a check before the change
        // said of it.
        if checking {
            checkAgain = true
            return
        }
        checking = true
        repeat {
            checkAgain = false
            let results = await Task.detached { device.checkHosts() }.value
            checks = Dictionary(results.map { ($0.address, $0) }, uniquingKeysWith: { a, _ in a })
            // A guest knocking at one of them, wherever the invite was made.
            for effect in device.knocksHeard() { perform(effect) }
        } while checkAgain
        checking = false
        reconnecting = false
        reload()
        // A newer list may offer this device the fleet's key, or no longer
        // make it an admin device: the key kept here follows it, and the
        // core says so.
        if let said = await Task.detached(operation: { device.settleRootKey() }).value {
            reload()
            perform(said)
        }
    }

    /// Why the last check did not let this device in, in its words; nil
    /// when it did, or has not said.
    func refusal(of host: HostEntry) -> String? {
        if case let .refused(why) = checks[host.address]?.reach { return why }
        return nil
    }

    /// Why what needs the computer can't run now; nil while it may answer.
    func offlineWhy(of host: HostEntry) -> String? {
        if case .offline = checks[host.address]?.reach { return "\(host.label) is offline." }
        return nil
    }

    /// Reconnect, over a list that doesn't answer: checks them now.
    func reconnect() {
        reconnecting = true
        Task { await checkHosts() }
    }

    /// Whether `host`'s terminal and files can open, at which SSH port (0
    /// for the usual one), and why not in the desktop's words.
    func shell(of host: HostEntry) -> (port: UInt16, why: String?) {
        guard let said = checks[host.address] else { return (0, nil) }
        if said.servicesKnown, said.sshPort == nil { return (0, "SSH is off on \(host.label).") }
        return (said.sshPort ?? 0, nil)
    }

    func leaveFleet() {
        do {
            try device?.leaveFleet()
        } catch {
            problem = AppModel.describe(error)
        }
        reload()
    }
}

extension HostEntry: Identifiable {
    public var id: String { "fleet:\(name):\(address)" }
}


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

/// One window of the app: the desktop app's pages as the phone has them
/// (Fleet and Settings; This Computer is the desktop's alone, since a
/// phone or tablet opens computers and is never opened), and over them
/// what this window has open (`Workspace`).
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
    /// The page showing. The Fleet page is what opens a link, and draws
    /// the flows, so a link brings it forward.
    @State private var page = Page.fleet
    /// The on-screen keyboard is up: the bar stays under it, as a tab bar
    /// does.
    @State private var keyboardUp = false
    /// Why Add can't be used on this device, shown when its greyed tab is
    /// tapped: a touch screen has no tooltip.
    @State private var addWhy: String?
    @Environment(\.accent) private var accent

    private enum Page { case fleet, settings }

    init(model: AppModel, opening: String?) {
        self.model = model
        self.opening = opening
        _workspace = StateObject(wrappedValue: Workspace(app: model))
    }

    var body: some View {
        let showDock = !keyboardUp && model.setup == nil && model.removal == nil && !GalleryView.asked
        ZStack(alignment: .bottom) {
            Group {
                if GalleryView.asked {
                    GalleryView()
                } else if page == .fleet {
                    HostsView()
                } else {
                    SettingsView()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .environment(\.dockInset, showDock ? Kit.dockClearance : 0)

            if showDock {
                // Never across the crease of a phone held open as a book.
                pageBar.keptOffCrease(posture)
            }
        }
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
            page = .fleet
            #if DEBUG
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
        // From Shortcuts, which comes by no URL.
        .onChange(of: quickOpen.waiting) { _, link in
            if link != nil, model.frontWindow == nil || model.frontWindow == workspace.id { page = .fleet }
        }
        .modifier(AppearanceRoot(appearance: appearance))
        .background(WindowTouches { model.windowTouched(workspace.id) })
        .background(PostureProbe(posture: posture))
        // What was open when the app last closed comes back behind the pages.
        .task(id: model.device == nil) { workspace.restoreOpen() }
        // Keep the foreground Admin Unlock countdown live on both Fleet and Settings tabs.
        .task(id: model.adminUnlocked) {
            while model.adminUnlocked && !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 30_000_000_000)
                model.refreshAdminUnlock()
            }
        }
        .fullScreenCover(isPresented: $workspace.shown, onDismiss: model.reload) {
            WorkspaceView(workspace: workspace, app: model)
                .environmentObject(posture)
                .modifier(AppearanceRoot(appearance: appearance))
        }
        // Present flow sheets (Add, Permissions, Tailscale, Recovery…) at the
        // window root so they open from both Fleet and Settings tabs.
        // (Over an open screen, WorkspaceView presents them instead.)
        .sheet(item: workspace.shown ? .constant(nil) : model.sheet(in: workspace.id)) { walk in
            FlowSheet(walk: walk).kitSheet().environmentObject(posture)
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
                // at launch, as Connect All would, for a walk through the
                // layouts without the taps.
                if opening == nil, let asked = UserDefaults.standard.string(forKey: "PaceOpen") {
                    names = asked.split(separator: ",").map(String.init)
                }
            #endif
            let hosts = names.compactMap { name in model.hosts.first { $0.name == name } }
            if hosts.count > 1 { workspace.openAll(hosts) } else if let host = hosts.first { workspace.open(host) }
        }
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

extension WindowRoot {
    /// Floating capsule navigation dock at the foot of the window, with
    /// uniform 4-point inner padding and concentric capsule pills for the
    /// active tab.
    fileprivate var pageBar: some View {
        HStack(spacing: Kit.s4) {
            pageTab(.fleet, "Fleet", "square.grid.2x2")
            // On a device that isn't an admin it stays, greyed, and a tap
            // says why, as the desktop's tooltip does.
            if model.inFleet, model.removal == nil, let add = model.fleetMenu?.add {
                Button {
                    if add.enabled { model.start(add.flow) } else { addWhy = add.why }
                } label: {
                    dockLabel("plus.circle", add.label, size: 22, weight: .regular)
                    .foregroundStyle(Kit.text)
                    .frame(maxWidth: .infinity, minHeight: 52)
                    .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(PressStyle())
                .opacity(add.enabled ? 1 : Kit.disabledOpacity)
                .accessibilityShowsLargeContentViewer()
                .accessibilityLabel(add.label)
                .accessibilityHint(add.enabled ? "" : add.why)
                .alert(
                    add.label,
                    isPresented: Binding(get: { addWhy != nil }, set: { if !$0 { addWhy = nil } })
                ) {
                    Button("Close", role: .cancel) {}
                } message: {
                    Text(addWhy ?? "")
                }
            }
            pageTab(.settings, "Settings", "slider.horizontal.3")
        }
        .padding(Kit.s4)
        .frame(maxWidth: 360)
        .background {
            ZStack {
                Capsule(style: .continuous).fill(.ultraThinMaterial)
                Capsule(style: .continuous).fill(Kit.surface.opacity(0.76))
            }
        }
        .overlay {
            Capsule(style: .continuous).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1)
        }
        .floatingShadow()
        // As a tab bar: its words stop growing at the largest standard
        // size, and a long press shows the item large (below).
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isTabBar)
        .padding(.horizontal, Kit.s24)
        .padding(.top, Kit.s8)
        .padding(.bottom, Kit.s4)
    }

    /// A dock item's icon over its name, as one piece of text: the item is
    /// one element named once, not the symbol's own name ("Grid View") and
    /// the word again under it.
    private func dockLabel(_ symbol: String, _ name: String, size: CGFloat, weight: Font.Weight) -> some View {
        (Text(Image(systemName: symbol)).font(.system(size: size, weight: weight))
            + Text(verbatim: "\n")
            + Text(verbatim: name).font(TypeStyle.keyName.font))
            .multilineTextAlignment(.center)
            .lineSpacing(Kit.s2)
            .lineLimit(2)
            .fixedSize()
    }

    private func pageTab(_ tab: Page, _ name: String, _ symbol: String) -> some View {
        let on = page == tab
        return Button {
            guard !on else { return }
            Haptic.selection()
            withAnimation(Motion.animation(.state)) {
                page = tab
            }
        } label: {
            dockLabel(symbol, name, size: 20, weight: on ? .semibold : .regular)
            .foregroundStyle(on ? accent.text : Kit.muted)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background {
                if on {
                    Capsule(style: .continuous)
                        .fill(accent.soft)
                        .overlay(Capsule(style: .continuous).strokeBorder(Kit.border, lineWidth: Kit.border1))
                }
            }
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(PressStyle())
        .accessibilityShowsLargeContentViewer()
        .accessibilityLabel(name)
        .accessibilityAddTraits(on ? .isSelected : [])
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
    /// What each host said to the last check, by address; a host not in
    /// it has not been checked yet.
    @Published private(set) var reach: [String: Reach] = [:]
    /// What each computer last said when it answered here, by name: its
    /// card keeps it, with its age, while it does not answer.
    @Published private(set) var lastSeen: [String: LastSeen] = [:]
    /// Reconnect was pressed, and its check is not back yet.
    @Published private(set) var reconnecting = false
    /// The way each computer was last reached, where it labels something.
    @Published private(set) var ways: [String: String] = [:]
    @Published private(set) var checking = false
    /// A check was asked for while one ran: run once more after it.
    private var checkAgain = false
    /// What each fleet computer said it serves, by address, from the last
    /// check: whether it said, and its SSH port when SSH is on.
    @Published private(set) var ssh: [String: (known: Bool, port: UInt16?)] = [:]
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
        /// The group, for Connect All.
        var group: String?
        var computers: [String]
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
                MainActor.assumeIsolated { self?.leftScreen() }
            }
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
        let awake = hosts.filter { if case .ready = reach[$0.address] { return true } else { return false } }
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
            let shown = UserDefaults.standard.string(forKey: "fleet.group") ?? ""
            if shown.caseInsensitiveCompare(from) == .orderedSame {
                UserDefaults.standard.set(to, forKey: "fleet.group")
            }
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
            if lastSeen.isEmpty { lastSeen = await Task.detached { device.lastSeen() }.value }
            let results = await Task.detached { device.checkHosts() }.value
            reach = Dictionary(results.map { ($0.address, $0.reach) }, uniquingKeysWith: { a, _ in a })
            // A guest knocking at one of them, wherever the invite was made.
            for effect in device.knocksHeard() { perform(effect) }
            lastSeen = await Task.detached { device.lastSeen() }.value
            ways = Dictionary(results.map { ($0.address, $0.way) }, uniquingKeysWith: { a, _ in a })
            ssh = Dictionary(
                results.map { ($0.address, (known: $0.servicesKnown, port: $0.sshPort)) }, uniquingKeysWith: { a, _ in a })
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
        if case let .refused(why) = reach[host.address] { return why }
        return nil
    }

    /// Where a host sorts in the list: Ready first, then those that need
    /// a step (Not Admitted), those not known yet, and Offline last.
    func rank(of host: HostEntry) -> Int {
        switch reach[host.address] {
        case .ready: return 0
        case .refused: return 1
        case nil: return 2
        case .offline: return 3
        }
    }

    /// Every word `status(of:)` gives but the names of devices a computer
    /// is open on: a card's status keeps room for the longest.
    static let statusWords = ["Checking", "Not Checked", "Ready", "Offline", "Not Admitted", "Waking"]

    /// The lamp and word for a host in the list.
    func status(of host: HostEntry) -> (LampKind, String) {
        if waking.contains(host.name) { return (.warning, "Waking") }
        switch reach[host.address] {
        case nil: return (.idle, checking ? "Checking" : "Not Checked")
        case let .ready(openOn, guests):
            // Other devices, or guests, have it open: opening it joins them.
            let label = openOnLabel(openOn: openOn, guests: guests)
            return (.live, label.isEmpty ? "Ready" : label)
        case .offline: return (.idle, "Offline")
        case .refused: return (.warning, "Not Admitted")
        }
    }

    /// The way a computer was last reached, where it labels something.
    func way(of host: HostEntry) -> String { ways[host.address] ?? "" }

    /// The line under a computer's name: how old its last answer is while
    /// it isn't answering, or the way it was reached; then what it is.
    func cardLine(of host: HostEntry) -> String {
        if case .ready = reach[host.address] {} else if let seen = lastSeen[host.name] {
            // Alone: beside the status, a phone has room for this much.
            return lastSeenWords(at: seen.at)
        }
        let first = way(of: host)
        return first.isEmpty ? host.subtitle : "\(first) · \(host.subtitle)"
    }

    /// Why what needs the computer can't run now; nil while it may answer.
    func offlineWhy(of host: HostEntry) -> String? {
        if case .offline = reach[host.address] { return "\(host.name) is offline." }
        return nil
    }

    /// Reconnect, over a list that doesn't answer: checks them now.
    func reconnect() {
        reconnecting = true
        Task { await checkHosts() }
    }

    /// The banner over a list none of whose computers answers.
    var offline: OfflineBanner? {
        let out = hosts.filter { if case .offline = reach[$0.address] { return true } else { return false } }
        return offlineBanner(outOfReach: out.map(\.name), total: UInt32(hosts.count))
    }

    /// Whether `host`'s terminal and files can open, at which SSH port (0
    /// for the default), and why not in the desktop's words.
    func shell(of host: HostEntry) -> (port: UInt16, why: String?) {
        guard let said = ssh[host.address] else { return (0, nil) }
        if said.known, said.port == nil { return (0, "SSH is off on \(host.name).") }
        return (said.port ?? 0, nil)
    }

    /// The fleet's computers for New Terminal: Ready first.
    func terminalComputers() -> [(name: String, label: String, port: UInt16, why: String?)] {
        hosts
            .sorted { rank(of: $0) < rank(of: $1) }
            .map { h in
                let s = shell(of: h)
                return (h.name, h.label, s.port, s.why)
            }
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


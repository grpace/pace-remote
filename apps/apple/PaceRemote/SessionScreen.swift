import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// A session: the remote desktop over all the room it is given, the
/// Session Bar folded to a small pill over it, and what went wrong if it
/// did.
///
/// By posture (docs/architecture.md, "Client Apps and the Mobile
/// Experience"): a flat phone gives it the whole screen; a foldable
/// stood up like a laptop puts the picture above the crease and a key
/// row and a trackpad below it (`Deck`); with a display plugged in, the
/// picture is there and this is its trackpad.
struct SessionScreen: View {
    @ObservedObject var model: SessionModel
    /// What the window has open, for the switcher and this computer's
    /// terminal and files.
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel
    /// This session in the window's set.
    let item: UInt64
    /// One of several screens side by side: the picture under the tile's
    /// own header, with no Session Bar.
    var tile = false
    @EnvironmentObject private var posture: Posture
    @State private var pickingFiles = false
    /// A drag of files is over this screen.
    @State private var dropping = false
    @Environment(\.accent) private var accent
    @State private var pickingPhotos = false
    @State private var photos: [PhotosPickerItem] = []
    /// How tall the reconnecting banner is, so the Session Bar stays clear
    /// of it.
    @State private var bannerHeight: CGFloat = 0
    /// The app's theme, which the row of keys on the keyboard keeps.
    @Environment(\.colorScheme) private var scheme

    /// The bar is there while there is a picture: connected, and while a
    /// dropped session reconnects (its lamp amber), the same bar, so it
    /// keeps where it was and whether it was unfolded.
    private var showsBar: Bool {
        if tile { return false }
        switch model.phase {
        case .connected: return model.noPicture == nil
        case .reconnecting: return true
        default: return false
        }
    }

    /// The banner shows: reconnecting, or nothing heard for a while.
    private var reconnecting: Bool { model.banner != nil }

    /// Where the session is, for what arrives and leaves with it: a panel
    /// (connecting, no picture, ended) or the reconnecting banner.
    private var stage: Int {
        switch model.phase {
        case .connecting: return 0
        case .connected: return model.noPicture == nil ? 1 : 2
        case .reconnecting: return 3
        case .ended: return 4
        }
    }

    /// A terminal on this computer, for a panel that has no picture to
    /// offer: when SSH is on there (a server with no desktop, a computer
    /// nobody is signed in to).
    private var openTerminal: (() -> Void)? {
        // A guest opens no terminal.
        guard model.guest == nil, let shell = shellActions, shell.why == nil else { return nil }
        return shell.terminal
    }

    /// This computer's terminal and files, for one of the fleet's: beside
    /// its screen where the window has the room, else in front of it.
    private var shellActions: ShellActions? {
        guard app.device != nil else { return nil }
        let shell = app.shell(of: model.host)
        let name = model.host.name
        return ShellActions(
            name: name, why: shell.why,
            terminal: {
                if workspace.view.canPanel {
                    workspace.setPanel(.terminal)
                } else {
                    workspace.showTerminal(member: name, port: shell.port)
                }
            },
            files: {
                if workspace.view.canPanel {
                    workspace.setPanel(.files)
                } else {
                    workspace.openFiles(member: name, port: shell.port)
                }
            })
    }

    /// Where the session sits in the window, safe areas included.
    @State private var room: CGRect = .zero

    /// The laptop pose's split, while the device is held that way: from
    /// the session's top down to the window's bottom edge, which it
    /// reaches there (a screen in front of a laptop pose has the whole
    /// window). Measured to the window, not around the halves: they reach
    /// into the safe areas, and a room measured around them grew by those
    /// each pass (opening a computer stood up like a laptop hung the app).
    private var laptop: LaptopSplit? {
        guard !tile, posture.fold?.halfOpen == true, room.height > 0, posture.bounds.height > 0 else { return nil }
        let top = max(0, room.minY)
        return laptopSplit(
            fold: posture.fold, containerY: Double(top), containerHeight: Double(posture.bounds.maxY - top))
    }

    private func dismiss() {
        workspace.close(item)
    }

    var body: some View {
        Group {
            if let split = laptop {
                // Stood up like a laptop: the picture above the crease,
                // the keys and a trackpad below it.
                // With the touch controller up, it takes the deck's place,
                // the Session Bar's pill with it: the picture has the top
                // half to itself, as on a handheld console.
                VStack(spacing: 0) {
                    picture(onDeck: true, barHere: model.touchPad == nil)
                        .frame(height: split.top)
                        .clipped()
                    Color.black.frame(height: split.crease)
                    if let pad = model.touchPad {
                        padDeck(pad)
                            .frame(height: split.bottom)
                    } else {
                        Deck(model: model)
                            .frame(height: split.bottom)
                    }
                }
                .ignoresSafeArea()
            } else {
                picture(onDeck: false)
            }
        }
        // The picture takes the room between the touch controller's
        // controls only while they are drawn over it.
        .onChange(of: model.touchPad != nil && !tile && laptop == nil, initial: true) { _, over in
            model.touchPadOverPicture = over
        }
        // Measured beside the content, not around it: what a closure of a
        // GeometryReader reads of the session would stop updating (a
        // reconnecting banner, the Session Bar) while the size stays put.
        .background {
            Color.clear
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { room = $0 }
                .ignoresSafeArea()
        }
        .animation(Motion.animation(.enter), value: model.notice)
        // The Connecting panel fades away as the first picture comes, and
        // a panel or the banner arrives as the session changes.
        .animation(Motion.animation(.enter), value: stage)
        .alert(
            model.askingMain?.title ?? "",
            isPresented: Binding(
                get: { model.askingMain != nil },
                set: { if !$0, model.askingMain != nil { model.answerMain(false) } })
        ) {
            Button(model.askingMain?.cancel ?? "Cancel", role: .cancel) { model.answerMain(false) }
            Button(model.askingMain?.confirm ?? "") { model.answerMain(true) }
        } message: {
            Text(model.askingMain?.detail ?? "")
        }
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case let .success(urls) = result { model.sendFiles(copies(of: urls)) }
        }
        .photosPicker(isPresented: $pickingPhotos, selection: $photos, matching: .any(of: [.images, .videos]))
        // Files dragged here from another app, in Split View or Stage
        // Manager: sent as Send Files sends them.
        .dropDestination(for: PickedFile.self) { files, _ in
            guard !files.isEmpty else { return false }
            model.sendFiles(files.map(\.url))
            return true
        } isTargeted: { dropping = $0 }
        .overlay {
            if dropping {
                Rectangle()
                    .strokeBorder(accent.accent, lineWidth: 3)
                    .ignoresSafeArea()
                    .overPicture()
                    .allowsHitTesting(false)
                    .accessibilityLabel("Drop to Send to \(model.shownName)")
            }
        }
        .onChange(of: photos) { _, items in
            guard !items.isEmpty else { return }
            photos = []
            Task { model.sendFiles(await copies(of: items)) }
        }
        .onChange(of: model.wantsDismiss) { _, leave in
            if leave { dismiss() }
        }
    }

    /// The deck's half of a foldable stood up like a laptop, while the
    /// touch controller is up: the controller on the picture's ground, and
    /// the Session Bar's pill where its controls leave room.
    private func padDeck(_ pad: TouchGamepad) -> some View {
        ZStack {
            Kit.pictureGround
            TouchPadLayer(model: model, pad: pad, fold: .deck)
            if showsBar && model.padEdit == nil {
                SessionBar(
                    model: model, workspace: workspace, app: app,
                    pickFiles: { pickingFiles = true }, pickPhotos: { pickingPhotos = true },
                    shell: shellActions, topInset: 0, onDeck: false)
            }
        }
        .overPicture()
    }

    /// The computer's picture and what floats over it, dark in both themes as
    /// the picture's room is. The keyboard under it, which the stream's view
    /// brings with its row of keys, keeps the app's. `onDeck`: under a
    /// laptop's lid the pill stays away, and the deck's session key opens the
    /// bar.
    private func picture(onDeck: Bool, barHere: Bool = true) -> some View {
        ZStack {
            Kit.pictureGround.ignoresSafeArea(edges: tile ? [] : .all)
            StreamRepresentable(model: model)
                .environment(\.colorScheme, scheme)
                .ignoresSafeArea(edges: tile ? [] : .all)
            // Under a laptop's lid the controller has the deck's half.
            if let pad = model.touchPad, !tile, !onDeck {
                TouchPadLayer(model: model, pad: pad, fold: posture.fold == nil ? .none : .flat)
                    .ignoresSafeArea()
            }
            if model.projected {
                OnExternalDisplay(name: model.shownName)
            }
            if model.statisticsKept, case .connected = model.phase, model.quiet == nil, !model.statistics.brief.isEmpty {
                KeptStatistics(line: model.statistics.brief)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
            if let chip = model.dragChip, let session = model.session {
                DragChipView(chip: chip, session: session) { model.dragChip = nil }
                    .padding(Kit.s16)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
            }
            // While the controller's layout is edited its own bar stands in.
            if showsBar && barHere && model.padEdit == nil {
                SessionBar(
                    model: model, workspace: workspace, app: app,
                    pickFiles: { pickingFiles = true }, pickPhotos: { pickingPhotos = true },
                    shell: shellActions,
                    topInset: reconnecting ? bannerHeight + Kit.s8 : 0, onDeck: onDeck)
                // The pill sits at the screen's bottom edge, in the home
                // indicator's band and the room the picture leaves above it
                // (`StreamView.pillReserve`), below the picture's last line
                // (a terminal's prompt); the keyboard still pushes it up,
                // and the typing preview on it (`TypingBar`, in the
                // session's view rather than the keyboard's).
                .ignoresSafeArea(.container, edges: .bottom)
                .padding(.bottom, model.keyboardUp ? model.typingBarHeight : 0)
            }
            if let banner = model.banner {
                // The last picture stays readable (a log being read, a
                // page half done) under a slim banner at the top, clear of
                // the bar, which keeps Leave and the switcher.
                VStack {
                    ReconnectingBannerView(banner: banner, next: model.bannerNext) { act in
                        model.act(act, dismiss: dismiss)
                    }
                    .padding(.horizontal, Kit.s8)
                    .padding(.top, Kit.s8)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { bannerHeight = $0 }
                    Spacer()
                }
                .transition(Motion.arrive(from: .top))
            }
            switch model.phase {
            case let .connecting(title, message):
                NotLivePanel(title: title, text: message, busy: true) {
                    Button("Cancel") {
                        model.leave()
                        dismiss()
                    }
                    .kitButton(.secondary)
                }
                .transition(.opacity.animation(Motion.animation(.leave)))
            case .connected where model.noPicture != nil:
                if let panel = model.noPicture {
                    let w = sessionWords(host: model.shownName)
                    NotLivePanel(
                        title: panel.title, text: panel.body, forAi: panel.forAi.isEmpty ? nil : panel.forAi
                    ) {
                        if let openTerminal { Button(w.openTerminal, action: openTerminal).kitButton(.secondary) }
                        if panel.tryAgain {
                            Button(w.disconnect) { model.leave() }.kitButton(.secondary)
                            Button("Try Again") { model.tryAgain() }.kitButton(.primary)
                        } else {
                            Button(w.disconnect) { model.leave() }.kitButton(.primary)
                        }
                    }
                    .transition(Motion.arrive)
                }
            case let .ended(_, _, panel):
                EndedView(
                    panel: panel, model: model, dismiss: dismiss,
                    terminal: panel.terminal ? openTerminal : nil)
                .transition(Motion.arrive)
            default:
                EmptyView()
            }
            // It speaks of the picture: a panel in its place says all there is.
            if let notice = model.notice, stage == 1 || stage == 3 {
                VStack {
                    PictureNotice(notice: notice, model: model)
                        .padding(.horizontal, Kit.s16)
                        .padding(.top, reconnecting ? bannerHeight + Kit.s16 : Kit.s16)
                    Spacer()
                }
                .transition(Motion.arrive(from: .top))
            }
        }
        .overPicture()
    }
}

/// A notice over the picture (brand/README.md, "Notice and Banner"): it
/// hugs its words with its close mark at the end; a tap on it, or a swipe
/// up toward the edge it came from, puts it away, and a finger on it holds
/// it. A session's notices carry no mark: the bar's lamp already says
/// whether it is live.
private struct PictureNotice: View {
    let notice: SessionNotice
    @ObservedObject var model: SessionModel
    @State private var drag: CGFloat = 0
    @State private var holding = false

    var body: some View {
        Notice(
            text: notice.text, detail: notice.detail,
            action: notice.action.map { name in (name, { model.performNoticeAction() }) },
            dismiss: { model.dismissNotice() },
            overPicture: true
        )
        // Toward its edge it follows the finger; the other way it gives
        // a little and comes back.
        .offset(y: drag < 0 ? drag : drag / 4)
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { value in
                    if !holding {
                        holding = true
                        model.holdNotice(true)
                    }
                    drag = value.translation.height
                }
                .onEnded { value in
                    holding = false
                    let moved = value.translation
                    let tapped = abs(moved.width) < Kit.s8 && abs(moved.height) < Kit.s8
                    if tapped || moved.height <= -Kit.noticeSwipe {
                        model.dismissNotice()
                    } else {
                        model.holdNotice(false)
                        withAnimation(Motion.animation(.move)) { drag = 0 }
                    }
                }
        )
        .accessibilityAction(named: "Dismiss") { model.dismissNotice() }
    }
}

/// What this device says while the picture is on a display plugged into
/// it: where it went and what the touch screen does now. Touches pass
/// through to the trackpad under it.
private struct OnExternalDisplay: View {
    let name: String

    var body: some View {
        let says = onExternalSays(computer: name, device: ThisDevice.word)
        VStack(spacing: Kit.s8) {
            Image(systemName: "tv")
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(Kit.muted)
            Text(says.first ?? "").kit(.heading).foregroundStyle(Kit.text)
            Text(says.dropFirst().joined(separator: " ")).kit(.body).foregroundStyle(Kit.muted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(Kit.s24)
        .frame(maxWidth: Kit.dialog)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Kit.background)
        .allowsHitTesting(false)
        .accessibilityElement(children: .combine)
    }
}

/// The Session Bar on a phone (brand/README.md, "Session Bar"): folded to a
/// small pill (its lamp and Meter with the delay, and Keyboard), unfolded
/// by a tap into the computer's name, the switcher, the
/// Terminal Keyboard and one row of buttons.
///
/// The pill starts at the bottom center, 8 from the screen's edge: a thumb
/// reaches it with either hand. The home indicator's band (34 points on a
/// phone) is shorter than the pill and its margins (60), so the picture
/// ends above the pill while it is there (`StreamView.pillReserve`), and
/// the pill sits below the picture's last line, where a terminal's prompt
/// is. With the keyboard up, the space it moves in ends above the key row,
/// so it sits there, and the picture's room ends above it. Dragged, it
/// stays where it was put, on this device, and the picture takes the room
/// back.
private struct SessionBar: View {
    @ObservedObject var model: SessionModel
    @ObservedObject private var controllers: Controllers
    @ObservedObject private var external = ExternalDisplay.shared
    @ObservedObject var workspace: Workspace
    @ObservedObject var app: AppModel
    let pickFiles: () -> Void
    /// The bar's words, from the core (`session_words`).
    private var w: SessionWords { sessionWords(host: model.shownName) }
    let pickPhotos: () -> Void
    let shell: ShellActions?
    /// Room kept at the top for the reconnecting banner.
    let topInset: CGFloat
    /// On a laptop's lid: no pill, and the deck's session key unfolds it.
    let onDeck: Bool
    @Environment(\.accent) private var accent
    @Environment(\.dynamicTypeSize) private var typeSize
    /// Where the pill's center sits along the room it can move in, as
    /// fractions (0 left or top, 1 right or bottom); nil until it is
    /// dragged, which is the bottom center.
    @State private var place: CGPoint? = SessionBar.rememberedPlace
    @State private var drag: CGSize = .zero
    @State private var pillSize = CGSize(width: 110, height: SessionBar.pillHeight)
    @State private var panelSize = CGSize(width: 320, height: 200)
    /// The button whose choice the panel shows under its row (Monitors or
    /// Picture), in place of the computer's name and the switches; nil for
    /// the panel as it opens.
    @State private var opened: BarTool?
    /// The button at the start of the row's window while it scrolls, kept
    /// here so a choice opening (which draws the panel anew) leaves the row
    /// where it was, the button that opened it in view.
    @State private var barFirst: BarTool?
    /// Why the touch controller can't play on this computer, once its
    /// button was tapped; nil while it can or nobody asked.
    @State private var controllerWhy: String?
    /// The Typing rows of the open bar are shown.
    @State private var typingOpen = false
    /// The pill rests out of sight: the screen has the whole display and
    /// nothing touched it for a few seconds.
    @State private var resting = false
    /// Where the bar's room is in the window, to place the pill by the
    /// touch controller's frame.
    @State private var origin: CGPoint = .zero
    /// Where a half-open fold's crease runs: the pill and the panel keep
    /// off it (`clear_of_crease`).
    @EnvironmentObject private var posture: Posture

    init(
        model: SessionModel, workspace: Workspace, app: AppModel, pickFiles: @escaping () -> Void,
        pickPhotos: @escaping () -> Void, shell: ShellActions?, topInset: CGFloat, onDeck: Bool
    ) {
        self.onDeck = onDeck
        self.shell = shell
        self.model = model
        self.controllers = model.controllers
        self.workspace = workspace
        self.app = app
        self.pickFiles = pickFiles
        self.pickPhotos = pickPhotos
        self.topInset = topInset
    }

    private static let placeKeys = ("sessionBar.placeX", "sessionBar.placeY")

    private static var rememberedPlace: CGPoint? {
        let d = UserDefaults.standard
        guard let x = d.object(forKey: placeKeys.0) as? Double, let y = d.object(forKey: placeKeys.1) as? Double
        else { return nil }
        return CGPoint(x: x, y: y)
    }

    /// The fleet's computers whose screens are not open here: the switcher
    /// opens one beside this one.
    private var others: [SidebarRow] { workspace.others }

    private var showControllers: Bool {
        #if DEBUG
            if UserDefaults.standard.bool(forKey: "PaceControllerTest") { return true }
        #endif
        return controllers.count > 0
    }

    var body: some View {
        GeometryReader { geo in
            let area = CGRect(origin: .zero, size: geo.size)
                .inset(by: UIEdgeInsets(top: Kit.s8 + topInset, left: Kit.s8, bottom: Kit.s8, right: Kit.s8))
            let room = panelRoom(in: area)
            ZStack(alignment: .topLeading) {
                if model.barUnfolded {
                    // A tap outside folds it again.
                    Color.clear.contentShape(Rectangle())
                        .onTapGesture { fold() }
                    // Wide enough for every button on an iPad, so none is
                    // cut off at the edge of a scrolling row.
                    // Taller than the room (the largest text sizes): it
                    // scrolls, its edges in view, never past the screen.
                    Group {
                        if opened != nil {
                            // A choice scrolls under the row, which stays in
                            // view; the panel itself never scrolls then.
                            panel
                        } else if typeSize.isAccessibilitySize {
                            // At the accessibility sizes it is always taller
                            // than the room; a choice measured each pass
                            // never settles.
                            scrollingPanel
                        } else {
                            ViewThatFits(in: .vertical) {
                                panel
                                scrollingPanel
                            }
                        }
                    }
                        // Its width whatever this view's own is, which stops at
                        // the safe area: the room can reach past it.
                        .frame(
                            minWidth: panelWidth(in: room), maxWidth: panelWidth(in: room),
                            maxHeight: max(0, room.height - Kit.s16),
                            // This takes the room's height whatever the panel's
                            // own is, so the panel stands at the pill's end.
                            alignment: pillCenter(in: area).y > area.midY ? .bottom : .top)
                        .onGeometryChange(for: CGSize.self) { $0.size } action: { panelSize = $0 }
                        .position(panelCenter(in: room, pill: area))
                        // It arrives from the pill: up from one in the
                        // lower half, down from one above.
                        .transition(Motion.arrive(from: pillCenter(in: area).y > area.midY ? .bottom : .top))
                } else if !onDeck && !tucked {
                    pill
                        .fixedSize()
                        .onGeometryChange(for: CGSize.self) { $0.size } action: { pillSize = $0 }
                        .opacity(resting ? 0 : 1)
                        .animation(Motion.animation(resting ? .leave : .enter), value: resting)
                        // At rest a handle stays where the pill was, so a
                        // person knows where a touch brings it back.
                        .background {
                            Capsule().fill(Kit.muted).frame(width: 36, height: 4)
                                .opacity(resting ? 0.6 : 0)
                                .animation(Motion.animation(resting ? .enter : .leave), value: resting)
                                .accessibilityHidden(true)
                        }
                        // A view at no opacity takes no touch: at its home
                        // the pill has a band of its own under the picture,
                        // so a tap there still unfolds it while it rests;
                        // dragged over the picture, a resting pill lets
                        // touches through to it.
                        .overlay {
                            if resting && atHome {
                                Color.clear.contentShape(Rectangle())
                                    .onTapGesture {
                                        resting = false
                                        model.barUnfolded = true
                                    }
                                    .accessibilityHidden(true)
                            }
                        }
                        .position(pillCenter(in: area))
                        // Over the touch controller it keeps the place the
                        // pad leaves it.
                        .gesture(
                            DragGesture(minimumDistance: 6)
                                .onChanged { drag = $0.translation }
                                .onEnded { _ in
                                    let center = pillCenter(in: area)
                                    let range = pillRange(in: area)
                                    place = CGPoint(
                                        x: range.width > 0 ? (center.x - range.minX) / range.width : 0.5,
                                        y: range.height > 0 ? (center.y - range.minY) / range.height : 1)
                                    drag = .zero
                                    UserDefaults.standard.set(Double(place!.x), forKey: Self.placeKeys.0)
                                    UserDefaults.standard.set(Double(place!.y), forKey: Self.placeKeys.1)
                                },
                            including: padCenter == nil ? .all : .subviews
                        )
                        .transition(.opacity.animation(Motion.animation(.leave)))
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
        .onGeometryChange(for: CGPoint.self) { $0.frame(in: .global).origin } action: { origin = $0 }
        .animation(Motion.animation(.move), value: model.barUnfolded)
        .animation(Motion.animation(.move), value: opened)
        // It opens as it opens every time, whatever was chosen in it last.
        .onChange(of: model.barUnfolded) { _, unfolded in
            if unfolded { opened = nil }
        }
        // A touch on the picture brings the pill back; a few seconds later
        // it rests again, while the screen has the whole display.
        .task(id: RestKey(touched: model.touchedAt, rests: rests)) {
            resting = false
            guard rests else { return }
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled, rests { resting = true }
        }
        // At its home, the pill has the bottom to itself: the picture ends
        // above it, so it never covers the last line.
        .onChange(of: bottomReserve, initial: true) { _, reserve in model.streamView?.pillReserve = reserve }
    }

    /// While the keyboard is up the folded bar is a tab in the key row
    /// (`pillPlace`), so nothing of it floats over the picture, where it
    /// covered the field being typed into on a phone held sideways.
    private var tucked: Bool { pillPlace(keyboardUp: model.keyboardUp) == .keyRow }

    /// The room the picture leaves at the bottom for the pill: its height
    /// and 8 above and below, while it sits at the bottom (its home, or
    /// dragged back there); none once it is dragged up, or tucked into the
    /// key row.
    private var bottomReserve: CGFloat {
        atHome && !tucked ? pillSize.height + 2 * Kit.s8 : 0
    }

    /// The pill is at the bottom with a band of its own under the picture:
    /// at its home, or dragged back there, and no touch controller up.
    private var atHome: Bool {
        !onDeck && padCenter == nil && (place?.y ?? 1) >= 0.98
    }

    /// While the touch controller is up, the pill sits where the pad's
    /// controls leave room for it (the core says where), in this bar's
    /// room; and the picture takes the whole height, so a game fills the
    /// room between the controls.
    private var padCenter: CGPoint? {
        guard let pad = model.touchPad, !onDeck, !model.keyboardUp, model.touchPadFrame != .zero,
            let spot = pad.pillSpot(width: pillSize.width, height: pillSize.height)
        else { return nil }
        let frame = model.touchPadFrame
        return CGPoint(
            x: frame.minX + spot.x + pillSize.width / 2 - origin.x,
            y: frame.minY + spot.y + pillSize.height / 2 - origin.y)
    }

    /// Where the pill's center can be: anywhere it is wholly inside `area`.
    private func pillRange(in area: CGRect) -> CGRect {
        area.insetBy(dx: min(pillSize.width / 2, area.width / 2), dy: min(pillSize.height / 2, area.height / 2))
    }

    /// The pill's center: its place (the bottom center until dragged),
    /// moved by a drag in progress, kept inside `area`.
    private func pillCenter(in area: CGRect) -> CGPoint {
        if let padCenter { return padCenter }
        let range = pillRange(in: area)
        let at = place ?? CGPoint(x: 0.5, y: 1)
        let x = range.minX + at.x * range.width + drag.width
        let y = range.minY + at.y * range.height + drag.height
        let center = CGPoint(x: min(max(x, range.minX), range.maxX), y: min(max(y, range.minY), range.maxY))
        return offCrease(CGRect(center: center, size: pillSize), in: area).center
    }

    /// The room the open panel has: the pill's, and beside it the part of
    /// a side band nothing covers (`Posture.clearBand`), so a narrow cover
    /// screen's row shows more of its buttons. Its top is then below what
    /// covers the band.
    private func panelRoom(in area: CGRect) -> CGRect {
        guard let band = posture.clearBand?.offsetBy(dx: -origin.x, dy: -origin.y) else { return area }
        let top = max(area.minY, band.minY + Kit.s8)
        if band.minX >= area.maxX - 0.5 {
            return CGRect(x: area.minX, y: top, width: band.maxX - Kit.s8 - area.minX, height: area.maxY - top)
        }
        if band.maxX <= area.minX + 0.5 {
            let left = band.minX + Kit.s8
            return CGRect(x: left, y: top, width: area.maxX - left, height: area.maxY - top)
        }
        return area
    }

    /// The panel opens from the pill (in `pill`, the pill's room): its top
    /// at the pill's top in the top half, its bottom at the pill's bottom
    /// in the bottom half, kept in `area`, and on one side of a half-open
    /// crease.
    private func panelCenter(in area: CGRect, pill pillArea: CGRect) -> CGPoint {
        let size = CGSize(width: min(panelSize.width, area.width), height: min(panelSize.height, area.height))
        let pill = pillCenter(in: pillArea)
        let x = min(max(pill.x, area.minX + size.width / 2), area.maxX - size.width / 2)
        let top = pill.y < area.midY ? pill.y - pillSize.height / 2 : pill.y + pillSize.height / 2 - size.height
        let y = min(max(top + size.height / 2, area.minY + size.height / 2), area.maxY - size.height / 2)
        return offCrease(CGRect(center: CGPoint(x: x, y: y), size: size), in: area).center
    }

    /// The panel's width: up to 560, narrowed to one side of a crease
    /// running down the screen (a phone held as a book).
    private func panelWidth(in area: CGRect) -> CGFloat {
        let widest = min(560, area.width)
        let probe = CGRect(x: area.midX - widest / 2, y: area.minY, width: widest, height: max(1, panelSize.height))
        return offCrease(probe, in: area).width
    }

    /// `rect`, in this view's space, moved off a half-open crease.
    private func offCrease(_ rect: CGRect, in area: CGRect) -> CGRect {
        guard let fold = posture.fold, fold.halfOpen else { return rect }
        let shift = { (r: CGRect) in r.offsetBy(dx: origin.x, dy: origin.y) }
        let clear = clearOfCrease(fold: fold, rect: PlaceRect(shift(rect)), bounds: PlaceRect(shift(area)))
        return clear.cgRect.offsetBy(dx: -origin.x, dy: -origin.y)
    }

    private func fold() {
        model.barUnfolded = false
    }

    /// Whether the pill may rest out of sight: the screen has the whole
    /// display (a phone, or a tablet in full screen), the session is live,
    /// nothing of the bar or the keyboard is up, and no screen reader is
    /// reading the screen, which would lose the pill.
    private var rests: Bool {
        (!workspace.room || workspace.view.fullScreen) && live && !model.barUnfolded && !model.keyboardUp
            && !onDeck && !UIAccessibility.isVoiceOverRunning && !UIAccessibility.isSwitchControlRunning
            && !watched && !model.stateCued
    }

    /// A guest is watching this owner's screen: the pill stays, with its mark.
    private var watched: Bool { model.guest == nil && model.others.contains { $0.guest } }

    /// The picture is live: connected, and heard from lately.
    private var live: Bool {
        if case .connected = model.phase { return model.quiet == nil }
        return false
    }

    private var lampKind: LampKind { live ? .live : .warning }

    /// What the pill says to VoiceOver: what it shows. While the session
    /// is down it shows neither the Meter nor the delay, which would be
    /// stale.
    private var pillLabel: String {
        switch model.phase {
        case .connected: break
        case .connecting: return "Session Bar: \(model.shownName), connecting"
        case .reconnecting: return "Session Bar: \(model.shownName), \(model.banner?.chip ?? "")"
        case .ended: return "Session Bar: \(model.shownName), ended"
        }
        if let quiet = model.quiet { return "Session Bar: \(model.shownName), \(quiet.chip)" }
        let delay = model.delay.map { ", \($0)" } ?? ""
        let state = model.pictureState.map { ", \($0.label)" } ?? ""
        return "Session Bar: \(model.shownName), \(model.quality?.word ?? "connecting")\(delay)\(state)"
    }

    /// The folded bar: the lamp, Meter and delay (a tap unfolds it), then
    /// Keyboard, the button reached for most. While reconnecting, the
    /// amber lamp and the word, since the Meter and delay would be stale;
    /// Keyboard still raises and lowers the keyboard, which stays up
    /// through a reconnect. Mute stays in the unfolded bar: with both, the
    /// pill was nearly twice as wide (185 points against 100 on a
    /// 440-point phone), and the phone's silent switch already silences
    /// the session's sound.
    private var pill: some View {
        HStack(spacing: 0) {
            Button {
                model.barUnfolded = true
            } label: {
                HStack(spacing: Kit.s8) {
                    Lamp(kind: lampKind)
                    if live {
                        if let quality = model.quality { Meter(quality: quality) }
                        // Held at the width of its longest usual value, so
                        // the pill does not move as the delay gains a digit.
                        Figure(text: model.delay ?? "")
                            .foregroundStyle(Kit.text)
                        // The picture turned down, or not kept up with:
                        // marked here, its words in the open bar.
                        if let state = model.pictureState {
                            PictureStateMark(state: state, cue: model.stateCued)
                        }
                    }
                    // A guest watching, folded too: its owner always sees it.
                    if watched {
                        Image(systemName: "eye")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(Kit.text)
                            .accessibilityLabel(guestChip(others: model.others))
                    }
                }
                .padding(.horizontal, Tokens.Bar.delayInset)
                .frame(minWidth: Kit.control, minHeight: Self.pillHeight)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressStyle())
            .accessibilityLabel(pillLabel)
            .accessibilityHint("Unfolds the session's controls")
            if workspace.view.items.count > 1, !workspace.room || workspace.view.fullScreen {
                // More than one thing is open, with no strip of tabs to
                // show them (a phone, or a tablet in full screen): the
                // switcher, with how many, one tap away.
                pillDivider
                Button {
                    workspace.switching = true
                } label: {
                    HStack(spacing: Kit.s4) {
                        BarIcon("rectangle.stack")
                        Text("\(workspace.view.items.count) Open").kit(.status)
                    }
                    .padding(.horizontal, Kit.s4)
                }
                .buttonStyle(BarButtonStyle())
                .accessibilityLabel("\(workspace.words.open): \(workspace.view.items.count)")
                .accessibilityHint("Shows what is open, to switch or close")
            }
            // A guest that may only watch has nothing to type with.
            if model.types {
                pillDivider
                keyboardButton(folded: true)
            }
        }
        .padding(.trailing, Tokens.Bar.padding - Kit.s2)
        .background { EdgeFill(fill: Kit.bar, border: Kit.borderStrong) }
        .floatingShadow()
    }

    /// The folded bar's height: its buttons and the bar's padding, all of it
    /// a finger's.
    private static let pillHeight = Tokens.Bar.button + 2 * Tokens.Bar.padding

    private var pillDivider: some View {
        Rectangle().fill(Kit.border).frame(width: Kit.border1, height: Tokens.Bar.divider)
            .padding(.trailing, Tokens.Bar.dividerGap - Kit.s2)
    }

    /// Keyboard: a tap raises or lowers it; touch and hold for the
    /// Terminal Keyboard too (it is also a switch in the unfolded bar).
    @ViewBuilder private func keyboardButton(folded: Bool = false) -> some View {
        if folded {
            keyboardMenu.buttonStyle(BarButtonStyle(on: model.keyboardUp))
        } else {
            keyboardMenu.buttonStyle(IconButtonStyle(on: model.keyboardUp, radius: Kit.radiusBarButton))
        }
    }

    private var keyboardMenu: some View {
        Menu {
            Button {
                model.keyboardUp.toggle()
            } label: {
                Label(model.keyboardUp ? w.hideKeyboard : w.showKeyboard, systemImage: "keyboard")
            }
            Toggle(isOn: $model.terminalKeyboard) {
                Label(terminalWords.label, systemImage: "terminal")
                Text(terminalWords.hint)
            }
        } label: {
            BarIcon(model.keyboardUp ? "keyboard.chevron.compact.down" : "keyboard")
        } primaryAction: {
            model.keyboardUp.toggle()
        }
        .accessibilityLabel(model.keyboardUp ? w.hideKeyboard : w.showKeyboard)
        .accessibilityHint("Touch and hold for the Terminal Keyboard")
    }

    /// The Terminal Keyboard's name, and what it does now and what Paste
    /// presses with it on or off.
    private var terminalWords: SwitchWords {
        switchWords(kind: .terminalKeyboard(on: model.terminalKeyboard, pressed: model.pasteKeys))
    }

    private var muteButton: some View {
        Button {
            model.perform(.mute)
        } label: {
            BarIcon(model.soundOff != nil || model.muted ? "speaker.slash" : "speaker.wave.2")
        }
        .buttonStyle(IconButtonStyle(on: model.muted))
        .padFocus(model.padFocused(.mute))
        .accessibilityLabel(w.mute)
        .accessibilityValue(model.muted ? "On" : "Off")
    }

    /// The unfolded bar's lines between its name and its buttons.
    @ViewBuilder private var panelDetail: some View {
        if UIDevice.current.userInterfaceIdiom == .phone {
            GuestChip(model: model).padding(.horizontal, Kit.s8)
        }
        if live, let state = model.pictureState {
            // What the pill's mark means, always in view here: the
            // picture's state is never a notice over the picture.
            PictureStateWords(state: state).padding(.horizontal, Kit.s8)
        }
        if live && model.metered {
            // Whatever the Statistics button says: a soft picture
            // always has its reason in view.
            Text(w.metered)
                .kit(.small).foregroundStyle(Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Kit.s8)
        }
    }

    /// How this session types and shares: after the buttons, which lead.
    @ViewBuilder private var panelSettings: some View {
        // A guest types only while its seat has the keyboard, and never
        // shares a clipboard: the rows that would say otherwise are not
        // drawn.
        // How typing goes, folded under one row: what most people never
        // change stays out of the way until asked for.
        if model.types {
            Button {
                withAnimation(Motion.animation(.move)) { typingOpen.toggle() }
            } label: {
                HStack(spacing: Kit.s8) {
                    VStack(alignment: .leading, spacing: Kit.s2) {
                        let typing = switchWords(kind: .typing(terminal: model.terminalKeyboard))
                        Text(typing.label).kit(.label).foregroundStyle(Kit.text)
                        Text(typing.hint).kit(.small).foregroundStyle(Kit.muted)
                    }
                    Spacer(minLength: Kit.s8)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Kit.muted)
                        .rotationEffect(.degrees(typingOpen ? 180 : 0))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.horizontal, Kit.s8)
            .frame(minHeight: Kit.control)
            .accessibilityValue(typingOpen ? "Shown" : "Hidden")
        }
        if model.types, typingOpen {
            Toggle(isOn: $model.terminalKeyboard) {
                VStack(alignment: .leading, spacing: Kit.s2) {
                    Text(terminalWords.label).kit(.label).foregroundStyle(Kit.text)
                    sentence(terminalWords.hint).kit(.small).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .toggleStyle(KitToggleStyle())
            .padding(.horizontal, Kit.s8)
            .frame(minHeight: Kit.control)
        }
        // What Paste presses on this computer, remembered for it. A Mac
        // takes Cmd+V, so there is nothing to choose.
        if model.hostOS != "macos", model.guest == nil, typingOpen {
            HStack(spacing: Kit.s8) {
                VStack(alignment: .leading, spacing: Kit.s2) {
                    let paste = switchWords(
                        kind: .pasteKeys(
                            host: model.shownName, pressed: model.pasteKeys, automatic: model.pasteKey == .automatic))
                    Text(paste.label).kit(.label).foregroundStyle(Kit.text)
                    Text(paste.hint)
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: Kit.s8)
                Select(options: PasteKey.allCases, selection: $model.pasteKey, name: \.name)
            }
            .padding(.horizontal, Kit.s8)
            .frame(minHeight: Kit.control)
        }
        // For this session alone, so a password about to be copied there
        // need not wait for the session to end; Settings keep the default.
        if model.guest == nil {
            Toggle(isOn: Binding(get: { model.clipboardShared }, set: { model.shareClipboardHere($0) })) {
                VStack(alignment: .leading, spacing: Kit.s2) {
                    let words = switchWords(
                        kind: .clipboard(
                            host: model.shownName, on: model.clipboardShared, there: model.sharing?.clipboard))
                    Text(words.label).kit(.label).foregroundStyle(Kit.text)
                    Text(words.hint)
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
            .toggleStyle(KitToggleStyle())
            .padding(.horizontal, Kit.s8)
            .frame(minHeight: Kit.control)
            // Only a Linux computer or a Mac plays a microphone into its
            // programs: elsewhere the row isn't offered at all.
            if takesMicrophone(hostOs: model.hostOS) {
                Toggle(
                    isOn: Binding(get: { model.microphoneOn }, set: { model.setMicrophone($0) })
                ) {
                    VStack(alignment: .leading, spacing: Kit.s2) {
                        let words = switchWords(kind: .microphone(host: model.shownName, device: ThisDevice.word))
                        Text(words.label).kit(.label).foregroundStyle(Kit.text)
                        Text(words.hint)
                            .kit(.small).foregroundStyle(Kit.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .toggleStyle(KitToggleStyle())
                .padding(.horizontal, Kit.s8)
                .frame(minHeight: Kit.control)
            }
        }
        }

    /// How the picture is doing: the Meter and the delay, or Reconnecting.
    @ViewBuilder private var barStatus: some View {
        if live, let quality = model.quality {
            HStack(spacing: Kit.s8) {
                Meter(quality: quality)
                // At the largest text sizes the bars say it.
                if !typeSize.isAccessibilitySize {
                    Text(quality.word).kit(.status).foregroundStyle(Kit.text)
                }
                Figure(text: model.delay ?? "")
                    .foregroundStyle(Kit.muted)
            }
            .accessibilityElement(children: .combine)
        } else if let banner = model.banner {
            Text(banner.chip).kit(.status).foregroundStyle(Kit.text)
        }
    }

    private var foldButton: some View {
        Button(action: fold) {
            Image(systemName: "chevron.down")
        }
        .buttonStyle(IconButtonStyle())
        .accessibilityLabel(w.fold)
    }

    /// The open bar and its row of buttons are each drawn in more than one
    /// place (as they fit, and scrolling), and their full types nested in
    /// one another that many times over. Unerased, the body of a debug build
    /// needs more than an iPhone's 1 MB main-thread stack and crashes on
    /// unfolding the bar (seen on an iPhone Air; a simulator has 8 MB and
    /// never shows it). Erased, each place holds a box.
    private var panel: AnyView { AnyView(panelContent) }

    /// The panel taller than its room, scrolling, with the sign of more a
    /// choice has: what scrolls stays inside the panel's edge (a scroll
    /// view drew it past the screen's bottom), and the panel's shadow stays
    /// outside it.
    private var scrollingPanel: some View {
        ScrollMore { panel }
            .clippedToEdge()
            .background { EdgeFill(fill: Kit.bar).floatingShadow() }
    }

    private var panelContent: some View {
        VStack(alignment: .leading, spacing: Kit.s8) {
            // While a choice is open the bar keeps its row of buttons, the
            // one that opened it lit, and the choice has the rest.
            if opened == nil {
                if typeSize.isAccessibilitySize {
                    // At the largest text sizes the computer's name has its
                    // line to itself, and how the picture is doing the next.
                    HStack(spacing: Kit.s8) {
                        switcher
                        Spacer(minLength: Kit.s8)
                        foldButton
                    }
                    barStatus.padding(.horizontal, Kit.s8)
                } else {
                    HStack(spacing: Kit.s8) {
                        switcher
                        Spacer(minLength: Kit.s8)
                        barStatus
                        foldButton
                    }
                }
                panelDetail
            }
            HStack(spacing: Kit.s2) {
                BarButtons(tools: barTools, first: $barFirst, button: toolButton)
                Rectangle().fill(Kit.border).frame(width: Kit.border1, height: Kit.s20)
                    .padding(.horizontal, Kit.s4)
                leaveButton.barLabel(w.disconnect)
            }
            // The names under the buttons clear the bar's round corners.
            .padding(.horizontal, Kit.s4)
            if let why = controllerWhy {
                // Why the touch controller can't play here, and how to let it.
                Text(why).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, Kit.s8)
            }
            if let opened {
                choice(opened)
            } else {
                panelSettings
            }
        }
        .padding(Tokens.Bar.padding)
        // Its last line clears the round corners it shares with the screen.
        .padding(.bottom, Kit.s20)
        // What scrolls in it never shows past its round corners.
        .clippedToEdge()
        // The shadow is the panel's edge's alone: on the whole panel it
        // fell on what scrolls in it too.
        .background { EdgeFill(fill: Kit.bar, border: Kit.borderStrong).floatingShadow() }
    }

    /// The computer's name with its lamp; a tap lists what else is open,
    /// to go to, and the fleet's other computers, to open beside this
    /// one, which stays connected.
    private var switcher: some View {
        Menu {
            if workspace.view.items.count > 1 {
                Section(workspace.words.open) {
                    ForEach(workspace.view.items, id: \.id) { item in
                        Button {
                            fold()
                            workspace.show(item.id)
                        } label: {
                            Label(item.title, systemImage: item.front ? "checkmark" : item.kind.symbol)
                            Text(item.what)
                        }
                    }
                }
            }
            if !others.isEmpty {
                Section(workspace.words.openAnother) {
                    ForEach(others, id: \.name) { row in
                        Button {
                            fold()
                            workspace.openOther(row)
                        } label: {
                            Image(uiImage: row.lamp.image)
                            Text(row.label)
                            Text(row.status)
                        }
                    }
                }
            }
            Section {
                Button {
                    fold()
                    workspace.shown = false
                } label: {
                    Label(workspace.words.showFleet, systemImage: "house")
                }
            }
        } label: {
            HStack(spacing: Kit.s8) {
                Lamp(kind: lampKind)
                Text(model.shownName).kit(.heading).foregroundStyle(Kit.text).lineLimit(1)
                AddedChip(model: model)
                // On a phone the chip takes a line of its own, under this.
                if UIDevice.current.userInterfaceIdiom != .phone {
                    GuestChip(model: model)
                }
                Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(Kit.muted)
            }
            .padding(.horizontal, Kit.s8)
            .frame(minHeight: Kit.control)
            .contentShape(Rectangle())
        }
        .accessibilityLabel("\(model.shownName), \(live ? "connected" : model.banner?.chip ?? "connecting"). Switch to another computer")
    }

    /// Monitors (brand/README.md, "Menu" and "Session Bar"), only for a
    /// computer with more than one: it opens its menu in the panel, under
    /// the row (the map of the monitors at their places, each by the name
    /// its system gives it with its size, All Monitors where the computer
    /// can show them as one picture with the share it is sent at, the shown
    /// one checked), and a second tap puts the panel back. A pick folds the
    /// bar, so the new picture is in view.
    @ViewBuilder private var monitorsButton: some View {
        if let list = model.monitors, list.hasMenu {
            Button {
                open(.monitors)
            } label: {
                BarIcon(kit: .monitors)
            }
            // Stays on while the picture is an added screen.
            .buttonStyle(IconButtonStyle(on: opened == .monitors || list.fittedShown))
            .padFocus(model.padFocused(.monitors))
            .accessibilityLabel(w.monitors)
            .accessibilityValue(opened == .monitors ? "Shown" : "")
        }
    }

    /// Opens `tool`'s choice in the panel, or closes it if it is open.
    private func open(_ tool: BarTool) {
        controllerWhy = nil
        opened = opened == tool ? nil : tool
    }

    /// The choice `tool` opened, under the row: whole where the panel has
    /// room for it, else scrolling in what room there is, with a sign of
    /// more at each edge that has it. Never a popover or a system menu,
    /// which on a phone held sideways ran off the screen, covered the bar,
    /// and cut each preset's sentence short.
    private func choice(_ tool: BarTool) -> some View {
        let content: AnyView
        switch tool {
        case .monitors:
            guard let list = model.monitors else { return AnyView(EmptyView()) }
            content = AnyView(monitorsMenu(list))
        case .picture:
            content = AnyView(
                PictureMenu(
                    words: w, presets: model.picturePresets, chosen: model.picturePreset, editLayout: model.touchPad != nil, guest: model.guest != nil,
                    choose: { info in
                        model.setPicturePreset(info)
                        fold()
                    },
                    edit: {
                        opened = nil
                        model.editPadLayout()
                    }))
        case .statistics:
            content = AnyView(
                StatisticsPanel(
                    words: w, statistics: model.statistics, kept: $model.statisticsKept, forAi: model.forAi))
        default:
            return AnyView(EmptyView())
        }
        return AnyView(
            ViewThatFits(in: .vertical) {
                content
                ScrollMore { content }
            })
    }

    /// The Monitors menu; a pick folds the bar, so the new picture is in
    /// view.
    private func monitorsMenu(_ list: MonitorList) -> some View {
        MonitorsMenu(
            list: list, hostName: model.shownName,
            choose: { id in
                model.showMonitor(id)
                fold()
            },
            add: { way in
                model.addScreen(way)
                fold()
            },
            privacy: { on in
                model.setPrivacy(on)
                fold()
            },
            oneScreen: { on, sized in
                model.setOneScreen(on, sized: sized)
                fold()
            }
        )
    }

    /// Leave, set apart at the bar's end and always in view.
    private var leaveButton: some View {
        Button {
            model.perform(.leave)
        } label: {
            BarIcon("rectangle.portrait.and.arrow.right")
        }
        .buttonStyle(IconButtonStyle())
        .padFocus(model.padFocused(.leave))
        .accessibilityLabel(w.disconnectHost)
    }

    /// Every button of the unfolded bar but Leave, in the core's order for
    /// how the device is held (`sessionBar`): in the hand Keyboard and
    /// Trackpad lead; stood up like a laptop the deck is both, so Monitors,
    /// Mute, Picture and Guests lead.
    private var barTools: [BarTool] {
        var shape = model.barShape
        shape.deck = onDeck
        shape.canFullScreen = workspace.view.canFullScreen
        shape.mouse = RelativeMouse.available
        shape.shell = shell != nil
        shape.display = external.connected
        if showControllers { shape.controllers = max(shape.controllers, 1) }
        return sessionBar(shape: shape)
    }

    /// One button of the bar, erased: fifteen kinds in one type would
    /// nest as deep as the bar's three drawings already do.
    private func toolButton(_ tool: BarTool) -> AnyView {
        switch tool {
        case .fullScreen:
            // The screen alone on the whole display, or back to the tabs.
            return AnyView(
                Button {
                    fold()
                    workspace.setFullScreen(!workspace.view.fullScreen)
                } label: {
                    BarIcon(
                        workspace.view.fullScreen
                            ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                }
                .buttonStyle(IconButtonStyle(on: workspace.view.fullScreen))
                .accessibilityLabel(workspace.view.fullScreenLabel)
                .barLabel(workspace.words.fullScreen))
        case .keyboard:
            return AnyView(
                keyboardButton()
                    .padFocus(model.padFocused(.keyboard))
                    .barLabel(w.keyboard))
        case .trackpad:
            return AnyView(
                Button {
                    model.perform(.trackpad)
                } label: {
                    BarIcon("rectangle.and.hand.point.up.left")
                }
                .buttonStyle(IconButtonStyle(on: model.mode == .trackpad))
                .padFocus(model.padFocused(.trackpad))
                .accessibilityLabel(w.trackpad)
                .accessibilityValue(model.mode == .trackpad ? "On" : "Off")
                .barLabel(w.trackpad))
        case .touchController:
            // Disabled, with why and how to turn it on, where the computer
            // takes no controllers.
            let off = model.touchControllerOff
            return AnyView(
                Button {
                    if let off {
                        controllerWhy = controllerWhy == nil ? off : nil
                    } else {
                        controllerWhy = nil
                        model.setTouchPad(model.touchPad == nil)
                        fold()
                    }
                } label: {
                    BarIcon("gamecontroller")
                }
                .buttonStyle(IconButtonStyle(on: model.touchPad != nil))
                .opacity(off == nil ? 1 : Kit.disabledOpacity)
                .accessibilityLabel(w.touchController)
                .accessibilityValue(off ?? (model.touchPad != nil ? "On" : "Off"))
                .barLabel(w.controller))
        case .mouse:
            return AnyView(
                Button {
                    model.setMouseLocked(!model.mouseLocked)
                } label: {
                    BarIcon(model.mouseLocked ? "computermouse.fill" : "computermouse")
                }
                .buttonStyle(IconButtonStyle(on: model.mouseLocked))
                .accessibilityLabel(w.lockMouse)
                .accessibilityValue(model.mouseLocked ? "On" : "Off")
                .barLabel(w.mouse))
        case .seat:
            // What a guest may do here, as the computer's owner has it now.
            return AnyView(
                Menu {
                    if let seat = model.seat {
                        Section(seat.label) { Text(seat.detail) }
                    }
                } label: {
                    BarIcon("person.crop.circle.badge.clock")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel(model.seat?.label ?? w.guest)
                .barLabel(w.guest))
        case .send:
            return AnyView(
                Menu {
                    Button(action: pickFiles) { Label(w.sendFiles, systemImage: "folder") }
                    Button(action: pickPhotos) { Label(w.sendPhotos, systemImage: "photo.on.rectangle") }
                } label: {
                    BarIcon("square.and.arrow.up")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel(w.sendTo)
                .barLabel(w.send))
        case .terminal:
            // The computer's shell and files, without its screen.
            guard let shell else { return AnyView(EmptyView()) }
            return AnyView(
                Menu {
                    Button(action: shell.terminal) {
                        Label(w.openTerminal, systemImage: "terminal")
                        if let why = shell.why { Text(why) }
                    }
                    .disabled(shell.why != nil)
                    Button(action: shell.files) {
                        Label(w.browseFiles, systemImage: "folder")
                        if let why = shell.why { Text(why) }
                    }
                    .disabled(shell.why != nil)
                } label: {
                    BarIcon("terminal")
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel(w.terminalAndFiles)
                .barLabel(w.terminal))
        case .sound:
            return AnyView(muteButton.barLabel(model.muted ? w.unmute : w.mute))
        case .monitors:
            return AnyView(monitorsButton.barLabel(w.monitors))
        case .display:
            // A display plugged into this device: the picture there, or
            // back here.
            return AnyView(
                Button {
                    external.wanted.toggle()
                } label: {
                    BarIcon("tv")
                }
                .buttonStyle(IconButtonStyle(on: model.projected))
                .accessibilityLabel(model.projected ? workspace.words.externalOff : workspace.words.externalOn)
                .barLabel(w.display))
        case .here:
            return AnyView(hereButton)
        case .picture:
            return AnyView(pictureButton)
        case .controllers:
            return AnyView(
                Menu {
                    Section(w.controllers) {
                        ForEach(controllers.names.sorted(by: { $0.key < $1.key }), id: \.key) { slot, name in
                            Text("\(Int(slot) + 1): \(name)")
                        }
                    }
                    #if DEBUG
                        Button("Play Test Sequence") { controllers.playTestSequence() }
                    #endif
                } label: {
                    HStack(spacing: Kit.s4) {
                        BarIcon("gamecontroller")
                        Text("\(controllers.count)").kit(.code)
                    }
                }
                .buttonStyle(IconButtonStyle())
                .accessibilityLabel("\(w.controllers): \(controllers.count)")
                .barLabel(w.controllers))
        case .statistics:
            return AnyView(
                Button {
                    open(.statistics)
                } label: {
                    BarIcon(kit: .statistics)
                }
                .buttonStyle(IconButtonStyle(on: opened == .statistics))
                .padFocus(model.padFocused(.statistics))
                .accessibilityLabel(w.statistics)
                .accessibilityValue(opened == .statistics ? "Shown" : "")
                .barLabel(w.statistics))
        }
    }

    /// Here Now: the other devices that have this computer open, and a
    /// way to end their sessions. A guest is named as one, and looked
    /// after under Guests.
    private var hereButton: some View {
        Menu {
            if !model.others.isEmpty {
                Section(w.hereNow) {
                    ForEach(model.others, id: \.id) { other in
                        Text(hereName(device: other, asGuest: model.guest != nil))
                    }
                }
            }
            if model.guest == nil {
                Button {
                    model.inviteGuests()
                } label: {
                    Label(w.inviteGuest, systemImage: "person.badge.plus")
                }
                if model.others.contains(where: { !$0.guest }) {
                    Button(role: .destructive) {
                        model.disconnectOthers()
                    } label: {
                        Label(w.disconnectOthers, systemImage: "rectangle.portrait.and.arrow.right")
                    }
                }
            }
        } label: {
            HStack(spacing: Kit.s4) {
                BarIcon("person.2")
                // Guests only, for the owner: its own devices are under
                // Here Now.
                let count = hereButtonCount(others: model.others, guest: model.guest != nil)
                if count > 0 { Text("\(count)").kit(.code) }
            }
        }
        .buttonStyle(IconButtonStyle())
        .accessibilityLabel(model.others.isEmpty ? w.guests : hereNowLabel(others: model.others))
        .barLabel(model.guest == nil ? w.guests : w.hereNow)
    }

    /// What the computer's picture favors, remembered for it; and the
    /// touch controller's layout, while it is up. Its presets open in the
    /// panel, each with its whole sentence (`PictureMenu`).
    private var pictureButton: some View {
        Button {
            open(.picture)
        } label: {
            BarIcon("slider.horizontal.3")
        }
        .buttonStyle(IconButtonStyle(on: opened == .picture))
        .accessibilityLabel(w.picture)
        .accessibilityValue(opened == .picture ? "Shown" : "")
        .barLabel(w.picture)
    }
}

/// A button of the folded bar: its fill the kit's 38 inside the bar, its
/// target the bar's whole height.
private struct BarButtonStyle: ButtonStyle {
    var on = false
    @Environment(\.accent) private var accent

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: Kit.iconTouch, weight: .regular))
            .foregroundStyle(on ? accent.text : Kit.text)
            .frame(minWidth: Tokens.Bar.touch, minHeight: Tokens.Bar.button)
            .background {
                EdgeFill(
                    fill: configuration.isPressed ? Kit.rowHover : (on ? accent.soft : .clear), radius: Kit.radiusBarButton)
            }
            .padding(.vertical, Tokens.Bar.padding)
            .contentShape(Rectangle())
            .kitPress(configuration.isPressed)
    }
}

/// "Guest Watching" beside the computer's name, for its owner, while
/// guests are.
struct GuestChip: View {
    @ObservedObject var model: SessionModel

    var body: some View {
        let words = model.guest == nil ? guestChip(others: model.others) : ""
        if !words.isEmpty {
            Text(words).kit(.status).foregroundStyle(Kit.text).lineLimit(1)
                .padding(.horizontal, Kit.s8).padding(.vertical, Kit.s2)
                .overlay(Capsule().stroke(Kit.border, lineWidth: Kit.border1))
        }
    }
}

extension View {
    /// One of the Session Bar's buttons with its name under it, so none
    /// is a puzzle (brand/README.md, "Session Bar").
    func barLabel(_ label: String) -> some View {
        BarLabeled(label: label) { self }
    }
}

/// A computer's terminal and files, from its session's bar.
struct ShellActions {
    let name: String
    /// Why they cannot open, in words; nil when they can.
    let why: String?
    let terminal: () -> Void
    let files: () -> Void
}

/// A session that dropped and is trying again, or waking its computer, or
/// that has heard nothing from it for a few seconds: a slim banner at the
/// top, over the last picture, which stays as it was. The core's words
/// (what happened and since when, up to three lines, the width of the
/// banner) and its buttons: Disconnect first, so leaving is always here
/// however little room the Session Bar has, then Reconnect Now last.
/// As the desktop's banner, in two states: waiting for the next attempt
/// (the amber lamp, Reconnect Now), and an attempt running (Reconnect Now
/// says the core's "Connecting…" with the one spinner and takes no press).
private struct ReconnectingBannerView: View {
    let banner: ReconnectingBanner
    /// When the next attempt starts.
    let next: Date
    let act: (SessionAct) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s2) {
            TimelineView(.periodic(from: .now, by: 0.25)) { context in
                let attempting = context.date >= next
                // The buttons beside the heading while they fit; under it
                // on a narrow phone, or at large text.
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .center, spacing: Kit.s12) {
                        heading(attempting)
                        Spacer(minLength: 0)
                        buttons(attempting)
                    }
                    VStack(alignment: .leading, spacing: Kit.s8) {
                        heading(attempting)
                        HStack(spacing: Kit.s8) { buttons(attempting) }
                    }
                    // The smallest phone at large text: one under another.
                    VStack(alignment: .leading, spacing: Kit.s8) {
                        heading(attempting)
                        buttons(attempting)
                    }
                }
            }
            sentence(banner.body)
                .kit(.small).foregroundStyle(Kit.muted)
                .lineLimit(3)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, Kit.s16)
        .padding(.vertical, Kit.s12)
        .frame(maxWidth: Kit.dialog)
        .background { EdgeFill(fill: Kit.surface, radius: Kit.radiusPanel, border: Kit.borderStrong) }
        .floatingShadow()
        .accessibilityElement(children: .contain)
    }

    private func heading(_ attempting: Bool) -> some View {
        HStack(spacing: Kit.s12) {
            // One spinner: it moves to the button during an attempt. The
            // amber is the mark's; the banner is the surface
            // (brand/README.md, "Notice and Banner").
            ToneMark(lamp: attempting ? .warning : nil)
            Text(banner.title).kit(.label).foregroundStyle(Kit.text)
                .lineLimit(1)
        }
    }

    @ViewBuilder private func buttons(_ attempting: Bool) -> some View {
        ForEach(banner.buttons, id: \.label) { b in
            let busy = attempting && b.act == .reconnectNow
            Button { act(b.act) } label: {
                HStack(spacing: Kit.s8) {
                    if busy { KitSpinner(color: Kit.text) }
                    Text(busy ? banner.attempting : b.label)
                }
            }
            .kitButton(b.act == .close ? .quiet : .secondary)
            .disabled(busy)
        }
    }
}

/// When the session has ended or has no picture: a centered panel over the dimmed picture
/// says what happened, in one sentence, with its buttons.
private struct NotLivePanel<Buttons: View>: View {
    let title: String
    let text: String
    var busy = false
    /// What Copy for AI copies, where something went wrong.
    var forAi: String?
    @ViewBuilder let buttons: Buttons

    var body: some View {
        ZStack {
            Kit.backdrop.ignoresSafeArea()
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s16) {
                    VStack(alignment: .leading, spacing: Kit.s8) {
                        HStack(spacing: Kit.s12) {
                            if busy { KitSpinner(size: 12, color: Kit.text) }
                            Text(title).kit(.heading).foregroundStyle(Kit.text)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        sentence(text).kit(.body).foregroundStyle(Kit.muted)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                        if let forAi {
                            // Its icon lines up with the words above it.
                            CopyButton(forAi: { forAi }).padding(.leading, -Kit.s8)
                        }
                    }
                    // On one line at one shared width while they fit
                    // (three, with Open Terminal, do not on a phone);
                    // stacked otherwise, the action at the foot.
                    ButtonRow { buttons }
                }
                .padding(Kit.s24)
                .frame(maxWidth: Kit.dialog)
                .background(Kit.surface, in: Kit.continuous(Kit.radiusSheet))
                .overlay(Kit.continuous(Kit.radiusSheet).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1))
                .floatingShadow()
                .padding(Kit.s16)
                .frame(maxWidth: .infinity)
                .containerRelativeFrame(.vertical, alignment: .center) { length, _ in length }
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .transition(Motion.arrive)
    }
}

/// Why the session ended, and what can help, in the core's words and
/// buttons (`EndedPanel`), the main one last.
private struct EndedView: View {
    let panel: EndedPanel
    let model: SessionModel
    let dismiss: () -> Void
    /// Open Terminal, when SSH is on there.
    var terminal: (() -> Void)?

    var body: some View {
        NotLivePanel(title: panel.title, text: panel.body, forAi: panel.forAi) {
            if let terminal { Button(sessionWords(host: "").openTerminal, action: terminal).kitButton(.secondary) }
            ForEach(panel.buttons, id: \.label) { b in
                Button(b.label) { model.act(b.act, dismiss: dismiss) }
                    .kitButton(b.primary ? .primary : .secondary)
            }
        }
    }
}

/// Copies of picked files in this app's temporary folder: the picker's
/// URLs are only lent, and the core reads the files after it returns.
func copies(of urls: [URL]) -> [URL] {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    return urls.compactMap { url in
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let copy = dir.appendingPathComponent(url.lastPathComponent)
        do {
            try FileManager.default.copyItem(at: url, to: copy)
            return copy
        } catch {
            NSLog("send: could not copy %@: %@", url.lastPathComponent, error.localizedDescription)
            return nil
        }
    }
}

/// Picked photos and videos, written to this app's temporary folder
/// under the names Photos gives them (`IMG_0042.HEIC`), or a numbered
/// name when it gives none.
func copies(of items: [PhotosPickerItem]) async -> [URL] {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    var out: [URL] = []
    for (i, item) in items.enumerated() {
        if let picked = try? await item.loadTransferable(type: PickedFile.self) {
            let url = dir.appendingPathComponent(picked.url.lastPathComponent)
            if (try? FileManager.default.moveItem(at: picked.url, to: url)) != nil {
                out.append(url)
                continue
            }
        }
        guard let data = try? await item.loadTransferable(type: Data.self) else { continue }
        let ext = item.supportedContentTypes.first?.preferredFilenameExtension ?? "jpg"
        let url = dir.appendingPathComponent("photo-\(i + 1).\(ext)")
        if (try? data.write(to: url)) != nil { out.append(url) }
    }
    return out
}

/// A picked photo or video as the file Photos hands over, copied before
/// the system takes its own copy back.
private struct PickedFile: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .item) { received in
            let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let copy = dir.appendingPathComponent(received.file.lastPathComponent)
            try FileManager.default.copyItem(at: received.file, to: copy)
            return PickedFile(url: copy)
        }
    }
}

/// Shows a session's stream view where SwiftUI puts it, and keeps the
/// keyboard in step with the model. The view is the session's own
/// (`SessionModel.stream`), one for its whole life: this only holds it,
/// so it keeps its zoom and pointer when it moves between being shown
/// alone and being a tile.
struct StreamRepresentable: UIViewRepresentable {
    @ObservedObject var model: SessionModel

    func makeUIView(context: Context) -> Holder {
        let holder = Holder()
        let view = model.stream()
        if view.superview == nil { holder.hold(view) }
        // Taking the view from where it was takes the focus from it, which
        // inside this update spins the main thread for good (as below): a
        // phone stood up like a laptop with its screen open made it so.
        let model = self.model
        DispatchQueue.main.async {
            if view.superview !== holder { holder.hold(view) }
            guard model.isFront else { return }
            if model.keyboardUp { view.keyboard.becomeFirstResponder() } else { view.becomeFirstResponder() }
        }
        return holder
    }

    func updateUIView(_ holder: Holder, context: Context) {
        let view = model.stream()
        if view.superview == nil { holder.hold(view) }
        // Keys go to the screen in front; another one's keyboard is down.
        guard model.isFront, view.superview === holder else { return }
        let wantsKeyboard = model.keyboardUp
        guard wantsKeyboard != view.keyboard.isFirstResponder else { return }
        // After this update, not inside it: a first responder changed here
        // re-entered SwiftUI's update (`_didChange(toFirstResponder:)`),
        // and once spun the main thread in an attribute cycle with the
        // keyboard raised while the quiet banner counted the seconds.
        let model = self.model
        DispatchQueue.main.async {
            guard model.isFront, view.superview === holder, model.keyboardUp == wantsKeyboard
            else { return }
            if wantsKeyboard {
                if !view.keyboard.isFirstResponder { view.keyboard.becomeFirstResponder() }
            } else if view.keyboard.isFirstResponder {
                _ = view.keyboard.resignFirstResponder()
                view.becomeFirstResponder()
            }
        }
    }

    final class Holder: UIView {
        func hold(_ view: UIView) {
            view.removeFromSuperview()
            view.frame = bounds
            view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            addSubview(view)
        }
    }
}

extension View {
    /// The focus ring (brand/README.md, "Accessibility": 2 points, 2 away,
    /// in the accent) on the Session Bar's button a controller's D-pad has
    /// reached.
    func padFocus(_ focused: Bool) -> some View {
        modifier(PadFocusRing(focused: focused))
    }
}

private struct PadFocusRing: ViewModifier {
    let focused: Bool
    @Environment(\.accent) private var accent

    func body(content: Content) -> some View {
        content.overlay {
            if focused {
                // Stroked inward from 4 out: its inner edge, 2 from the
                // control, turns on the control's 8 plus those 2.
                Kit.continuous(Kit.radiusControl + 4)
                    .strokeBorder(accent.accent, lineWidth: 2)
                    .padding(-4)
                    .allowsHitTesting(false)
            }
        }
    }
}

/// The Session Bar's buttons in the room beside Disconnect
/// (brand/README.md, "Session Bar"): whole where they fit; else a window of
/// whole buttons between two chevron lanes, spaced to fill it, which comes
/// to rest on a whole button, so no button is ever cut at an edge
/// (`bar_row`). A chevron shows where the row goes on and moves it a
/// window's worth less one. They are for the eye and the finger; a screen
/// reader reaches every button in order anyway.
private struct BarButtons: View {
    let tools: [BarTool]
    /// The button at the window's leading edge, while the row scrolls.
    @Binding var first: BarTool?
    let button: (BarTool) -> AnyView
    @ScaledMetric(relativeTo: .caption) private var scaled = Kit.control + Kit.s20
    @State private var room: CGFloat = 0

    var body: some View {
        let row = barRow(
            room: Double(room), button: Double(barButtonWidth(scaled)), gap: Double(Kit.s2),
            lane: Double(Kit.s24), count: UInt32(tools.count))
        Group {
            if room <= 0 {
                // Its height, until the room is known.
                if let tool = tools.first { button(tool).hidden() }
            } else if !row.scrolls {
                HStack(spacing: Kit.s2) { buttons }
            } else {
                HStack(spacing: 0) {
                    chevron(back: true, row)
                    ScrollViewReader { proxy in
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: CGFloat(row.gap)) { buttons }
                                .scrollTargetLayout()
                        }
                        .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
                        .scrollPosition(id: $first, anchor: .leading)
                        // Drawn anew (a choice opening), it starts where it was.
                        .onAppear {
                            if let first { proxy.scrollTo(first, anchor: .leading) }
                        }
                    }
                    .frame(width: CGFloat(row.width))
                    chevron(back: false, row)
                }
            }
        }
        // The room is what the row is given, whatever it shows of it.
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { room = $0 }
    }

    private var buttons: some View {
        ForEach(tools, id: \.self) { tool in button(tool) }
    }

    /// The window's leading button's place in the row.
    private var at: Int { first.flatMap { tools.firstIndex(of: $0) } ?? 0 }

    private func chevron(back: Bool, _ row: BarRow) -> some View {
        let shown = Int(row.shown)
        let more = back ? at > 0 : at + shown < tools.count
        return Button {
            let page = Int(row.page)
            let to = back ? max(0, at - page) : min(tools.count - shown, at + page)
            withAnimation(Motion.animation(.move)) { first = tools[to] }
        } label: {
            Image(systemName: back ? "chevron.left" : "chevron.right")
                .font(.system(size: Kit.s12, weight: .semibold))
                .foregroundStyle(Kit.muted)
                .frame(width: Kit.s24, height: Kit.control)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(more ? 1 : 0)
        .disabled(!more)
        .animation(Motion.animation(more ? .enter : .leave), value: more)
        .accessibilityHidden(true)
    }
}

/// A choice taller than the open panel's room, scrolling under the bar's
/// row (brand/README.md, "Divider and Scrollbar"): the scroll bar shows as
/// it opens, and each edge with more past it has the hairline and the 24
/// fade from the bar's fill, at the bottom until its end and at the top
/// once it is scrolled.
private struct ScrollMore<Content: View>: View {
    @ViewBuilder let content: Content
    @State private var cut = ScrollCut()

    var body: some View {
        ScrollView { content }
            // Nothing of it past the panel's room.
            .clipped()
            .scrollIndicatorsFlash(onAppear: true)
            .scrollBounceBehavior(.basedOnSize)
            .modifier(TrackScrollCut(cut: $cut))
            .overlay(alignment: .top) { if cut.top { edge(top: true) } }
            .overlay(alignment: .bottom) { if cut.bottom { edge(top: false) } }
    }

    private func edge(top: Bool) -> some View {
        VStack(spacing: 0) {
            if top { Rectangle().fill(Kit.border).frame(height: Kit.border1) }
            LinearGradient(
                colors: [Kit.bar, Kit.bar.opacity(0)], startPoint: top ? .top : .bottom,
                endPoint: top ? .bottom : .top
            )
            .frame(height: Kit.s24)
            if !top { Rectangle().fill(Kit.border).frame(height: Kit.border1) }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .transition(.opacity)
    }
}

/// Which edges of a scrolled choice have more past them.
struct ScrollCut: Equatable {
    var top = false
    var bottom = true
}

/// Where a scrolled choice is cut, as it scrolls (iOS 18); before that,
/// the bottom edge alone, as it opens.
struct TrackScrollCut: ViewModifier {
    @Binding var cut: ScrollCut

    func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.onScrollGeometryChange(for: ScrollCut.self) { geo in
                ScrollCut(
                    top: geo.contentOffset.y > 0.5,
                    bottom: geo.contentOffset.y + geo.containerSize.height < geo.contentSize.height - 0.5)
            } action: { _, now in
                withAnimation(Motion.animation(.move)) { cut = now }
            }
        } else {
            content
        }
    }
}

extension View {
    /// Clipped to the shape `EdgeFill` draws at the radius of a card.
    @ViewBuilder fileprivate func clippedToEdge() -> some View {
        if #available(iOS 26.0, *) {
            clipShape(ConcentricRectangle(corners: .concentric(minimum: .fixed(Kit.radiusBar)), isUniform: false))
        } else {
            clipShape(Kit.continuous(Kit.radiusBar))
        }
    }
}

/// What starts the pill's rest over: a touch, or whether it may rest.
private struct RestKey: Equatable {
    let touched: Date
    let rests: Bool
}

/// A bar button's width at the text size `scaled` (`Kit.control + Kit.s20`,
/// scaled) stands for: it grows by up to half again.
private func barButtonWidth(_ scaled: CGFloat) -> CGFloat { min(scaled, (Kit.control + Kit.s20) * 1.5) }

/// One of the Session Bar's buttons with its name under it: one width for
/// every button of the row, which grows with the text size (up to half
/// again), so a longer name shrinks a little rather than run into its
/// neighbor or lose its end.
private struct BarLabeled<Content: View>: View {
    let label: String
    @ViewBuilder let content: Content
    @ScaledMetric(relativeTo: .caption) private var width = Kit.control + Kit.s20

    var body: some View {
        VStack(spacing: 0) {
            content
            Text(label).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                // Past the largest standard size the names stop growing (the
                // icons and the panel's words still do), so each reads whole.
                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                .minimumScaleFactor(0.6)
                // A little air at each side, so two names never touch.
                .padding(.horizontal, Kit.s2)
                .accessibilityHidden(true)
        }
        .frame(width: barButtonWidth(width))
    }
}

/// The picture's state on the pill, beside the delay (brand/README.md,
/// "Picture State"): the gauge in amber, and its label beside it for a
/// moment as it begins. It never covers the picture.
struct PictureStateMark: View {
    let state: PictureState
    let cue: Bool

    var body: some View {
        HStack(spacing: Kit.s4) {
            Image(systemName: "gauge.with.dots.needle.33percent")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(Kit.warning)
            if cue {
                Text(state.label).kit(.status).foregroundStyle(Kit.text)
                    .fixedSize()
                    .transition(.opacity)
            }
        }
        .animation(Motion.animation(cue ? .enter : .leave), value: cue)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(state.label)
    }
}

/// What the picture's state means, in the open Session Bar: the gauge, its
/// title, and what comes next with its numbers.
struct PictureStateWords: View {
    let state: PictureState

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
            Image(systemName: "gauge.with.dots.needle.33percent")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Kit.warning)
            VStack(alignment: .leading, spacing: Kit.s2) {
                Text(state.title).kit(.small).foregroundStyle(Kit.text)
                Text(state.detail).kit(.small).foregroundStyle(Kit.muted)
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

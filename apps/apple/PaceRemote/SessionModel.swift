import Combine
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import VideoToolbox

/// One session with a host: the Rust core's `Session`, the decoder, and the
/// state SwiftUI shows.
@MainActor
final class SessionModel: ObservableObject, Identifiable {
    enum Phase {
        /// Reaching the computer: the core's heading and line ("Waking
        /// studio…" and what was asked, while it wakes).
        case connecting(title: String, message: String)
        case connected(StreamInfo)
        /// A working session dropped; the core is trying again, or waking
        /// the computer. The last picture stays, readable, under the core's
        /// banner (since when nothing arrived, and why). The next attempt
        /// starts at `next`: until then the session waits, after it an
        /// attempt runs.
        case reconnecting(ReconnectingBanner, next: Date)
        /// Over: how, the core's words, and its panel.
        case ended(EndKind, String, EndedPanel)
    }

    let id = UUID()
    let host: HostEntry
    @Published private(set) var phase: Phase = .connecting(title: "", message: "") {
        didSet {
            // The screen stays on while the session is wanted; an ended one
            // gives it back.
            if case .ended = phase {
                ScreenAwake.hold(false, for: id)
            } else {
                ScreenAwake.hold(!leaving, for: id)
            }
        }
    }
    /// What Statistics shows, read once a second.
    @Published private(set) var statistics = Statistics(facts: [], notes: [], brief: "")
    /// Nil while there is a picture; otherwise the not-live panel's words
    /// (`Session.noPicture`).
    @Published private(set) var noPicture: NoPicturePanel?
    /// Nothing has arrived from the computer for a few seconds
    /// (`quietBanner`): the banner over the frozen picture, the amber lamp
    /// and its word. What is typed meanwhile is dropped, in the core.
    @Published private(set) var quiet: ReconnectingBanner?
    /// The banner over the last picture while the computer is lost:
    /// reconnecting to it, or hearing nothing from it.
    var banner: ReconnectingBanner? {
        if case let .reconnecting(banner, _) = phase { return banner }
        return quiet
    }
    /// When the banner's next attempt starts: never for a quiet one, which
    /// waits for the computer to answer on the connection it has.
    var bannerNext: Date {
        if case let .reconnecting(_, next) = phase { return next }
        return .distantFuture
    }
    /// The connection's quality and its delay, for the Meter.
    @Published private(set) var quality: Quality?
    /// The delay every Session Bar shows, in the core's words.
    @Published private(set) var delay: String?
    /// How tall the typing preview over the keyboard stands, while it
    /// shows: the Session Bar's pill keeps above it.
    @Published var typingBarHeight: CGFloat = 0
    @Published var keyboardUp = false {
        didSet { follow.keyboardChanged(up: keyboardUp) }
    }
    /// The laptop deck is showing: it is the keyboard, so the computer's
    /// text fields raise no other over it, and the trackpad, so the lid
    /// above it is touched where a finger lands, as a touchscreen laptop's.
    var onDeck = false {
        didSet {
            streamView?.restsOnHinge = onDeck
            streamView?.mode = touchedAs
        }
    }

    /// How a touch on the picture acts: as chosen, or directly on a
    /// laptop's lid.
    private var touchedAs: TouchMode { onDeck ? .direct : mode }
    /// When the keyboard follows the computer's text fields: the core's.
    private let follow = KeyboardFollow()
    /// Lock the Mouse, on an iPad with a mouse.
    @Published private(set) var mouseLocked = false {
        didSet {
            if mouseLocked != oldValue { session?.setPointerFollowed(on: mouseLocked) }
        }
    }
    private lazy var relativeMouse: RelativeMouse = {
        let mouse = RelativeMouse()
        mouse.session = { [weak self] in self?.session }
        mouse.onRefused = { [weak self] in
            guard let self else { return }
            self.mouseLocked = false
            self.tell(says(moment: .mouseNotLocked(why: "iPadOS locks it only for an app filling the screen")))
        }
        return mouse
    }()
    /// The on-screen keyboard types for a terminal: remembered for this
    /// computer.
    @Published var terminalKeyboard: Bool {
        didSet {
            TerminalKeyboard.set(terminalKeyboard, for: host.address)
            streamView?.keyboard.terminal = terminalKeyboard
        }
    }
    /// What Paste presses on this computer: remembered for it.
    @Published var pasteKey: PasteKey {
        didSet { pasteKey.remember(for: host.address) }
    }
    /// Game controllers passed to the host.
    let controllers = Controllers()
    /// The controller drawn over the picture, while it is shown.
    @Published private(set) var touchPad: TouchGamepad?
    /// The touch controller's layout while the person edits it: the pad
    /// takes every touch and sends the computer nothing. Nil while it
    /// plays.
    @Published private(set) var padEdit: PadEdit?

    /// Starts editing the touch controller's layout.
    func editPadLayout() {
        guard let pad = touchPad, padEdit == nil else { return }
        barUnfolded = false
        padEdit = pad.beginEdit()
    }

    /// Fingers moved or sized a control.
    func padEdited(_ edit: PadEdit) {
        if padEdit != nil { padEdit = edit }
    }

    func sizePadControl(larger: Bool) {
        guard padEdit != nil, let pad = touchPad else { return }
        padEdit = pad.editSize(larger: larger)
    }

    /// Back to the layout the controller comes with, for the way the
    /// device is held now.
    func resetPadLayout() {
        guard padEdit != nil, let pad = touchPad else { return }
        padEdit = pad.resetLayout()
    }

    /// Done editing: the layout is kept, and the controller plays again.
    func donePadLayout() {
        _ = touchPad?.endEdit()
        padEdit = nil
        streamView?.padChanged()
    }

    /// Where the touch controller is in its window, after its last layout:
    /// the Session Bar keeps its pill clear of the controls, and the
    /// picture takes the room between them.
    @Published var touchPadFrame: CGRect = .zero {
        didSet { streamView?.padChanged() }
    }
    /// The touch controller is drawn over the picture (not in a tile, nor
    /// in a foldable's deck half, where it has its own room).
    var touchPadOverPicture = false {
        didSet { if touchPadOverPicture != oldValue { streamView?.padChanged(toggled: true) } }
    }

    /// The room a picture of `size` is fitted in while the touch controller
    /// is over it, in `view`'s points: between its controls where it loses
    /// nothing there (`pace-client`'s `touch_pad.rs`), else nil.
    private func pictureRoom(_ size: CGSize, in view: UIView?) -> CGRect? {
        guard let pad = touchPad, touchPadOverPicture, touchPadFrame != .zero, let view,
            let room = pad.pictureRoom(width: size.width, height: size.height)
        else { return nil }
        let inWindow = CGRect(
            x: touchPadFrame.minX + room.x, y: touchPadFrame.minY + room.y, width: room.width, height: room.height)
        return view.convert(inWindow, from: nil)
    }
    /// The Session Bar is unfolded. While it is, controllers work it and
    /// the game sees them at rest.
    @Published var barUnfolded = false {
        didSet {
            controllers.barOpen = barUnfolded
            if !barUnfolded { padFocus = nil }
        }
    }
    /// Which of `padItems` a controller's D-pad has reached in the
    /// unfolded bar; nil until it moves there.
    @Published private(set) var padFocus: Int?
    /// The computer's encoder in words, as it said when the session
    /// connected; empty from a computer that does not say.
    private var hostEncoder = ""
    /// The zoomed-in hint was said in this session: once is enough.
    private var zoomHinted = false
    /// Notices that wait their turn (`WaitingNotice`), the next first,
    /// each until it has been shown through.
    private var waiting: [SessionNotice] = []
    /// Statistics' one line stays over the picture (Keep in View):
    /// remembered for this computer.
    @Published var statisticsKept = false {
        didSet { session?.setStatisticsKept(on: statisticsKept) }
    }

    private let device: Device
    private weak var app: AppModel?
    private(set) var session: Session?
    /// Files dragged to the picture's edge on the computer, ready to be
    /// lifted into another app (an iPad's).
    @Published var dragChip: DragChip?
    private var toldDragGap = false
    let decoder = VideoDecoder()
    /// The view that shows this session's picture and takes its touches,
    /// once something shows it: one for the session's life, moved between
    /// the places that draw it (alone, a tile among others), so the zoom,
    /// the pointer and the typing stay as they were.
    private(set) var streamView: StreamView?

    /// Among several open screens, this is the one in front: keys, the
    /// clipboard, sound and controllers follow it (`OpenView.keysTo`).
    /// The only session of a window always is.
    var isFront = true {
        didSet {
            guard isFront != oldValue else { return }
            frontChanged()
        }
    }

    /// Something shows this session's picture. One open behind another
    /// decodes nothing until it is shown again.
    var isShown = true {
        didSet {
            guard isShown != oldValue else { return }
            decoder.hidden = !isShown
            // Opened behind another, it still gets its first picture.
            if !isShown, decoder.sizeNow == .zero { return frontChanged() }
            session?.setStreamHidden(hidden: !isShown)
            if isShown { shownSince = Date() }
        }
    }
    /// When the picture was last brought back into view: its next frame
    /// is a keyframe on its way.
    private var shownSince = Date.distantPast

    /// The picture is on a display plugged into this device, which is
    /// then its trackpad and keyboard (`ExternalDisplay`).
    @Published private(set) var projected = false

    /// Whether a swipe in from an edge goes to the next open thing: a
    /// phone with more than one open.
    var edgeSwipes = false {
        didSet { streamView?.edgeSwipes = edgeSwipes }
    }

    /// A touch reached this session's picture: among screens side by
    /// side, it is the one keys go to now.
    var onTouched: (() -> Void)?
    /// When a finger last came down on the picture: the Session Bar's pill
    /// rests out of sight a few seconds after, and comes back with it.
    @Published private(set) var touchedAt = Date()
    /// A swipe in from the left (-1) or right (1) edge on a phone: the
    /// open thing before or after this one.
    var onEdgeSwipe: ((Int) -> Void)?
    private var leaving = false
    private var statsTimer: Timer?
    /// Frames the core gave up on, as of the last statistics, and until
    /// when the Meter shows the connection a step worse for it.
    private var givenUp: UInt64 = 0
    private var troubledUntil: Date?
    private var watching: [NSObjectProtocol] = []
    /// What to call the host: its fleet name once the host has said it.
    @Published private(set) var shownName: String
    /// What the host shares, once it said: (clipboard, files).
    @Published private(set) var sharing: (clipboard: Bool, files: Bool)?
    /// A notice at the top of the session: sending files (progress, then
    /// how it ended), what Paste pressed, a mode changing.
    @Published private(set) var notice: SessionNotice?
    /// The picture's state while it is less than it could be (turned
    /// down, or not kept up with): a mark on the pill beside the Meter,
    /// its words in the open bar, never a notice over the picture
    /// (`pictureState`). `stateCued` while its label shows as it begins.
    @Published private(set) var pictureState: PictureState?
    @Published private(set) var stateCued = false
    private var stateCueEnd: DispatchWorkItem?
    /// The host's monitors and which one the picture shows, once it said.
    @Published private(set) var monitors: MonitorList?
    /// Whether this session tells its host the link is metered: a path iOS
    /// calls expensive or constrained, with Save Data chosen in Settings.
    @Published private(set) var metered = DataSaving.shared.metered
    private var meteredWatch: AnyCancellable?
    /// Whether this session shares the clipboard: Settings' choice when it
    /// opened, then the Session Bar's switch, for this session alone.
    @Published private(set) var clipboardShared = ClipboardSharing.shared.on
    /// What a hardware keyboard's Cmd presses, as Settings has it.
    private var commandWatch: AnyCancellable?
    /// The monitor last shown alone, where the all-monitors picture starts.
    private var lastAlone: String?
    /// What the picture showed at the last look, to say when it changes.
    private var shownBefore: String?
    /// The host's operating system (`linux`, `windows`, `macos`), or empty.
    @Published private(set) var hostOS = ""
    /// Whether this reconnect has said that typing is not being sent.
    private var toldTypingDropped = false
    /// Touches as a trackpad or as direct pointing; remembered on this
    /// device.
    @Published var mode = TouchMode.remembered {
        didSet {
            // A second screen is touched directly, which says nothing of
            // how this device is used otherwise.
            if !secondScreen { mode.remember() }
            streamView?.mode = touchedAs
        }
    }
    /// The host's sound is muted on this device.
    @Published var muted = false {
        didSet { session?.setMuted(muted: muted || !isFront) }
    }
    /// Why there is no sound, once the host said; nil while it plays.
    @Published private(set) var soundOff: String?
    private var player: AudioPlayer?
    private var recorder: MicrophoneRecorder?
    /// The person has Use My Microphone on.
    @Published private(set) var microphoneOn = false
    private var noticeClear: DispatchWorkItem?

    init(device: Device, host: HostEntry, app: AppModel) {
        self.device = device
        self.host = host
        self.app = app
        self.shownName = host.label
        self.terminalKeyboard = TerminalKeyboard.isOn(for: host.address)
        self.pasteKey = PasteKey.chosen(for: host.address)
        if case let .some(.some(id)) = MonitorChoice.remembered(for: host.address) { lastAlone = id }
        // Out of sight, the computer sends no picture: iOS suspends the app
        // within seconds and takes its decoder, and the computer would
        // otherwise go on sending into a link that stopped answering. Back,
        // a picture comes at once, and a session whose connection did not
        // live through it connects again (`Session::set_away`).
        let center = NotificationCenter.default
        watching = [
            center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) {
                [weak self] _ in
                MainActor.assumeIsolated {
                    self?.session?.setAway(away: true)
                    self?.decoder.away()
                }
            },
            center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) {
                [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.shownSince = Date()
                    self.session?.screenLetGo()
                    self.session?.setAway(away: false)
                }
            },
        ]
        // Low Power Mode and a hot phone hold a ProMotion screen at 60: as
        // either changes, the screen is asked for its fastest again.
        for name in [Notification.Name.NSProcessInfoPowerStateDidChange, ProcessInfo.thermalStateDidChangeNotification] {
            watching.append(
                center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.session?.screenLetGo() }
                })
        }
        // The path or the setting changed: the host hears at once, and a
        // reconnect's hello says it again.
        let saving = DataSaving.shared
        meteredWatch = Publishers.CombineLatest(saving.$pathMetered, saving.$choice)
            .map { $0 && $1 == .saveData }
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] metered in
                guard let self, metered != self.metered else { return }
                self.metered = metered
                self.session?.setMetered(metered: metered)
            }
        controllers.onAsk = { [weak self] ask in self?.padAsked(ask) }
        controllers.onArrived = { [weak self] in self?.setTouchPad(false) }
        controllers.onRefused = { [weak self] why in
            self?.tell(says(moment: .controllerRefused(why: why)))
        }
        commandWatch = CommandKey.shared.$choice
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] choice in
                // No key stays held under the old meaning.
                self?.streamView?.keyboard.releaseHeldKeys()
                self?.session?.setCommandAsControl(on: choice != .superKey)
                self?.session?.setControlSwapped(on: choice == .swapped)
            }
    }

    deinit {
        watching.forEach(NotificationCenter.default.removeObserver)
    }

    /// Whether the next connection ends every other device's session on
    /// the computer: set only by the person's Disconnect Others, and used
    /// once.
    private var takeOverNext = false
    /// The next session wakes the computer first: the panel's Wake.
    private var wakeNext = false

    /// This device is the computer's guest: the invite that lets it in.
    /// Set before `start`.
    var guest: GuestTicket?
    /// What a guest may do here now, as the computer's owner has it.
    @Published private(set) var seat: GuestSeat?

    /// The other devices that have this computer open now: they see the
    /// same picture and control it too (the bar's Here Now).
    @Published private(set) var others: [OtherDevice] = []

    /// Invite a Guest for this computer, and look after its guests.
    func inviteGuests() {
        app?.start(.inviteGuest(computer: host.name))
    }

    /// The Session Bar's Share the Clipboard: this session alone, at once
    /// (`Session::share_clipboard_here`); Settings keep the default.
    func shareClipboardHere(_ on: Bool) {
        clipboardShared = on
        if let lines = session?.shareClipboardHere(on: on) { tell(lines) }
    }

    /// Ends every other device's session on this computer.
    func disconnectOthers() {
        guard !others.isEmpty, let lines = session?.disconnectOthers() else { return }
        tell(lines)
    }

    /// Reads who else has the computer open, and says so when a device
    /// arrives or leaves.
    private func refreshOthers() {
        let lines = session?.hereNowNews(host: shownName) ?? []
        let now = session?.hereNow() ?? []
        if now != others { others = now }
        if guest != nil {
            let seat = session?.guestSeat()
            if seat != self.seat { self.seat = seat }
        }
        tell(lines)
        // A guest left with nothing to see by what this computer shows
        // now: said once, with what puts it right.
        if let blank = session?.takeGuestBlank(host: shownName) {
            let fix: () -> Void
            switch blank.fix {
            case let .showMonitor(id): fix = { [weak self] in self?.showMonitor(id) }
            case .oneScreenOff: fix = { [weak self] in self?.setOneScreen(false, sized: false) }
            case .chooseScreens: fix = { [weak self] in self?.inviteGuests() }
            }
            show(SessionNotice(text: blank.title, detail: blank.detail, action: blank.fixLabel), action: fix)
        }
    }

    func start() {
        guard session == nil else { return }
        leaving = false
        phase = .connecting(title: "", message: "")
        let listener = Listener(model: self, decoder: decoder)
        decoder.onDecodeFailed = { [weak self] why in
            // Called on the frame thread or the decoder's; the session is
            // thread-safe.
            self?.sessionForDecoder?.decodeFailed(why: why)
        }
        decoder.onKeyframeNeeded = { [weak self] in
            Task { @MainActor in self?.session?.requestKeyframe() }
        }
        decoder.onShown = { [weak self] captureUs in
            // Called on the decoder's thread; the session is thread-safe.
            self?.sessionForDecoder?.frameShown(captureUs: captureUs)
        }
        let options = ConnectOptions(
            deviceName: UIDevice.current.name,
            codecs: VideoDecoder.offeredCodecs(),
            // Everything this app offers decodes on the media engine.
            hardwareCodecs: VideoDecoder.offeredCodecs(),
            codecs444: VideoDecoder.offered444(),
            h264Recovery: VideoDecoder.takesH264Recovery,
            // As Settings, Sessions, Picture says: the next connection.
            maxFps: UInt32(PictureChoice.shared.screenRate),
            bitrateKbps: 0,
            screenFps: UInt32(PictureChoice.shared.screenRate),
            picture: PictureChoice.shared.choice,
            sound: true,
            // Physical pixels, the way round it is held: the core turns
            // them to landscape for the picture, and a screen made for this
            // device (an added screen) is made this way round.
            displayWidth: UInt32(heldUpright ? min(UIScreen.main.nativeBounds.width, UIScreen.main.nativeBounds.height) : max(UIScreen.main.nativeBounds.width, UIScreen.main.nativeBounds.height)),
            displayHeight: UInt32(heldUpright ? max(UIScreen.main.nativeBounds.width, UIScreen.main.nativeBounds.height) : min(UIScreen.main.nativeBounds.width, UIScreen.main.nativeBounds.height)),
            // What a screen the computer makes for this device is given
            // (an added screen), so text there is the size it is here.
            displayScale: UInt32((UIScreen.main.nativeScale * 100).rounded()),
            takeOver: takeOverNext,
            secondScreen: secondScreen,
            // Settings' Video Codec, asked for apart: the computer says
            // why when it sends another (`codecNote`).
            askedCodec: VideoDecoder.askedCodec(),
            wake: wakeNext)
        (takeOverNext, wakeNext) = (false, false)
        NSLog("picture: %@, asking %d fps (this screen shows %d)", presetKey(preset: PictureChoice.shared.choice), options.maxFps, PictureChoice.shared.screenRate)
        let session =
            if let guest {
                device.connectGuest(
                    computer: guest.computer, link: guest.link, name: guest.name, options: options, listener: listener)
            } else {
                device.connect(name: host.name, address: host.address, options: options, listener: listener)
            }
        self.session = session
        sessionForDecoder = session
        // Both go in the hello, sent after the handshake: the link's cost,
        // and the monitor this computer showed last time.
        session.setMetered(metered: metered)
        session.setClipboardShared(on: clipboardShared)
        // A press carried to the picture's edge: an iPad has another app
        // beside this one to drop on, an iPhone does not.
        session.setDragOutAtEdge(on: UIDevice.current.userInterfaceIdiom == .pad)
        session.setPointerChoice(choice: TouchChoices.shared.pointer)
        session.setCommandAsControl(on: CommandKey.shared.asControl)
        session.setControlSwapped(on: CommandKey.shared.swapped)
        session.setFocused(focused: isFront)
        if guest == nil, let choice = MonitorChoice.remembered(for: host.address) {
            session.showMonitor(id: choice)
        }
        // The size the hello gave, until the monitors say what is shown: a
        // window's size here would remake an added screen as it opens.
        streamView?.madeForThisDevice = true
        streamView?.resendDisplaySize()
    }

    /// Its picture is on this device's screen now, not behind a page or
    /// another tab. Leaving it, the picture is kept for the computer's card.
    var inView = false {
        didSet { if oldValue, !inView { keepPicture(.leaving) } }
    }

    /// Keeps the picture shown for the computer's card, when the core's
    /// rules let it (`Session.pictureDue`).
    func keepPicture(_ moment: PictureMoment) {
        // Just back in view, what the decoder holds is from before it left.
        guard let session, Date().timeIntervalSince(shownSince) > 2, let image = decoder.lastPicture,
            session.pictureDue(moment: moment)
        else { return }
        PictureTaker.take(image, for: session)
    }

    /// The same session, reachable from the decode thread.
    nonisolated(unsafe) fileprivate var sessionForDecoder: Session?

    /// Why the touch controller can't play on this computer now, with how
    /// to let it (the core's words); nil while it can.
    var touchControllerOff: String? { session?.touchControllerOff(computer: shownName) }

    /// Shows the controller drawn over the picture, or takes it away. A
    /// real controller that arrives takes its place.
    func setTouchPad(_ on: Bool) {
        guard on else {
            touchPad?.hide()
            touchPad = nil
            padEdit = nil
            touchPadFrame = .zero
            return
        }
        guard touchPad == nil, let session else { return }
        let pad = TouchGamepad(session: session)
        // Where the person put each control, kept with this device's data.
        if let dir = try? AppModel.dataDirectory() { pad.keepLayoutsIn(dataDir: dir.path) }
        if pad.show() {
            touchPad = pad
            streamView?.padChanged()
        } else {
            tell(says(moment: .noTouchController(host: shownName, why: session.touchControllerOff(computer: shownName))))
        }
    }

    /// The picture preset of this computer, as it is now.
    var picturePreset: PicturePreset { session?.picturePreset() ?? .balanced }

    /// Chooses this computer's picture preset: remembered for it, and in
    /// effect at once.
    func setPicturePreset(_ info: PresetInfo) {
        session?.setPicturePreset(preset: info.preset)
        syncScalerPreference()
        tell(says(moment: .pictureChosen(preset: info.preset, mouse: false)))
        objectWillChange.send()
    }

    /// The presets, as each reads on this device.
    var picturePresets: [PresetInfo] { session?.picturePresets() ?? PictureChoice.shared.presets }

    private func syncScalerPreference() {
        decoder.smooth = session?.smoothPresents() ?? false
        let bilinear = session?.prefersBilinear() ?? false
        if let view = streamView, view.sharp.preferBilinear != bilinear {
            view.sharp.preferBilinear = bilinear
            view.setNeedsLayout()
        }
        if projected {
            ExternalDisplay.shared.setPreferBilinear(bilinear)
        }
    }

    func leave() {
        inView = false
        leaving = true
        ScreenAwake.hold(false, for: id)
        if projected { project(false) }
        setTouchPad(false)
        controllers.stop()
        statsTimer?.invalidate()
        stopRecording()
        player?.stop()
        player = nil
        session?.close()
    }

    func retry() {
        session = nil
        sessionForDecoder = nil
        decoder.reset()
        start()
    }

    /// Opens the computer again and ends every other device's session on
    /// it, because the person chose Disconnect Others.
    func takeOver() {
        takeOverNext = true
        retry()
    }

    /// What a button of the core's panel or banner does here.
    func act(_ act: SessionAct, dismiss: () -> Void) {
        switch act {
        // A banner's Disconnect leaves a session still under way; a
        // panel's Close puts away one that is over.
        case .close:
            if case .ended = phase { dismiss() } else { perform(.leave) }
        case .openAgain: retry()
        case .disconnectOthers: takeOver()
        case .reconnectNow: reconnectNow()
        case .wake:
            // Reconnecting: the session wakes it and tries once it
            // answers. Over: a new session that wakes it first.
            if case .reconnecting = phase {
                session?.wakeComputer()
            } else {
                wakeNext = true
                retry()
            }
        }
    }


    var wantsDismiss: Bool {
        if case .ended(.closed, _, _) = phase, leaving { return true }
        // A guest's visit that ended closes onto Your Visit Ended, which
        // says why and what is possible.
        if guest != nil, wasIn, case .ended = phase { return true }
        return false
    }

    /// This device may type and point: always, unless it is a guest whose
    /// owner has not given it the keyboard and mouse.
    var types: Bool { guest == nil || seat?.keyboardMouse == true }

    /// The session was in, once: a guest's ending is a visit's, not a
    /// failed start.
    private(set) var wasIn = false

    /// How it ended and the core's words for it; none while it runs or
    /// after this device left.
    var endedHow: (EndKind?, String) {
        if case let .ended(kind, message, _) = phase, kind != .closed { return (kind, message) }
        return (nil, "")
    }

    /// Whether the session is over: its tab starts it again when the
    /// computer is opened once more.
    var ended: Bool {
        if case .ended = phase { return true }
        return false
    }

    var live: Bool {
        if case .connected = phase { return true }
        return false
    }

    // MARK: The Stream View

    /// The session's stream view, made when first shown.
    func stream() -> StreamView {
        if let streamView { return streamView }
        let view = StreamView(frame: .zero)
        view.session = { [weak self] in self?.session }
        view.keyboard.sink = { [weak self] in self?.session }
        view.keyboard.onTyped = { [weak self] in self?.typed() }
        view.keyboard.onHide = { [weak self] in
            if self?.keyboardUp == true { self?.keyboardUp = false }
        }
        // The folded Session Bar is a tab in the key row while the keyboard
        // is up (`pillPlace`): a tap puts the keyboard away and unfolds the
        // bar, which then has the screen's room.
        view.keyboard.onSessionBar = { [weak self] in
            self?.keyboardUp = false
            self?.barUnfolded = true
        }
        view.mode = touchedAs
        view.restsOnHinge = onDeck
        view.padRoom = { [weak self, weak view] size in self?.pictureRoom(size, in: view) }
        view.keyboard.terminal = terminalKeyboard
        view.onMonitorHold = { [weak self] fraction in self?.monitorHeld(at: fraction) }
        view.onClicked = { [weak self] at in self?.pictureTapped(y: at.y) }
        view.keyboard.hostOS = hostOS
        view.onDisplaySize = { [weak self] width, height in
            self?.session?.setDisplay(width: width, height: height)
        }
        // Opened zoomed in: how to see the rest, once a session, until the
        // person has moved a picture once (the core's words).
        view.onOpenedZoomed = { [weak self] in
            guard let self, !UserDefaults.standard.bool(forKey: "picture.moved"), !zoomHinted else { return }
            zoomHinted = true
            let hint = zoomedHint(computer: shownName, device: ThisDevice.word, deck: onDeck)
            wait(SessionNotice(text: hint.title, detail: hint.detail))
        }
        // Once: a steered pointer moves the view on every touch.
        view.onPersonMoved = {
            guard !UserDefaults.standard.bool(forKey: "picture.moved") else { return }
            UserDefaults.standard.set(true, forKey: "picture.moved")
        }
        view.onTypingBar = { [weak self] height in
            if self?.typingBarHeight != height { self?.typingBarHeight = height }
        }
        view.edgeSwipes = edgeSwipes
        view.onTouched = { [weak self] in
            self?.touchedAt = Date()
            self?.onTouched?()
        }
        view.onEdgeSwipe = { [weak self] way in self?.onEdgeSwipe?(way) }
        view.onRefresh = { [weak decoder] at, period in decoder?.refresh(at: at, period: period) }
        view.onPointer = { [weak self] at in
            guard let self, self.projected else { return }
            ExternalDisplay.shared.movePointer(to: at)
        }
        // Already on a display plugged into the device: the picture
        // stays there, and this view is its trackpad from the start.
        view.sharp.preferBilinear = session?.prefersBilinear() ?? false
        decoder.smooth = session?.smoothPresents() ?? false
        if projected {
            view.projecting = true
        } else {
            decoder.setLayer(view.displayLayer, sharp: view.sharp)
        }
        decoder.onPictureSize = { [weak view, weak self] size, reduced in
            view?.setPicture(size: size, reduced: reduced)
            // Its first picture is here: one open behind another now
            // asks the computer to send nothing more.
            if let self, !self.isShown { self.session?.setStreamHidden(hidden: true) }
            if self?.projected == true { ExternalDisplay.shared.setPicture(size: size) }
            // A new full size is how a change of monitor shows.
            if !reduced { self?.refreshMonitors() }
        }
        // Pictures may have come before this view was made (a session
        // opened behind another).
        let size = decoder.sizeNow
        if size.width > 0 { view.setPicture(size: size, reduced: false) }
        view.keyboard.onPaste = { [weak self] text, png in self?.paste(text: text, png: png) }
        view.keyboard.pasteRefused = { [weak self] in self?.pasteRefused() ?? false }
        streamView = view
        return view
    }

    /// This session came to the front, or another did.
    private func frontChanged() {
        session?.setFocused(focused: isFront)
        session?.setMuted(muted: muted || !isFront)
        if isFront {
            if live, let session { controllers.start(session) }
            if !keyboardUp { streamView?.becomeFirstResponder() }
        } else {
            // Nothing stays held on a computer that keys no longer reach.
            streamView?.keyboard.releaseHeldKeys()
            _ = streamView?.keyboard.resignFirstResponder()
            setMouseLocked(false)
            controllers.stop()
            keyboardUp = false
            barUnfolded = false
        }
    }

    /// Puts the picture on the display plugged into this device, or
    /// brings it back. The host is asked for that display's pixels.
    func project(_ on: Bool) {
        guard on != projected else { return }
        projected = on
        let external = ExternalDisplay.shared
        if on, let (layer, sharp) = external.claim(for: self) {
            sharp.preferBilinear = session?.prefersBilinear() ?? false
            decoder.setLayer(layer, sharp: sharp)
            streamView?.projecting = true
            if let size = streamView?.pictureSize, size.width > 0 { external.setPicture(size: size) }
            if let cursor = lastCursor { external.setCursor(cursor) }
            let pixels = external.pixels
            if pixels.width > 0 {
                session?.setDisplay(width: UInt32(pixels.width), height: UInt32(pixels.height))
            }
            keyboardUp = false
        } else {
            projected = false
            external.release(self)
            streamView?.projecting = false
            if let view = streamView { decoder.setLayer(view.displayLayer, sharp: view.sharp) }
            streamView?.resendDisplaySize()
        }
    }

    private var lastCursor: CursorImage?

    fileprivate func stateChanged(_ state: SessionState) {
        switch state {
        case let .connecting(title, message):
            // A reconnect keeps its banner over the last picture.
            if case .reconnecting = phase { break }
            phase = .connecting(title: title, message: message)
        case let .connected(info):
            if case .reconnecting = phase { Haptic.success() }
            phase = .connected(info)
            wasIn = true
            quiet = nil
            toldTypingDropped = false
            noPicture = nil
            // What the computer encodes with: its GPU's encoder or the
            // software one. A reconnect can bring another.
            hostEncoder = info.encoder
            if let member = info.fleetMember { shownName = app?.device?.shownName(name: member) ?? member }
            hostOS = info.hostOs
            streamView?.keyboard.hostOS = info.hostOs
            // What the last connection said about the focus no longer holds.
            applyFollow(follow.reset())
            refreshMonitors()
            if isFront, let session { controllers.start(session) }
            soundOff = info.soundOff
            if info.soundOff == nil, player == nil, let session {
                let player = AudioPlayer()
                if let problem = player.start(session) {
                    soundOff = problem
                } else {
                    self.player = player
                    session.setMuted(muted: muted || !isFront)
                }
            }
            statsTimer?.invalidate()
            statsTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.refreshStats() }
            }
        case let .reconnecting(reason, attempt, waitMs, banner):
            sharing = nil
            quiet = nil
            NSLog("session: reconnecting, attempt %d in %d ms: %@", attempt, waitMs, reason)
            if case .reconnecting = phase {} else { Haptic.warning() }
            // The keyboard stays up: typing in a tunnel goes on once the
            // session is back, without raising it again each time. What
            // the preview held is not known to have arrived: it empties.
            streamView?.keyboard.resetPreview()
            phase = .reconnecting(banner, next: Date().addingTimeInterval(Double(waitMs) / 1000))
        case let .ended(kind, message, panel):
            if inView { keepPicture(.leaving) }
            if kind != .closed { Haptic.error() }
            controllers.stop()
            statsTimer?.invalidate()
            others = []
            stopRecording()
            player?.stop()
            player = nil
            session = nil
            sessionForDecoder = nil
            phase = .ended(kind, message, panel)
            keyboardUp = false
            setMouseLocked(false)
        }
    }

    /// Reads the host's monitors again: they change with a new picture
    /// size, and the statistics' second-by-second tick catches the rest.
    /// The stream view learns where each monitor sits in an all-monitors
    /// picture, for its start view and the two-finger hold.
    func refreshMonitors() {
        let list = session?.monitors(hostName: shownName)
        if list != monitors {
            if TouchTrace.on, let list {
                // What the picture shows, and where each monitor is on the
                // desktop and in an all-monitors picture.
                let places = list.places
                let each = list.monitors.enumerated().map { i, m in
                    let at = i < places.count ? places[i] : .zero
                    return "\(m.id):\(m.x),\(m.y),\(m.width)x\(m.height)\(m.shown ? ":shown" : "")\(m.primary ? ":primary" : "")"
                        + String(format: "@%.4f,%.4f,%.4fx%.4f", at.minX, at.minY, at.width, at.height)
                }
                TouchTrace.log(
                    "monitors",
                    "all=\(list.allShown ? 1 : 0) fitted=\(list.fittedShown ? 1 : 0) scale=\(list.allScale) "
                        + "list=" + each.joined(separator: ";"))
            }
            monitors = list
        }
        guard let list else {
            streamView?.monitorPlaces = nil
            streamView?.picksMonitors = false
            return
        }
        if list.allShown {
            let start = list.monitors.firstIndex(where: { $0.id == lastAlone })
                ?? list.monitors.firstIndex(where: \.primary) ?? 0
            streamView?.monitorPlaces = (list.places, start)
        } else {
            streamView?.monitorPlaces = nil
            if let alone = list.monitors.first(where: \.shown) { lastAlone = alone.id }
        }
        streamView?.picksMonitors = list.choosable && list.canShowAll
        // A screen made for this device is the shape it is held in; every
        // other picture is asked for long side across.
        streamView?.madeForThisDevice = list.fittedShown
        // A change of what is shown says what it is now: All Monitors with
        // how far it was reduced, or the monitor and its size.
        let shown = list.fittedShown ? "fitted" : (list.allShown ? "all" : list.monitors.first(where: \.shown)?.id)
        // What came of an added screen or the privacy screen: said once,
        // in the shared core's words or the computer's own.
        if let question = session?.takeMainConfirm(hostName: shownName) { askingMain = question }
        if let lines = session?.takeScreenAnswer(hostName: shownName) { tell(lines) }
        if let lines = session?.takePrivacyAnswer(hostName: shownName) { tell(lines) }
        // How this session opened, from what the computer remembers: said
        // once, with the way back.
        if let said = session?.takeRestored(hostName: shownName) {
            let action: (() -> Void)?
            switch said.action {
            case .showOwn: action = { [weak self] in self?.showOwnMonitor() }
            case .makeMain: action = { [weak self] in self?.addScreen(.main) }
            case nil: action = nil
            }
            show(
                SessionNotice(
                    text: said.text, detail: said.detail.isEmpty ? nil : said.detail,
                    action: said.actionLabel.isEmpty ? nil : said.actionLabel),
                action: action)
        }
        if let before = shownBefore, before != shown {
            // Another monitor: the preview's text is not what it shows.
            streamView?.keyboard.resetPreview()
        }
        if let before = shownBefore, before != shown, !list.shownWords.isEmpty {
            // An added screen has its own words, from the shared core.
            if !list.fittedShown { tell(says(moment: .showing(what: list.shownWords))) }
        }
        shownBefore = shown
    }

    /// Shows the monitor with this id, or every monitor as one picture,
    /// and remembers the choice for this computer.
    func showMonitor(_ id: String?) {
        MonitorChoice.remember(id, for: host.address)
        session?.showMonitor(id: id)
    }

    /// Adds a screen to the computer at this device's size, joined this
    /// way, or changes how the one shown joins. The shared core remembers
    /// it for this computer and asks again next time, so the monitor
    /// remembered here is forgotten.
    func addScreen(_ way: JoinWay) {
        MonitorChoice.forget(for: host.address)
        streamView?.madeForThisDevice = true
        session?.addScreen(way: way)
        // The computer answers whether someone is there in a moment.
        for delay in [0.15, 0.4, 0.8] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                self?.refreshMonitors()
            }
        }
    }

    /// The question before making a screen the main one of a computer
    /// someone is using; the answer goes to `answerMain`.
    @Published private(set) var askingMain: MainConfirm?

    func answerMain(_ yes: Bool) {
        askingMain = nil
        if yes {
            session?.confirmMain()
        }
        refreshMonitors()
    }

    /// This device is a second screen of the computer, for someone sitting
    /// at it: touches land where they touch.
    private(set) var secondScreen = false

    func useAsSecondScreen(_ on: Bool) {
        secondScreen = on
        // Back from a second screen, touches work as this device is set to.
        mode = on ? .direct : .remembered
    }

    /// Whether the device is held upright now.
    private var heldUpright: Bool {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        return scene?.effectiveGeometry.interfaceOrientation.isPortrait ?? false
    }

    /// Back from an added screen to the computer's main monitor.
    func showOwnMonitor() {
        let own = monitors?.monitors
        showMonitor(own?.first(where: \.primary)?.id ?? own?.first?.id)
    }

    /// Turns the privacy screen on or off: the computer's own monitors
    /// blank while this session lasts. Remembered by the shared core.
    func setPrivacy(_ on: Bool) {
        session?.setPrivacy(on: on)
    }

    /// One Screen: the computer keeps just the screen shown while this
    /// device is in, and with `sized` in this device's shape.
    func setOneScreen(_ on: Bool, sized: Bool) {
        session?.setOneScreen(on: on, sized: sized)
    }

    /// Each monitor in turn, then all of them where the host can. The
    /// shared core steps on from the one last asked for, so presses
    /// quicker than the host's restart each count.
    func nextMonitor() {
        guard let list = monitors, list.choosable, let pick = session?.nextMonitorPick() else { return }
        showMonitor(pick.id)
    }

    /// Two fingers held on the picture: in All Monitors, show the monitor
    /// under them; on one monitor, go back to All Monitors.
    func monitorHeld(at fraction: CGPoint) {
        guard let list = monitors, list.choosable, list.canShowAll else { return }
        if list.allShown {
            if let m = list.monitor(at: fraction) { showMonitor(m.id) }
        } else {
            showMonitor(nil)
        }
    }

    /// Use My Microphone. iOS asks for the permission the first time.
    func setMicrophone(_ on: Bool) {
        guard on else {
            microphoneOn = false
            session?.setMicrophone(on: false)
            return
        }
        MicrophoneRecorder.askPermission { [weak self] allowed in
            guard let self else { return }
            guard allowed else {
                self.microphoneOn = false
                // The core's words; its fix is the system's Settings,
                // opened from here over the session.
                if let refused = self.app?.device?.permissionRefused(grant: .microphone) {
                    self.show(
                        SessionNotice(text: refused.title, detail: refused.detail, action: "Open Settings"),
                        stays: true,
                        action: {
                            if let url = URL(string: UIApplication.openSettingsURLString) {
                                UIApplication.shared.open(url)
                            }
                        })
                }
                return
            }
            self.microphoneOn = true
            self.session?.setMicrophone(on: true)
        }
    }

    /// Records while the computer takes the microphone.
    private func followMicrophone() {
        guard let session else { return }
        microphoneOn = session.microphone().wanted
        switch session.microphoneStep(host: shownName, recording: recorder != nil) {
        case let .start(said):
            let recorder = MicrophoneRecorder()
            if let problem = recorder.start(session) {
                microphoneOn = false
                tell(session.microphoneFailed(problem: problem))
            } else {
                self.recorder = recorder
                tell(said)
            }
        case let .stop(said):
            stopRecording()
            tell(said)
        case let .say(said):
            tell(said)
        case .stay:
            break
        }
    }

    private func stopRecording() {
        recorder?.stop()
        recorder = nil
    }

    private func refreshStats() {
        followMicrophone()
        refreshMonitors()
        refreshOthers()
        if inView, live { keepPicture(.inFront) }
        guard let stats = session?.stats() else { return }
        // Nothing heard for a few seconds: the core's banner. What the
        // preview held as it began is not known to have arrived, and what
        // was typed into it meanwhile was dropped: it empties both times,
        // so a later Backspace takes nothing that isn't there.
        if case .connected = phase {
            let quiet = quietBanner(host: shownName, silentMs: stats.silentMs)
            if (quiet == nil) != (self.quiet == nil) {
                NSLog("session: %@", quiet == nil ? "heard again" : "nothing heard for \(stats.silentMs) ms")
                streamView?.keyboard.resetPreview()
                toldTypingDropped = false
            }
            self.quiet = quiet
        }
        // A session nothing shows decodes nothing, so the core counts no
        // picture shown: that is not a computer sending none. Nor is the
        // moment after it comes back, while its keyframe is on the way.
        let none = isShown && Date().timeIntervalSince(shownSince) > 4 ? session?.noPicture(host: shownName) : nil
        if none != noPicture {
            if let none { NSLog("session: no picture: %@", none.body) }
            noPicture = none
        }
        // The picture turned down, or this device still can't keep up
        // with it: a state, never a notice over the picture
        // (`pictureState`). Its label shows beside the pill's mark as it
        // begins, the pill back from rest meanwhile.
        let live = { if case .connected = phase { return quiet == nil } else { return false } }()
        let state = live ? session?.pictureState(host: shownName, device: ThisDevice.word) : nil
        if state != pictureState { pictureState = state }
        let word = live ? (quality?.word ?? "") : (quiet?.chip ?? "")
        streamView?.keyboard.sessionTab(
            live: live, marked: state != nil,
            label: (["Session Bar: \(shownName)", word, state?.label ?? ""].filter { !$0.isEmpty }).joined(separator: ", "))
        if state?.cue == true {
            NSLog("session: %@ %@", state?.title ?? "", state?.detail ?? "")
            stateCueEnd?.cancel()
            stateCued = true
            let end = DispatchWorkItem { [weak self] in self?.stateCued = false }
            stateCueEnd = end
            DispatchQueue.main.asyncAfter(deadline: .now() + Double(stateCueMs()) / 1000, execute: end)
        }
        // The picture left the codec Settings asks for: said once, as the
        // desktop viewer does; the line keeps saying it.
        if !stats.codecNote.isEmpty && stats.codecNote != codecNoteWas {
            tell(stats.codecNote + ".", detail: nil)
        }
        codecNoteWas = stats.codecNote
        // The screen follows the rate the computer sends.
        streamView?.setPanelFps(Int(stats.panelFps))
        if isShown, !projected, let hz = streamView?.screenRunsAt, session?.screenRunsAt(hz: hz) == true {
            NSLog("picture: the screen runs at %.0f Hz whatever it is asked; asking the computer for no more", hz)
        }
        // Balanced paces its pictures only above 60 frames a second.
        decoder.smooth = session?.smoothPresents() ?? false
        // Frames given up on mark ten seconds as troubled.
        let now = Date()
        if stats.framesGivenUp > givenUp { troubledUntil = now.addingTimeInterval(10) }
        givenUp = stats.framesGivenUp
        if stats.rttMs > 0 {
            quality = Quality(stats: stats, troubled: troubledUntil.map { now < $0 } ?? false)
            delay = delayWords(stats: stats)
        }
        readStatistics(stats, live: live)
        NSLog(
            "%@",
            "stats: latency p50 \(stats.latencyP50Ms) ms p95 \(stats.latencyP95Ms) ms, "
                + "\(stats.fps) fps, rtt \(stats.rttMs) ms, \(stats.videoKbps) kbps, "
                + "target \(stats.targetKbps) kbps \(stats.targetFps) fps \(stats.scalePercent)%, "
                + "reduced \(stats.reduced), queue \(stats.queueMs) ms, loss \(stats.lossPercent)%, "
                + "host capture \(stats.hostCaptureMs) encode \(stats.hostEncodeMs) ms, "
                + "keyframe requests \(stats.keyframeRequests), sound: \(stats.audioFrames) frames, "
                + "\(stats.audioUnderruns) underruns, \(stats.audioLost) lost, delay \(stats.audioDelayMs) ms")
    }

    /// What Statistics shows, and Games offered as play begins.
    private func readStatistics(_ stats: SessionStats, live: Bool) {
        guard let session, live else { return }
        let kept = session.statisticsKept()
        if kept != statisticsKept { statisticsKept = kept }
        let size = streamView?.pictureSize ?? .zero
        let shown = PictureShown(width: UInt32(size.width), height: UInt32(size.height), decoder: "")
        let now = session.statistics(stats: stats, level: qualityLevel(stats: stats, troubled: troubledUntil.map { Date() < $0 } ?? false), shown: shown)
        if now != statistics { statistics = now }
        guard mouseLocked || notice == nil, let offer = session.takeGamesOffer(mouseLocked: mouseLocked) else { return }
        show(SessionNotice(text: offer.text, detail: offer.detail, action: offer.button)) { [weak self] in
            guard let self, let games = self.picturePresets.first(where: { $0.preset == .games }) else { return }
            self.setPicturePreset(games)
        }
    }

    /// How the session goes, for Copy for AI beside the statistics.
    func forAi() -> String { session?.forAi() ?? "" }

    /// The keys Paste presses on this host now, as the core chooses them
    /// (`Session::paste`).
    var pasteKeys: String {
        session?.pasteKeys(terminal: terminalKeyboard, keys: pasteKey.keys) ?? pasteKey.name
    }

    /// Whether Paste cannot send now: this phone's clipboard sharing is off,
    /// or the host does not share its clipboard. Says why, so the control
    /// does nothing silently; the pasteboard is then never read.
    func pasteRefused() -> Bool {
        if !clipboardShared {
            let lines = says(moment: .clipboardOffHere(device: ThisDevice.word, turnOn: true))
            show(SessionNotice(lines: lines, action: "Turn On")) { [weak self] in
                self?.clipboardShared = true
                self?.session?.setClipboardShared(on: true)
                self?.tell(says(moment: .clipboardOnHere))
            }
            return true
        }
        if let sharing, !sharing.clipboard {
            tell(says(moment: .clipboardOffThere(host: shownName)))
            return true
        }
        return false
    }

    /// Sends this device's clipboard to the host and pastes it there. Only
    /// ever called from the paste control, which the user taps: the app
    /// never reads the pasteboard by itself.
    ///
    /// Each paste says what it pressed, and offers at once to type the
    /// text in instead, for one line (xterm, or a program that is not a
    /// terminal, takes no Ctrl+Shift+V): the words are the core's.
    func paste(text: String?, png: Data?) {
        guard let session else { return }
        let said = session.paste(host: shownName, text: text, png: png, terminal: terminalKeyboard, keys: pasteKey.keys)
        let notice = SessionNotice(lines: [said.title, said.detail], action: said.typeLabel.isEmpty ? nil : said.typeLabel)
        guard !said.typeLabel.isEmpty, let text else { return show(notice) }
        show(notice) { [weak self] in
            guard let self else { return }
            self.session?.text(text: text)
            self.tell(says(moment: .typed(host: self.shownName)))
        }
    }

    /// Sends files the user picked (copies in this app's own storage) to
    /// the host's Downloads.
    func sendFiles(_ urls: [URL]) {
        guard let sharing, sharing.files else {
            return tell(says(moment: .filesHeld(host: shownName, why: sharing == nil ? .notSaid : .off)))
        }
        guard !urls.isEmpty else { return }
        session?.sendFiles(paths: urls.map(\.path))
        tell(says(moment: .filesSending(host: shownName, paths: urls.map(\.path))), stays: true)
    }

    // MARK: The Session Bar From a Controller

    /// What a controller's D-pad walks through in the unfolded bar, in the
    /// bar's order: the buttons that act with one press.
    enum BarItem: Hashable {
        case keyboard, trackpad, mute, monitors, statistics, leave
    }

    /// The Session Bar as this session has it (`sessionBar`); the bar
    /// adds what only it knows: the pose, full screen, a mouse, the shell,
    /// a display plugged in.
    var barShape: BarShape {
        BarShape(
            deck: onDeck, canFullScreen: false, types: types, guest: guest != nil, live: live,
            controllers: UInt32(controllers.count), mouse: false, shell: false,
            monitors: monitors?.hasMenu ?? false, display: false, others: !others.isEmpty,
            sound: !secondScreen)
    }

    /// In the bar's order, which a laptop's pose changes; Monitors steps
    /// to the next monitor, so only where there is a choice of them.
    var padItems: [BarItem] {
        sessionBar(shape: barShape).compactMap { tool -> BarItem? in
            switch tool {
            case .keyboard: return .keyboard
            case .trackpad: return .trackpad
            case .sound: return .mute
            case .monitors: return monitors.map { $0.monitors.count > 1 && $0.choosable } == true ? .monitors : nil
            case .statistics: return .statistics
            default: return nil
            }
        } + [.leave]
    }

    /// Whether a controller's focus is on `item`, for its ring.
    func padFocused(_ item: BarItem) -> Bool {
        guard let padFocus, padItems.indices.contains(padFocus) else { return false }
        return padItems[padFocus] == item
    }

    private func padAsked(_ ask: PadAsk) {
        switch ask {
        case .bar:
            barUnfolded.toggle()
            if barUnfolded { padFocus = 0 }
        case let .move(step):
            guard barUnfolded else { return }
            let count = padItems.count
            padFocus = min(max((padFocus ?? (step > 0 ? -1 : count)) + step, 0), count - 1)
        case .choose:
            guard barUnfolded, let padFocus, padItems.indices.contains(padFocus) else { return }
            perform(padItems[padFocus])
        case .close:
            barUnfolded = false
        }
    }

    /// One of the bar's buttons, pressed by a finger or a controller.
    func perform(_ item: BarItem) {
        switch item {
        case .keyboard:
            keyboardUp.toggle()
        case .trackpad:
            mode = mode == .trackpad ? .direct : .trackpad
            tell(says(moment: .touchMode(trackpad: mode == .trackpad)))
        case .mute:
            if let off = soundOff {
                tell(says(moment: .noSound(why: off)))
            } else {
                muted.toggle()
            }
        case .monitors:
            nextMonitor()
        case .statistics:
            statisticsKept.toggle()
        case .leave:
            barUnfolded = false
            leave()
        }
    }

    /// Reconnect Now: the waiting session tries at once.
    /// Asks the computer to make this device's screen again, while the
    /// picture is black for want of it.
    func tryAgain() {
        session?.tryAgain()
    }

    /// Reconnect Now, on the Reconnecting banner or the Waiting one: the
    /// core tries at once, or lets go of a connection nothing arrives on.
    func reconnectNow() {
        if case let .reconnecting(banner, _) = phase {
            phase = .reconnecting(banner, next: Date())
        }
        session?.reconnectNow()
    }

    /// Something was typed. While reconnecting, or while nothing arrives
    /// from the computer, it goes nowhere (the core drops input made
    /// meanwhile, and never sends it late): say so, in the banner's words,
    /// once each time.
    func typed() {
        guard let banner, !toldTypingDropped else { return }
        toldTypingDropped = true
        show(SessionNotice(text: banner.notSent, detail: banner.notSentDetail))
    }

    /// What the computer last said of the codec Settings asks for.
    private var codecNoteWas = ""

    /// The screen went full screen on a tablet: how to come back, the first
    /// time on this device, and once for each computer a screen added at
    /// this display's size when the computer's own would be scaled or
    /// framed by bars here.
    /// One message at a time: the hint first, then the offer, asked for
    /// (and so counted as made) only while the screen is still full.
    func wentFullScreen(hint: [String]?, stillFull: @escaping () -> Bool) {
        touchedAt = Date()
        let offer = { [weak self] in
            guard let self, stillFull(), self.guest == nil, let session = self.session,
                let size = self.streamView?.madeScreenPixels, size.width > 0,
                let offer = session.fullScreenOffer(
                    hostName: self.shownName, displayWidth: UInt32(size.width), displayHeight: UInt32(size.height))
            else { return }
            self.show(SessionNotice(text: offer.text, detail: offer.detail, action: offer.button)) {
                [weak self] in
                guard let self else { return }
                self.session?.acceptFullScreenOffer()
                self.tell(says(moment: .askingForScreen(host: self.shownName)))
            }
        }
        if let hint, let title = hint.first {
            tell(title, detail: hint.dropFirst().first)
            DispatchQueue.main.asyncAfter(deadline: .now() + 6.2) { offer() }
        } else {
            offer()
        }
    }

    /// A notice that waits its turn (`WaitingNotice`): shown when nothing
    /// else is, and again after one that covers it, until read through.
    private func wait(_ waiting: SessionNotice) {
        self.waiting.append(waiting)
        if notice == nil { show(waiting) }
    }

    /// A short notice at the top of the session, staying as long as its
    /// words take to read (`noticeMs`); `stays` keeps it until the next.
    func tell(_ text: String, detail: String? = nil, stays: Bool = false) {
        show(SessionNotice(text: text, detail: detail), stays: stays)
    }

    /// The core's lines for a moment (`says`, the session's news): what
    /// happened, then what to do.
    func tell(_ lines: [String], stays: Bool = false) {
        guard !lines.isEmpty else { return }
        show(SessionNotice(lines: lines), stays: stays)
    }

    private var noticeAction: (() -> Void)?

    /// Whether the notice showing goes by itself (not one that `stays`).
    private var noticeTimed = false

    private func show(_ notice: SessionNotice, stays: Bool = false, action: (() -> Void)? = nil) {
        noticeClear?.cancel()
        self.notice = notice
        noticeAction = action
        noticeTimed = !stays
        guard !stays else { return }
        // How long it stays over the picture is the shared core's, from
        // its words, as on every platform (`pictureNoticeMs`).
        clearNotice(after: pictureNoticeMs(title: notice.text, detail: notice.detail ?? ""))
    }

    private func clearNotice(after ms: UInt32) {
        noticeClear?.cancel()
        let clear = DispatchWorkItem { [weak self] in self?.noticeGone() }
        noticeClear = clear
        DispatchQueue.main.asyncAfter(deadline: .now() + Double(ms) / 1000, execute: clear)
    }

    /// The notice went, by its time or put away: the next waiting
    /// notice's turn, the first again unless it was what just went.
    private func noticeGone() {
        noticeClear?.cancel()
        let was = notice
        notice = nil
        noticeAction = nil
        if was != nil, waiting.first?.text == was?.text { waiting.removeFirst() }
        if let next = waiting.first { show(next) }
    }

    /// Put away: a tap on the notice, its close mark or a swipe.
    func dismissNotice() {
        noticeGone()
    }

    /// A finger on the notice holds it; let go, it has the shared moment
    /// more (`noticeReleaseMs`).
    func holdNotice(_ on: Bool) {
        guard notice != nil, noticeTimed else { return }
        if on { noticeClear?.cancel() } else { clearNotice(after: noticeReleaseMs()) }
    }

    /// The notice's button was tapped: it does its one thing and goes.
    func performNoticeAction() {
        let action = noticeAction
        noticeClear?.cancel()
        notice = nil
        noticeAction = nil
        action?()
    }

    fileprivate func sharingChanged(clipboard: Bool, files: Bool) {
        let before = sharing
        sharing = (clipboard, files)
        // Again during the session: the host's setting changed.
        if let before, before.clipboard != clipboard, clipboardShared {
            tell(says(moment: .clipboardThere(host: shownName, on: clipboard)))
        }
    }

    /// The pasteboard's change count just after the host's copy was put on
    /// it, to clear that copy when the host's next one does not come.
    fileprivate var hostWroteAt: Int?

    /// The host answered what is being dragged. Files: its drag is
    /// canceled, and a chip offers them to be dragged into another app.
    fileprivate func dragged(serial: UInt64, items: [DraggedItem], whyNot: String?) {
        guard isFront else { return }
        if !items.isEmpty {
            session?.dragTakeOver()
            dragChip = DragChip(serial: serial, items: items)
        } else if let whyNot, !toldDragGap {
            toldDragGap = true
            tell(says(moment: .dragOutHeld(host: shownName, why: whyNot)))
        }
    }

    /// A paste waited for a copy from the other side and did not get it.
    fileprivate func pasteFailed(onHost: Bool, why: String) {
        tell(says(moment: .pasteFailed(host: shownName, onHost: onHost, why: why)))
    }

    fileprivate func hostCopyNotCarried(_ why: NotCarried, cleared: Bool) {
        tell(says(moment: .hostCopyMissed(host: shownName, what: why.what, why: why.reason, cleared: cleared, phone: true)))
    }

    fileprivate func filesProgress(_ p: FilesProgress) {
        tell(filesProgressLines(progress: p, host: shownName), stays: true)
    }

    fileprivate func filesSent(_ outcome: FilesOutcome) {
        tell(filesOutcomeLines(outcome: outcome, host: shownName))
    }

    /// What the host's own screen shows, as it last said: the desktop
    /// until it says otherwise. The clipboard is shared only there.
    @Published private(set) var hostScreen: HostScreen = .desktop

    /// The host is at its sign-in screen, its lock screen or a permission
    /// prompt, or back at the desktop: said in a notice, in the words the
    /// core gives every viewer.
    fileprivate func hostShows(_ screen: HostScreen, title: String, detail: String) {
        hostScreen = screen
        show(SessionNotice(text: title, detail: detail))
    }

    /// The host says where the keyboard's focus is: its place is kept
    /// above the keyboard, and the keyboard follows (`KeyboardFollow`).
    /// With a hardware keyboard there is nothing to raise.
    fileprivate func focusChanged(_ hint: FocusHint) {
        // Another field: what the typing preview holds is not in it.
        streamView?.keyboard.focusMoved(to: hint.field)
        streamView?.focus = hint.editable ? hint.rect.map {
            CGRect(x: $0.x, y: $0.y, width: $0.width, height: $0.height)
        } : nil
        // A computer open behind another raises no keyboard over the one
        // in front.
        guard isFront else { return }
        guard !onDeck, KeyboardFollowsFields.shared.on, !KeyboardFollowsFields.hardwareKeyboard else { return }
        applyFollow(follow.hint(editable: hint.editable, password: hint.password, field: hint.field, rect: hint.rect))
    }

    private func applyFollow(_ step: FollowStep) {
        streamView?.keyboard.fieldIsPassword = step.password
        switch step.keyboard {
        case .raise: keyboardUp = true
        case .lower: keyboardUp = false
        case .stay: break
        }
    }

    /// A tap reached the picture, at `y` of its height. Once the computer
    /// has had time to move its focus, a tap on the focused field brings
    /// the keyboard back, even if the person had put it away.
    func pictureTapped(y: CGFloat) {
        guard !onDeck, KeyboardFollowsFields.shared.on, !KeyboardFollowsFields.hardwareKeyboard else { return }
        follow.tapped()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) { [weak self] in
            guard let self else { return }
            self.applyFollow(self.follow.tapSettled(y: Double(y)))
        }
    }

    func setMouseLocked(_ on: Bool) {
        guard on != mouseLocked else { return }
        mouseLocked = on
        relativeMouse.set(on, in: streamView?.window)
    }

    fileprivate func cursorChanged(_ cursor: CursorImage) {
        lastCursor = cursor
        streamView?.setCursor(cursor)
        if projected { ExternalDisplay.shared.setCursor(cursor) }
    }
}

/// A notice at the top of the session: one line, at most one more, and one
/// optional action (brand/README.md, "Notice and Banner").
struct SessionNotice: Equatable {
    let id = UUID()
    let text: String
    var detail: String?
    var action: String?

    /// The core's lines: the first what happened, any second what to do.
    init(lines: [String], action: String? = nil) {
        self.init(text: lines.first ?? "", detail: lines.dropFirst().first.flatMap { $0.isEmpty ? nil : $0 }, action: action)
    }

    init(text: String, detail: String? = nil, action: String? = nil, lamp: LampKind? = nil) {
        (self.text, self.detail, self.action, self.lamp) = (text, detail, action, lamp)
    }
    /// The mark, which is the notice's tone (brand/README.md, "Notice and
    /// Banner"); a session's own notices carry none, the bar's lamp says
    /// whether it is live.
    var lamp: LampKind?
}

/// The kit's one clock: 24-hour on every platform, "14:02:31".
func clock(_ date: Date, seconds: Bool = true) -> String {
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US_POSIX")
    f.dateFormat = seconds ? "HH:mm:ss" : "HH:mm"
    return f.string(from: date)
}

/// Hears from the Rust core on its threads. Frames are decoded right here,
/// on the core's frame thread; everything else hops to the main thread.
private final class Listener: SessionListener, @unchecked Sendable {
    weak var model: SessionModel?
    let decoder: VideoDecoder

    init(model: SessionModel, decoder: VideoDecoder) {
        self.model = model
        self.decoder = decoder
    }

    func stateChanged(state: SessionState) {
        NSLog("session: %@", String(describing: state))
        // Capture the model, not this listener: the core lets go of the
        // listener as soon as the session ends, before this block runs.
        DispatchQueue.main.async { [weak model] in model?.stateChanged(state) }
    }

    func frame(frame: VideoFrame) -> Bool {
        decoder.decode(frame)
    }

    func upcoming(id: UInt32, start: VideoFrame) {
        decoder.prepare(start) { [weak model] in
            // Called on the decoder's queue; the session is thread-safe.
            model?.sessionForDecoder?.upcomingReady(id: id)
        }
    }

    func cursor(cursor: CursorImage) {
        DispatchQueue.main.async { [weak model] in model?.cursorChanged(cursor) }
    }

    func sharing(clipboard: Bool, files: Bool) {
        DispatchQueue.main.async { [weak model] in
            model?.sharingChanged(clipboard: clipboard, files: files)
        }
    }

    /// Copied on the host: onto this device's pasteboard. Writing the
    /// pasteboard asks the user nothing; only reading it does. Taken only
    /// while the session is open and the app is in the foreground: what
    /// arrives otherwise is dropped, not held, so a host can never replace
    /// what the user copies in another app with something of its own.
    func hostClipboard(text: String?, png: Data?) {
        DispatchQueue.main.async { [weak model] in
            // The session closed, another screen has the keys, the app is
            // not the one in front, or sharing was turned off on the way.
            guard let model, model.clipboardShared, model.isFront, UIApplication.shared.applicationState == .active else { return }
            var item: [String: Any] = [:]
            if let text { item[UTType.utf8PlainText.identifier] = text }
            if let png { item[UTType.png.identifier] = png }
            if !item.isEmpty {
                UIPasteboard.general.setItems([item])
                model.hostWroteAt = UIPasteboard.general.changeCount
            }
        }
    }

    /// Copied on the host and not carried: said at once. When none of it
    /// came, what the host gave before is cleared from the pasteboard if
    /// nothing was copied here since (its change count tells, without
    /// reading it, which would ask the user), so a paste here gives
    /// nothing rather than an older copy.
    func hostClipboardNotCarried(why: NotCarried, alone: Bool) {
        DispatchQueue.main.async { [weak model] in
            guard let model, model.isFront, model.clipboardShared else { return }
            var cleared = false
            if alone, UIApplication.shared.applicationState == .active,
               let wrote = model.hostWroteAt, wrote == UIPasteboard.general.changeCount
            {
                UIPasteboard.general.items = []
                model.hostWroteAt = nil
                cleared = true
            }
            model.hostCopyNotCarried(why, cleared: cleared)
        }
    }

    /// What is being dragged on the host, once a press reached the
    /// picture's edge (`Session.setDragOutAtEdge`, an iPad's).
    func dragged(serial: UInt64, items: [DraggedItem], whyNot: String?) {
        DispatchQueue.main.async { [weak model] in
            model?.dragged(serial: serial, items: items, whyNot: whyNot)
        }
    }

    /// A paste waited for a copy from the other side and did not get it.
    func pasteFailed(onHost: Bool, why: String) {
        DispatchQueue.main.async { [weak model] in
            guard let model, model.isFront else { return }
            model.pasteFailed(onHost: onHost, why: why)
        }
    }

    func filesProgress(progress: FilesProgress) {
        DispatchQueue.main.async { [weak model] in model?.filesProgress(progress) }
    }

    func filesSent(outcome: FilesOutcome) {
        DispatchQueue.main.async { [weak model] in model?.filesSent(outcome) }
    }

    /// Where a text field has the focus on the host, when it can tell.
    func focus(hint: FocusHint) {
        DispatchQueue.main.async { [weak model] in model?.focusChanged(hint) }
    }

    /// The host's own screen changed: its sign-in screen, its lock
    /// screen, a permission prompt, or back to the desktop. Only a host
    /// that starts with the computer says (a Windows host installed as a
    /// service).
    func showing(screen: HostScreen, title: String, detail: String) {
        DispatchQueue.main.async { [weak model] in model?.hostShows(screen, title: title, detail: detail) }
    }
}

/// What a guest's session connects with: the computer's own name, the
/// invite's link and the name this device gave (`Effect.openGuest`).
struct GuestTicket: Equatable {
    let computer: String
    let link: String
    let name: String
}

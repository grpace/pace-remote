package com.paceremote.app.session

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.graphics.PointF
import android.graphics.RectF
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.util.Log
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.FileProvider
import com.paceremote.app.AppModel
import com.paceremote.app.NoticeWords
import com.paceremote.app.noticeOf
import com.paceremote.app.Quality
import com.paceremote.app.Settings
import com.paceremote.app.ThisDevice
import com.paceremote.app.clock
import com.paceremote.app.mainHandler
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.pace_client.BarShape
import uniffi.pace_client.BarTool
import uniffi.pace_client.ConnectOptions
import uniffi.pace_client.CursorImage
import uniffi.pace_client.Device
import uniffi.pace_client.sessionBar
import uniffi.pace_client.DraggedItem
import uniffi.pace_client.EndKind
import uniffi.pace_client.EndedPanel
import uniffi.pace_client.ReconnectingBanner
import uniffi.pace_client.SessionAct
import uniffi.pace_client.quietBanner
import uniffi.pace_client.JoinWay
import uniffi.pace_client.RestoredAction
import uniffi.pace_client.FilesOutcome
import uniffi.pace_client.FilesProgress
import uniffi.pace_client.FocusHint
import uniffi.pace_client.FollowStep
import uniffi.pace_client.HostEntry
import uniffi.pace_client.HostScreen
import uniffi.pace_client.KeyboardFollow
import uniffi.pace_client.OtherDevice
import uniffi.pace_client.Moment
import uniffi.pace_client.MicrophoneStep
import uniffi.pace_client.NoPicturePanel
import uniffi.pace_client.FilesHeld
import uniffi.pace_client.says
import uniffi.pace_client.filesOutcomeLines
import uniffi.pace_client.filesProgressLines
import uniffi.pace_client.PictureShown
import uniffi.pace_client.Statistics
import uniffi.pace_client.delayWords
import uniffi.pace_client.KeyboardMove
import uniffi.pace_client.MonitorInfo
import uniffi.pace_client.PictureMoment
import uniffi.pace_client.PicturePreset
import uniffi.pace_client.PresetInfo
import uniffi.pace_client.TouchGamepad
import uniffi.pace_client.MonitorList
import uniffi.pace_client.NotCarried
import uniffi.pace_client.Session
import uniffi.pace_client.SessionListener
import uniffi.pace_client.SessionNow
import uniffi.pace_client.SessionState
import uniffi.pace_client.StreamInfo
import uniffi.pace_client.VideoFrame
import java.io.File

/** Where a session is in its life. */
sealed class Phase {
    /** Reaching the computer: the core's heading and line ("Waking studio…" and what was asked, while it wakes). */
    data class Connecting(val title: String = "", val message: String = "") : Phase()
    data class Connected(val info: StreamInfo) : Phase()

    /**
     * A working session dropped; the core is trying again, or waking the
     * computer. The last picture stays, readable, under the core's banner
     * (since when nothing arrived, and why). The next attempt starts at
     * `next`.
     */
    data class Reconnecting(val banner: ReconnectingBanner, val next: Long) : Phase()

    /** Over: how, the core's words, and its panel. */
    data class Ended(val kind: EndKind, val message: String, val panel: EndedPanel) : Phase()
}

/**
 * One session with a host: the Rust core's `Session`, the decoder, and the
 * state Compose shows.
 */
class SessionModel(
    private val context: Context,
    private val device: Device,
    val host: HostEntry,
    private val app: AppModel,
) {
    var phase by mutableStateOf<Phase>(Phase.Connecting())
        private set

    /** The decoded picture's size, for Statistics. */
    private var shownSize = 0 to 0

    /** What Statistics shows, read once a second. */
    var statistics by mutableStateOf(Statistics(emptyList(), emptyList(), ""))
        private set

    /** Statistics' one line stays over the picture (Keep in View): remembered for this computer. */
    var statisticsKept by mutableStateOf(false)
        private set

    /** Null while there is a picture; otherwise the not-live panel's words (`Session.noPicture`). */
    var noPicture by mutableStateOf<NoPicturePanel?>(null)
        private set

    /** The connection's quality and its delay, for the Meter. */
    var quality by mutableStateOf<Quality?>(null)
        private set
    /** The delay every Session Bar shows, in the core's words. */
    var delay by mutableStateOf<String?>(null)
        private set
    var keyboardUp by mutableStateOf(false)
        private set

    /**
     * The laptop deck is showing: it is the keyboard, so the computer's text
     * fields raise no other, and the trackpad, so the lid above it is
     * touched where a finger lands, as a touchscreen laptop's.
     */
    var onDeck = false
        set(value) {
            field = value
            streamView?.restsOnHinge = value
            streamView?.mode = touchedAs
        }

    /** How a touch on the picture acts: as chosen, or directly on a laptop's lid. */
    private val touchedAs: Settings.TouchMode
        get() = if (onDeck) Settings.TouchMode.DIRECT else mode

    /** When the keyboard follows the computer's text fields: the core's. */
    private val follow = KeyboardFollow()

    /** The on-screen keyboard types for a terminal: remembered for this computer. */
    var terminalKeyboard by mutableStateOf(Settings.terminalKeyboard(context, host.address))
        private set

    /** What Paste presses on this computer: remembered for it. */
    var pasteKey by mutableStateOf(Settings.pasteKey(context, host.address))
        private set

    /** Game controllers passed to the host. */
    val controllers = Controllers(context)

    /** The controller drawn over the picture, while it is shown. */
    var touchPad by mutableStateOf<TouchPadView?>(null)
        private set

    /** Bumped when this computer's picture preset changes, so a menu shows it. */
    var presetShown by mutableStateOf(0)
        private set

    /** The Session Bar is unfolded. While it is, controllers work it and the game sees them at rest. */
    var barUnfolded: Boolean
        get() = barOpen
        set(value) {
            barOpen = value
            controllers.barOpen = value
            if (!value) padFocus = null
        }
    private var barOpen by mutableStateOf(false)

    /** Which of `padItems` a controller's D-pad has reached in the unfolded bar; null until it moves there. */
    var padFocus by mutableStateOf<Int?>(null)
        private set

    /** The same as a number, for the computer's card. */
    var delayMs by mutableStateOf<UInt?>(null)
        private set

    /** The picture is on a display plugged into this device, which is then its trackpad and keyboard. */
    var projected by mutableStateOf(false)
        private set

    /** Lock the Mouse: the mouse's own movement goes to the computer. */
    var mouseLocked by mutableStateOf(false)
        private set

    /** Lock the Mouse was asked for and not yet given, or not taken back by the person. */
    private var mouseWanted = false
    private var lastCursor: CursorImage? = null

    /** The computer's encoder in words, as it said when the session connected. */
    private var hostEncoder = ""

    var session: Session? = null

    /** Files dragged to the picture's edge on the computer, to lift into another app. */
    var dragChip by mutableStateOf<DragChip?>(null)
    private var toldDragGap = false
        private set
    val decoder = VideoDecoder()

    /**
     * The view that shows this session's picture and takes its touches,
     * once something shows it: one for the session's life, moved between
     * the places that draw it, so the zoom, the pointer and the typing
     * stay as they were.
     */
    var streamView: StreamView? = null
        private set

    /**
     * Among several open screens, this is the one in front: keys, the
     * clipboard, sound and controllers follow it.
     */
    var isFront: Boolean
        get() = keysHere
        set(value) {
            if (keysHere == value) return
            keysHere = value
            frontChanged()
        }
    private var keysHere by mutableStateOf(true)

    /** Something shows this session's picture. One open behind another decodes nothing. */
    var isShown = true
        set(value) {
            if (field == value) return
            // Before the view lets go of its surface.
            if (!value) keepPicture(PictureMoment.LEAVING)
            field = value
            decoder.hidden = !value
            // Opened behind another, it still gets its first picture.
            if (value || decoder.size.first > 0) session?.setStreamHidden(!value)
            if (value) shownSince = System.currentTimeMillis()
        }
    private var shownSince = 0L

    /** Whether a swipe in from an edge goes to the next open thing. */
    var edgeSwipes = false
        set(value) {
            field = value
            streamView?.edgeSwipes = value
        }

    /** A touch reached this session's picture. */
    var onTouched: (() -> Unit)? = null

    /** When a finger last came down on the picture: the Session Bar's pill rests out of sight a few seconds after, and comes back with it. */
    var touchedAt by mutableStateOf(0L)
        private set

    /** A swipe in from the left (-1) or right (1) edge on a phone. */
    var onEdgeSwipe: ((Int) -> Unit)? = null
    private var leaving = false
    private var statsJob: Job? = null

    /** Frames the core gave up on, as of the last statistics, and until when the Meter shows a step worse. */
    private var givenUp = 0uL
    private var troubledUntil = 0L

    /** What to call the host: its fleet name once the host has said it. */
    var shownName by mutableStateOf(host.label)
        private set

    /** What the host shares, once it said: (clipboard, files). */
    var sharing by mutableStateOf<Pair<Boolean, Boolean>?>(null)
        private set

    /** A notice at the top of the session. */
    var notice by mutableStateOf<NoticeWords?>(null)
        private set

    /**
     * The picture's state while it is less than it could be (turned down,
     * or not kept up with): a mark on the pill beside the Meter, its words
     * in the open bar, never a notice over the picture (`pictureState`).
     * [stateCued] while its label shows as it begins.
     */
    var pictureState by mutableStateOf<uniffi.pace_client.PictureState?>(null)
        private set
    var stateCued by mutableStateOf(false)
        private set
    private var stateCueEnd: Runnable? = null
    private var noticeAction: (() -> Unit)? = null
    private var noticeClear: Job? = null

    /** The host's monitors and which one the picture shows, once it said. */
    var monitors by mutableStateOf<MonitorList?>(null)
        private set

    /** Whether this session told its host the link is metered. */
    var metered by mutableStateOf(Settings.metered)
        private set

    /**
     * Whether this session shares the clipboard: Settings' choice when it
     * opened, then the Session Bar's switch, for this session alone.
     */
    var clipboardShared by mutableStateOf(Settings.shareClipboard)
        private set

    /** The monitor last shown alone, where the all-monitors picture starts. */
    private var lastAlone: String? = Settings.monitor(context, host.address)?.ifEmpty { null }

    /** What the picture showed at the last look, to say when it changes. */
    private var shownBefore: String? = null

    /** The host's operating system (`linux`, `windows`, `macos`), or empty. */
    var hostOS by mutableStateOf("")
        private set
    private var toldTypingDropped = false

    /** Touches as a trackpad or as direct pointing; remembered on this device. */
    var mode by mutableStateOf(Settings.touchMode)
        private set

    /** The host's sound is muted on this device. */
    var muted by mutableStateOf(false)
        private set

    /** Why there is no sound, once the host said; null while it plays. */
    var soundOff by mutableStateOf<String?>(null)
        private set
    private var player: AudioPlayer? = null
    private var recorder: MicrophoneRecorder? = null

    /** The person has Use My Microphone on. */
    var microphoneOn by mutableStateOf(false)
        private set

    /** What the host's own screen shows, as it last said. */
    var hostScreen by mutableStateOf(HostScreen.DESKTOP)
        private set

    /** Whether the next connection ends every other device's session on the computer (Disconnect Others): used once. */
    private var takeOverNext = false

    /** The next session wakes the computer first: the panel's Wake. */
    private var wakeNext = false

    /** This device is the computer's guest: the invite that lets it in. Set before `start`. */
    var guest: com.paceremote.app.GuestTicket? = null

    /** What a guest may do here now, as the computer's owner has it. */
    var seat by mutableStateOf<uniffi.pace_client.GuestSeat?>(null)
        private set

    /** Invite a Guest for this computer, and look after its guests. */
    fun inviteGuests() {
        app.start(uniffi.pace_client.FlowKind.InviteGuest(host.name))
    }

    /** The other devices that have this computer open now: they see the same picture and control it too. */
    var others by mutableStateOf<List<OtherDevice>>(emptyList())
        private set

    /** Follows the computer's pointer while another device moves it. */

    /**
     * The Session Bar's Share the Clipboard: this session alone, at once
     * (`Session::share_clipboard_here`); Settings keep the default.
     */
    fun shareClipboardHere(on: Boolean) {
        clipboardShared = on
        session?.shareClipboardHere(on)?.let { tell(it) }
    }

    /** Ends every other device's session on this computer. */
    fun disconnectOthers() {
        if (others.isEmpty()) return
        session?.disconnectOthers()?.let { tell(it) }
    }

    /** Reads who else has the computer open, and says so when a device arrives or leaves. */
    private fun refreshOthers() {
        val lines = session?.hereNowNews(shownName) ?: emptyList()
        val now = session?.hereNow() ?: emptyList()
        if (now != others) others = now
        if (guest != null) {
            val said = session?.guestSeat()
            if (said != seat) seat = said
        }
        tell(lines)
        // A guest left with nothing to see by what this computer shows
        // now: said once, with what puts it right.
        session?.takeGuestBlank(shownName)?.let { blank ->
            val fix: () -> Unit = when (val f = blank.fix) {
                is uniffi.pace_client.GuestFix.ShowMonitor -> { { showMonitor(f.id) } }
                uniffi.pace_client.GuestFix.OneScreenOff -> { { setOneScreen(false, false) } }
                uniffi.pace_client.GuestFix.ChooseScreens -> { { inviteGuests() } }
            }
            show(NoticeWords(blank.title, blank.detail, blank.fixLabel), action = fix)
        }
    }

    /** The clipboard as it was just after the host's copy was put on it. */
    private var hostWrote: ClipDescription? = null

    val live: Boolean get() = phase is Phase.Connected
    /**
     * Nothing has arrived from the computer for a few seconds
     * (`quietBanner`): the banner over the frozen picture, the amber lamp
     * and its word. What is typed meanwhile is dropped, in the core.
     */
    var quiet by mutableStateOf<ReconnectingBanner?>(null)
        private set
    /** Connected and heard from lately: the Meter and the delay mean something. */
    val heard: Boolean get() = live && quiet == null
    /** The banner over the last picture while the computer is lost: reconnecting to it, or hearing nothing from it. */
    val banner: ReconnectingBanner? get() = (phase as? Phase.Reconnecting)?.banner ?: quiet
    /** When the banner's next attempt starts: never for a quiet one, which waits on the connection it has. */
    val bannerNext: Long get() = (phase as? Phase.Reconnecting)?.next ?: Long.MAX_VALUE
    val ended: Boolean get() = phase is Phase.Ended

    /** What the session is doing, for the computer's card and its row in the sidebar; null once it is over. */
    val now: SessionNow?
        get() = when (phase) {
            is Phase.Connecting -> SessionNow.CONNECTING
            is Phase.Reconnecting -> SessionNow.RECONNECTING
            is Phase.Connected -> when {
                quiet != null -> SessionNow.RECONNECTING
                noPicture != null -> SessionNow.NO_PICTURE
                else -> SessionNow.LIVE
            }
            is Phase.Ended -> null
        }
    val wantsDismiss: Boolean
        get() = (leaving && (phase as? Phase.Ended)?.kind is EndKind.Closed) ||
            // A guest's visit that ended closes onto Your Visit Ended, which says why.
            (guest != null && wasIn && phase is Phase.Ended)

    /** This device may type and point: always, unless it is a guest whose owner has not given it the keyboard and mouse. */
    val types: Boolean get() = guest == null || seat?.keyboardMouse == true

    /** The session was in, once: a guest's ending is a visit's, not a failed start. */
    var wasIn by mutableStateOf(false)
        private set

    /** How it ended and the core's words for it; none while it runs or after this device left. */
    val endedHow: Pair<EndKind?, String>
        get() = (phase as? Phase.Ended)?.takeIf { it.kind !is EndKind.Closed }?.let { it.kind to it.message } ?: (null to "")

    fun start() {
        if (session != null) return
        leaving = false
        phase = Phase.Connecting()
        controllers.onAsk = { padAsked(it) }
        controllers.onArrived = { setTouchPad(false) }
        controllers.onRefused = { tell(says(Moment.ControllerRefused(it))) }
        decoder.onKeyframeNeeded = { session?.requestKeyframe() }
        decoder.onDecodeFailed = { why -> session?.decodeFailed(why) }
        decoder.onPictureSize = { w, h, reduced ->
            shownSize = w to h
            streamView?.setPicture(w, h, reduced)
            // Its first picture is here: one open behind another now asks
            // the computer to send nothing more.
            if (!isShown) session?.setStreamHidden(true)
            if (projected) ExternalDisplay.setPicture(w, h)
            // A new full size is how a change of monitor shows.
            if (!reduced) refreshMonitors()
        }
        // Called on the decoder's thread; the session is thread-safe.
        decoder.onShown = { captureUs -> session?.frameShown(captureUs) }
        val metrics = context.resources.displayMetrics
        val options = ConnectOptions(
            deviceName = ThisDevice.name,
            codecs = VideoDecoder.supportedCodecs(),
            hardwareCodecs = VideoDecoder.hardwareCodecs(),
            codecs444 = VideoDecoder.offered444(),
            h264Recovery = VideoDecoder.takesH264Recovery(),
            // As Settings, Sessions, Picture says: the next connection.
            maxFps = Settings.screenRate(context).toUInt(),
            bitrateKbps = 0u,
            screenFps = Settings.screenRate(context).toUInt(),
            picture = Settings.picture,
            sound = true,
            // Physical pixels, the way round it is held: the core turns them
            // to landscape for the picture, and a screen made for this
            // device (an added screen) is made this way round.
            displayWidth = metrics.widthPixels.toUInt(),
            displayHeight = metrics.heightPixels.toUInt(),
            // What a screen the computer makes for this device is given
            // (an added screen), so text there is the size it is here.
            displayScale = (metrics.density * 100).toInt().toUInt(),
            takeOver = takeOverNext,
            secondScreen = secondScreen,
            // Settings' Video Codec, asked for apart: the computer says why
            // when it sends another (`codecNote`).
            askedCodec = VideoDecoder.askedCodec(Settings.videoCodec.codec),
            wake = wakeNext,
        )
        takeOverNext = false
        wakeNext = false
        // The panel is asked for the rate the session asks, until the
        // computer says what it sends (`SessionStats.panelFps`).
        decoder.frameRate = options.maxFps.toFloat()
        Log.i("pace", "picture: ${Settings.picture}, asking ${options.maxFps} fps, codecs ${options.codecs}")
        val asGuest = guest
        val session = if (asGuest != null) {
            device.connectGuest(asGuest.computer, asGuest.link, asGuest.name, options, Listener())
        } else {
            device.connect(host.name, host.address, options, Listener())
        }
        this.session = session
        // Both go in the hello, sent after the handshake: the link's cost,
        // and the monitor this computer showed last time.
        session.setMetered(metered)
        session.setClipboardShared(clipboardShared)
        // A press carried to the picture's edge: a tablet or foldable has
        // another app beside this one to drop on, a phone does not.
        session.setDragOutAtEdge(context.resources.configuration.smallestScreenWidthDp >= 600)
        session.setPointerChoice(Settings.pointer)
        session.setCommandAsControl(Settings.commandKey != Settings.CommandKey.SUPER)
        session.setControlSwapped(Settings.commandKey == Settings.CommandKey.SWAPPED)
        session.setFocused(isFront)
        if (asGuest == null) {
            Settings.monitor(context, host.address)?.let { session.showMonitor(it.ifEmpty { null }) }
        }
        // The size the hello gave, until the monitors say what is shown: a
        // window's size here would remake an added screen as it opens.
        streamView?.madeForThisDevice = true
        if (projected) askForExternalSize() else streamView?.resendDisplaySize()
        holdScreen()
    }

    fun leave() {
        keepPicture(PictureMoment.LEAVING)
        leaving = true
        statsJob?.cancel()
        stopRecording()
        player?.stop()
        player = null
        lockMouse(false)
        setTouchPad(false)
        controllers.stop()
        session?.end()
        holdScreen()
    }

    /**
     * Copies the picture for this computer's card, when the core says one
     * is due at this `moment` and may be kept (`pace_client::pictures`).
     */
    private fun keepPicture(moment: PictureMoment) {
        val session = session ?: return
        if (!isShown) return
        val from = decoder.picture() ?: return
        if (!session.pictureDue(moment)) return
        PictureCopier.copy(from, decoder.size, leaving = moment == PictureMoment.LEAVING) { session.keepPicture(it) }
    }

    /** The app may be about to leave the screen: its picture is copied while its surface is there. */
    fun leavingScreen() = keepPicture(PictureMoment.LEAVING)

    fun retry() {
        session = null
        decoder.reset()
        start()
    }

    /** Opens the computer again and ends every other device's session on it: the person chose Disconnect Others. */
    fun takeOver() {
        takeOverNext = true
        retry()
    }

    /** What a button of the core's panel or banner does here. */
    fun act(act: SessionAct, dismiss: () -> Unit) {
        when (act) {
            // A banner's Disconnect leaves a session still under way; a
            // panel's Close puts away one that is over.
            SessionAct.CLOSE -> if (phase is Phase.Ended) dismiss() else leave()
            SessionAct.OPEN_AGAIN -> retry()
            SessionAct.DISCONNECT_OTHERS -> takeOver()
            SessionAct.RECONNECT_NOW -> reconnectNow()
            // Reconnecting: the session wakes it and tries once it
            // answers. Over: a new session that wakes it first.
            SessionAct.WAKE -> if (phase is Phase.Reconnecting) {
                session?.wakeComputer()
            } else {
                wakeNext = true
                retry()
            }
        }
    }

    /** The session is closed for good: its decoder and view are let go. */
    fun dispose() {
        statsJob?.cancel()
        noticeClear?.cancel()
        stopRecording()
        player?.stop()
        player = null
        setTouchPad(false)
        controllers.stop()
        project(false)
        decoder.close()
        ScreenAwake.hold(this, false)
    }

    /** The screen stays on while the session is wanted; an ended one gives it back. */
    private fun holdScreen() {
        ScreenAwake.hold(this, !leaving && phase !is Phase.Ended)
    }

    // MARK: The Stream View

    /** The zoomed-in hint was said in this session: once is enough. */
    private var zoomHinted = false
    /** Notices that wait their turn (`WaitingNotice`), the next first, each until it has been shown through. */
    private val waiting = mutableListOf<NoticeWords>()

    /** The session's stream view, made when first shown. */
    fun stream(): StreamView {
        streamView?.let { return it }
        val view = StreamView(context)
        makePresenter()
        view.session = { session }
        view.keyboard.sink = { session?.let { SessionSink(it) } }
        view.keyboard.onTyped = { typed() }
        view.keyboard.onPaste = { pasteTapped() }
        view.mode = touchedAs
        view.restsOnHinge = onDeck
        view.keyboard.terminal = terminalKeyboard
        view.onMonitorHold = { monitorHeld(it) }
        view.onClicked = { pictureTapped(it.y) }
        view.onDisplaySize = { w, h -> session?.setDisplay(w.toUInt(), h.toUInt()) }
        // Opened zoomed in: how to see the rest, until the person has
        // moved a picture once (the core's words).
        view.onOpenedZoomed = {
            if (!Settings.movedPicture && !zoomHinted) {
                zoomHinted = true
                val hint = uniffi.pace_client.zoomedHint(shownName, ThisDevice.word, onDeck)
                wait(NoticeWords(hint.title, hint.detail))
            }
        }
        view.onPersonMoved = { Settings.setMovedPicture(context) }
        // The picture itself is named for a screen reader, as the computer's.
        view.contentDescription = "$shownName's screen"
        view.edgeSwipes = edgeSwipes
        view.onTouched = {
            touchedAt = System.currentTimeMillis()
            onTouched?.invoke()
        }
        view.onEdgeSwipe = { onEdgeSwipe?.invoke(it) }
        // On a display plugged into the device the picture is drawn there.
        view.onSurface = { if (!projected) show(it, view.spot) }
        view.onPointer = { if (projected) ExternalDisplay.movePointer(it.x, it.y) }
        view.onSteering = { on -> decoder.steerRate = if (on) Settings.screenRate(context).toFloat() else 0f }
        view.onMouseLock = { mouseLockChanged(it) }
        view.onControllerTouch = { controllers.capturedTouch(it) }
        view.projecting = projected
        // Pictures may have come before this view was made.
        val (w, h) = decoder.size
        if (w > 0) view.setPicture(w, h, false)
        streamView = view
        return view
    }

    /** This session came to the front, or another did. */
    private fun frontChanged() {
        session?.setFocused(isFront)
        session?.setMuted(muted || !isFront)
        if (isFront) {
            if (live) session?.let { controllers.start(it) }
        } else {
            // Nothing stays held on a computer that keys no longer reach.
            streamView?.releaseAll()
            lockMouse(false)
            controllers.stop()
            setKeyboard(false)
            barUnfolded = false
        }
    }

    // MARK: A Display Plugged Into the Device

    /** Puts the picture on the display plugged into this device, or brings it back. The host is asked for that display's pixels. */
    fun project(on: Boolean) {
        if (on == projected) return
        if (on) {
            makePresenter()
            if (!ExternalDisplay.claim(this)) return
            projected = true
            streamView?.projecting = true
            externalViewChanged()
            ExternalDisplay.surface?.let { show(it, ExternalDisplay.spot) }
            askForExternalSize()
            setKeyboard(false)
        } else {
            projected = false
            ExternalDisplay.release(this)
            streamView?.let { view ->
                view.projecting = false
                // Its surface comes back by itself when it was let go;
                // meanwhile the display's is let go of.
                show(view.surface, view.spot)
                view.resendDisplaySize()
            }
            session?.setDisplayScale((context.resources.displayMetrics.density * 100).toInt().toUInt())
        }
    }

    private fun askForExternalSize() {
        val (w, h) = ExternalDisplay.pixels
        if (w > 0) {
            session?.setDisplay(w.toUInt(), h.toUInt())
            session?.setDisplayScale(ExternalDisplay.scale.toUInt())
        }
    }

    /** The display's view is new: it is told what it shows. */
    fun externalViewChanged() {
        if (!projected) return
        val (w, h) = decoder.size
        if (w > 0) ExternalDisplay.setPicture(w, h)
        lastCursor?.let { ExternalDisplay.setCursor(it) }
    }

    /** The display's surface came or went. */
    fun externalSurface(surface: Surface?) {
        if (projected) show(surface, ExternalDisplay.spot)
    }

    /**
     * The presenter, made once, before the first surface the picture is
     * drawn into, when the scaler is sharp: it draws the picture through
     * the sharp filter while it is shown at another size. None for the
     * linear scaler, or where this device's GPU cannot run it, and the
     * decoder then always draws straight onto the view.
     */
    private var presenterTried = false

    private fun makePresenter() {
        decoder.preferBilinear = session?.prefersBilinear() == true
        decoder.smooth = session?.smoothPresents() == true
        if (presenterTried || Scaler.chosen != Scaler.SHARP) return
        presenterTried = true
        decoder.presenter = Presenter.create()
    }

    /**
     * Where the picture is shown from now on, or nowhere: a view's surface,
     * and where on it (`VideoDecoder.setSurface`).
     */
    private fun show(surface: Surface?, spot: Spot?) = decoder.setSurface(surface, spot)

    // MARK: Lock the Mouse

    fun lockMouse(on: Boolean) {
        mouseWanted = on
        val view = streamView ?: return
        if (on == mouseLocked) return
        if (on) {
            view.lockMouse()
            // The system answers once the window has taken it.
            mainHandler.postDelayed({
                if (mouseWanted && !mouseLocked) {
                    mouseWanted = false
                    tell(says(Moment.MouseNotLocked(MOUSE_LOCK_RULE)))
                }
            }, 600)
        } else {
            view.unlockMouse()
        }
    }

    private fun mouseLockChanged(locked: Boolean) {
        Log.i("pace", "mouse: ${if (locked) "locked" else "let go"}")
        mouseLocked = locked
        session?.setPointerFollowed(locked)
        if (!locked && mouseWanted) {
            mouseWanted = false
            tell(says(Moment.MouseNotLocked(MOUSE_LOCK_RULE)))
        }
    }

    /**
     * A key from outside the picture's own focus: a controller's goes to
     * the game; a keyboard's to the computer, wherever the focus went among
     * the buttons floating over the picture. Ctrl+Alt+Shift+R is the
     * desktop viewer's Lock the Mouse, and the way out with no pointer;
     * Ctrl+Alt+Shift+N, the next monitor, is the core's (`hardwareKey`).
     */
    fun key(event: KeyEvent, typing: Boolean): Boolean {
        if (controllers.key(event)) return true
        if (!typing || barUnfolded) return false
        val view = streamView ?: return false
        // A mouse's side buttons also arrive as Back and Forward keys: they
        // went to the computer as buttons, and must not leave this screen.
        if ((event.keyCode == KeyEvent.KEYCODE_BACK || event.keyCode == KeyEvent.KEYCODE_FORWARD) &&
            event.source and InputDevice.SOURCE_MOUSE == InputDevice.SOURCE_MOUSE
        ) {
            return true
        }
        if (event.keyCode == KeyEvent.KEYCODE_R && event.isCtrlPressed && event.isAltPressed && event.isShiftPressed) {
            if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                // Ctrl, Alt and Shift waited in the core while only they
                // were held: the shortcut takes them, and the computer never
                // sees them pressed or let go.
                session?.chordTaken()
                view.keyboard.releaseHeldKeys()
                lockMouse(!mouseLocked)
            }
            return true
        }
        return view.keyboard.hardwareKey(event)
    }

    /** A mouse's hover, wheel and buttons, or a controller's sticks. */
    fun generic(event: MotionEvent): Boolean {
        if (controllers.motion(event)) return true
        if (barUnfolded) return false
        return streamView?.mouseGeneric(event) == true
    }

    // MARK: A Controller in the Session Bar

    /** The bar's buttons a controller can reach, in their order. */
    enum class BarItem { KEYBOARD, TRACKPAD, MUTE, MONITORS, STATISTICS, LEAVE }

    /**
     * The Session Bar as this session has it (`sessionBar`); the bar adds
     * what only it knows: full screen, a mouse, the shell, a display
     * plugged in.
     */
    val barShape: BarShape
        get() = BarShape(
            deck = onDeck, canFullScreen = false, types = types, guest = guest != null, live = live,
            controllers = controllers.count.toUInt(), mouse = false, shell = false,
            monitors = monitors?.hasMenu == true, display = false, others = others.isNotEmpty(),
            sound = !secondScreen,
        )

    /** In the bar's order, which a laptop's pose changes; Monitors steps to the next monitor, so only where there is a choice of them. */
    val padItems: List<BarItem>
        get() = sessionBar(barShape).mapNotNull { tool ->
            when (tool) {
                BarTool.KEYBOARD -> BarItem.KEYBOARD
                BarTool.TRACKPAD -> BarItem.TRACKPAD
                BarTool.SOUND -> BarItem.MUTE
                BarTool.MONITORS -> BarItem.MONITORS.takeIf { monitors?.let { it.monitors.size > 1 && it.choosable } == true }
                BarTool.STATISTICS -> BarItem.STATISTICS
                else -> null
            }
        } + BarItem.LEAVE

    /** Whether a controller's focus is on `item`, for its ring. */
    fun padFocused(item: BarItem): Boolean = padFocus?.let { padItems.getOrNull(it) } == item

    private fun padAsked(ask: PadAsk) {
        when (ask) {
            PadAsk.Bar -> {
                barUnfolded = !barUnfolded
                if (barUnfolded) padFocus = 0
            }
            is PadAsk.Move -> {
                if (!barUnfolded) return
                val count = padItems.size
                padFocus = ((padFocus ?: if (ask.by > 0) -1 else count) + ask.by).coerceIn(0, count - 1)
            }
            PadAsk.Choose -> {
                if (!barUnfolded) return
                padFocus?.let { padItems.getOrNull(it) }?.let { perform(it) }
            }
            PadAsk.Close -> barUnfolded = false
        }
    }

    /** One of the bar's buttons, pressed by a controller. */
    private fun perform(item: BarItem) {
        when (item) {
            BarItem.KEYBOARD -> {
                setKeyboard(!keyboardUp)
                barUnfolded = false
            }
            BarItem.TRACKPAD -> toggleTrackpad()
            BarItem.MUTE -> toggleMute()
            BarItem.MONITORS -> nextMonitor()
            BarItem.STATISTICS -> keepStatistics(!statisticsKept)
            BarItem.LEAVE -> {
                barUnfolded = false
                leave()
            }
        }
    }

    /** Raises or lowers the on-screen keyboard. */
    fun setKeyboard(up: Boolean) {
        if (keyboardUp == up) return
        Log.i("pace", "keyboard: ${if (up) "raised" else "lowered"}")
        keyboardUp = up
        follow.keyboardChanged(up)
        val view = streamView ?: return
        if (up) {
            view.keyboardView.show()
        } else {
            view.keyboardView.hide()
            view.keyboard.keyboardHidden()
        }
    }

    /** The system put the keyboard away (Back, a swipe): the model follows. */
    fun keyboardWentAway() {
        if (!keyboardUp) return
        Log.i("pace", "keyboard: put away by the system")
        keyboardUp = false
        follow.keyboardChanged(false)
        streamView?.keyboard?.keyboardHidden()
    }

    fun useTerminalKeyboard(on: Boolean) {
        terminalKeyboard = on
        Settings.setTerminalKeyboard(context, host.address, on)
        streamView?.keyboard?.terminal = on
    }

    fun choosePasteKey(key: Settings.PasteKey) {
        pasteKey = key
        Settings.setPasteKey(context, host.address, key)
    }

    /** This device is a second screen of the computer, for someone sitting at it: touches land where they touch. */
    var secondScreen = false
        private set

    fun useAsSecondScreen(on: Boolean) {
        secondScreen = on
        // Back from a second screen, touches work as this device is set to.
        mode = if (on) Settings.TouchMode.DIRECT else Settings.touchMode
        streamView?.mode = touchedAs
    }

    fun useMode(to: Settings.TouchMode) {
        mode = to
        // A second screen is touched directly, which says nothing of how
        // this device is used otherwise.
        if (!secondScreen) Settings.set(context, to)
        streamView?.mode = touchedAs
    }

    fun mute(on: Boolean) {
        muted = on
        session?.setMuted(on || !isFront)
    }

    /**
     * Settings changed under an open session: it follows at once, but for
     * the clipboard, which Settings set for sessions opened later.
     */
    fun settingsChanged() {
        val now = Settings.metered
        if (now != metered) {
            metered = now
            session?.setMetered(now)
        }
        // No key stays held under the old meaning.
        streamView?.keyboard?.releaseHeldKeys()
        session?.setCommandAsControl(Settings.commandKey != Settings.CommandKey.SUPER)
        session?.setControlSwapped(Settings.commandKey == Settings.CommandKey.SWAPPED)
        session?.setPointerChoice(Settings.pointer)
        streamView?.configureGestures()
    }

    /** Back in the foreground: a session waiting to reconnect tries at once. */
    /**
     * The app left the screen, or came back: away, the computer sends no
     * picture; back, one comes at once, and a session waiting to reconnect
     * tries again (`Session::set_away`).
     */
    fun away(away: Boolean) {
        if (!away) session?.screenLetGo()
        session?.setAway(away)
        if (!away) shownSince = System.currentTimeMillis()
    }

    private fun stateChanged(state: SessionState) {
        when (state) {
            // A reconnect keeps its banner over the last picture.
            is SessionState.Connecting -> if (phase !is Phase.Reconnecting) {
                phase = Phase.Connecting(state.title, state.message)
            }
            is SessionState.Connected -> {
                val info = state.info
                decoder.announce(info.width.toInt(), info.height.toInt())
                phase = Phase.Connected(info)
                wasIn = true
                quiet = null
                toldTypingDropped = false
                noPicture = null
                hostEncoder = info.encoder
                info.fleetMember?.let { shownName = device.shownName(it) }
                hostOS = info.hostOs
                // What the last connection said about the focus no longer holds.
                applyFollow(follow.reset())
                refreshMonitors()
                if (isFront) this.session?.let { controllers.start(it) }
                soundOff = info.soundOff
                val session = session
                if (info.soundOff == null && player == null && session != null) {
                    val player = AudioPlayer()
                    val problem = player.start(session)
                    if (problem != null) {
                        soundOff = problem
                    } else {
                        this.player = player
                        session.setMuted(muted || !isFront)
                    }
                }
                statsJob?.cancel()
                statsJob = app.scope.launch {
                    while (true) {
                        delay(1000)
                        refreshStats()
                    }
                }
            }
            is SessionState.Reconnecting -> {
                sharing = null
                quiet = null
                Log.i("pace", "session: reconnecting, attempt ${state.attempt} in ${state.waitMs} ms: ${state.reason}")
                // The keyboard stays up; what the preview held is not
                // known to have arrived, so it empties.
                streamView?.keyboard?.resetPreview()
                phase = Phase.Reconnecting(state.banner, System.currentTimeMillis() + state.waitMs.toLong())
            }
            is SessionState.Ended -> {
                keepPicture(PictureMoment.LEAVING)
                controllers.stop()
                lockMouse(false)
                statsJob?.cancel()
                others = emptyList()
                stopRecording()
                player?.stop()
                player = null
                session = null
                phase = Phase.Ended(state.kind, state.message, state.panel)
                setKeyboard(false)
            }
        }
        holdScreen()
    }

    /**
     * Reads the host's monitors again: they change with a new picture
     * size, and the statistics' second-by-second tick catches the rest.
     */
    fun refreshMonitors() {
        val list = session?.monitors(shownName)
        if (list != monitors) monitors = list
        val view = streamView
        if (list == null) {
            view?.monitorPlaces = null
            view?.picksMonitors = false
            return
        }
        if (list.allShown) {
            val start = list.monitors.indexOfFirst { it.id == lastAlone }.takeIf { it >= 0 }
                ?: list.monitors.indexOfFirst { it.primary }.takeIf { it >= 0 } ?: 0
            view?.monitorPlaces = list.places() to start
        } else {
            view?.monitorPlaces = null
            list.monitors.firstOrNull { it.shown }?.let { lastAlone = it.id }
        }
        view?.picksMonitors = list.choosable && list.canShowAll
        // A screen made for this device is the shape it is held in; every
        // other picture is asked for long side across.
        view?.madeForThisDevice = list.fittedShown
        // A change of what is shown says what it is now.
        val shown = when {
            list.fittedShown -> "fitted"
            list.allShown -> "all"
            else -> list.monitors.firstOrNull { it.shown }?.id
        }
        // What came of an added screen or the privacy screen: said once,
        // in the shared core's words or the computer's own.
        session?.takeMainConfirm(shownName)?.let { askingMain = it }
        session?.takeScreenAnswer(shownName)?.let { tell(it) }
        session?.takePrivacyAnswer(shownName)?.let { tell(it) }
        // How this session opened, from what the computer remembers: said
        // once, with the way back.
        session?.takeRestored(shownName)?.let { said ->
            val action: (() -> Unit)? = when (said.action) {
                RestoredAction.SHOW_OWN -> {
                    { showMonitor((list.monitors.firstOrNull { it.primary } ?: list.monitors.firstOrNull())?.id) }
                }
                RestoredAction.MAKE_MAIN -> {
                    { addScreen(JoinWay.MAIN) }
                }
                null -> null
            }
            show(
                NoticeWords(said.text, said.detail.ifEmpty { null }, said.actionLabel.ifEmpty { null }),
                action = action,
            )
        }
        val before = shownBefore
        if (before != null && before != shown) {
            // Another monitor: the preview's text is not what it shows.
            view?.keyboard?.resetPreview()
            val words = list.shownWords()
            // An added screen has its own words, from the shared core.
            if (words.isNotEmpty() && !list.fittedShown) tell(says(Moment.Showing(words)))
        }
        shownBefore = shown
    }

    /** Shows the monitor with this id, or every monitor as one picture, and remembers it for this computer. */
    fun showMonitor(id: String?) {
        Settings.setMonitor(context, host.address, id)
        session?.showMonitor(id)
    }

    /**
     * Adds a screen to the computer at this device's size, joined this
     * way, or changes how the one shown joins. The shared core remembers
     * it for this computer and asks again next time, so the monitor
     * remembered here is forgotten.
     */
    fun addScreen(way: JoinWay) {
        Settings.forgetMonitor(context, host.address)
        streamView?.madeForThisDevice = true
        session?.addScreen(way)
        // The computer answers whether someone is there in a moment.
        for (delay in longArrayOf(150, 400, 800)) {
            android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({ refreshMonitors() }, delay)
        }
    }

    /** The question before making a screen the main one of a computer someone is using. */
    var askingMain by mutableStateOf<uniffi.pace_client.MainConfirm?>(null)
        private set

    fun answerMain(yes: Boolean) {
        askingMain = null
        if (yes) session?.confirmMain()
        refreshMonitors()
    }

    /** Turns the privacy screen on or off: the computer's own monitors blank while this session lasts. */
    fun setPrivacy(on: Boolean) {
        session?.setPrivacy(on)
    }

    /** One Screen: the computer keeps just the screen shown while this device is in, and with [sized] in its shape. */
    fun setOneScreen(on: Boolean, sized: Boolean) {
        session?.setOneScreen(on, sized)
    }

    /** Each monitor in turn, then all of them where the host can. */
    fun nextMonitor() {
        val list = monitors ?: return
        if (!list.choosable) return
        // Each monitor in turn, then all of them where the host can; the
        // shared core steps on from the one last asked for, so presses
        // quicker than the host's restart each count.
        val pick = session?.nextMonitorPick() ?: return
        showMonitor(pick.id)
    }

    /** Two fingers held on the picture: in All Monitors, show the one under them; on one, go back to all. */
    private fun monitorHeld(at: PointF) {
        val list = monitors ?: return
        if (!list.choosable || !list.canShowAll) return
        if (list.allShown) {
            list.monitorAt(at.x, at.y)?.let { showMonitor(it.id) }
        } else {
            showMonitor(null)
        }
    }

    /** Use My Microphone: the screen has asked for the permission. */
    fun setMicrophone(on: Boolean) {
        microphoneOn = on
        session?.setMicrophone(on)
    }

    /** Records while the computer takes the microphone: the steps and words are the core's. */
    private fun followMicrophone() {
        val session = session ?: return
        microphoneOn = session.microphone().wanted
        when (val step = session.microphoneStep(shownName, recorder != null)) {
            is MicrophoneStep.Start -> {
                val started = MicrophoneRecorder()
                val problem = started.start(session)
                if (problem != null) {
                    microphoneOn = false
                    tell(session.microphoneFailed(problem))
                } else {
                    recorder = started
                    tell(step.said)
                }
            }
            is MicrophoneStep.Stop -> {
                stopRecording()
                tell(step.said)
            }
            is MicrophoneStep.Say -> tell(step.said)
            MicrophoneStep.Stay -> {}
        }
    }

    private fun stopRecording() {
        recorder?.stop()
        recorder = null
    }


    /** Battery Saver was on at the last look. */
    private var savingPower = false

    private fun refreshStats() {
        followMicrophone()
        refreshMonitors()
        refreshOthers()
        if (heard && noPicture == null) keepPicture(PictureMoment.IN_FRONT)
        val stats = session?.stats() ?: return
        // The panel follows the rate the computer sends.
        stats.panelFps.toFloat().takeIf { it > 0f && it != decoder.frameRate }?.let { decoder.frameRate = it }
        // Balanced paces its pictures only above 60 frames a second.
        session?.smoothPresents()?.let { decoder.smooth = it }
        // Battery Saver, or the person's own setting, may hold the screen
        // below what it can do.
        val saving = context.getSystemService(PowerManager::class.java)?.isPowerSaveMode == true
        if (saving != savingPower) {
            savingPower = saving
            session?.screenLetGo()
        }
        val hz = streamView?.display?.refreshRate
        if (isShown && !projected && hz != null && session?.screenRunsAt(hz.toDouble()) == true) {
            Log.i("pace", "panel: runs at $hz Hz whatever it is asked; asking the computer for no more")
        }
        // Nothing heard for a few seconds: the core's banner. What the
        // preview held as it began is not known to have arrived, and what
        // was typed into it meanwhile was dropped: it empties both times,
        // so a later Backspace takes nothing that isn't there.
        if (phase is Phase.Connected) {
            val now = quietBanner(shownName, stats.silentMs)
            if ((now == null) != (quiet == null)) {
                Log.i("pace", if (now == null) "session: heard again" else "session: nothing heard for ${stats.silentMs} ms")
                streamView?.keyboard?.resetPreview()
                toldTypingDropped = false
            }
            quiet = now
        }
        // A session nothing shows decodes nothing, so the core counts no
        // picture shown: that is not a computer sending none. Nor is the
        // moment after it comes back, while its keyframe is on the way.
        val none = if (isShown && System.currentTimeMillis() - shownSince > 4000) session?.noPicture(shownName) else null
        if (none != noPicture) {
            if (none != null) Log.i("pace", "session: no picture: ${none.body}")
            noPicture = none
        }
        // The picture turned down, or this device still can't keep up
        // with it: a state, never a notice over the picture
        // (`pictureState`). Its label shows beside the pill's mark as it
        // begins, the pill back from rest meanwhile.
        val state = if (heard) session?.pictureState(shownName, ThisDevice.word) else null
        if (state != pictureState) pictureState = state
        if (state?.cue == true) {
            Log.i("pace", "session: ${state.title} ${state.detail}")
            stateCueEnd?.let { mainHandler.removeCallbacks(it) }
            stateCued = true
            val end = Runnable { stateCued = false }
            stateCueEnd = end
            mainHandler.postDelayed(end, uniffi.pace_client.stateCueMs().toLong())
        }
        // The picture left the codec Settings asks for: said once, as the
        // desktop viewer does; the line keeps saying it.
        if (stats.codecNote.isNotEmpty() && stats.codecNote != codecNoteWas) {
            show(NoticeWords(stats.codecNote + ".", null))
        }
        codecNoteWas = stats.codecNote
        // Frames given up on mark ten seconds as troubled.
        val now = System.currentTimeMillis()
        if (stats.framesGivenUp > givenUp) troubledUntil = now + 10_000
        givenUp = stats.framesGivenUp
        if (stats.rttMs > 0) {
            quality = Quality.of(stats, now < troubledUntil)
            delay = delayWords(stats)
            delayMs = stats.delayMs.takeIf { it > 0f }?.let { Math.round(it).toUInt() }
        }
        if (heard) readStatistics(stats)
        Log.d(
            "pace",
            "stats: latency p50 ${stats.latencyP50Ms} ms p95 ${stats.latencyP95Ms} ms, ${stats.fps} fps, " +
                "rtt ${stats.rttMs} ms, ${stats.videoKbps} kbps, target ${stats.targetKbps} kbps " +
                "${stats.targetFps} fps ${stats.scalePercent}%, reduced ${stats.reduced}, queue ${stats.queueMs} ms, " +
                "loss ${stats.lossPercent}%, keyframe requests ${stats.keyframeRequests}, given up ${stats.framesGivenUp}, sound: " +
                "${stats.audioFrames} frames, ${stats.audioUnderruns} underruns, delay ${stats.audioDelayMs} ms",
        )
    }

    /** Keep in View, on or off, for this computer. */
    fun keepStatistics(on: Boolean) {
        session?.setStatisticsKept(on)
        statisticsKept = on
    }

    /** What Statistics shows, and Games offered as play begins. */
    private fun readStatistics(stats: uniffi.pace_client.SessionStats) {
        val session = session ?: return
        statisticsKept = session.statisticsKept()
        val (width, height) = shownSize
        val shown = PictureShown(width.toUInt(), height.toUInt(), "")
        statistics = session.statistics(stats, uniffi.pace_client.qualityLevel(stats, System.currentTimeMillis() < troubledUntil), shown)
        if (!mouseLocked && notice != null) return
        val offer = session.takeGamesOffer(mouseLocked) ?: return
        show(NoticeWords(offer.text, offer.detail, offer.button)) {
            picturePresets().firstOrNull { it.preset == PicturePreset.GAMES }?.let { choosePreset(it) }
        }
    }

    /** The presets, as each reads on this device. */
    fun picturePresets(): List<PresetInfo> =
        session?.picturePresets() ?: uniffi.pace_client.picturePresets(Settings.screenRate(context).toUInt())

    /** How the session goes, for Copy for AI under the statistics. */
    fun forAi(): String = session?.forAi() ?: ""

    /** The keys Paste presses on this host now, as the core chooses them. */
    val pasteKeys: String
        get() = session?.pasteKeys(terminalKeyboard, pasteKey.keys) ?: pasteKey.shown

    /**
     * The key row's Paste was tapped: this device's clipboard goes to the
     * host's and is pasted there. Only ever called from that tap: the app
     * never reads the clipboard by itself.
     */
    fun pasteTapped() {
        if (!clipboardShared) {
            show(noticeOf(says(Moment.ClipboardOffHere(ThisDevice.word, true)), "Turn On")) {
                clipboardShared = true
                session?.setClipboardShared(true)
                tell(says(Moment.ClipboardOnHere))
            }
            return
        }
        sharing?.let {
            if (!it.first) {
                tell(says(Moment.ClipboardOffThere(shownName)))
                return
            }
        }
        // What lands on the computer is no longer what this device typed.
        streamView?.keyboard?.resetPreview()
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val clip = clipboard.primaryClip
        val item = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        if (item == null) {
            tell("Nothing is on this ${ThisDevice.word}'s clipboard.")
            return
        }
        val uri = item.uri
        val image = uri != null && clip.description.hasMimeType("image/*")
        if (image) {
            val png = runCatching { pngOf(uri!!) }.getOrNull()
            if (png == null) tell("The image on the clipboard couldn't be read.") else paste(null, png)
        } else {
            val text = item.coerceToText(context)?.toString().orEmpty()
            if (text.isEmpty()) tell("Nothing is on this ${ThisDevice.word}'s clipboard.") else paste(text, null)
        }
    }

    private fun pngOf(uri: Uri): ByteArray? {
        val bitmap = context.contentResolver.openInputStream(uri)?.use { android.graphics.BitmapFactory.decodeStream(it) }
            ?: return null
        val out = java.io.ByteArrayOutputStream()
        bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, out)
        return out.toByteArray()
    }

    /**
     * Each paste says what it pressed, and offers at once to type the text
     * in instead, for one line: the words are the core's.
     */
    private fun paste(text: String?, png: ByteArray?) {
        val session = session ?: return
        val said = session.paste(shownName, text, png, terminalKeyboard, pasteKey.keys)
        val notice = noticeOf(listOf(said.title, said.detail), said.typeLabel.ifEmpty { null })
        if (said.typeLabel.isEmpty() || text == null) {
            show(notice)
            return
        }
        show(notice) {
            this.session?.text(text)
            tell(says(Moment.Typed(shownName)))
        }
    }

    /** Sends files the person picked (copies in this app's own storage) to the host's Downloads. */
    fun sendFiles(files: List<File>) {
        val sharing = sharing
        if (sharing == null || !sharing.second) {
            tell(says(Moment.FilesHeld(shownName, if (sharing == null) FilesHeld.NOT_SAID else FilesHeld.OFF)))
            return
        }
        if (files.isEmpty()) return
        session?.sendFiles(files.map { it.path })
        tell(says(Moment.FilesSending(shownName, files.map { it.path })), stays = true)
    }

    // MARK: The Session Bar's Buttons

    fun toggleTrackpad() {
        useMode(if (mode == Settings.TouchMode.TRACKPAD) Settings.TouchMode.DIRECT else Settings.TouchMode.TRACKPAD)
        tell(says(Moment.TouchMode(mode == Settings.TouchMode.TRACKPAD)))
    }

    fun toggleMute() {
        val off = soundOff
        if (off != null) tell(says(Moment.NoSound(off))) else mute(!muted)
    }

    /** Reconnect Now: the waiting session tries at once. */
    /** Asks the computer to make this device's screen again, while the picture is black for want of it. */
    fun tryAgain() {
        session?.tryAgain()
    }

    /**
     * Reconnect Now, on the Reconnecting banner or the Waiting one: the core
     * tries at once, or lets go of a connection nothing arrives on.
     */
    fun reconnectNow() {
        (phase as? Phase.Reconnecting)?.let { phase = it.copy(next = System.currentTimeMillis()) }
        session?.reconnectNow()
    }

    /**
     * Something was typed. While reconnecting, or while nothing arrives
     * from the computer, it goes nowhere (the core drops input made
     * meanwhile, and never sends it late): say so, in the banner's words,
     * once each time.
     */
    private fun typed() {
        val banner = banner ?: return
        if (toldTypingDropped) return
        toldTypingDropped = true
        show(NoticeWords(banner.notSent, banner.notSentDetail))
    }

    /** What the computer last said of the codec Settings asks for. */
    private var codecNoteWas = ""

    /** Starts editing the touch controller's layout: the bar folds, and the pad's own bar stands in. */
    fun editPadLayout() {
        val pad = touchPad ?: return
        barUnfolded = false
        pad.beginEdit()
    }

    /** Why the touch controller can't play on this computer now, with how to let it (the core's words); null while it can. */
    fun touchControllerOff(): String? = session?.touchControllerOff(shownName)

    /** Shows the controller drawn over the picture, or takes it away. A real controller that arrives takes its place. */
    fun setTouchPad(on: Boolean) {
        if (!on) {
            touchPad?.pad?.hide()
            touchPad = null
            return
        }
        val session = session ?: return
        if (touchPad != null) return
        val pad = TouchGamepad(session)
        // Where the person put each control, kept with this device's data.
        pad.keepLayoutsIn(com.paceremote.app.AppModel.dataDirectory(context).path)
        if (pad.show()) {
            touchPad = TouchPadView(context, pad)
        } else {
            tell(says(Moment.NoTouchController(shownName, session.touchControllerOff(shownName))))
        }
    }

    /** The picture preset of this computer, as it is now. */
    val picturePreset: PicturePreset get() = session?.picturePreset() ?: PicturePreset.BALANCED

    /** Chooses this computer's picture preset: remembered for it, and in effect at once. */
    fun choosePreset(info: PresetInfo) {
        session?.setPicturePreset(info.preset)
        decoder.preferBilinear = session?.prefersBilinear() == true
        decoder.smooth = session?.smoothPresents() == true
        presetShown++
        tell(says(Moment.PictureChosen(info.preset, false)))
    }

    /**
     * The screen went full screen on a tablet: how to come back, the first
     * time on this device, and once for each computer a screen added at this
     * display's size when the computer's own would be scaled or framed by
     * bars here.
     */
    fun wentFullScreen(hint: List<String>?, stillFull: () -> Boolean) {
        touchedAt = System.currentTimeMillis()
        // One message at a time: the hint first, then the offer, asked for
        // (and so counted as made) only while the screen is still full.
        val offer = {
            val size = streamView?.madeScreenPixels()
            val made = if (stillFull() && guest == null && size != null && size.first > 0) {
                session?.fullScreenOffer(shownName, size.first.toUInt(), size.second.toUInt())
            } else {
                null
            }
            if (made != null) {
                show(NoticeWords(made.text, made.detail, made.button)) {
                    session?.acceptFullScreenOffer()
                    tell(says(Moment.AskingForScreen(shownName)))
                }
            }
        }
        if (hint != null && hint.isNotEmpty()) {
            tell(hint[0], hint.getOrNull(1))
            app.scope.launch {
                delay(6200)
                offer()
            }
        } else {
            offer()
        }
    }

    /** A notice; one that `stays` (a transfer's progress) shows until the next takes its place. */
    /** Says that the system refused `grant` as it was used: the core's words. */
    fun refused(grant: uniffi.pace_client.Grant) {
        val notice = device.permissionRefused(grant)
        tell(notice.title, notice.detail)
    }

    fun tell(text: String, detail: String? = null, stays: Boolean = false) {
        show(NoticeWords(text, detail), stays = stays)
    }

    /** The core's lines for a moment (`says`, the session's news): what happened, then what to do. */
    fun tell(lines: List<String>, stays: Boolean = false) {
        if (lines.isNotEmpty()) show(noticeOf(lines), stays = stays)
    }

    /** Whether the notice showing goes by itself (not one that `stays`). */
    private var noticeTimed = false

    private fun show(notice: NoticeWords, stays: Boolean = false, action: (() -> Unit)? = null) {
        noticeClear?.cancel()
        this.notice = notice
        noticeAction = action
        noticeTimed = !stays
        if (stays) return
        // How long it stays over the picture is the shared core's, from
        // its words, as on every platform (`pictureNoticeMs`).
        clearNotice(uniffi.pace_client.pictureNoticeMs(notice.text, notice.detail ?: "").toLong())
    }

    private fun clearNotice(after: Long) {
        noticeClear?.cancel()
        noticeClear = app.scope.launch {
            delay(after)
            noticeGone()
        }
    }

    /** The notice went, by its time or put away: the next waiting notice's turn, the first again unless it was what just went. */
    private fun noticeGone() {
        noticeClear?.cancel()
        val was = notice
        notice = null
        noticeAction = null
        if (was != null && waiting.firstOrNull()?.text == was.text) waiting.removeAt(0)
        waiting.firstOrNull()?.let { show(it) }
    }

    /** Put away: a tap on the notice, its close mark or a swipe. */
    fun dismissNotice() = noticeGone()

    /** A finger on the notice holds it; let go, it has the shared moment more (`noticeReleaseMs`). */
    fun holdNotice(on: Boolean) {
        if (notice == null || !noticeTimed) return
        if (on) noticeClear?.cancel() else clearNotice(uniffi.pace_client.noticeReleaseMs().toLong())
    }

    /** A notice that waits its turn (`WaitingNotice`): shown when nothing else is, and again after one that covers it, until read through. */
    private fun wait(words: NoticeWords) {
        waiting += words
        if (notice == null) show(words)
    }

    /** The notice's button was tapped: it does its one thing and goes. */
    fun performNoticeAction() {
        val action = noticeAction
        noticeClear?.cancel()
        notice = null
        noticeAction = null
        action?.invoke()
    }

    private fun sharingChanged(clipboard: Boolean, files: Boolean) {
        val before = sharing
        sharing = clipboard to files
        // Again during the session: the host's setting changed.
        if (before != null && before.first != clipboard && clipboardShared) {
            tell(says(Moment.ClipboardThere(shownName, clipboard)))
        }
    }

    /**
     * Copied on the host: onto this device's clipboard. Taken only while
     * the session is open, in front, and the app is the one in front:
     * what arrives otherwise is dropped, not held.
     */
    private fun hostClipboard(text: String?, png: ByteArray?) {
        if (!clipboardShared || !isFront || !ScreenAwake.foreground) return
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val clip = when {
            png != null -> runCatching {
                // An image travels between apps as a file this app lends.
                val dir = File(context.cacheDir, "clipboard").apply { mkdirs() }
                val file = File(dir, "from-$shownName.png".replace('/', '-'))
                file.writeBytes(png)
                val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
                ClipData.newUri(context.contentResolver, shownName, uri).apply {
                    if (text != null) addItem(ClipData.Item(text))
                }
            }.getOrNull()
            text != null -> ClipData.newPlainText(shownName, text)
            else -> null
        } ?: return
        runCatching {
            clipboard.setPrimaryClip(clip)
            hostWrote = clipboard.primaryClipDescription
        }
    }

    /**
     * Copied on the host and not carried: said at once. When none of it
     * came, what the host gave before is cleared from the clipboard if
     * nothing was copied here since.
     */
    /**
     * The host answered what is being dragged, once a press reached the
     * picture's edge (a tablet's or foldable's). Files: its drag is
     * canceled, they come here, and a chip offers them to be dragged into
     * the app beside this one.
     */
    private fun dragged(serial: ULong, items: List<DraggedItem>, whyNot: String?) {
        if (!isFront) return
        if (items.isNotEmpty()) {
            val session = session ?: return
            session.dragTakeOver()
            dragChip = DragChip.fetch(context, session, serial, items) { dragChip = it }
        } else if (whyNot != null && !toldDragGap) {
            toldDragGap = true
            tell(says(Moment.DragOutHeld(shownName, whyNot)))
        }
    }

    private fun hostCopyNotCarried(why: NotCarried, alone: Boolean) {
        if (!isFront || !clipboardShared) return
        var cleared = false
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val wrote = hostWrote
        if (alone && ScreenAwake.foreground && wrote != null && Build.VERSION.SDK_INT >= 28) {
            val now = clipboard.primaryClipDescription
            if (now != null && now.label == wrote.label && now.timestamp == wrote.timestamp) {
                runCatching { clipboard.clearPrimaryClip() }
                hostWrote = null
                cleared = true
            }
        }
        tell(says(Moment.HostCopyMissed(shownName, why.what, why.reason, cleared, true)))
    }

    /**
     * The host says where the keyboard's focus is: its place is kept above
     * the keyboard, and the keyboard follows (`KeyboardFollow`). With a
     * hardware keyboard there is nothing to raise.
     */
    private fun focusChanged(hint: FocusHint) {
        // Another field: what the typing preview holds is not in it.
        streamView?.keyboard?.focusMoved(hint.field)
        val rect = hint.rect
        streamView?.focus = if (hint.editable && rect != null) {
            RectF(rect.x.toFloat(), rect.y.toFloat(), (rect.x + rect.width).toFloat(), (rect.y + rect.height).toFloat())
        } else {
            null
        }
        // A computer open behind another raises no keyboard over the one in front.
        if (!isFront || onDeck || !Settings.keyboardFollows || hardwareKeyboard()) return
        applyFollow(follow.hint(hint.editable, hint.password, hint.field, hint.rect))
    }

    private fun applyFollow(step: FollowStep) {
        streamView?.keyboard?.fieldIsPassword = step.password
        when (step.keyboard) {
            KeyboardMove.RAISE -> setKeyboard(true)
            KeyboardMove.LOWER -> setKeyboard(false)
            KeyboardMove.STAY -> {}
        }
    }

    /**
     * A tap reached the picture, at `y` of its height. Once the computer
     * has had time to move its focus, a tap on the focused field brings
     * the keyboard back, even if the person had put it away.
     */
    private fun pictureTapped(y: Float) {
        if (onDeck || !Settings.keyboardFollows || hardwareKeyboard()) return
        follow.tapped()
        mainHandler.postDelayed({ applyFollow(follow.tapSettled(y.toDouble())) }, 450)
    }

    /** A hardware keyboard is attached and in use. */
    private fun hardwareKeyboard(): Boolean = hardwareKeyboard(context, context.resources.configuration)

    /** Hears from the Rust core on its threads. Frames are decoded right there; the rest hops to the main thread. */
    private inner class Listener : SessionListener {
        override fun stateChanged(state: SessionState) {
            Log.i("pace", "session: $state")
            mainHandler.post { this@SessionModel.stateChanged(state) }
        }

        override fun frame(frame: VideoFrame): Boolean = decoder.decode(frame)

        override fun upcoming(id: UInt, start: VideoFrame) = decoder.prepare(start) { session?.upcomingReady(id) }

        override fun cursor(cursor: CursorImage) {
            mainHandler.post {
                lastCursor = cursor
                streamView?.setCursor(cursor)
                if (projected) ExternalDisplay.setCursor(cursor)
            }
        }

        override fun focus(hint: FocusHint) {
            mainHandler.post { focusChanged(hint) }
        }

        override fun showing(screen: HostScreen, title: String, detail: String) {
            mainHandler.post {
                hostScreen = screen
                show(NoticeWords(title, detail))
            }
        }

        override fun sharing(clipboard: Boolean, files: Boolean) {
            mainHandler.post { sharingChanged(clipboard, files) }
        }

        override fun hostClipboard(text: String?, png: ByteArray?) {
            mainHandler.post { this@SessionModel.hostClipboard(text, png) }
        }

        override fun hostClipboardNotCarried(why: NotCarried, alone: Boolean) {
            mainHandler.post { hostCopyNotCarried(why, alone) }
        }

        override fun dragged(serial: ULong, items: List<DraggedItem>, whyNot: String?) {
            mainHandler.post { this@SessionModel.dragged(serial, items, whyNot) }
        }

        override fun pasteFailed(onHost: Boolean, why: String) {
            mainHandler.post {
                if (isFront) tell(says(Moment.PasteFailed(shownName, onHost, why)))
            }
        }

        override fun filesProgress(progress: FilesProgress) {
            mainHandler.post { tell(filesProgressLines(progress, shownName), stays = true) }
        }

        override fun filesSent(outcome: FilesOutcome) {
            mainHandler.post { tell(filesOutcomeLines(outcome, shownName)) }
        }
    }
}

/** Why Android won't lock the mouse: its own rule. */
private const val MOUSE_LOCK_RULE = "Android locks it only for the window in front"

// MARK: Monitors

/** Whether the app can choose what is shown: not when the host's own dialog chose it. */
val MonitorList.choosable: Boolean get() = !chosenOnHost && monitors.size > 1

/** Whether the computer says anything of a screen this device's size: that it makes one, or why it cannot. */
val MonitorList.saysFitted: Boolean get() = canFit || fittedShown || cannotFit.isNotEmpty()

/** Whether it says anything of the privacy screen. */
val MonitorList.saysPrivacy: Boolean get() = canBlank || privacyOn || cannotBlank.isNotEmpty()

/** Whether the Monitors menu has anything in it: a choice of monitors, a screen this size, the privacy screen, or One Screen. */
val MonitorList.hasMenu: Boolean get() = monitors.size > 1 || saysFitted || saysPrivacy || saysOneScreen

/**
 * Where each monitor sits in the all-monitors picture, as fractions of it.
 * An added screen is in that picture too, so the shared core works them out.
 */
fun MonitorList.places(): List<RectF> = menu.places.map {
    RectF(it.x, it.y, it.x + it.width, it.y + it.height)
}

/** A monitor's size, "2560 × 1440". */
val MonitorInfo.sizeWords: String get() = "$width × $height"

val MonitorInfo.shownName: String get() = name.ifEmpty { "Monitor" }

/** What the picture shows, in a notice: "DP-1, 1920 × 1080", or "All Monitors, 4800 × 1224 at 53%". */
fun MonitorList.shownWords(): String {
    if (fittedShown) return "an added screen"
    if (allShown) return "All Monitors, ${menu.allSize}"
    val shown = monitors.firstOrNull { it.shown } ?: return ""
    return "${shown.shownName}, ${shown.sizeWords}"
}

/** The monitor under a point of the all-monitors picture (fractions): the one there, or the nearest across a gap. */
fun MonitorList.monitorAt(x: Float, y: Float): MonitorInfo? {
    val places = places()
    if (places.isEmpty()) return null
    fun distance(r: RectF): Float {
        val dx = maxOf(r.left - x, 0f, x - r.right)
        val dy = maxOf(r.top - y, 0f, y - r.bottom)
        return kotlin.math.hypot(dx, dy)
    }
    return monitors[places.indices.minByOrNull { distance(places[it]) }!!]
}

/**
 * Keeps the screen on while a session wants it, and knows whether the app
 * is the one in front.
 */
object ScreenAwake {
    private val holders = mutableSetOf<Any>()

    /**
     * Keeps the phone's Wi-Fi radio listening while a session is on screen.
     * Left to save power, it sleeps between packets and hears the ones sent
     * meanwhile only when it next wakes, up to 100 ms or more later, all
     * together. The low latency mode (Android 10) works while the app is in
     * front with the screen on; before it, the high performance one does
     * the same.
     */
    private var radio: WifiManager.WifiLock? = null

    private fun holdRadio() {
        val on = foreground && holders.isNotEmpty()
        val lock = radio ?: return
        if (on == lock.isHeld) return
        runCatching { if (on) lock.acquire() else lock.release() }
            .onFailure { Log.w("pace", "wifi: the system wouldn't ${if (on) "keep the radio awake" else "let it rest"}: $it") }
        Log.i("pace", "wifi: ${if (lock.isHeld) "the radio stays awake for the session" else "the radio may rest"}")
    }

    /** The app's windows: each sets or clears its own keep-screen-on. */
    private val windows = mutableSetOf<(Boolean) -> Unit>()

    fun addWindow(context: Context, apply: (Boolean) -> Unit) {
        if (radio == null) {
            @Suppress("DEPRECATION")
            val mode = if (Build.VERSION.SDK_INT >= 29) WifiManager.WIFI_MODE_FULL_LOW_LATENCY else WifiManager.WIFI_MODE_FULL_HIGH_PERF
            // A device with no Wi-Fi has no manager for it.
            radio = runCatching {
                context.applicationContext.getSystemService(WifiManager::class.java)
                    ?.createWifiLock(mode, "PaceRemote:session")
                    ?.apply { setReferenceCounted(false) }
            }.getOrNull()
        }
        windows.add(apply)
        apply(holders.isNotEmpty())
    }

    fun removeWindow(apply: (Boolean) -> Unit) {
        windows.remove(apply)
    }

    /** One of the app's windows is on screen. */
    @Volatile
    var foreground = false
        set(value) {
            field = value
            holdRadio()
        }

    fun hold(who: Any, on: Boolean) {
        val changed = if (on) holders.add(who) else holders.remove(who)
        if (!changed) return
        for (window in windows) window(holders.isNotEmpty())
        holdRadio()
    }
}

package com.paceremote.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.view.Display
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.pace_client.PasteKeys
import uniffi.pace_client.PointerChoice
import uniffi.pace_client.pointerChoiceKey
import uniffi.pace_client.pointerChoiceNamed
import uniffi.pace_client.VideoCodec

/**
 * What a person chooses in Settings, and what the app remembers for each
 * computer, kept on this device. Compose reads the values; a session reads
 * them when it connects and follows the ones that can change under it.
 */
object Settings {
    /** How touches drive the remote pointer. */
    enum class TouchMode {
        /** You touch where you want the pointer. */
        DIRECT,

        /** The screen is a trackpad: one finger steers the pointer. */
        TRACKPAD,
    }

    /** Pointer Speed: what a finger's movement is multiplied by in trackpad mode. */
    enum class PointerSpeed(val shown: String, val factor: Double) {
        SLOW("Slow", 0.7), NORMAL("Normal", 1.0), FAST("Fast", 1.4), FASTEST("Fastest", 1.9)
    }

    /** What a session asks of a computer's picture. */
    enum class Picture(val shown: String) {
        BALANCED("Balanced"), SHARP_TEXT("Sharp Text"), SMOOTH_MOTION("Smooth Motion")
    }

    /** The video codec a session asks for; anything but Automatic is asked for apart from the codecs offered. */
    enum class VideoCodecChoice(val shown: String, val codec: VideoCodec?) {
        AUTOMATIC("Automatic", null), AV1("AV1", VideoCodec.AV1), HEVC("HEVC", VideoCodec.HEVC), H264("H.264", VideoCodec.H264)
    }

    /** What ⌘ (Meta) on a hardware keyboard presses on a Linux or Windows computer. */
    enum class CommandKey(val shown: String) { CONTROL("Ctrl"), SWAPPED("Swap With Ctrl"), SUPER("Super") }

    /** What a session does on a metered connection. */
    enum class DataSaving(val shown: String) { SAVE_DATA("Save Data"), FULL_QUALITY("Full Quality") }

    /** How long routine fleet changes stay unlocked in the foreground before re-prompting. */
    enum class AdminUnlockWindow(val shown: String, val seconds: Int) {
        ASK_EVERY_TIME("Ask Every Time", 0),
        MINUTES_15("15 Minutes", 15 * 60),
        HOUR_1("1 Hour", 60 * 60),
    }

    /** What Paste presses on a computer once its clipboard holds the text. */
    enum class PasteKey(val shown: String, val keys: PasteKeys) {
        AUTOMATIC("Automatic", PasteKeys.AUTOMATIC), CTRL_V("Ctrl+V", PasteKeys.CTRL_V),
        CTRL_SHIFT_V("Ctrl+Shift+V", PasteKeys.CTRL_SHIFT_V), SHIFT_INSERT("Shift+Insert", PasteKeys.SHIFT_INSERT),
    }

    var shareClipboard by mutableStateOf(true)
        private set
    var keyboardFollows by mutableStateOf(true)
        private set
    var picture by mutableStateOf(Picture.BALANCED)
        private set
    var videoCodec by mutableStateOf(VideoCodecChoice.AUTOMATIC)
        private set
    var commandKey by mutableStateOf(CommandKey.SUPER)
        private set
    var dataSaving by mutableStateOf(DataSaving.SAVE_DATA)
        private set
    var adminUnlock by mutableStateOf(AdminUnlockWindow.MINUTES_15)
        private set
    var dismissedNotices by mutableStateOf(setOf<String>())
        private set

    /** The group the Fleet page shows, by name; empty for All Computers. */
    var shownGroup by mutableStateOf("")
        private set

    /** The computers whose card opens a terminal when tapped, by name. */
    var terminalFirst by mutableStateOf(setOf<String>())
        private set
    var touchMode by mutableStateOf(TouchMode.TRACKPAD)
        private set
    /** The statistics line in the unfolded bar: off until asked for, so the bar leads with what a person needs. */
    var showStats by mutableStateOf(false)
    /** The person has dragged or pinched a computer's picture once: the zoomed-in hint is said no more. */
    var movedPicture = false
        private set
    var pointerSpeed by mutableStateOf(PointerSpeed.NORMAL)
        private set
    var naturalScrolling by mutableStateOf(true)
        private set
    var tapAndDrag by mutableStateOf(true)
        private set
    var threeFingerDrag by mutableStateOf(true)
        private set
    /** The Pointer setting: the computer's own, or one drawn here (the core's `PointerChoice`). */
    var pointer by mutableStateOf(PointerChoice.COMPUTERS_POINTER)
        private set

    /** Whether this device's link costs money by the byte, as Android says. */
    var pathMetered by mutableStateOf(false)
        private set

    /** Whether a session tells its host the link is metered. */
    val metered: Boolean get() = pathMetered && dataSaving == DataSaving.SAVE_DATA

    private inline fun <reified T : Enum<T>> read(context: Context, key: String, otherwise: T): T =
        enumValues<T>().firstOrNull { it.name == Prefs.of(context).getString(key, "") } ?: otherwise

    fun load(context: Context) {
        val prefs = Prefs.of(context)
        shareClipboard = prefs.getBoolean("clipboard.share", true)
        keyboardFollows = prefs.getBoolean("keyboard.followsFields", true)
        picture = read(context, "picture", Picture.BALANCED)
        videoCodec = read(context, "videoCodec", VideoCodecChoice.AUTOMATIC)
        commandKey = read(context, "commandKey", CommandKey.SUPER)
        dataSaving = read(context, "dataSaving", DataSaving.SAVE_DATA)
        adminUnlock = read(context, "admin.unlockWindow", AdminUnlockWindow.MINUTES_15)
        dismissedNotices = prefs.getStringSet("fleet.dismissedNotices", emptySet())!!.toSet()
        shownGroup = prefs.getString("fleet.group", "") ?: ""
        terminalFirst = prefs.getStringSet("card.terminalFirst", emptySet())!!.toSet()
        // Trackpad on a phone, where fingers are large next to a desktop's
        // controls; direct on a tablet.
        touchMode = read(context, "touchMode", if (ThisDevice.tablet) TouchMode.DIRECT else TouchMode.TRACKPAD)
        showStats = prefs.getBoolean("sessionBar.stats", false)
        movedPicture = prefs.getBoolean("picture.moved", false)
        pointerSpeed = read(context, "touch.pointerSpeed", PointerSpeed.NORMAL)
        naturalScrolling = prefs.getBoolean("touch.naturalScrolling", true)
        tapAndDrag = prefs.getBoolean("touch.tapAndDrag", true)
        threeFingerDrag = prefs.getBoolean("touch.threeFingerDrag", true)
        pointer = pointerChoiceNamed(prefs.getString("touch.pointer", "") ?: "")
        com.paceremote.app.terminal.TerminalPrefs.load(context)
        com.paceremote.app.session.VideoDecoder.probe444(context)
        com.paceremote.app.session.VideoDecoder.probeH264Recovery(context)
        watchPath(context)
    }

    fun setShareClipboard(context: Context, on: Boolean) {
        shareClipboard = on
        Prefs.of(context).edit().putBoolean("clipboard.share", on).apply()
    }

    fun setKeyboardFollows(context: Context, on: Boolean) {
        keyboardFollows = on
        Prefs.of(context).edit().putBoolean("keyboard.followsFields", on).apply()
    }

    fun set(context: Context, value: Picture) {
        picture = value
        Prefs.of(context).edit().putString("picture", value.name).apply()
    }

    fun set(context: Context, value: VideoCodecChoice) {
        videoCodec = value
        Prefs.of(context).edit().putString("videoCodec", value.name).apply()
    }

    fun set(context: Context, value: CommandKey) {
        commandKey = value
        Prefs.of(context).edit().putString("commandKey", value.name).apply()
    }

    fun set(context: Context, value: DataSaving) {
        dataSaving = value
        Prefs.of(context).edit().putString("dataSaving", value.name).apply()
    }

    fun set(context: Context, value: AdminUnlockWindow) {
        adminUnlock = value
        Prefs.of(context).edit().putString("admin.unlockWindow", value.name).apply()
    }

    fun dismissNotice(context: Context, key: String) {
        dismissedNotices = dismissedNotices + key
        Prefs.of(context).edit().putStringSet("fleet.dismissedNotices", dismissedNotices).apply()
    }

    fun set(context: Context, value: TouchMode) {
        touchMode = value
        Prefs.of(context).edit().putString("touchMode", value.name).apply()
    }

    fun set(context: Context, value: PointerSpeed) {
        pointerSpeed = value
        Prefs.of(context).edit().putString("touch.pointerSpeed", value.name).apply()
    }

    fun setNaturalScrolling(context: Context, on: Boolean) {
        naturalScrolling = on
        Prefs.of(context).edit().putBoolean("touch.naturalScrolling", on).apply()
    }

    fun setTapAndDrag(context: Context, on: Boolean) {
        tapAndDrag = on
        Prefs.of(context).edit().putBoolean("touch.tapAndDrag", on).apply()
    }

    fun setPointer(context: Context, choice: PointerChoice) {
        pointer = choice
        Prefs.of(context).edit().putString("touch.pointer", pointerChoiceKey(choice)).apply()
    }

    fun setThreeFingerDrag(context: Context, on: Boolean) {
        threeFingerDrag = on
        Prefs.of(context).edit().putBoolean("touch.threeFingerDrag", on).apply()
    }

    fun setMovedPicture(context: Context) {
        if (movedPicture) return
        movedPicture = true
        Prefs.of(context).edit().putBoolean("picture.moved", true).apply()
    }

    fun setShowStats(context: Context, on: Boolean) {
        showStats = on
        Prefs.of(context).edit().putBoolean("sessionBar.stats", on).apply()
    }

    fun setShownGroup(context: Context, name: String) {
        shownGroup = name
        Prefs.of(context).edit().putString("fleet.group", name).apply()
    }

    fun setTerminalFirst(context: Context, computer: String, on: Boolean) {
        terminalFirst = if (on) terminalFirst + computer else terminalFirst - computer
        Prefs.of(context).edit().putStringSet("card.terminalFirst", terminalFirst).apply()
    }

    // MARK: Remembered for Each Computer

    fun terminalKeyboard(context: Context, host: String) = Prefs.of(context).getBoolean("terminalKeyboard.$host", false)

    fun setTerminalKeyboard(context: Context, host: String, on: Boolean) =
        Prefs.of(context).edit().putBoolean("terminalKeyboard.$host", on).apply()

    fun pasteKey(context: Context, host: String): PasteKey = read(context, "pasteKey.$host", PasteKey.AUTOMATIC)

    fun setPasteKey(context: Context, host: String, key: PasteKey) =
        Prefs.of(context).edit().putString("pasteKey.$host", key.name).apply()

    /**
     * The monitor a computer showed last: absent when nothing was chosen,
     * else its id, or empty for all monitors.
     */
    fun monitor(context: Context, host: String): String? = Prefs.of(context).getString("monitor.$host", null)

    fun setMonitor(context: Context, host: String, id: String?) =
        Prefs.of(context).edit().putString("monitor.$host", id ?: "").apply()

    /**
     * Forgets the monitor chosen for a computer: it was asked for a screen
     * this device's size instead, which the shared core remembers and asks
     * for again.
     */
    fun forgetMonitor(context: Context, host: String) =
        Prefs.of(context).edit().remove("monitor.$host").apply()

    /** Where the folded Session Bar was put, as shares of the room it moves in. */
    fun pill(context: Context): Pair<Float, Float>? {
        val prefs = Prefs.of(context)
        if (!prefs.contains("sessionBar.x")) return null
        return prefs.getFloat("sessionBar.x", 0.5f) to prefs.getFloat("sessionBar.y", 1f)
    }

    fun setPill(context: Context, x: Float, y: Float) =
        Prefs.of(context).edit().putFloat("sessionBar.x", x).putFloat("sessionBar.y", y).apply()

    // MARK: The Picture

    /** This screen's refresh rate, in frames a second. */
    fun screenRate(context: Context): Int {
        val display = (context.getSystemService(Context.DISPLAY_SERVICE) as android.hardware.display.DisplayManager)
            .getDisplay(Display.DEFAULT_DISPLAY)
        val rate = display?.supportedModes?.maxOfOrNull { it.refreshRate } ?: display?.refreshRate ?: 60f
        return Math.round(rate).coerceIn(30, 240)
    }

    /**
     * The frame rate the next session asks for. Balanced asks for all this
     * screen shows, which a computer sends at 1080p above 60: on a phone the
     * frames count for more than the pixels.
     */
    fun maxFps(context: Context): UInt = when (picture) {
        Picture.BALANCED, Picture.SMOOTH_MOTION -> screenRate(context).toUInt()
        Picture.SHARP_TEXT -> 60u
    }

    // MARK: The Network's Cost

    private var watching = false

    /** Follows whether the default network is metered (cellular, a hotspot, Data Saver). */
    private fun watchPath(context: Context) {
        if (watching) return
        watching = true
        val manager = context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        runCatching {
            manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                    val metered = !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) ||
                        manager.restrictBackgroundStatus == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED
                    mainHandler.post { pathMetered = metered }
                }
            })
        }
    }
}

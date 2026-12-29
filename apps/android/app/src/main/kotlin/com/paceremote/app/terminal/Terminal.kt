package com.paceremote.app.terminal

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import com.paceremote.app.AppModel
import com.paceremote.app.Appearance
import com.paceremote.app.Banner
import com.paceremote.app.Card
import com.paceremote.app.Confirm
import com.paceremote.app.EmptyState
import com.paceremote.app.Face
import com.paceremote.app.Field
import com.paceremote.app.Icon
import com.paceremote.app.IconButton
import com.paceremote.app.Kit
import com.paceremote.app.KitBanner
import com.paceremote.app.KitButton
import com.paceremote.app.KitSheet
import com.paceremote.app.KitText
import com.paceremote.app.Lamp
import com.paceremote.app.Prefs
import com.paceremote.app.Sentence
import com.paceremote.app.Spinner
import com.paceremote.app.Type
import com.paceremote.app.describe
import com.paceremote.app.mainHandler
import com.paceremote.app.sentence
import com.paceremote.app.session.KeyRow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import uniffi.pace_client.Device
import uniffi.pace_client.FindState
import uniffi.pace_client.KeptShell
import uniffi.pace_client.KeptShells
import uniffi.pace_client.LampKind
import uniffi.pace_client.ScreenListener
import uniffi.pace_client.SizeTaken
import uniffi.pace_client.setTerminalScrollback
import uniffi.pace_client.terminalDefaultScrollback
import uniffi.pace_client.TerminalPhase
import uniffi.pace_client.TerminalSession
import uniffi.pace_client.ClientException
import uniffi.pace_client.TerminalStatus
import uniffi.pace_client.runningWords
import uniffi.pace_client.terminalWords

/**
 * The terminal's choices in Settings: its text size (also a pinch on the
 * terminal), how much it keeps to scroll back through, and whether a
 * program's bell flashes it.
 */
object TerminalPrefs {
    val sizes = listOf(10f, 12f, 14f, 16f, 18f, 22f)
    val lines = listOf(1_000u, 10_000u, 50_000u, 100_000u)
    var fontSize by mutableStateOf(12f)
        private set
    var scrollback by mutableStateOf(10_000u)
        private set
    var bell by mutableStateOf(true)
        private set

    fun load(context: Context) {
        val prefs = Prefs.of(context)
        fontSize = TerminalCanvas.savedSize(context)
        scrollback = prefs.getInt("terminal.scrollback", 0).takeIf { it >= 100 }?.toUInt() ?: terminalDefaultScrollback()
        bell = prefs.getBoolean("terminal.bell", true)
        setTerminalScrollback(scrollback)
    }

    fun setFontSize(context: Context, size: Float) {
        fontSize = size
        Prefs.of(context).edit().putFloat(TerminalCanvas.SIZE_KEY, size).apply()
        TerminalStore.each { it.view?.setFontSize(size) }
    }

    fun setScrollback(context: Context, lines: UInt) {
        scrollback = lines
        Prefs.of(context).edit().putInt("terminal.scrollback", lines.toInt()).apply()
        setTerminalScrollback(lines)
        TerminalStore.each { it.session?.applySettings() }
    }

    fun setBell(context: Context, on: Boolean) {
        bell = on
        Prefs.of(context).edit().putBoolean("terminal.bell", on).apply()
    }
}

/**
 * One terminal tab: a kept shell on a computer, and what the screen says
 * about it. The Rust core keeps the shell and its state; this mirrors its
 * status for Compose and tells the view when to draw.
 */
class TerminalTab(
    context: Context,
    device: Device,
    val member: String,
    val sshPort: UShort,
    attach: String?,
    dir: String?,
    private val onKept: () -> Unit,
) {
    /** "studio", then "studio 2" for a second on the same computer. */
    var title by mutableStateOf(member)
    var status by mutableStateOf(TerminalStatus(TerminalPhase.CONNECTING, "", "", "", false, false, false, false, ""))
        private set

    /** The cursor is in the screen's upper half: a banner goes at the bottom. */
    var cursorHigh by mutableStateOf(false)
        private set
    /** Another device's size is in use on this shell. */
    var sizeTaken by mutableStateOf<SizeTaken?>(null)
        private set

    /** The name a person gave the shell, if one did. */
    var givenName by mutableStateOf<String?>(null)
        private set

    /** A program's bell, as a count the view flashes at. */
    var bells by mutableStateOf(0)
        private set
    var session: TerminalSession? = null
        private set

    /** Draws the grid; set by the view that shows this tab. */
    var view: TerminalHostView? = null
    private var pending = false
    private var keptName = attach

    /** The kept shell this tab holds, once the computer keeps it. */
    val kept: String? get() = keptName

    init {
        try {
            // The size the screen will lay out, from the window's width and
            // the text size, so a kept shell's screen comes back at the
            // width it is shown at; the view tells the exact size once
            // laid out.
            val g = TerminalCanvas.guessGrid(context)
            session = device.openTerminal(
                member, sshPort, attach, dir, g.cols.toUShort(), g.rows.toUShort(), g.cellW.toUShort(), g.cellH.toUShort(),
                Appearance.darkNow(context),
                // Called on the core's threads at every change: drawn at
                // most once a frame, on the main thread.
                object : ScreenListener {
                    override fun changed() {
                        mainHandler.post {
                            if (pending) return@post
                            pending = true
                            mainHandler.post {
                                pending = false
                                refresh()
                            }
                        }
                    }
                },
            )
        } catch (e: ClientException.Unavailable) {
            // Not a computer of this fleet (a tab kept from another): no
            // try reaches it, so the tab offers Close.
            status = TerminalStatus(TerminalPhase.ENDED, e.title, e.detail, "", true, false, true, false, "Close")
        } catch (e: Exception) {
            status = TerminalStatus(TerminalPhase.ENDED, terminalWords(member).cantOpen, describe(e), "", true, false, true, false, "Close")
        }
    }

    private var lastBellBuzz = 0L

    fun refresh() {
        val session = session ?: return
        val now = session.status()
        if (now.phase != status.phase || now.title != status.title || now.detail != status.detail) status = now
        val name = session.keptName()
        if (name != keptName) {
            keptName = name
            onKept()
        }
        val given = session.givenName()
        if (given != givenName) givenName = given
        val taken = session.sizeTaken()
        if (taken?.words != sizeTaken?.words) sizeTaken = taken
        if (session.takeBell() && TerminalPrefs.bell) {
            bells++
            // A bell asks for attention; one that rings in a loop buzzes once a second at most.
            val at = SystemClock.elapsedRealtime()
            if (at - lastBellBuzz >= 1000) {
                lastBellBuzz = at
                view?.let { com.paceremote.app.Haptics.warning(it) }
            }
        }
        view?.redraw()
        val screen = view?.canvas?.screen
        if (status.phase != TerminalPhase.LIVE && screen != null) {
            val high = screen.cursorRow >= 0 && screen.cursorRow < screen.rows.toInt() / 2
            if (high != cursorHigh) cursorHigh = high
        }
    }

    fun retry() {
        session?.retry()
    }

    /** Calls the shell by `name` on its computer. Null, or what went wrong. */
    suspend fun rename(name: String): String? {
        val session = session ?: return terminalWords(member).noShellToRename
        return try {
            withContext(Dispatchers.IO) { session.rename(name) }
            refresh()
            null
        } catch (e: Exception) {
            describe(e)
        }
    }

    fun close() {
        session?.end()
    }

    /** Back in front, or the network came back: attach again at once. */
    fun resumed(why: String = terminalWords("").wasAway) {
        session?.resumed(why)
    }
}

/**
 * Every terminal tab the app has open, remembered across launches: each
 * tab attaches to its kept shell again when the app opens its terminals
 * next.
 */
object TerminalStore {
    private val tabs = mutableListOf<TerminalTab>()
    private var restored = false
    private var watching = false
    private const val SAVED = "terminal.tabs"

    /** When the app's last window left the screen, or 0 while one is on it. */
    private var awaySince = 0L

    /** The app's last window left the screen. */
    fun wentAway() {
        awaySince = SystemClock.elapsedRealtime()
    }

    /**
     * A window is back on the screen: the connections most likely went
     * while Android held the app, so after more than a moment away each
     * tab, in every window, attaches again at once rather than wait for
     * its keep-alives to say so.
     */
    fun cameBack() {
        val since = awaySince
        awaySince = 0
        if (since != 0L && SystemClock.elapsedRealtime() - since > 3_000) {
            for (tab in tabs) tab.resumed()
        }
    }

    /** The tabs open when the app last closed, attached again: once. */
    fun restore(context: Context, device: Device): List<TerminalTab> {
        if (restored) return emptyList()
        restored = true
        // Only what this fleet still has: a tab of a computer it lost (or
        // of another fleet's) would open on nothing.
        val known = device.hostEntries().map { it.name }.toSet()
        val saved = runCatching { JSONArray(Prefs.of(context).getString(SAVED, "[]")) }.getOrDefault(JSONArray())
        return (0 until saved.length()).mapNotNull { i ->
            val entry = saved.optJSONObject(i) ?: return@mapNotNull null
            val member = entry.optString("member").ifEmpty { return@mapNotNull null }
            if (member !in known) return@mapNotNull null
            val kept = entry.optString("kept").ifEmpty { return@mapNotNull null }
            open(context, device, member, entry.optInt("port", 0).toUShort(), kept, null)
        }
    }

    /** A new tab: a new shell on `member`, or the kept shell `attach`. */
    fun open(context: Context, device: Device, member: String, port: UShort, attach: String?, dir: String?): TerminalTab {
        watch(context)
        val app = context.applicationContext
        val tab = TerminalTab(app, device, member, port, attach, dir) { save(app) }
        tabs.add(tab)
        save(app)
        return tab
    }

    /** Closes a tab: its shell keeps running on the computer. */
    fun close(context: Context, tab: TerminalTab) {
        tab.close()
        tabs.remove(tab)
        save(context)
    }

    /** Every open tab, for what Settings changes. */
    fun each(action: (TerminalTab) -> Unit) = tabs.forEach(action)

    /** The tab holding the kept shell `name` on `member`, if one does. */
    fun tab(member: String, kept: String): TerminalTab? = tabs.firstOrNull { it.member == member && it.kept == kept }

    private fun save(context: Context) {
        val seen = mutableSetOf<String>()
        val list = JSONArray()
        for (tab in tabs) {
            val kept = tab.kept ?: continue
            if (!seen.add("${tab.member}/$kept")) continue
            list.put(JSONObject().put("member", tab.member).put("kept", kept).put("port", tab.sshPort.toInt()))
        }
        Prefs.of(context).edit().putString(SAVED, list.toString()).apply()
    }

    /**
     * A network again after none (out of a tunnel, or a dead zone), or
     * Wi-Fi to cellular and back: a connection made before is most likely
     * gone, so each tab attaches again at once rather than wait out its
     * next attempt.
     */
    private fun watch(context: Context) {
        if (watching) return
        watching = true
        val manager = context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        var had = true
        var last: Int? = null
        runCatching {
            manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onLost(network: Network) {
                    mainHandler.post { had = false }
                }

                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                    val kind = listOf(
                        NetworkCapabilities.TRANSPORT_WIFI, NetworkCapabilities.TRANSPORT_CELLULAR,
                        NetworkCapabilities.TRANSPORT_ETHERNET,
                    ).firstOrNull { capabilities.hasTransport(it) }
                    mainHandler.post {
                        val w = terminalWords("")
                        if (!had) {
                            for (tab in tabs) tab.resumed(w.networkBack)
                        } else if (last != null && kind != last) {
                            for (tab in tabs) tab.resumed(w.networkChanged)
                        }
                        had = true
                        last = kind
                    }
                }
            })
        }
    }
}

/**
 * One tab's grid (brand/README.md, "Terminal and File List", as a phone
 * has it), over all the room it is given down to the key row, and its
 * banner while it is not live: over what the screen showed, saying why,
 * with the one button that helps.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalPane(
    tab: TerminalTab,
    focus: Boolean = true,
    finding: Boolean = false,
    onFindClosed: () -> Unit = {},
    /** Puts the tab away: what a banner offers when nothing here reaches its computer. */
    close: () -> Unit = {},
    /** The computer's system, which names the laptop deck's keys (Win, Super, Cmd). */
    hostOS: String = "linux",
) {
    // A foldable stood up like a laptop splits a terminal in front: its
    // text above the crease, the deck's keys below.
    val fold = com.paceremote.app.Posture.fold
    val density = LocalDensity.current
    var top by remember { mutableStateOf(0f) }
    androidx.compose.foundation.layout.BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .onGloballyPositioned { top = it.positionInWindow().y },
    ) {
        val split = if (focus && fold?.halfOpen == true) {
            uniffi.pace_client.laptopSplit(fold, (top / density.density).toDouble(), maxHeight.value.toDouble())
        } else {
            null
        }
        if (split != null) {
            Column(Modifier.fillMaxSize()) {
                Box(Modifier.fillMaxWidth().height(split.top.dp).clipToBounds()) {
                    TerminalBody(tab, focus, finding, onFindClosed, close, hostOS, onDeck = true)
                }
                Box(Modifier.fillMaxWidth().height(split.crease.dp).background(Kit.colors.background))
                com.paceremote.app.session.TerminalDeck(
                    tab, hostOS, tab.status.phase == TerminalPhase.LIVE, Modifier.fillMaxWidth().height(split.bottom.dp),
                )
            }
        } else {
            TerminalBody(tab, focus, finding, onFindClosed, close, hostOS, onDeck = false)
        }
    }
}

/** The terminal itself: its grid, Find, banners and, unless the laptop deck types, the key row. */
@Composable
private fun TerminalBody(
    tab: TerminalTab,
    focus: Boolean,
    finding: Boolean,
    onFindClosed: () -> Unit,
    close: () -> Unit,
    hostOS: String,
    onDeck: Boolean,
) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val dark = Kit.colors.dark
    var host by remember { mutableStateOf<TerminalHostView?>(null) }
    var hasKeyboard by remember { mutableStateOf(false) }
    LaunchedEffect(dark) { tab.session?.setDark(dark) }
    DisposableEffect(tab) {
        onDispose {
            host?.keyboardView?.hide()
            if (tab.view === host) tab.view = null
        }
    }
    // Above the keyboard, or the system's bar when it is down.
    val bottom = with(density) { WindowInsets.ime.union(WindowInsets.navigationBars).getBottom(density).toDp() }
    // The system's Back puts Find away first, as Close Find does: it never
    // takes the person out of the terminal while Find is open.
    androidx.activity.compose.BackHandler(enabled = finding) {
        tab.session?.findClose()
        onFindClosed()
    }
    Column(
        Modifier
            .fillMaxSize()
            .padding(bottom = if (focus && !onDeck) bottom else 0.dp),
    ) {
        // Find stands above the terminal, never over its first line.
        if (finding) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .padding(Kit.s8),
                contentAlignment = Alignment.TopEnd,
            ) { TerminalFindBar(tab, onFindClosed) }
        }
        // The banner at the top, or at the bottom while the cursor is in
        // the upper half, so it never covers the line being typed.
        Box(Modifier.weight(1f), contentAlignment = if (tab.cursorHigh) Alignment.BottomCenter else Alignment.TopCenter) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    TerminalHostView(ctx).also { view ->
                        view.session = tab.session
                        view.onDeck = onDeck
                        view.onFocus = { hasKeyboard = it }
                        tab.view = view
                        host = view
                        view.post {
                            view.redraw()
                            if (focus) view.focus()
                        }
                    }
                },
                update = { view ->
                    if (tab.view !== view) tab.view = view
                    view.redraw()
                },
            )
            var flash by remember { mutableStateOf(false) }
            LaunchedEffect(tab.bells) {
                if (tab.bells > 0) {
                    flash = true
                    delay(180)
                    flash = false
                }
            }
            if (flash) Box(Modifier.fillMaxSize().alpha(0.14f).background(Kit.colors.text))
            Column(
                Modifier
                    .fillMaxWidth()
                    .padding(Kit.s8),
                verticalArrangement = Arrangement.spacedBy(Kit.s8),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                val taken = tab.sizeTaken
                if (tab.status.phase != TerminalPhase.LIVE) {
                    TerminalBanner(tab.status, retry = { tab.retry() }, close = close)
                } else if (taken != null) {
                    SizeTakenBanner(taken) { tab.session?.takeSize() }
                }
            }
        }
        val view = host
        if (view != null && hasKeyboard && !onDeck) {
            // A terminal shows the line being typed itself: its key row
            // has no preview.
            KeyRow(view.keyboard, hostOS, showPreview = false, onPaste = { view.pasteClipboard() })
        }
    }
}

/**
 * Find, over a terminal: what is sought, how many there are and which is
 * shown, the match before and after, and Close. The computer's scrollback
 * and screen are searched by the core, as on the desktop.
 */
@Composable
private fun TerminalFindBar(tab: TerminalTab, close: () -> Unit) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusPanel)
    var query by remember { mutableStateOf("") }
    var state by remember { mutableStateOf(FindState(0u, false, 0u, "")) }
    val w = remember { terminalWords("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Row(
        Modifier
            .widthIn(max = Kit.dialog)
            .fillMaxWidth()
            .then(if (kit.dark) Modifier else Modifier.shadow(8.dp, shape))
            .background(kit.surface, shape)
            .border(Kit.border1, kit.borderStrong, shape)
            .padding(Kit.s4),
        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.weight(1f).focusRequester(focus)) {
            Field(
                label = "",
                text = query,
                onChange = { text ->
                    query = text
                    tab.session?.let { state = it.find(text) }
                },
                prompt = w.find,
                onSubmit = { tab.session?.let { state = it.findStep(true) } },
            )
        }
        val words = if (query.isEmpty()) "" else state.words
        if (words.isNotEmpty()) com.paceremote.app.ChangingText(words, "00 of 00", Type.small, color = kit.muted)
        IconButton(Icon.CHEVRON_UP, w.previousMatch, { tab.session?.let { state = it.findStep(false) } }, enabled = state.count > 0u)
        IconButton(Icon.CHEVRON_DOWN, w.nextMatch, { tab.session?.let { state = it.findStep(true) } }, enabled = state.count > 0u)
        IconButton(Icon.CLOSE, w.closeFind, {
            tab.session?.findClose()
            close()
        })
    }
}

/** Says another device's size is in use on this shell, with the way to take it back. */
@Composable
private fun SizeTakenBanner(taken: SizeTaken, use: () -> Unit) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusPanel)
    Row(
        Modifier
            .widthIn(max = Kit.dialog)
            .fillMaxWidth()
            .then(if (kit.dark) Modifier else Modifier.shadow(8.dp, shape))
            .background(kit.surface, shape)
            .border(Kit.border1, kit.borderStrong, shape)
            .padding(horizontal = Kit.s16, vertical = Kit.s12),
        horizontalArrangement = Arrangement.spacedBy(Kit.s12),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            KitText(taken.title, Type.label)
            KitText(taken.words, Type.small, color = kit.muted)
        }
        KitButton(terminalWords("").useThisSize, use)
    }
}

/**
 * What a terminal that is not live says (brand/README.md, "When a session
 * is not live"): the spinner and "Connecting to studio…"; the spinner,
 * "Reconnecting to studio…", since when and why, and Reconnect Now; or the
 * lamp, what happened, what to do, and Reconnect (Start a New Shell when
 * the shell is gone, Close when nothing here reaches the computer). The
 * lamp, the title with its sentence under it, and the button stand in one
 * row, as on the desktop and the iPhone.
 */
@Composable
private fun TerminalBanner(status: TerminalStatus, retry: () -> Unit, close: () -> Unit) {
    val kit = Kit.colors
    // The tone is the mark's: amber while it reconnects, red when it
    // failed, the idle lamp for a shell that ended as it should; the
    // banner itself is the surface, opaque, so the terminal never shows
    // through.
    val lamp = when {
        status.phase == TerminalPhase.CONNECTING || status.phase == TerminalPhase.RECONNECTING -> null
        status.failed -> LampKind.FAILED
        else -> LampKind.IDLE
    }
    KitBanner(
        lamp,
        status.title,
        status.action.ifEmpty { null },
        if (status.removed) close else retry,
        Modifier.widthIn(max = Kit.dialog),
        floating = true,
    ) {
        if (status.since.isNotEmpty() || status.detail.isNotEmpty()) {
            Text(
                buildAnnotatedString {
                    if (status.since.isNotEmpty()) {
                        // "Since 14:02:31. ", the time in Mono as the kit sets numbers.
                        append("Since ")
                        withStyle(SpanStyle(fontFamily = Face.mono, fontSize = Type.code.fontSize)) { append(status.since) }
                        append(". ")
                    }
                    append(sentence(status.detail))
                },
                style = Type.small, color = kit.muted,
            )
        }
    }
}

/** A computer whose kept shells to list. */
data class KeptComputer(val member: String, val port: UShort)

/**
 * Kept shells (brand/README.md, "Running Terminals"), of one computer or every
 * one with SSH: each by its name, with what runs in it, which folder it is
 * in, which device opened it and when, whether a device is attached or
 * when it ends, and Attach (Show for one open here) and End…, which asks
 * first.
 */
@Composable
fun KeptShellsSheet(
    device: Device,
    app: AppModel,
    computers: List<KeptComputer>,
    attach: (KeptComputer, String) -> Unit,
    /** A kept shell was ended from here: its tab closes. */
    ended: (KeptComputer, String) -> Unit,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val kit = Kit.colors
    val lists = remember { mutableStateMapOf<String, KeptShells>() }
    val errors = remember { mutableStateMapOf<String, String>() }
    var ending by remember { mutableStateOf<Pair<KeptComputer, KeptShell>?>(null) }
    var loads by remember { mutableStateOf(0) }
    LaunchedEffect(loads) {
        for (computer in computers) {
            launch {
                errors.remove(computer.member)
                try {
                    lists[computer.member] = withContext(Dispatchers.IO) { device.keptShells(computer.member, computer.port) }
                } catch (e: Exception) {
                    errors[computer.member] = describe(e)
                }
            }
        }
    }
    val many = computers.size > 1
    // Each computer as people named it; its slug stays what is asked.
    val shown = remember(computers) { computers.associate { it.member to device.shownName(it.member) } }
    // Done at the bar's right, as every sheet that finishes has it; the
    // computer under the title, as every sheet's header has it.
    val w = runningWords(null)
    KitSheet(
        title = w.title,
        subtitle = if (many) "" else computers.firstOrNull()?.let { shown[it.member] } ?: "",
        leave = null, onLeave = onClose, action = w.done, onAction = onClose,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            for (computer in computers) {
                val member = computer.member
                val name = shown[member] ?: member
                if (many) KitText(name, Type.heading)
                errors[member]?.let { Banner(it, action = "Try Again") { loads++ } }
                val shells = lists[member]
                val words = runningWords(name)
                if (shells != null) {
                    if (shells.shells.isEmpty()) {
                        if (many) {
                            KitText(w.none, Type.small, color = kit.muted)
                        } else {
                            EmptyState(words.emptyTitle, words.empty)
                        }
                    }
                    for (shell in shells.shells) {
                        val here = TerminalStore.tab(member, shell.name) != null
                        Card {
                            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                                // Its name first: what it was opened as, on any device.
                                Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
                                    Lamp(if (shell.attached > 0u) LampKind.LIVE else LampKind.IDLE)
                                    KitText(shell.title, Type.label)
                                }
                                Sentence(shell.doing, Type.small, color = kit.text)
                                shell.folder?.let { KitText(it, Type.code, color = kit.muted, maxLines = 1) }
                                KitText(shell.detail, Type.small, color = kit.muted)
                                // On a phone a row's buttons share its width.
                                com.paceremote.app.ButtonRow(Modifier.padding(top = Kit.s4)) {
                                    KitButton(if (here) w.show else w.open, { attach(computer, shell.name) }, fill = true)
                                    KitButton(w.end, { ending = computer to shell }, destructive = true, fill = true)
                                }
                            }
                        }
                    }
                    if (shells.limits.isNotEmpty() && !many) KitText(shells.limits, Type.small, color = kit.muted)
                } else if (errors[member] == null) {
                    com.paceremote.app.Loading(words.asking)
                }
            }
        }
    }
    ending?.let { (computer, shell) ->
        Confirm(
            shell.endTitle, shell.endDetail, w.endTerminal,
            onConfirm = {
                ending = null
                TerminalStore.tab(computer.member, shell.name)?.let { tab ->
                    ended(computer, shell.name)
                    TerminalStore.close(context, tab)
                }
                app.scope.launch {
                    try {
                        withContext(Dispatchers.IO) { device.endKeptShell(computer.member, computer.port, shell.name) }
                    } catch (e: Exception) {
                        errors[computer.member] = describe(e)
                    }
                    loads++
                }
            },
            onCancel = { ending = null },
        )
    }
}

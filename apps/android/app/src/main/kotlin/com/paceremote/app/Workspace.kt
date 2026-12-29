package com.paceremote.app

import android.content.Context
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.paceremote.app.files.FilesModel
import com.paceremote.app.session.ExternalDisplay
import com.paceremote.app.session.SessionModel
import com.paceremote.app.terminal.KeptComputer
import com.paceremote.app.terminal.TerminalStore
import com.paceremote.app.terminal.TerminalTab
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import uniffi.pace_client.CardAct
import uniffi.pace_client.DeviceNow
import uniffi.pace_client.FleetRole
import uniffi.pace_client.FlowKind
import uniffi.pace_client.HostEntry
import uniffi.pace_client.OpenKind
import uniffi.pace_client.OpenSet
import uniffi.pace_client.Opened
import uniffi.pace_client.PanelKind
import uniffi.pace_client.SidebarList
import uniffi.pace_client.openWords
import uniffi.pace_client.sidebarList

/**
 * What the app has open: several computers' screens, terminals and files
 * in one set, as the desktop app has them in one strip of tabs.
 *
 * The Rust core keeps the set (`pace_client::open`): the order, which one
 * is in front, side by side or one at a time, the side panel, and where
 * keys go. This holds the live things by the ids the set gives them (a
 * session, a terminal's tab, a file list) and does what the set's rules
 * say: keys, the clipboard, sound and controllers follow the screen in
 * front, and a screen nothing shows decodes nothing.
 */
class Workspace(private val context: Context, val app: AppModel) {
    val words = openWords()
    private val set = OpenSet()

    /** Everything open here has closed: a computer's own window goes with it. */
    var onEmptied: (() -> Unit)? = null
    private var hadItems = false

    init {
        app.register(this)
    }

    /** The set as it stands, for drawing. */
    var view by mutableStateOf(set.view())
        private set

    /** The computer in front and what is open on it: the title row's strip. */
    var strip by mutableStateOf(set.strip())
        private set

    /** The fleet's computers as the sidebar lists them, each with how it stands: worked out again only when something it shows changed. */
    val computers: SidebarList by derivedStateOf {
        sidebarList(app.devices, standings(), app.groups.map { it.name }, tries = true)
    }

    /** The open things cover the pages. Off, they stay open behind the pages. */
    var shown by mutableStateOf(false)

    /** Which page shows while nothing open covers them. */
    var place by mutableStateOf(Place.HOME)

    /** The switcher's sheet is up. */
    var switching by mutableStateOf(false)

    /** Running Terminals is up, for these computers. */
    var keptFor by mutableStateOf<List<KeptComputer>?>(null)

    /** Rename was chosen for this terminal. */
    var renaming by mutableStateOf<ULong?>(null)

    /** The name being typed for it. */
    var renameText by mutableStateOf("")

    /** Why the last rename did not take. */
    var renameProblem by mutableStateOf<String?>(null)

    /** The terminals with Find open. */
    var finding by mutableStateOf(setOf<ULong>())
    private var restoredOpen = false

    /** Close and End Shell was chosen for this terminal: asked first. */
    var ending by mutableStateOf<ULong?>(null)
    val screens = mutableMapOf<ULong, SessionModel>()
    val terminals = mutableMapOf<ULong, TerminalTab>()
    val files = mutableMapOf<ULong, FilesModel>()

    /** The window has room for screens side by side and the side panel, and so shows the strip of tabs. */
    var room by mutableStateOf(false)
        private set

    // MARK: Opening

    /** Opens a computer's screen, or shows it when it is open; one whose session ended starts again. */
    fun open(host: HostEntry) {
        set.setGrid(false)
        started(set.open(OpenKind.SCREEN, host.name), host)
        present()
    }

    /** How every device stands, for the pages (`DeviceNow`): the last check, and what is open in this window. */
    fun standings(delays: Boolean = false): List<DeviceNow> {
        val open = view.items.map { it.computer }.toSet()
        val front = view.items.firstOrNull { it.front }?.computer?.takeIf { shown }
        val addresses = app.hosts.associate { it.name to it.address }
        return app.devices.map { device ->
            val name = device.name
            val check = addresses[name]?.let { app.checks[it] }
            val session = screenOf(name)
            DeviceNow(
                name = name,
                session = session?.now,
                open = name in open,
                front = name == front,
                check = check,
                checking = check == null && app.checking,
                waking = name in app.waking,
                terminalFirst = name in Settings.terminalFirst,
                // Out of sight it gets no picture, and its delay is an old one.
                delayMs = if (delays) session?.takeIf { it.isShown }?.delayMs else null,
            )
        }
    }

    /** The session with this computer's screen, while one is open here. */
    private fun screenOf(computer: String): SessionModel? =
        view.items.firstOrNull { it.kind == OpenKind.SCREEN && it.computer == computer }?.let { screens[it.id] }

    /** Does what a card, a row or one of its buttons says (`CardAct`). */
    fun act(act: CardAct, computer: String) {
        val host = app.hosts.firstOrNull { it.name == computer }
        when (act) {
            is CardAct.OpenScreen -> host?.let { open(it) }
            is CardAct.Show -> showComputer(computer)
            is CardAct.OpenTerminal -> showTerminal(computer, act.port)
            is CardAct.BrowseFiles -> openFiles(computer, act.port)
            is CardAct.Wake -> app.start(FlowKind.Wake(computer))
            is CardAct.Explain -> app.explaining = act.title to act.text
            is CardAct.Nothing -> {}
        }
    }

    /** Goes to a computer: what was last in front there comes back, alone. */
    fun showComputer(computer: String) {
        set.setGrid(false)
        if (set.showComputer(computer) != null) present()
    }

    /** Every open screen side by side, whatever was in front; pressed again, one at a time. */
    fun showSideBySide() {
        val screen = view.items.firstOrNull { it.front && it.kind == OpenKind.SCREEN }
            ?: view.items.firstOrNull { it.kind == OpenKind.SCREEN } ?: return
        if (shown && view.grid) {
            set.setGrid(false)
        } else {
            set.show(screen.id)
            set.setGrid(true)
        }
        present()
    }

    /** Whether this window has that computer's screen open, and live. */
    fun hasScreen(computer: String): Boolean {
        val id = set.find(OpenKind.SCREEN, computer) ?: return false
        return screens[id]?.let { !it.ended } ?: false
    }

    /** Opens a computer with this device as a second screen beside its own, for someone sitting at it. */
    fun openSecondScreen(host: HostEntry) {
        started(set.open(OpenKind.SCREEN, host.name), host, secondScreen = true)
        present()
    }

    /** Open All: these computers, side by side where there is room, else the first with the others behind it. */
    fun openAll(hosts: List<HostEntry>) {
        val opened = set.openAll(hosts.map { it.name })
        for ((one, host) in opened.zip(hosts)) started(one, host)
        present()
    }

    /** Opens a computer this device was let in to as a guest: a screen like any other, of a computer in no fleet of this device's. */
    fun openGuest(guest: GuestTicket) {
        // Not to be taken for a computer of the fleet with the same name.
        val shown = "${guest.computer} (Guest)"
        // Shown as the computer's own name; the Session Bar's Guest chip
        // says whose it is.
        val host = HostEntry(shown, guest.computer, "guest:${guest.computer}", false, "", "", emptyList(), FleetRole.STANDARD)
        set.name(shown, guest.computer)
        started(set.open(OpenKind.SCREEN, shown), host, guest)
        present()
    }

    private fun started(opened: Opened, host: HostEntry, guest: GuestTicket? = null, secondScreen: Boolean = false) {
        val device = app.device ?: return
        if (!opened.opened) {
            // Open, it is shown as it is. Over, it opens again as asked
            // now: a second screen, or the computer's own monitors.
            screens[opened.id]?.let {
                if (it.ended) {
                    it.useAsSecondScreen(secondScreen)
                    it.retry()
                }
            }
            return
        }
        val id = opened.id
        val model = SessionModel(context, device, host, app)
        model.guest = guest
        model.useAsSecondScreen(secondScreen)
        model.onTouched = { touched(id) }
        model.onEdgeSwipe = { step(it) }
        screens[id] = model
        model.start()
    }

    /** A terminal on `member`: the one open there, or a new one. */
    fun showTerminal(member: String, port: UShort) {
        restoreTerminals()
        val id = set.find(OpenKind.TERMINAL, member)
        if (id != null) {
            show(id)
            present()
        } else {
            openTerminal(member, port)
        }
    }

    /** A new terminal on `member`: a new shell, the kept shell `attach`, or a new shell in `dir`. */
    fun openTerminal(member: String, port: UShort, attach: String? = null, dir: String? = null) {
        val device = app.device ?: return
        restoreTerminals()
        if (attach != null) {
            terminals.entries.firstOrNull { it.value.member == member && it.value.kept == attach }?.let {
                show(it.key)
                present()
                return
            }
        }
        val tab = TerminalStore.open(context, device, member, port, attach, dir)
        terminals[set.open(OpenKind.TERMINAL, member).id] = tab
        present()
    }

    /** The terminal tabs open when the app last closed: back in the first window, behind the pages. */
    private fun restoreTerminals() {
        val device = app.device ?: return
        for (tab in TerminalStore.restore(context, device)) {
            terminals[set.openBehind(OpenKind.TERMINAL, tab.member).id] = tab
        }
    }

    /**
     * What was open when the app last closed comes back: its terminals,
     * and its file lists at the folders they showed. Once, for the first
     * window that has a device, without covering the page it opens on.
     */
    fun restoreOpen() {
        if (restoredOpen) return
        val device = app.device ?: return
        restoredOpen = true
        restoreTerminals()
        if (!filesRestored) {
            filesRestored = true
            val saved = runCatching { JSONArray(Prefs.of(context).getString(SAVED_FILES, "[]")) }.getOrDefault(JSONArray())
            // Only what this fleet still has.
            val known = device.hostEntries().map { it.name }.toSet()
            for (i in 0 until saved.length()) {
                val entry = saved.optJSONObject(i) ?: continue
                val member = entry.optString("member").ifEmpty { continue }
                if (member !in known) continue
                val opened = set.openBehind(OpenKind.FILES, member)
                if (!opened.opened) continue
                val model = FilesModel(context, device, member, entry.optInt("port", 0).toUShort(), app)
                val stack = entry.optJSONArray("stack")
                if (stack != null) model.stack = (0 until stack.length()).map { stack.getString(it) }
                files[opened.id] = model
            }
        }
        refresh()
    }

    /** Keeps the file lists open now, to come back at the next launch. */
    private fun saveFiles() {
        if (!restoredOpen) return
        val list = JSONArray()
        for (item in view.items) {
            if (item.kind != OpenKind.FILES) continue
            val model = files[item.id] ?: continue
            list.put(
                JSONObject()
                    .put("member", model.member)
                    .put("port", model.port.toInt())
                    .put("stack", JSONArray(model.stack)),
            )
        }
        Prefs.of(context).edit().putString(SAVED_FILES, list.toString()).apply()
    }

    /** Running Terminals for every computer this device can reach by SSH. */
    fun keptEverywhere() {
        val all = app.hosts.filter { app.shell(it).second == null }.map { KeptComputer(it.name, app.shell(it).first) }
        if (all.isNotEmpty()) keptFor = all
    }

    /** Running Terminals for one computer. */
    fun kept(on: String) {
        val port = app.hosts.firstOrNull { it.name == on }?.let { app.shell(it).first } ?: 0.toUShort()
        keptFor = listOf(KeptComputer(on, port))
    }

    /** Rename on a terminal's menu: asks for the name. */
    fun startRename(id: ULong) {
        val tab = terminals[id] ?: return
        if (tab.kept == null) return
        renameText = tab.givenName ?: ""
        renameProblem = null
        renaming = id
    }

    /** Calls the terminal's shell by the name typed. */
    fun finishRename() {
        val id = renaming ?: return
        val tab = terminals[id] ?: return
        val name = renameText
        renaming = null
        app.scope.launch {
            renameProblem = tab.rename(name)
            refresh()
        }
    }

    fun openFiles(member: String, port: UShort) {
        val device = app.device ?: return
        val opened = set.open(OpenKind.FILES, member)
        if (opened.opened) files[opened.id] = FilesModel(context, device, member, port, app)
        present()
    }

    private fun present() {
        // Shown first: what is in front, and what decodes, follows it.
        shown = set.view().items.isNotEmpty()
        refresh()
        // Opened straight from a shortcut or the widget, the fleet's page
        // never asked the computers anything: ask now, so a terminal or
        // files opened beside the screen know the SSH port.
        if (shown && app.checks.isEmpty()) app.checkHosts()
    }

    // MARK: Changing What Shows

    fun show(id: ULong) {
        set.show(id)
        refresh()
    }

    fun showAlone(id: ULong) {
        set.showAlone(id)
        refresh()
    }

    /** The open thing after this one (1) or before it (-1). */
    fun step(by: Int) {
        set.step(by)
        refresh()
    }

    /** A finger came down on this screen: among several side by side it has the keys now. */
    private fun touched(id: ULong) {
        if (view.front != id) show(id)
    }

    fun toggleGrid() {
        set.setGrid(!view.grid)
        refresh()
    }

    fun setPanel(panel: PanelKind?) {
        set.setPanel(panel)
        refresh()
    }

    /**
     * Full screen for the screen in front, on a window with room: the
     * strip, the side panel and the system's bars go. Going in says how to
     * come back, once on this device, and offers a screen this size once
     * for each computer.
     */
    fun setFullScreen(on: Boolean) {
        set.setFullScreen(on)
        refresh()
        if (!on || !view.fullScreen) return
        val model = view.keysTo?.let { screens[it] } ?: return
        // The first time an app hides the system's bars, Android puts its
        // own word about it at the top, over the window: what is said
        // here waits until that is answered, or it would be hidden there.
        app.scope.launch {
            kotlinx.coroutines.delay(600)
            var waited = 0
            while (!focused && waited < 60_000) {
                kotlinx.coroutines.delay(250)
                waited += 250
            }
            if (!view.fullScreen) return@launch
            val prefs = Prefs.of(context)
            val hint = if (prefs.getBoolean("fullScreen.hintSaid", false)) null else words.fullScreenHint
            prefs.edit().putBoolean("fullScreen.hintSaid", true).apply()
            model.wentFullScreen(hint) { view.fullScreen }
        }
    }

    /** Whether the window has room for screens side by side and the side panel: said by the view that lays it out. */
    fun roomChanged(room: Boolean) {
        if (room == this.room) return
        this.room = room
        set.setRoom(room)
        refresh()
    }

    /**
     * Closes one: a screen disconnects, a terminal's shell keeps running
     * unless `endShell`, a file list lets go of its connection.
     */
    fun close(id: ULong, endShell: Boolean = false) {
        screens.remove(id)?.let {
            val (ended, said) = it.endedHow
            it.leave()
            it.dispose()
            // A guest's visit is over: the page says why, with Join Again
            // while the invite still works; on a device with a fleet of its
            // own, a notice.
            it.guest?.let { guest ->
                if (app.setup != null) {
                    app.visitEnded = uniffi.pace_client.guestVisitEnded(guest.link, guest.computer, ended, said) to guest.link
                } else {
                    app.notices.show(uniffi.pace_client.guestVisitNotice(guest.link, guest.computer, ended, said))
                }
            }
        }
        terminals.remove(id)?.let { tab ->
            val session = tab.session
            TerminalStore.close(context, tab)
            if (endShell && session != null) app.scope.launch(Dispatchers.IO) { runCatching { session.endShell() } }
        }
        files.remove(id)?.close()
        set.close(id)
        refresh()
        app.reload()
    }

    /** A kept shell was ended from Running Terminals: its tab here goes. */
    fun forget(tab: TerminalTab) {
        val id = terminals.entries.firstOrNull { it.value === tab }?.key ?: return
        terminals.remove(id)
        set.close(id)
        refresh()
    }

    /** Closes this computer's screen, when it is open here. */
    fun closeScreen(computer: String) {
        set.find(OpenKind.SCREEN, computer)?.let { close(it) }
    }

    /** Closes everything: the window showing it is going away. */
    fun closeAll() {
        for (item in view.items) close(item.id)
    }

    /**
     * This computer's screen in a window of its own, beside this one or
     * on another display: it leaves any window showing it first, since a
     * device has one session with a computer.
     */
    fun openInNewWindow(from: Context, computer: String) {
        app.closeScreenEverywhere(computer)
        ComputerActivity.open(from, computer)
    }

    /**
     * The session keys and controllers go to now: the screen in front of
     * this window, while it is the window last touched and nothing is open
     * over it.
     */
    val inputScreen: SessionModel?
        get() {
            if (!shown || switching || keptFor != null || ending != null) return null
            if (app.frontWindow != null && app.frontWindow !== this) return null
            if (app.sheet != null) return null
            if (view.items.firstOrNull { it.front }?.kind != OpenKind.SCREEN) return null
            return view.keysTo?.let { screens[it] }
        }

    /** A key for the window's session; with a side panel, its terminal may have the keys instead. */
    fun key(event: android.view.KeyEvent): Boolean =
        inputScreen?.key(event, typing = view.panel == null) == true

    fun generic(event: android.view.MotionEvent): Boolean = inputScreen?.generic(event) == true

    /** The window's focus came or went: away, controllers are at rest on the host. */
    fun focusChanged(has: Boolean) {
        focused = has
        for (model in screens.values) model.controllers.setActive(has)
    }

    /** Whether this window has the focus: not while a system dialog is over it. */
    private var focused = true

    /** The computer whose screen is in front, when a screen is. */
    val frontComputer: String? get() = view.items.firstOrNull { it.front && it.kind == OpenKind.SCREEN }?.computer

    // MARK: The Side Panel

    /** The terminal the side panel shows for `computer`. */
    fun panelTerminal(computer: String): TerminalTab? = set.find(OpenKind.TERMINAL, computer)?.let { terminals[it] }

    /** The file list the side panel shows for `computer`. */
    fun panelFiles(computer: String): FilesModel? = set.find(OpenKind.FILES, computer)?.let { files[it] }

    /**
     * The side panel shows a terminal or the files of the computer in
     * front: opened behind its screen when none is open there yet, and
     * then a tab of its own in the strip too.
     */
    private fun fillPanel() {
        val panel = view.panel ?: return
        val computer = frontComputer ?: return
        val device = app.device ?: return
        val host = app.hosts.firstOrNull { it.name == computer } ?: return
        val port = app.shell(host).first
        when (panel) {
            PanelKind.TERMINAL -> {
                if (set.find(OpenKind.TERMINAL, computer) != null) return
                restoreTerminals()
                if (set.find(OpenKind.TERMINAL, computer) == null) {
                    val tab = TerminalStore.open(context, device, computer, port, null, null)
                    terminals[set.openBehind(OpenKind.TERMINAL, computer).id] = tab
                }
            }
            PanelKind.FILES -> {
                if (set.find(OpenKind.FILES, computer) != null) return
                files[set.openBehind(OpenKind.FILES, computer).id] = FilesModel(context, device, computer, port, app)
            }
        }
        view = set.view()
        strip = set.strip()
    }

    // MARK: The Rules

    /** Reads the set again and has every open thing follow it. */
    fun refresh() {
        // Tabs read as the name the person gave each computer.
        for (host in app.hosts) set.name(host.name, host.label)
        // A shell a person named is called that on its tab.
        for (item in set.view().items) {
            if (item.kind != OpenKind.TERMINAL) continue
            val given = terminals[item.id]?.givenName ?: continue
            set.retitle(item.id, given)
        }
        view = set.view()
        strip = set.strip()
        fillPanel()
        saveFiles()
        for (item in view.items) {
            if (item.kind == OpenKind.TERMINAL) terminals[item.id]?.let { if (it.title != item.title) it.title = item.title }
        }
        // Among several windows, the one last touched has the keys.
        val frontWindow = app.frontWindow == null || app.frontWindow === this
        // The screen in front goes to a display plugged into the device,
        // unless they are side by side. It stays there while this device
        // looks at the Fleet page.
        val target = if (frontWindow && ExternalDisplay.connected && ExternalDisplay.wanted && !view.grid) {
            view.keysTo?.let { screens[it] }
        } else {
            null
        }
        for (model in screens.values) if (model !== target && model.projected) model.project(false)
        if (target != null && !target.projected) target.project(true)
        for ((id, model) in screens) {
            model.isShown = model.projected || (shown && (view.grid || view.front == id))
            model.isFront = shown && frontWindow && view.keysTo == id
            // A phone, where one thing shows at a time: a swipe in from an
            // edge goes to the next.
            model.edgeSwipes = !room && view.items.size > 1
        }
        if (view.items.isEmpty()) {
            shown = false
            // Only what had something open empties: a new window starts
            // with nothing, and is told to follow before it opens anything.
            if (hadItems) {
                hadItems = false
                onEmptied?.invoke()
            }
        } else {
            hadItems = true
        }
    }

    /** Home, over what is open. */
    fun goHome() {
        place = Place.HOME
        showOver(false)
    }

    /** The pages came back over what is open, or what is open came back over them. */
    fun showOver(on: Boolean) {
        shown = on && view.items.isNotEmpty()
        refresh()
    }
}

private const val SAVED_FILES = "files.tabs"

/** The file lists come back once, in the first window. */
private var filesRestored = false

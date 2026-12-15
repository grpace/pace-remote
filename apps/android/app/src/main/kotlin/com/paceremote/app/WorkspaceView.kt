package com.paceremote.app

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.offset
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.paceremote.app.files.FilesScreen
import com.paceremote.app.session.ExternalDisplay
import com.paceremote.app.session.Phase
import com.paceremote.app.session.SessionModel
import com.paceremote.app.session.SessionScreen
import com.paceremote.app.session.icon
import com.paceremote.app.terminal.KeptShellsSheet
import com.paceremote.app.terminal.TerminalPane
import uniffi.pace_client.EndKind
import uniffi.pace_client.HostEntry
import uniffi.pace_client.LampKind
import uniffi.pace_client.OpenItem
import uniffi.pace_client.OpenKind
import uniffi.pace_client.PanelKind
import uniffi.pace_client.TerminalPhase
import kotlin.math.ceil

/**
 * What is open, over the pages: the strip of tabs where there is room or a
 * terminal or files are in front, then the one in front, every screen side
 * by side, or a screen with its side panel.
 *
 * A phone shows one thing at a time. A computer's screen there is the
 * whole screen, with the Session Bar folded over it; its switcher and a
 * swipe in from an edge reach the others. A tablet keeps the strip, as
 * the desktop app does.
 */
@Composable
fun WorkspaceView(workspace: Workspace, app: AppModel, immersive: (Boolean) -> Unit) {
    val kit = Kit.colors
    val view = workspace.view
    val front = view.items.firstOrNull { it.front }
    // Back goes to the pages; everything stays open behind them. A screen's
    // picture is its own surface and cannot follow the gesture, so only a
    // terminal or the files draw back with the finger.
    val back = predictiveBack(true) { workspace.showOver(false) }
    val followsBack = !view.grid && front != null && front.kind != OpenKind.SCREEN
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // Room for two pictures, or a picture and a panel, each wide
        // enough to use: a tablet or a foldable opened out, never a
        // foldable stood up like a laptop, whose screen in front takes the
        // half above the crease (`workspace_room`).
        val room = uniffi.pace_client.workspaceRoom(maxWidth.value.toDouble(), maxHeight.value.toDouble(), com.paceremote.app.Posture.fold)
        // A screen in front has the whole display on a phone, and on a
        // tablet in full screen.
        val strip = (room && !view.fullScreen) || front?.kind != OpenKind.SCREEN
        LaunchedEffect(room) { workspace.roomChanged(room) }
        // A screen alone has the whole display: the system's bars go.
        LaunchedEffect(strip) { immersive(!strip) }
        Column(
            Modifier
                .fillMaxSize()
                // Under the status bar it is the strip's own ground, so
                // the bar's clock and lamps stay readable.
                .background(if (!strip && front?.kind == OpenKind.SCREEN) Kit.pictureGround else kit.background)
                // The strip keeps clear of the status bar and a cutout; what
                // is under it keeps clear of the keyboard or the system's
                // bar itself.
                .then(
                    if (strip) {
                        Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                    } else {
                        Modifier
                    },
                ),
        ) {
            if (strip) {
                OpenStrip(workspace, app)
                Divider()
            }
            val width = this@BoxWithConstraints.maxWidth
            Box(
                Modifier
                    .fillMaxSize()
                    .then(if (followsBack) Modifier.backGesture(back) else Modifier)
                    .background(if (front?.kind == OpenKind.SCREEN) Kit.pictureGround else kit.background),
            ) {
                when {
                    view.grid -> ScreenGrid(workspace, app)
                    front == null -> {}
                    front.kind == OpenKind.SCREEN -> workspace.screens[front.id]?.let { model ->
                        Row(Modifier.fillMaxSize()) {
                            Box(Modifier.weight(1f)) {
                                key(front.id) { SessionScreen(model, workspace, app, front.id, framed = strip) }
                            }
                            view.panel?.let { panel ->
                                Box(
                                    Modifier
                                        .width(Kit.border1)
                                        .fillMaxHeight()
                                        .background(kit.border),
                                )
                                Box(
                                    Modifier
                                        .width((width * 0.36f).coerceIn(320.dp, 440.dp))
                                        .fillMaxHeight()
                                        .background(kit.background),
                                ) {
                                    SidePanel(workspace, front.computer, panel)
                                }
                            }
                        }
                    }
                    front.kind == OpenKind.TERMINAL -> workspace.terminals[front.id]?.let { tab ->
                        key(tab) {
                            TerminalPane(
                                tab,
                                finding = front.id in workspace.finding,
                                onFindClosed = { workspace.finding = workspace.finding - front.id },
                                close = { workspace.close(front.id) },
                                hostOS = app.hosts.firstOrNull { it.name == tab.member }?.os ?: "linux",
                            )
                        }
                    }
                    front.kind == OpenKind.FILES -> workspace.files[front.id]?.let { model ->
                        key(front.id) {
                            FilesScreen(model, terminal = { path -> workspace.openTerminal(model.member, model.port, dir = path) }) {
                                workspace.close(front.id)
                            }
                        }
                    }
                }
            }
        }
        // What the app says (a guest asking to come in, a visit that ended)
        // reaches a person in a session too, not only on the Fleet page.
        NoticeStack(
            app.notices,
            fromTop = true,
            modifier = Modifier
                .align(Alignment.TopCenter)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .padding(horizontal = Kit.pageSide, vertical = Kit.s8),
            perform = { app.start(it.flow) },
        )
    }
    if (workspace.switching) SwitcherSheet(workspace, app)
    // A shell named here or on another device: its tab says so.
    val names = workspace.terminals.values.map { it.givenName }
    // And a file list that moved to another folder is remembered there.
    val folders = workspace.files.values.map { it.stack }
    LaunchedEffect(names, folders) { workspace.refresh() }
    workspace.keptFor?.let { computers ->
        app.device?.let { device ->
            KeptShellsSheet(
                device, app, computers,
                attach = { computer, name ->
                    workspace.keptFor = null
                    workspace.openTerminal(computer.member, computer.port, attach = name)
                },
                ended = { computer, name ->
                    workspace.terminals.values.firstOrNull { it.member == computer.member && it.kept == name }?.let { workspace.forget(it) }
                },
                onClose = { workspace.keptFor = null },
            )
        }
    }
    val renaming = uniffi.pace_client.terminalWords("")
    if (workspace.renaming != null) {
        KitSheet(
            title = renaming.renameShell, leave = "Cancel", onLeave = { workspace.renaming = null },
            footer = { KitButton(renaming.renameButton, { workspace.finishRename() }, kind = ButtonKind.PRIMARY, fill = true) },
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
                KitText(renaming.renameHint, Type.small, color = Kit.colors.muted)
                Field(renaming.name, workspace.renameText, { workspace.renameText = it })
            }
        }
    }
    workspace.renameProblem?.let { why ->
        Message(renaming.renameFailed, why) { workspace.renameProblem = null }
    }
    workspace.ending?.let { id ->
        val tab = workspace.terminals[id]
        Confirm(
            "End the Terminal on ${tab?.member ?: ""}?",
            "Whatever runs in it stops. Closing the tab instead leaves it running there.", "End Terminal",
            onConfirm = {
                workspace.close(id, endShell = true)
                workspace.ending = null
            },
            onCancel = { workspace.ending = null },
        )
    }
}

/**
 * The strip (brand/README.md, "Tabs"): one row for everything open. Each
 * tab is its icon, the computer's name and a lamp; the one in front has
 * its close button. Fleet at its left brings the pages back and leaves
 * everything open; + opens another; at its right, how screens show, the
 * side panel, and the front tab's own menu.
 */
@Composable
private fun OpenStrip(workspace: Workspace, app: AppModel) {
    val view = workspace.view
    val front = view.items.firstOrNull { it.front }
    val context = LocalContext.current
    Row(
        Modifier
            .fillMaxWidth()
            .height(Kit.control + Kit.s8)
            .background(Kit.colors.background)
            .padding(horizontal = Kit.s8),
        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(Icon.FLEET, workspace.words.showFleet, { workspace.showOver(false) })
        // The tab in front is brought into view.
        val tabs = rememberLazyListState()
        LaunchedEffect(view.front, view.items.size) {
            val at = view.items.indexOfFirst { it.front }
            if (at >= 0) tabs.animateScrollToItem(at)
        }
        // What the scroll cuts (brand/README.md, "Tab Strip"): a fade on
        // each cut edge, and All Tabs while any is out of sight. The tabs
        // keep one width (the row's room), so what fits never changes with
        // where New is: while they all fit, New sits right after the last
        // inside it; once they don't, at its end, beside All Tabs.
        val cutStart = tabs.canScrollBackward
        val cutEnd = tabs.canScrollForward
        val density = LocalDensity.current
        val newRoom = with(density) { (Kit.control + Kit.s4).roundToPx() }
        val info = tabs.layoutInfo
        val last = info.visibleItemsInfo.lastOrNull()
        val end = (last?.let { it.offset + it.size } ?: 0) + with(density) { Kit.s4.roundToPx() }
        val fits = !cutStart && !cutEnd && info.visibleItemsInfo.size == info.totalItemsCount &&
            end + newRoom <= info.viewportEndOffset
        val ground = Kit.colors.background
        Box(Modifier.weight(1f)) {
            LazyRow(
                state = tabs,
                contentPadding = PaddingValues(horizontal = Kit.s4),
                horizontalArrangement = Arrangement.spacedBy(Kit.s4),
            ) {
                // A tab opened fades in at its place as the others make room; one
                // closed goes, and they close up (brand/README.md, "Motion").
                items(view.items, key = { it.id.toLong() }) { item ->
                    Box(
                        Modifier.animateItem(
                            fadeInSpec = Kit.motion(MotionKind.ENTER),
                            placementSpec = Kit.motion(MotionKind.MOVE),
                            fadeOutSpec = null,
                        ),
                    ) { ItemChip(workspace, item) }
                }
            }
            if (cutStart) {
                Box(
                    Modifier
                        .align(Alignment.CenterStart)
                        .width(24.dp)
                        .height(Kit.control)
                        .background(Brush.horizontalGradient(listOf(ground, ground.copy(alpha = 0f)))),
                )
            }
            if (cutEnd) {
                Box(
                    Modifier
                        .align(Alignment.CenterEnd)
                        .width(24.dp)
                        .height(Kit.control)
                        .background(Brush.horizontalGradient(listOf(ground.copy(alpha = 0f), ground))),
                )
            }
            if (fits) {
                Box(Modifier.align(Alignment.CenterStart).offset { IntOffset(end, 0) }) { NewMenu(workspace, app) }
            }
        }
        if (!fits) NewMenu(workspace, app)
        // All Tabs only while one is out of sight.
        if (cutStart || cutEnd || info.visibleItemsInfo.size < info.totalItemsCount) {
            MoreButton(
                "All Tabs",
                {
                    view.items.map { item ->
                        // Its title, with what it is unless the title says it.
                        val name = if (" · " in item.title) item.title else "${item.title} · ${item.what}"
                        MenuRow(name, checked = if (item.front) true else null) { workspace.show(item.id) }
                    }
                },
                icon = Icon.CHEVRON_DOWN,
            )
        }
        if (view.canGrid) IconButton(Icon.GRID, view.gridLabel, { workspace.toggleGrid() }, on = view.grid)
        if (view.canPanel) {
            IconButton(
                Icon.WINDOW, view.panelLabel,
                { workspace.setPanel(if (view.panel == null) PanelKind.TERMINAL else null) }, on = view.panel != null,
            )
        }
        if (view.canFullScreen) IconButton(Icon.FULL_SCREEN, view.fullScreenLabel, { workspace.setFullScreen(true) })
        if (ExternalDisplay.connected && view.keysTo != null && !view.grid) {
            IconButton(
                Icon.TV, if (ExternalDisplay.wanted) workspace.words.externalOff else workspace.words.externalOn,
                { ExternalDisplay.toggle(context) }, on = ExternalDisplay.wanted,
            )
        }
        if (front != null) {
            MoreButton("More for This Tab: ${front.title}, ${front.what}", { chipMenu(workspace, front, context) }, icon = Icon.MORE)
        }
    }
}

/** What a tab's menu offers, by what it is. */
private fun chipMenu(workspace: Workspace, item: OpenItem, context: Context): List<MenuRow> = when (item.kind) {
    OpenKind.SCREEN -> listOfNotNull(
        if (ComputerActivity.available(context)) {
            MenuRow(workspace.words.newWindow, Icon.WINDOW) { workspace.openInNewWindow(context, item.computer) }
        } else {
            null
        },
        if (workspace.room) {
            MenuRow(workspace.words.fullScreen, Icon.FULL_SCREEN) {
                workspace.show(item.id)
                workspace.setFullScreen(true)
            }
        } else {
            null
        },
        if (workspace.view.canGrid) {
            MenuRow(if (workspace.view.grid) workspace.words.showAlone else workspace.view.gridLabel, Icon.GRID) {
                if (workspace.view.grid) workspace.showAlone(item.id) else workspace.toggleGrid()
            }
        } else {
            null
        },
        MenuRow("Disconnect", Icon.LEAVE, danger = true) { workspace.close(item.id) },
    )
    OpenKind.TERMINAL -> listOf(
        MenuRow("Find", Icon.SEARCH) { workspace.finding = workspace.finding + item.id },
        MenuRow(uniffi.pace_client.terminalWords("").rename, Icon.PENCIL, enabled = workspace.terminals[item.id]?.kept != null) { workspace.startRename(item.id) },
        MenuRow(uniffi.pace_client.runningWords(item.shown).row, Icon.LIST) { workspace.kept(item.computer) },
        MenuRow(uniffi.pace_client.runningWords(null).everywhere, Icon.LIST) { workspace.keptEverywhere() },
        MenuRow("Files on ${item.shown}", Icon.FOLDER) {
            workspace.openFiles(item.computer, workspace.terminals[item.id]?.sshPort ?: 0.toUShort())
        },
        MenuRow("Close Tab", Icon.CLOSE, divided = true) { workspace.close(item.id) },
        MenuRow("Close and End Terminal", Icon.TRASH, danger = true) { workspace.ending = item.id },
    )
    OpenKind.FILES -> listOf(
        MenuRow("Terminal on ${item.shown}", Icon.TERMINAL) {
            workspace.showTerminal(item.computer, workspace.files[item.id]?.port ?: 0.toUShort())
        },
        MenuRow("Close Tab", Icon.CLOSE) { workspace.close(item.id) },
    )
}

/** + after the last tab: a screen, a terminal or the files of any computer, and Running Terminals. */
@Composable
private fun NewMenu(workspace: Workspace, app: AppModel) {
    MoreButton("Open Another", {
        val hosts = app.hosts.sortedBy { app.rank(it) }
        val rows = mutableListOf<MenuRow>()
        rows += MenuRow("Screen", note = true)
        for (host in hosts) rows += MenuRow(host.label, host.icon, hint = app.status(host).second) { workspace.open(host) }
        rows += MenuRow("Terminal", note = true, divided = true)
        for (host in hosts) {
            val (port, why) = app.shell(host)
            rows += MenuRow(host.label, Icon.TERMINAL, enabled = why == null, why = why ?: "") { workspace.openTerminal(host.name, port) }
        }
        rows += MenuRow("Files", note = true, divided = true)
        for (host in hosts) {
            val (port, why) = app.shell(host)
            rows += MenuRow(host.label, Icon.FOLDER, enabled = why == null, why = why ?: "") { workspace.openFiles(host.name, port) }
        }
        if (hosts.any { app.shell(it).second == null }) {
            rows += MenuRow(uniffi.pace_client.runningWords(null).row, Icon.LIST, divided = true) { workspace.keptEverywhere() }
        }
        rows
    }, icon = Icon.PLUS)
}

/**
 * A tab: its icon, the computer's name and how it is doing (a lamp, or the
 * spinner while it connects), and its close button on the one in front.
 */
@Composable
private fun ItemChip(workspace: Workspace, item: OpenItem) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusControl)
    val color = if (item.front) kit.accentText else kit.muted
    val haptic = LocalView.current
    Row(
        Modifier
            .clip(shape)
            .background(if (item.front) kit.surface else Color.Transparent)
            .semantics { selected = item.front },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier
                .defaultMinSize(minHeight = Kit.control)
                .clickable {
                    if (!item.front) Haptics.selection(haptic)
                    workspace.show(item.id)
                }
                .padding(start = Kit.s8, end = if (item.front) 0.dp else Kit.s4)
                .semantics { contentDescription = "${item.title}, ${item.what}" },
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitIcon(item.kind.icon, size = Kit.icon, color = color)
            KitText(item.title, Type.label, color = color, maxLines = 1)
            if (item.kind == OpenKind.SCREEN) workspace.screens[item.id]?.let { com.paceremote.app.session.AddedChip(it) }
            Box(Modifier.size(Kit.icon), contentAlignment = Alignment.Center) { ItemLamp(workspace, item) }
        }
        if (item.front) {
            Box(
                Modifier
                    .size(Kit.control)
                    .clickable { workspace.close(item.id) }
                    .semantics { contentDescription = item.close },
                contentAlignment = Alignment.Center,
            ) {
                KitIcon(Icon.CLOSE, size = 12.dp, color = kit.muted)
            }
        }
    }
}

/**
 * How an open thing is doing: green while live, the spinner while it
 * connects or comes back, red once it ended by a failure, graphite when it
 * simply ended.
 */
@Composable
fun ItemLamp(workspace: Workspace, item: OpenItem) {
    when (item.kind) {
        OpenKind.SCREEN -> workspace.screens[item.id]?.let { ScreenLamp(it) }
        OpenKind.TERMINAL -> workspace.terminals[item.id]?.let { tab ->
            when (tab.status.phase) {
                TerminalPhase.CONNECTING, TerminalPhase.RECONNECTING -> Spinner(12.dp)
                TerminalPhase.LIVE -> Lamp(LampKind.LIVE)
                TerminalPhase.ENDED -> Lamp(if (tab.status.failed) LampKind.FAILED else LampKind.IDLE)
            }
        }
        OpenKind.FILES -> workspace.files[item.id]?.let { model ->
            when {
                model.homeProblem != null -> Lamp(LampKind.FAILED)
                model.home == null -> Spinner(12.dp)
                else -> Lamp(LampKind.LIVE)
            }
        }
    }
}

@Composable
private fun ScreenLamp(model: SessionModel) {
    when (val phase = model.phase) {
        is Phase.Connecting, is Phase.Reconnecting -> Spinner(12.dp)
        is Phase.Connected -> Lamp(if (model.noPicture == null && model.quiet == null) LampKind.LIVE else LampKind.WARNING)
        is Phase.Ended -> Lamp(if (phase.kind is EndKind.Closed) LampKind.IDLE else LampKind.FAILED)
    }
}

/**
 * The switcher: everything open, each with what it is and how it is doing,
 * to show or close; then the fleet's other computers, to open beside
 * them; and the way back to the pages. On a phone this is how the other
 * open things are reached from a computer's screen, with a swipe in from
 * an edge.
 */
@Composable
fun SwitcherSheet(workspace: Workspace, app: AppModel) {
    val kit = Kit.colors
    val view = workspace.view
    val close = { workspace.switching = false }
    val openNow = view.items.filter { it.kind == OpenKind.SCREEN }.map { it.computer }.toSet()
    val others = app.hosts.filter { it.name !in openNow }.sortedBy { app.rank(it) }
    KitSheet(title = workspace.words.open, leave = null, onLeave = close, action = "Done", onAction = close) {
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s24)) {
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                for (item in view.items) {
                    val shape = Kit.continuous(Kit.radiusCard)
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .background(kit.surface, shape)
                            .border(if (item.front) 2.dp else Kit.border1, if (item.front) kit.borderStrong else kit.border, shape)
                            .padding(start = Kit.cardPadding, end = Kit.s4, top = Kit.s8, bottom = Kit.s8),
                        horizontalArrangement = Arrangement.spacedBy(Kit.s12),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Row(
                            Modifier
                                .weight(1f)
                                .clickable {
                                    workspace.show(item.id)
                                    close()
                                }
                                .semantics {
                                    contentDescription = "${item.title}, ${item.what}"
                                    selected = item.front
                                },
                            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            DeviceGlyph(item.kind.icon)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                                KitText(item.title, Type.heading, maxLines = 1)
                                KitText(item.what, Type.small, color = kit.muted)
                            }
                            ItemLamp(workspace, item)
                        }
                        IconButton(Icon.CLOSE, item.close, {
                            workspace.close(item.id)
                            if (workspace.view.items.isEmpty()) close()
                        })
                    }
                }
                if (!workspace.room && view.items.size > 1) {
                    KitText(workspace.words.swipeHint, Type.small, Modifier.padding(top = Kit.s4), color = kit.muted)
                }
            }
            if (others.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                    Heading(workspace.words.openAnother)
                    for (host in others) Another(workspace, app, host, close)
                }
            }
            KitButton(workspace.words.showFleet, {
                close()
                workspace.showOver(false)
            }, fill = true)
        }
    }
}

@Composable
private fun Another(workspace: Workspace, app: AppModel, host: HostEntry, close: () -> Unit) {
    val (lamp, word) = app.status(host)
    CardButton({
        close()
        workspace.open(host)
    }) {
        DeviceGlyph(host.icon)
        Spacer(Modifier.width(Kit.s12))
        KitText(host.label, Type.heading, Modifier.weight(1f), maxLines = 1)
        Spacer(Modifier.width(Kit.s8))
        Status(lamp, word, among = AppModel.statusWords)
    }
}

/**
 * Every open screen side by side (brand/README.md, "Tabs"): each tile
 * under its lamp and name, the one last touched outlined, which is where
 * keys, the clipboard, sound and controllers go. A touch acts on the
 * picture it lands on.
 */
@Composable
private fun ScreenGrid(workspace: Workspace, app: AppModel) {
    val items = workspace.view.items.filter { it.kind == OpenKind.SCREEN }
    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .background(Kit.colors.background)
            .padding(Kit.s8),
    ) {
        val columns = gridColumns(items.size, maxWidth, maxHeight)
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
            for (row in items.chunked(columns)) {
                Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(Kit.s8)) {
                    for (item in row) {
                        Box(Modifier.weight(1f)) {
                            workspace.screens[item.id]?.let { key(item.id) { ScreenTile(workspace, app, item, it) } }
                        }
                    }
                }
            }
        }
    }
}

/** The number of columns that leaves a desktop's picture largest. */
private fun gridColumns(count: Int, width: Dp, height: Dp): Int {
    var best = 1
    var bestScale = 0f
    for (columns in 1..maxOf(count, 1)) {
        val rows = ceil(count / columns.toFloat()).toInt()
        val scale = minOf(width.value / columns / 16f, (height.value / rows - Kit.control.value) / 10f)
        if (scale > bestScale) {
            bestScale = scale
            best = columns
        }
    }
    return best
}

@Composable
private fun ScreenTile(workspace: Workspace, app: AppModel, item: OpenItem, model: SessionModel) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusCard)
    Column(
        Modifier
            .fillMaxSize()
            .clip(shape)
            .border(if (item.front) 2.dp else Kit.border1, if (item.front) kit.accent else kit.border, shape)
            .semantics { contentDescription = "${model.shownName}${if (item.front) ", has the keys" else ""}" },
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(Kit.control)
                .background(kit.surface)
                .clickable { workspace.show(item.id) }
                .padding(start = Kit.s12),
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ScreenLamp(model)
            KitText(model.shownName, Type.label, maxLines = 1)
            if (model.heard) model.delayMs?.let { ChangingText("$it ms", "000 ms", Type.code, color = kit.muted) }
            Spacer(Modifier.weight(1f))
            if (model.live) {
                IconButton(Icon.KEYBOARD, if (model.keyboardUp) "Hide Keyboard" else "Show Keyboard", {
                    workspace.show(item.id)
                    model.setKeyboard(!model.keyboardUp)
                }, on = model.keyboardUp)
            }
            IconButton(Icon.TABS, workspace.words.showAlone, { workspace.showAlone(item.id) })
            IconButton(Icon.CLOSE, item.close, { workspace.close(item.id) })
        }
        SessionScreen(model, workspace, app, item.id, tile = true)
    }
}

/**
 * The side panel: the terminal or the files of the computer whose screen
 * is beside it. Each is the same tab the strip has for it.
 */
@Composable
private fun SidePanel(workspace: Workspace, computer: String, kind: PanelKind) {
    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(Kit.control + Kit.s8)
                .padding(horizontal = Kit.s8),
            horizontalArrangement = Arrangement.spacedBy(Kit.s4),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PanelChoice(workspace, kind, PanelKind.TERMINAL, workspace.words.panelTerminal, Icon.TERMINAL)
            PanelChoice(workspace, kind, PanelKind.FILES, workspace.words.panelFiles, Icon.FOLDER)
            Spacer(Modifier.weight(1f))
            IconButton(Icon.CLOSE, "Hide the Side Panel", { workspace.setPanel(null) })
        }
        Divider()
        when (kind) {
            PanelKind.TERMINAL -> workspace.panelTerminal(computer)?.let { tab -> key(tab) { TerminalPane(tab, focus = false, close = { workspace.setPanel(null) }) } }
            PanelKind.FILES -> workspace.panelFiles(computer)?.let { model ->
                key(model) {
                    FilesScreen(model, terminal = { path -> workspace.openTerminal(model.member, model.port, dir = path) }) {
                        workspace.setPanel(null)
                    }
                }
            }
        }
    }
}

@Composable
private fun PanelChoice(workspace: Workspace, now: PanelKind, panel: PanelKind, name: String, icon: Icon) {
    val kit = Kit.colors
    val on = now == panel
    val shape = Kit.continuous(Kit.radiusControl)
    val color = if (on) kit.accentText else kit.muted
    Row(
        Modifier
            .defaultMinSize(minHeight = Kit.control)
            .clip(shape)
            .background(if (on) kit.surface else Color.Transparent)
            .clickable { workspace.setPanel(panel) }
            .padding(horizontal = Kit.s12)
            .semantics { selected = on },
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KitIcon(icon, size = Kit.icon, color = color)
        KitText(name, Type.label, color = color)
    }
}

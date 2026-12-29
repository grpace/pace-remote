package com.paceremote.app

import android.content.Context
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.VectorConverter
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.rememberTextMeasurer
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
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.roundToInt
import uniffi.pace_client.EndKind
import uniffi.pace_client.LampKind
import uniffi.pace_client.OpenItem
import uniffi.pace_client.OpenKind
import uniffi.pace_client.PanelKind
import uniffi.pace_client.SessionNow
import uniffi.pace_client.SidebarRow
import uniffi.pace_client.Strip
import uniffi.pace_client.StripTab
import uniffi.pace_client.TerminalPhase

/**
 * What is open, in the pages' place: the strip where there is room or a
 * terminal or files are in front, then the one in front, every screen side
 * by side, or a screen with its side panel.
 *
 * A phone shows one thing at a time. A computer's screen there is the
 * whole screen, with the Session Bar folded over it; its switcher and a
 * swipe in from an edge reach the others. A tablet keeps the strip beside
 * its sidebar, as the desktop app does.
 */
@Composable
fun WorkspaceView(workspace: Workspace, app: AppModel, immersive: (Boolean) -> Unit) {
    val kit = Kit.colors
    val view = workspace.view
    val front = view.items.firstOrNull { it.front }
    val framed = LocalFramed.current
    // Back goes to the pages; everything stays open behind them. A screen's
    // picture is its own surface and cannot follow the gesture, so only a
    // terminal or the files draw back with the finger.
    val back = predictiveBack(true) { workspace.showOver(false) }
    val followsBack = !view.grid && front != null && front.kind != OpenKind.SCREEN
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // A screen in front has the whole display on a phone, and on a
        // tablet in full screen.
        val strip = (workspace.room && !view.fullScreen) || front?.kind != OpenKind.SCREEN
        // A screen alone has the whole display: the system's bars go.
        LaunchedEffect(strip) { immersive(!strip) }
        Column(
            Modifier
                .fillMaxSize()
                // Under the status bar it is the strip's own ground, so
                // the bar's clock and lamps stay readable.
                .background(if (strip) kit.ground else Kit.pictureGround)
                // The strip keeps clear of the status bar and a cutout; what
                // is under it keeps clear of the keyboard or the system's
                // bar itself. Beside the sidebar the left side is clear.
                .then(
                    if (strip) {
                        val sides = if (framed) WindowInsetsSides.End else WindowInsetsSides.Horizontal
                        Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + sides))
                    } else {
                        Modifier
                    },
                ),
        ) {
            if (strip) StripView(workspace, app)
            val width = this@BoxWithConstraints.maxWidth
            Box(
                Modifier
                    .fillMaxSize()
                    .then(if (followsBack) Modifier.backGesture(back) else Modifier)
                    .background(
                        when {
                            view.grid -> kit.ground
                            front?.kind == OpenKind.SCREEN -> Kit.pictureGround
                            else -> kit.background
                        },
                    ),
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
                // The page's corner where it meets the sidebar, drawn over
                // what is there: a picture's own surface takes no clip.
                if (framed && strip && !view.grid) SheetCorner(kit.ground)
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
}

/** The ground outside a page's top left corner, over what fills its place. */
@Composable
private fun SheetCorner(ground: Color) {
    Canvas(Modifier.size(Kit.radiusPage)) {
        val r = size.width
        val path = androidx.compose.ui.graphics.Path().apply {
            moveTo(0f, 0f)
            lineTo(r, 0f)
            arcTo(androidx.compose.ui.geometry.Rect(0f, 0f, r * 2, r * 2), 270f, -90f, false)
            close()
        }
        drawPath(path, ground)
    }
}

/**
 * What is asked over a window whatever it shows: the switcher, Running
 * Terminals, a terminal's new name, and whether to end one.
 */
@Composable
fun WorkspaceDialogs(workspace: Workspace, app: AppModel) {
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
 * What is open on the computer in front (brand/README.md, "Strip"): its
 * name, a tab for each thing, and a plus for another. A tab's menu is
 * under a long press, and the front one's at the row's right end. With no
 * sidebar beside it, Home at its left brings the pages back and the name
 * opens the switcher.
 */
@Composable
fun StripView(workspace: Workspace, app: AppModel) {
    val strip = workspace.strip ?: return
    val view = workspace.view
    val front = view.items.firstOrNull { it.front }
    val context = LocalContext.current
    val kit = Kit.colors
    val framed = LocalFramed.current
    val density = LocalDensity.current
    Row(
        Modifier
            .fillMaxWidth()
            .height(Tokens.Size.titleRow.dp)
            .padding(horizontal = Kit.s4),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (!framed) IconButton(Icon.HOME, com.paceremote.app.places.home, { workspace.goHome() }, tint = kit.muted)
        val name = @Composable { modifier: Modifier -> KitText(strip.shown, Type.strong, modifier, maxLines = 1) }
        if (framed) {
            name(Modifier.padding(start = Tokens.Strip.nameLeft.dp, end = Tokens.Strip.nameRight.dp).widthIn(max = 240.dp))
        } else {
            Row(
                Modifier
                    .heightIn(min = Kit.control)
                    .clip(Kit.continuous(Kit.radiusControl))
                    .clickable(role = Role.Button, onClickLabel = workspace.words.open) { workspace.switching = true }
                    .padding(horizontal = Kit.s8)
                    .widthIn(max = 132.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) { name(Modifier) }
        }
        // The tabs, the plus right after the last in sight, and All Tabs
        // while any is cut.
        val scroll = rememberScrollState()
        val places = remember(strip.computer) { mutableStateMapOf<ULong, Pair<Float, Float>>() }
        var room by remember { mutableStateOf(0) }
        var settled by remember { mutableStateOf<ULong?>(null) }
        // Without a sidebar, on a phone, tabs that do not all fit in words
        // fold to their icons, all but the one in front.
        val folded = !framed && room > 0 && tabsInWords(strip) > room
        val unit = with(density) { (Tokens.Strip.tabFolded + Tokens.Strip.tabGap).dp.toPx() }
        val frontWide = view.front?.let { places[it] }?.second ?: 0f
        // Then the row ends between two of them, never through an icon.
        val others = if (folded && frontWide > 0f) ((room - frontWide) / unit).toInt().coerceIn(0, strip.tabs.size - 1) else 0
        val whole = if (folded && frontWide > 0f) minOf(frontWide + others * unit, room.toFloat()) else null
        Row(
            Modifier
                .weight(1f)
                .onSizeChanged { room = it.width - with(density) { Kit.control.roundToPx() } },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.weight(1f, fill = false).then(if (whole != null) Modifier.widthIn(max = with(density) { whole.toDp() }) else Modifier)) {
                Tabs(workspace, strip, scroll, places, folded)
                for (start in listOf(true, false)) {
                    if (if (start) !scroll.canScrollBackward else !scroll.canScrollForward) continue
                    val fade = listOf(kit.ground, kit.ground.copy(alpha = 0f))
                    Box(
                        Modifier
                            .align(if (start) Alignment.CenterStart else Alignment.CenterEnd)
                            // Beside a folded tab's icon, not over it.
                            .width(if (folded) Kit.s8 else Kit.s24)
                            .height(Kit.control)
                            .background(Brush.horizontalGradient(if (start) fade else fade.reversed())),
                    )
                }
            }
            NewMenu(workspace, app, strip)
            // With no sidebar the name beside them opens the switcher, which
            // lists the same.
            if (framed && scroll.maxValue > 0 && scroll.maxValue < Int.MAX_VALUE) {
                MoreButton(
                    "All Tabs",
                    {
                        view.items.map { item ->
                            // Its title, with what it is unless the title says it.
                            val label = if (" · " in item.title) item.title else "${item.title} · ${item.what}"
                            MenuRow(label, checked = if (item.front) true else null) { workspace.show(item.id) }
                        }
                    },
                    icon = Icon.CHEVRON_DOWN, size = Kit.icon, tint = kit.muted,
                )
            }
        }
        // The tab put in front scrolls into sight.
        val at = view.front?.let { places[it] }
        if (folded) {
            // At rest on a whole tab, the one in front among those in sight.
            val index = strip.tabs.indexOfFirst { it.front }
            LaunchedEffect(view.front, others, scroll.isScrollInProgress) {
                if (scroll.isScrollInProgress) return@LaunchedEffect
                val rest = (scroll.value / unit).roundToInt()
                val to = (if (settled == view.front) rest else rest.coerceIn(maxOf(0, index - others), maxOf(0, index))) * unit
                settled = view.front
                if (abs(to - scroll.value) >= 1f) scroll.animateScrollTo(to.roundToInt())
            }
        }
        LaunchedEffect(view.front, at != null, folded) {
            if (folded) return@LaunchedEffect
            val (x, w) = at ?: return@LaunchedEffect
            val edge = with(density) { Kit.s24.toPx() }
            if (x - edge < scroll.value) {
                scroll.animateScrollTo((x - edge).toInt().coerceAtLeast(0))
            } else if (x + w + edge > scroll.value + scroll.viewportSize) {
                scroll.animateScrollTo((x + w + edge - scroll.viewportSize).toInt())
            }
        }
        if (view.canPanel) {
            IconButton(
                Icon.WINDOW, view.panelLabel,
                { workspace.setPanel(if (view.panel == null) PanelKind.TERMINAL else null) },
                on = view.panel != null, tint = if (view.panel == null) kit.muted else null, size = Kit.iconPlace,
            )
        }
        if (ExternalDisplay.connected && view.keysTo != null && !view.grid) {
            IconButton(
                Icon.TV, if (ExternalDisplay.wanted) workspace.words.externalOff else workspace.words.externalOn,
                { ExternalDisplay.toggle(context) },
                on = ExternalDisplay.wanted, tint = if (ExternalDisplay.wanted) null else kit.muted, size = Kit.iconPlace,
            )
        }
        if (front != null) {
            MoreButton("More for This Tab: ${front.title}, ${front.what}", { tabMenu(workspace, front, context) }, size = Kit.iconPlace)
        }
    }
}

/** How wide the strip's tabs are with every label, in pixels. */
@Composable
private fun tabsInWords(strip: Strip): Float {
    val measurer = rememberTextMeasurer()
    val labels = strip.tabs.map { it.label }
    val density = LocalDensity.current
    val words = remember(labels, density) { labels.sumOf { measurer.measure(it, Type.label, maxLines = 1).size.width } }
    val around = (Tokens.Strip.tabInset * 2 + Tokens.Strip.iconGap + Tokens.Strip.tabGap).dp + Kit.icon
    return words + with(density) { around.toPx() } * labels.size
}

/** The tabs of the computer in front, the chosen one's block sliding to the tab picked; another computer's are there at once. */
@Composable
private fun Tabs(
    workspace: Workspace, strip: Strip, scroll: androidx.compose.foundation.ScrollState, places: MutableMap<ULong, Pair<Float, Float>>,
    /** All but the one in front are icons alone. */
    folded: Boolean,
) {
    val kit = Kit.colors
    val front = strip.tabs.firstOrNull { it.front }
    // Over a screen, whose room is dark in both themes, the dark theme's
    // block is the quiet ground: the page's color would not stand out.
    val block = if (kit.dark && front?.kind == OpenKind.SCREEN) kit.groundQuiet else kit.background
    val slide = remember(strip.computer) { Animatable(Offset.Zero, Offset.VectorConverter) }
    val set = remember(strip.computer) { object { var once = false } }
    val at = front?.let { places[it.id] }
    val motion = Kit.motion<Offset>(MotionKind.MOVE)
    LaunchedEffect(at) {
        val (x, w) = at ?: return@LaunchedEffect
        if (set.once) slide.animateTo(Offset(x, w), motion) else slide.snapTo(Offset(x, w))
        set.once = true
    }
    val shape = Kit.continuous(Kit.radiusControl)
    Row(
        Modifier
            .horizontalScroll(scroll)
            .drawBehind {
                val tall = Tokens.Strip.tab.dp.toPx()
                if (slide.value.y > 0f) {
                    translate(slide.value.x, (size.height - tall) / 2) {
                        drawOutline(shape.createOutline(androidx.compose.ui.geometry.Size(slide.value.y, tall), layoutDirection, this), block)
                    }
                }
            },
        horizontalArrangement = Arrangement.spacedBy(Tokens.Strip.tabGap.dp),
    ) {
        for (tab in strip.tabs) {
            key(tab.id.toLong()) {
                TabView(
                    workspace, tab, folded && !tab.front,
                    Modifier.onPlaced { places[tab.id] = it.positionInParent().x to it.size.width.toFloat() },
                )
            }
        }
    }
}

/** A tab: what it is, and its lamp while there is something to say. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TabView(workspace: Workspace, tab: StripTab, folded: Boolean, modifier: Modifier) {
    val kit = Kit.colors
    val context = LocalContext.current
    val view = LocalView.current
    val item = workspace.view.items.firstOrNull { it.id == tab.id } ?: return
    val color = if (tab.front) kit.text else kit.muted
    var menu by remember { mutableStateOf(false) }
    val source = remember { MutableInteractionSource() }
    Box(modifier) {
        Row(
            Modifier
                .height(Kit.control)
                .then(if (folded) Modifier.width(Tokens.Strip.tabFolded.dp) else Modifier)
                .focusRing(source, Kit.radiusControl)
                .sink(Kit.press(source))
                .combinedClickable(
                    source, indication = null, role = Role.Tab,
                    onLongClickLabel = places.more,
                    onLongClick = {
                        Haptics.selection(view)
                        menu = true
                    },
                ) {
                    if (!tab.front) Haptics.selection(view)
                    // Side by side, its tab is the way to it alone.
                    if (tab.front && workspace.view.grid) workspace.showAlone(tab.id) else workspace.show(tab.id)
                }
                .clearAndSetSemantics {
                    contentDescription = "${tab.label}, ${item.title}"
                    role = Role.Tab
                    selected = tab.front
                }
                .padding(horizontal = Tokens.Strip.tabInset.dp),
            horizontalArrangement = Arrangement.spacedBy(Tokens.Strip.iconGap.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitIcon(tab.kind.icon, size = Kit.icon, color = color)
            if (!folded) {
                KitText(tab.label, Type.label, Modifier.widthIn(max = 200.dp), color = color, maxLines = 1)
                if (tab.kind == OpenKind.SCREEN) workspace.screens[tab.id]?.let { com.paceremote.app.session.AddedChip(it) }
                if (!liveNow(workspace, item)) ItemLamp(workspace, item)
            }
        }
        // On an icon alone, what there is to say stands at its corner.
        if (folded && !liveNow(workspace, item)) {
            Box(Modifier.align(Alignment.Center).offset(Kit.s8, Kit.s8)) { ItemLamp(workspace, item) }
        }
        if (menu) KitMenu(true, { menu = false }, tabMenu(workspace, item, context))
    }
}

/** Nothing to say: simply live (the sidebar's row, or the Session Bar, has that lamp), or not opened yet. */
@Composable
private fun liveNow(workspace: Workspace, item: OpenItem): Boolean = when (item.kind) {
    OpenKind.SCREEN -> workspace.screens[item.id]?.now == SessionNow.LIVE
    OpenKind.TERMINAL -> workspace.terminals[item.id]?.status?.phase == TerminalPhase.LIVE
    OpenKind.FILES -> workspace.files[item.id]?.let { it.homeProblem == null && !it.opening } == true
}

/** What a tab's menu offers, by what it is. */
private fun tabMenu(workspace: Workspace, item: OpenItem, context: Context): List<MenuRow> = when (item.kind) {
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

/** The plus after the tabs: the computer's screen while none is open, a terminal, its files, and Running Terminals. */
@Composable
private fun NewMenu(workspace: Workspace, app: AppModel, strip: Strip) {
    MoreButton(places.openMore, {
        val host = app.hosts.firstOrNull { it.name == strip.computer }
        if (host == null) {
            // A guest's visit has the screen alone.
            listOf(MenuRow(strip.shown, note = true))
        } else {
            val (port, why) = app.shell(host)
            listOfNotNull(
                if (strip.tabs.none { it.kind == OpenKind.SCREEN }) MenuRow("Screen", Icon.DESKTOP) { workspace.open(host) } else null,
                MenuRow("Terminal", Icon.TERMINAL, enabled = why == null, why = why ?: "") { workspace.openTerminal(host.name, port) },
                if (strip.tabs.none { it.kind == OpenKind.FILES }) {
                    MenuRow("Files", Icon.FOLDER, enabled = why == null, why = why ?: "") { workspace.openFiles(host.name, port) }
                } else {
                    null
                },
                if (why == null) {
                    MenuRow(uniffi.pace_client.runningWords(null).row, Icon.LIST, divided = true) { workspace.kept(host.name) }
                } else {
                    null
                },
            )
        }
    }, icon = Icon.PLUS, size = Kit.icon, tint = Kit.colors.muted)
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
                model.opening -> Spinner(12.dp)
                model.home == null -> Lamp(LampKind.IDLE)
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
    val others = workspace.computers.sections.flatMap { it.rows }.filter { it.name !in openNow }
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
                    for (row in others) Another(workspace, row, close)
                }
            }
            KitButton(places.home, {
                close()
                workspace.goHome()
            }, fill = true, icon = Icon.HOME)
        }
    }
}

@Composable
private fun Another(workspace: Workspace, row: SidebarRow, close: () -> Unit) {
    CardButton({
        close()
        workspace.act(row.press, row.name)
    }) {
        RowPicture(row.picture, row.kind, Kit.radiusThumb)
        Spacer(Modifier.width(Kit.s12))
        KitText(row.label, Type.heading, Modifier.weight(1f), maxLines = 1)
        Spacer(Modifier.width(Kit.s8))
        StatusLine(row.lamp, row.working, row.status, emptyList(), Type.small)
    }
}

/**
 * Every open screen side by side (brand/README.md, "Terminal and File List"): each tile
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
            .windowInsetsPadding(WindowInsets.navigationBars)
            .padding(start = Kit.s8, end = Kit.s8, bottom = Kit.s8),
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
            if (model.heard) model.delay?.let { ChangingText(it, "000 ms", Type.code, color = kit.muted) }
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
                .height(Tokens.Size.titleRow.dp)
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
            .background(if (on) kit.quiet else Color.Transparent)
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

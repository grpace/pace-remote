package com.paceremote.app

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.windowInsetsTopHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.pace_client.FleetGroup
import uniffi.pace_client.FleetRemoval
import uniffi.pace_client.FlowKind
import uniffi.pace_client.HostEntry
import uniffi.pace_client.LampKind
import uniffi.pace_client.QuickKind
import uniffi.pace_client.Tone
import uniffi.pace_client.groupedFleetId
import uniffi.pace_client.quickLinkMissing

/** A page's content: its margins, centered, clear of cutouts and the floating dock. */
@Composable
fun PageColumn(
    gap: Dp = Kit.s24,
    wide: Boolean = false,
    dockClearance: Boolean = false,
    topSafeArea: Boolean = false,
    /** What comes and goes (a banner) moves the rest smoothly instead of making it jump. */
    animate: Boolean = false,
    content: @Composable androidx.compose.foundation.layout.ColumnScope.() -> Unit,
) {
    val page = Kit.page
    val direction = LocalLayoutDirection.current
    val density = LocalDensity.current
    // The same margin both sides: a cutout on one side (a phone held
    // sideways) moves the page in from both, so it stays centered.
    val safe = WindowInsets.safeDrawing
    // Beside the sidebar, which has the left edge, there is one side to clear.
    val framed = LocalFramed.current
    val right = with(density) { safe.getRight(this, direction).toDp() }
    val side = if (framed) right else with(density) { maxOf(safe.getLeft(this, direction).toDp(), right) }
    Box(Modifier.fillMaxSize()) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = if (framed) 0.dp else side, end = side),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (topSafeArea) {
            Spacer(Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top)))
        }
        Column(
            Modifier
                .widthIn(max = if (wide) Kit.pageWide else Kit.pageMax)
                .fillMaxWidth()
                .then(if (animate) Modifier.animateContentSize(Kit.motion(MotionKind.MOVE)) else Modifier)
                .padding(
                    PaddingValues(
                        start = page.calculateStartPadding(direction), end = page.calculateEndPadding(direction),
                        top = page.calculateTopPadding(),
                        bottom = if (dockClearance) 0.dp else page.calculateBottomPadding(),
                    ),
                ),
            verticalArrangement = Arrangement.spacedBy(gap),
            content = content,
        )
        // Clear of the system's bar at the bottom, dock or none, and of the
        // keyboard while a search field has it: the last step (first run's,
        // with no dock) never sits under the gesture bar.
        val foot = with(density) { WindowInsets.systemBars.union(WindowInsets.displayCutout).getBottom(this).toDp() }
        val keys = with(density) { WindowInsets.ime.getBottom(this).toDp() }
        Spacer(Modifier.height(maxOf(keys, if (dockClearance) Kit.dockFoot(foot) + Tokens.Dock.height.dp + Kit.s12 else foot)))
    }
    // The status bar keeps the page's ground behind it, so what scrolls
    // up passes under it instead of under the clock.
    if (topSafeArea) StatusBarScrim(Modifier.align(Alignment.TopCenter))
    }
}

/** The page's ground under the status bar, fading out just below it. */
@Composable
fun StatusBarScrim(modifier: Modifier = Modifier) {
    val ground = Kit.colors.background
    Column(modifier.fillMaxWidth()) {
        Box(
            Modifier
                .fillMaxWidth()
                .windowInsetsTopHeight(WindowInsets.statusBars)
                .background(ground),
        )
        Box(
            Modifier
                .fillMaxWidth()
                .height(Kit.s12)
                .background(Brush.verticalGradient(listOf(ground, ground.copy(alpha = 0f)))),
        )
    }
}

/**
 * A page: what it holds in one scrolling column on the page's ground, a
 * pull asking every computer again, and the notices over it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Page(
    model: AppModel,
    /** As wide as Home and Fleet are, else as any other page. */
    wide: Boolean = false,
    refreshes: Boolean = true,
    /** Between what stands on the page. */
    gap: Dp = if (refreshes) Kit.s16 else Kit.s24,
    /** The dock floats over its foot. */
    dock: Boolean = !LocalFramed.current,
    content: @Composable ColumnScope.() -> Unit,
) {
    val framed = LocalFramed.current
    Box(Modifier.fillMaxSize()) {
        val column = @Composable {
            PageColumn(gap = gap, wide = wide, dockClearance = dock, topSafeArea = !framed, animate = refreshes, content = content)
        }
        if (refreshes) {
            PullToRefreshBox(isRefreshing = false, onRefresh = { model.checkHosts() }, modifier = Modifier.fillMaxSize()) { column() }
        } else {
            column()
        }
        // Notices float: at the top on a phone, bottom right where there is room.
        NoticeStack(
            model.notices,
            fromTop = !framed,
            modifier = Modifier
                .align(if (framed) Alignment.BottomEnd else Alignment.TopCenter)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical + WindowInsetsSides.Horizontal))
                .padding(horizontal = Kit.pageSide, vertical = if (framed) Kit.s24 else Kit.s8),
            perform = { model.start(it.flow) },
        )
    }
}

/** What went wrong, over whichever page is there. */
@Composable
fun PageProblem(model: AppModel) {
    model.problem?.let { Banner(it, action = "Close") { model.problem = null } }
}

/** The built-in Tailscale's key expires soon, or has. */
@Composable
fun KeyBanner(model: AppModel) {
    model.keyWarning?.let { warning ->
        FlowBanner(if (warning.expired) Tone.DANGER else Tone.WARNING, warning.title, warning.detail, "Set Up…") {
            model.start(FlowKind.Tailscale)
        }
    }
}

/**
 * What the pages do whichever of them shows: they ask the computers how
 * they stand, and take what a flow, a widget, a shortcut or a link asked
 * to open.
 */
@Composable
fun PageEffects(model: AppModel, workspace: Workspace) {
    val context = LocalContext.current
    LaunchedEffect(Unit) {
        model.reload()
        model.checkHosts()
    }
    // A join or a new roster brought other computers: check them too.
    LaunchedEffect(model.hosts.map { it.address }) { model.checkHosts() }
    // While the page shows, the lamps stay true, and a knock is heard.
    LaunchedEffect(Unit) {
        while (true) {
            delay(uniffi.pace_client.checkEveryMs().toLong())
            model.checkHosts()
        }
    }
    LaunchedEffect(model.device) {
        model.checkTailnetKey(context)
        model.checkForUpdate(context)
    }
    // A computer this device was let in to as a guest.
    LaunchedEffect(model.guestOpening) {
        val guest = model.guestOpening ?: return@LaunchedEffect
        if (model.frontWindow != null && model.frontWindow !== workspace) return@LaunchedEffect
        model.guestOpening = null
        // A new visit: the last one's end is no longer the news.
        model.visitEnded = null
        model.scope.launch {
            if (model.sheet != null) delay(300)
            workspace.openGuest(guest)
        }
    }
    // A admin device pairing QR opened from the system Camera app: open confirmation sheet.
    LaunchedEffect(model.pairCode) {
        val code = model.pairCode ?: return@LaunchedEffect
        model.pairCode = null
        val name = uniffi.pace_client.suggestMemberName(ThisDevice.name)
        model.start(uniffi.pace_client.FlowKind.JoinInvite(name, code))
    }
    // An invite link the app was opened with: Join as a Guest, with it.
    LaunchedEffect(model.guestLink) {
        val link = model.guestLink ?: return@LaunchedEffect
        model.guestLink = null
        model.start(uniffi.pace_client.FlowKind.JoinAsGuest(link))
    }
    // What a flow asked to open: one computer (Add's first check), or a
    // group's (Open All).
    LaunchedEffect(model.opening) {
        val opening = model.opening ?: return@LaunchedEffect
        // Among several windows, the one that asked takes it.
        if (model.frontWindow != null && model.frontWindow !== workspace) return@LaunchedEffect
        model.opening = null
        val hosts = opening.computers.mapNotNull { name -> model.hosts.firstOrNull { it.name == name } }
        if (hosts.isEmpty()) return@LaunchedEffect
        // On the app's own scope: clearing `opening` above ends this effect.
        model.scope.launch {
            // A sheet that asked for it is on its way out.
            if (model.sheet != null) delay(300)
            // Open All opens the whole group at once: side by side on a
            // tablet, behind the first on a phone.
            if (opening.group != null) workspace.openAll(hosts) else workspace.open(hosts.first())
        }
    }
    // A widget or shortcut named a computer or group: straight into it.
    LaunchedEffect(model.quickLink) {
        val link = model.quickLink ?: return@LaunchedEffect
        if (model.frontWindow != null && model.frontWindow !== workspace) return@LaunchedEffect
        model.quickLink = null
        model.reload()
        when (link.kind) {
            QuickKind.COMPUTER -> {
                val host = model.hosts.firstOrNull { it.name == link.name }
                if (host == null) model.problem = quickLinkMissing(link) else workspace.open(host)
            }
            QuickKind.GROUP -> {
                val group = model.groups.firstOrNull { it.name == link.name }
                if (group == null) {
                    model.problem = quickLinkMissing(link)
                } else {
                    // On the app's own scope: clearing `quickLink` above
                    // ends this effect.
                    model.scope.launch {
                        model.checkHosts()
                        // Open All needs to know who is awake: one check.
                        while (model.checking) delay(100)
                        openGroup(model, workspace, group)
                    }
                }
            }
        }
    }
    val view = LocalView.current
    LaunchedEffect(model.notices.shown.lastOrNull()?.id) {
        when (model.notices.shown.lastOrNull()?.notice?.tone?.noticeLamp) {
            LampKind.LIVE -> Haptics.success(view)
            LampKind.WARNING -> Haptics.warning(view)
            else -> {}
        }
    }
    LaunchedEffect(model.problem) { if (model.problem != null) Haptics.error(view) }
}

/** Open All for one group, from its shortcut or the widget: the flow says which of it are not ready. */
private fun openGroup(model: AppModel, workspace: Workspace, group: FleetGroup) {
    val page = uniffi.pace_client.homePage(
        model.devices, workspace.standings(), model.groups.map { it.name }, uniffi.pace_client.HomeChoice(group = group.name, tries = true),
    )
    page.openAll?.let { return model.start(it.flow) }
    val (ready, not) = (listOfNotNull(page.lead) + page.cards).partition { it.lamp == LampKind.LIVE }
    model.start(FlowKind.ConnectAll(group.name, ready.map { it.name }, not.map { "${it.label} (${it.status.lowercase()})" }))
}

/** What the pages ask over themselves: before leaving the fleet, a computer's address, why something can't be done. */
@Composable
fun PageDialogs(model: AppModel) {
    if (model.leaving) {
        // What leaving costs from here, in the core's words: a fleet of
        // this device alone loses nothing, and isn't drawn as danger.
        val ask = model.device?.leaveAsk()
        if (ask != null) {
            Confirm(
                ask.title, ask.text, ask.button,
                onConfirm = {
                    model.leaving = false
                    model.leaveFleet()
                },
                onCancel = { model.leaving = false },
                danger = ask.danger,
            )
        }
    }
    model.addressFor?.let { host ->
        SetAddressSheet(host, onCancel = { model.addressFor = null }) {
            model.setAddress(host, it)
            model.addressFor = null
        }
    }
    model.explaining?.let { (title, text) -> Message(title, text) { model.explaining = null } }
}

/** A device in no fleet: first run, a visit that ended, or a fleet that removed it. The whole window, with nothing beside it. */
@Composable
fun NoFleetScreen(model: AppModel) {
    val removal = model.removal
    val setup = model.setup
    CompositionLocalProvider(LocalFramed provides false) {
        Page(model, dock = false) {
            if (removal != null) PageHeader(if (removal.replaced) "Replaced in Your Fleet" else "Removed From Your Fleet")
            PageProblem(model)
            when {
                model.startupError != null -> EmptyState("Pace Remote Can't Start", model.startupError!!)
                removal != null -> RemovedFromFleet(
                    removal,
                    joinAgain = {
                        model.rejoin = true
                        model.leaveFleet()
                    },
                    leave = { model.leaveFleet() },
                    useCode = { model.start(FlowKind.UseRecoveryCode) },
                )
                // Joining as a guest on a device in no fleet: the sheet is the only
                // thing to read, over neither setup nor the last visit's end.
                setup != null && model.sheet?.joins == true -> Box(Modifier.padding(top = Kit.s8)) { Logo(32.dp) }
                // A guest's visit is over: what happened, and the way back in while
                // the invite lasts, never the setup of a fleet it never asked for.
                setup != null && model.visitEnded != null -> {
                    val (ended, link) = model.visitEnded!!
                    Column(verticalArrangement = Arrangement.spacedBy(Kit.s24)) {
                        Box(Modifier.padding(top = Kit.s8)) { Logo(32.dp) }
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                            PageHeader(ended.title)
                            Sentence(ended.detail, Type.body)
                        }
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                            if (ended.joinAgain) {
                                // Cancel comes back here: the visit's end is what
                                // this device last did.
                                KitButton("Join Again", {
                                    model.start(FlowKind.JoinAsGuest(link))
                                }, kind = ButtonKind.PRIMARY, fill = true)
                            }
                            KitButton(
                                "Set Up This ${ThisDevice.title}", { model.visitEnded = null },
                                kind = if (ended.joinAgain) ButtonKind.SECONDARY else ButtonKind.PRIMARY, fill = true,
                            )
                        }
                    }
                }
                // First run: the flow every app draws.
                setup != null -> Column(verticalArrangement = Arrangement.spacedBy(Kit.s24)) {
                    Box(Modifier.padding(top = Kit.s8)) { Logo(32.dp) }
                    FlowPage(setup)
                }
            }
        }
    }
}

/** A question before something that cannot be undone: the danger button inside its confirmation. */
@Composable
fun Confirm(
    title: String,
    text: String,
    confirm: String,
    onConfirm: () -> Unit,
    onCancel: () -> Unit,
    danger: Boolean = true,
) {
    KitDialog(
        title, onCancel,
        buttons = {
            KitButton("Cancel", onCancel)
            KitButton(confirm, onConfirm, kind = if (danger) ButtonKind.DANGER else ButtonKind.PRIMARY)
        },
    ) {
        Sentence(text, Type.body)
    }
}

/** What went wrong, with one way out: nothing here destroys, so no red fill. */
@Composable
fun Message(title: String, text: String, onClose: () -> Unit) {
    KitDialog(title, onClose, buttons = { KitButton("Close", onClose) }) {
        androidx.compose.foundation.text.selection.SelectionContainer { Sentence(text, Type.body) }
    }
}

/** The address a fleet computer is reached at from this device, when the roster has none for it. */
@Composable
private fun SetAddressSheet(host: HostEntry, onCancel: () -> Unit, onSave: (String) -> Unit) {
    var address by remember { mutableStateOf("") }
    KitSheet(
        title = "Set Address", subtitle = host.label, leave = "Cancel", onLeave = onCancel, action = "Save",
        actionEnabled = address.isNotBlank(), onAction = { onSave(address) },
    ) {
        Field(
            "Tailnet Name or Address", address, { address = it }, prompt = host.address,
            hint = "Where this device reaches ${host.label}. Your fleet's list still decides whether the computer answering there is really ${host.label}.",
            url = true, onSubmit = { if (address.isNotBlank()) onSave(address) },
        )
    }
}

/**
 * A device the fleet removed or replaced: what happened and when this
 * device learned of it, that its key opens nothing there now, and the
 * ways on. Joining again is a new pairing, by the code this device shows.
 */
@Composable
private fun RemovedFromFleet(removal: FleetRemoval, joinAgain: () -> Unit, leave: () -> Unit, useCode: () -> Unit) {
    val kit = Kit.colors
    var confirmLeave by remember { mutableStateOf(false) }
    val word = ThisDevice.word
    val fleet = "`${groupedFleetId(removal.fleetId)}`"
    val learned = removal.learned?.let { " on ${dayAndClock(it.toLong())}" } ?: ""
    val name = removal.name
    val what = when {
        removal.takenOverAs != null ->
            "${name ?: "This $word"} was left out of fleet $fleet when it was taken over with its recovery code. This $word learned of it$learned."
        name != null && removal.replaced -> "Another device took $name's place in fleet $fleet. This device learned of it$learned."
        name != null -> "$name was removed from fleet $fleet by an admin device. This device learned of it$learned."
        else -> "This device was removed from fleet $fleet by an admin device, and learned of it$learned."
    }
    // Who could have done it, by what this device checked: a take-over
    // only the recovery code makes, or a removal any root key signs.
    val wasntYou = when {
        removal.takenOverAs == null ->
            "Only a device with the fleet key can remove one. If none of yours did, someone else has that key. With the recovery code, this $word takes the fleet back with a new key, and the old one stops working."
        removal.newCode ->
            "Only the recovery code takes over a fleet, so whoever did has it, and made a new one. The code you have no longer works. Start a new fleet."
        else ->
            "Only the recovery code takes over a fleet, so whoever did has it. Yours still works: this $word takes the fleet back as an admin device, with a new key."
    }
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s24)) {
        Sentence(what, Type.body)
        Card {
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                Status(LampKind.FAILED, "Not in Your Fleet")
                KitText("Its key no longer works in that fleet.", Type.body)
                KitText(
                    if (removal.takenOverAs != null) {
                        "Removed using your recovery code. This device can no longer connect to that fleet."
                    } else {
                        "Removed by an admin device. This device can no longer connect to that fleet."
                    },
                    Type.small, color = kit.muted,
                )
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            Heading("If It Wasn't You")
            KitText(wasntYou, Type.body, color = kit.muted)
            if (!removal.newCode) KitButton("Use Recovery Code…", useCode, fill = true)
        }
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            Heading("Coming Back")
            KitText(
                "It needs a new code: this $word shows one, and an admin device adds it again.",
                Type.body, color = kit.muted,
            )
            KitButton("Join Again", joinAgain, kind = ButtonKind.PRIMARY, fill = true)
            KitText("Forgets the old fleet here first, then shows the ways to join.", Type.small, color = kit.muted)
            KitButton("Leave the Fleet…", { confirmLeave = true }, Modifier.padding(top = Kit.s8), fill = true, destructive = true)
            KitText("Forgets the fleet on this device, to join another later.", Type.small, color = kit.muted)
        }
    }
    if (confirmLeave) {
        Confirm(
            "Leave the Fleet?", "This device forgets the fleet and its computers.", "Leave the Fleet",
            onConfirm = {
                confirmLeave = false
                leave()
            },
            onCancel = { confirmLeave = false },
        )
    }
}


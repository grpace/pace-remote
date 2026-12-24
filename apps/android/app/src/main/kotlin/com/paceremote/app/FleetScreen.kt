package com.paceremote.app

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.windowInsetsTopHeight
import androidx.compose.foundation.layout.statusBars
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.pace_client.FleetGroup
import uniffi.pace_client.FleetMember
import uniffi.pace_client.FleetRole
import uniffi.pace_client.FleetRemoval
import uniffi.pace_client.FleetStatus
import uniffi.pace_client.FlowEntry
import uniffi.pace_client.FlowKind
import uniffi.pace_client.HostEntry
import uniffi.pace_client.LampKind
import uniffi.pace_client.NamedKind
import uniffi.pace_client.SessionSwitch
import uniffi.pace_client.namedKind
import uniffi.pace_client.switchWords
import uniffi.pace_client.QuickKind
import uniffi.pace_client.Tone
import uniffi.pace_client.adminLockChip
import uniffi.pace_client.adminUnlockWords
import uniffi.pace_client.fleetIdLarge
import uniffi.pace_client.groupedFleetId
import uniffi.pace_client.emptyFleetWords
import uniffi.pace_client.quickLinkMissing

/** What kind of machine to draw: what it says of itself, else a server or a laptop by its name, otherwise a desktop. */
val HostEntry.icon: Icon
    get() {
        val named = namedKind("$label $name")
        return when {
            chassis == "server" -> Icon.SERVER
            chassis == "laptop" -> Icon.LAPTOP
            // A tower that serves is a desktop to its firmware, so a name that says server stays one.
            named == NamedKind.SERVER -> Icon.SERVER
            chassis == "desktop" -> Icon.DESKTOP
            named == NamedKind.LAPTOP -> Icon.LAPTOP
            else -> Icon.DESKTOP
        }
    }

/** The line under its name: its system and kind ("Linux desktop"), or the kind alone until it said. */
val HostEntry.subtitle: String
    get() {
        val word = when (icon) {
            Icon.SERVER -> "Server"
            Icon.LAPTOP -> "Laptop"
            else -> "Desktop"
        }
        val system = when (os.lowercase()) {
            "" -> null
            "linux" -> "Linux"
            "windows" -> "Windows"
            "macos" -> "macOS"
            "freebsd" -> "FreeBSD"
            else -> os
        }
        return system?.let { "$it ${word.lowercase()}" } ?: word
    }

/** A page's content: its margins, at most 920 wide, centered, clear of cutouts and the floating dock. */
@Composable
fun PageColumn(
    gap: Dp = Kit.s24,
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
    val side = with(density) { maxOf(safe.getLeft(this, direction), safe.getRight(this, direction)).toDp() }
    Box(Modifier.fillMaxSize()) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = side),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (topSafeArea) {
            Spacer(Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top)))
        }
        Column(
            Modifier
                .widthIn(max = Kit.pageMax)
                .fillMaxWidth()
                .then(if (animate) Modifier.animateContentSize(Kit.motion(MotionKind.MOVE)) else Modifier)
                .padding(
                    PaddingValues(
                        start = page.calculateStartPadding(direction), end = page.calculateEndPadding(direction),
                        top = page.calculateTopPadding(),
                        bottom = page.calculateBottomPadding() + if (dockClearance) Kit.dockClearance else 0.dp,
                    ),
                ),
            verticalArrangement = Arrangement.spacedBy(gap),
            content = content,
        )
        // Clear of the system's bar at the bottom, dock or none: the last
        // step (first run's, with no dock) never sits under the gesture bar.
        Spacer(
            Modifier.windowInsetsPadding(
                WindowInsets.systemBars.union(WindowInsets.displayCutout).only(WindowInsetsSides.Bottom),
            ),
        )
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

/** The Fleet page: the fleet's computers and devices, or first run. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FleetScreen(model: AppModel, workspace: Workspace, dockClearance: Boolean = false) {
    val context = LocalContext.current
    var settingAddress by remember { mutableStateOf<HostEntry?>(null) }
    var leaving by remember { mutableStateOf(false) }
    val removal = model.removal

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
            if (!workspace.shown) model.checkHosts()
        }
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
    // group's (Connect All).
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
            // Connect All opens the whole group at once: side by side on a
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
                        // Connect All needs to know who is awake: one check.
                        while (model.checking) delay(100)
                        startConnectAll(model, group)
                    }
                }
            }
        }
    }

    val title = when {
        removal == null -> "Fleet"
        removal.replaced -> "Replaced in Your Fleet"
        else -> "Removed From Your Fleet"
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
    Box(Modifier.fillMaxSize()) {
        PullToRefreshBox(isRefreshing = false, onRefresh = { model.checkHosts() }, modifier = Modifier.fillMaxSize()) {
            PageColumn(gap = Kit.s16, dockClearance = dockClearance, topSafeArea = true, animate = true) {
                if (model.setup == null) {
                    val attention = if (model.inFleet && model.offline == null && !model.checking) {
                        val unreachable = model.hosts.filter { model.offlineWhy(it) != null }
                        when (unreachable.size) {
                            0 -> null
                            1 -> "${unreachable[0].label} isn't answering."
                            else -> "${unreachable.size} computers can't be opened now."
                        }
                    } else {
                        null
                    }
                    PageHeader(title, subtitle = attention) {
                        if (model.inFleet) {
                            val kit = Kit.colors
                            // Admin Unlock: the lock chip, as the shared core words it.
                            adminLockChip(
                                admin = model.manages,
                                staysUnlocked = Settings.adminUnlock.seconds > 0,
                                unlocked = model.adminUnlocked,
                                minutesLeft = model.adminUnlockMinutes?.toUInt(),
                                canUnlockNow = true,
                            )?.let { chip ->
                                LockChipView(chip) { if (chip.locked) model.unlockAdmin() else model.lockAdmin() }
                            }
                            Box(
                                Modifier
                                    .size(40.dp)
                                    .clip(CircleShape)
                                    .background(kit.surface, CircleShape)
                                    .border(Kit.border1, kit.border, CircleShape),
                                contentAlignment = Alignment.Center,
                            ) {
                                MoreButton("More for Your Fleet", {
                                    listOfNotNull(
                                        model.fleetMenu?.recovery?.let { MenuRow(it.label, Icon.KEY) { model.start(it.flow) } },
                                        // An invite to someone else's computer.
                                        model.fleetMenu?.guest?.let { MenuRow(it.label, Icon.ARROW_RIGHT) { model.start(it.flow) } },
                                        MenuRow("Leave the Fleet…", Icon.LEAVE, danger = true, enabled = removal == null, divided = true) { leaving = true },
                                    )
                                })
                            }
                        }
                    }
                }
                FleetContent(model, workspace, onLeave = { leaving = true }, onSetAddress = { settingAddress = it })
            }
        }
        // Notices float: at the top on a phone, bottom right where there is room.
        val wide = Kit.wide
        NoticeStack(
            model.notices,
            fromTop = !wide,
            modifier = Modifier
                .align(if (wide) Alignment.BottomEnd else Alignment.TopCenter)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .padding(horizontal = Kit.pageSide, vertical = if (wide) Kit.s24 else Kit.s8),
            perform = { model.start(it.flow) },
        )
    }

    if (leaving) {
        // What leaving costs from here, in the core's words: a fleet of
        // this device alone loses nothing, and isn't drawn as danger.
        val ask = model.device?.leaveAsk()
        if (ask != null) {
            Confirm(
                ask.title, ask.text, ask.button,
                onConfirm = {
                    leaving = false
                    model.leaveFleet()
                },
                onCancel = { leaving = false },
                danger = ask.danger,
            )
        }
    }
    settingAddress?.let { host ->
        SetAddressSheet(host, onCancel = { settingAddress = null }) {
            model.setAddress(host, it)
            settingAddress = null
        }
    }
}

/** Ready first, Offline last; otherwise in the roster's order. */
private fun sorted(model: AppModel, hosts: List<HostEntry>): List<HostEntry> = hosts.sortedBy { model.listRank(it) }

/**
 * Connect All: the flow says which of the group's computers open and
 * which are not ready, and asks for the ready ones to be opened.
 */
private fun startConnectAll(model: AppModel, group: FleetGroup) {
    val hosts = sorted(model, model.hosts.filter { it.name in group.computers })
    val ready = hosts.filter { model.rank(it) == 0 && it.name !in model.waking }
    val notReady = hosts.filter { it !in ready }.map { "${it.label} (${model.status(it).second.lowercase()})" }
    model.start(FlowKind.ConnectAll(group.name, ready.map { it.name }, notReady))
}

@Composable
private fun FleetContent(model: AppModel, workspace: Workspace, onLeave: () -> Unit, onSetAddress: (HostEntry) -> Unit) {
    val kit = Kit.colors
    // What is open behind this page, and the way back to it.
    if (workspace.view.items.isNotEmpty()) {
        CardButton({ workspace.showOver(true) }) {
            Lamp(LampKind.LIVE)
            Spacer(Modifier.width(Kit.s12))
            KitText(workspace.view.summary, Type.label, Modifier.weight(1f), maxLines = 2)
            Spacer(Modifier.width(Kit.s8))
            KitText(workspace.words.show, Type.label)
            Spacer(Modifier.width(Kit.s8))
            KitIcon(Icon.ARROW_RIGHT, size = Kit.icon, color = kit.muted)
        }
    }
    model.problem?.let { Banner(it, action = "Close") { model.problem = null } }
    val keyContext = LocalContext.current
    LaunchedEffect(model.device) { model.checkTailnetKey(keyContext) }
    LaunchedEffect(model.device) { model.checkForUpdate(keyContext) }
    // A newer version, for a copy installed from its APK: the release page.
    model.newerVersion?.let { newer ->
        FlowBanner(Tone.GOOD, newer.title, newer.detail, newer.action) {
            keyContext.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(newer.page)))
        }
    }
    model.keyWarning?.let { warning ->
        FlowBanner(
            if (warning.expired) Tone.DANGER else Tone.WARNING,
            warning.title,
            warning.detail,
            "Set Up…",
        ) {
            model.start(FlowKind.Tailscale)
        }
    }
    // What the Fleet page says for as long as it is true: no way back, a
    // key that is gone.
    for (notice in model.fleetNotices) {
        val dismissKey = notice.dismissAs
        if (dismissKey != null && dismissKey in Settings.dismissedNotices) continue
        FlowBanner(
            notice.tone,
            notice.title,
            notice.text,
            notice.action?.label,
            dismiss = dismissKey?.let { key -> { Settings.dismissNotice(keyContext, key) } },
        ) {
            notice.action?.let { model.start(it.flow) }
        }
    }
    model.offline?.let { offline ->
        FlowBanner(Tone.WARNING, offline.title, offline.text, if (model.reconnecting) offline.busyAction else offline.action) {
            if (!model.reconnecting) model.reconnect()
        }
    }
    val removal = model.removal
    val setup = model.setup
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
        else -> FleetList(model, workspace, onLeave, onSetAddress)
    }
}

@Composable
private fun FleetList(model: AppModel, workspace: Workspace, onLeave: () -> Unit, onSetAddress: (HostEntry) -> Unit) {
    val fleet = model.fleet
    var search by remember { mutableStateOf("") }
    val q = search.trim().lowercase()
    val totalMembers = model.managed?.members?.size ?: model.hosts.size
    // The group the list shows, while the roster still has it.
    val shownGroup = model.groups.firstOrNull { Settings.shownGroup.isNotEmpty() && it.name.equals(Settings.shownGroup, ignoreCase = true) }
    val groupHosts = if (shownGroup == null) model.hosts else model.hosts.filter { it.name in shownGroup.computers }
    val hosts = sorted(model, if (q.isEmpty()) groupHosts else groupHosts.filter { q in it.label.lowercase() || q in it.name.lowercase() })
    if (fleet is FleetStatus.Member) {
        if (fleet.name == null) {
            Banner(
                "An admin device removed this device from your fleet. Leave the fleet, then join again.",
                action = "Leave the Fleet…", perform = onLeave,
            )
        }
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            if (totalMembers > 6 || search.isNotEmpty()) {
                Field("", search, { search = it }, prompt = "Find a computer or device…")
            }
            if (model.groups.isNotEmpty()) GroupBar(model, shownGroup, hosts.isEmpty())
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Computers", count = if (model.hosts.isEmpty()) null else hosts.size)
                if (model.hosts.isEmpty()) {
                    val words = emptyFleetWords(model.manages)
                    val add = model.fleetMenu?.add?.takeIf { it.enabled }
                    EmptyState(
                        words.title,
                        words.text,
                        glyph = Icon.DESKTOP,
                        actions = add?.let { entry ->
                            { KitButton(entry.label, { model.start(entry.flow) }, fill = true) }
                        },
                    )
                } else if (hosts.isEmpty() && q.isNotEmpty()) {
                    KitText("No computer matches that search.", Type.small, color = Kit.colors.muted)
                } else {
                    CardGrid(hosts, { it.name }) { host -> HostCard(model, workspace, host, onSetAddress) }
                }
            }
        }
    }
    // A group holds computers only: with one chosen, as on the desktop,
    // the devices are not shown. Shown to every fleet member (non-admin
    // devices see their fleet's devices too, with disabled management actions).
    val managed = model.managed
    if (managed != null && shownGroup == null) {
        // As the desktop's Fleet: the devices that open your computers.
        val devices = managed.members.filter { !it.computer && (q.isEmpty() || q in it.label.lowercase()) }
        if (devices.isNotEmpty()) {
            Column(Modifier.padding(top = Kit.s8), verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Devices", count = devices.size)
                CardGrid(devices, { it.name }) { member -> DeviceCard(model, member) }
            }
        }
    }
}

/**
 * Cards in a grid, 12 apart both ways: two across where each still holds
 * its name and status. A computer added fades in at its place as the cards
 * after it slide to make room, or close over one removed.
 */
@Composable
private fun <T> CardGrid(items: List<T>, keyOf: (T) -> Any, card: @Composable (T) -> Unit) {
    val list = remember { ListMotion() }
    val new = list.take(items.map(keyOf))
    BoxWithConstraints(Modifier.fillMaxWidth().listFrame(list)) {
        // Two across where there is room and more than one card: a lone
        // card is as wide as the cards and states above and below it.
        val columns = if (maxWidth >= 680.dp && items.size > 1) 2 else 1
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            for (row in items.chunked(columns)) {
                Row(horizontalArrangement = Arrangement.spacedBy(Kit.s12)) {
                    for (item in row) {
                        key(keyOf(item)) {
                            Box(Modifier.weight(1f).inList(list, keyOf(item) in new)) { card(item) }
                        }
                    }
                    if (row.size < columns) Spacer(Modifier.weight(1f))
                }
            }
        }
    }
}

/** A row of a menu that starts one of the fleet's flows: its label, and why not under it when it is disabled. */
private fun entry(model: AppModel, entry: FlowEntry?, icon: Icon, divided: Boolean = false): MenuRow? = entry?.let {
    MenuRow(it.label, icon, enabled = it.enabled, why = it.why, danger = it.danger, divided = divided) { model.start(it.flow) }
}

/**
 * The line under a card's name: its role's badge, where it has one, then
 * `line`, which gives way whole where a narrow card would cut it to a stub
 * (the glyph beside it says what the device is).
 */
@Composable
private fun RoleLine(role: FleetRole, line: String, large: Boolean) {
    val text: @Composable () -> Unit = {
        KitText(line, Type.small, color = Kit.colors.muted, maxLines = if (large) 2 else 1)
    }
    if (!uniffi.pace_client.roleWords(role).badge) return text()
    Layout({
        RoleBadge(role)
        text()
    }) { parts, bounds ->
        val loose = bounds.copy(minWidth = 0, minHeight = 0)
        val badge = parts[0].measure(loose)
        val gap = Kit.s8.roundToPx()
        val room = bounds.maxWidth - badge.width - gap
        val words = parts[1].takeIf { it.maxIntrinsicWidth(bounds.maxHeight) <= room }
            ?.measure(loose.copy(maxWidth = room))
        val height = maxOf(badge.height, words?.height ?: 0)
        layout(badge.width + (words?.let { gap + it.width } ?: 0), height) {
            badge.placeRelative(0, (height - badge.height) / 2)
            words?.placeRelative(badge.width + gap, (height - words.height) / 2)
        }
    }
}

/**
 * A computer: its glyph, name, what it is and one status; its address and
 * other actions in the menu at its right, level with its name.
 */
@Composable
private fun HostCard(model: AppModel, workspace: Workspace, host: HostEntry, onSetAddress: (HostEntry) -> Unit) {
    val context = LocalContext.current
    val kit = Kit.colors
    // While its screen is open here, the card says what the session does.
    val (lamp, word) = workspace.sessionStatus(host.name) ?: model.status(host)
    val (port, why) = model.shell(host)
    // What needs the computer, while the last check found it offline. A tap
    // on the card still tries: that check can be minutes old.
    val gone = model.offlineWhy(host)
    val noShell = why ?: gone
    val terminalFirst = why == null && host.name in Settings.terminalFirst
    val flows = model.menus[host.name]
    val open = { if (terminalFirst) workspace.showTerminal(host.name, port) else workspace.open(host) }
    var menu by remember { mutableStateOf(false) }
    val rows = {
        val rows = mutableListOf<MenuRow>()
        // Whose menu it is; its address is under Set Address, where it is
        // what the row is about.
        rows += MenuRow(host.label, note = true)
        // Why it did not answer, as the check heard it.
        model.refusal(host)?.let { rows += MenuRow(it, note = true) }
        // A shell and the files without its screen: for a server, or a
        // computer nobody is signed in to.
        if (terminalFirst) {
            rows += MenuRow("Open Screen", Icon.DESKTOP, enabled = gone == null, why = gone ?: "", divided = true) { workspace.open(host) }
        }
        val screenWords = uniffi.pace_client.secondScreenWords()
        // Offered until it is open: a session that is open already has the
        // same choices in its Monitors menu.
        if (!workspace.hasScreen(host.name)) {
            rows += MenuRow(
                screenWords.label, Icon.ADD_SCREEN, enabled = gone == null, why = gone ?: "",
                hint = if (gone == null) screenWords.hint else "", divided = !terminalFirst,
            ) {
                workspace.openSecondScreen(host)
            }
        }
        rows += MenuRow("Open Terminal", Icon.TERMINAL, enabled = noShell == null, why = noShell ?: "") {
            workspace.showTerminal(host.name, port)
        }
        rows += MenuRow("Browse Files", Icon.FOLDER, enabled = noShell == null, why = noShell ?: "") { workspace.openFiles(host.name, port) }
        // A tablet: this computer's screen in a window of its own, beside
        // this one or on another display.
        if (ComputerActivity.available(context)) {
            rows += MenuRow(workspace.words.newWindow, Icon.WINDOW, enabled = gone == null, why = gone ?: "") {
                workspace.openInNewWindow(context, host.name)
            }
        }
        // What the fleet's flows offer for it, in the core's words: what
        // acts on it now first, as the desktop's menu has it.
        if (flows != null) {
            if (lamp != LampKind.LIVE) entry(model, flows.wake, Icon.POWER, divided = true)?.let { rows += it }
            entry(model, flows.guest, Icon.QR, divided = lamp == LampKind.LIVE)?.let { rows += it }
            entry(model, flows.activity, Icon.LIST)?.let { rows += it }
        }
        // The rarer rows after them, under one heading: who may use it, its
        // address, its groups, what a tap on its card does.
        rows += MenuRow("More", note = true, divided = true)
        if (flows != null) entry(model, flows.admin, Icon.KEY)?.let { rows += it }
        rows += MenuRow(
            "Set Address…", Icon.NETWORK,
            hint = "Where this ${ThisDevice.word} reaches ${host.label}, for when it can't find it.",
        ) { onSetAddress(host) }
        if (flows != null && flows.groupsTitle.isNotEmpty()) {
            for (group in flows.groups) {
                rows += MenuRow(group.label, enabled = group.enabled, why = group.why, checked = group.checked ?: false) {
                    model.start(group.flow)
                }
            }
            entry(model, flows.newGroup, Icon.PLUS)?.let { rows += it }
        }
        if (why == null) {
            rows += MenuRow(
                "Open the Terminal on Tap", checked = host.name in Settings.terminalFirst,
                hint = "A tap on its card opens its terminal, not its screen.",
            ) {
                Settings.setTerminalFirst(context, host.name, host.name !in Settings.terminalFirst)
            }
        }
        if (flows != null) entry(model, flows.rename, Icon.PENCIL, divided = true)?.let { rows += it }
        if (flows != null) entry(model, flows.remove, Icon.TRASH, divided = true)?.let { rows += it }
        rows
    }
    Box {
        // Touch and hold: the same menu, as a phone user expects.
        CardButton(open, onLongClick = { menu = true }) {
            DeviceGlyph(host.icon)
            Spacer(Modifier.width(Kit.s12))
            // With the system's text large, the status goes under the name
            // instead of squeezing it to a few letters.
            val large = LocalDensity.current.fontScale >= 1.3f
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                KitText(host.label, Type.heading, maxLines = if (large) 2 else 1)
                RoleLine(host.role, model.cardLine(host), large)
                if (large) Status(lamp, word, working = model.working(host), among = AppModel.statusWords)
            }
            Spacer(Modifier.width(Kit.s8))
            if (!large) {
                Status(lamp, word, working = model.working(host), among = AppModel.statusWords)
                Spacer(Modifier.width(Kit.s8))
            }
            // A fixed column, so the lamps line up down the list whether
            // or not a card opens.
            Box(
                Modifier
                    .width(Kit.icon)
                    .alpha(if (lamp == LampKind.LIVE || terminalFirst) 1f else 0f),
            ) {
                KitIcon(if (terminalFirst) Icon.TERMINAL else Icon.ARROW_RIGHT, size = Kit.icon, color = kit.muted)
            }
            Spacer(Modifier.width(Kit.control - Kit.s8))
        }
        // Centered on the row, in line with the status and its arrow.
        Box(
            Modifier
                .align(Alignment.CenterEnd)
                .padding(end = Kit.s4),
        ) {
            IconButton(Icon.MORE, "More for ${host.label}", { menu = true }, tint = kit.muted)
            if (menu) KitMenu(true, { menu = false }, rows())
        }
    }
}

/**
 * A device of the fleet (no screen to share): what it is, and what the
 * fleet's flows offer for it.
 */
@Composable
private fun DeviceCard(model: AppModel, member: FleetMember) {
    val kit = Kit.colors
    val flows = model.menus[member.name]
    val shape = Kit.continuous(Kit.radiusCard)
    // What to draw a device as: what it is for, or by its name as the
    // desktop guesses (this one by what it is).
    val icon = if (member.thisDevice) {
        if (ThisDevice.tablet) Icon.TABLET else Icon.PHONE
    } else when (namedKind("${member.label} ${member.name}")) {
        NamedKind.TABLET -> Icon.TABLET
        NamedKind.PHONE -> Icon.PHONE
        NamedKind.SERVER -> Icon.SERVER
        else -> Icon.LAPTOP
    }
    // As the desktop's: every row is there, and one this device may not use
    // says why under it.
    val hasMenu = flows != null
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .background(kit.surface, shape)
                .border(Kit.border1, kit.border, shape)
                .padding(Kit.cardPadding),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            DeviceGlyph(icon)
            Spacer(Modifier.width(Kit.s12))
            // With the system's text large, You're Here goes under the name.
            val large = LocalDensity.current.fontScale >= 1.3f
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                KitText(member.label, Type.heading, maxLines = if (large) 2 else 1)
                // What kind of device it is, as the desktop's card says it.
                val word = when (icon) {
                    Icon.TABLET -> "Tablet"
                    Icon.PHONE -> "Phone"
                    Icon.SERVER -> "Server"
                    else -> "Laptop"
                }
                RoleLine(member.role, word, large)
                // The device you are on says so in words, not by color.
                if (large && member.thisDevice) Status(LampKind.IDLE, "You're Here")
            }
            if (member.thisDevice && !large) {
                Spacer(Modifier.width(Kit.s8))
                Status(LampKind.IDLE, "You're Here")
            }
            // The computers' arrow and menu columns, so every status and menu lines up.
            if (hasMenu) Spacer(Modifier.width(if (member.thisDevice && !large) Kit.icon + Kit.control else Kit.control - Kit.s8))
        }
        if (flows != null && hasMenu) {
            MoreButton(
                "More for ${member.label}",
                {
                    listOfNotNull(
                        entry(model, flows.admin, Icon.KEY),
                        entry(model, flows.rename, Icon.PENCIL),
                        entry(model, flows.remove, Icon.TRASH, divided = true),
                    )
                },
                Modifier
                    .align(Alignment.CenterEnd)
                    .padding(end = Kit.s4),
            )
        }
    }
}

/**
 * The group filter (All Computers, or one group) and, with a group chosen,
 * Connect All and the group's menu: as the desktop's Fleet page has them
 * beside its search.
 */
@Composable
private fun GroupBar(model: AppModel, shown: FleetGroup?, empty: Boolean) {
    val context = LocalContext.current
    val menu = remember(shown?.name, model.groups) { model.device?.groupMenu(shown?.name ?: "") }
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
        Row(horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
            Select(
                options = listOf("") + model.groups.map { it.name },
                selection = shown?.name ?: "",
                name = { it.ifEmpty { menu?.allComputers ?: "" } },
                onPick = { Settings.setShownGroup(context, it) },
                label = "Group",
            )
            Spacer(Modifier.weight(1f))
            if (shown != null && menu != null) {
                KitButton(menu.connectAll, { startConnectAll(model, shown) }, enabled = !empty)
                MoreButton("More for ${shown.name}", {
                    listOfNotNull(entry(model, menu.rename, Icon.PENCIL), entry(model, menu.delete, Icon.TRASH, divided = true))
                })
            }
        }
        // Why Connect All is greyed, as the desktop's tooltip says it.
        if (shown != null && menu != null && empty) KitText(menu.connectAllNone, Type.small, color = Kit.colors.muted)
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

// MARK: Settings

@Composable
fun SettingsScreen(model: AppModel, workspace: Workspace, dockClearance: Boolean = false) {
    val context = LocalContext.current
    val changed = { for (session in workspace.screens.values) session.settingsChanged() }
    PageColumn(dockClearance = dockClearance, topSafeArea = true) {
        PageHeader("Settings")
        SettingsGroup("Appearance") {
                SettingsRow("Theme") {
                    Select(Appearance.Theme.entries, Appearance.theme, { it.shown }, { Appearance.set(context, it) }, label = "Theme")
                }
                SettingsRow("Text Size", "System follows the Settings app's font size.") {
                    Select(Appearance.TextSize.entries, Appearance.textSize, { it.shown }, { Appearance.set(context, it) }, label = "Text Size")
                }
            }
            // What a session shares with the computer it opens.
            SettingsGroup("Sessions") {
                val clipboard = switchWords(SessionSwitch.ClipboardDefault)
                SettingsRow(clipboard.label, clipboard.hint) {
                    KitSwitch(Settings.shareClipboard, {
                        Settings.setShareClipboard(context, it)
                        changed()
                    }, clipboard.label)
                }
                SettingsRow(
                    "Keyboard Follows Text Fields",
                    "Opens the keyboard for text fields on the computer.",
                ) {
                    KitSwitch(Settings.keyboardFollows, { Settings.setKeyboardFollows(context, it) }, "Keyboard Follows Text Fields")
                }
                val rate = Settings.screenRate(context)
                SettingsRow(
                    "Picture",
                    uniffi.pace_client.pictureDefaultSays(Settings.picture, rate.toUInt()),
                ) {
                    val presets = remember(rate) { uniffi.pace_client.picturePresets(rate.toUInt()) }
                    Select(
                        presets.map { it.preset }, Settings.picture,
                        { preset -> presets.first { it.preset == preset }.name },
                        { Settings.set(context, it) }, label = "Picture",
                    )
                }
                SettingsRow(
                    "Video Codec",
                    "Automatic picks the best both devices decode.",
                ) {
                    val decoded = remember { com.paceremote.app.session.VideoDecoder.supportedCodecs() }
                    Select(
                        Settings.VideoCodecChoice.entries.filter { it.codec == null || it.codec in decoded },
                        Settings.videoCodec,
                        { it.shown },
                        { Settings.set(context, it) },
                        label = "Video Codec",
                    )
                }
                SettingsRow(
                    "Meta Key",
                    "What the Meta key presses on Linux and Windows.",
                ) {
                    Select(Settings.CommandKey.entries, Settings.commandKey, { it.shown }, {
                        Settings.set(context, it)
                        changed()
                    }, label = "Meta Key")
                }
                SettingsRow(
                    "On Metered Connections",
                    "Save Data starts the picture low and skips speed tests.",
                ) {
                    Select(Settings.DataSaving.entries, Settings.dataSaving, { it.shown }, {
                        Settings.set(context, it)
                        changed()
                    }, label = "On Metered Connections")
                }
            }
            SettingsGroup("Touch and Trackpad") {
                val pointerSetting = uniffi.pace_client.pointerSetting()
                SettingsRow(pointerSetting.label, pointerSetting.detail) {
                    Select(pointerSetting.choices.map { it.choice }, Settings.pointer, { choice ->
                        pointerSetting.choices.firstOrNull { it.choice == choice }?.name ?: ""
                    }, {
                        Settings.setPointer(context, it)
                        changed()
                    }, label = pointerSetting.label)
                }
                SettingsRow("Pointer Speed", "How far the pointer moves in trackpad mode.") {
                    Select(Settings.PointerSpeed.entries, Settings.pointerSpeed, { it.shown }, {
                        Settings.set(context, it)
                        changed()
                    }, label = "Pointer Speed")
                }
                SettingsRow(
                    "Natural Scrolling",
                    "Content follows your fingers, as on this ${ThisDevice.word}.",
                ) {
                    KitSwitch(Settings.naturalScrolling, {
                        Settings.setNaturalScrolling(context, it)
                        changed()
                    }, "Natural Scrolling")
                }
                SettingsRow("Tap-and-Drag", "In trackpad mode, tap, then touch and move to drag.") {
                    KitSwitch(Settings.tapAndDrag, {
                        Settings.setTapAndDrag(context, it)
                        changed()
                    }, "Tap-and-Drag")
                }
                SettingsRow("Three-Finger Drag", "In trackpad mode, drag with three fingers.") {
                    KitSwitch(Settings.threeFingerDrag, {
                        Settings.setThreeFingerDrag(context, it)
                        changed()
                    }, "Three-Finger Drag")
                }
            }
            SettingsGroup("Terminal") {
                val prefs = com.paceremote.app.terminal.TerminalPrefs
                val sizes = (prefs.sizes + prefs.fontSize).distinct().sorted()
                SettingsRow("Text Size", "A pinch on a terminal changes it too.") {
                    Select(sizes, prefs.fontSize, { "${it.toInt()} pt" }, { prefs.setFontSize(context, it) }, label = "Text Size")
                }
                SettingsRow("Scrollback", "Lines a terminal keeps to scroll back through.") {
                    val shown = java.text.NumberFormat.getIntegerInstance(java.util.Locale.US)
                    Select(prefs.lines, prefs.scrollback, { shown.format(it.toLong()) + " Lines" }, { prefs.setScrollback(context, it) }, label = "Scrollback")
                }
                SettingsRow("Flash on the Bell", "A program's bell flashes its terminal and taps.") {
                    KitSwitch(prefs.bell, { prefs.setBell(context, it) }, "Flash on the Bell")
                }
            }
            val fleet = model.fleet
            if (fleet is FleetStatus.Member) {
                var showFleetId by remember { mutableStateOf(false) }
                SettingsGroup("Fleet") {
                    Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                            KitText("Fleet ID", Type.label)
                            Sentence("The same on every device in it. Tap to view it large.", Type.small)
                        }
                        val wellShape = Kit.continuous(Kit.radiusControl)
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .clip(wellShape)
                                .background(Kit.colors.sunken, wellShape)
                                .border(Kit.border1, Kit.colors.border, wellShape)
                                .padding(start = Kit.s12, end = Kit.s4),
                            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Row(
                                Modifier
                                    .weight(1f)
                                    .defaultMinSize(minHeight = Kit.control)
                                    .clickable(role = Role.Button) { showFleetId = true },
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                KitText(groupedFleetId(fleet.fleetId), Type.codeMedium, maxLines = 1)
                                KitIcon(Icon.FULL_SCREEN, size = Kit.icon, color = Kit.colors.muted)
                            }
                            Box(
                                Modifier
                                    .width(Kit.border1)
                                    .height(20.dp)
                                    .background(Kit.colors.border),
                            )
                            CopyButton(fleet.fleetId)
                        }
                    }
                }
                if (showFleetId) {
                    LargeCodeSheet(fleetIdLarge(fleet.fleetId)) { showFleetId = false }
                }
            }
            SettingsGroup("Reaching Your Computers") {
                val tailnetIp = model.device?.tailnetIpString()
                // As every setting: its name, state and button on one line,
                // what it does under them at the card's width.
                SettingsRow(
                    "Tailscale",
                    if (tailnetIp != null) "Connected at `$tailnetIp`." else "Reaches your computers from anywhere.",
                    status = {
                        Status(
                            if (tailnetIp != null) LampKind.LIVE else LampKind.IDLE,
                            if (tailnetIp != null) "Connected" else "Not Connected",
                        )
                    },
                ) {
                    KitButton(
                        if (tailnetIp != null) "Manage…" else "Set Up…",
                        { model.start(FlowKind.Tailscale) },
                        Modifier.widthIn(min = Kit.buttonMin),
                    )
                }
            }
            model.permissions?.let { summary ->
                SettingsGroup(summary.group) {
                    SettingsRow(
                        summary.title,
                        summary.text,
                        status = { Status(summary.lamp, summary.word) },
                    ) {
                        KitButton(
                            summary.button,
                            { model.start(FlowKind.SystemPermissions(false)) },
                            Modifier.widthIn(min = Kit.buttonMin),
                        )
                    }
                }
            }
            // Only an admin device unlocks anything: a viewing device has
            // nothing here to set.
            // The words every platform's Settings has.
            val unlock = adminUnlockWords(model.adminUnlockMinutes?.toUInt(), true)
            if (model.managed?.manages == true) SettingsGroup("Security") {
                SettingsRow(unlock.setting, unlock.settingHelp) {
                    Select(
                        Settings.AdminUnlockWindow.entries,
                        Settings.adminUnlock,
                        { it.shown },
                        {
                            Settings.set(context, it)
                            if (it == Settings.AdminUnlockWindow.ASK_EVERY_TIME) {
                                model.lockAdmin()
                            } else {
                                model.refreshAdminUnlock()
                            }
                        },
                        label = unlock.setting,
                    )
                }
                if (model.adminUnlocked) {
                    SettingsRow(unlock.now, unlock.nowDetail) {
                        KitButton(unlock.lockNow, { model.lockAdmin() }, Modifier.widthIn(min = Kit.buttonMin))
                    }
                }
            }
            SettingsGroup("About") {
                Wordmark(20.dp)
                SettingsRow("Version") { KitText(BuildConfig.VERSION_NAME, Type.code, color = Kit.colors.muted) }
                var notices by remember { mutableStateOf(false) }
                SettingsRow("Acknowledgements", "The open source software Pace Remote is built on.") {
                    KitButton("View", { notices = true }, Modifier.widthIn(min = Kit.buttonMin))
                }
                if (notices) AcknowledgementsSheet { notices = false }
                if (model.keyStorage.isNotEmpty()) Sentence(model.keyStorage, Type.small)
            }
        }
}



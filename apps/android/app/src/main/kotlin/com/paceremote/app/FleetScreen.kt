package com.paceremote.app

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import uniffi.pace_client.CardAct
import uniffi.pace_client.FleetChoice
import uniffi.pace_client.FleetFilter
import uniffi.pace_client.FleetPanel
import uniffi.pace_client.FleetPanels
import uniffi.pace_client.FleetRole
import uniffi.pace_client.FleetRow
import uniffi.pace_client.FleetStatus
import uniffi.pace_client.FleetTable
import uniffi.pace_client.Tone
import uniffi.pace_client.adminLockChip
import uniffi.pace_client.fleetTable

/**
 * The Fleet page: every device, whatever it is. The core makes its table,
 * its filters and what stands under it (`fleet_table`, `fleet_panels`).
 */
@Composable
fun FleetScreen(model: AppModel, workspace: Workspace) {
    val context = LocalContext.current
    var filter by remember { mutableStateOf<FleetFilter>(FleetFilter.All) }
    var search by rememberSaveable { mutableStateOf("") }
    val table by remember(workspace) {
        derivedStateOf {
            fleetTable(
                model.devices, workspace.standings(), model.groups.map { it.name },
                FleetChoice(filter = filter, search = search, tries = true),
            )
        }
    }
    val framed = LocalFramed.current
    val fleet = model.fleet
    Page(model, wide = true) {
        PageHeader(table.title) {
            // Admin Unlock: the lock chip, as the shared core words it.
            adminLockChip(
                admin = model.manages,
                staysUnlocked = Settings.adminUnlock.seconds > 0,
                unlocked = model.adminUnlocked,
                minutesLeft = model.adminUnlockMinutes?.toUInt(),
                canUnlockNow = true,
            )?.let { chip -> LockChipView(chip) { if (chip.locked) model.unlockAdmin() else model.lockAdmin() } }
            if (framed) {
                AddButton(model)
                MoreButton("More for Your Fleet", { fleetMenu(model) })
            } else {
                HeadIcons {
                    AddIcon(model)
                    MoreButton("More for Your Fleet", { fleetMenu(model) }, size = Kit.s24, tint = Kit.colors.text)
                }
            }
        }
        PageProblem(model)
        FleetBanners(model)
        if (fleet is FleetStatus.Member && fleet.name == null) {
            Banner(
                "An admin device removed this device from your fleet. Leave the fleet, then join again.",
                action = "Leave the Fleet…", perform = { model.leaving = true },
            )
        }
        val find = @Composable { modifier: Modifier ->
            Field("", search, { search = it }, modifier, prompt = places.searchDevices, icon = Icon.SEARCH)
        }
        val chips = @Composable {
            Chips(
                table.chips, { it.label }, { it.chosen }, onPick = { filter = it.filter },
                menu = { chip -> (chip.filter as? FleetFilter.Group)?.let { groupMenu(model, it.name) }.orEmpty() },
            )
        }
        // One row where there is room for both, as on a desktop.
        if (framed && !largeText && table.search && table.chips.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(Kit.s16), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { chips() }
                find(Modifier.width(Tokens.Size.find.dp))
            }
        } else {
            if (table.search) find(Modifier)
            if (table.chips.isNotEmpty()) chips()
        }
        if (table.noneFound.isNotEmpty()) {
            KitText(table.noneFound, Type.body, color = Kit.colors.muted)
        } else {
            FleetTableView(model, workspace, table, columns = framed && !largeText)
        }
        model.panels?.let { FleetPanelsView(model, it) }
    }
}

/** What the fleet's own menu holds. */
private fun fleetMenu(model: AppModel): List<MenuRow> = listOfNotNull(
    model.fleetMenu?.recovery?.let { MenuRow(it.label, Icon.KEY) { model.start(it.flow) } },
    // An invite to someone else's computer.
    model.fleetMenu?.guest?.let { MenuRow(it.label, Icon.ARROW_RIGHT) { model.start(it.flow) } },
    MenuRow("Leave the Fleet…", Icon.LEAVE, danger = true, enabled = model.removal == null, divided = true) { model.leaving = true },
)

/** What needs the person, above the table for as long as it is true. */
@Composable
private fun FleetBanners(model: AppModel) {
    val context = LocalContext.current
    // A newer version, for a copy installed from its APK: the release page.
    model.newerVersion?.let { newer ->
        FlowBanner(Tone.GOOD, newer.title, newer.detail, newer.action) {
            context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(newer.page)))
        }
    }
    KeyBanner(model)
    // No way back, a key that is gone.
    for (notice in model.fleetNotices) {
        val dismissKey = notice.dismissAs
        if (dismissKey != null && dismissKey in Settings.dismissedNotices) continue
        FlowBanner(
            notice.tone,
            notice.title,
            notice.text,
            notice.action?.label,
            dismiss = dismissKey?.let { key -> { Settings.dismissNotice(context, key) } },
        ) {
            notice.action?.let { model.start(it.flow) }
        }
    }
}

/**
 * The devices in one card (brand/README.md, "Table"). `columns`: the four
 * columns under their heads; without them a phone's rows, the role and
 * what it is under each name.
 */
@Composable
fun FleetTableView(model: AppModel, workspace: Workspace, table: FleetTable, columns: Boolean) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusCard)
    Column(
        Modifier
            .fillMaxWidth()
            .background(kit.surface, shape)
            .border(Kit.border1, kit.border, shape)
            .padding(Tokens.Table.padding.dp),
    ) {
        if (columns) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .height(Tokens.Table.head.dp)
                    .padding(horizontal = Tokens.Table.inset.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                table.columns.forEachIndexed { i, name ->
                    KitText(name, Type.small, Modifier.weight(Tokens.Table.columns[i]), color = kit.faint, maxLines = 1)
                }
                Spacer(Modifier.width(Kit.control))
            }
        }
        table.rows.forEachIndexed { i, row ->
            if (i > 0 || columns) Divider()
            key(row.name) { TableRow(model, workspace, row, columns) }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TableRow(model: AppModel, workspace: Workspace, row: FleetRow, columns: Boolean) {
    val kit = Kit.colors
    val context = LocalContext.current
    val view = LocalView.current
    var menu by remember { mutableStateOf(false) }
    val opens = row.press !is CardAct.Nothing
    val rows = { if (row.computer && !row.thisDevice) computerMenu(context, model, workspace, row.name) else deviceMenu(model, row.name) }
    val hasMenu = model.menus[row.name] != null || (row.computer && !row.thisDevice)
    val large = largeText
    Box(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .clip(Kit.continuous(Kit.radiusRow))
                .combinedClickable(
                    enabled = opens || hasMenu, role = Role.Button,
                    onLongClickLabel = "${places.more} for ${row.label}",
                    onLongClick = {
                        Haptics.selection(view)
                        menu = true
                    },
                ) { if (opens) workspace.act(row.press, row.name) else menu = true }
                .clearAndSetSemantics {
                    contentDescription = row.spoken
                    role = Role.Button
                }
                .heightIn(min = Tokens.Table.row.dp)
                .padding(horizontal = Tokens.Table.inset.dp, vertical = Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (columns) {
                val shares = Tokens.Table.columns
                Row(Modifier.weight(shares[0]).padding(end = Kit.s12), verticalAlignment = Alignment.CenterVertically) {
                    RowPicture(row.picture, row.kind, Kit.radiusThumb)
                    Spacer(Modifier.width(Kit.s12 + Kit.s2))
                    KitText(row.label, Type.name, maxLines = 1)
                }
                KitText(row.device, Type.labelRegular, Modifier.weight(shares[1]).padding(end = Kit.s12), color = kit.muted, maxLines = 1)
                KitText(row.roleLabel, Type.labelRegular, Modifier.weight(shares[2]).padding(end = Kit.s12), color = kit.muted, maxLines = 1)
                StatusLine(row.lamp, row.working, row.status, emptyList(), Type.labelRegular, Modifier.weight(shares[3]))
                Spacer(Modifier.width(Kit.control))
            } else {
                RowPicture(row.picture, row.kind, Kit.radiusThumb)
                Spacer(Modifier.width(Kit.s12))
                NameAndStatus(
                    row.label, Modifier.weight(1f), under = large,
                    words = {
                        Column(verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                            KitText(row.label, Type.name, maxLines = if (large) 2 else 1)
                            RoleLine(row.role, row.device, large)
                        }
                    },
                    status = { StatusLine(row.lamp, row.working, row.status, emptyList(), Type.small) },
                )
                Spacer(Modifier.width(Kit.control - Tokens.Table.inset.dp + Kit.s4))
            }
        }
        if (hasMenu) {
            Box(Modifier.align(Alignment.CenterEnd)) {
                IconButton(Icon.MORE, "${places.more} for ${row.label}", { menu = true }, tint = kit.muted, size = Kit.iconPlace)
                if (menu) KitMenu(true, { menu = false }, rows())
            }
        }
    }
}

/** A row's words with its status at their right; under them when `under`, or where the name would be cut for it. */
@Composable
private fun NameAndStatus(name: String, modifier: Modifier, under: Boolean, words: @Composable () -> Unit, status: @Composable () -> Unit) {
    val measurer = rememberTextMeasurer()
    Layout({
        Box { words() }
        Box { status() }
    }, modifier) { parts, bounds ->
        val gap = Kit.s8.roundToPx()
        val loose = Constraints(maxWidth = bounds.maxWidth)
        val said = parts[1].measure(loose)
        val room = bounds.maxWidth - said.width - if (said.width > 0) gap else 0
        val beside = !under && measurer.measure(name, Type.name, maxLines = 1).size.width <= room && room >= bounds.maxWidth * 2 / 5
        val named = parts[0].measure(Constraints(maxWidth = if (beside) room else bounds.maxWidth))
        val between = Kit.s2.roundToPx()
        val height = if (beside) maxOf(named.height, said.height) else named.height + if (said.height > 0) between + said.height else 0
        layout(bounds.maxWidth, height) {
            if (beside) {
                named.placeRelative(0, (height - named.height) / 2)
                said.placeRelative(bounds.maxWidth - said.width, (height - said.height) / 2)
            } else {
                named.placeRelative(0, 0)
                said.placeRelative(0, named.height + between)
            }
        }
    }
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
        val room = if (bounds.hasBoundedWidth) (bounds.maxWidth - badge.width - gap).coerceAtLeast(0) else Constraints.Infinity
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
 * Under the table (brand/README.md, "Table"): Recovery Code and Groups,
 * side by side where there is room. A press starts the one thing there is
 * to do, or opens a menu of several.
 */
@Composable
fun FleetPanelsView(model: AppModel, panels: FleetPanels) {
    val gap = Tokens.Layout.CardGrid.touch.dp
    if (LocalFramed.current && !largeText) {
        Row(horizontalArrangement = Arrangement.spacedBy(gap)) {
            PanelView(model, panels.recovery, Icon.KEY, Modifier.weight(1f))
            PanelView(model, panels.groups, Icon.FLEET, Modifier.weight(1f))
        }
    } else {
        PanelView(model, panels.recovery, Icon.KEY)
        PanelView(model, panels.groups, Icon.FLEET)
    }
}

@Composable
private fun PanelView(model: AppModel, panel: FleetPanel, icon: Icon, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    var menu by remember { mutableStateOf(false) }
    val words: @Composable RowScope.(Boolean) -> Unit = { opens ->
        KitIcon(icon, size = 22.dp)
        Spacer(Modifier.width(Kit.s12 + Kit.s2))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
            KitText(panel.title, Type.strong, maxLines = 1)
            KitText(panel.line, Type.small, color = kit.muted, maxLines = 2)
        }
        if (opens) KitIcon(Icon.CHEVRON_RIGHT, size = Kit.iconPlace, color = kit.muted)
    }
    Box(modifier) {
        if (panel.entries.isEmpty()) {
            Card { Row(verticalAlignment = Alignment.CenterVertically) { words(false) } }
        } else {
            CardButton({ if (panel.entries.size == 1) startEntry(model, panel.entries[0]) else menu = true }) { words(true) }
        }
        if (menu) KitMenu(true, { menu = false }, panel.entries.mapNotNull { entry(model, it, if (it.danger) Icon.TRASH else Icon.PENCIL) })
    }
}

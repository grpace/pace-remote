package com.paceremote.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import uniffi.pace_client.HomeChoice
import com.paceremote.app.session.icon
import uniffi.pace_client.SidebarRow
import uniffi.pace_client.homePage

/** One thing Find or Do Anything offers. */
private class Found(
    val label: String,
    /** What else finds it. */
    val words: String,
    val icon: Icon,
    /** A computer, drawn with its last picture and its status. */
    val computer: SidebarRow? = null,
    /** Offered before anything is typed. */
    val first: Boolean = true,
    val act: () -> Unit,
) {
    fun answers(typed: List<String>): Boolean {
        val all = "$label $words".lowercase()
        return typed.all { it in all }
    }
}

/**
 * Find or Do Anything, from the sidebar's search field (Ctrl+K on a
 * hardware keyboard): the computers, what is open, and what the pages'
 * buttons do, by any of their words, as the desktop's Command Palette.
 */
@Composable
fun Palette(model: AppModel, workspace: Workspace, go: (Place) -> Unit, close: () -> Unit) {
    var typed by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val words = typed.trim().lowercase().split(' ').filter { it.isNotEmpty() }
    val found = offers(model, workspace, go).filter { if (words.isEmpty()) it.first else it.answers(words) }
    val run = { one: Found ->
        close()
        one.act()
    }
    KitSheet(title = places.find, leave = "Cancel", onLeave = close, holdHeight = true) {
        Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            Field("", typed, { typed = it }, prompt = "A computer, a tab or an action", focusRequester = focus, onSubmit = { found.firstOrNull()?.let(run) })
            Column {
                for (one in found) FoundRow(one) { run(one) }
                if (found.isEmpty()) KitText("Nothing has that name.", Type.body, Modifier.padding(horizontal = Kit.s8), color = Kit.colors.muted)
            }
        }
    }
}

private fun offers(model: AppModel, workspace: Workspace, go: (Place) -> Unit): List<Found> = buildList {
    val computers = workspace.computers.sections.flatMap { it.rows }
    for (row in computers) {
        add(Found(row.label, "${row.name} open screen computer", row.kind.icon, computer = row) { workspace.act(row.press, row.name) })
    }
    for (item in workspace.view.items) {
        val name = if (" · " in item.title) item.title else "${item.title} · ${item.what}"
        add(Found(name, "show open tab", item.kind.icon, first = false) {
            workspace.show(item.id)
            workspace.showOver(true)
        })
    }
    for (host in model.hosts) {
        val (port, why) = model.shell(host)
        if (why != null) continue
        add(Found("Open Terminal on ${host.label}", "shell ssh ${host.name}", Icon.TERMINAL, first = false) { workspace.showTerminal(host.name, port) })
        add(Found("Browse Files on ${host.label}", "sftp folder download upload ${host.name}", Icon.FOLDER, first = false) { workspace.openFiles(host.name, port) })
    }
    for (place in Place.entries) add(Found(place.label, "go page theme dark light text size".takeIf { place == Place.SETTINGS }.orEmpty(), place.icon) { go(place) })
    val page = homePage(model.devices, workspace.standings(), model.groups.map { it.name }, HomeChoice(tries = true))
    page.openAll?.let { all -> add(Found(all.label, "side by side every computer connect", Icon.COLUMNS) { model.start(all.flow) }) }
    model.fleetMenu?.let { menu ->
        for ((entry, icon, words) in listOf(
            Triple(menu.add, Icon.PLUS, "join pair new"),
            Triple(menu.recovery, Icon.KEY, "recovery code"),
            Triple(menu.guest, Icon.ARROW_RIGHT, "invite guest visit"),
        )) {
            add(Found(entry.label, words, icon) { startEntry(model, entry) })
        }
    }
    if (model.hosts.any { model.shell(it).second == null }) {
        add(Found(uniffi.pace_client.runningWords(null).row, "kept shells", Icon.LIST) { workspace.keptEverywhere() })
    }
}

@Composable
private fun FoundRow(one: Found, act: () -> Unit) {
    val kit = Kit.colors
    Row(
        Modifier
            .fillMaxWidth()
            .clip(Kit.continuous(Kit.radiusRow))
            .clickable(role = Role.Button, onClick = act)
            .defaultMinSize(minHeight = if (one.computer != null) 52.dp else Kit.control)
            .padding(horizontal = Kit.s8, vertical = Kit.s4)
            .semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(Kit.s12),
    ) {
        // Every row's words start in one column.
        Box(Modifier.width(Tokens.Sidebar.thumb[0].dp), contentAlignment = Alignment.Center) {
            val computer = one.computer
            if (computer != null) RowPicture(computer.picture, computer.kind, Kit.radiusThumb) else KitIcon(one.icon, size = Kit.iconPlace, color = kit.muted)
        }
        KitText(one.label, if (one.computer != null) Type.name else Type.label, Modifier.weight(1f), maxLines = 2)
        one.computer?.let { StatusLine(it.lamp, it.working, it.status, emptyList(), Type.small) }
    }
}

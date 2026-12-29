package com.paceremote.app

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import uniffi.pace_client.FlowEntry
import uniffi.pace_client.Reach

/** A row of a menu that starts one of the fleet's flows: its label, and why not under it when it is disabled. */
fun entry(model: AppModel, entry: FlowEntry?, icon: Icon, divided: Boolean = false): MenuRow? = entry?.let {
    MenuRow(it.label, icon, enabled = it.enabled, why = it.why, danger = it.danger, divided = divided) { model.start(it.flow) }
}

/**
 * A computer's menu, the same from its card, its row in the Fleet table
 * and its place in the sidebar.
 */
fun computerMenu(context: Context, model: AppModel, workspace: Workspace, computer: String): List<MenuRow> {
    val host = model.hosts.firstOrNull { it.name == computer } ?: return emptyList()
    val answers = model.checks[host.address]?.reach is Reach.Ready
    val (port, why) = model.shell(host)
    // What needs the computer, while the last check found it silent. A
    // press on its card still tries: that check can be minutes old.
    val gone = model.offlineWhy(host)
    val noShell = why ?: gone
    val terminalFirst = why == null && host.name in Settings.terminalFirst
    val flows = model.menus[host.name]
    val rows = mutableListOf<MenuRow>()
    // Whose menu it is; its address is under Set Address, where it is
    // what the row is about.
    val role = uniffi.pace_client.roleWords(host.role)
    rows += MenuRow(if (role.badge) "${host.label} · ${role.label}" else host.label, note = true)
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
        if (!answers) entry(model, flows.wake, Icon.POWER, divided = true)?.let { rows += it }
        entry(model, flows.guest, Icon.QR, divided = answers)?.let { rows += it }
        entry(model, flows.activity, Icon.LIST)?.let { rows += it }
    }
    // The rarer rows after them, under one heading: who may use it, its
    // address, its groups, what a tap on its card does.
    rows += MenuRow("More", note = true, divided = true)
    if (flows != null) entry(model, flows.admin, Icon.KEY)?.let { rows += it }
    rows += MenuRow(
        "Set Address…", Icon.NETWORK,
        hint = "Where this ${ThisDevice.word} reaches ${host.label}, for when it can't find it.",
    ) { model.addressFor = host }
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
    return rows
}

/** A device's menu: what the fleet's flows offer for one that shares no screen. */
fun deviceMenu(model: AppModel, name: String): List<MenuRow> {
    val flows = model.menus[name] ?: return emptyList()
    return listOfNotNull(
        entry(model, flows.admin, Icon.KEY),
        entry(model, flows.rename, Icon.PENCIL),
        entry(model, flows.remove, Icon.TRASH, divided = true),
    )
}

/** A group's menu, under its chip's long press; nothing for the chip of every computer. */
fun groupMenu(model: AppModel, group: String): List<MenuRow> {
    if (group.isEmpty()) return emptyList()
    val menu = model.device?.groupMenu(group) ?: return emptyList()
    return listOfNotNull(entry(model, menu.rename, Icon.PENCIL), entry(model, menu.delete, Icon.TRASH, divided = true))
}


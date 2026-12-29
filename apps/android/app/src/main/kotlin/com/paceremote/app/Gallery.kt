package com.paceremote.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.unit.dp
import uniffi.pace_client.FlowKind
import uniffi.pace_client.Tone
import uniffi.pace_client.galleryNotices
import uniffi.pace_client.galleryPages
import uniffi.pace_client.adminLockChip
import uniffi.pace_client.fleetIdLarge
import uniffi.pace_client.groupedFleetId

/**
 * The component gallery (docs/development.md, "The Component Gallery"):
 * every shared component in its states, for side-by-side parity shots.
 * `--ez PaceGallery true` (debug builds) shows it in place of the pages;
 * nothing in the app leads here. What only the app draws (the lock chip,
 * the Fleet ID's large print) comes first, then the gallery flow, which
 * every app draws from the same blocks (`FlowKind.Gallery`).
 */
@Composable
fun GalleryScreen(model: AppModel, workspace: Workspace) {
    val device = model.device ?: return
    val walk = remember(device) { Walk(device, FlowKind.Gallery, model) }
    DisposableEffect(walk) { onDispose { walk.close() } }
    var large by remember { mutableStateOf(false) }
    val fleetId = "85854a2cc0de1f2e9b7d3a61e04f5c28"
    if (large) LargeCodeSheet(fleetIdLarge(fleetId)) { large = false }
    Box(Modifier.fillMaxSize()) {
        PageColumn(gap = Kit.s24, topSafeArea = true) {
            // The notices first, still, in their states: a page's, then
            // those over a picture, the same samples every app draws.
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Notices")
                val samples = galleryNotices()
                for (n in samples.filter { !it.overPicture }) {
                    Notice(
                        NoticeWords(n.title, n.detail.ifEmpty { null }, n.action.ifEmpty { null }, n.tone.noticeLamp, working = n.tone == Tone.WORKING),
                        quietMark = true,
                        perform = if (n.action.isEmpty()) null else ({}),
                        dismiss = {},
                    )
                }
                Column(
                    Modifier.fillMaxWidth().background(Kit.pictureGround).padding(vertical = Kit.s16),
                    verticalArrangement = Arrangement.spacedBy(Kit.s16),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    for (n in samples.filter { it.overPicture }) {
                        Notice(
                            NoticeWords(n.title, n.detail.ifEmpty { null }, n.action.ifEmpty { null }),
                            perform = if (n.action.isEmpty()) null else ({}),
                            dismiss = {},
                            overPicture = true,
                        )
                    }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Lock Chip")
                // Each state with what it is beside it, as every platform's
                // gallery shows them: the two Locked chips differ only in
                // what a tap offers.
                for ((state, what) in listOf(
                    Triple(true, 14u, false) to "Unlocked",
                    Triple(false, null, true) to "Locked, Unlocks Here",
                    Triple(false, null, false) to "Locked, Asks at the Next Change",
                )) {
                    val (unlocked, minutes, now) = state
                    Row(horizontalArrangement = Arrangement.spacedBy(Kit.s12), verticalAlignment = Alignment.CenterVertically) {
                        adminLockChip(admin = true, staysUnlocked = true, unlocked = unlocked, minutesLeft = minutes, canUnlockNow = now)
                            ?.let { LockChipView(it) {} }
                        KitText(what, Type.small, color = Kit.colors.muted)
                    }
                }
            }
            // The kit's Menu, every kind of row in it.
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Menu")
                var menuOpen by remember { mutableStateOf(false) }
                Box {
                    KitButton("Open the Menu", { menuOpen = true })
                    KitMenu(
                        menuOpen, { menuOpen = false },
                        listOf(
                            MenuRow("Open studio", Icon.DESKTOP) {},
                            MenuRow("Terminal on studio", Icon.TERMINAL) {},
                            MenuRow("Browse Files", Icon.FOLDER, enabled = false) {},
                            MenuRow("Picture", note = true, divided = true),
                            MenuRow("Balanced", checked = true) {},
                            MenuRow("Save Data", checked = false) {},
                            MenuRow("Remove studio…", Icon.TRASH, danger = true, divided = true) {},
                        ),
                    )
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Fleet ID")
                KitText(groupedFleetId(fleetId), Type.code, Modifier.clickable { large = true })
            }
            GalleryPagesView(model, workspace)
            // The laptop pose's deck at the size it has under the crease:
            // the iPhone Duo's under a screen, an Android foldable's under
            // a terminal.
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                SectionHeading("Laptop Deck")
                KitText("Under a screen, 455 tall (iPhone Duo)", Type.small, color = Kit.colors.muted)
                com.paceremote.app.session.DeckPreview("linux", true, Modifier.widthIn(max = 669.dp).fillMaxWidth().height(455.dp))
                KitText("Under a terminal, 336 tall (an Android foldable)", Type.small, color = Kit.colors.muted)
                com.paceremote.app.session.DeckPreview("macos", false, Modifier.widthIn(max = 841.dp).fillMaxWidth().height(336.dp))
            }
            FlowPage(walk)
        }
        NoticeStack(
            model.notices,
            fromTop = !Kit.wide,
            modifier = Modifier
                .align(if (Kit.wide) Alignment.BottomEnd else Alignment.TopCenter)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .padding(horizontal = Kit.pageSide, vertical = if (Kit.wide) Kit.s24 else Kit.s8),
            perform = { model.start(it.flow) },
        )
    }
}

/** The pages' own pieces, made by the core from a sample fleet with a computer in each state. */
@Composable
private fun GalleryPagesView(model: AppModel, workspace: Workspace) {
    val pages = remember { galleryPages(tries = true) }
    val width = LocalConfiguration.current.screenWidthDp.dp - Kit.pageSide * 2
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
        SectionHeading(pages.home.title)
        Chips(pages.home.chips, { it.label }, { it.chosen }, onPick = {})
        pages.home.lead?.let { LeadCard(model, workspace, it, beside = Kit.wide, width = width.coerceAtMost(Kit.pageMax)) }
        val columns = if (Kit.wide) 3 else 2
        for (row in pages.home.cards.chunked(columns)) {
            Row(horizontalArrangement = Arrangement.spacedBy(Kit.s12)) {
                for (card in row) Box(Modifier.weight(1f)) { PictureCard(model, workspace, card, width / columns) }
                repeat(columns - row.size) { Box(Modifier.weight(1f)) }
            }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
        SectionHeading(pages.fleet.title)
        Chips(pages.fleet.chips, { it.label }, { it.chosen }, onPick = {})
        FleetTableView(model, workspace, pages.fleet, columns = Kit.wide)
    }
}

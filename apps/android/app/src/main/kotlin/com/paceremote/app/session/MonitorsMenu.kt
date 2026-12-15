package com.paceremote.app.session

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.paceremote.app.Divider
import com.paceremote.app.Icon
import com.paceremote.app.Kit
import com.paceremote.app.KitIcon
import com.paceremote.app.KitText
import com.paceremote.app.Type
import uniffi.pace_client.JoinWay
import uniffi.pace_client.MonitorList

/** The text size at which a row's size goes under its name, as the bar's name takes a line to itself. */
private const val STACK_SCALE = 1.3f

/**
 * The Monitors menu (brand/README.md, "Menu" and "Session Bar"): the map
 * of the computer's screens at their places, its own monitors with their
 * sizes, the two ways to add a screen, then Next Monitor, Privacy Screen
 * and One Screen While Connected. A tile and its row choose the same; the one row the picture
 * shows is checked. A row the computer cannot do is muted, with its reason
 * under it. Every word comes from the shared core (`list.menu`).
 *
 * It opens in the Session Bar's panel, as wide as the panel, which scrolls
 * it where it is taller than the room. A name is never cut: its size goes
 * under it where both do not fit on one line, and at the largest text
 * sizes always.
 */
@Composable
fun MonitorsMenu(
    list: MonitorList,
    hostName: String,
    choose: (String?) -> Unit,
    add: (JoinWay) -> Unit,
    privacy: (Boolean) -> Unit,
    oneScreen: (Boolean, Boolean) -> Unit,
) {
    val stacked = LocalDensity.current.fontScale >= STACK_SCALE
    Column(Modifier.fillMaxWidth()) {
        MenuContent(list, hostName, null, stacked, choose, add, privacy, oneScreen)
    }
}

/** The menu's rows, in a popover `width` wide, or as wide as a sheet's (null). */
@Composable
private fun MenuContent(
    list: MonitorList,
    hostName: String,
    width: Dp?,
    stacked: Boolean,
    choose: (String?) -> Unit,
    add: (JoinWay) -> Unit,
    privacy: (Boolean) -> Unit,
    oneScreen: (Boolean, Boolean) -> Unit,
) {
    val kit = Kit.colors
    val menu = list.menu
    // The computer's own monitors were chosen there, in its dialog; a
    // screen made for this device can still be left for them.
    val fixed = list.chosenOnHost && !list.fittedShown
    val enabled = !fixed
    Column {
            if (fixed) {
                KitText(
                    "Chosen in $hostName's screen-sharing dialog.", Type.small,
                    Modifier.padding(horizontal = Kit.s12, vertical = Kit.s8), color = kit.muted,
                )
            }
            Column(Modifier.alpha(if (enabled) 1f else Kit.disabledAlpha)) {
                // The screens at their places, to scale, at most 88 tall,
                // centered, an added one where it really is. Tiles carry
                // no words; the rows name them.
                if (menu.tiles.size > 1) {
                    val w = menu.mapWidth.toFloat()
                    val h = menu.mapHeight.toFloat()
                    // A menu measures its content's intrinsic size, which a
                    // layout that reads its constraints cannot answer: the
                    // width is the menu's own, known here; a sheet's is read.
                    val mod = Modifier
                        .fillMaxWidth()
                        .padding(top = Kit.s12, bottom = Kit.s8)
                    val tiles: @Composable (Float) -> Unit = { full ->
                        val room = full - 24f
                        val scale = if (w > 0 && h > 0) minOf(room / w, 88f / h) else 0f
                        val mapW = w * scale
                        val mapH = h * scale
                        Box(Modifier.fillMaxWidth().height(mapH.dp)) {
                            menu.tiles.forEach { tile ->
                                val id = tile.monitor
                                val shape = Kit.continuous(Kit.radiusKey)
                                Box(
                                    Modifier
                                        .offset(((full - mapW) / 2 + tile.x * mapW + 1).dp, (tile.y * mapH + 1).dp)
                                        .size((tile.width * mapW - 2).dp, (tile.height * mapH - 2).dp)
                                        .background(if (tile.chosen) kit.accentSoft else kit.rowHover, shape)
                                        .then(
                                            if (id != null) {
                                                Modifier.border(Kit.border1, if (tile.chosen) kit.accent else kit.borderStrong, shape)
                                            } else {
                                                // What Pace Remote made, not a monitor the computer has.
                                                Modifier.dashedBorder(if (tile.chosen) kit.accent else kit.borderStrong)
                                            },
                                        )
                                        .clickable(enabled = enabled && id != null) { choose(id) }
                                        .semantics {
                                            contentDescription =
                                                list.monitors.firstOrNull { it.id == id }?.shownName ?: "Added Screen"
                                        },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    // Its number, as its row names it, so no
                                    // tile is an empty box.
                                    if (tile.label.isNotEmpty()) {
                                        KitText(tile.label, Type.label, color = if (tile.chosen) kit.accentText else kit.muted)
                                    }
                                }
                            }
                        }
                    }
                    if (width != null) Box(mod) { tiles(width.value) } else BoxWithConstraints(mod) { tiles(maxWidth.value) }
                    Divider(Modifier.padding(vertical = Kit.s4))
                }
                Heading(menu.ownHeading)
                GroupHint(menu.ownHint)
                // All Monitors first: the computer exactly as it is set up.
                if (list.canShowAll) MonitorRow("All Monitors", menu.allSize, list.allShown, enabled, stacked = stacked) { choose(null) }
                for (monitor in list.monitors) {
                    MonitorRow(monitor.shownName, monitor.sizeWords, monitor.shown && !list.allShown, enabled, stacked = stacked) { choose(monitor.id) }
                }
            }
            if (menu.addRows.isNotEmpty()) {
                Divider(Modifier.padding(vertical = Kit.s4))
                Heading(menu.addHeading)
                GroupHint(menu.addHint)
                for (way in menu.addRows) {
                    MonitorRow(way.label, "", way.chosen, enabled = way.acts, muted = !way.can) {
                        add(way.way)
                    }
                    Reason(way.whyNot.ifEmpty { way.hint })
                }
            }
            if (list.saysPrivacy) {
                Divider(Modifier.padding(vertical = Kit.s4))
                val can = list.canBlank || list.privacyOn
                MonitorRow(menu.privacy, "", list.privacyOn, enabled = can, muted = !can) {
                    privacy(!list.privacyOn)
                }
                Reason(if (list.privacyOn) menu.privacyHint else list.cannotBlank.ifEmpty { menu.privacyHint })
            }
            if (list.saysOneScreen) {
                Divider(Modifier.padding(vertical = Kit.s4))
                val can = list.canOneScreen || list.oneScreenOn
                MonitorRow(menu.oneScreen, "", list.oneScreenOn, enabled = can, muted = !can) {
                    oneScreen(!list.oneScreenOn, list.oneScreenSized)
                }
                Reason(if (list.oneScreenOn) menu.oneScreenHint else list.cannotOneScreen.ifEmpty { menu.oneScreenHint })
                MonitorRow(
                    menu.oneScreenSized, "", list.oneScreenOn && list.oneScreenSized,
                    enabled = list.oneScreenOn, muted = !list.oneScreenOn,
                ) {
                    oneScreen(true, !list.oneScreenSized)
                }
                Reason(if (list.oneScreenOn) list.oneScreenNote.ifEmpty { menu.oneScreenSizedHint } else menu.oneScreenSizedHint)
            }
    }
}

/** A dashed border, for the added screen on the map (brand/README.md, "Menu"). */
private fun Modifier.dashedBorder(color: androidx.compose.ui.graphics.Color) = drawBehind {
    val line = Kit.border1.toPx()
    drawRoundRect(
        color = color,
        topLeft = Offset(line / 2, line / 2),
        size = Size(size.width - line, size.height - line),
        cornerRadius = CornerRadius(Kit.radiusKey.toPx()),
        style = Stroke(line, pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 3.dp.toPx()))),
    )
}

/** What a group's rows do, under its heading, in line with it. */
@Composable
private fun GroupHint(text: String) {
    if (text.isEmpty()) return
    KitText(
        text, Type.small,
        Modifier.padding(start = Kit.s8, end = Kit.s8, bottom = Kit.s4),
        color = Kit.colors.muted,
    )
}

/** A group's heading: what its choices do to the computer. */
@Composable
private fun Heading(text: String) {
    KitText(
        text, Type.label,
        Modifier
            .padding(start = Kit.s8, end = Kit.s8, top = Kit.s8, bottom = Kit.s4)
            .semantics { heading() },
        color = Kit.colors.text,
    )
}

/** What the row above does, or why the computer cannot. */
@Composable
private fun Reason(why: String) {
    if (why.isEmpty()) return
    KitText(
        why, Type.small,
        Modifier.padding(start = Kit.s8 + Kit.icon + Kit.s8, end = Kit.s8, bottom = Kit.s8),
        color = Kit.colors.muted,
    )
}

@Composable
private fun MonitorRow(
    name: String,
    value: String,
    chosen: Boolean,
    enabled: Boolean,
    muted: Boolean = false,
    /** The size under the name, as at the largest text sizes. */
    stacked: Boolean = false,
    action: () -> Unit,
) {
    val kit = Kit.colors
    val color = if (chosen) kit.accentText else if (muted) kit.muted else kit.text
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = Kit.control)
            .clip(Kit.continuous(Kit.concentric(Kit.radiusCard, Kit.s4)))
            .clickable(enabled = enabled, onClick = action)
            .padding(horizontal = Kit.s8)
            // The row is read once, as its name and size: its texts are not
            // read again after it (TalkBack read a checked row twice).
            .clearAndSetSemantics {
                contentDescription = if (value.isEmpty()) name else "$name, $value"
                selected = chosen
            },
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // The check's column stays clear, so the names line up.
        Box(Modifier.width(Kit.icon)) { if (chosen) KitIcon(Icon.CHECK, size = Kit.icon, color = color) }
        if (stacked) {
            Column(Modifier.weight(1f).padding(vertical = Kit.s4), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                KitText(name, Type.label, color = color)
                if (value.isNotEmpty()) KitText(value, Type.code, color = kit.muted)
            }
        } else {
            // The name whole, wrapping; the size beside it on one line.
            KitText(name, Type.label, Modifier.weight(1f), color = color)
            if (value.isNotEmpty()) KitText(value, Type.code, color = kit.muted, maxLines = 1)
        }
    }
}

package com.paceremote.app

import android.content.Context
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import uniffi.pace_client.FlowKind
import uniffi.pace_client.SidebarRow
import uniffi.pace_client.tailscaleRow

/** What the sidebar and the rail do, whichever is drawn. */
class SidebarActs(
    /** The page in front; null while something open is. */
    val place: Place?,
    val go: (Place) -> Unit,
    /** Folds the sidebar, or unfolds the rail; null in a window with room for the rail alone. */
    val fold: (() -> Unit)?,
)

/**
 * The window's left column on its ground (brand/README.md, "Sidebar"),
 * sized for a finger: Find, the places, then the fleet's computers, each
 * with its last picture, in an order that never changes under it.
 */
@Composable
fun Sidebar(model: AppModel, workspace: Workspace, acts: SidebarActs) {
    val context = LocalContext.current
    val list = workspace.computers
    val pad = Tokens.Sidebar.padding.dp
    Column(
        Modifier
            .width(Tokens.Size.sidebar.dp)
            .fillMaxHeight()
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical))
            .padding(start = pad, end = pad, bottom = pad),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(Tokens.Size.titleRow.dp)
                .padding(start = Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Wordmark(17.dp)
            Spacer(Modifier.weight(1f))
            acts.fold?.let { IconButton(Icon.SIDEBAR, places.foldSidebar, it, tint = Kit.colors.muted, size = Kit.iconPlace) }
        }
        FindField { model.finding = true }
        Spacer(Modifier.height(Tokens.Sidebar.searchBottom.dp))
        for (place in listOf(Place.HOME, Place.FLEET)) PlaceRow(place.icon, place.label, acts.place == place) { acts.go(place) }
        // The heading, its plus in line with the rows' right edge.
        Row(
            Modifier
                .fillMaxWidth()
                .padding(start = Tokens.Sidebar.rowInset.dp, top = Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitText(list.title, Type.caption, Modifier.weight(1f).semantics { heading() }, color = Kit.colors.faint, maxLines = 1)
            model.fleetMenu?.add?.let { add ->
                IconButton(Icon.PLUS, add.label, { startEntry(model, add) }, tint = Kit.colors.muted, size = Kit.icon)
            }
        }
        val scroll = rememberLazyListState()
        LazyColumn(Modifier.weight(1f).fadesWhereCut(scroll), scroll, verticalArrangement = Arrangement.spacedBy(Tokens.Sidebar.rowGap.dp)) {
            if (list.sideBySide.isNotEmpty()) {
                item(key = "side by side") {
                    PlaceRow(Icon.COLUMNS, list.sideBySide, workspace.shown && workspace.view.grid) { workspace.showSideBySide() }
                }
            }
            for (section in list.sections) {
                if (section.title.isNotEmpty()) {
                    item(key = "section ${section.title}") {
                        KitText(
                            section.title, Type.caption,
                            Modifier
                                .padding(start = Tokens.Sidebar.rowInset.dp, top = Kit.s12, bottom = Kit.s4)
                                .semantics { heading() },
                            color = Kit.colors.faint, maxLines = 1,
                        )
                    }
                }
                items(section.rows, key = { "computer ${it.name}" }) { row ->
                    ComputerRow(context, model, workspace, row)
                }
            }
        }
        Spacer(Modifier.height(Kit.s8))
        // Only while it needs the person.
        tailscaleRow(false, model.keyWarning)?.let { row ->
            GroundRow(false, row.word, { model.start(FlowKind.Tailscale) }) {
                Box(Modifier.width(Kit.iconPlace), contentAlignment = Alignment.Center) { Lamp(row.lamp) }
                Spacer(Modifier.width(Tokens.Sidebar.iconGap.dp))
                KitText(row.word, Type.label, maxLines = 1)
            }
        }
        PlaceRow(Place.SETTINGS.icon, Place.SETTINGS.label, acts.place == Place.SETTINGS) { acts.go(Place.SETTINGS) }
    }
}

/** Find or Do Anything, set into the ground: it opens the palette. */
@Composable
private fun FindField(open: () -> Unit) {
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    Row(
        Modifier
            .fillMaxWidth()
            .height(Kit.control)
            .focusRing(source, Kit.radiusControl)
            .sink(press)
            .clip(Kit.continuous(Kit.radiusControl))
            .background(kit.groundQuiet)
            .combinedClickable(source, indication = null, role = Role.Button, onClick = open)
            .padding(horizontal = Tokens.Sidebar.rowInset.dp),
        horizontalArrangement = Arrangement.spacedBy(Kit.s8 + Kit.s2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KitIcon(Icon.SEARCH, size = Kit.icon, color = kit.muted)
        KitText(places.find, Type.label, color = kit.muted, maxLines = 1)
    }
}

/** A row of the sidebar: nothing behind it, lighter while pressed, the surface while chosen. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun GroundRow(
    on: Boolean,
    name: String,
    press: () -> Unit,
    height: Dp = Kit.control,
    corner: Dp = Kit.radiusControl,
    inset: Dp = Tokens.Sidebar.rowInset.dp,
    hold: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val kit = Kit.colors
    val view = LocalView.current
    val source = remember { MutableInteractionSource() }
    val down = Kit.press(source)
    val shape = Kit.continuous(corner)
    Row(
        Modifier
            .fillMaxWidth()
            .height(height)
            .focusRing(source, corner)
            .sink(down)
            .clip(shape)
            .background(if (on) kit.surface else kit.groundHover.copy(alpha = down))
            .then(if (on) Modifier.border(Kit.border1, kit.border, shape) else Modifier)
            .combinedClickable(
                source, indication = null, role = Role.Tab,
                onLongClickLabel = hold?.let { places.more },
                onLongClick = hold?.let {
                    {
                        Haptics.selection(view)
                        it()
                    }
                },
            ) {
                if (!on) Haptics.selection(view)
                press()
            }
            .clearAndSetSemantics {
                contentDescription = name
                role = Role.Tab
                selected = on
            }
            .padding(horizontal = inset),
        verticalAlignment = Alignment.CenterVertically,
    ) { content() }
}

@Composable
private fun PlaceRow(icon: Icon, label: String, on: Boolean, go: () -> Unit) {
    val color = if (on) Kit.colors.accentText else Kit.colors.muted
    GroundRow(on, label, go) {
        KitIcon(icon, size = Kit.iconPlace, color = color)
        Spacer(Modifier.width(Tokens.Sidebar.iconGap.dp))
        KitText(label, Type.label, color = color, maxLines = 1)
    }
}

/** A computer: its last picture, name and status. */
@Composable
private fun ComputerRow(context: Context, model: AppModel, workspace: Workspace, row: SidebarRow) {
    var menu by remember { mutableStateOf(false) }
    val chosen = row.front && !workspace.view.grid
    Box {
        GroundRow(
            chosen, row.spoken, { workspace.act(row.press, row.name) },
            height = maxOf(Tokens.Sidebar.computerRow.dp, Kit.lines(Type.name, Type.caption) + Kit.s12),
            corner = Kit.radiusRow, inset = Tokens.Sidebar.computerInset.dp, hold = { menu = true },
        ) {
            RowPicture(row.picture, row.kind, Kit.radiusThumb, ground = Kit.colors.groundQuiet)
            Spacer(Modifier.width(Tokens.Sidebar.thumbGap.dp))
            Column {
                KitText(row.label, Type.name, maxLines = 1)
                StatusLine(row.lamp, row.working, row.status, emptyList(), Type.caption)
            }
        }
        if (menu) KitMenu(true, { menu = false }, computerMenu(context, model, workspace, row.name))
    }
}

/** The sidebar folded (brand/README.md, "Rail"): the computers' pictures alone, with a lamp for what is open. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Rail(model: AppModel, workspace: Workspace, acts: SidebarActs) {
    val kit = Kit.colors
    val context = LocalContext.current
    val list = workspace.computers
    val icon = Tokens.Rail.icon.dp
    Column(
        Modifier
            .width(Tokens.Size.rail.dp)
            .fillMaxHeight()
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical))
            .padding(bottom = Tokens.Sidebar.padding.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.height(Tokens.Size.titleRow.dp), contentAlignment = Alignment.Center) { Mark(20.dp) }
        RailIcon(Icon.SEARCH, places.find, false, icon) { model.finding = true }
        for (place in listOf(Place.HOME, Place.FLEET)) RailIcon(place.icon, place.label, acts.place == place, icon) { acts.go(place) }
        Spacer(Modifier.height(Kit.s8))
        val scroll = rememberLazyListState()
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth().fadesWhereCut(scroll), scroll,
            verticalArrangement = Arrangement.spacedBy(Tokens.Rail.gap.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            // The ring and the lamp reach past a picture.
            contentPadding = androidx.compose.foundation.layout.PaddingValues(vertical = Kit.s4),
        ) {
            if (list.sideBySide.isNotEmpty()) {
                item(key = "side by side") {
                    RailIcon(Icon.COLUMNS, list.sideBySide, workspace.shown && workspace.view.grid, icon) { workspace.showSideBySide() }
                }
            }
            items(list.sections.flatMap { it.rows }, key = { "computer ${it.name}" }) { row ->
                RailPicture(context, model, workspace, row)
            }
            model.fleetMenu?.add?.let { add ->
                item(key = "add") { RailIcon(Icon.PLUS, add.label, false, icon) { startEntry(model, add) } }
            }
        }
        tailscaleRow(false, model.keyWarning)?.let { row ->
            Box(
                Modifier
                    .size(Kit.control)
                    .combinedClickable(role = Role.Button) { model.start(FlowKind.Tailscale) }
                    .clearAndSetSemantics { contentDescription = row.word },
                contentAlignment = Alignment.Center,
            ) { Lamp(row.lamp) }
        }
        acts.fold?.let { RailIcon(Icon.SIDEBAR, places.unfoldSidebar, false, icon, it) }
        RailIcon(Place.SETTINGS.icon, Place.SETTINGS.label, acts.place == Place.SETTINGS, icon) { acts.go(Place.SETTINGS) }
    }
}

/** A list that goes on past an edge fades into it, as the strip does. */
private fun Modifier.fadesWhereCut(list: LazyListState): Modifier = this
    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        val fade = Kit.s24.toPx()
        val cut = size.copy(height = fade)
        if (list.canScrollBackward) {
            drawRect(Brush.verticalGradient(listOf(Color.Transparent, Color.Black), 0f, fade), size = cut, blendMode = BlendMode.DstIn)
        }
        if (list.canScrollForward) {
            val top = size.height - fade
            drawRect(Brush.verticalGradient(listOf(Color.Black, Color.Transparent), top, size.height), Offset(0f, top), cut, blendMode = BlendMode.DstIn)
        }
    }

@Composable
private fun RailIcon(icon: Icon, name: String, on: Boolean, size: Dp, go: () -> Unit) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusControl)
    val view = LocalView.current
    val source = remember { MutableInteractionSource() }
    Named(
        name, source,
        Modifier
            .size(Kit.control)
            .then(if (on) Modifier.background(kit.surface, shape).border(Kit.border1, kit.border, shape) else Modifier)
            .semantics { selected = on },
    ) { hold ->
        IconButton(
            icon, name, go, tint = if (on) kit.accentText else kit.muted, size = size, source = source,
            onHold = {
                Haptics.selection(view)
                hold()
            },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun RailPicture(context: Context, model: AppModel, workspace: Workspace, row: SidebarRow) {
    val kit = Kit.colors
    val view = LocalView.current
    val (w, h) = Tokens.Rail.thumb.let { it[0].dp to it[1].dp }
    val corner = Kit.radiusThumb + Kit.s2
    val chosen = row.front && !workspace.view.grid
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    var menu by remember { mutableStateOf(false) }
    // A long press opens its menu, which its name heads.
    Named(row.spoken, source) {
        Box(
            Modifier
                .size(w, h)
                .then(if (chosen) Modifier.ring(kit.text, corner) else Modifier.focusRing(source, corner))
                .sink(press)
                .combinedClickable(
                    source, indication = null, role = Role.Tab,
                    onLongClickLabel = places.more,
                    onLongClick = {
                        Haptics.selection(view)
                        menu = true
                    },
                ) { workspace.act(row.press, row.name) }
                .clearAndSetSemantics {
                    contentDescription = row.spoken
                    role = Role.Tab
                    selected = chosen
                },
        ) {
            LastPictureView(row.picture, row.kind, Kit.continuous(corner), w, Kit.iconTouch, Modifier.size(w, h), ground = kit.groundQuiet)
        }
        // On what is open here alone: its lamp, in a ring of the ground.
        if (row.open) {
            val out = Tokens.Rail.lampOut.dp
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(out, out)
                    .size(Tokens.Rail.lamp.dp)
                    .background(kit.ground, CircleShape)
                    .padding(Tokens.Rail.lampRing.dp),
                contentAlignment = Alignment.Center,
            ) {
                if (row.working) Spinner(Tokens.Rail.lamp.dp - Tokens.Rail.lampRing.dp * 2) else Box(Modifier.size(Kit.lamp).background(row.lamp.color(), CircleShape))
            }
        }
        if (menu) KitMenu(true, { menu = false }, computerMenu(context, model, workspace, row.name))
    }
}

/** The mark alone, in the text color. */
@Composable
private fun Mark(height: Dp) {
    Image(
        painterResource(R.drawable.mark), contentDescription = "Pace Remote",
        modifier = Modifier.height(height), colorFilter = ColorFilter.tint(Kit.colors.text),
    )
}

package com.paceremote.app

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import uniffi.pace_client.CardAct
import uniffi.pace_client.CardButton
import uniffi.pace_client.ComputerCard
import uniffi.pace_client.FlowEntry
import uniffi.pace_client.HomeChoice
import uniffi.pace_client.HomePage
import uniffi.pace_client.LampKind
import uniffi.pace_client.homePage
import uniffi.pace_client.placeWords

/** The words of the app's places, the same on every platform. */
val places = placeWords()

/** Text this large (Android's accessibility sizes) takes one column, and a card's status a line of its own. */
val largeText: Boolean
    @Composable get() = LocalDensity.current.fontScale >= 1.3f

/**
 * Home: the computers this device opens, and nothing else. The core says
 * which leads, the others' order, every word and what each press does
 * (`home_page`).
 */
@Composable
fun HomeScreen(model: AppModel, workspace: Workspace) {
    val context = LocalContext.current
    var search by rememberSaveable { mutableStateOf("") }
    var searching by rememberSaveable { mutableStateOf(false) }
    val page by remember(workspace) {
        derivedStateOf {
            homePage(
                model.devices, workspace.standings(delays = true), model.groups.map { it.name },
                HomeChoice(group = Settings.shownGroup, search = search, manages = model.manages, tries = true),
            )
        }
    }
    val framed = LocalFramed.current
    Page(model, wide = true) {
        PageHeader(page.title) {
            HomeActions(model, page, framed, searching) {
                searching = !searching
                if (!searching) search = ""
            }
        }
        if (searching || search.isNotEmpty()) {
            SearchField(search, places.searchComputers, { search = it }) {
                searching = false
                search = ""
            }
        }
        PageProblem(model)
        // Where no sidebar says it.
        if (!framed) KeyBanner(model)
        page.offline?.let { offline ->
            FlowBanner(uniffi.pace_client.Tone.WARNING, offline.title, offline.text, if (model.reconnecting) offline.busyAction else offline.action) {
                if (!model.reconnecting) model.reconnect()
            }
        }
        if (page.chips.isNotEmpty()) {
            Chips(
                page.chips, { it.label }, { it.chosen },
                onPick = { Settings.setShownGroup(context, it.group) },
                menu = { chip -> groupMenu(model, chip.group) },
            )
        }
        page.empty?.let { empty ->
            EmptyState(
                empty.title, empty.text, glyph = Icon.DESKTOP,
                actions = model.fleetMenu?.add?.takeIf { empty.add && it.enabled }?.let { add ->
                    { KitButton(add.label, { model.start(add.flow) }, fill = !framed, icon = Icon.PLUS) }
                },
            )
        }
        if (page.noneFound.isNotEmpty()) KitText(page.noneFound, Type.body, color = Kit.colors.muted)
        Cards(model, workspace, page)
        Visits(model, workspace)
    }
}

/** Home's buttons: bare icons on a phone, words where there is room. */
@Composable
private fun HomeActions(model: AppModel, page: HomePage, framed: Boolean, searching: Boolean, search: () -> Unit) {
    val all = page.openAll
    if (framed) {
        if (all != null) KitButton(all.label, { model.start(all.flow) }, icon = Icon.COLUMNS)
        AddButton(model)
    } else {
        HeadIcons {
            if (all != null) HeadIcon(Icon.COLUMNS, all.label) { model.start(all.flow) }
            if (page.search) HeadIcon(Icon.SEARCH, places.search, on = searching, press = search)
            AddIcon(model)
        }
    }
}

/** The lead card, then the others in columns. */
@Composable
private fun Cards(model: AppModel, workspace: Workspace, page: HomePage) {
    val gap = Tokens.Layout.CardGrid.touch.dp
    val large = largeText
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val whole = maxWidth
        val phone = !LocalFramed.current
        val least = Tokens.Card.minWidth.dp
        val fit = ((maxWidth + gap) / (least + gap)).toInt().coerceIn(1, Tokens.Card.columnsMax.toInt())
        val columns = if (large) if (phone) 1 else fit.coerceAtMost(2) else if (phone) maxOf(fit, 2) else fit
        val each = (maxWidth - gap * (columns - 1)) / columns
        // As wide as a page that has room for the words beside the picture.
        val beside = maxWidth + Kit.pageSide * 2 >= Tokens.Lead.stackBelow.dp && !large
        Column(verticalArrangement = Arrangement.spacedBy(gap)) {
            page.lead?.let { card -> key(card.name) { LeadCard(model, workspace, card, beside, whole) } }
            val list = remember { ListMotion() }
            val new = list.take(page.cards.map { it.name })
            Column(Modifier.listFrame(list), verticalArrangement = Arrangement.spacedBy(gap)) {
                for (row in page.cards.chunked(columns)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(gap)) {
                        for (card in row) {
                            key(card.name) {
                                Box(Modifier.weight(1f).inList(list, card.name in new)) { PictureCard(model, workspace, card, each) }
                            }
                        }
                        repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            }
        }
    }
}

/**
 * A computer's card: one surface that does the one thing it is for
 * wherever it is pressed, its menu under a long press. `content` is
 * drawn for the eye; a screen reader hears `card.spoken`. What has a
 * press of its own (`over`) stands on it, outside its press.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CardSurface(
    workspace: Workspace,
    card: ComputerCard,
    corner: Dp,
    modifier: Modifier = Modifier,
    /** The card's menu, from its More or a long press. */
    menu: () -> Unit,
    over: @Composable androidx.compose.foundation.layout.BoxScope.() -> Unit,
    content: @Composable () -> Unit,
) {
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    val shape = Kit.continuous(corner)
    val view = LocalView.current
    Box(modifier.sink(press)) {
        Box(
            Modifier
                .fillMaxWidth()
                .focusRing(source, corner)
                .clip(shape)
                .background(lerp(kit.surface, kit.surfaceHover, press))
                .border(Kit.border1, lerp(kit.border, kit.borderStrong, press), shape)
                .combinedClickable(
                    source, indication = null, role = Role.Button,
                    onLongClickLabel = "${places.more} for ${card.label}", onLongClick = {
                        Haptics.selection(view)
                        menu()
                    },
                ) { workspace.act(card.press, card.name) }
                .clearAndSetSemantics {
                    contentDescription = card.spoken
                    role = Role.Button
                },
        ) { content() }
        over()
    }
}

/** Home's first card: the computer used last (brand/README.md, "Lead Card"). */
@Composable
fun LeadCard(model: AppModel, workspace: Workspace, card: ComputerCard, beside: Boolean, width: Dp) {
    val kit = Kit.colors
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    val inset = Tokens.Lead.inset.dp
    val picture = Kit.continuous(Kit.concentric(Kit.radiusLead, inset))
    val rows = { computerMenu(context, model, workspace, card.name) }
    if (beside) {
        val pad = Tokens.Lead.padding.dp
        val words = width * (1 - Tokens.Lead.pictureShare)
        // On a window as short as a phone held sideways, no taller than
        // what shows between the page's head and the dock.
        val tall = Tokens.Lead.height.dp.coerceAtMost(maxOf(264.dp, LocalConfiguration.current.screenHeightDp.dp * 0.72f))
        CardSurface(workspace, card, Kit.radiusLead, menu = { menu = true }, over = {
            Column(
                Modifier
                    .align(Alignment.BottomStart)
                    .width(words)
                    .padding(start = pad, end = pad, bottom = pad),
                verticalArrangement = Arrangement.spacedBy(Tokens.Lead.gap.dp),
            ) {
                MainButton(model, workspace, card)
                LeadButtons(model, workspace, card, words - pad * 2, menu, { menu = it }, rows)
            }
        }) {
            Row(Modifier.height(tall)) {
                Column(
                    Modifier
                        .width(words)
                        .padding(start = pad, end = Kit.s12, top = pad),
                ) {
                    StatusLine(card.lamp, card.working, card.status, listOf(card.delay), Type.status, strong = true)
                    Spacer(Modifier.height(Kit.s12 + Kit.s2))
                    KitText(card.label, Type.leadWide, maxLines = 1)
                    Spacer(Modifier.height(Kit.s2))
                    WholeParts(card.line, Type.body, kit.muted)
                }
                CardPicture(
                    card, picture, width * Tokens.Lead.pictureShare, Tokens.Coast.glyphLead.dp, pad - inset,
                    Modifier
                        .weight(1f)
                        .fillMaxHeight()
                        .padding(top = inset, bottom = inset, end = inset),
                )
            }
        }
        return
    }
    val large = largeText
    val gap = Tokens.Lead.gap.dp
    CardSurface(workspace, card, Kit.radiusLead, menu = { menu = true }, over = {
        val at = if (large) Alignment.BottomStart else Alignment.BottomEnd
        Row(
            Modifier
                .align(at)
                .padding(horizontal = inset + Kit.s8, vertical = inset + Kit.s4),
            horizontalArrangement = Arrangement.spacedBy(gap),
        ) { LeadIcons(model, workspace, card, menu, { menu = it }, rows) }
    }) {
        Column(Modifier.padding(inset)) {
            CardPicture(
                card, picture, width, Tokens.Coast.glyph.dp, Kit.s8,
                Modifier
                    .fillMaxWidth()
                    .aspectRatio(Tokens.Lead.aspectStacked),
            )
            // Beside the buttons, which stand over this (`over`).
            val shown = card.buttons.size + if (LocalFramed.current) 1 else 0
            val room = (Kit.control + gap) * shown + Kit.s4
            Column(
                Modifier
                    .fillMaxWidth()
                    .padding(start = Kit.s8, end = if (large) Kit.s8 else room + Kit.s8, top = Kit.s12, bottom = Kit.s4),
            ) {
                KitText(card.label, Type.lead, maxLines = 1)
                StatusLine(card.lamp, card.working, card.status, listOf(card.delay) + card.line, Type.labelRegular)
            }
            if (large && shown > 0) Spacer(Modifier.height(Kit.control + Kit.s12))
        }
    }
}

/** The lead's one main button (the core's), its arrow at the right end. */
@Composable
private fun MainButton(model: AppModel, workspace: Workspace, card: ComputerCard) {
    val kit = Kit.colors
    val button = card.main
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    val shape = Kit.continuous(Kit.radiusControl)
    Row(
        Modifier
            .fillMaxWidth()
            .height(Tokens.Lead.control.dp)
            .focusRing(source, Kit.radiusControl)
            .alpha(if (button.enabled && !button.busy) 1f else Kit.disabledAlpha)
            .sink(press)
            .clip(shape)
            .background(lerp(kit.accent, kit.accentHover, press))
            .combinedClickable(source, indication = null, enabled = !button.busy, role = Role.Button) {
                // Its word is Show Screen: the screen, whatever was last in front there.
                doPress(model, workspace, card.name, button, if (button.act is CardAct.Show) CardAct.OpenScreen else button.act)
            }
            .clearAndSetSemantics {
                contentDescription = button.name
                role = Role.Button
            }
            .padding(horizontal = Kit.s16),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KitText(button.label, Type.strong, Modifier.weight(1f), color = kit.onAccent, maxLines = 1)
        if (button.busy) Spinner(color = kit.onAccent) else KitIcon(if (button.act is CardAct.Wake) Icon.POWER else Icon.ARROW_RIGHT, size = Kit.iconPlace, color = kit.onAccent)
    }
}

/** Presses one of a card's buttons: what it does, or why it can't. */
private fun doPress(model: AppModel, workspace: Workspace, computer: String, button: CardButton, act: CardAct = button.act) {
    if (button.enabled) workspace.act(act, computer) else model.explaining = button.name to button.why
}

private val CardButton.icon: Icon
    get() = when (act) {
        is CardAct.OpenTerminal -> Icon.TERMINAL
        is CardAct.BrowseFiles -> Icon.FOLDER
        is CardAct.Wake, is CardAct.Nothing -> Icon.POWER
        else -> Icon.DESKTOP
    }

/** Terminal, Files and More under the main button: with their words while they fit, else as icons of one width. */
@Composable
private fun LeadButtons(
    model: AppModel, workspace: Workspace, card: ComputerCard, room: Dp,
    menu: Boolean, setMenu: (Boolean) -> Unit, rows: () -> List<MenuRow>,
) {
    val worded = room >= 288.dp && LocalDensity.current.fontScale <= 1.1f
    Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Lead.gap.dp)) {
        for (button in card.buttons) {
            QuietButton(button.icon, button.name, if (worded) button.label else "", Modifier.weight(1f), button.enabled) {
                doPress(model, workspace, card.name, button)
            }
        }
        val more = if (worded || card.buttons.isEmpty()) Modifier.width(Kit.control) else Modifier.weight(1f)
        Box(more) {
            QuietButton(Icon.MORE, "${places.more} for ${card.label}", "", Modifier.fillMaxWidth(), true) { setMenu(true) }
            if (menu) KitMenu(true, { setMenu(false) }, rows())
        }
    }
}

/** The same as icons alone, at the right of the words: a phone's lead leaves More to a long press and the Fleet page. */
@Composable
private fun LeadIcons(
    model: AppModel, workspace: Workspace, card: ComputerCard,
    menu: Boolean, setMenu: (Boolean) -> Unit, rows: () -> List<MenuRow>,
) {
    for (button in card.buttons) {
        QuietButton(button.icon, button.name, "", Modifier.width(Kit.control), button.enabled) { doPress(model, workspace, card.name, button) }
    }
    // Nothing stands here on a phone, so the two keep the picture's edge.
    if (LocalFramed.current) {
        Box {
            QuietButton(Icon.MORE, "${places.more} for ${card.label}", "", Modifier.width(Kit.control), true) { setMenu(true) }
            if (menu) KitMenu(true, { setMenu(false) }, rows())
        }
    } else if (menu) {
        KitMenu(true, { setMenu(false) }, rows())
    }
}

/** A Quiet button of the lead card: its icon, with its word where there is room. */
@Composable
private fun QuietButton(icon: Icon, name: String, label: String, modifier: Modifier, enabled: Boolean, press: () -> Unit) {
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    val down = Kit.press(source)
    Row(
        modifier
            .height(Kit.control)
            .focusRing(source, Kit.radiusControl)
            .sink(down)
            .clip(Kit.continuous(Kit.radiusControl))
            .background(lerp(kit.quiet, kit.quietPressed, down))
            .combinedClickable(source, indication = null, role = Role.Button, onClick = press)
            .clearAndSetSemantics {
                contentDescription = name
                role = Role.Button
            }
            .alpha(if (enabled) 1f else Kit.disabledAlpha),
        horizontalArrangement = Arrangement.spacedBy(Kit.s8, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KitIcon(icon, size = if (label.isEmpty()) Kit.iconTouch else Kit.iconPlace)
        if (label.isNotEmpty()) KitText(label, Type.name, maxLines = 1)
    }
}

/** Each other computer on Home (brand/README.md, "Picture Card"). */
@Composable
fun PictureCard(model: AppModel, workspace: Workspace, card: ComputerCard, width: Dp) {
    val kit = Kit.colors
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    val inset = Tokens.Card.inset.dp
    val words = Tokens.Card.wordsInset.dp
    val large = largeText
    // A phone's small card has the status alone and More; one with the
    // room has its buttons too.
    val roomy = width >= Tokens.Card.minWidth.dp && LocalFramed.current
    val wake = card.buttons.singleOrNull()?.takeIf { roomy && (it.act is CardAct.Wake || it.busy) }
    val icons = if (roomy && wake == null) card.buttons else emptyList()
    var side by remember { mutableStateOf(0) }
    val density = LocalDensity.current
    // More's dots stand in line with the picture's edge, its target past it.
    val out = (Kit.control - Kit.iconPlace) / 2
    CardSurface(workspace, card, Kit.radiusCard, menu = { menu = true }, over = {
        Row(
            Modifier
                .align(Alignment.BottomEnd)
                .padding(end = (inset + words - out).coerceAtLeast(0.dp), bottom = inset - Kit.s2)
                .onWidth { side = it },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (wake != null) {
                SmallButton(wake.label, wake.name, Icon.POWER, wake.busy) { doPress(model, workspace, card.name, wake) }
            }
            for (button in icons) {
                IconButton(
                    button.icon, button.name, { doPress(model, workspace, card.name, button) },
                    Modifier.alpha(if (button.enabled) 1f else Kit.disabledAlpha), tint = kit.muted, size = Kit.iconPlace,
                )
            }
            Box {
                IconButton(Icon.MORE, "${places.more} for ${card.label}", { menu = true }, tint = kit.muted, size = Kit.iconPlace)
                if (menu) KitMenu(true, { menu = false }, computerMenu(context, model, workspace, card.name))
            }
        }
    }) {
        Column(Modifier.padding(inset)) {
            CardPicture(
                card, Kit.continuous(Kit.concentric(Kit.radiusCard, inset)), width,
                (if (roomy) Tokens.Coast.glyph else Tokens.Coast.glyphPhone).dp, words,
                Modifier
                    .fillMaxWidth()
                    .aspectRatio(if (roomy) Tokens.Card.aspect else Tokens.Card.aspectPhone),
            )
            Column(
                Modifier
                    .fillMaxWidth()
                    .padding(
                        start = words, end = with(density) { (side.toDp() - if (roomy) 0.dp else out - Kit.s2).coerceAtLeast(0.dp) },
                        top = Tokens.Card.wordsTop.dp, bottom = Tokens.Card.wordsBottom.dp,
                    ),
                verticalArrangement = Arrangement.spacedBy(Kit.s2),
            ) {
                KitText(card.label, Type.heading, maxLines = if (large) 2 else 1)
                StatusLine(card.lamp, card.working, card.status, if (roomy) listOf(card.delay) + card.line else emptyList(), Type.small)
            }
        }
    }
}

/** A small button with its word (a card's Wake), in a finger's target. */
@Composable
private fun SmallButton(label: String, name: String, icon: Icon, busy: Boolean, press: () -> Unit) {
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    val down = Kit.press(source)
    Box(
        Modifier
            .height(Kit.control)
            .combinedClickable(source, indication = null, enabled = !busy, role = Role.Button, onClick = press)
            .clearAndSetSemantics {
                contentDescription = name
                role = Role.Button
            },
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier
                .height(Kit.chip)
                .sink(down)
                .background(lerp(kit.quiet, kit.quietPressed, down), Kit.continuous(Kit.radiusControl))
                .padding(horizontal = Kit.s12),
            horizontalArrangement = Arrangement.spacedBy(Kit.s8),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (busy) Spinner(Kit.icon) else KitIcon(icon, size = Kit.icon)
            KitText(label, Type.name, maxLines = 1)
        }
    }
}

/** The computers this device visits as a guest, in no fleet of its own: the way back to each while it is open. */
@Composable
private fun Visits(model: AppModel, workspace: Workspace) {
    val own = model.devices.map { it.name }.toSet()
    val visits = workspace.view.items.filter { it.computer !in own }
    for (item in visits) {
        CardButton({
            workspace.show(item.id)
            workspace.showOver(true)
        }) {
            KitText(item.title, Type.heading, Modifier.weight(1f), maxLines = 1)
            Spacer(Modifier.width(Kit.s8))
            ItemLamp(workspace, item)
            Spacer(Modifier.width(Kit.s8))
            KitText(workspace.words.show, Type.label)
            Spacer(Modifier.width(Kit.s8))
            KitIcon(Icon.ARROW_RIGHT, size = Kit.icon, color = Kit.colors.muted)
        }
    }
}

/**
 * A computer's lamp and status with what follows it after middle dots:
 * whole parts as far as they fit, the first ones first.
 */
@Composable
fun StatusLine(
    lamp: LampKind,
    working: Boolean,
    status: String,
    parts: List<String>,
    style: TextStyle,
    modifier: Modifier = Modifier,
    /** The status itself in the text color. */
    strong: Boolean = false,
) {
    if (status.isEmpty()) return WholeParts(parts, style, Kit.colors.muted, modifier)
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(Kit.s4 + Kit.s2), verticalAlignment = Alignment.CenterVertically) {
        // One place for both, so the word does not move between them.
        Box(Modifier.size(Kit.lamp), contentAlignment = Alignment.Center) {
            if (working) Spinner(12.dp) else Lamp(lamp)
        }
        WholeParts(listOf(status) + parts, style, Kit.colors.muted, first = if (strong) Kit.colors.text else Kit.colors.muted)
    }
}

/** Parts of a line with a middle dot between them, those that do not fit left out whole. */
@Composable
fun WholeParts(
    parts: List<String>,
    style: TextStyle,
    color: androidx.compose.ui.graphics.Color,
    modifier: Modifier = Modifier,
    first: androidx.compose.ui.graphics.Color = color,
) {
    val said = parts.filter { it.isNotEmpty() }
    Layout({
        said.forEachIndexed { i, part ->
            KitText(if (i == 0) part else " · $part", style, color = if (i == 0) first else color, maxLines = 1)
        }
    }, modifier) { measurables, bounds ->
        val loose = Constraints(maxWidth = bounds.maxWidth, maxHeight = bounds.maxHeight)
        var used = 0
        val placed = mutableListOf<androidx.compose.ui.layout.Placeable>()
        for ((i, m) in measurables.withIndex()) {
            // The first is cut with an ellipsis rather than left out.
            if (i > 0 && used + m.maxIntrinsicWidth(Constraints.Infinity) > bounds.maxWidth) break
            placed += m.measure(loose)
            used += placed.last().width
        }
        layout(used.coerceIn(bounds.minWidth, bounds.maxWidth), placed.maxOfOrNull { it.height } ?: 0) {
            var x = 0
            for (p in placed) {
                p.placeRelative(x, 0)
                x += p.width
            }
        }
    }
}

/**
 * A filter's choices in one row that scrolls sideways (brand/README.md,
 * "Chips"), out to the screen's edges. `menu`: a chip's rows under a long
 * press, none for one that has no menu.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun <T> Chips(
    chips: List<T>,
    label: (T) -> String,
    chosen: (T) -> Boolean,
    onPick: (T) -> Unit,
    menu: (T) -> List<MenuRow> = { emptyList() },
) {
    val kit = Kit.colors
    val view = LocalView.current
    val side = Kit.pageSide
    val shape = Kit.continuous(Kit.radiusControl)
    Row(
        Modifier
            .bleed(side)
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = side),
        horizontalArrangement = Arrangement.spacedBy(Tokens.Chips.gap.dp),
    ) {
        for (chip in chips) {
            val on = chosen(chip)
            val source = remember { MutableInteractionSource() }
            val press = Kit.press(source)
            var open by remember { mutableStateOf(false) }
            val rows = menu(chip)
            Box(
                Modifier
                    .height(maxOf(Kit.control, with(LocalDensity.current) { Type.label.lineHeight.toDp() } + Kit.s16))
                    .combinedClickable(
                        source, indication = null, role = Role.Tab,
                        onLongClickLabel = if (rows.isEmpty()) null else "${places.more} for ${label(chip)}",
                        onLongClick = if (rows.isEmpty()) null else { { open = true } },
                    ) {
                        if (!on) Haptics.selection(view)
                        onPick(chip)
                    }
                    .clearAndSetSemantics {
                        contentDescription = label(chip)
                        role = Role.Tab
                        selected = on
                    },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier
                        .padding(vertical = (Kit.control - Tokens.Chips.touch.dp) / 2)
                        .fillMaxHeight()
                        .focusRing(source, Kit.radiusControl)
                        .sink(press)
                        .background(if (on) lerp(kit.accent, kit.accentHover, press) else lerp(kit.quiet, kit.quietPressed, press), shape)
                        .padding(horizontal = Tokens.Chips.inset.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    KitText(label(chip), Type.label, color = if (on) kit.onAccent else kit.muted, maxLines = 1)
                }
                if (open) KitMenu(true, { open = false }, rows)
            }
        }
    }
}

/** A page's search field, opened from its head: it takes the keyboard at once, and Back or its mark closes it. */
@Composable
fun SearchField(text: String, prompt: String, onChange: (String) -> Unit, close: () -> Unit) {
    val focus = remember { FocusRequester() }
    androidx.compose.runtime.LaunchedEffect(Unit) { focus.requestFocus() }
    androidx.activity.compose.BackHandler { close() }
    Row(horizontalArrangement = Arrangement.spacedBy(Kit.s4), verticalAlignment = Alignment.CenterVertically) {
        Field("", text, onChange, Modifier.weight(1f), prompt = prompt, focusRequester = focus, icon = Icon.SEARCH)
        IconButton(Icon.CLOSE, "Close Search", close, tint = Kit.colors.muted)
    }
}

/** A page head's bare icons, the last one's edge in line with the cards' pictures. */
@Composable
fun HeadIcons(content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit) {
    val over = (Kit.control - HEAD_ICON) / 2 - Tokens.Layout.PagePhone.headInset.dp
    Row(Modifier.offsetEnd(over), verticalAlignment = Alignment.CenterVertically, content = content)
}

private val HEAD_ICON = 24.dp

@Composable
fun HeadIcon(icon: Icon, name: String, on: Boolean = false, enabled: Boolean = true, press: () -> Unit) =
    IconButton(icon, name, press, Modifier.alpha(if (enabled) 1f else Kit.disabledAlpha), on = on, size = HEAD_ICON)

/** Add a Device, a plus in a phone's page head. Where this device can't, it says why. */
@Composable
fun AddIcon(model: AppModel) {
    val add = model.fleetMenu?.add ?: return
    HeadIcon(Icon.PLUS, add.label, enabled = add.enabled) { startEntry(model, add) }
}

/** The same with its words, the Primary of a page with room. */
@Composable
fun AddButton(model: AppModel) {
    val add = model.fleetMenu?.add ?: return
    KitButton(
        add.label, { startEntry(model, add) }, Modifier.alpha(if (add.enabled) 1f else Kit.disabledAlpha),
        kind = ButtonKind.PRIMARY, icon = Icon.PLUS,
    )
}

/** Starts a flow of the fleet's, or says why this device can't. */
fun startEntry(model: AppModel, entry: FlowEntry) {
    if (entry.enabled) model.start(entry.flow) else model.explaining = entry.label to entry.why
}

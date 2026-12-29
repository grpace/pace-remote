package com.paceremote.app.session

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.viewinterop.AndroidView
import com.paceremote.app.R
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Density
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.paceremote.app.Haptics
import com.paceremote.app.Icon
import com.paceremote.app.Kit
import com.paceremote.app.KitIcon
import com.paceremote.app.KitText
import com.paceremote.app.Type
import com.paceremote.app.sink
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.pace_client.RowAction
import uniffi.pace_client.keyRow

/**
 * The row above the keyboard: the keys a phone keyboard lacks, in one
 * strip with Paste at the right, and the typing preview over it. Which
 * keys, in what order and under what name (Cmd, Win or Super, by the
 * computer) is the core's (`keyRow`), so every phone has the same row.
 *
 * The typing preview holds the keyboard's own field (`field`, a session's;
 * a terminal has none), so it is a text field under a finger: a caret to
 * tap or drag, text to select and replace, and the computer's field
 * follows. It grows to three lines and then scrolls. Before anything is
 * typed it says what it is for; hidden (a password) it says so in place
 * of the text. The field stays in the row while the preview is not shown
 * (a hardware keyboard), a pixel across, since it holds the keyboard's
 * focus.
 *
 * Every key is 44 square (a finger's target), 2 apart, with a wider gap
 * between groups. Ctrl, Alt, the system key and Shift latch for the next
 * key, from the row or the keyboard. The arrows, Del and Page Up and Down
 * repeat while held. Each edge the strip goes on past fades under a
 * chevron that scrolls it that way, as the Session Bar's row does. Its
 * words grow with the system's text up to the largest standard size and
 * stop there, so a small phone keeps its keys and its preview whole.
 */
@Composable
fun KeyRow(
    keyboard: Keyboard,
    hostOS: String,
    showPreview: Boolean,
    onPaste: (() -> Unit)?,
    /** Puts the keyboard away: beside the preview, over Paste. */
    onHideKeyboard: (() -> Unit)? = null,
    /** The field the keyboard types into, which the preview holds. */
    field: KeyboardView? = null,
    /** The folded Session Bar, at the keys' start while the keyboard is up (`pillPlace`). */
    sessionTab: (@Composable () -> Unit)? = null,
) {
    val density = LocalDensity.current
    CompositionLocalProvider(
        LocalDensity provides Density(density.density, density.fontScale.coerceAtMost(ROW_MOST_SCALE)),
    ) {
        KeyRowContent(keyboard, hostOS, showPreview && field != null, onPaste, onHideKeyboard, field, sessionTab)
    }
}

/** The most the key row's words grow: the largest standard text size. */
private const val ROW_MOST_SCALE = 1.3f

@Composable
private fun KeyRowContent(
    keyboard: Keyboard,
    hostOS: String,
    showPreview: Boolean,
    onPaste: (() -> Unit)?,
    onHideKeyboard: (() -> Unit)?,
    field: KeyboardView?,
    sessionTab: (@Composable () -> Unit)?,
) {
    val kit = Kit.colors
    val keys = remember(hostOS) { keyRow(hostOS) }
    val strip = rememberLazyListState()
    val latched = keyboard.latched
    // A latched key the strip has scrolled out of view is named at the
    // preview's left, so a latch is never invisible.
    val marks by remember(keys, latched) {
        derivedStateOf {
            val visible = strip.layoutInfo.visibleItemsInfo.map { it.index }.toSet()
            keys.withIndex().filter { (i, key) ->
                val action = key.action
                action is RowAction.Modifier && action.usage.toInt() in latched && i !in visible
            }.map { it.value.title }
        }
    }
    Column(
        Modifier
            .fillMaxWidth()
            .background(kit.background),
    ) {
        Box(
            Modifier
                .fillMaxWidth()
                .height(Kit.border1)
                .background(kit.border),
        )
        Column(Modifier.padding(4.dp)) {
            if (field != null) {
                // Shown or not, the same row, so the field in it stays put
                // and keeps the keyboard's focus.
                Row(
                    if (showPreview) {
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = Kit.control)
                    } else {
                        Modifier
                            .height(0.dp)
                            .alpha(0f)
                            .clearAndSetSemantics { }
                    },
                    horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (showPreview && marks.isNotEmpty()) {
                        KitText(
                            marks.joinToString(" "), Type.codeMedium, color = kit.accentText,
                            modifier = Modifier.semantics { contentDescription = "Latched: ${marks.joinToString(", ")}" },
                        )
                    }
                    val preview = keyboard.preview
                    val shape = Kit.continuous(Kit.radiusControl)
                    // The field shows its own text; the preview's words stand
                    // in where it shows none (nothing typed, hidden, the
                    // Terminal Keyboard's line).
                    val fieldShows = preview.editable && !preview.muted
                    Row(
                        Modifier
                            .weight(1f)
                            .heightIn(min = Kit.controlInline + 12.dp)
                            .height(IntrinsicSize.Min)
                            .background(kit.surface, shape)
                            .border(Kit.border1, kit.borderStrong, shape),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(
                            Modifier
                                .weight(1f)
                                .fillMaxHeight(),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            // Unseen, what it says before anything is typed:
                            // the line is at least as tall as that needs,
                            // typed or not, so it never jumps.
                            KitText(
                                PLACEHOLDER, Type.body,
                                Modifier
                                    .padding(start = Kit.s12, top = 6.dp, bottom = 6.dp)
                                    .alpha(0f)
                                    .clearAndSetSemantics { },
                                maxLines = 2,
                            )
                            if (!fieldShows) {
                                // What it says in place of the text wraps,
                                // never cut; a terminal's line keeps to one,
                                // cut at its start so the newest stays in view.
                                KitText(
                                    preview.shown, Type.body,
                                    Modifier
                                        .padding(start = Kit.s12, top = 6.dp, bottom = 6.dp)
                                        .clearAndSetSemantics { },
                                    color = if (preview.muted) kit.muted else kit.text,
                                    maxLines = if (preview.muted) 2 else 1,
                                    overflow = if (preview.muted) TextOverflow.Clip else TextOverflow.StartEllipsis,
                                )
                            }
                            TypingField(
                                field, preview, showPreview,
                                if (showPreview) Modifier.fillMaxSize() else Modifier.requiredSize(1.dp),
                            )
                        }
                        // Hide or Show, a password field's words, at its
                        // end: an eye read as putting the keyboard away.
                        Box(
                            Modifier
                                .fillMaxHeight()
                                .defaultMinSize(minWidth = Kit.control)
                                .clickable(role = Role.Button) { keyboard.hidePreview(!keyboard.previewHidden) }
                                .padding(horizontal = Kit.s12)
                                .semantics { contentDescription = preview.eye },
                            contentAlignment = Alignment.Center,
                        ) {
                            KitText(preview.toggle, Type.label, color = kit.accentText, maxLines = 1)
                        }
                    }
                    if (onHideKeyboard != null) {
                        KeyCap("", "Hide Keyboard", icon = Icon.KEYBOARD_HIDE) { onHideKeyboard() }
                    }
                }
                if (showPreview) Spacer(Modifier.height(4.dp))
            }
            Row(
                Modifier
                    .fillMaxWidth()
                    .height(Kit.control),
                horizontalArrangement = Arrangement.spacedBy(Kit.s2),
            ) {
                // The Session Bar's tab stands apart from the keys, as
                // Paste does.
                if (sessionTab != null) {
                    sessionTab()
                    Spacer(Modifier.width(Kit.s8 - Kit.s2))
                }
                // An edge is clear (12) and then fades (24) while the strip
                // goes on past it: no key shows through the chevron there,
                // which scrolls it most of its width that way.
                val moreLeft = strip.canScrollBackward
                val moreRight = strip.canScrollForward
                val scope = rememberCoroutineScope()
                Box(Modifier.weight(1f)) {
                LazyRow(
                    state = strip,
                    modifier = Modifier
                        .fillMaxWidth()
                        .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
                        .drawWithContent {
                            drawContent()
                            val clear = Kit.s12.toPx()
                            val fade = clear + Kit.s24.toPx()
                            if (moreLeft) {
                                drawRect(
                                    Brush.horizontalGradient(listOf(Color.Transparent, Color.Black), clear, fade),
                                    size = size.copy(width = fade), blendMode = BlendMode.DstIn,
                                )
                            }
                            if (moreRight) {
                                drawRect(
                                    Brush.horizontalGradient(listOf(Color.Black, Color.Transparent), size.width - fade, size.width - clear),
                                    topLeft = Offset(size.width - fade, 0f), size = size.copy(width = fade),
                                    blendMode = BlendMode.DstIn,
                                )
                            }
                        },
                ) {
                    itemsIndexed(keys) { i, key ->
                        Row {
                            if (i > 0) Spacer(Modifier.width(if (key.startsGroup) Kit.s12 else Kit.s2))
                            when (val action = key.action) {
                                is RowAction.Key -> KeyCap(
                                    key.title, key.spoken,
                                    repeats = action.repeats, latchedNow = { keyboard.latched },
                                ) { held -> keyboard.combo(action.usage.toInt(), held) }
                                is RowAction.Modifier -> KeyCap(
                                    key.title, key.spoken, latched = action.usage.toInt() in latched, latches = true,
                                ) { keyboard.toggle(action.usage.toInt()) }
                                is RowAction.Symbol -> KeyCap(key.title, key.spoken, mono = true) { keyboard.symbol(action.text) }
                            }
                        }
                    }
                }
                for ((more, way) in listOf(moreLeft to -1f, moreRight to 1f)) {
                    if (!more) continue
                    Box(
                        Modifier
                            .align(if (way < 0) Alignment.CenterStart else Alignment.CenterEnd)
                            .width(24.dp)
                            .fillMaxHeight()
                            .clickable(role = Role.Button) {
                                scope.launch {
                                    val width = strip.layoutInfo.viewportSize.width
                                    strip.animateScrollBy(way * width * 0.75f)
                                }
                            }
                            .semantics { contentDescription = if (way < 0) "Earlier Keys" else "More Keys" },
                        contentAlignment = Alignment.Center,
                    ) {
                        KitIcon(if (way < 0) Icon.CHEVRON_LEFT else Icon.CHEVRON_RIGHT, size = 12.dp, color = kit.muted)
                    }
                }
                }
                if (onPaste != null) {
                    KeyCap("", "Paste on the Computer", icon = Icon.PASTE) { onPaste() }
                }
            }
        }
    }
}

/**
 * A key cap under a finger (brand/README.md, "Key Cap"): the surface
 * inside one outline in the strong border color, 1 at the top and sides
 * and 2 at the bottom, 4 corner, 44 tall; latched, the accent-soft fill.
 *
 * A key that repeats acts once for a tap (on release, as every key acts),
 * or, held past the delay, at once and then every interval until the
 * finger lifts. It is given the latched keys as they were when the finger
 * came down.
 */
@Composable
fun KeyCap(
    title: String,
    spoken: String,
    modifier: Modifier = Modifier,
    mono: Boolean = false,
    latched: Boolean = false,
    /** A key that holds for the next one: the only key that answers through the hand. */
    latches: Boolean = false,
    repeats: Boolean = false,
    icon: Icon? = null,
    minWidth: Dp = Kit.control,
    height: Dp = Kit.control,
    lit: Boolean = false,
    latchedNow: () -> Set<Int> = { emptySet() },
    press: (Set<Int>?) -> Unit,
) {
    val kit = Kit.colors
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    var down by remember { mutableStateOf(false) }
    val act by rememberUpdatedState(press)
    val held by rememberUpdatedState(latchedNow)
    val shape = Kit.continuous(Kit.radiusKey)
    // The kit's press: at once and sinking, eased back when let go.
    val pressed = Kit.press(down)
    val face = lerp(if (latched || lit) kit.accentSoft else kit.surface, kit.rowHover, pressed)
    Box(
        modifier
            .defaultMinSize(minWidth = minWidth)
            .height(height)
            .sink(pressed)
            .background(kit.borderStrong, shape)
            .padding(start = 1.dp, top = 1.dp, end = 1.dp, bottom = 2.dp)
            .background(face, Kit.continuous(Kit.radiusKey - 1.dp))
            .semantics {
                contentDescription = spoken
                role = Role.Button
                if (latched) stateDescription = "Latched"
            }
            .pointerInput(repeats) {
                awaitEachGesture {
                    awaitFirstDown()
                    down = true
                    val latchedAtDown = held()
                    var repeated = false
                    var job: Job? = null
                    if (repeats) {
                        job = scope.launch {
                            delay(REPEAT_DELAY_MS)
                            repeated = true
                            while (true) {
                                act(latchedAtDown)
                                delay(REPEAT_INTERVAL_MS)
                            }
                        }
                    }
                    val up = waitForUpOrCancellation()
                    job?.cancel()
                    down = false
                    if (up != null && !repeated) {
                        if (latches) Haptics.selection(view)
                        act(if (repeats) latchedAtDown else null)
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        val color = if (latched || lit) kit.accentText else kit.text
        if (icon != null) {
            KitIcon(icon, color = color)
        } else {
            KitText(
                title, if (mono) Type.codeMedium else Type.keyCap, Modifier.padding(horizontal = 9.dp),
                color = color, maxLines = 1, overflow = TextOverflow.Clip,
            )
        }
    }
}

/**
 * The keyboard's own field in the typing preview, drawn in the kit's type
 * and colors: its text, caret and selection when the preview's text is
 * its own, and nothing that takes a finger when it is not. The field is
 * the one view for the session's whole life: it is moved into this row
 * each time the row appears.
 */
@Composable
private fun TypingField(field: KeyboardView, preview: uniffi.pace_client.TypingPreview, shown: Boolean, modifier: Modifier) {
    val kit = Kit.colors
    val density = LocalDensity.current
    val context = LocalView.current.context
    val face = remember { context.resources.getFont(R.font.host_grotesk_regular) }
    val size = with(density) { Type.body.fontSize.toPx() }
    val line = with(density) { Type.body.lineHeight.toPx() }
    val start = with(density) { Kit.s12.roundToPx() }
    val edge = with(density) { 6.dp.roundToPx() }
    val caretWidth = with(density) { 2.dp.roundToPx() }
    AndroidView(
        modifier = modifier,
        factory = { android.widget.FrameLayout(it) },
        update = { holder ->
            if (field.parent !== holder) {
                (field.parent as? android.view.ViewGroup)?.removeView(field)
                holder.addView(field, android.widget.FrameLayout.LayoutParams(-1, -1))
            }
            val editable = shown && preview.editable
            field.typeface = face
            field.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, size)
            if (android.os.Build.VERSION.SDK_INT >= 28) field.lineHeight = line.toInt()
            field.gravity = android.view.Gravity.CENTER_VERTICAL or android.view.Gravity.START
            field.setPadding(start, edge, start / 2, edge)
            field.setTextColor(if (editable) kit.text.toArgb() else android.graphics.Color.TRANSPARENT)
            field.highlightColor = if (editable) kit.accentSoft.toArgb() else android.graphics.Color.TRANSPARENT
            field.isCursorVisible = editable
            if (android.os.Build.VERSION.SDK_INT >= 29) {
                field.textCursorDrawable = android.graphics.drawable.GradientDrawable().apply {
                    setColor(kit.accent.toArgb())
                    setSize(caretWidth, line.toInt())
                }
            }
            field.touchable = editable
            field.contentDescription = preview.label
            field.alpha = if (shown) 1f else 0f
        },
    )
}

/** What the preview says before anything is typed: the core's. */
private val PLACEHOLDER: String = uniffi.pace_client.Typing().use { it.preview().shown }

private const val REPEAT_DELAY_MS = 400L
private const val REPEAT_INTERVAL_MS = 50L

package com.paceremote.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.Crossfade
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.VectorConverter
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.layout.layout
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.pace_client.forAiWords
import uniffi.pace_client.LampKind
import uniffi.pace_client.SessionStats
import uniffi.pace_client.StepState
import uniffi.pace_client.qrModules

// The kit's components (brand/README.md, "Components"), named as the kit
// names them, for a phone, a tablet and a foldable: sized for a finger.

// MARK: Text

/** Text in one of the kit's styles. */
@Composable
fun KitText(
    text: String,
    style: TextStyle,
    modifier: Modifier = Modifier,
    color: Color = Kit.colors.text,
    maxLines: Int = Int.MAX_VALUE,
    align: TextAlign? = null,
    overflow: TextOverflow = TextOverflow.Ellipsis,
) {
    // A name ("Built-In Tailscale", "sams-pixel") never breaks at its
    // hyphen: a word joiner after each one between letters keeps the word
    // whole. Mono (codes) still breaks there, between a code's groups.
    val shown = if (style.fontFamily == Face.mono || '-' !in text) text else keepHyphens(text)
    Text(
        text = shown, style = style, color = color, modifier = modifier, maxLines = maxLines,
        overflow = overflow, textAlign = align,
    )
}

private val hyphenInWord = Regex("(?<=\\w)-(?=\\w)")

/** `text` with a word joiner after each hyphen inside a word, so a line never breaks there. */
fun keepHyphens(text: String): String = text.replace(hyphenInWord, "-\u2060")

/**
 * A sentence with what is between backticks (a command, a code) set in
 * Mono, as the kit asks of anything typed or copied; a flag (`--hosts`) or
 * a path (`~/x`) the sentence holds without backticks is set in Mono too.
 */
@Composable
fun Sentence(
    text: String,
    style: TextStyle,
    modifier: Modifier = Modifier,
    color: Color = Kit.colors.muted,
    align: TextAlign? = null,
) {
    Text(text = sentence(text), style = style, color = color, modifier = modifier, textAlign = align)
}

private val monoSpan = SpanStyle(fontFamily = Face.mono, fontSize = Type.code.fontSize)

/** Mono, and a command never breaks at its hyphens: word joiners hold `pace-host` together. */
private fun AnnotatedString.Builder.code(text: String) {
    withStyle(monoSpan) { append(text.replace("-", "⁠-⁠")) }
}

fun sentence(text: String): AnnotatedString = buildAnnotatedString {
    text.split("`").forEachIndexed { i, part ->
        if (part.isEmpty()) return@forEachIndexed
        if (i % 2 == 1) code(part) else prose(part)
    }
}

/** The text face, with each flag, path, fingerprint or address in it in Mono. */
private fun AnnotatedString.Builder.prose(text: String) {
    text.split(" ").forEachIndexed { i, word ->
        if (i > 0) append(" ")
        val lead = word.takeWhile { it in "(\"'“‘[" }
        val rest = word.drop(lead.length)
        val trail = rest.takeLastWhile { it in ".,:;!?)]\"'”’" }
        val core = rest.dropLast(trail.length)
        if (isMachineWord(core)) {
            append(lead)
            code(core)
            append(trail)
        } else {
            append(word)
        }
    }
}

private fun isMachineWord(w: String): Boolean {
    if (w.length < 2) return false
    if (w.startsWith("sha256:")) return true
    val host = w.substringBefore(':')
    if (host.split(".").size == 4 && host.all { it.isDigit() || it == '.' }) return true
    if (w[0] == '-') {
        val after = if (w[1] == '-') w.getOrElse(2) { ' ' } else w[1]
        return after.isLetter()
    }
    if (w.startsWith("~/")) return true
    return w[0] == '/' && w[1].isLetter()
}

/** A heading, said as one to a screen reader. */
@Composable
fun Heading(text: String, modifier: Modifier = Modifier) {
    KitText(text, Type.heading, modifier.semantics { heading() })
}

// MARK: Button

enum class ButtonKind {
    /** The accent fill: one to a view. */
    PRIMARY,

    /** The surface with a strong border. */
    SECONDARY,

    /** No fill, the text color. */
    QUIET,

    /** The red fill, only inside a confirmation. */
    DANGER,
}

@Composable
fun KitButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    kind: ButtonKind = ButtonKind.SECONDARY,
    fill: Boolean = false,
    busy: Boolean = false,
    enabled: Boolean = true,
    /** A destructive action before its confirmation: its label in the danger's text color. */
    destructive: Boolean = false,
    /** Before the label, 8 from it; busy swaps it for the spinner. */
    icon: Icon? = null,
    /** In a sheet's bar (Cancel, Done): its words alone, as the system's
     * own bars have them, the press its only fill. */
    bar: Boolean = false,
) {
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    // At once when pressed, easing back when let go; it sinks meanwhile.
    val press = Kit.press(source)
    val foreground = when (kind) {
        ButtonKind.PRIMARY -> kit.onAccent
        ButtonKind.SECONDARY, ButtonKind.QUIET -> if (destructive) kit.dangerText else kit.text
        ButtonKind.DANGER -> kit.onDanger
    }
    val background = when (kind) {
        ButtonKind.PRIMARY -> lerp(kit.accent, kit.accentHover, press)
        ButtonKind.SECONDARY -> lerp(kit.surface, kit.rowHover, press)
        // In a bar, its words alone at rest, where the bar says it is one.
        ButtonKind.QUIET if bar -> lerp(Color.Transparent, kit.rowHover, press)
        // A soft fill at rest, so it reads as a button and not as text.
        ButtonKind.QUIET -> lerp(kit.quiet, kit.quietPressed, press)
        ButtonKind.DANGER -> lerp(kit.danger, kit.dangerHover, press)
    }
    val shape = Kit.continuous(Kit.radiusControl)
    Row(
        modifier = modifier
            .then(if (fill) Modifier.fillMaxWidth() else Modifier)
            .defaultMinSize(minHeight = Kit.control)
            .focusRing(source, Kit.radiusControl)
            .alpha(if (enabled) 1f else Kit.disabledAlpha)
            .sink(press)
            .clip(shape)
            .background(background)
            .then(if (kind == ButtonKind.SECONDARY) Modifier.border(Kit.border1, kit.borderStrong, shape) else Modifier)
            .clickable(source, indication = null, enabled = enabled && !busy, role = Role.Button, onClick = onClick)
            .padding(horizontal = Kit.s16),
        horizontalArrangement = Arrangement.spacedBy(Kit.s8, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (busy) Spinner(color = foreground) else if (icon != null) KitIcon(icon, size = Kit.icon, color = foreground)
        KitText(label, Type.name, color = foreground, maxLines = 1)
    }
}

/**
 * Buttons side by side (a dialog's Cancel and its action, Let In and Turn
 * Away): one height, equal widths filling the row; when a label would not
 * fit its share, each takes the full width, one under another. Children
 * keep the order given.
 */
@Composable
fun ButtonRow(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val gap = Kit.s8
    Layout(content, modifier.fillMaxWidth()) { measurables, c ->
        val gapPx = gap.roundToPx()
        val n = measurables.size
        if (n == 0) return@Layout layout(0, 0) {}
        val width = if (c.hasBoundedWidth) c.maxWidth else measurables.sumOf { it.maxIntrinsicWidth(Constraints.Infinity) } + gapPx * (n - 1)
        val share = (width - gapPx * (n - 1)) / n
        val fits = measurables.all { it.maxIntrinsicWidth(Constraints.Infinity) <= share }
        if (fits) {
            val h = measurables.maxOf { it.minIntrinsicHeight(share) }
            val placed = measurables.map { it.measure(Constraints(share, share, h, h)) }
            layout(width, h) {
                var x = 0
                for (p in placed) {
                    p.placeRelative(x, 0)
                    x += share + gapPx
                }
            }
        } else {
            val placed = measurables.map { it.measure(Constraints(width, width, 0, Constraints.Infinity)) }
            val h = placed.sumOf { it.height } + gapPx * (n - 1)
            layout(width, h) {
                var y = 0
                for (p in placed) {
                    p.placeRelative(0, y)
                    y += p.height + gapPx
                }
            }
        }
    }
}

/** The focus ring: 2 wide, 2 away, its corner the control's plus that offset. */
fun Modifier.ring(color: Color, corner: Dp): Modifier = drawWithContent {
    drawContent()
    // The ring (tokens "size.focus-ring") stands off the control by the
    // focus offset, measured to its middle.
    val out = (Tokens.Size.focusOffset + Tokens.Size.focusRing / 2).dp.toPx()
    val outline = Kit.continuous(corner + 3.dp).createOutline(Size(size.width + 2 * out, size.height + 2 * out), layoutDirection, this)
    translate(-out, -out) { drawOutline(outline, color, style = Stroke(Tokens.Size.focusRing.dp.toPx())) }
}

/** The ring, while a keyboard or a controller has this control. */
@Composable
fun Modifier.focusRing(source: InteractionSource, corner: Dp): Modifier {
    val focused by source.collectIsFocusedAsState()
    // Never under a finger: Compose can leave focus on a control after a touch.
    val keyboard = LocalInputModeManager.current.inputMode == InputMode.Keyboard
    return if (focused && keyboard) ring(Kit.colors.accent, corner) else this
}

/**
 * An icon alone as a button: 44 square under a finger; on (Mute,
 * Trackpad) it has the accent-soft fill.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun IconButton(
    icon: Icon,
    name: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    on: Boolean = false,
    enabled: Boolean = true,
    tint: Color? = null,
    ring: Boolean = false,
    size: Dp = Kit.iconTouch,
    corner: Dp = Kit.radiusControl,
    source: MutableInteractionSource = remember { MutableInteractionSource() },
    /** What a long press does, for one whose name shows nowhere else (`Named`). */
    onHold: (() -> Unit)? = null,
) {
    val kit = Kit.colors
    val press = Kit.press(source)
    val shape = Kit.continuous(corner)
    Box(
        modifier = modifier
            .size(Kit.control)
            .then(if (ring) Modifier.ring(kit.accent, corner) else Modifier)
            .focusRing(source, corner)
            .alpha(if (enabled) 1f else Kit.disabledAlpha)
            .sink(press)
            .clip(shape)
            .background(lerp(if (on) kit.accentSoft else Color.Transparent, kit.rowHover, press))
            .combinedClickable(source, indication = null, enabled = enabled, role = Role.Button, onLongClick = onHold, onClick = onClick)
            .semantics { contentDescription = name },
        contentAlignment = Alignment.Center,
    ) {
        KitIcon(icon, size = size, color = tint ?: if (on) kit.accentText else kit.text)
    }
}

/**
 * The name of what is drawn as an icon or a picture alone (the rail),
 * beside it: while a pointer rests on it, and a moment after a long press
 * where that has nothing else to do (brand/README.md, "Icon Button and
 * Tooltip"). A screen reader has the name from the button itself.
 */
@Composable
fun Named(name: String, source: InteractionSource, modifier: Modifier = Modifier, content: @Composable BoxScope.(hold: () -> Unit) -> Unit) {
    val hovered by source.collectIsHoveredAsState()
    var held by remember { mutableStateOf(false) }
    var rested by remember { mutableStateOf(false) }
    LaunchedEffect(hovered) {
        if (hovered) delay(Tokens.Feedback.tooltipDelay.toLong())
        rested = hovered
    }
    LaunchedEffect(held) {
        if (held) {
            delay(Tokens.Feedback.tooltipHeld.toLong())
            held = false
        }
    }
    Box(modifier) {
        content { held = true }
        if (rested || held) {
            val gap = with(LocalDensity.current) { Kit.s8.roundToPx() }
            val beside = remember(gap) {
                object : PopupPositionProvider {
                    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize) =
                        IntOffset(anchorBounds.right + gap, anchorBounds.center.y - popupContentSize.height / 2)
                }
            }
            Popup(beside) {
                Box(
                    Modifier
                        .clearAndSetSemantics {}
                        .widthIn(max = 240.dp)
                        .background(Kit.colors.text, Kit.continuous(Kit.radiusControl))
                        .padding(horizontal = Kit.s8, vertical = Kit.s4),
                ) { KitText(name, Type.small, color = Kit.colors.background) }
            }
        }
    }
}

/** Runs out to the screen's sides, past a page's margin of `side`. */
fun Modifier.bleed(side: Dp): Modifier = layout { measurable, bounds ->
    val out = side.roundToPx()
    val placeable = measurable.measure(bounds.copy(minWidth = bounds.maxWidth + out * 2, maxWidth = bounds.maxWidth + out * 2))
    layout(bounds.maxWidth, placeable.height) { placeable.place(-out, 0) }
}

/** Stands `out` past its end edge, taking no more room for it. */
fun Modifier.offsetEnd(out: Dp): Modifier = layout { measurable, bounds ->
    val placeable = measurable.measure(bounds)
    val by = out.roundToPx()
    layout((placeable.width - by).coerceAtLeast(0), placeable.height) { placeable.placeRelative(0, 0) }
}

/** Tells its width, in pixels, as it changes. */
fun Modifier.onWidth(told: (Int) -> Unit): Modifier = onSizeChanged { told(it.width) }

// MARK: Spinner

/**
 * The kit's spinner: an open arc, 1.5 wide, turning steadily; 18 across on
 * a button or a line, 12 in a lamp's place. The one thing that loops.
 */
@Composable
fun Spinner(size: Dp = 18.dp, color: Color = Kit.colors.muted) {
    val turn = rememberInfiniteTransition(label = "spinner")
    val reduced = Kit.reducedMotion(LocalContext.current)
    val angle by turn.animateFloat(
        0f, 360f, infiniteRepeatable(tween(Kit.spinnerMs(reduced), easing = LinearEasing), RepeatMode.Restart), label = "angle",
    )
    Canvas(
        Modifier
            .size(size)
            .rotate(angle)
            .semantics { contentDescription = "Working" },
    ) {
        val w = 1.5.dp.toPx()
        drawArc(
            color, 0f, 270f, false, Offset(w / 2, w / 2), Size(this.size.width - w, this.size.height - w),
            style = Stroke(w, cap = StrokeCap.Round),
        )
    }
}

// MARK: Lamp and Status

@Composable
fun LampKind.color(): Color = when (this) {
    LampKind.LIVE -> Kit.colors.live
    LampKind.GOOD -> Kit.colors.muted
    LampKind.IDLE -> Kit.colors.idle
    LampKind.WARNING -> Kit.colors.warning
    LampKind.FAILED -> Kit.colors.danger
}

/**
 * An 8 dot (steady: it never pulses; a change of color crossfades), or a
 * quiet muted check mark for `LampKind.GOOD` (passed/complete states,
 * never signal green).
 */
@Composable
fun Lamp(kind: LampKind, modifier: Modifier = Modifier) {
    if (kind == LampKind.GOOD) {
        KitIcon(Icon.CHECK, modifier, size = 12.dp, color = Kit.colors.muted)
    } else {
        val color by animateColorAsState(kind.color(), Kit.motion(MotionKind.STATE), label = "lamp")
        Box(
            modifier
                .size(Kit.lamp)
                .background(color, CircleShape),
        )
    }
}

/** A lamp and its word, with nothing behind it. */
@Composable
fun Status(
    kind: LampKind,
    word: String,
    modifier: Modifier = Modifier,
    working: Boolean = false,
    /**
     * The other words this status shows at other times. It keeps the width
     * of the longest, so a status in a row is never cut short and the lamps
     * down a list stay in line as the words change.
     */
    among: List<String> = emptyList(),
) {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val style = Type.status
    val widest = remember(among, style, density) {
        with(density) { (among.maxOfOrNull { measurer.measure(it, style, maxLines = 1).size.width } ?: 0).toDp() }
    }
    Row(
        modifier.semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // One place for the lamp and the spinner, so a word does not move between them.
        Box(Modifier.size(12.dp), contentAlignment = Alignment.Center) {
            Crossfade(working, animationSpec = Kit.motion(MotionKind.STATE), label = "working") { busy ->
                if (busy) Spinner(12.dp) else Lamp(kind)
            }
        }
        // A word changing in place crossfades with its lamp.
        val wordColor = if (kind == LampKind.GOOD) Kit.colors.muted else Kit.colors.text
        Crossfade(word, Modifier.widthIn(min = widest), animationSpec = Kit.motion(MotionKind.STATE), label = "word") {
            KitText(it, Type.status, color = wordColor, maxLines = 1)
        }
    }
}

/**
 * A number that changes in place: it holds the width of its longest usual
 * value (`widest`), right-aligned, so what is beside it stays where it is.
 */
@Composable
fun ChangingText(text: String, widest: String, style: TextStyle, modifier: Modifier = Modifier, color: Color = Kit.colors.text) {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val width = remember(widest, style, density) { with(density) { measurer.measure(widest, style).size.width.toDp() } }
    KitText(text, style, modifier.widthIn(min = width), color = color, maxLines = 1, align = TextAlign.End)
}

// MARK: Card

/** A surface with a 1 border and a 12 corner. */
@Composable
fun Card(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val shape = Kit.continuous(Kit.radiusCard)
    Column(
        modifier
            .fillMaxWidth()
            .background(Kit.colors.surface, shape)
            .border(Kit.border1, Kit.colors.border, shape)
            .padding(Kit.cardPadding),
        content = content,
    )
}

/**
 * A card that opens something: pressed, its border is the strong one and
 * its surface the hover surface.
 */
@Composable
fun CardButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    onLongClick: (() -> Unit)? = null,
    content: @Composable RowScope.() -> Unit,
) {
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    val shape = Kit.continuous(Kit.radiusCard)
    Row(
        modifier
            .fillMaxWidth()
            .focusRing(source, Kit.radiusCard)
            .sink(press)
            .clip(shape)
            .background(lerp(kit.surface, kit.surfaceHover, press))
            .border(Kit.border1, lerp(kit.border, kit.borderStrong, press), shape)
            .then(
                if (onLongClick != null) {
                    Modifier.combinedClickable(
                        interactionSource = source, indication = null, role = Role.Button,
                        onLongClick = onLongClick, onClick = onClick,
                    )
                } else {
                    Modifier.clickable(source, indication = null, role = Role.Button, onClick = onClick)
                },
            )
            .padding(Kit.cardPadding),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/** Each machine drawn by kind, as an outline in a 40 sunken square. */
@Composable
fun DeviceGlyph(icon: Icon) {
    Box(
        Modifier
            .size(Kit.glyph)
            .background(Kit.colors.sunken, Kit.continuous(Kit.radiusControl)),
        contentAlignment = Alignment.Center,
    ) {
        KitIcon(icon)
    }
}

// MARK: Icons

/**
 * The kit's outline icons: a 20-unit grid, a 1.5-unit stroke, round ends,
 * from the same points as the desktop app's
 * (`crates/pace-app/src/widgets.rs`).
 */
enum class Icon {
    HOME, FLEET, SIDEBAR, COLUMNS, DESKTOP, LAPTOP, SERVER, PHONE, TABLET, TERMINAL, SETTINGS, PLUS, PLUS_CIRCLE, CHECK, CLOSE, MORE, COPY,
    ARROW_RIGHT, ARROW_LEFT, ARROW_UP, CHEVRON_UP, CHEVRON_DOWN, CHEVRON_RIGHT, CHEVRON_LEFT, SEARCH, REFRESH, LEAVE, LIST, POWER, FOLDER,
    FOLDER_PLUS, FILE, DOWNLOAD, UPLOAD, EYE, EYE_OFF, GRID, TABS, KEYBOARD, KEYBOARD_HIDE, SOUND, SOUND_OFF, MONITORS,
    STATISTICS, TRACKPAD, POINTER, KEY, TRASH, PENCIL, NETWORK, QR, PASTE, SHARE, SELECT, WINDOW,
    TV, CONTROLLER, MOUSE, ADD_SCREEN, FULL_SCREEN, EXIT_FULL_SCREEN, MINUS, LOCK, UNLOCK, GAUGE, INBOUND,
}

@Composable
fun KitIcon(icon: Icon, modifier: Modifier = Modifier, size: Dp = Kit.iconTouch, color: Color = Kit.colors.text) {
    Canvas(modifier.size(size)) { drawIcon(icon, color) }
}

private fun DrawScope.drawIcon(icon: Icon, color: Color) {
    val s = size.width / 20f
    val stroke = Stroke(1.5f * s, cap = StrokeCap.Round, join = StrokeJoin.Round)
    fun at(x: Float, y: Float) = Offset(x * s, y * s)
    fun rr(x0: Float, y0: Float, x1: Float, y1: Float, r: Float) =
        drawRoundRect(color, at(x0, y0), Size((x1 - x0) * s, (y1 - y0) * s), CornerRadius(r * s), stroke)

    fun line(vararg pts: Pair<Float, Float>, closed: Boolean = false) {
        val path = Path()
        pts.forEachIndexed { i, (x, y) -> if (i == 0) path.moveTo(x * s, y * s) else path.lineTo(x * s, y * s) }
        if (closed) path.close()
        drawPath(path, color, style = stroke)
    }

    fun dot(x: Float, y: Float, r: Float) = drawCircle(color, r * s, at(x, y))
    fun ring(x: Float, y: Float, r: Float) = drawCircle(color, r * s, at(x, y), style = stroke)
    fun arc(cx: Float, cy: Float, r: Float, from: Float, to: Float) = drawArc(
        color, from, to - from, false, at(cx - r, cy - r), Size(2 * r * s, 2 * r * s), style = stroke,
    )
    when (icon) {
        Icon.HOME -> {
            line(
                3.5f to 9f, 10f to 3.5f, 16.5f to 9f, 16.5f to 16f, 15.5f to 17f, 12f to 17f, 12f to 12.5f, 8f to 12.5f,
                8f to 17f, 4.5f to 17f, 3.5f to 16f, closed = true,
            )
        }
        Icon.FLEET -> for ((x, y) in listOf(3f to 3f, 11f to 3f, 3f to 11f, 11f to 11f)) rr(x, y, x + 6f, y + 6f, 1.8f)
        Icon.SIDEBAR -> {
            rr(2.5f, 3.5f, 17.5f, 16.5f, 2.5f)
            line(8f to 3.5f, 8f to 16.5f)
        }
        // Screens beside each other.
        Icon.COLUMNS -> {
            rr(2.5f, 4f, 9.5f, 16f, 1.8f)
            rr(11f, 4f, 17.5f, 16f, 1.8f)
        }
        Icon.DESKTOP -> {
            rr(2.5f, 3.5f, 17.5f, 14f, 2.5f)
            line(7f to 17f, 13f to 17f)
        }
        Icon.LAPTOP -> {
            rr(4f, 4.5f, 16f, 12.5f, 2f)
            line(2f to 15.5f, 18f to 15.5f)
        }
        Icon.SERVER -> {
            rr(3f, 3f, 17f, 9f, 2f)
            rr(3f, 11f, 17f, 17f, 2f)
            dot(6f, 6f, 0.9f)
            dot(6f, 14f, 0.9f)
        }
        Icon.PHONE -> {
            rr(6f, 2.5f, 14f, 17.5f, 2.5f)
            line(9f to 15f, 11f to 15f)
        }
        Icon.TABLET -> {
            rr(3.5f, 2.5f, 16.5f, 17.5f, 2.5f)
            line(9f to 15f, 11f to 15f)
        }
        Icon.TERMINAL -> {
            rr(2.5f, 3.5f, 17.5f, 16.5f, 2.5f)
            line(6f to 8f, 8.5f to 10f, 6f to 12f)
            line(10f to 12.5f, 14f to 12.5f)
        }
        Icon.SETTINGS -> {
            line(3f to 6.5f, 10.5f to 6.5f)
            line(14.5f to 6.5f, 17f to 6.5f)
            line(3f to 13.5f, 5.5f to 13.5f)
            line(9.5f to 13.5f, 17f to 13.5f)
            ring(12.5f, 6.5f, 2f)
            ring(7.5f, 13.5f, 2f)
        }
        Icon.PLUS -> {
            line(10f to 4f, 10f to 16f)
            line(4f to 10f, 16f to 10f)
        }
        Icon.PLUS_CIRCLE -> {
            ring(10f, 10f, 7.5f)
            line(10f to 6.5f, 10f to 13.5f)
            line(6.5f to 10f, 13.5f to 10f)
        }
        Icon.MINUS -> line(4f to 10f, 16f to 10f)
        Icon.CHECK -> line(4.5f to 10.5f, 8f to 14f, 15.5f to 6f)
        Icon.CLOSE -> {
            line(5f to 5f, 15f to 15f)
            line(15f to 5f, 5f to 15f)
        }
        Icon.MORE -> for (x in listOf(5f, 10f, 15f)) dot(x, 10f, 1.3f)
        Icon.COPY -> {
            rr(7f, 7f, 16.5f, 16.5f, 2f)
            line(4f to 12.5f, 3.5f to 12.5f, 3.5f to 3.5f, 12.5f to 3.5f, 12.5f to 4f)
        }
        Icon.ARROW_RIGHT -> {
            line(4f to 10f, 16f to 10f)
            line(11f to 5f, 16f to 10f, 11f to 15f)
        }
        Icon.ARROW_LEFT -> {
            line(16f to 10f, 4f to 10f)
            line(9f to 5f, 4f to 10f, 9f to 15f)
        }
        Icon.ARROW_UP -> {
            line(10f to 16f, 10f to 4f)
            line(5f to 9f, 10f to 4f, 15f to 9f)
        }
        Icon.CHEVRON_DOWN -> line(6f to 8f, 10f to 12f, 14f to 8f)
        Icon.CHEVRON_UP -> line(6f to 12f, 10f to 8f, 14f to 12f)
        Icon.SEARCH -> {
            ring(9f, 9f, 5f)
            line(13f to 13f, 16.5f to 16.5f)
        }
        Icon.CHEVRON_RIGHT -> line(8f to 6f, 12f to 10f, 8f to 14f)
        Icon.CHEVRON_LEFT -> line(12f to 6f, 8f to 10f, 12f to 14f)
        Icon.REFRESH -> {
            arc(10f, 10f, 6f, -60f, 240f)
            line(13f to 2.8f, 13f to 4.8f, 11f to 4.8f)
        }
        Icon.LEAVE -> {
            line(8f to 3.5f, 4.5f to 3.5f, 3.5f to 4.5f, 3.5f to 15.5f, 4.5f to 16.5f, 8f to 16.5f)
            line(8f to 10f, 17f to 10f)
            line(13.5f to 6.5f, 17f to 10f, 13.5f to 13.5f)
        }
        Icon.LIST -> for (y in listOf(5f, 10f, 15f)) {
            dot(3.5f, y, 1f)
            line(7f to y, 17f to y)
        }
        Icon.POWER -> {
            arc(10f, 11f, 6.5f, -50f, 230f)
            line(10f to 2.5f, 10f to 10f)
        }
        Icon.FOLDER, Icon.FOLDER_PLUS -> {
            line(
                2.5f to 5f, 3.5f to 4f, 7.5f to 4f, 9.5f to 6f, 16.5f to 6f, 17.5f to 7f, 17.5f to 15f,
                16.5f to 16f, 3.5f to 16f, 2.5f to 15f, closed = true,
            )
            if (icon == Icon.FOLDER_PLUS) {
                line(10f to 8.5f, 10f to 13.5f)
                line(7.5f to 11f, 12.5f to 11f)
            }
        }
        Icon.FILE -> {
            line(4.5f to 3.5f, 4.5f to 16.5f, 15.5f to 16.5f, 15.5f to 7.5f, 11.5f to 3.5f, closed = true)
            line(11.5f to 3.5f, 11.5f to 7.5f, 15.5f to 7.5f)
        }
        Icon.DOWNLOAD -> {
            line(10f to 3f, 10f to 13f)
            line(5.5f to 8.5f, 10f to 13f, 14.5f to 8.5f)
            line(4f to 16.5f, 16f to 16.5f)
        }
        Icon.UPLOAD -> {
            line(10f to 16f, 10f to 6f)
            line(5.5f to 10.5f, 10f to 6f, 14.5f to 10.5f)
            line(4f to 3f, 16f to 3f)
        }
        Icon.EYE, Icon.EYE_OFF -> {
            val top = (0..12).map { i ->
                val t = i / 12f
                (2.5f + 15f * t) to (10f - 5.5f * kotlin.math.sin(t * Math.PI).toFloat())
            }
            val bottom = top.reversed().map { (x, y) -> x to (20f - y) }
            line(*(top + bottom.subList(1, bottom.size - 1)).toTypedArray(), closed = true)
            ring(10f, 10f, 2.5f)
            if (icon == Icon.EYE_OFF) line(4f to 16f, 16f to 4f)
        }
        Icon.GRID -> for ((x, y) in listOf(3f to 3.5f, 11f to 3.5f, 3f to 11f, 11f to 11f)) rr(x, y, x + 6f, y + 5.5f, 1.5f)
        Icon.TABS -> {
            rr(2.5f, 6.5f, 17.5f, 16.5f, 2f)
            line(4f to 3.5f, 9f to 3.5f)
            line(11f to 3.5f, 16f to 3.5f)
        }
        Icon.KEYBOARD -> {
            rr(2f, 5f, 18f, 15f, 2f)
            for (x in listOf(5.5f, 8.5f, 11.5f, 14.5f)) dot(x, 8.5f, 0.8f)
            line(6.5f to 12f, 13.5f to 12f)
        }
        Icon.KEYBOARD_HIDE -> {
            // The keyboard, and a chevron under it pointing down: away.
            rr(2f, 2.5f, 18f, 12f, 2f)
            for (x in listOf(5.5f, 8.5f, 11.5f, 14.5f)) dot(x, 5.75f, 0.8f)
            line(6.5f to 9f, 13.5f to 9f)
            line(7f to 14.75f, 10f to 17.5f, 13f to 14.75f)
        }
        Icon.SOUND, Icon.SOUND_OFF -> {
            line(3f to 8f, 6f to 8f, 10f to 4.5f, 10f to 15.5f, 6f to 12f, 3f to 12f, closed = true)
            if (icon == Icon.SOUND) {
                arc(10f, 10f, 3.5f, -45f, 45f)
                arc(10f, 10f, 6.5f, -45f, 45f)
            } else {
                line(13f to 7.5f, 17.5f to 12.5f)
                line(17.5f to 7.5f, 13f to 12.5f)
            }
        }
        Icon.MONITORS -> {
            // Two screens of different sizes on one desk line.
            rr(1.5f, 3.5f, 11.5f, 11f, 1.5f)
            rr(13f, 6.5f, 18.5f, 11f, 1.25f)
            line(6.5f to 11f, 6.5f to 15.5f)
            line(15.75f to 11f, 15.75f to 15.5f)
            line(2.5f to 15.5f, 17.5f to 15.5f)
        }
        // One screen on its stand with a plus in it: a screen to add.
        Icon.ADD_SCREEN -> {
            rr(2f, 3.5f, 18f, 13.5f, 1.5f)
            line(10f to 13.5f, 10f to 16.5f)
            line(6.5f to 16.5f, 13.5f to 16.5f)
            line(10f to 6f, 10f to 11f)
            line(7.5f to 8.5f, 12.5f to 8.5f)
        }
        // A pulse line: the Meter beside it is the bars.
        Icon.STATISTICS -> line(2f to 10.5f, 6f to 10.5f, 8f to 5f, 11.5f to 15.5f, 13.5f to 10.5f, 18f to 10.5f)
        // The picture turned down, or not kept up with: a dial's upper half
        // on its base line, the needle low, toward the left.
        Icon.GAUGE -> {
            arc(10f, 14f, 7.5f, 180f, 360f)
            line(2.5f to 14f, 17.5f to 14f)
            line(10f to 14f, 6f to 10.5f)
        }
        // A trackpad: a plate with its two buttons' line.
        Icon.TRACKPAD -> {
            rr(3f, 4f, 17f, 16f, 2.5f)
            line(3f to 12f, 17f to 12f)
            line(10f to 12f, 10f to 16f)
        }
        // Direct touch: a pointer arrow.
        Icon.POINTER -> line(5f to 3.5f, 5f to 15.5f, 8.5f to 12.5f, 11f to 17f, 13f to 16f, 10.5f to 11.5f, 15f to 11.5f, closed = true)
        Icon.LOCK -> {
            rr(4.5f, 9f, 15.5f, 17f, 2f)
            arc(10f, 7.5f, 3.5f, 180f, 360f)
            line(6.5f to 7.5f, 6.5f to 9f)
            line(13.5f to 7.5f, 13.5f to 9f)
        }
        Icon.UNLOCK -> {
            rr(4.5f, 9f, 15.5f, 17f, 2f)
            arc(10f, 5.5f, 3.5f, 180f, 360f)
            line(6.5f to 5.5f, 6.5f to 9f)
        }
        // Host Only: an arrow going in and none coming out.
        Icon.INBOUND -> {
            line(2.5f to 10f, 12f to 10f)
            line(8.5f to 6.5f, 12f to 10f, 8.5f to 13.5f)
            line(11.5f to 3.5f, 16.5f to 3.5f, 16.5f to 16.5f, 11.5f to 16.5f)
        }
        Icon.KEY -> {
            ring(6.5f, 13.5f, 3.5f)
            line(9f to 11f, 16.5f to 3.5f)
            line(13.5f to 6.5f, 16f to 9f)
        }
        Icon.TRASH -> {
            line(3.5f to 5.5f, 16.5f to 5.5f)
            line(7.5f to 5.5f, 7.5f to 3.5f, 12.5f to 3.5f, 12.5f to 5.5f)
            line(5f to 5.5f, 5.8f to 16.5f, 14.2f to 16.5f, 15f to 5.5f)
        }
        Icon.PENCIL -> {
            line(4f to 16f, 4.5f to 12.5f, 13f to 4f, 16f to 7f, 7.5f to 15.5f, closed = true)
            line(11.5f to 5.5f, 14.5f to 8.5f)
        }
        Icon.NETWORK -> {
            ring(10f, 10f, 7f)
            line(3f to 10f, 17f to 10f)
            arc(10f, 3f, 9f, 50f, 130f)
            arc(10f, 17f, 9f, 230f, 310f)
        }
        Icon.QR -> {
            rr(3f, 3f, 8.5f, 8.5f, 1.2f)
            rr(11.5f, 3f, 17f, 8.5f, 1.2f)
            rr(3f, 11.5f, 8.5f, 17f, 1.2f)
            dot(12.5f, 12.5f, 1f)
            dot(16f, 12.5f, 1f)
            dot(12.5f, 16f, 1f)
            dot(16f, 16f, 1f)
        }
        // Paste: a clipboard.
        Icon.PASTE -> {
            rr(4.5f, 4.5f, 15.5f, 17f, 2f)
            rr(7.5f, 2.5f, 12.5f, 6f, 1.2f)
            line(7.5f to 10f, 12.5f to 10f)
            line(7.5f to 13f, 11f to 13f)
        }
        Icon.SHARE -> {
            line(10f to 12f, 10f to 3f)
            line(6.5f to 6.5f, 10f to 3f, 13.5f to 6.5f)
            line(6f to 9f, 4.5f to 9f, 4.5f to 16.5f, 15.5f to 16.5f, 15.5f to 9f, 14f to 9f)
        }
        Icon.SELECT -> {
            ring(10f, 10f, 6.5f)
            line(7f to 10.2f, 9.2f to 12.5f, 13.2f to 7.8f)
        }
        Icon.WINDOW -> {
            rr(2.5f, 4f, 17.5f, 16f, 2f)
            line(2.5f to 7.5f, 17.5f to 7.5f)
        }
        Icon.TV -> {
            rr(2.5f, 4f, 17.5f, 14f, 2f)
            line(6.5f to 17f, 13.5f to 17f)
        }
        // Four corners pointing out, and in to leave: the viewer's own.
        Icon.FULL_SCREEN -> {
            line(3f to 7.5f, 3f to 3f, 7.5f to 3f)
            line(12.5f to 3f, 17f to 3f, 17f to 7.5f)
            line(17f to 12.5f, 17f to 17f, 12.5f to 17f)
            line(7.5f to 17f, 3f to 17f, 3f to 12.5f)
        }
        Icon.EXIT_FULL_SCREEN -> {
            line(3f to 7.5f, 7.5f to 7.5f, 7.5f to 3f)
            line(12.5f to 3f, 12.5f to 7.5f, 17f to 7.5f)
            line(17f to 12.5f, 12.5f to 12.5f, 12.5f to 17f)
            line(7.5f to 17f, 7.5f to 12.5f, 3f to 12.5f)
        }
        Icon.CONTROLLER -> {
            rr(2.5f, 6f, 17.5f, 15f, 4.5f)
            line(5.5f to 10.5f, 8.5f to 10.5f)
            line(7f to 9f, 7f to 12f)
            dot(12.5f, 11.5f, 0.9f)
            dot(14.5f, 9.5f, 0.9f)
        }
        Icon.MOUSE -> {
            rr(5.5f, 2.5f, 14.5f, 17.5f, 4.5f)
            line(10f to 5.5f, 10f to 8.5f)
        }
    }
}

// MARK: Menu

/** One row of a menu: its label, why not under it, a check or an icon. */
class MenuRow(
    val label: String,
    val icon: Icon? = null,
    val enabled: Boolean = true,
    val why: String = "",
    val danger: Boolean = false,
    val checked: Boolean? = null,
    /** A line of words alone: an address, a reason. */
    val note: Boolean = false,
    /** A divider before this row. */
    val divided: Boolean = false,
    /** What the row does, in a line under its label. */
    val hint: String = "",
    val action: () -> Unit = {},
)

/**
 * How far down the window a menu may reach, in the window's pixels: the
 * top of the page's floating dock while it shows, so a menu never covers
 * the Fleet, Add and Settings tabs. Unbounded where there is no dock.
 */
val LocalMenuFloor = compositionLocalOf { Int.MAX_VALUE }

/**
 * Where a menu opens: 8 from what opened it, on the side with room, its
 * left edge on the button's, moved only as far as it must to stay 8 inside
 * the window and above the page's dock (`floor`).
 */
private class MenuPlace(private val gap: Int, private val margin: Int, private val floor: Int) : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize): IntOffset {
        // Inside the page's margins, as the cards it floats over are.
        val x = anchorBounds.left.coerceAtMost(windowSize.width - popupContentSize.width - margin).coerceAtLeast(margin)
        val bottom = minOf(windowSize.height, floor)
        val below = anchorBounds.bottom + gap
        val above = anchorBounds.top - gap - popupContentSize.height
        val y = when {
            below + popupContentSize.height <= bottom - gap -> below
            above >= gap -> above
            else -> (bottom - popupContentSize.height - gap).coerceAtLeast(gap)
        }
        return IntOffset(x, y)
    }
}

/**
 * What floats from a button (brand/README.md, "Menu"): the popover's fill,
 * 12 corner, 4 padding, arriving with a fade as it rises 4. It scrolls when
 * it is taller than the window.
 */
@Composable
fun KitPopover(onClose: () -> Unit, minWidth: Dp = Kit.menu, maxWidth: Dp = 360.dp, content: @Composable ColumnScope.() -> Unit) {
    val kit = Kit.colors
    val density = LocalDensity.current
    val shape = Kit.continuous(Kit.radiusPanel)
    val reduced = Kit.reducedMotion(LocalContext.current)
    val margin = Kit.pageSide
    val floor = LocalMenuFloor.current
    val place = remember(density, margin, floor) { MenuPlace(with(density) { Kit.s8.roundToPx() }, with(density) { margin.roundToPx() }, floor) }
    val arrive = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        arrive.animateTo(1f, Kit.motion(MotionKind.ENTER, reduced))
    }
    // Never taller than the room above the dock: it scrolls instead.
    val tallest = minOf(
        LocalConfiguration.current.screenHeightDp.dp,
        if (floor == Int.MAX_VALUE) Dp.Infinity else with(density) { floor.toDp() },
    ) - Kit.s16
    Popup(popupPositionProvider = place, onDismissRequest = onClose, properties = PopupProperties(focusable = true)) {
        Column(
            Modifier
                .graphicsLayer {
                    alpha = arrive.value
                    if (!reduced) translationY = (1f - arrive.value) * Kit.s4.toPx()
                }
                // Raised over the page in both themes: a shadow, and in the
                // dark the step-lighter surface, as a raised panel is.
                .shadow(if (kit.dark) 16.dp else 10.dp, shape, ambientColor = Color(Tokens.Theme.Light.Shadow.color), spotColor = Color(Tokens.Theme.Light.Shadow.color))
                .background(if (kit.dark) kit.surfaceHover else kit.surface, shape)
                .border(Kit.border1, if (kit.dark) kit.borderStrong else kit.border, shape)
                .clip(shape)
                .heightIn(max = tallest)
                .widthIn(min = minWidth, max = maxWidth)
                .width(IntrinsicSize.Max)
                .verticalScroll(rememberScrollState())
                .padding(Kit.s4),
            content = content,
        )
    }
}

/** The kit's Menu, from whatever opens it: rows 44 tall in one icon column and one text column. */
@Composable
fun KitMenu(open: Boolean, onClose: () -> Unit, rows: List<MenuRow>, minWidth: Dp = Kit.menu) {
    if (!open) return
    val kit = Kit.colors
    // A row without an icon keeps the column empty, so every label starts on one line.
    val iconColumn = rows.any { !it.note && (it.icon != null || it.checked != null) }
    val rowShape = Kit.continuous(Kit.concentric(Kit.radiusPanel, Kit.s4))
    KitPopover(onClose, minWidth = minWidth) {
        for (row in rows) {
            if (row.divided) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .padding(vertical = Kit.s4)
                        .height(Kit.border1)
                        .background(kit.border),
                )
            }
            if (row.note) {
                Sentence(
                    row.label, Type.small,
                    Modifier
                        .widthIn(max = 280.dp)
                        .padding(horizontal = Kit.s8, vertical = Kit.s8),
                )
                continue
            }
            val color = if (row.danger) kit.dangerText else kit.text
            val twoLines = (!row.enabled && row.why.isNotEmpty()) || row.hint.isNotEmpty()
            Row(
                Modifier
                    .fillMaxWidth()
                    .defaultMinSize(minHeight = Kit.control)
                    .clip(rowShape)
                    .clickable(enabled = row.enabled, role = Role.Button) {
                        onClose()
                        row.action()
                    }
                    .semantics { if (row.checked != null) selected = row.checked }
                    .padding(horizontal = Kit.s8, vertical = if (twoLines) Kit.s8 else Kit.s4),
                horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                // With a line under the label, the icon stays on the label's line.
                verticalAlignment = if (twoLines) Alignment.Top else Alignment.CenterVertically,
            ) {
                if (iconColumn) {
                    Box(
                        Modifier
                            .width(Kit.icon)
                            .height(if (twoLines) 20.dp else Kit.icon)
                            .alpha(if (row.enabled) 1f else Kit.disabledAlpha),
                        contentAlignment = Alignment.Center,
                    ) {
                        when {
                            row.checked == true -> KitIcon(Icon.CHECK, size = Kit.icon, color = kit.accentText)
                            row.checked == null && row.icon != null -> KitIcon(row.icon, size = Kit.icon, color = color)
                        }
                    }
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                    KitText(
                        row.label, Type.label,
                        Modifier.alpha(if (row.enabled) 1f else Kit.disabledAlpha),
                        color = if (row.checked == true) kit.accentText else color,
                    )
                    // Why it cannot act stays readable: the reason is what a person came for.
                    if (!row.enabled && row.why.isNotEmpty()) {
                        Sentence(row.why, Type.small, Modifier.widthIn(max = 260.dp))
                    } else if (row.hint.isNotEmpty()) {
                        Sentence(row.hint, Type.small, Modifier.widthIn(max = 260.dp))
                    }
                }
            }
        }
    }
}

/** The three dots that open a menu, 44 square. */
@Composable
fun MoreButton(
    name: String,
    rows: () -> List<MenuRow>,
    modifier: Modifier = Modifier,
    icon: Icon = Icon.MORE,
    size: Dp = Kit.iconTouch,
    tint: Color? = if (icon == Icon.MORE) Kit.colors.muted else null,
) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        IconButton(icon, name, { open = true }, tint = tint, size = size)
        if (open) KitMenu(true, { open = false }, rows())
    }
}

/** The selects of one group share one width, the longest choice among them, so they line up. */
class SelectGroup {
    var width by mutableStateOf(0.dp)
        private set

    fun holds(needed: Dp) {
        if (needed > width) width = needed
    }
}

val LocalSelectGroup = staticCompositionLocalOf<SelectGroup?> { null }

/**
 * A choice from a short list: a Secondary button with a chevron that opens
 * a menu with a check beside the chosen row.
 */
@Composable
fun <T> Select(options: List<T>, selection: T, name: (T) -> String, onPick: (T) -> Unit, modifier: Modifier = Modifier, label: String = "") {
    val kit = Kit.colors
    val view = LocalView.current
    val density = LocalDensity.current
    var open by remember { mutableStateOf(false) }
    var ownWidth by remember { mutableStateOf(0.dp) }
    val shape = Kit.continuous(Kit.radiusControl)
    val group = LocalSelectGroup.current
    val measurer = rememberTextMeasurer()
    val words = options.map(name)
    // 12 left, the longest word, 8 to the chevron, the chevron, 8 right.
    val needed = remember(words, density) {
        with(density) { words.maxOf { measurer.measure(it, Type.label).size.width }.toDp() } + Kit.s12 + Kit.s8 + Kit.icon + Kit.s8
    }
    LaunchedEffect(group, needed) { group?.holds(needed) }
    Box(modifier) {
        Row(
            Modifier
                .widthIn(min = maxOf(needed, group?.width ?: 0.dp))
                .defaultMinSize(minHeight = Kit.control)
                .onSizeChanged { ownWidth = with(density) { it.width.toDp() } }
                .clip(shape)
                .background(kit.surface)
                .border(Kit.border1, kit.borderStrong, shape)
                .clickable(role = Role.DropdownList) { open = true }
                .padding(start = Kit.s12, end = Kit.s8)
                .semantics { if (label.isNotEmpty()) contentDescription = "$label: ${name(selection)}" },
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KitText(name(selection), Type.label, Modifier.padding(end = Kit.s8), maxLines = 1)
            KitIcon(Icon.CHEVRON_DOWN, size = Kit.icon)
        }
        if (open) {
            // The select's own width, wider only when a row needs it.
            KitMenu(true, { open = false }, options.map { option ->
                MenuRow(name(option), checked = option == selection) {
                    if (option != selection) Haptics.selection(view)
                    onPick(option)
                }
            }, minWidth = ownWidth)
        }
    }
}

// MARK: Settings Row

/**
 * A setting: its label with what it does under it at the left, its control
 * at the right. With the system's text large, or a narrow card, the
 * control goes under the label instead of beside it, and the sentence
 * under both at the card's width.
 */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun SettingsRow(
    label: String,
    detail: String? = null,
    /** Beside the label: a state (Connected). */
    status: (@Composable () -> Unit)? = null,
    control: @Composable () -> Unit,
) {
    val name: @Composable (Modifier) -> Unit = { modifier ->
        if (status == null) {
            KitText(label, Type.label, modifier)
        } else {
            Row(modifier, horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
                KitText(label, Type.label)
                status()
            }
        }
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val stacked = LocalDensity.current.fontScale >= 1.3f || maxWidth < 300.dp
        Column(verticalArrangement = Arrangement.spacedBy(if (stacked) Kit.s8 else Kit.s2)) {
            if (stacked) {
                // The control on the label's line where both fit (a switch
                // beside a short label), otherwise on the line under it.
                FlowRow(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalArrangement = Arrangement.spacedBy(Kit.s8),
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    name(Modifier.padding(end = Kit.s16))
                    Box(Modifier.defaultMinSize(minHeight = Kit.control), contentAlignment = Alignment.CenterStart) { control() }
                }
            } else {
                // The label with its sentence 2 under it at the left, the
                // control at the right (brand/README.md, "Settings Row"):
                // the sentence stays with its label, never floating under
                // the row.
                Row(
                    Modifier
                        .fillMaxWidth()
                        .defaultMinSize(minHeight = Kit.control),
                    horizontalArrangement = Arrangement.spacedBy(Kit.s16),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                        name(Modifier)
                        if (detail != null) Sentence(detail, Type.small)
                    }
                    control()
                }
            }
            if (stacked && detail != null) Sentence(detail, Type.small)
        }
    }
}

/** A group of settings rows in a card, under its name. */
@Composable
fun SettingsGroup(title: String, content: @Composable ColumnScope.() -> Unit) {
    val selects = remember { SelectGroup() }
    Column(verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
        Heading(title)
        CompositionLocalProvider(LocalSelectGroup provides selects) {
            Card { Column(verticalArrangement = Arrangement.spacedBy(Kit.s16), content = content) }
        }
    }
}

/** The kit's switch: the accent when on, the strong border's track when off. */
@Composable
fun KitSwitch(on: Boolean, onChange: (Boolean) -> Unit, name: String, enabled: Boolean = true, busy: Boolean = false) {
    val kit = Kit.colors
    val view = LocalView.current
    val reduced = Kit.reducedMotion(LocalContext.current)
    val source = remember { MutableInteractionSource() }
    val track by animateColorAsState(
        if (on) kit.accent else kit.borderStrong,
        Kit.motion(MotionKind.STATE, reduced), label = "track",
    )
    val thumbAt by animateDpAsState(
        if (on) 18.dp else 2.dp,
        if (reduced) tween(0) else Kit.motion(MotionKind.MOVE, false), label = "thumb",
    )
    // 36 by 20 in a finger's 44, its right edge on the row's.
    Box(
        Modifier
            .size(Kit.control)
            .alpha(if (enabled) 1f else Kit.disabledAlpha)
            .toggleable(on, source, indication = null, enabled = enabled && !busy, role = Role.Switch) {
                Haptics.selection(view)
                onChange(it)
            }
            .semantics { contentDescription = name },
        contentAlignment = Alignment.CenterEnd,
    ) {
        Box(
            Modifier
                .size(36.dp, Kit.s20)
                .focusRing(source, Kit.s12)
                .background(track, CircleShape),
            contentAlignment = Alignment.CenterStart,
        ) {
            Box(
                Modifier
                    .offset(x = thumbAt)
                    .size(Kit.icon)
                    .background(if (on) kit.onAccent else Color(Tokens.Switch.thumb), CircleShape)
                    // While off, its edge: a faded (disabled) switch in the
                    // light theme keeps its thumb seen.
                    .then(if (on) Modifier else Modifier.border(Kit.border1, kit.borderStrong, CircleShape)),
                contentAlignment = Alignment.Center,
            ) {
                if (busy) Spinner(12.dp, color = if (on) kit.accent else LightKit.muted)
            }
        }
    }
}

// MARK: Field

/** Label above, a 44-tall control with a strong border, hint or error below. */
@Composable
fun Field(
    label: String,
    text: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    prompt: String = "",
    hint: String? = null,
    error: String? = null,
    mono: Boolean = false,
    url: Boolean = false,
    /** A secret (a recovery code): drawn as dots. */
    secure: Boolean = false,
    /** A code: letters come as capitals, as the code is shown. */
    capitals: Boolean = false,
    /** A name: each word starts with a capital as it is typed. */
    words: Boolean = false,
    enabled: Boolean = true,
    onSubmit: (() -> Unit)? = null,
    focusRequester: FocusRequester? = null,
    /** Before the words: a search field's. */
    icon: Icon? = null,
) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusControl)
    var focused by remember { mutableStateOf(false) }
    // A secret has Show and Hide at its right, so a long one can be
    // checked, as on every platform.
    var shown by remember { mutableStateOf(false) }
    Column(modifier.alpha(if (enabled) 1f else Kit.disabledAlpha), verticalArrangement = Arrangement.spacedBy(Kit.s4)) {
        if (label.isNotEmpty()) KitText(label, Type.label)
        val style = (if (mono) Type.code else Type.body).copy(color = kit.text)
        BasicTextField(
            value = text,
            onValueChange = onChange,
            enabled = enabled,
            singleLine = true,
            textStyle = style,
            cursorBrush = SolidColor(kit.text),
            visualTransformation = if (secure && !shown) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardOptions = KeyboardOptions(
                capitalization = when {
                    capitals -> KeyboardCapitalization.Characters
                    words -> KeyboardCapitalization.Words
                    else -> KeyboardCapitalization.None
                },
                autoCorrectEnabled = false,
                keyboardType = if (secure) KeyboardType.Password else if (url) KeyboardType.Uri else KeyboardType.Text,
                imeAction = if (onSubmit != null) ImeAction.Done else ImeAction.Default,
            ),
            keyboardActions = KeyboardActions(onDone = { onSubmit?.invoke() }),
            modifier = Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = Kit.control)
                .then(if (focusRequester != null) Modifier.focusRequester(focusRequester) else Modifier)
                .onFocusChanged { focused = it.isFocused }
                .then(if (focused) Modifier.ring(if (error == null) kit.accent else kit.danger, Kit.radiusControl) else Modifier)
                .background(kit.surface, shape)
                .border(Kit.border1, if (error == null) kit.borderStrong else kit.danger, shape)
                .semantics { if (label.isNotEmpty()) contentDescription = label },
            decorationBox = { inner ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (icon != null) KitIcon(icon, Modifier.padding(start = Kit.s12), size = Kit.icon, color = kit.muted)
                    Box(Modifier.weight(1f).padding(start = if (icon != null) Kit.s8 else Kit.s12, end = if (secure) 0.dp else Kit.s12), contentAlignment = Alignment.CenterStart) {
                        // A placeholder in the hint's lighter step, so it never
                        // reads as something already typed.
                        if (text.isEmpty() && prompt.isNotEmpty()) KitText(prompt, style, color = kit.placeholder, maxLines = 1)
                        inner()
                    }
                    if (secure) IconButton(if (shown) Icon.EYE_OFF else Icon.EYE, if (shown) "Hide $label" else "Show $label", { shown = !shown }, tint = kit.muted)
                }
            },
        )
        if (error != null) {
            SelectionContainer { Sentence(error, Type.small, color = kit.dangerText) }
        } else if (hint != null) {
            Sentence(hint, Type.small)
        }
    }
}

fun copyToClipboard(context: Context, text: String, label: String = "Pace Remote") {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    clipboard.setPrimaryClip(ClipData.newPlainText(label, text))
}

/** The small Copy button inside a code block: it reads "Copied" for two seconds. */
@Composable
fun CopyButton(text: String, name: String = "Copy", modifier: Modifier = Modifier) = CopyButton(name, modifier) { text }

/**
 * Copy for AI: a problem in words for an assistant or a bug report, with no
 * names or addresses in it, made when it is pressed.
 */
@Composable
fun CopyForAi(modifier: Modifier = Modifier, text: () -> String) = CopyButton(forAiWords().label, modifier, text)

@Composable
private fun CopyButton(name: String, modifier: Modifier, text: () -> String) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(Kit.copiedFor.toLong())
            copied = false
        }
    }
    val kit = Kit.colors
    val source = remember { MutableInteractionSource() }
    val press = Kit.press(source)
    // In a card's corner, 8 from its edge: its own corner turns with the card's.
    val shape = Kit.continuous(Kit.concentric(Kit.radiusPanel, Kit.s8))
    Box(
        modifier
            .defaultMinSize(minWidth = Kit.control, minHeight = Kit.control)
            .clickable(source, indication = null, role = Role.Button) {
                copyToClipboard(context, text())
                copied = true
            },
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier
                .defaultMinSize(minHeight = Kit.controlInline)
                .sink(press)
                .background(lerp(Color.Transparent, kit.rowHover, press), shape)
                .padding(horizontal = Kit.s8),
            horizontalArrangement = Arrangement.spacedBy(Kit.s4),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // The label crossfades to Copied, and back after two seconds.
            Crossfade(copied, animationSpec = Kit.motion(MotionKind.STATE), label = "copied") { done ->
                Row(horizontalArrangement = Arrangement.spacedBy(Kit.s4), verticalAlignment = Alignment.CenterVertically) {
                    KitIcon(if (done) Icon.CHECK else Icon.COPY, size = Kit.icon)
                    KitText(if (done) "Copied" else name, Type.name, maxLines = 1)
                }
            }
        }
    }
}

/**
 * Mono on the sunken surface with a Copy button at the top right. A
 * command to run is one line with nothing else on it.
 */
@Composable
fun CodeBlock(
    code: String,
    /** A code in groups (a recovery code): a line ends between groups, never inside one. */
    groups: Boolean = false,
    /** A tap on the code shows it in large print. */
    onExpand: (() -> Unit)? = null,
    /** A key's fingerprint: the narrow Mono cut, so it is compared whole. */
    fingerprint: Boolean = false,
) {
    val face = if (fingerprint) Type.fingerprint else Type.code
    // 16 around multi-line text, 12 vertical for single-line values so text
    // sits vertically centered beside Copy. Copy keeps a finger's 44 target.
    val singleLine = !code.contains('\n')
    val vPad = if (singleLine) Kit.s12 else Kit.s16
    val reach = (Kit.control - Kit.controlInline) / 2
    val shape = Kit.continuous(Kit.radiusPanel)
    Row(
        Modifier
            .fillMaxWidth()
            .background(Kit.colors.sunken, shape)
            .border(Kit.border1, Kit.colors.border, shape)
            .padding(
                start = Kit.s16,
                end = (Kit.s16 - reach).coerceAtLeast(0.dp),
                top = (vPad - reach).coerceAtLeast(0.dp),
                bottom = (vPad - reach).coerceAtLeast(0.dp),
            ),
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalAlignment = if (singleLine) Alignment.CenterVertically else Alignment.Top,
    ) {
        if (groups || onExpand != null) {
            // A zero-width space after each hyphen is where a line may end.
            val shown = if (groups) code.replace("-", "-\u200B") else code
            Row(
                Modifier
                    .weight(1f)
                    .defaultMinSize(minHeight = Kit.control)
                    .then(if (onExpand != null) Modifier.clickable(role = Role.Button, onClickLabel = "View Larger", onClick = onExpand) else Modifier)
                    .clearAndSetSemantics {
                        contentDescription = code
                        if (onExpand != null) role = Role.Button
                    },
                horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                KitText(shown, face, Modifier.weight(1f), overflow = TextOverflow.Clip)
                if (onExpand != null) KitIcon(Icon.FULL_SCREEN, size = Kit.icon, color = Kit.colors.muted)
            }
        } else {
            SelectionContainer(
                Modifier
                    .weight(1f)
                    .padding(vertical = if (singleLine) 0.dp else reach),
            ) {
                KitText(code, face, overflow = TextOverflow.Clip)
            }
        }
        CopyButton(code)
    }
}

// MARK: Meter

/** The connection's quality, by the desktop viewer's measure. */
enum class Quality(val bars: Int, val word: String) {
    EXCELLENT(4, "Excellent"), GOOD(3, "Good"), FAIR(2, "Fair"), POOR(1, "Poor");

    companion object {
        /** The core's grade (`qualityLevel`): the path, then the delay the bar shows beside the word. */
        fun of(stats: SessionStats, troubled: Boolean): Quality =
            entries[minOf(uniffi.pace_client.qualityLevel(stats, troubled).toInt(), 3)]
    }
}

/** Four bars rising left to right, 4 to 16 tall, 2 wide, 2 apart. */
@Composable
fun Meter(quality: Quality) {
    val kit = Kit.colors
    val lit = when (quality) {
        Quality.EXCELLENT, Quality.GOOD -> kit.text
        Quality.FAIR -> kit.warning
        Quality.POOR -> kit.danger
    }
    Row(
        Modifier
            .height(16.dp)
            .semantics { contentDescription = "Connection ${quality.word}" },
        horizontalArrangement = Arrangement.spacedBy(Kit.s2),
        verticalAlignment = Alignment.Bottom,
    ) {
        for (i in 0 until 4) {
            Box(
                Modifier
                    .width(2.dp)
                    .height((4 * (i + 1)).dp)
                    .background(if (i < quality.bars) lit else kit.borderStrong),
            )
        }
    }
}

// MARK: QR Panel

/**
 * The code, ink on a white panel, with a quiet zone of four squares, in
 * both themes; each square a whole number of pixels.
 */
@Composable
fun QRPanel(text: String, width: Dp = 220.dp, name: String = "QR Code of the Join Code") {
    val code = remember(text) { qrModules(text) } ?: return
    val modules = code.width.toInt()
    val shape = Kit.continuous(Kit.radiusPanel)
    Canvas(
        Modifier
            .size(width)
            .background(Color(Tokens.Qr.panel), shape)
            .border(Kit.border1, Kit.colors.borderStrong, shape)
            .semantics { contentDescription = name },
    ) {
        val per = kotlin.math.floor(size.width / (modules + 8)).coerceAtLeast(1f)
        val start = kotlin.math.floor((size.width - per * modules) / 2)
        val ink = Color(Tokens.Qr.ink)
        for (y in 0 until modules) {
            for (x in 0 until modules) {
                if (code.dark[y * modules + x].toInt() != 0) {
                    drawRect(ink, Offset(start + x * per, start + y * per), Size(per, per))
                }
            }
        }
    }
}

// MARK: Notice and Banner

/** A notice: what a flow or a session did, with at most one action. */
data class NoticeWords(
    val text: String,
    val detail: String? = null,
    val action: String? = null,
    val lamp: LampKind? = null,
    val id: Long = System.nanoTime(),
    /** Still going ("Waking studio…"): the spinner in the mark's place. */
    val working: Boolean = false,
)

/** A notice of the core's lines: the first what happened, any second what to do. */
fun noticeOf(lines: List<String>, action: String? = null) =
    NoticeWords(lines.firstOrNull().orEmpty(), lines.getOrNull(1)?.ifEmpty { null }, action)

/**
 * Something floating that comes and goes with `value` (a notice): it
 * arrives from `from` and fades in place as it leaves, still showing what
 * it said (brand/README.md, "Motion").
 */
@Composable
fun <T : Any> Arriving(value: T?, from: Edge, modifier: Modifier = Modifier, content: @Composable (T) -> Unit) {
    val kept = remember { object { var value: T? = null } }
    if (value != null) kept.value = value
    AnimatedVisibility(value != null, modifier, enter = Kit.arrive(from), exit = Kit.leave()) {
        kept.value?.let { content(it) }
    }
}

/**
 * Something finished: at the top on a phone, a lamp, one line, at most one
 * more. How long it stays is the core's (`noticeMs`); `NoticeStack` holds
 * and puts it away. Its shape is every app's (brand/README.md, "Notice and
 * Banner"; tokens.json "notice"): the words after the padding (and the
 * mark's slot); the close mark's box centered on the first line, its icon
 * `padding.x` from the edge as the words are on the other side; one line
 * alone centered in the notice, several centered as a block; the action
 * `action-gap` under the words, in their column.
 */
@Composable
fun Notice(
    notice: NoticeWords,
    modifier: Modifier = Modifier,
    /** With no lamp, the quiet check (Copied, Removed); a session's notices carry no mark. */
    quietMark: Boolean = false,
    perform: (() -> Unit)? = null,
    /** Puts it away: drawn as its close mark, at the end of its first line. */
    dismiss: (() -> Unit)? = null,
    /**
     * Over a session's picture: it hugs its words, at most
     * `Tokens.Notice.width` wide, in less padding, to cover as little of
     * the picture as it can.
     */
    overPicture: Boolean = false,
) {
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusPanel)
    val marked = notice.working || notice.lamp != null || quietMark
    val action = if (notice.action != null && perform != null) notice.action else null
    val padX = (if (overPicture) Tokens.Notice.PicturePadding.x else Tokens.Notice.Padding.x).dp
    val padY = (if (overPicture) Tokens.Notice.PicturePadding.y else Tokens.Notice.Padding.y).dp
    val close = Tokens.Notice.close.dp
    val closeInset = padX - (close - Tokens.Notice.closeIcon.dp) / 2
    val afterWords = if (dismiss != null) Tokens.Notice.closeGap.dp + close + closeInset else padX
    val markSlot = if (marked) Kit.icon + Tokens.Notice.markGap.dp else 0.dp
    val firstLine = Type.label.lineHeight
    Layout(
        content = {
            Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Notice.markGap.dp)) {
                // Each mark in a slot the icon's width, on the first
                // line's middle, so every notice's words start in one column.
                if (marked) {
                    Box(Modifier.width(Kit.icon).height(with(LocalDensity.current) { firstLine.toDp() }), contentAlignment = Alignment.Center) {
                        when {
                            notice.working -> Spinner(12.dp, kit.muted)
                            notice.lamp != null -> Lamp(notice.lamp)
                            else -> KitIcon(Icon.CHECK, size = Kit.icon, color = kit.muted)
                        }
                    }
                }
                Column(verticalArrangement = Arrangement.spacedBy(Tokens.Notice.lineGap.dp)) {
                    Sentence(notice.text, Type.label.centeredLines(), color = kit.text)
                    if (notice.detail != null) Sentence(notice.detail, Type.small.centeredLines())
                }
            }
            if (dismiss != null) {
                Box(
                    Modifier
                        .size(close)
                        .clip(Kit.continuous(Kit.radiusControl))
                        .clickable(role = Role.Button, onClickLabel = "Dismiss", onClick = dismiss)
                        .semantics { contentDescription = "Dismiss" },
                    contentAlignment = Alignment.Center,
                ) {
                    KitIcon(Icon.CLOSE, size = Tokens.Notice.closeIcon.dp, color = kit.muted)
                }
            }
            if (action != null && perform != null) KitButton(action, perform)
        },
        modifier = modifier
            .then(if (kit.dark) Modifier else Modifier.shadow(8.dp, shape))
            // The popover's ground, as everything floating has.
            .background(if (kit.dark) kit.surfaceHover else kit.surface, shape)
            .border(Kit.border1, if (kit.dark) kit.borderStrong else kit.border, shape),
    ) { measurables, constraints ->
        val px = { d: androidx.compose.ui.unit.Dp -> d.roundToPx() }
        val room = minOf(constraints.maxWidth, px(Tokens.Notice.width.dp))
        val wordsRoom = maxOf(room - px(padX) - px(afterWords), px(40.dp))
        val words = measurables[0].measure(Constraints(maxWidth = wordsRoom))
        val closeMark = if (dismiss != null) measurables[1].measure(Constraints.fixed(px(close), px(close))) else null
        val button = if (action != null) measurables.last().measure(Constraints()) else null
        val wordsWidth = if (overPicture) minOf(maxOf(words.width, px(markSlot) + (button?.width ?: 0)), wordsRoom) else wordsRoom
        val row = if (closeMark != null) maxOf(words.height, px(close)) else words.height
        val actionY = px(padY) + row + px(Tokens.Notice.actionGap.dp)
        val height = if (button != null) actionY + button.height + px(padY) else px(padY) * 2 + row
        val width = px(padX) + wordsWidth + px(afterWords)
        val wordsTop = px(padY) + (row - words.height) / 2
        layout(width, height) {
            words.place(px(padX), wordsTop)
            closeMark?.place(width - px(closeInset) - px(close), wordsTop + (firstLine.roundToPx() - px(close)) / 2)
            button?.place(px(padX) + px(markSlot), actionY)
        }
    }
}

/** This style with each line's glyphs in the middle of its box, as every platform sets a notice's lines. */
private fun TextStyle.centeredLines() =
    copy(lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None))

/**
 * Stays until its cause is gone: on the soft tint of its color, what is
 * wrong, and one button that fixes it.
 */
@Composable
fun Banner(text: String, danger: Boolean = true, action: String? = null, perform: (() -> Unit)? = null) {
    KitBanner(if (danger) LampKind.FAILED else LampKind.WARNING, null, action, perform ?: {}) {
        SelectionContainer { Sentence(text, Type.small, color = Kit.colors.text) }
    }
}

/**
 * A banner's mark (brand/README.md, "Notice and Banner"): its lamp, or the
 * spinner while something runs, in a small well of its tone's soft color.
 * The tone shows here, so the banner itself stays on the surface.
 */
@Composable
fun ToneMark(lamp: LampKind?, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    val well = when (lamp) {
        LampKind.FAILED -> kit.dangerSoft
        LampKind.WARNING, null -> kit.warningSoft
        LampKind.LIVE -> kit.liveSoft
        else -> kit.sunken
    }
    Box(
        modifier
            .size(28.dp)
            .background(well, Kit.continuous(Kit.radiusControl)),
        contentAlignment = Alignment.Center,
    ) {
        if (lamp == null) Spinner(12.dp, kit.text) else Lamp(lamp)
    }
}

/**
 * A banner (brand/README.md, "Notice and Banner"): on the surface with its
 * border, the tone's mark, a title in Label type with what is wrong under
 * it in Small, and one button. Wide, the button stands at the right; on a
 * phone it goes under the words, which keep the width. `floating`: over a
 * terminal, a list or a picture, with the strong border and the float's
 * shadow.
 */
@Composable
fun KitBanner(
    lamp: LampKind?,
    title: String?,
    action: String?,
    perform: () -> Unit,
    modifier: Modifier = Modifier,
    floating: Boolean = false,
    button: (@Composable () -> Unit)? = null,
    /** Puts it away: the close mark at its right, named Dismiss. */
    dismiss: (() -> Unit)? = null,
    words: @Composable () -> Unit,
) {
    val kit = Kit.colors
    val wide = Kit.wide
    val shape = Kit.continuous(Kit.radiusPanel)
    // On a phone its one button goes under the words at their width.
    val press: (@Composable () -> Unit)? = button ?: action?.let { { KitButton(it, perform, fill = !wide) } }
    if (!wide) {
        // On a phone: the mark, the title and Dismiss on one line, then the
        // words and the button at the banner's whole width, so neither the
        // mark's column nor the close mark's narrows them.
        Column(
            modifier
                .fillMaxWidth()
                .then(if (floating && !kit.dark) Modifier.shadow(8.dp, shape) else Modifier)
                .background(kit.surface, shape)
                .border(Kit.border1, if (floating) kit.borderStrong else kit.border, shape)
                .padding(horizontal = Kit.s12, vertical = Kit.s12),
            verticalArrangement = Arrangement.spacedBy(Kit.s8),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(Kit.s12), verticalAlignment = Alignment.CenterVertically) {
                ToneMark(lamp)
                Box(Modifier.weight(1f)) { if (title != null) KitText(title, Type.label) }
                if (dismiss != null) IconButton(Icon.CLOSE, "Dismiss", dismiss, Modifier.offset(x = Kit.s8))
            }
            words()
            if (press != null) Box(Modifier.padding(top = Kit.s4)) { press() }
        }
        return
    }
    Row(
        modifier
            .fillMaxWidth()
            .then(if (floating && !kit.dark) Modifier.shadow(8.dp, shape) else Modifier)
            .background(kit.surface, shape)
            .border(Kit.border1, if (floating) kit.borderStrong else kit.border, shape)
            .padding(horizontal = Kit.s12, vertical = Kit.s12),
        horizontalArrangement = Arrangement.spacedBy(Kit.s12),
        verticalAlignment = if (wide) Alignment.CenterVertically else Alignment.Top,
    ) {
        ToneMark(lamp)
        Column(
            Modifier
                .weight(1f)
                .padding(top = 3.dp),
            verticalArrangement = Arrangement.spacedBy(Kit.s12),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(Kit.s2)) {
                if (title != null) KitText(title, Type.label)
                words()
            }
            if (!wide && press != null) press()
        }
        // Beside the words, as wide as its buttons need.
        if (wide && press != null) Box(Modifier.width(IntrinsicSize.Max)) { press() }
        if (dismiss != null) IconButton(Icon.CLOSE, "Dismiss", dismiss, Modifier.offset(x = Kit.s8))
    }
}

// MARK: Page Header & Section Heading

/**
 * Editorial top-level page header on the page canvas (brand/README.md, "Page Head"):
 * Display title on the left, optional trailing actions on the title's line, and an
 * optional muted subtitle beneath.
 */
@Composable
fun PageHeader(
    title: String,
    subtitle: String? = null,
    trailing: (@Composable RowScope.() -> Unit)? = null,
) {
    Column(
        Modifier
            .fillMaxWidth()
            .padding(bottom = Kit.s8),
        verticalArrangement = Arrangement.spacedBy(Kit.s4),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(Kit.s12),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // One line, a word never broken: at the largest text sizes it
            // shrinks to fit beside its buttons instead.
            BasicText(
                title,
                Modifier
                    .weight(1f)
                    .semantics { heading() },
                style = Type.display.copy(color = Kit.colors.text),
                maxLines = 1,
                autoSize = TextAutoSize.StepBased(minFontSize = 18.sp, maxFontSize = Type.display.fontSize),
            )
            if (trailing != null) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                    verticalAlignment = Alignment.CenterVertically,
                    content = trailing,
                )
            }
        }
        if (!subtitle.isNullOrEmpty()) {
            Sentence(subtitle, Type.body)
        }
    }
}

/** Section heading above a group of cards, with an optional quiet count beside it. */
@Composable
fun SectionHeading(title: String, count: Int? = null, modifier: Modifier = Modifier) {
    Row(
        modifier,
        horizontalArrangement = Arrangement.spacedBy(Kit.s8),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KitText(title, Type.heading, Modifier.semantics { heading() })
        if (count != null) {
            KitText(count.toString(), Type.status, color = Kit.colors.muted)
        }
    }
}

// MARK: Empty State

/** What will be here, one sentence, and the one button that puts something here, in a composed card. */
@Composable
fun EmptyState(
    title: String,
    text: String,
    modifier: Modifier = Modifier,
    glyph: Icon? = null,
    actions: (@Composable ColumnScope.() -> Unit)? = null,
) {
    Card(modifier) {
        Column(
            Modifier.padding(vertical = Kit.s4),
            verticalArrangement = Arrangement.spacedBy(Kit.s12),
        ) {
            if (glyph != null) {
                DeviceGlyph(glyph)
            }
            // A readable measure on a wide window: never one long line.
            Column(Modifier.widthIn(max = 560.dp), verticalArrangement = Arrangement.spacedBy(Kit.s8)) {
                KitText(title, Type.heading)
                Sentence(text, Type.small)
            }
            if (actions != null) {
                Column(Modifier.padding(top = Kit.s4), verticalArrangement = Arrangement.spacedBy(Kit.s8), content = actions)
            }
        }
    }
}

/**
 * The Loading state: nothing for the first second, then the 12 spinner and
 * what it is doing, where the first row would be.
 */
@Composable
fun Loading(text: String, modifier: Modifier = Modifier) {
    var showing by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(1000)
        showing = true
    }
    if (showing) {
        Row(modifier, horizontalArrangement = Arrangement.spacedBy(Kit.s8), verticalAlignment = Alignment.CenterVertically) {
            Spinner(12.dp)
            KitText(text, Type.small, color = Kit.colors.muted)
        }
    }
}

// MARK: Steps

/** Takes at most [height] in its row, centered, what it holds reaching past it as it needs (a Quiet button on a title's line). */
private fun Modifier.overflowHeight(height: Dp): Modifier = layout { measurable, constraints ->
    val placeable = measurable.measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
    val h = minOf(placeable.height, height.roundToPx())
    layout(placeable.width, h) { placeable.placeRelative(0, (h - placeable.height) / 2) }
}

/**
 * A numbered step (brand/README.md, "Steps"), the same anatomy on every
 * platform: a 24 mark (the current step's number on the surface with the
 * strong border, a later one's faint inside the border, a finished one's
 * green lamp), its title in Heading type centered on the mark's line with
 * [trailing] at that line's right (Edit Name, Change), and the current
 * step's content in the title's column under it.
 */
@Composable
fun Step(
    number: Int,
    title: String,
    state: StepState,
    /** On the title's line once the step is reached: the way to open it again (Edit Name, Change). */
    trailing: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val kit = Kit.colors
    val mark = 24.dp
    // A way back on its line is taller than the line: two finished steps
    // with one each keep 8 between their buttons.
    Row(
        Modifier.padding(vertical = if (trailing != null) Kit.s4 else 0.dp),
        horizontalArrangement = Arrangement.spacedBy(Kit.s12),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            Modifier
                .size(mark)
                .background(if (state == StepState.CURRENT) kit.surface else Color.Transparent, CircleShape)
                .border(
                    Kit.border1,
                    when (state) {
                        StepState.CURRENT -> kit.borderStrong
                        StepState.LATER -> kit.border
                        StepState.DONE -> Color.Transparent
                    },
                    CircleShape,
                ),
            contentAlignment = Alignment.Center,
        ) {
            if (state == StepState.DONE) {
                Lamp(LampKind.LIVE)
            } else {
                KitText("$number", Type.codeMedium, color = if (state == StepState.CURRENT) kit.text else kit.faint)
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Kit.s12)) {
            // The title's line is the mark's height, the title centered on
            // it; the way back reaches past it as a Quiet button's fill does.
            Row(
                Modifier.fillMaxWidth().heightIn(min = mark),
                horizontalArrangement = Arrangement.spacedBy(Kit.s8),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                KitText(
                    title, Type.heading, Modifier.weight(1f),
                    color = when (state) {
                        StepState.LATER -> kit.faint
                        StepState.DONE -> kit.muted
                        StepState.CURRENT -> kit.text
                    },
                )
                if (state != StepState.LATER && trailing != null) Box(Modifier.overflowHeight(mark)) { trailing() }
            }
            if (state == StepState.CURRENT) content()
        }
    }
}

// MARK: The Logo

/** The logo (brand/logo/lockup.svg): drawn from its file, never typed in a font. */
@Composable
fun Logo(height: Dp = 28.dp) {
    Image(
        painterResource(R.drawable.logo), contentDescription = "Pace Remote",
        modifier = Modifier.height(height),
    )
}

/** The wordmark (brand/logo/wordmark.svg) in the text color, for the sidebar and for About, where the app's icon is already the tile. */
@Composable
fun Wordmark(height: Dp = 24.dp) {
    Image(
        painterResource(R.drawable.wordmark), contentDescription = "Pace Remote",
        modifier = Modifier.height(height), colorFilter = ColorFilter.tint(Kit.colors.text),
    )
}

/** A thin line across: the kit's divider. */
@Composable
fun Divider(modifier: Modifier = Modifier) {
    Box(
        modifier
            .fillMaxWidth()
            .height(Kit.border1)
            .background(Kit.colors.border),
    )
}

/** A box that fills its place and centers what is in it. */
@Composable
fun Centered(modifier: Modifier = Modifier, content: @Composable BoxScope.() -> Unit) {
    Box(modifier, contentAlignment = Alignment.Center, content = content)
}

// MARK: Lists That Make Room

/**
 * How a list of rows or cards changed (brand/README.md, "Motion"): which
 * keys are new to it, and when its set or order last changed, so its rows
 * slide to their new places then and only then (not when the window is
 * resized). A list seen for the first time has nothing new.
 */
class ListMotion {
    internal var keys: List<Any>? = null
    internal var changedAt = 0L
    internal var grid: LayoutCoordinates? = null

    /** The keys new since the last composition; remembers these. */
    internal fun take(now: List<Any>): Set<Any> {
        val last = keys
        val new = if (last == null) emptySet() else now.filter { it !in last }.toSet()
        if (last != null && last != now) changedAt = System.nanoTime()
        keys = now
        return new
    }

    internal fun moving(): Boolean = System.nanoTime() - changedAt < (Kit.motionMove + 200) * 1_000_000L
}

/** Where the list's rows are measured from: put on the list itself. */
fun Modifier.listFrame(list: ListMotion): Modifier = onPlaced { list.grid = it }

/**
 * A row or card of `list`: a `new` one fades in at its place, and one whose
 * place changed because the list did slides there from where it was.
 */
@Composable
fun Modifier.inList(list: ListMotion, new: Boolean): Modifier {
    val reduced = Kit.reducedMotion(LocalContext.current)
    val scope = rememberCoroutineScope()
    val shift = remember { Animatable(Offset.Zero, Offset.VectorConverter) }
    val shown = remember { Animatable(if (new && !reduced) 0f else 1f) }
    LaunchedEffect(Unit) { if (shown.value < 1f) shown.animateTo(1f, Kit.motion(MotionKind.ENTER, reduced)) }
    val last = remember { object { var at: Offset? = null } }
    return this
        .onPlaced { coords ->
            val grid = list.grid?.takeIf { it.isAttached } ?: return@onPlaced
            val at = grid.localPositionOf(coords, Offset.Zero)
            val was = last.at
            last.at = at
            if (was != null && was != at && !reduced && list.moving()) {
                scope.launch {
                    shift.snapTo(shift.value + (was - at))
                    shift.animateTo(Offset.Zero, Kit.motion(MotionKind.MOVE, false))
                }
            }
        }
        .graphicsLayer {
            translationX = shift.value.x
            translationY = shift.value.y
            alpha = shown.value
        }
}

/**
 * A role's badge (brand/README.md, "Role Badge"): its icon and its name,
 * for the roles that differ from most; nothing for Standard.
 */
@Composable
fun RoleBadge(role: uniffi.pace_client.FleetRole) {
    val words = uniffi.pace_client.roleWords(role)
    if (!words.badge) return
    val kit = Kit.colors
    val shape = Kit.continuous(Kit.radiusKey)
    Row(
        Modifier
            .background(kit.sunken, shape)
            .border(Kit.border1, kit.border, shape)
            .padding(horizontal = Kit.s4 + Kit.s2, vertical = 1.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(Kit.s4),
    ) {
        KitIcon(if (role == uniffi.pace_client.FleetRole.ADMIN) Icon.KEY else Icon.INBOUND, size = Kit.s12)
        KitText(words.label, Type.small, maxLines = 1)
    }
}

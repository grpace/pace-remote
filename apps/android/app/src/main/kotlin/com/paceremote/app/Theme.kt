package com.paceremote.app

import com.paceremote.app.Tokens.TypeScale as T
import android.content.Context
import android.content.res.Configuration
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.IndicationNodeFactory
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.node.CompositionLocalConsumerModifierNode
import androidx.compose.ui.node.DelegatableNode
import androidx.compose.ui.node.DrawModifierNode
import androidx.compose.ui.node.currentValueOf
import androidx.compose.ui.node.invalidateDraw
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

// The brand kit's tokens (brand/tokens.json, brand/README.md) for the app:
// the one place colors, type, sizes and timings come from. A screen never
// names a hex value, a size or a font; it names a role here.

/** The theme's roles (tokens.json, "theme" and "accent": Ink). */
data class KitColors(
    val dark: Boolean,
    /** The window's ground (a tablet's sidebar and title row). */
    val ground: Color,
    /** A row on the ground while pressed. */
    val groundHover: Color,
    /** What is set into the ground: the search field, a computer with no picture. Its words are never the faint text. */
    val groundQuiet: Color,
    /** The page. */
    val background: Color,
    val surface: Color,
    val sunken: Color,
    val surfaceHover: Color,
    val border: Color,
    val borderStrong: Color,
    val text: Color,
    val muted: Color,
    val faint: Color,
    val live: Color,
    val liveText: Color,
    val liveSoft: Color,
    val warning: Color,
    val warningText: Color,
    val warningSoft: Color,
    val danger: Color,
    val dangerText: Color,
    val dangerSoft: Color,
    val dangerHover: Color,
    val onDanger: Color,
    val rowHover: Color,
    val backdrop: Color,
    val accent: Color,
    val accentHover: Color,
    val onAccent: Color,
    val accentSoft: Color,
    val accentText: Color,
    /** A Quiet button's fill at rest under a finger, so it reads as a button and not as text. */
    val quiet: Color,
    /** A Quiet button's fill while pressed. */
    val quietPressed: Color,
    /** The 1-point line inside a picture's edge. */
    val pictureEdge: Color,
) {
    /** The lamp of something idle: the faint text's step, 3:1 on a surface. */
    val idle get() = faint

    /** The panel behind the Session Bar: the surface, opaque. */
    val bar get() = surface

    /** A field's placeholder: the faint step, as on every platform, so it never reads as a value. */
    val placeholder get() = faint
}

val LightKit = KitColors(
    dark = false,
    ground = Color(Tokens.Theme.Light.ground),
    groundHover = Color(Tokens.Theme.Light.groundHover),
    groundQuiet = Color(Tokens.Theme.Light.groundQuiet),
    background = Color(Tokens.Theme.Light.background),
    surface = Color(Tokens.Theme.Light.surface),
    sunken = Color(Tokens.Theme.Light.surfaceSunken),
    surfaceHover = Color(Tokens.Theme.Light.surfaceHover),
    border = Color(Tokens.Theme.Light.border),
    borderStrong = Color(Tokens.Theme.Light.borderStrong),
    text = Color(Tokens.Theme.Light.text),
    muted = Color(Tokens.Theme.Light.textMuted),
    faint = Color(Tokens.Theme.Light.textFaint),
    live = Color(Tokens.Theme.Light.live),
    liveText = Color(Tokens.Theme.Light.liveText),
    liveSoft = Color(Tokens.Theme.Light.liveSoft),
    warning = Color(Tokens.Theme.Light.warning),
    warningText = Color(Tokens.Theme.Light.warningText),
    warningSoft = Color(Tokens.Theme.Light.warningSoft),
    danger = Color(Tokens.Theme.Light.danger),
    dangerText = Color(Tokens.Theme.Light.dangerText),
    dangerSoft = Color(Tokens.Theme.Light.dangerSoft),
    dangerHover = Color(Tokens.Theme.Light.dangerHover),
    onDanger = Color(Tokens.Theme.Light.onDanger),
    rowHover = Color(Tokens.Theme.Light.rowHover),
    backdrop = Color(Tokens.Theme.Light.Backdrop.color).copy(alpha = Tokens.Theme.Light.Backdrop.alpha),
    accent = Color(Tokens.Accent.Ink.Light.accent),
    accentHover = Color(Tokens.Accent.Ink.Light.accentHover),
    onAccent = Color(Tokens.Accent.Ink.Light.onAccent),
    accentSoft = Color(Tokens.Accent.Ink.Light.accentSoft),
    accentText = Color(Tokens.Accent.Ink.Light.accentText),
    quiet = Color(Tokens.Theme.Light.quiet),
    quietPressed = Color(Tokens.Theme.Light.quietPress),
    pictureEdge = Color(Tokens.Theme.Light.PictureEdge.color).copy(alpha = Tokens.Theme.Light.PictureEdge.alpha),
)

val DarkKit = KitColors(
    dark = true,
    ground = Color(Tokens.Theme.Dark.ground),
    groundHover = Color(Tokens.Theme.Dark.groundHover),
    groundQuiet = Color(Tokens.Theme.Dark.groundQuiet),
    background = Color(Tokens.Theme.Dark.background),
    surface = Color(Tokens.Theme.Dark.surface),
    sunken = Color(Tokens.Theme.Dark.surfaceSunken),
    surfaceHover = Color(Tokens.Theme.Dark.surfaceHover),
    border = Color(Tokens.Theme.Dark.border),
    borderStrong = Color(Tokens.Theme.Dark.borderStrong),
    text = Color(Tokens.Theme.Dark.text),
    muted = Color(Tokens.Theme.Dark.textMuted),
    faint = Color(Tokens.Theme.Dark.textFaint),
    live = Color(Tokens.Theme.Dark.live),
    liveText = Color(Tokens.Theme.Dark.liveText),
    liveSoft = Color(Tokens.Theme.Dark.liveSoft),
    warning = Color(Tokens.Theme.Dark.warning),
    warningText = Color(Tokens.Theme.Dark.warningText),
    warningSoft = Color(Tokens.Theme.Dark.warningSoft),
    danger = Color(Tokens.Theme.Dark.danger),
    dangerText = Color(Tokens.Theme.Dark.dangerText),
    dangerSoft = Color(Tokens.Theme.Dark.dangerSoft),
    dangerHover = Color(Tokens.Theme.Dark.dangerHover),
    onDanger = Color(Tokens.Theme.Dark.onDanger),
    rowHover = Color(Tokens.Theme.Dark.rowHover),
    backdrop = Color(Tokens.Theme.Dark.Backdrop.color).copy(alpha = Tokens.Theme.Dark.Backdrop.alpha),
    accent = Color(Tokens.Accent.Ink.Dark.accent),
    accentHover = Color(Tokens.Accent.Ink.Dark.accentHover),
    onAccent = Color(Tokens.Accent.Ink.Dark.onAccent),
    accentSoft = Color(Tokens.Accent.Ink.Dark.accentSoft),
    accentText = Color(Tokens.Accent.Ink.Dark.accentText),
    quiet = Color(Tokens.Theme.Dark.quiet),
    quietPressed = Color(Tokens.Theme.Dark.quietPress),
    pictureEdge = Color(Tokens.Theme.Dark.PictureEdge.color).copy(alpha = Tokens.Theme.Dark.PictureEdge.alpha),
)

val LocalKit = staticCompositionLocalOf { LightKit }

/** The coast's grays in one theme (tokens.json, "coast"), by what a shape is. */
fun coastColor(fill: uniffi.pace_client.CoastFill, dark: Boolean): Color = Color(
    if (dark) {
        when (fill) {
            uniffi.pace_client.CoastFill.SKY -> Tokens.Coast.Dark.sky
            uniffi.pace_client.CoastFill.SUN -> Tokens.Coast.Dark.sun
            uniffi.pace_client.CoastFill.FAR -> Tokens.Coast.Dark.far
            uniffi.pace_client.CoastFill.MIDDLE -> Tokens.Coast.Dark.middle
            uniffi.pace_client.CoastFill.SEA -> Tokens.Coast.Dark.sea
            uniffi.pace_client.CoastFill.GLINT -> Tokens.Coast.Dark.glint
            uniffi.pace_client.CoastFill.HEADLAND -> Tokens.Coast.Dark.headland
            uniffi.pace_client.CoastFill.NEAR -> Tokens.Coast.Dark.near
        }
    } else {
        when (fill) {
            uniffi.pace_client.CoastFill.SKY -> Tokens.Coast.Light.sky
            uniffi.pace_client.CoastFill.SUN -> Tokens.Coast.Light.sun
            uniffi.pace_client.CoastFill.FAR -> Tokens.Coast.Light.far
            uniffi.pace_client.CoastFill.MIDDLE -> Tokens.Coast.Light.middle
            uniffi.pace_client.CoastFill.SEA -> Tokens.Coast.Light.sea
            uniffi.pace_client.CoastFill.GLINT -> Tokens.Coast.Light.glint
            uniffi.pace_client.CoastFill.HEADLAND -> Tokens.Coast.Light.headland
            uniffi.pace_client.CoastFill.NEAR -> Tokens.Coast.Light.near
        }
    },
)

/** The faces the type styles are set in (brand/fonts/static). */
object Face {
    val sans = FontFamily(
        Font(R.font.host_grotesk_regular, FontWeight.Normal),
        Font(R.font.host_grotesk_medium, FontWeight.Medium),
        Font(R.font.host_grotesk_semi_bold, FontWeight.SemiBold),
    )
    val mono = FontFamily(
        Font(R.font.martian_mono_narrow_regular, FontWeight.Normal),
        Font(R.font.martian_mono_narrow_medium, FontWeight.Medium),
    )

    /** The narrow cut (width 75), for a key's fingerprint compared whole. */
    val monoLong = FontFamily(Font(R.font.martian_mono_condensed_regular, FontWeight.Normal))
}

/** The kit's type scale (tokens.json, "type"), in scaled pixels. */
object Type {
    private fun sans(size: Float, line: Float, weight: FontWeight, tracking: Float = 0f) = TextStyle(
        fontFamily = Face.sans, fontSize = size.sp, lineHeight = line.sp, fontWeight = weight,
        letterSpacing = tracking.sp,
    )

    private fun mono(size: Float, line: Float, weight: FontWeight, tracking: Float = 0f) = TextStyle(
        fontFamily = Face.mono, fontSize = size.sp, lineHeight = line.sp, fontWeight = weight,
        letterSpacing = tracking.sp,
    )

    /** The lead card's name on a phone. */
    val lead = sans(T.LeadPhone.size, T.LeadPhone.line, FontWeight.SemiBold, T.LeadPhone.tracking)

    /** The same beside its picture, on a window with the room. */
    val leadWide = sans(T.Lead.size, T.Lead.line, FontWeight.SemiBold, T.Lead.tracking)

    /** A page's title, a step larger on a phone and a tablet. */
    val display = sans(T.DisplayPhone.size, T.DisplayPhone.line, FontWeight.SemiBold, T.DisplayPhone.tracking)
    val title = sans(T.Title.size, T.Title.line, FontWeight.SemiBold, T.Title.tracking)
    val heading = sans(T.Heading.size, T.Heading.line, FontWeight.SemiBold)
    val body = sans(T.Body.size, T.Body.line, FontWeight.Normal)
    val label = sans(T.Label.size, T.Label.line, FontWeight.Medium)

    /** What is said beside a name in a row, in its size. */
    val labelRegular = sans(T.Label.size, T.Label.line, FontWeight.Normal)

    /** A name in a row (the sidebar, the Fleet table) and a button's label: Label's size, a step heavier. */
    val name = sans(T.Label.size, T.Label.line, FontWeight.SemiBold)

    /** The strip's computer, and the lead card's main button: Body's size in Heading's weight. */
    val strong = sans(T.Body.size, T.Body.line, FontWeight.SemiBold)
    val small = sans(T.Small.size, T.Small.line, FontWeight.Normal)
    val status = sans(T.Status.size, T.Status.line, FontWeight.Medium)

    /** A sidebar's status and headings. */
    val caption = sans(T.Caption.size, T.Caption.line, FontWeight.Medium)

    /** A place's name in the dock. */
    val dock = sans(T.Dock.size, T.Dock.line, FontWeight.Medium)
    val code = mono(T.Code.size, T.Code.line, FontWeight.Normal)
    val codeMedium = mono(T.Code.size, T.Code.line, FontWeight.Medium)

    /** A key's name on a key cap under a finger: Label's size. */
    val keyCap = sans(T.Label.size, T.Label.line, FontWeight.Medium)

    /** A key's fingerprint, compared whole (tokens.json "fingerprint"). */
    val fingerprint = TextStyle(
        fontFamily = Face.monoLong, fontSize = T.Fingerprint.size.sp, lineHeight = T.Fingerprint.line.sp,
        fontWeight = FontWeight.Normal,
    )

    /** The join code, large enough to read across a desk (tokens.json "pairing-code"). */
    val joinCode = mono(T.PairingCode.size, T.PairingCode.line, FontWeight.Medium, T.PairingCode.tracking)
}

/** Space, corners and sizes (tokens.json "space", "radius", "size", "density.touch"). */
object Kit {
    val colors: KitColors
        @Composable @ReadOnlyComposable get() = LocalKit.current

    /** The ground around a computer's picture, in either theme: graphite 950, like a monitor's bezel (brand/tokens.json, "picture"). */
    val pictureGround = Color(Tokens.Picture.ground)

    val s2 = Tokens.Space.s0_5.dp
    val s4 = Tokens.Space.s1.dp
    val s8 = Tokens.Space.s2.dp
    val s12 = Tokens.Space.s3.dp
    val s16 = Tokens.Space.s4.dp
    val s20 = Tokens.Space.s5.dp
    val s24 = Tokens.Space.s6.dp
    val s32 = Tokens.Space.s8.dp
    val s56 = Tokens.Space.s14.dp

    val radiusKey = Tokens.Radius.key.dp
    val radiusControl = Tokens.Radius.control.dp

    /** A sidebar's computer row. */
    val radiusRow = Tokens.Radius.row.dp

    /** What floats or sits in a page and is no card: a menu, a notice, a banner, a code block. */
    val radiusPanel = Tokens.Radius.panel.dp

    /** The page's sheet on the window's ground. */
    val radiusPage = Tokens.Radius.page.dp
    val radiusBar = Tokens.Radius.bar.dp
    val radiusCard = Tokens.Radius.card.dp
    val radiusLead = Tokens.Radius.lead.dp
    val radiusSheet = Tokens.Radius.sheet.dp
    val radiusDock = Tokens.Radius.dock.dp

    /** A control under a finger: every button on a touch screen, one height. */
    val control = Tokens.Density.Touch.control.dp

    /** The least height of a choice row (brand/README.md, "Button Groups and Choice Rows"): a label with its description under it, one tappable surface. */
    val choiceRowMin = Tokens.Size.choiceRowMin.dp

    /** The narrowest a button stands alone or beside others, so a short label ("Done", "Copy") is never stubby. */
    val buttonMin = Tokens.Size.buttonMin.dp

    /** The small button inside a field or a code block. */
    val controlInline = Tokens.Size.controlInline.dp
    val cardPadding = Tokens.Density.Touch.cardPadding.dp
    val lamp = Tokens.Size.lamp.dp
    val icon = Tokens.Size.icon.dp

    /** An icon in a 44 button under a finger: the kit's 16 in 32, grown with it. */
    val iconTouch = Tokens.Size.iconTouch.dp
    val glyph = Tokens.Size.glyph.dp

    /** An icon of the sidebar, a card's button or a menu's head. */
    val iconPlace = Tokens.Size.iconPlace.dp

    /** A Session Bar button's corner, concentric with the bar's. */
    val radiusBarButton = concentric(Tokens.Radius.bar.dp, Tokens.Bar.padding.dp)

    /** A picture's corner in a sidebar's or a table's row. */
    val radiusThumb = concentric(Tokens.Radius.row.dp, Tokens.Sidebar.computerInset.dp)

    /** A chip's pill (the lock chip), inside a finger's target. */
    val chip = Tokens.Size.chip.dp
    val border1 = Tokens.Size.border.dp
    val pageMax = Tokens.Size.pageMax.dp

    /** Home's and the Fleet page's. */
    val pageWide = Tokens.Size.pageWide.dp
    val dialog = Tokens.Size.dialog.dp

    /** How far a finger swipes a notice toward its edge to put it away. */
    val noticeSwipe = Tokens.Notice.swipe.dp

    /** A dialog that holds a code or a list. */
    val dialogWide = Tokens.Size.dialogWide.dp

    /** A menu, unless a row needs more. */
    val menu = Tokens.Size.menu.dp

    /** Disabled controls (brand/README.md, "Button"). */
    const val disabledAlpha = Tokens.Opacity.disabled

    /**
     * Motion (tokens.json "motion", brand/README.md "Motion"): a state, a
     * move, an arrival and a leaving, in milliseconds; how far a floating
     * thing travels as it arrives and a press sinks, in dp. The app's one
     * helper for movement: no composable writes a duration or a curve of
     * its own. `scripts/check-docs.py` holds these to tokens.json.
     */
    const val motionState = Tokens.Motion.Duration.state
    const val motionMove = Tokens.Motion.Duration.`move`
    const val motionEnter = Tokens.Motion.Duration.enter
    const val motionLeave = Tokens.Motion.Duration.leave

    /** With the system's animations off, movement is a fade this long. */
    const val motionReduced = Tokens.Motion.Duration.reduced
    const val motionRise = Tokens.Motion.Enter.rise
    const val motionSink = Tokens.Motion.Press.sink
    const val spinnerTurn = Tokens.Motion.Spinner.turn
    const val spinnerReduced = Tokens.Motion.Spinner.reduced
    const val copiedFor = Tokens.Motion.copied

    /** The kit's one curve, and the same for a view's animator. */
    private val curve = Tokens.Motion.easing
    val easing = CubicBezierEasing(curve[0], curve[1], curve[2], curve[3])
    val interpolator = android.view.animation.PathInterpolator(curve[0], curve[1], curve[2], curve[3])

    /** Whether the person turned the system's animations off. */
    fun reducedMotion(context: Context): Boolean =
        android.provider.Settings.Global.getFloat(context.contentResolver, android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f

    /** How long a change of `kind` takes: the fade alone with animations off. */
    fun motionMs(kind: MotionKind, reduced: Boolean): Int = if (reduced) {
        motionReduced
    } else {
        when (kind) {
            MotionKind.STATE -> motionState
            MotionKind.MOVE -> motionMove
            MotionKind.ENTER -> motionEnter
            MotionKind.LEAVE -> motionLeave
        }
    }

    /** A change of `kind` on the kit's curve. */
    fun <T> motion(kind: MotionKind, reduced: Boolean): FiniteAnimationSpec<T> =
        tween(motionMs(kind, reduced), easing = easing)

    /** A change of `kind` on the kit's curve, with the system's setting read here. */
    @Composable
    fun <T> motion(kind: MotionKind): FiniteAnimationSpec<T> = motion(kind, reducedMotion(LocalContext.current))

    /**
     * Something floating arriving from `from`, the way it opens: it fades in
     * while traveling its last 4 dp (none with animations off). A notice on
     * a phone comes down from the top, a panel up from the pill below it.
     */
    @Composable
    fun arrive(from: Edge): EnterTransition {
        val reduced = reducedMotion(LocalContext.current)
        val rise = with(LocalDensity.current) { motionRise.dp.roundToPx() }
        val fade = fadeIn(motion(MotionKind.ENTER, reduced))
        if (reduced) return fade
        val sign = if (from == Edge.TOP) -1 else 1
        return fade + slideInVertically(motion(MotionKind.ENTER, reduced)) { sign * rise }
    }

    /** Something floating leaving: a fade in place. */
    @Composable
    fun leave(): ExitTransition = fadeOut(motion(MotionKind.LEAVE))

    /**
     * A press, 0 to 1: at once when `source` is pressed, easing back in a
     * state's time when let go. Its color steps by it, and on a touch screen
     * it sinks (`Modifier.sink`).
     */
    @Composable
    fun press(source: InteractionSource): Float {
        val pressed by source.collectIsPressedAsState()
        return press(pressed)
    }

    /** The same for a control that knows when it is `down` itself (a key of the key row). */
    @Composable
    fun press(down: Boolean): Float {
        val reduced = reducedMotion(LocalContext.current)
        val at = remember { Animatable(0f) }
        LaunchedEffect(down) {
            if (down) at.snapTo(1f) else at.animateTo(0f, motion(MotionKind.STATE, reduced))
        }
        return at.value
    }

    /** The height of these lines of text, one under another, at the text size now. */
    @Composable
    fun lines(vararg styles: TextStyle): Dp = with(LocalDensity.current) { styles.fold(0.dp) { sum, style -> sum + style.lineHeight.toDp() } }

    /** One turn of the spinner, in milliseconds. */
    fun spinnerMs(reduced: Boolean): Int = if (reduced) spinnerReduced else spinnerTurn

    /** A corner `inset` inside a `parent` corner, so both turn about one center. */
    fun concentric(parent: Dp, inset: Dp): Dp = maxOf(parent - inset, radiusKey)

    /** The kit's corner: continuous from 8 up, a circle under it. */
    fun continuous(radius: Dp): Shape =
        if (radius.value < Curve.FROM) RoundedCornerShape(radius) else ContinuousShape(radius, radius, radius, radius)

    /** Each corner its own, by where it is on the screen: top left, top right, bottom right, bottom left. */
    fun continuous(topLeft: Dp, topRight: Dp, bottomRight: Dp, bottomLeft: Dp): Shape =
        ContinuousShape(topLeft, topRight, bottomRight, bottomLeft)

    /** The display's corners, from a window's insets (`rememberScreenCorners` follows them). */
    fun screenCorner(insets: android.view.WindowInsets?, density: Float): ScreenCorners = readScreenCorners(insets, density)

    /** A window wide enough for a tablet's margins, whatever device it is on. */
    val wide: Boolean
        @Composable @ReadOnlyComposable get() = LocalConfiguration.current.screenWidthDp >= 600

    /** A page's side margin. */
    val pageSide: Dp
        @Composable @ReadOnlyComposable get() = if (wide) Tokens.Layout.PageTablet.sides.dp else Tokens.Layout.PagePhone.sides.dp

    /** A page's margins (brand/README.md, "Spacing"). */
    val page: PaddingValues
        @Composable @ReadOnlyComposable get() =
            if (wide) {
                Tokens.Layout.PageTablet.let { PaddingValues(start = it.sides.dp, end = it.sides.dp, top = it.top.dp, bottom = it.bottom.dp) }
            } else {
                Tokens.Layout.PagePhone.let { PaddingValues(start = it.sides.dp, end = it.sides.dp, top = it.top.dp, bottom = it.bottom.dp) }
            }

    /** The color of the light theme's shadow under what floats, at its own strength (the system's is darker). */
    val floatShadow = Color(Tokens.Theme.Light.Shadow.color).copy(alpha = 0.5f)

    /**
     * The dock's own distance from the screen's foot, where the system's bar
     * takes `bar` of it: over a gesture bar as high as the kit has it, and
     * clear of the three buttons.
     */
    fun dockFoot(bar: Dp): Dp {
        val lift = (Tokens.Layout.dockClearance - Tokens.Dock.height).dp
        return if (bar <= lift) lift else bar + s8
    }
}

/** The kinds of change: a state, a move, an arrival, a leaving. */
enum class MotionKind { STATE, MOVE, ENTER, LEAVE }

/** Where something floating comes from as it arrives. */
enum class Edge { TOP, BOTTOM }

/**
 * A pressed control sinks by `press` (0 to 1): its longer side comes in
 * [Kit.motionSink] at each end. Nothing moves with animations off.
 */
@Composable
fun Modifier.sink(press: Float): Modifier {
    if (Kit.reducedMotion(LocalContext.current)) return this
    return graphicsLayer {
        val longest = maxOf(size.width, size.height)
        if (press > 0f && longest > 0f) {
            val s = 1f - press * 2f * Kit.motionSink.dp.toPx() / longest
            scaleX = s
            scaleY = s
        }
    }
}

object KitPress : IndicationNodeFactory {
    override fun create(interactionSource: InteractionSource): DelegatableNode = KitPressNode(interactionSource)
    override fun hashCode() = -1
    override fun equals(other: Any?) = other === this
}

/**
 * The kit's press for anything clickable that draws no press of its own
 * (brand/README.md, "Motion"): the row-hover fill and the sink at once,
 * easing back in a state's time when let go.
 */
private class KitPressNode(private val source: InteractionSource) :
    Modifier.Node(), DrawModifierNode, CompositionLocalConsumerModifierNode {
    private var pressed = 0
    private val at = Animatable(0f)

    override fun onAttach() {
        coroutineScope.launch {
            source.interactions.collect { interaction ->
                when (interaction) {
                    is PressInteraction.Press -> pressed++
                    is PressInteraction.Release, is PressInteraction.Cancel -> pressed = (pressed - 1).coerceAtLeast(0)
                }
                val reduced = Kit.reducedMotion(currentValueOf(LocalContext))
                if (pressed > 0) {
                    at.snapTo(1f)
                    invalidateDraw()
                } else {
                    launch {
                        at.animateTo(0f, Kit.motion(MotionKind.STATE, reduced)) { invalidateDraw() }
                    }
                }
            }
        }
    }

    override fun ContentDrawScope.draw() {
        val press = at.value
        if (press <= 0f) return drawContent()
        val reduced = Kit.reducedMotion(currentValueOf(LocalContext))
        val longest = maxOf(size.width, size.height)
        val s = if (reduced || longest <= 0f) 1f else 1f - press * 2f * Kit.motionSink.dp.toPx() / longest
        scale(s, s) {
            drawRect(currentValueOf(LocalKit).rowHover.copy(alpha = currentValueOf(LocalKit).rowHover.alpha * press))
            this@draw.drawContent()
        }
    }
}

/**
 * The window has the sidebar beside its pages: a tablet or an open
 * foldable at a regular width. Off, it is a phone's, with the dock.
 */
val LocalFramed = staticCompositionLocalOf { false }

/** What the app calls the device it runs on, in text that names it. */
object ThisDevice {
    /** "phone" or "tablet", in a sentence. */
    var word = "phone"
        private set

    /** "Phone" or "Tablet", in a title. */
    val title get() = word.replaceFirstChar { it.uppercase() }

    /** Its name as the person set it (Settings, About), for a fleet's list. */
    var name = "Android"
        private set

    val tablet get() = word == "tablet"

    fun read(context: Context) {
        val config = context.resources.configuration
        // A tablet by its smallest side, as Android's own layouts decide.
        word = if (config.smallestScreenWidthDp >= 600) "tablet" else "phone"
        name = android.provider.Settings.Global.getString(context.contentResolver, "device_name")
            ?: android.os.Build.MODEL ?: "Android"
    }
}

/**
 * What a person can change (brand/README.md, "Appearance"), remembered on
 * this device. There is no density on touch: a finger needs 44.
 */
object Appearance {
    enum class Theme(val shown: String) { SYSTEM("System"), LIGHT("Light"), DARK("Dark") }

    /** The kit's scale: 0.9, 1, 1.1, 1.2; System follows Android's font size. */
    enum class TextSize(val shown: String, val scale: Float?) {
        SYSTEM("System", null), SMALL("Small", Tokens.TextScale.small), STANDARD("Default", Tokens.TextScale.default),
        LARGE("Large", Tokens.TextScale.large), LARGER("Larger", Tokens.TextScale.larger),
    }

    var theme by mutableStateOf(Theme.SYSTEM)
        private set
    var textSize by mutableStateOf(TextSize.SYSTEM)
        private set

    fun load(context: Context) {
        val prefs = Prefs.of(context)
        theme = Theme.entries.firstOrNull { it.name == prefs.getString("appearance.theme", "") } ?: Theme.SYSTEM
        textSize = TextSize.entries.firstOrNull { it.name == prefs.getString("appearance.textSize", "") }
            ?: TextSize.SYSTEM
    }

    fun set(context: Context, theme: Theme) {
        this.theme = theme
        Prefs.of(context).edit().putString("appearance.theme", theme.name).apply()
    }

    fun set(context: Context, size: TextSize) {
        textSize = size
        Prefs.of(context).edit().putString("appearance.textSize", size.name).apply()
    }

    /** Whether the theme is dark now, outside a composition (a view's own drawing). */
    fun darkNow(context: Context): Boolean = when (theme) {
        Theme.DARK -> true
        Theme.LIGHT -> false
        Theme.SYSTEM ->
            context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
                Configuration.UI_MODE_NIGHT_YES
    }

    fun colorsNow(context: Context): KitColors = if (darkNow(context)) DarkKit else LightKit
}

/** The app's small settings, one file. */
object Prefs {
    fun of(context: Context) = context.getSharedPreferences("pace-remote", Context.MODE_PRIVATE)!!
}

/** Puts the appearance on everything inside: theme, accent, text size. */
@Composable
fun PaceTheme(content: @Composable () -> Unit) {
    val dark = when (Appearance.theme) {
        Appearance.Theme.SYSTEM -> isSystemInDarkTheme()
        Appearance.Theme.LIGHT -> false
        Appearance.Theme.DARK -> true
    }
    val density = LocalDensity.current
    val scaled = Appearance.textSize.scale?.let { Density(density.density, it) } ?: density
    CompositionLocalProvider(LocalDensity provides scaled) { InKit(dark, content) }
}

/**
 * What stands over a computer's picture (the Session Bar, its pill, panel
 * and menus, a notice, a panel): dark in both themes, as the picture's room
 * is (brand/README.md, "Session Bar").
 */
@Composable
fun OverPicture(content: @Composable () -> Unit) = InKit(dark = true, content)

/** One theme's colors on everything inside. */
@Composable
fun InKit(dark: Boolean, content: @Composable () -> Unit) {
    val kit = if (dark) DarkKit else LightKit
    // Material's own pieces (a menu, a switch) take the kit's colors too.
    val scheme = if (dark) {
        darkColorScheme(
            primary = kit.accent, onPrimary = kit.onAccent, background = kit.background,
            onBackground = kit.text, surface = kit.surface, onSurface = kit.text,
            surfaceVariant = kit.sunken, onSurfaceVariant = kit.muted, outline = kit.borderStrong,
            outlineVariant = kit.border, error = kit.danger, onError = kit.onDanger,
            surfaceContainer = kit.surface, surfaceContainerHigh = kit.surface,
            surfaceContainerHighest = kit.sunken, surfaceContainerLow = kit.surface,
            surfaceContainerLowest = kit.sunken, secondaryContainer = kit.accentSoft,
            onSecondaryContainer = kit.accentText, scrim = Color.Black,
        )
    } else {
        lightColorScheme(
            primary = kit.accent, onPrimary = kit.onAccent, background = kit.background,
            onBackground = kit.text, surface = kit.surface, onSurface = kit.text,
            surfaceVariant = kit.sunken, onSurfaceVariant = kit.muted, outline = kit.borderStrong,
            outlineVariant = kit.border, error = kit.danger, onError = kit.onDanger,
            surfaceContainer = kit.surface, surfaceContainerHigh = kit.surface,
            surfaceContainerHighest = kit.sunken, surfaceContainerLow = kit.surface,
            surfaceContainerLowest = kit.surface, secondaryContainer = kit.accentSoft,
            onSecondaryContainer = kit.accentText, scrim = Kit.pictureGround,
        )
    }
    CompositionLocalProvider(LocalKit provides kit) {
        MaterialTheme(colorScheme = scheme) {
            // Every plain press in the app is the kit's, not Material's ripple.
            CompositionLocalProvider(LocalIndication provides KitPress, content = content)
        }
    }
}
